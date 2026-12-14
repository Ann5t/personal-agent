//! Only this computer can configure a profile. Its private directory and
//! gateway never cross the paired channel.
use super::*;
use crate::public::browser::Gate;
use agent_protocol::inbox::PublicDns;
use agent_runner::{guest::Guest, preview::Site};
use anyhow::Context;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Weak,
    time::Duration,
};
use tokio::task::spawn_blocking;
use tokio::time::{sleep, timeout};

fn issue(kind: Kind) -> &'static str {
    match kind {
        Kind::Desktop => "无法启动独立虚拟机。请核对 QEMU、专用磁盘和剩余空间。",
        #[cfg(windows)]
        Kind::Browser => "请检查 Microsoft Edge、配套 Python 和本机网络设置。",
        #[cfg(not(windows))]
        Kind::Browser => "请用普通账号启动，检查 Chromium、Python 3 与浏览器沙盒。",
    }
}
fn root(app: &App, profile: &Profile) -> Result<PathBuf> {
    ensure!(
        profile.folder.len() == 36
            && profile
                .folder
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b'-'),
        "无效目录"
    );
    let dir = app
        .db
        .location()
        .parent()
        .context("缺少本机数据目录")?
        .join("windows");
    fs::create_dir_all(&dir)?;
    ensure!(dir.symlink_metadata()?.is_dir(), "独立目录不可用");
    Ok(dir.join(&profile.folder))
}

async fn probe(kind: Kind, dns: PublicDns) -> Result<()> {
    match kind {
        Kind::Browser => {
            let gate = Gate::open(dns).await?;
            spawn_blocking(move || -> Result<()> {
                let folder = tempfile::tempdir()?;
                let _browser = Site::open(folder.path(), gate.port, &gate.password)?;
                Ok(())
            })
            .await??;
        }
        Kind::Desktop => spawn_blocking(Guest::probe).await??,
    }
    Ok(())
}

impl App {
    pub(in crate::devices) async fn set_window(
        &self,
        workspace: String,
        kind: Kind,
        enabled: bool,
        image: Option<String>,
        erase: bool,
        dns: Option<PublicDns>,
    ) -> Result<Value> {
        let mut links = self.links.lock().await;
        const CONFIG_CHANGED: Invalid = Invalid("连接或配置已变化，请重新打开设备设置。");
        ensure!(
            links.workspace_id().unwrap_or_default() == workspace
                && (links.config.selected
                    || links.config.host.is_some()
                    || links.config.local_workspace),
            CONFIG_CHANGED
        );
        let old = links.config.windows.get(&kind).cloned();
        let guard = links.windows.locks.entry(kind).or_default().clone();
        if erase {
            ensure!(
                !enabled
                    && old.as_ref().is_some_and(|p| !p.enabled)
                    && !links.windows.local.contains_key(&kind),
                Invalid("请先关闭这个独立环境，再清除内容。")
            );
            drop(links);
            let _guard = timeout(Duration::from_secs(28), guard.lock_owned())
                .await
                .map_err(|_| Invalid("独立环境仍在退出，请稍后再试。"))?;
            links = self.links.lock().await;
            ensure!(
                links.workspace_id().unwrap_or_default() == workspace
                    && links.config.windows.get(&kind) == old.as_ref(),
                CONFIG_CHANGED
            );
            let dir = root(self, old.as_ref().ok_or(CONFIG_CHANGED)?)?;
            let mut next = links.config.clone();
            if dir.try_exists()? {
                ensure!(dir.symlink_metadata()?.is_dir(), CONFIG_CHANGED);
                let absolute = dir.canonicalize()?;
                ensure!(
                    absolute.parent()
                        == Some(
                            dir.parent()
                                .ok_or(CONFIG_CHANGED)?
                                .canonicalize()?
                                .as_path()
                        ),
                    CONFIG_CHANGED
                );
                fs::remove_dir_all(absolute)
                    .map_err(|_| Invalid("独立环境仍在退出或文件被占用，请稍后再试。"))?;
            }
            next.windows.remove(&kind);
            links.commit(&self.db, next)?;
        } else {
            let default_dns = self.db.public_dns()?;
            let mut p = old.clone().unwrap_or_else(|| Profile {
                generation: new_id(),
                folder: new_id(),
                enabled: false,
                dns: default_dns,
            });
            p.generation = new_id();
            p.enabled = enabled;
            if let Some(resolver) = dns {
                p.dns = resolver;
            }
            let mut pending = None;
            if enabled {
                let dir = root(self, &p)?;
                drop(links);
                probe(kind, p.dns).await.map_err(|_| Invalid(issue(kind)))?;
                if old.is_none() {
                    pending = Some(
                        spawn_blocking(move || -> Result<tempfile::TempDir> {
                            let pending = tempfile::Builder::new()
                                .prefix(".new-")
                                .tempdir_in(dir.parent().ok_or(CONFIG_CHANGED)?)?;
                            #[cfg(unix)]
                            {
                                use std::os::unix::fs::PermissionsExt;
                                fs::set_permissions(
                                    pending.path(),
                                    fs::Permissions::from_mode(0o700),
                                )?;
                            }
                            if kind == Kind::Desktop {
                                let input = image.context("请选择专用磁盘")?;
                                agent_runner::guest::import(pending.path(), Path::new(&input))?;
                            }
                            Ok(pending)
                        })
                        .await?
                        .map_err(|_| {
                            Invalid(
                                "导入失败。请选择可读的本机 raw 磁盘镜像，确认有足够空间存放副本。",
                            )
                        })?,
                    );
                } else {
                    ensure!(
                        dir.symlink_metadata().is_ok_and(|m| m.is_dir())
                            && (kind != Kind::Desktop || dir.join("guest.img").is_file()),
                        Invalid("独立环境已丢失。请清除记录后重新配置。")
                    );
                }
                links = self.links.lock().await;
                ensure!(
                    links.workspace_id().unwrap_or_default() == workspace
                        && links.config.windows.get(&kind) == old.as_ref(),
                    CONFIG_CHANGED
                );
            } else {
                ensure!(old.is_some(), CONFIG_CHANGED);
            }
            let mut next = links.config.clone();
            if let Some(import) = pending.as_ref() {
                let dir = root(self, &p)?;
                ensure!(!dir.try_exists()?, CONFIG_CHANGED);
                fs::rename(import.path(), &dir)?;
            }
            next.windows.insert(kind, p);
            links.commit(&self.db, next)?;
            if enabled {
                links.windows.local.insert(kind, new_id());
            }
        }
        self.changed();
        Ok(links.snapshot())
    }
}

