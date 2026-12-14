//! Explicit, local preparation of pinned Python wheels. The only network path
//! takes constants from the build. A model may select cached modules by name,
//! never a package index, URL, version, installation path or download request.
pub(crate) mod node;
use agent_domain::{Invalid, digest};
use agent_protocol::inbox::PublicDns;
use anyhow::{Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock, Mutex, MutexGuard,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{task::JoinSet, time::timeout};
use url::Url;

#[derive(Deserialize)]
struct Wheel {
    name: String,
    version: String,
    filename: String,
    size: usize,
    sha256: String,
    url: String,
    #[serde(default)]
    also: Vec<String>,
}
static WHEELS: LazyLock<Vec<Wheel>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("python-packages.json")).expect("bundled package index")
});
static SIZE: LazyLock<usize> = LazyLock::new(|| WHEELS.iter().map(|w| w.size).sum());
static HEADER: LazyLock<String> = LazyLock::new(|| {
    // The hashes are independent of platform-specific line endings.
    let ids: String = WHEELS.iter().map(|w| w.sha256.as_str()).collect();
    format!("PA-PY-1\n{}\n", digest(ids.as_bytes()))
});
const DISK: &str = "未能保存常用依赖，请检查主设备的剩余空间和权限。";
const BROKEN: &str = "常用依赖未就绪或文件校验失败。请在主设备重新准备。";
const FAILED: &str = "常用依赖下载未完成，请检查主设备能否访问 PyPI 文件服务。";

#[derive(Default)]
struct State {
    ready: bool,
    problem: Option<&'static str>,
    installing: Option<tokio::task::AbortHandle>,
    bytes: Arc<AtomicUsize>,
}
pub(crate) struct Packages {
    path: PathBuf,
    state: Mutex<State>,
}

