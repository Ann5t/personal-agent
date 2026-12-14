//! Display names are editable. Pairing, leases and approvals are keyed by device ID.
use super::*;
use anyhow::ensure;

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Roles {
    python: bool,
    #[serde(default)]
    tools: bool,
    preview: bool,
    #[serde(default)]
    browser: bool,
    #[serde(default)]
    desktop: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Presence {
    version: String,
    roles: Roles,
}

impl Links {
    pub(super) fn local_device(&self) -> &Device {
        if self.config.selected
            && let Some(remote) = &self.config.remote
        {
            return &remote.me;
        }
        self.config
            .host
            .as_ref()
            .map_or(&self.config.local_device, |h| &h.device)
    }

    fn roles(&self) -> Roles {
        Roles {
            python: self
                .config
                .executor
                .as_ref()
                .is_some_and(|b| b.target.python()),
            tools: self
                .config
                .executor
                .as_ref()
                .is_some_and(|b| !b.target.tools.is_empty()),
            preview: self.config.page_preview,
            browser: self
                .config
                .windows
                .get(&agent_protocol::windows::Kind::Browser)
                .is_some_and(|p| p.enabled),
            desktop: self
                .config
                .windows
                .get(&agent_protocol::windows::Kind::Desktop)
                .is_some_and(|p| p.enabled),
        }
    }

    pub(super) fn display_name(&self, device: &Device) -> String {
        let Some(host) = &self.config.host else {
            return device.name.clone();
        };
        let same = std::iter::once(&host.device)
            .chain(host.peers.iter().map(|p| &p.device))
            .any(|d| d.id != device.id && d.name == device.name);
        if !same {
            return device.name.clone();
        }
        // Leave room within the execution target's 40-character limit.
        format!(
            "{} · {}",
            device.name.chars().take(31).collect::<String>(),
            &device.id[..6]
        )
    }

    pub(super) fn primary_row(&self) -> Value {
        let device = self.local_device();
        let roles = self.roles();
        let ready = self.workers.verified.is_some() || self.preview.ready() || self.windows.ready();
        json!({"device":device,"label":self.display_name(device),"online":true,
            "executor":roles.python || roles.tools || roles.preview || roles.browser || roles.desktop, "roles":roles, "ready":ready})
    }

    pub(super) fn peer_rows(&self, host: &Host) -> Vec<Value> {
        host.peers.iter().map(|p| {
            let id = &p.device.id;
            let online = self.server.is_some() && self.seen.get(id).is_some_and(|seen|seen.elapsed() < Duration::from_secs(35));
            let ready = online && (self.compute_available(id) || self.preview.available(id) || self.windows.available(id));
            json!({"device":p.device, "label":self.display_name(&p.device),"since":p.since,
                "online":online,"executor":p.roles.python || p.roles.tools || p.roles.preview || p.roles.browser || p.roles.desktop || ready,"roles":p.roles,"ready":ready})
        }).collect()
    }

    pub(super) fn directory(&self, caller: &str) -> Result<Value> {
        let host = self.config.host.as_ref().ok_or(NO_HOST)?;
        Ok(
            json!({"primary":self.primary_row(),"peers":self.peer_rows(host),
            "self_id":caller, "access":self.config.client_access, "code_id":self.code_id()}),
        )
    }

    pub(super) fn rename(&mut self, app: &App, id: &str, name: &str) -> Result<()> {
        ensure!(!self.config.selected, proxy::STALE);
        let mut next = self.config.clone();
        let missing = Invalid("找不到这台设备，请刷新设备列表。");
        let device = match &mut next.host {
            Some(host) if host.device.id == id => &mut host.device,
            Some(host) => {
                &mut host
                    .peers
                    .iter_mut()
                    .find(|p| p.device.id == id)
                    .ok_or(missing)?
                    .device
            }
            None if next.local_device.id == id => &mut next.local_device,
            None => bail!(missing),
        };
        device.name = name.trim().to_string();
        ensure!(
            device.valid(),
            Invalid("设备名请填写 1 到 40 个字，不能包含控制字符。")
        );
        if let Some(binding) = next.executor.as_mut().filter(|b| b.target.id == id) {
            binding.target.name.clone_from(&device.name);
        }
        self.commit(&app.db, next)?;
        app.changed();
        Ok(())
    }

    // Only the authenticated device can report its settings. A role is never
    // sufficient for scheduling a job: that still requires a live, verified worker.
    pub(super) fn record_presence(
        &mut self,
        db: &Store,
        id: &str,
        update: Presence,
    ) -> Result<Value> {
        let mut next = self.config.clone();
        let host = next.host.as_mut().ok_or(NO_HOST)?;
        let peer = host
            .peers
            .iter_mut()
            .find(|p| p.device.id == id)
            .ok_or(tls::REVOKED)?;
        if peer.device.version != update.version || peer.roles != update.roles {
            peer.device.version = update.version;
            ensure!(
                peer.device.valid() && !peer.device.version.is_empty(),
                tls::REVOKED
            );
            peer.roles = update.roles;
            self.commit(db, next)?;
        }
        let host = self.config.host.as_ref().ok_or(NO_HOST)?;
        let me = host
            .peers
            .iter()
            .find(|p| p.device.id == id)
            .ok_or(tls::REVOKED)?;
        Ok(json!({"host":host.device,"me":me.device}))
    }
}

impl App {
    pub(super) fn start_presence(self: &Arc<Self>) {
        let owner = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                let Some(app) = owner.upgrade() else { return };
                let (notify, request) = {
                    let links = app.links.lock().await;
                    (
                        links.presence_changed.clone(),
                        links.connection().map(|c| {
                            (
                                c,
                                Presence {
                                    version: VERSION.to_owned(),
                                    roles: links.roles(),
                                },
                            )
                        }),
                    )
                };
                if let Some((link, request)) = request
                    && let Ok(reply) = link
                        .channel
                        .send("/v1/presence", &request, Some(&link.target.secret))
                        .await
                {
                    let _ = app.refresh_names(&link.target, reply).await;
                }
                drop(app);
                tokio::select! {
                    _=notify.notified()=>{},
                    _=tokio::time::sleep(Duration::from_secs(15))=>{},
                }
            }
        });
    }

    async fn refresh_names(&self, prior: &Remote, reply: Value) -> Result<()> {
        let mut links = self.links.lock().await;
        let mut next = links.config.clone();
        let remote = next
            .remote
            .as_mut()
            .filter(|r| r.secret == prior.secret)
            .ok_or(proxy::STALE)?;
        let host: Device = serde_json::from_value(reply["host"].clone())?;
        let me: Device = serde_json::from_value(reply["me"].clone())?;
        ensure!(
            host.valid() && me.valid() && host.id == remote.host.id && me.id == remote.me.id,
            proxy::STALE
        );
        if remote.host != host || remote.me.name != me.name {
            remote.host = host;
            remote.me.name = me.name;
            if let Some(binding) = next
                .executor
                .as_mut()
                .filter(|b| b.target.id == remote.me.id)
            {
                binding.target.name.clone_from(&remote.me.name);
            }
            links.commit(&self.db, next)?;
        }
        Ok(())
    }
}
