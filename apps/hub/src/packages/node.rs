//! Optional, local-only Node runtime for the isolated lab. Download and
//! verification are outside the assistant's tool path. Keep one pinned copy,
//! separate from user backups, package managers and project files.
use super::{PublicDns, State};
use agent_domain::Invalid;
use agent_runner::javascript::{self, BROKEN, Build, UNAVAILABLE, VERSION};
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tempfile::NamedTempFile;
use tokio::io::AsyncWriteExt;

const NETWORK: &str = "未能下载 Node.js，请检查本机能否访问 nodejs.org。";
const DISK: &str = "未能保存 Node.js，请检查本机空间和写入权限。";

pub(crate) struct Node {
    path: PathBuf,
    state: Mutex<State>,
}

impl Node {
    pub(crate) fn load(root: &Path) -> Arc<Self> {
        let path = root.join("node-lab.pack");
        let candidate = fs::symlink_metadata(&path).ok();
        let ready = javascript::current().is_ok_and(|build| {
            candidate
                .as_ref()
                .is_some_and(|m| m.is_file() && m.len() == build.executable_size)
        });
        Arc::new(Self {
            path,
            state: Mutex::new(State {
                ready,
                problem: (candidate.is_some() && !ready).then_some(BROKEN),
                ..Default::default()
            }),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn ready(&self) -> bool {
        self.lock().ready
    }

    pub(crate) fn status(&self) -> Value {
        let Ok(build) = javascript::current() else {
            return Value::Null;
        };
        let s = self.lock();
        json!({"ready":s.ready,"installing":s.installing.is_some(),"bytes":s.bytes.load(Ordering::Relaxed),
               "total":build.size,"issue":s.problem,"version":VERSION})
    }

    pub(crate) fn set(self: &Arc<Self>, enabled: bool, resolver: PublicDns) -> Result<()> {
        let mut state = self.lock();
        if !enabled {
            if let Some(task) = state.installing.take() {
                task.abort();
            }
            *state = State::default();
            if let Err(e) = fs::remove_file(&self.path)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                state.problem = Some("无法移除本机 Node.js。");
                return Err(Invalid("文件正在使用，稍后请重新移除。").into());
            }
            return Ok(());
        }
        if state.installing.is_some() || state.ready {
            return Ok(());
        }
        let build = javascript::current()?;
        let pack = self.clone();
        let bytes = Arc::new(AtomicUsize::new(0));
        state.bytes = bytes.clone();
        state.problem = None;
        let job = tokio::spawn(async move {
            let root = pack.path.parent().expect("local cache folder");
            let result = tokio::time::timeout(
                Duration::from_secs(600),
                prepare(root, build, resolver, bytes.clone()),
            )
            .await
            .unwrap_or(Err(NETWORK));
            let mut s = pack.lock();
            if !Arc::ptr_eq(&s.bytes, &bytes) {
                return;
            }
            s.installing = None;
            match result {
                Ok(temp) => match temp.persist(&pack.path) {
                    Ok(_) => s.ready = true,
                    Err(_) => s.problem = Some(DISK),
                },
                Err(issue) => s.problem = Some(issue),
            }
        });
        state.installing = Some(job.abort_handle());
        Ok(())
    }

    pub(crate) fn run(
        &self,
        lab: agent_runner::laboratory::Lab,
        code: &str,
        live: impl FnMut() -> bool,
    ) -> Result<agent_runner::laboratory::Run> {
        let generation = {
            let s = self.lock();
            anyhow::ensure!(s.ready, UNAVAILABLE);
            s.bytes.clone()
        };
        let mut live = live;
        let result = lab.run_javascript(&self.path, code, || {
            if !live() {
                return false;
            }
            let s = self.lock();
            s.ready && Arc::ptr_eq(&s.bytes, &generation)
        });
        if result
            .as_ref()
            .err()
            .is_some_and(|e| e.to_string() == BROKEN)
        {
            let mut s = self.lock();
            if Arc::ptr_eq(&generation, &s.bytes) {
                s.ready = false;
                s.problem = Some(BROKEN);
            }
        }
        result
    }
}

async fn prepare(
    root: &Path,
    build: Build,
    resolver: PublicDns,
    progress: Arc<AtomicUsize>,
) -> std::result::Result<NamedTempFile, &'static str> {
    let url = url::Url::parse(&build.url()).map_err(|_| NETWORK)?;
    let mut response = crate::public::read(&url, resolver)
        .await
        .map_err(|_| NETWORK)?;
    let mut archive = NamedTempFile::new_in(root).map_err(|_| DISK)?;
    let mut file = tokio::fs::File::from_std(archive.as_file().try_clone().map_err(|_| DISK)?);
    let mut left = build.size;
    while let Some(chunk) = response.chunk().await.map_err(|_| NETWORK)? {
        left = left.checked_sub(chunk.len() as u64).ok_or(BROKEN)?;
        file.write_all(&chunk).await.map_err(|_| DISK)?;
        progress.fetch_add(chunk.len(), Ordering::Relaxed);
    }
    if left != 0 {
        return Err(BROKEN);
    }
    file.flush().await.map_err(|_| DISK)?;
    drop(file);
    let mut raw = NamedTempFile::new_in(root).map_err(|_| DISK)?;
    tokio::task::spawn_blocking(move || {
        build
            .extract(archive.as_file_mut(), raw.as_file_mut())
            .map_err(|_| BROKEN)?;
        drop(archive);
        raw.as_file().sync_all().map_err(|_| DISK)?;
        javascript::probe(raw.path()).map_err(|_| UNAVAILABLE)?;
        Ok(raw)
    })
    .await
    .map_err(|_| UNAVAILABLE)?
}
