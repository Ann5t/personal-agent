//! A host owns its identity and grants each device separate credentials.
//! Every paired device can manage shared settings. Host configuration stays local.
mod control;
mod inbound;
mod jobs;
mod network;
pub(crate) mod preview;
mod proxy;
mod tls;
#[cfg(not(target_os = "android"))]
mod worker;

use crate::App;
use agent_domain::Invalid;
use agent_protocol::{VERSION, new_id, now_ms};
use agent_storage::Store;
use anyhow::{Result, bail};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    net::SocketAddrV4,
    sync::Arc,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;

pub(super) use control::Action;
const PROTOCOL: u32 = 1;
const TTL: Duration = Duration::from_secs(300);
const NO_HOST: Invalid = Invalid("请先在电脑上打开设备连接。");
const MAX_PEERS: usize = 32;

pub(super) fn access_lost(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<Invalid>()
        .is_some_and(|e| e.0 == proxy::STALE.0 || e.0 == tls::REVOKED.0)
}
pub(super) fn pairing_revoked(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<Invalid>()
        .is_some_and(|e| e.0 == tls::REVOKED.0)
}

#[derive(Debug)]
pub(super) struct RemoteError(pub String);
impl std::fmt::Display for RemoteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for RemoteError {}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Device {
    id: String,
    name: String,
    platform: String,
    architecture: String,
    version: String,
}
impl Device {
    fn new(name: &str) -> Result<Self> {
        let me = Self {
            id: new_id(),
            name: name.trim().to_string(),
            platform: std::env::consts::OS.to_owned(),
            architecture: std::env::consts::ARCH.to_owned(),
            version: VERSION.to_owned(),
        };
        if !me.valid() {
            bail!(Invalid("设备名请填写 1 到 40 个字。"))
        }
        Ok(me)
    }
    fn valid(&self) -> bool {
        !self.name.trim().is_empty()
            && self.name.chars().count() <= 40
            && !self.name.chars().any(|ch| {
                ch.is_control() || matches!(ch,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            })
            && self.id.len() == 36
            && self.id.bytes().all(|c| c == b'-' || c.is_ascii_hexdigit())
            && [&self.platform, &self.architecture, &self.version]
                .iter()
                .all(|s| {
                    s.len() <= 40
                        && s.bytes().all(|c| {
                            c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-' | b'+')
                        })
                })
    }
}

fn token() -> Result<String> {
    let mut bytes = [0; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| Invalid("无法生成临时邀请，请重试。"))?;
    Ok(B64.encode(bytes))
}
fn hash(key: &str) -> [u8; 32] {
    Sha256::digest(key.as_bytes()).into()
}
fn digits(digest: &[u8; 32]) -> String {
    format!(
        "{:06}",
        u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]) % 1_000_000
    )
}
#[derive(Clone, Serialize, Deserialize)]
struct Peer {
    device: Device,
    digest: [u8; 32],
    since: i64,
}
#[derive(Clone, Serialize, Deserialize)]
struct Host {
    device: Device,
    address: SocketAddrV4,
    #[serde(default)]
    endpoint: Option<SocketAddrV4>,
    identity: tls::Identity,
    peers: Vec<Peer>,
    enabled: bool,
}
impl Host {
    fn contact(&self) -> tls::Contact {
        self.identity.contact(self.endpoint.unwrap_or(self.address))
    }
}
#[derive(Clone, Serialize, Deserialize)]
struct Remote {
    contact: tls::Contact,
    host: Device,
    me: Device,
    secret: String,
}
// These switches apply equally to all paired clients. They are never supplied
// by a joining device or encoded in an invitation.
#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
struct ClientAccess {
    devices: bool,
    backup: bool,
}
#[derive(Clone, Serialize, Deserialize, Default)]
struct Config {
    // Creating the local workspace does not open any network listeners.
    #[serde(default)]
    local_workspace: bool,
    #[serde(default)]
    client_access: ClientAccess,
    #[serde(default)]
    page_preview: bool,
    #[serde(default)]
    executor: Option<jobs::Binding>,
    host: Option<Host>,
    remote: Option<Remote>,
    selected: bool,
}
struct Ticket {
    id: String,
    issuer: Option<String>,
    digest: [u8; 32],
    end: Instant,
    admission: Admission,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Admission {
    Review,
    Direct,
}
struct Pending {
    ticket: String,
    issuer: Option<String>,
    peer: Peer,
    end: Instant,
    preapproved: bool,
}
struct Waiting {
    preapproved: bool,
    target: Remote,
    channel: tls::Channel,
    end: Instant,
}
#[derive(Clone)]
struct Connection {
    target: Remote,
    channel: tls::Channel,
}
pub(super) struct Links {
    preview: preview::State,
    workers: jobs::Workers,
    config: Config,
    server: Option<tls::Server>,
    invite: Option<Ticket>,
    pending: Option<Pending>,
    waiting: Option<Waiting>,
    channel: Option<tls::Channel>,
    seen: HashMap<String, Instant>,
    host_problem: Option<String>,
    attempt: u64,
}

fn expiry(end: Instant) -> i64 {
    now_ms() + end.saturating_duration_since(Instant::now()).as_millis() as i64
}

impl Links {
    pub(super) fn load(db: &Store) -> Result<Self> {
        let mut config = db.device_settings::<Config>()?.unwrap_or_default();
        if let Some(host) = config.host.as_mut() {
            host.device.version = VERSION.to_owned()
        }
        let channel = config
            .remote
            .as_ref()
            .map(|r| r.contact.open())
            .transpose()?;
        Ok(Self {
            workers: jobs::Workers::default(),
            preview: preview::State::default(),
            config,
            server: None,
            invite: None,
            pending: None,
            waiting: None,
            channel,
            seen: HashMap::new(),
            host_problem: None,
            attempt: 0,
        })
    }
    fn commit(&mut self, db: &Store, mut config: Config) -> Result<()> {
        if config.selected != self.config.selected {
            config.executor = None;
            config.page_preview = false;
        }
        db.save_device_settings(&config, config.client_access != self.config.client_access)?;
        if self.config.page_preview && !config.page_preview {
            self.stop_preview_worker();
        }
        if config.selected != self.config.selected {
            self.preview = preview::State::default();
        }
        if let Some(old) = self
            .config
            .executor
            .as_ref()
            .filter(|old| config.executor.as_ref() != Some(old))
        {
            self.withdraw_worker(db, old);
            self.workers.verified = None;
            self.workers.problem = None;
        }
        self.config = config;
        Ok(())
    }
    fn connection(&self) -> Option<Connection> {
        if !self.config.selected {
            return None;
        }
        Some(Connection {
            target: self.config.remote.clone()?,
            channel: self.channel.clone()?,
        })
    }
    pub(crate) fn has_remote(&self) -> bool {
        self.config.selected
    }
    // A restore must not silently disclose the imported project history
    // to devices that were paired with the destination beforehand.
    pub(super) fn has_peers(&self) -> bool {
        self.config
            .host
            .as_ref()
            .is_some_and(|host| !host.peers.is_empty())
    }
    pub(crate) fn workspace_id(&self) -> Option<&str> {
        self.active().map(|d| d.id.as_str())
    }
    fn active(&self) -> Option<&Device> {
        self.config
            .remote
            .as_ref()
            .filter(|_| self.config.selected)
            .map(|r| &r.host)
    }
    fn expire(&mut self) {
        let now = Instant::now();
        if self.invite.as_ref().is_some_and(|i| i.end <= now) {
            self.invite = None
        }
        if self.pending.as_ref().is_some_and(|i| i.end <= now) {
            self.pending = None
        }
        if self.waiting.as_ref().is_some_and(|i| i.end <= now) {
            self.waiting = None
        }
    }
    fn snapshot(&mut self) -> Value {
        self.expire();
        let host=self.config.host.as_ref().map(|h|{
            let peers = h.peers.iter().map(|p| {
                let id = &p.device.id;
                let online = self.server.is_some() && self.seen.get(id).is_some_and(|seen| seen.elapsed() < Duration::from_secs(35));
                let executor = online && (self.compute_available(id) || self.preview.available(id));
                json!({"device":p.device,"since":p.since,"online":online,"executor":executor})
            }).collect::<Vec<_>>();
            json!({"enabled":self.server.is_some(),"device":h.device,"address":h.address,"endpoint":h.endpoint,
            "problem":self.host_problem,"peers":peers,"access":self.config.client_access,
            "expires":self.invite.as_ref().filter(|t|t.admission==Admission::Review).map(|t|expiry(t.end)),
            "code_id":self.code_id(),
            "pending":self.pending.as_ref().filter(|p|!p.preapproved).map(|p|json!({"device":p.peer.device,
                "digits":digits(&p.peer.digest),"expires":expiry(p.end)}))})
        });
        let waiting=self.waiting.as_ref().map(|w|json!({"device":w.target.host,"digits":digits(&hash(&w.target.secret)),"expires":expiry(w.end),"preapproved":w.preapproved}));
        let networks = network::interfaces();
        json!({"active":self.active(),"remote":self.config.remote.as_ref().map(|r|&r.host),
              "executor":self.executor_status(),
              "preview":self.preview_status(),
              "host":host,"waiting":waiting,
              "addresses":networks.local,"public_interfaces":networks.public,"default_port":network::DEFAULT_PORT,
              "platform":std::env::consts::OS,"architecture":std::env::consts::ARCH,"version":VERSION})
    }
    pub(crate) fn has_peer(&self, id: &str) -> bool {
        self.config
            .host
            .as_ref()
            .is_some_and(|host| host.peers.iter().any(|p| p.device.id == id))
    }
    fn authenticate(&mut self, key: &str) -> Option<String> {
        if self.server.is_none() || key.len() != 43 {
            return None;
        }
        let digest = hash(key);
        let id = self
            .config
            .host
            .as_ref()?
            .peers
            .iter()
            .find(|p| bool::from(p.digest.ct_eq(&digest)))?
            .device
            .id
            .clone();
        self.seen.insert(id.clone(), Instant::now());
        Some(id)
    }
}
impl App {
    pub(super) async fn resume_host(self: &Arc<Self>) {
        if cfg!(target_os = "android") {
            return;
        }
        let mut links = self.links.lock().await;
        let Some(h) = links
            .config
            .host
            .as_ref()
            .filter(|h| h.enabled && !links.config.selected)
        else {
            return;
        };
        match h
            .identity
            .listen(*h.address.ip(), h.address.port(), h.endpoint)
            .await
        {
            Ok(listener) => links.server = Some(listener.serve(inbound::router(self))),
            Err(_) => {
                links.host_problem = Some("原网络地址不可用，请重新打开连接或选择地址。".into())
            }
        }
    }
}
