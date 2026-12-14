//! A paired connection carries only user-approved inputs and transient
//! screenshots. No disk paths, cookies, keystroke logs or model permissions
//! are stored on or supplied by the coordinating machine.
mod assist;
mod broker;
#[cfg(test)]
mod tests;
#[cfg(not(target_os = "android"))]
mod worker;
use super::{App, Links, tls};
use agent_domain::Invalid;
use agent_protocol::{
    new_id,
    windows::{Frame, Kind, Operation, Receipt, Step},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashMap, time::Instant};
#[cfg(not(target_os = "android"))]
pub(super) use worker::launch;

const LOCAL: &str = "local";
const STALE: Invalid = Invalid("画面或控制权已变化，请核对最新画面。旧操作不会重试。");
const GONE: Invalid = Invalid("独立窗口已关闭或执行端离线。请返回列表重新查看。");
const PRIVATE: Invalid = Invalid("正在接管或处理隐私信息。交还并核对新画面后再请助手查看。");

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Profile {
    generation: String,
    folder: String,
    pub(super) enabled: bool,
    dns: agent_protocol::inbox::PublicDns,
}
pub(super) type Profiles = HashMap<Kind, Profile>;

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    List,
    Start {
        offer: String,
        viewer: String,
    },
    View {
        session: String,
        viewer: String,
        #[serde(default)]
        known: u64,
    },
    Leave {
        session: String,
        viewer: String,
    },
    Control {
        session: String,
        viewer: String,
        revision: u64,
        change: Change,
    },
    Suggest {
        request: Box<assist::Suggestion>,
    },
    Heartbeat {
        window: Kind,
        instance: String,
        receipt: Option<Receipt>,
    },
    Remove {
        window: Kind,
        instance: String,
    },
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    Take,
    Give,
    End,
    Input { operation: Operation },
    Allow { nonce: String },
    Decline { nonce: String },
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state")]
enum Response {
    Idle,
    Hold,
    Work { step: Step },
}

#[derive(Default)]
pub(super) struct State {
    broker: broker::Broker,
    #[cfg(not(target_os = "android"))]
    locks: HashMap<Kind, std::sync::Arc<tokio::sync::Mutex<()>>>,
    local: HashMap<Kind, String>,
    problem: HashMap<Kind, &'static str>,
}
impl State {
    pub(super) fn reset(&mut self) {
        self.clear_sessions();
        self.local.clear();
        self.problem.clear();
    }
    pub(super) fn ready(&self) -> bool {
        !self.local.is_empty()
    }
    pub(super) fn available(&self, actor: &str) -> bool {
        self.broker.available(actor)
    }
    pub(super) fn revoke(&mut self, id: &str) {
        self.broker.revoke(id)
    }
    pub(super) fn clear_sessions(&mut self) {
        self.broker = broker::Broker::default()
    }
}

impl Links {
    pub(super) fn window_status(&self) -> Value {
        let one = |kind: Kind| {
            let p = self.config.windows.get(&kind);
            json!({"enabled":p.is_some_and(|p|p.enabled),"saved":p.is_some(),"dns":p.map(|p|p.dns),"ready":self.windows.local.contains_key(&kind),"problem":self.windows.problem.get(&kind)})
        };
        json!({"browser":one(Kind::Browser),"desktop":one(Kind::Desktop)})
    }
    pub(super) fn windows_changed(&mut self, next: &Profiles) {
        for kind in [Kind::Browser, Kind::Desktop] {
            if next.get(&kind) != self.config.windows.get(&kind) {
                self.windows.problem.remove(&kind);
                if let Some(instance) = self.windows.local.remove(&kind) {
                    if let Some(conn) = self.connection() {
                        tokio::spawn(async move {
                            let data = json!({"op":"window","input":Request::Remove{window:kind,instance}});
                            let _ = conn
                                .channel
                                .send("/v1/command", &data, Some(&conn.target.secret))
                                .await;
                        });
                    } else {
                        self.windows.broker.remove(LOCAL, kind, &instance)
                    }
                }
            }
        }
    }
    fn window_device(
        &self,
        actor: &str,
        kind: Kind,
        instance: &str,
    ) -> Result<(String, String, String)> {
        let d = if actor == LOCAL {
            ensure!(
                self.windows.local.get(&kind).is_some_and(|v| v == instance),
                GONE
            );
            self.local_device()
        } else {
            &self
                .config
                .host
                .as_ref()
                .ok_or(tls::REVOKED)?
                .peers
                .iter()
                .find(|x| x.device.id == actor)
                .ok_or(tls::REVOKED)?
                .device
        };
        ensure!(matches!(d.platform.as_str(), "windows" | "linux"), GONE);
        Ok((self.display_name(d), d.platform.clone(), d.id.clone()))
    }
}
fn public_url(url: &str) -> bool {
    let Ok(u) = url::Url::parse(url) else {
        return false;
    };
    u.scheme() == "https"
        && u.username().is_empty()
        && u.password().is_none()
        && u.port_or_known_default() == Some(443)
        && !url.contains('\\')
        && u.domain().is_some_and(|d| {
            agent_domain::inbox::documents::public_page(&format!("https://{d}/")).is_some()
        })
}
fn valid_input(frame: &Frame, kind: Kind, op: &Operation) -> bool {
    frame.allows(kind, op) && (!matches!(op,Operation::Open{url} if !public_url(url)))
}
fn hash(frame: &Frame) -> String {
    agent_domain::digest(
        format!(
            "{}-{}-{}-{}-{}",
            frame.width, frame.height, frame.private, frame.site, frame.image
        )
        .as_bytes(),
    )
}

impl App {
    pub(crate) async fn window(&self, secret: Option<&str>, input: Request) -> Result<Value> {
        let mut links = self.links.lock().await;
        ensure!(!links.config.selected, super::proxy::STALE);
        let actor = match secret {
            Some(s) => links.authenticate(s).ok_or(tls::REVOKED)?,
            None => LOCAL.into(),
        };
        let now = Instant::now();
        links.windows.broker.expire(now);
        match input {
            Request::Heartbeat {
                window,
                instance,
                receipt,
            } => {
                ensure!(instance.len() == 36, GONE);
                let device = links.window_device(&actor, window, &instance)?;
                let response = links
                    .windows
                    .broker
                    .heartbeat(actor, window, instance, device, receipt, now)?;
                Ok(serde_json::to_value(response)?)
            }
            Request::Remove { window, instance } => {
                links.windows.broker.remove(&actor, window, &instance);
                Ok(Value::Null)
            }
            Request::List => Ok(links.windows.broker.list()),
            Request::Leave { session, viewer } => {
                links.windows.broker.leave(&actor, viewer, &session);
                Ok(Value::Null)
            }
            Request::Suggest { request } => self.ask_window(&mut links, &actor, *request, now),
            Request::Start { offer, viewer } => {
                links.windows.broker.start(&actor, viewer, offer, now)
            }
            Request::View {
                session,
                viewer,
                known,
            } => links
                .windows
                .broker
                .view(&actor, viewer, &session, known, now),
            Request::Control {
                session,
                viewer,
                revision,
                change,
            } => links
                .windows
                .broker
                .control(&actor, viewer, &session, revision, change, now),
        }
    }
}
