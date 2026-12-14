use super::*;
use std::net::Ipv4Addr;
use tokio::sync::MutexGuard;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ClientPermission {
    Devices,
    Backup,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Action {
    Current,
    CreateLocal {
        name: Option<String>,
    },
    Status,
    SetClientAccess {
        permission: ClientPermission,
        enabled: bool,
    },
    #[cfg(not(target_os = "android"))]
    PythonPackages {
        enabled: bool,
    },
    #[cfg(not(target_os = "android"))]
    NodeRuntime {
        enabled: bool,
    },
    PageChecks {
        enabled: bool,
    },
    AutoChecks {
        enabled: bool,
    },
    #[cfg(not(target_os = "android"))]
    InspectMcp {
        workspace: String,
        path: String,
    },
    #[cfg(not(target_os = "android"))]
    RegisterProgram {
        workspace: String,
        spec: super::programs::Spec,
    },
    #[cfg(not(target_os = "android"))]
    RemoveProgram {
        workspace: String,
        key: String,
    },
    Executor {
        enabled: bool,
        workspace: String,
    },
    #[cfg(not(target_os = "android"))]
    SetWindow {
        workspace: String,
        window: agent_protocol::windows::Kind,
        dns: Option<agent_protocol::inbox::PublicDns>,
        enabled: bool,
        image: Option<String>,
        #[serde(default)]
        erase: bool,
    },
    Preview {
        enabled: bool,
        workspace: String,
    },
    Host {
        name: String,
        ip: Ipv4Addr,
        endpoint: Option<String>,
        replacing: Option<SocketAddrV4>,
    },
    Invite,
    IssueCode {},
    CancelCode {
        id: String,
    },
    CancelInvite,
    Approve {
        id: String,
        allow: bool,
    },
    Remove {
        id: String,
    },
    Rename {
        id: String,
        name: String,
    },
    Shutdown,
    Join {
        code: String,
        name: String,
        confirmed: Option<SocketAddrV4>,
    },
    Poll,
    CancelJoin,
    Switch {
        remote: bool,
    },
    Forget {
        pairing: String,
    },
}
const BUSY: Invalid = Invalid("请先结束当前连接，再添加其他电脑。");
const NOT_WAITING: Invalid = Invalid("本次申请已结束，请重新扫码或粘贴邀请。");

impl Links {
    pub(super) fn remove(&mut self, app: &App, id: &str) -> Result<()> {
        let mut next = self.config.clone();
        let peers = &mut next.host.as_mut().ok_or(NO_HOST)?.peers;
        peers.retain(|p| p.device.id != id);
        self.commit(&app.db, next)?;
        if self.invite.as_ref().and_then(|t| t.issuer.as_deref()) == Some(id)
            || self.pending.as_ref().and_then(|p| p.issuer.as_deref()) == Some(id)
        {
            self.cancel_invite();
        }
        self.seen.remove(id);
        self.workers.active.remove(id);
        self.preview.revoke(id);
        self.windows.revoke(id);
        app.db.withdraw(id)?;
        app.changed();
        app.clock.send_modify(|_| {});
        Ok(())
    }
    pub(super) fn cancel_invite(&mut self) {
        self.invite = None;
        self.pending = None;
    }
    pub(super) fn code_id(&self) -> Option<&str> {
        if let Some(ticket) = self
            .invite
            .as_ref()
            .filter(|t| t.admission == Admission::Direct)
        {
            return Some(&ticket.id);
        }
        self.pending
            .as_ref()
            .filter(|p| p.preapproved)
            .map(|p| p.ticket.as_str())
    }
    pub(super) fn issue(&mut self, admission: Admission, issuer: Option<String>) -> Result<Value> {
        let host = self
            .config
            .host
            .as_ref()
            .filter(|_| self.server.is_some())
            .ok_or(NO_HOST)?;
        if host.peers.len() >= MAX_PEERS {
            bail!(Invalid("已达到设备上限，请先移除不用的设备。"))
        }
        if self.pending.is_some() {
            bail!(Invalid("已有设备正在连接，请先完成或取消这次连接。"))
        }
        let secret = token()?;
        let id = new_id();
        let code = host.contact().code(&secret);
        let end = Instant::now() + TTL;
        self.invite = Some(Ticket {
            id: id.clone(),
            issuer,
            digest: hash(&secret),
            end,
            admission,
        });
        Ok(json!({"id":id,"code":code,"expires":expiry(end)}))
    }
    pub(super) fn accept_pending(&mut self, db: &Store) -> Result<()> {
        let peer = self.pending.as_ref().ok_or(NOT_WAITING)?.peer.clone();
        let mut next = self.config.clone();
        let host = next.host.as_mut().ok_or(NO_HOST)?;
        if host.peers.len() >= MAX_PEERS || host.peers.iter().any(|p| p.device.id == peer.device.id)
        {
            bail!(NOT_WAITING)
        }
        host.peers.push(peer);
        self.commit(db, next)?;
        self.cancel_invite();
        Ok(())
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
            Current => {
                return Ok(json!({"active":links.active(),
                "local":links.config.local_workspace || links.config.host.is_some(),
                "pairing":links.config.remote.as_ref().map(|r| &r.me.id)}));
            }
            CreateLocal { name } => {
                if cfg!(target_os = "android") || links.has_remote() || links.waiting.is_some() {
                    bail!(Invalid("请先加入自己的主设备。"));
                }
                let mut next = links.config.clone();
                if let Some(name) = name {
                    next.local_device.name = Device::new(&name)?.name;
                }
                next.local_workspace = true;
                links.commit(&self.db, next)?;
                return Ok(json!(true));
            }
            Status => {}
            SetClientAccess {
                permission,
                enabled,
            } => {
                if cfg!(target_os = "android") || links.config.selected || links.server.is_none() {
                    bail!(Invalid("请在主设备上设置已连接设备的权限。"))
                }
                let mut next = links.config.clone();
                match permission {
                    ClientPermission::Devices => next.client_access.devices = enabled,
                    ClientPermission::Backup => next.client_access.backup = enabled,
                }
                links.commit(&self.db, next)?;
                if !links.config.client_access.devices
                    && (links.invite.as_ref().is_some_and(|t| t.issuer.is_some())
                        || links.pending.as_ref().is_some_and(|p| p.issuer.is_some()))
                {
                    links.cancel_invite();
                }
                self.changed();
            }
            #[cfg(not(target_os = "android"))]
            SetWindow {
                workspace,
                window,
                enabled,
                image,
                dns,
                erase,
            } => {
                drop(links);
                return self
                    .set_window(workspace, window, enabled, image, erase, dns)
                    .await;
            }
            Preview { enabled, workspace } => {
                drop(links);
                return self.set_preview(enabled, &workspace).await;
            }
            #[cfg(not(target_os = "android"))]
            PythonPackages { enabled } => {
                if enabled && links.check_permit().is_none() {
                    bail!(Invalid("请先在主设备开启隔离区自动验证。"))
                }
                links.packages.set(enabled, self.db.public_dns()?)?;
            }
            #[cfg(not(target_os = "android"))]
            NodeRuntime { enabled } => {
                if enabled && links.check_permit().is_none() {
                    bail!(Invalid("请先在主设备开启隔离区自动验证。"))
                }
                links.node.set(enabled, self.db.public_dns()?)?;
                self.changed();
            }
            PageChecks { enabled } => {
                if enabled
                    && (cfg!(target_os = "android")
                        || links.config.selected
                        || !links.preview.ready())
                {
                    bail!(Invalid("请在主设备上开启独立网页预览。"));
                }
                let mut next = links.config.clone();
                next.page_checks = enabled.then(new_id);
                links.commit(&self.db, next)?;
                self.changed();
            }
            AutoChecks { enabled } => {
                if links.config.selected
                    || cfg!(target_os = "android")
                    || (enabled
                        && (links.executor_status()["ready"] != true
                            || !links
                                .workers
                                .verified
                                .as_ref()
                                .is_some_and(|b| b.target.python())))
                {
                    bail!(Invalid("请在主设备开启本机隔离计算，等检查完成再试。"))
                }
                let mut next = links.config.clone();
                next.auto_checks = enabled;
                links.commit(&self.db, next)?;
                links.workers.revision = links.workers.revision.wrapping_add(1);
                self.changed();
            }
            #[cfg(not(target_os = "android"))]
            InspectMcp { workspace, path } => {
                if links.workspace_id().unwrap_or_default() != workspace
                    || !(links.config.selected
                        || links.config.local_workspace
                        || links.config.host.is_some())
                {
                    bail!(Invalid("请在本机进入工作空间后再接入工具。"));
                }
                drop(links);
                return super::mcp::discover(path).await;
            }
            #[cfg(not(target_os = "android"))]
            RegisterProgram { workspace, spec } => {
                drop(links);
                return self.register_program(workspace, Some(spec), None).await;
            }
            #[cfg(not(target_os = "android"))]
            RemoveProgram { workspace, key } => {
                drop(links);
                return self.register_program(workspace, None, Some(key)).await;
            }
            Executor { enabled, workspace } => {
                drop(links);
                return self.set_executor(enabled, &workspace).await;
            }
            Host {
                name,
                ip,
                endpoint,
                replacing,
            } => {
                if cfg!(target_os = "android") {
                    bail!(Invalid("手机只能连接电脑或服务器上的主设备。"))
                }
                if links.config.selected || links.waiting.is_some() {
                    bail!(BUSY)
                }
                let previous = links
                    .config
                    .host
                    .as_ref()
                    .filter(|_| links.server.is_some());
                if previous.map(|h| h.endpoint.unwrap_or(h.address)) != replacing {
                    bail!(Invalid("当前连接地址已改变，请检查后再试。"))
                }
                let old_address = previous.map(|h| h.address);
                let endpoint = endpoint
                    .map(|s| s.trim().parse::<SocketAddrV4>())
                    .transpose()
                    .map_err(|_| Invalid("请填写完整的 IPv4 地址和设备端口。"))?;
                let mut device = Device::new(&name)?;
                let mut next = links.config.clone();
                device.id.clone_from(&next.local_device.id);
                let (identity, peers, port) = if let Some(h) = next.host.take() {
                    device.id = h.device.id;
                    (
                        h.identity,
                        h.peers,
                        if h.endpoint.is_none() && ip == *h.address.ip() {
                            h.address.port()
                        } else {
                            0
                        },
                    )
                } else {
                    (tls::Identity::create()?, vec![], 0)
                };
                let port = endpoint.map_or(port, |addr| addr.port());
                // Keep the old listener alive until both the new bind and
                // the configuration write have succeeded. An advertised
                // address change alone does not require a port rebind.
                let bind = SocketAddrV4::new(ip, port);
                let listener = if old_address == Some(bind) {
                    network::check(&network::interfaces(), ip, port, endpoint)?;
                    None
                } else {
                    Some(identity.listen(ip, port, endpoint).await?)
                };
                if let Some(binding) = next.executor.as_mut() {
                    binding.target.name = device.name.clone();
                }
                next.host = Some(super::Host {
                    device,
                    address: listener.as_ref().map_or(bind, |l| l.address),
                    endpoint,
                    identity,
                    peers,
                    enabled: true,
                });
                links.commit(&self.db, next)?;
                if replacing.is_some() {
                    links.cancel_invite();
                }
                if let Some(listener) = listener {
                    links.server = Some(listener.serve(inbound::router(self)));
                }
                links.host_problem = None;
            }
            Invite => return links.issue(Admission::Review, None),
            IssueCode {} => return links.issue(Admission::Direct, None),
            CancelCode { id } => {
                if links.code_id() == Some(&id) {
                    links.cancel_invite()
                }
            }
            CancelInvite => {
                if links.code_id().is_none() {
                    links.cancel_invite()
                }
            }
            Approve { id, allow } => {
                links
                    .pending
                    .as_ref()
                    .filter(|p| !p.preapproved && p.peer.device.id == id && links.server.is_some())
                    .ok_or(NOT_WAITING)?;
                if allow {
                    links.accept_pending(&self.db)?;
                } else {
                    links.cancel_invite();
                }
            }
            Remove { id } => {
                if links.config.selected || !links.has_peer(&id) {
                    bail!(Invalid("找不到这台设备。"))
                }
                links.remove(self, &id)?
            }
            Rename { id, name } => links.rename(self, &id, &name)?,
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
                links.windows.clear_sessions();
                links.seen.clear();
                links.host_problem = None;
            }
            Join {
                code,
                name,
                confirmed,
            } => return self.request(links, code, name, confirmed).await,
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
            Forget { pairing } => {
                if links
                    .config
                    .remote
                    .as_ref()
                    .is_none_or(|r| r.me.id != pairing)
                {
                    bail!(proxy::STALE)
                }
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
        confirmed: Option<SocketAddrV4>,
    ) -> Result<Value> {
        if state.config.remote.is_some() || state.server.is_some() || state.waiting.is_some() {
            bail!(BUSY)
        }
        let (contact, ticket) = tls::Contact::parse(&code)?;
        if (network::public(*contact.address.ip()) || confirmed.is_some())
            && confirmed != Some(contact.address)
        {
            bail!(Invalid("请先核对连接码中的主设备地址。"))
        }
        if state
            .config
            .host
            .as_ref()
            .is_some_and(|h| h.identity.same_host(&contact))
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
            preapproved: response["preapproved"] == true,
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
