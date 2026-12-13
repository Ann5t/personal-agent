use super::*;
use std::net::Ipv4Addr;
use tokio::sync::MutexGuard;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Action {
    Current,
    Status,
    Executor { enabled: bool, workspace: String },
    Preview { enabled: bool, workspace: String },
    Host { name: String, ip: Ipv4Addr },
    Invite,
    CancelInvite,
    Approve { id: String, allow: bool },
    Remove { id: String },
    Shutdown,
    Join { code: String, name: String },
    Poll,
    CancelJoin,
    Switch { remote: bool },
    Forget,
}
const BUSY: Invalid = Invalid("请先结束当前连接，再添加其他电脑。");
const NOT_WAITING: Invalid = Invalid("本次申请已结束，请重新扫码或粘贴邀请。");

impl Links {
    pub(super) fn remove(&mut self, app: &App, id: &str) -> Result<()> {
        let mut next = self.config.clone();
        let peers = &mut next.host.as_mut().ok_or(NO_HOST)?.peers;
        peers.retain(|p| p.device.id != id);
        self.commit(&app.db, next)?;
        self.seen.remove(id);
        self.workers.active.remove(id);
        self.preview.revoke(id);
        app.db.withdraw(id)?;
        app.changed();
        app.clock.send_modify(|_| {});
        Ok(())
    }
    fn cancel_invite(&mut self) {
        self.invite = None;
        self.pending = None;
    }
    fn cancel_request(&mut self) {
        self.attempt = self.attempt.wrapping_add(1);
        if let Some(wait) = self.waiting.take() {
            leave(wait.channel, wait.target.secret)
        }
    }
}
fn leave(channel: tls::Channel, secret: String) {
    tokio::spawn(async move {
        let _ = channel.send("/v1/leave", &(), Some(&secret)).await;
    });
}
impl App {
    pub(crate) async fn devices(self: &Arc<Self>, action: Action) -> Result<Value> {
        use Action::*;
        let mut links = self.links.lock().await;
        links.expire();
        match action {
            Current => return Ok(json!({"active":links.active()})),
            Status => {}
            Preview { enabled, workspace } => {
                drop(links);
                return self.set_preview(enabled, &workspace).await;
            }
            Executor { enabled, workspace } => {
                drop(links);
                return self.set_executor(enabled, &workspace).await;
            }
            Host { name, ip } => {
                if links.config.selected || links.waiting.is_some() {
                    bail!(BUSY)
                }
                if links.server.is_some() {
                    bail!(Invalid("本机已开放连接。"))
                }
                let mut device = Device::new(&name)?;
                let mut next = links.config.clone();
                let (identity, peers, port) = if let Some(h) = next.host.take() {
                    device.id = h.device.id;
                    (
                        h.identity,
                        h.peers,
                        if ip == *h.address.ip() {
                            h.address.port()
                        } else {
                            0
                        },
                    )
                } else {
                    (tls::Identity::create()?, vec![], 0)
                };
                let listener = identity.listen(ip, port).await?;
                if let Some(binding) = next.executor.as_mut() {
                    binding.target.name = device.name.clone();
                }
                next.host = Some(super::Host {
                    device,
                    address: listener.address,
                    identity,
                    peers,
                    enabled: true,
                });
                links.commit(&self.db, next)?;
                links.server = Some(listener.serve(inbound::router(self)));
                links.host_problem = None;
            }
            Invite => {
                let host = links
                    .config
                    .host
                    .as_ref()
                    .filter(|_| links.server.is_some())
                    .ok_or(NO_HOST)?;
                if host.peers.len() >= MAX_PEERS {
                    bail!(Invalid("已达到设备上限，请先移除不用的设备。"))
                }
                if links.pending.is_some() {
                    bail!(Invalid("已有设备等待确认。"))
                }
                let secret = token()?;
                let code = host.identity.contact(host.address).code(&secret);
                let end = Instant::now() + TTL;
                links.invite = Some(Ticket {
                    digest: hash(&secret),
                    end,
                });
                return Ok(json!({"code":code,"expires":expiry(end)}));
            }
            CancelInvite => links.cancel_invite(),
            Approve { id, allow } => {
                let pending = links
                    .pending
                    .as_ref()
                    .filter(|p| p.peer.device.id == id && links.server.is_some())
                    .ok_or(NOT_WAITING)?;
                if allow {
                    let mut next = links.config.clone();
                    let host = next.host.as_mut().ok_or(NO_HOST)?;
                    if host.peers.iter().any(|p| p.device.id == id) {
                        bail!(NOT_WAITING)
                    }
                    host.peers.push(pending.peer.clone());
                    links.commit(&self.db, next)?;
                }
                links.cancel_invite();
            }
            Remove { id } => links.remove(self, &id)?,
            Shutdown => {
                let mut next = links.config.clone();
                if let Some(h) = next.host.as_mut() {
                    h.enabled = false
                }
                links.commit(&self.db, next)?;
                links.cancel_invite();
                links.server.take();
                links.workers.active.clear();
                links.preview.clear_sessions();
                links.seen.clear();
                links.host_problem = None;
            }
            Join { code, name } => return self.request(links, code, name).await,
            Poll => return self.poll_request(links).await,
            CancelJoin => links.cancel_request(),
            Switch { remote } => {
                if remote && (links.config.remote.is_none() || links.server.is_some()) {
                    bail!(BUSY)
                }
                links.cancel_request();
                let mut next = links.config.clone();
                next.selected = remote;
                links.commit(&self.db, next)?;
                self.clock.send_modify(|_| {});
            }
            Forget => {
                links.cancel_request();
                let mut next = links.config.clone();
                let remote = next.remote.take();
                next.selected = false;
                links.commit(&self.db, next)?;
                if let (Some(channel), Some(remote)) = (links.channel.take(), remote) {
                    leave(channel, remote.secret)
                }
                self.clock.send_modify(|_| {});
            }
        }
        Ok(links.snapshot())
    }
    async fn request(
        &self,
        mut state: MutexGuard<'_, Links>,
        code: String,
        name: String,
    ) -> Result<Value> {
        if state.config.remote.is_some() || state.server.is_some() || state.waiting.is_some() {
            bail!(BUSY)
        }
        let (contact, ticket) = tls::Contact::parse(&code)?;
        if state
            .config
            .host
            .as_ref()
            .is_some_and(|h| h.identity.contact(h.address) == contact)
        {
            bail!(Invalid("这是本机的邀请，请在另一台设备上使用。"))
        }
        state.attempt = state.attempt.wrapping_add(1);
        let attempt = state.attempt;
        drop(state);
        let me = Device::new(&name)?;
        let secret = token()?;
        let input = inbound::Application {
            version: PROTOCOL,
            ticket,
            device: me.clone(),
            digest: hash(&secret),
        };
        let channel = contact.open()?;
        let response = channel.send("/v1/request", &input, None).await?;
        let host: Device =
            serde_json::from_value(response["owner"].clone()).map_err(|_| NOT_WAITING)?;
        if !host.valid() {
            bail!(NOT_WAITING)
        }
        let remaining = response["seconds"]
            .as_u64()
            .unwrap_or(0)
            .clamp(1, TTL.as_secs());
        let target = Remote {
            host,
            contact,
            secret,
            me,
        };
        let mut links = self.links.lock().await;
        if links.attempt != attempt || links.server.is_some() || links.config.remote.is_some() {
            leave(channel, target.secret);
            bail!(NOT_WAITING)
        }
        links.waiting = Some(Waiting {
            target,
            channel,
            end: Instant::now() + Duration::from_secs(remaining),
        });
        Ok(links.snapshot())
    }
    async fn poll_request(&self, links: MutexGuard<'_, Links>) -> Result<Value> {
        let wait = links.waiting.as_ref().ok_or(NOT_WAITING)?;
        let (target, channel) = (wait.target.clone(), wait.channel.clone());
        let attempt = links.attempt;
        drop(links);
        let approved = channel
            .send("/v1/approval", &(), Some(&target.secret))
            .await;
        let mut links = self.links.lock().await;
        if links.attempt != attempt || links.waiting.is_none() {
            bail!(NOT_WAITING)
        }
        match approved {
            Ok(Value::Bool(true)) => {
                let mut next = links.config.clone();
                next.remote = Some(target);
                next.selected = true;
                links.commit(&self.db, next)?;
                links.channel = Some(channel);
                links.waiting = None;
                self.clock.send_modify(|_| {});
            }
            Ok(Value::Bool(false)) => {}
            Err(e)
                if e.downcast_ref::<Invalid>()
                    .is_some_and(|v| v.0 == tls::UNAVAILABLE.0) =>
            {
                return Err(e);
            }
            _ => {
                links.waiting = None;
                bail!(Invalid("电脑未允许这次连接，或邀请已过期。"))
            }
        }
        Ok(links.snapshot())
    }
}
