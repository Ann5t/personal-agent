//! The host authenticates the calling device. Paired clients never select another
//! machine's runner identity, and the execution endpoint accepts no shell command.
use super::*;
use agent_domain::runs::valid_target;
use agent_protocol::runs::{Event, Target};
use anyhow::ensure;

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Binding {
    pub owner: String,
    pub target: Target,
}
#[derive(Default)]
pub(super) struct Workers {
    pub active: HashMap<String, (Target, Instant, bool)>,
    pub verified: Option<Binding>,
    pub problem: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Work {
    pub target: Target,
    pub action: Operation,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Operation {
    Poll,
    Input { id: String, hash: String },
    Received { id: String, hash: String },
    Grant { id: String, hash: String },
    Check { id: String, hash: String },
    Report { event: Event },
    Withdraw,
}

impl Links {
    pub(super) fn executor_status(&self) -> Value {
        let current = self.config.executor.as_ref();
        json!({"enabled":current.is_some(),"ready":current.is_some()&&self.workers.verified.as_ref()==current,
               "problem":self.workers.problem,"target":current.map(|v|&v.target)})
    }
    pub(super) fn withdraw_worker(&self, db: &Store, old: &Binding) {
        if let Some(connection) = self.connection() {
            let msg = Work {
                target: old.target.clone(),
                action: Operation::Withdraw,
            };
            tokio::spawn(async move {
                let _ = connection
                    .channel
                    .send("/v1/work", &msg, Some(&connection.target.secret))
                    .await;
            });
        } else {
            let _ = db.withdraw(&old.target.id);
        }
    }
    fn authorize_worker(&mut self, key: Option<&str>, target: &Target) -> Result<()> {
        ensure!(valid_target(target), Invalid("设备没有通过执行检查。"));
        if let Some(secret) = key {
            let id = self.authenticate(secret).ok_or(tls::REVOKED)?;
            let peer = self
                .config
                .host
                .as_ref()
                .and_then(|host| host.peers.iter().find(|p| p.device.id == id))
                .ok_or(tls::REVOKED)?;
            let mine = &peer.device;
            ensure!(
                target.id == id
                    && target.name == mine.name
                    && target.platform == mine.platform
                    && target.architecture == mine.architecture,
                tls::REVOKED
            );
        } else {
            ensure!(
                !self.config.selected
                    && self
                        .workers
                        .verified
                        .as_ref()
                        .is_some_and(|b| &b.target == target),
                Invalid("已关闭本机执行。")
            );
        }
        Ok(())
    }
}

impl App {
    pub(crate) async fn supports_files(&self, target: &Target) -> bool {
        let links = self.links.lock().await;
        links
            .workers
            .verified
            .as_ref()
            .is_some_and(|binding| &binding.target == target)
            || links
                .workers
                .active
                .get(&target.id)
                .is_some_and(|(known, seen, files)| {
                    *files && known == target && seen.elapsed() < Duration::from_secs(25)
                })
    }
    pub(crate) async fn targets(&self) -> Vec<Target> {
        let mut links = self.links.lock().await;
        let mut list = Vec::new();
        if !links.config.selected
            && let Some(own) = &links.workers.verified
        {
            list.push(own.target.clone());
        }
        links
            .workers
            .active
            .retain(|_, (_, seen, _)| seen.elapsed() < Duration::from_secs(25));
        list.extend(links.workers.active.values().map(|(t, _, _)| t.clone()));
        list.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
        list
    }

    pub(super) async fn worker_message(
        &self,
        key: Option<&str>,
        work: &Work,
        accepts_data: bool,
    ) -> Result<Value> {
        let target = &work.target;
        let mut change = self.clock.subscribe();
        let mut links = self.links.lock().await;
        links.authorize_worker(key, target)?;
        let device = &target.id;
        use Operation::*;
        let result = match &work.action {
            Poll => {
                if key.is_some() {
                    links.workers.active.insert(
                        device.clone(),
                        (target.clone(), Instant::now(), accepts_data),
                    );
                }
                if let Some(ticket) = self.db.next_supported_job(target, accepts_data)? {
                    return Ok(serde_json::to_value(ticket)?);
                }
                drop(links);
                let _ = tokio::time::timeout(Duration::from_secs(7), change.changed()).await;
                // The peer may have been revoked during the long poll.
                self.links.lock().await.authorize_worker(key, target)?;
                return Ok(serde_json::to_value(
                    self.db.next_supported_job(target, accepts_data)?,
                )?);
            }
            Input { id, hash } => {
                let bytes = self.db.execution_input(device, id, hash)?;
                drop(links);
                return Ok(Value::String(B64.encode(bytes)));
            }
            Received { id, hash } => json!(self.db.received(device, id, hash)?),
            Grant { id, hash } => json!(self.db.grant(device, id, hash)?),
            Check { id, hash } => return Ok(json!(self.db.should_stop(device, id, hash)?)),
            Report { event } => {
                // A worker reconnecting after a host restart sends its pending
                // receipt before polling. Publish its capabilities in the same
                // critical section so a follow-up can target it immediately.
                let response = self.db.report(device, event)?;
                if key.is_some() {
                    links.workers.active.insert(
                        device.clone(),
                        (target.clone(), Instant::now(), accepts_data),
                    );
                }
                json!(response)
            }
            Withdraw => {
                links.workers.active.remove(device);
                self.db.withdraw(device)?;
                Value::Null
            }
        };
        drop(links);
        self.changed();
        Ok(result)
    }

    pub(super) async fn set_executor(&self, enabled: bool, workspace: &str) -> Result<Value> {
        #[cfg(target_os = "android")]
        {
            let _ = (enabled, workspace);
            bail!(Invalid("手机可以发起和查看，执行请在电脑上开启。"));
        }
        #[cfg(not(target_os = "android"))]
        {
            let mut links = self.links.lock().await;
            let owner = links.active().map_or("", |d| d.id.as_str());
            ensure!(workspace == owner, Invalid("设备已切换，请重新打开设置。"));
            if !enabled {
                let mut next = links.config.clone();
                next.executor = None;
                links.commit(&self.db, next)?;
                self.changed();
                return Ok(links.snapshot());
            }
            let local_name = if cfg!(windows) {
                "Windows 电脑"
            } else {
                "Linux 电脑"
            };
            let remote = links.connection();
            let device = if let Some(connection) = &remote {
                connection.target.me.clone()
            } else if let Some(host) = &links.config.host {
                host.device.clone()
            } else {
                Device::new(local_name)?
            };
            drop(links);
            if let Some(connection) = remote {
                let supported = connection
                    .channel
                    .send(
                        "/v1/command",
                        &json!({"op":"targets"}),
                        Some(&connection.target.secret),
                    )
                    .await;
                ensure!(
                    matches!(supported, Ok(Value::Array(_))),
                    Invalid("主服务不可用或版本过低，请先检查电脑连接和版本。")
                );
            }
            let runtime = super::worker::probe().await?;
            let binding = Binding {
                owner: workspace.to_owned(),
                target: Target {
                    id: device.id,
                    name: device.name,
                    platform: device.platform,
                    architecture: device.architecture,
                    runtime,
                },
            };
            let mut links = self.links.lock().await;
            ensure!(
                workspace == links.active().map_or("", |d| d.id.as_str()),
                Invalid("设备已切换，请重新核对。")
            );
            let mut next = links.config.clone();
            next.executor = Some(binding.clone());
            links.commit(&self.db, next)?;
            links.workers.verified = Some(binding);
            links.workers.problem = None;
            self.changed();
            Ok(links.snapshot())
        }
    }

    pub(crate) fn start_workers(self: &Arc<Self>) {
        #[cfg(not(target_os = "android"))]
        super::preview::launch(Arc::downgrade(self));
        let owner = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(2)).await;
                let Some(app) = owner.upgrade() else { return };
                if app.db.expire_runs(now_ms()).unwrap_or(false) {
                    app.changed();
                }
            }
        });
        #[cfg(not(target_os = "android"))]
        super::worker::launch(Arc::downgrade(self));
    }
}
