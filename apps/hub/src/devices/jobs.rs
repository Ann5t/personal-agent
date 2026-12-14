//! The host authenticates the calling device. Paired clients never select another
//! machine's runner identity, and the execution endpoint accepts no shell command.
use super::*;
use agent_domain::runs::valid_target;
use agent_protocol::runs::{Event, Target};
use anyhow::ensure;

const WORKER_TTL: Duration = Duration::from_secs(25);

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Binding {
    pub owner: String,
    pub target: Target,
}
impl Binding {
    pub(super) fn same_runner(&self, other: &Self) -> bool {
        self.owner == other.owner && self.target.same_runner(&other.target)
    }
}
#[derive(Default)]
pub(super) struct Workers {
    pub active: HashMap<String, (Target, Instant)>,
    pub verified: Option<Binding>,
    pub problem: Option<String>,
    // The sandbox probe may still be running when the user switches off.
    pub revision: u64,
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
    Unavailable {
        id: String,
        hash: String,
    },
    Input {
        id: String,
        hash: String,
        offset: i64,
    },
    Received {
        id: String,
        hash: String,
    },
    Grant {
        id: String,
        hash: String,
    },
    Check {
        id: String,
        hash: String,
    },
    Report {
        event: Event,
    },
    Withdraw,
}

impl Links {
    pub(super) fn compute_available(&self, id: &str) -> bool {
        self.workers
            .active
            .get(id)
            .is_some_and(|(_, seen)| seen.elapsed() < WORKER_TTL)
    }
    /// A same-machine, read-only, non-networked calculation is separate from
    /// sending an operation to an executor, which still needs a ticket.
    pub(crate) fn check_permit(&self) -> Option<u64> {
        let binding = self.config.executor.as_ref()?;
        if cfg!(target_os = "android") || self.config.selected || !self.config.auto_checks {
            return None;
        }
        self.workers
            .verified
            .as_ref()
            .filter(|v| binding.same_runner(v) && v.target.python())
            .map(|_| self.workers.revision)
    }
    pub(super) fn executor_status(&self) -> Value {
        let current = self.config.executor.as_ref();
        let ready = current
            .zip(self.workers.verified.as_ref())
            .is_some_and(|(c, v)| c.same_runner(v));
        #[cfg(not(target_os = "android"))]
        let packages = self.packages.status();
        #[cfg(target_os = "android")]
        let packages = Value::Null;
        #[cfg(not(target_os = "android"))]
        let node = self.node.status();
        #[cfg(target_os = "android")]
        let node = Value::Null;
        json!({"node":node,"packages":packages,"tools":self.config.tools(),"enabled":current.is_some(),"ready":ready,"auto_checks":self.config.auto_checks,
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
                        .is_some_and(|b| b.target.same_runner(target)),
                Invalid("已关闭本机执行。")
            );
        }
        Ok(())
    }
}

impl App {
    pub(crate) async fn targets(&self) -> Vec<Target> {
        let mut links = self.links.lock().await;
        let mut list = Vec::new();
        if !links.config.selected
            && let Some(own) = &links.workers.verified
        {
            let mut target = own.target.clone();
            target.name = links.display_name(links.local_device());
            list.push(target);
        }
        links
            .workers
            .active
            .retain(|_, (_, seen)| seen.elapsed() < WORKER_TTL);
        if let Some(host) = &links.config.host {
            for peer in &host.peers {
                if let Some((t, _)) = links.workers.active.get(&peer.device.id) {
                    let mut target = t.clone();
                    target.name = links.display_name(&peer.device);
                    list.push(target);
                }
            }
        }
        list.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
        list
    }