enum Machine {
    Browser(Site, Gate),
    Desktop(Guest),
}
struct Active {
    machine: Machine,
    session: String,
    previous: Frame,
    sequence: u64,
    _lock: tokio::sync::OwnedMutexGuard<()>,
}

impl Active {
    fn start(
        dir: &Path,
        session: String,
        gate: Option<Gate>,
        lock: tokio::sync::OwnedMutexGuard<()>,
    ) -> Result<Self> {
        ensure!(dir.symlink_metadata()?.is_dir(), "专用目录不可用");
        let (machine, previous) = if let Some(gate) = gate {
            let (browser, frame) = Site::open(dir, gate.port, &gate.password)?;
            (Machine::Browser(browser, gate), frame)
        } else {
            let mut guest = Guest::start(dir)?;
            std::thread::sleep(Duration::from_millis(450));
            let frame = guest.screen()?;
            (Machine::Desktop(guest), frame)
        };
        Ok(Self {
            machine,
            previous,
            session,
            sequence: 0,
            _lock: lock,
        })
    }
    fn perform(&mut self, operation: &Operation) -> Result<Frame> {
        match &mut self.machine {
            Machine::Browser(b, _gate) => b.perform(operation),
            Machine::Desktop(g) => {
                if !matches!(operation, Operation::Refresh) {
                    g.input(&self.previous, operation)?;
                    std::thread::sleep(Duration::from_millis(95));
                }
                g.screen()
            }
        }
    }
    fn step(&mut self, kind: Kind, step: Step) -> Result<Receipt> {
        ensure!(
            self.session == step.session && step.sequence == self.sequence + 1,
            "窗口状态已过期。"
        );
        self.sequence = step.sequence;
        let before = hash(&self.previous);
        let mut skipped = false;
        let mut next = if self.sequence == 1 {
            ensure!(
                matches!(step.operation, Operation::Refresh),
                "只允许从查看开始。"
            );
            self.previous.clone()
        } else {
            if !matches!(step.operation, Operation::Refresh) {
                ensure!(
                    valid_input(&self.previous, kind, &step.operation),
                    "不支持这个输入。"
                );
            }
            if let Some(expected) = step.expected.as_ref() {
                let fresh = self.perform(&Operation::Refresh)?;
                if fresh.private
                    || hash(&fresh) != *expected
                    || before != *expected
                    || matches!(step.operation, Operation::Power)
                {
                    skipped = true;
                    fresh
                } else {
                    self.perform(&step.operation)?
                }
            } else {
                self.perform(&step.operation)?
            }
        };
        let digest = hash(&next);
        let frame = if self.sequence == 1 || before != digest || !next.note.is_empty() {
            let value = next.clone();
            next.note.clear();
            Some(value)
        } else {
            None
        };
        self.previous = next;
        Ok(Receipt {
            session: self.session.clone(),
            sequence: self.sequence,
            frame,
            hash: digest,
            skipped,
            failure: false,
        })
    }
}