pub(crate) fn names() -> Vec<&'static str> {
    WHEELS.iter().map(|p| p.name.as_str()).collect()
}
fn open(path: &Path) -> Result<File> {
    let m = fs::symlink_metadata(path)?;
    ensure!(
        m.is_file() && m.len() == (*SIZE + HEADER.len()) as u64,
        BROKEN
    );
    let mut file = File::open(path)?;
    let mut header = vec![0; HEADER.len()];
    file.read_exact(&mut header)?;
    ensure!(header == HEADER.as_bytes(), BROKEN);
    Ok(file)
}
impl Packages {
    pub(crate) fn load(root: &Path) -> Arc<Self> {
        let path = root.join("python-lab.pack");
        let ready = open(&path).is_ok();
        Arc::new(Self {
            path,
            state: Mutex::new(State {
                ready,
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
        let s = self.lock();
        json!({"ready":s.ready,"installing":s.installing.is_some(),"bytes":s.bytes.load(Ordering::Relaxed),
         "total":*SIZE,"issue":s.problem,
         "modules":WHEELS.iter().map(|w|format!("{} {}", w.name,w.version)).collect::<Vec<_>>()})
    }
    // Local device settings only. This is never reachable from a model tool.
    pub(crate) fn set(self: &Arc<Self>, enabled: bool, resolver: PublicDns) -> Result<()> {
        let mut s = self.lock();
        if !enabled {
            if let Some(job) = s.installing.take() {
                job.abort()
            }
            match fs::remove_file(&self.path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Err(Invalid("未能移除本机常用依赖。").into()),
            }
            *s = State::default();
            return Ok(());
        }
        if s.installing.is_some() || s.ready {
            return Ok(());
        }
        let pack = self.clone();
        let bytes = Arc::new(AtomicUsize::new(0));
        s.bytes = bytes.clone();
        s.problem = None;
        let job = tokio::spawn(async move {
            let outcome = timeout(Duration::from_secs(300), download(resolver, bytes.clone()))
                .await
                .unwrap_or(Err(FAILED));
            let mut s = pack.lock();
            if !Arc::ptr_eq(&s.bytes, &bytes) {
                return;
            }
            s.installing = None;
            match &outcome {
                Ok(data) if pack.save(data).is_ok() => s.ready = true,
                Ok(_) => s.problem = Some(DISK),
                Err(msg) => s.problem = Some(msg),
            }
        });
        s.installing = Some(job.abort_handle());
        Ok(())
    }
    fn save(&self, data: &[Vec<u8>]) -> Result<()> {
        let mut tmp = tempfile::NamedTempFile::new_in(self.path.parent().expect("pack parent"))?;
        tmp.write_all(HEADER.as_bytes())?;
        for chunk in data {
            tmp.write_all(chunk)?
        }
        tmp.as_file().sync_all()?;
        tmp.persist(&self.path)?;
        Ok(())
    }

    pub(crate) fn selected(&self, requested: &[String]) -> Result<Vec<(&'static str, Vec<u8>)>> {
        ensure!(
            requested.len() <= WHEELS.len()
                && requested
                    .iter()
                    .all(|n| WHEELS.iter().any(|p| n == &p.name)),
            "请从本机已准备的模块中选择。"
        );
        ensure!(self.ready(), BROKEN);
        let result = self.load_wheels(requested);
        if result.is_err() {
            let mut s = self.lock();
            s.ready = false;
            s.problem = Some(BROKEN);
        }
        result.map_err(|_| anyhow::anyhow!(BROKEN))
    }
    fn load_wheels(&self, requested: &[String]) -> Result<Vec<(&'static str, Vec<u8>)>> {
        let mut file = open(&self.path)?;
        let mut result = vec![];
        let mut selected = requested.to_vec();
        for w in WHEELS.iter().filter(|w| requested.contains(&w.name)) {
            selected.extend_from_slice(&w.also)
        }
        for w in WHEELS.iter() {
            if !selected.contains(&w.name) {
                file.seek(SeekFrom::Current(w.size as i64))?;
                continue;
            }
            let mut bytes = vec![0; w.size];
            file.read_exact(&mut bytes)?;
            ensure!(digest(&bytes) == w.sha256, BROKEN);
            result.push((w.filename.as_str(), bytes));
        }
        Ok(result)
    }
}

async fn download(
    resolver: PublicDns,
    progress: Arc<AtomicUsize>,
) -> std::result::Result<Vec<Vec<u8>>, &'static str> {
    let mut parts = vec![Vec::new(); WHEELS.len()];
    let mut jobs = JoinSet::new();
    let slots = Arc::new(tokio::sync::Semaphore::new(3));
    for (i, w) in WHEELS.iter().enumerate() {
        let progress = progress.clone();
        let slots = slots.clone();
        jobs.spawn(async move {
            let _slot = slots.acquire().await.map_err(|_| FAILED)?;
            let url = Url::parse(&w.url).map_err(|_| FAILED)?;
            if url.domain() != Some("files.pythonhosted.org")
                || !url.path().starts_with("/packages/")
            {
                return Err(FAILED);
            }
            let mut response = crate::public::read(&url, resolver).await?;
            let mut data = Vec::with_capacity(w.size);
            while let Some(chunk) = response.chunk().await.map_err(|_| FAILED)? {
                if chunk.len() > w.size - data.len() {
                    return Err(BROKEN);
                }
                progress.fetch_add(chunk.len(), Ordering::Relaxed);
                data.extend_from_slice(&chunk);
            }
            if data.len() != w.size || digest(&data) != w.sha256 {
                return Err(BROKEN);
            }
            Ok((i, data))
        });
    }
    while let Some(job) = jobs.join_next().await {
        let (i, data) = job.map_err(|_| FAILED)??;
        parts[i] = data;
    }
    Ok(parts)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn closed_index_and_no_nested_dependencies() {
        let modules = names();
        assert_eq!(
            modules.len(),
            modules
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len()
        );
        for w in WHEELS.iter() {
            assert!(
                w.url
                    .starts_with("https://files.pythonhosted.org/packages/")
                    && w.url.ends_with(&format!("/{}", w.filename))
            );
            assert!(w.sha256.len() == 64 && w.size > 0 && w.filename.ends_with("-none-any.whl"));
            assert!(agent_domain::workfiles::portable(&w.filename));
            for name in &w.also {
                assert!(
                    WHEELS
                        .iter()
                        .any(|dep| dep.name == *name && dep.also.is_empty())
                );
            }
        }
    }
}