    pub(super) async fn worker_message(&self, key: Option<&str>, work: &Work) -> Result<Value> {
        let target = &work.target;
        let mut change = self.clock.subscribe();
        let mut links = self.links.lock().await;
        links.authorize_worker(key, target)?;
        let device = &target.id;
        use Operation::*;
        let result = match &work.action {
            Unavailable { id, hash } => json!(self.db.unavailable(device, id, hash)?),
            Poll => {
                if key.is_some()
                    && links
                        .workers
                        .active
                        .get(device)
                        .is_none_or(|(old, _)| old.tools != target.tools)
                    && self.db.withdraw_tools(target)?
                {
                    self.changed();
                }
                if key.is_some() {
                    links
                        .workers
                        .active
                        .insert(device.clone(), (target.clone(), Instant::now()));
                }
                if let Some(ticket) = self.db.next_job(target)? {
                    return Ok(serde_json::to_value(ticket)?);
                }
                drop(links);
                let _ = tokio::time::timeout(Duration::from_secs(7), change.changed()).await;
                // The peer may have been revoked during the long poll.
                self.links.lock().await.authorize_worker(key, target)?;
                return Ok(serde_json::to_value(self.db.next_job(target)?)?);
            }
            Input { id, hash, offset } => {
                let bytes = self.db.execution_input(device, id, hash, *offset)?;
                drop(links);
                return Ok(Value::String(B64.encode(bytes)));
            }
            Received { id, hash } => json!(self.db.received(device, id, hash)?),
            Grant { id, hash } => json!(self.db.grant(device, id, hash)?),
            Check { id, hash } => {
                use agent_protocol::runs::Response;
                return Ok(json!(if self.db.should_stop(device, id, hash)? {
                    Response::Stop
                } else {
                    Response::Continue
                }));
            }
            Report { event } => {
                // A worker reconnecting after a host restart sends its pending
                // receipt before polling. Publish its capabilities in the same
                // critical section so a follow-up can target it immediately.
                let response = self.db.report(device, event)?;
                if key.is_some() {
                    links
                        .workers
                        .active
                        .insert(device.clone(), (target.clone(), Instant::now()));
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
        ensure!(
            !enabled || !workspace.is_empty(),
            Invalid("请先连接自己的主设备。")
        );
        {
            let mut links = self.links.lock().await;
            let owner = links.active().map_or("", |d| d.id.as_str());
            ensure!(workspace == owner, Invalid("设备已切换，请重新打开设置。"));
            links.workers.revision = links.workers.revision.wrapping_add(1);
            let revision = links.workers.revision;
            if !enabled {
                let mut next = links.config.clone();
                next.executor = None;
                links.commit(&self.db, next)?;
                self.changed();
                return Ok(links.snapshot());
            }
            let remote = links.connection();
            let device_id = links.local_device().id.clone();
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
                    Invalid("请检查与主设备的连接及其版本。")
                );
            }
            let check = super::worker::probe().await;
            let mut links = self.links.lock().await;
            ensure!(
                revision == links.workers.revision
                    && workspace == links.active().map_or("", |d| d.id.as_str())
                    && device_id == links.local_device().id,
                Invalid("执行设置已改变，请重新核对。")
            );
            let device = links.local_device().clone();
            let tools = links.config.tools();
            let runtime = match check {
                Ok(value) => value,
                Err(_) if !tools.is_empty() => agent_protocol::runs::TOOLS_ONLY.into(),
                Err(e) => return Err(e),
            };
            let binding = Binding {
                owner: workspace.to_owned(),
                target: Target {
                    tools,
                    id: device.id,
                    name: device.name,
                    platform: device.platform,
                    architecture: device.architecture,
                    runtime,
                },
            };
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
        super::interrupts::launch(Arc::downgrade(self));
        super::readout::launch(Arc::downgrade(self));
        self.start_presence();
        #[cfg(not(target_os = "android"))]
        super::preview::launch(Arc::downgrade(self));
        #[cfg(not(target_os = "android"))]
        super::windows::launch(Arc::downgrade(self));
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
        super::worker::launch(Arc::downgrade(self));
    }
}