#[derive(Default)]
struct Worker {
    live: Option<Active>,
    receipt: Option<Receipt>,
    instance: String,
}
impl Worker {
    fn drop_live(&mut self) {
        if let Some(live) = self.live.take() {
            spawn_blocking(move || drop(live));
        }
        self.receipt = None;
    }

    async fn run(&mut self, app: &App, kind: Kind, profile: &Profile) -> Result<Duration> {
        let link = {
            let state = app.links.lock().await;
            ensure!(
                state.config.windows.get(&kind) == Some(profile)
                    && state.windows.local.get(&kind) == Some(&self.instance),
                "权限已变化。"
            );
            state.connection()
        };
        let msg = Request::Heartbeat {
            window: kind,
            instance: self.instance.clone(),
            receipt: self.receipt.take(),
        };
        let reply = if let Some(link) = link {
            let request = json!({"op":"window","input":msg});
            timeout(
                Duration::from_secs(6),
                link.channel
                    .send("/v1/command", &request, Some(&link.target.secret)),
            )
            .await??
        } else {
            app.window(None, msg).await?
        };
        let job = match serde_json::from_value::<Response>(reply)? {
            Response::Idle => {
                self.drop_live();
                return Ok(Duration::from_millis(1200));
            }
            Response::Hold => return Ok(Duration::from_millis(900)),
            Response::Work { step } => step,
        };
        let lock = if job.sequence == 1 {
            self.drop_live();
            let guard = app
                .links
                .lock()
                .await
                .windows
                .locks
                .entry(kind)
                .or_default()
                .clone();
            Some(timeout(Duration::from_secs(8), guard.lock_owned()).await?)
        } else {
            None
        };
        let l = app.links.lock().await;
        ensure!(
            l.config.windows.get(&kind) == Some(profile)
                && l.windows.local.get(&kind) == Some(&self.instance),
            "权限已变化。"
        );
        drop(l);
        let root = root(app, profile)?;
        let previous = self.live.take();
        let mut ack = Receipt {
            session: job.session.clone(),
            sequence: job.sequence,
            frame: None,
            hash: String::new(),
            skipped: false,
            failure: true,
        };
        let gate = if job.sequence == 1 && kind == Kind::Browser {
            Some(Gate::open(profile.dns).await?)
        } else {
            None
        };
        let rendered = spawn_blocking(move || -> Result<_> {
            let mut active = if job.sequence == 1 {
                drop(previous);
                Active::start(
                    &root,
                    job.session.clone(),
                    gate,
                    lock.context("窗口已关闭")?,
                )?
            } else {
                previous.context("没有活动窗口。")?
            };
            let receipt = active.step(kind, job)?;
            Ok((active, receipt))
        })
        .await;
        if let Ok(Ok((live, receipt))) = rendered {
            self.live = Some(live);
            ack = receipt;
        }
        self.receipt = Some(ack);
        Ok(Duration::from_millis(270))
    }
}

async fn tick(owner: Weak<App>, kind: Kind) {
    let mut worker = Worker::default();
    let mut pause = Duration::from_millis(250);
    loop {
        sleep(pause).await;
        let Some(app) = owner.upgrade() else {
            worker.drop_live();
            return;
        };
        pause = Duration::from_millis(950);
        let links = app.links.lock().await;
        let Some(profile) = links
            .config
            .windows
            .get(&kind)
            .filter(|p| p.enabled)
            .cloned()
        else {
            worker.drop_live();
            continue;
        };
        if links.windows.problem.contains_key(&kind) {
            worker.drop_live();
            continue;
        }
        let Some(instance) = links.windows.local.get(&kind).cloned() else {
            drop(links);
            let ready = probe(kind, profile.dns).await.is_ok();
            let mut links = app.links.lock().await;
            if links.config.windows.get(&kind) == Some(&profile) {
                if ready {
                    links.windows.local.insert(kind, new_id());
                } else {
                    links.windows.problem.insert(kind, issue(kind));
                }
                app.changed();
            }
            continue;
        };
        drop(links);
        if worker.instance != instance {
            worker.drop_live();
            worker.instance = instance;
        }
        match worker.run(&app, kind, &profile).await {
            Ok(next) => pause = next,
            Err(_) => {
                // Never repeat an input after an uncertain response.
                worker.receipt = None;
                pause = Duration::from_secs(2)
            }
        }
    }
}

pub(in crate::devices) fn launch(owner: Weak<App>) {
    tokio::spawn(tick(owner.clone(), Kind::Browser));
    tokio::spawn(tick(owner, Kind::Desktop));
}
