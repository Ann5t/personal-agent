//! Screenshots and input are routed through the same pinned channel as chat.
//! Only a local device setting can opt a computer in as a browser worker.
mod broker;
#[cfg(test)]
mod tests;
#[cfg(not(target_os = "android"))]
mod worker;
#[cfg(not(target_os = "android"))]
pub(super) use worker::launch;

use super::{App, Links, tls};
use agent_domain::{Invalid, digest};
use agent_protocol::preview::{Action, Frame, Source};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Instant;

const LOCAL: &str = "local";
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Options {
        source: Source,
    },
    Begin {
        source: Source,
        ticket: String,
        target: String,
    },
    View {
        id: String,
        viewer: String,
        #[serde(default)]
        known: u64,
    },
    Leave {
        id: String,
        viewer: String,
    },
    End {
        id: String,
    },
    Control {
        id: String,
        viewer: String,
        revision: u64,
        change: Change,
    },
    Retire {
        instance: String,
    },
    Feedback {
        instance: String,
        receipt: Option<Receipt>,
    },
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    Take,
    Give,
    Input { operation: Action },
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    id: String,
    seq: u64,
    failed: bool,
    frame: Option<Frame>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Work {
    id: String,
    seq: u64,
    action: Action,
}
#[derive(Default)]
pub(super) struct State {
    broker: broker::Broker,
    ready: Option<String>,
    problem: Option<&'static str>,
    #[cfg(not(target_os = "android"))]
    attempt: u64,
}
impl State {
    pub(super) fn revoke(&mut self, actor: &str) {
        self.broker.revoke(actor)
    }
    pub(super) fn clear_sessions(&mut self) {
        self.broker = broker::Broker::default()
    }
}
impl Links {
    pub(super) fn stop_preview_worker(&mut self) {
        let Some(instance) = self.preview.ready.take() else {
            return;
        };
        if let Some(conn) = self.connection() {
            tokio::spawn(async move {
                let data = json!({"op":"preview","input":Request::Retire{instance}});
                let _ = conn
                    .channel
                    .send("/v1/command", &data, Some(&conn.target.secret))
                    .await;
            });
        } else {
            self.preview.broker.retire(LOCAL, instance, Instant::now());
        }
    }
    pub(super) fn preview_status(&self) -> Value {
        json!({"enabled":self.config.page_preview,"ready":self.preview.ready.is_some(),"problem":self.preview.problem})
    }
    fn preview_device(&self, actor: &str, instance: &str) -> Result<(String, String)> {
        if actor == LOCAL {
            ensure!(
                self.config.page_preview && self.preview.ready.as_deref() == Some(instance),
                Invalid("本机没有启用网页预览。")
            );
            let name = self
                .config
                .host
                .as_ref()
                .map(|h| h.device.name.clone())
                .unwrap_or_else(|| "这台电脑".into());
            return Ok((name, std::env::consts::OS.to_string()));
        }
        let d = &self
            .config
            .host
            .as_ref()
            .ok_or(tls::REVOKED)?
            .peers
            .iter()
            .find(|p| p.device.id == actor)
            .ok_or(tls::REVOKED)?
            .device;
        ensure!(
            matches!(d.platform.as_str(), "linux" | "windows"),
            tls::REVOKED
        );
        Ok((d.name.clone(), d.platform.clone()))
    }
}

impl App {
    pub(crate) async fn preview(&self, secret: Option<&str>, input: Request) -> Result<Value> {
        let mut links = self.links.lock().await;
        ensure!(!links.config.selected, super::proxy::STALE);
        let actor = match secret {
            Some(secret) => links.authenticate(secret).ok_or(tls::REVOKED)?,
            None => LOCAL.to_owned(),
        };
        let now = Instant::now();
        links.preview.broker.expire(now);
        let source_key = |source: &Source| -> Result<(String, String, String)> {
            let (title, html) = self.db.preview_source(source)?;
            let key = digest(&serde_json::to_vec(&(
                source,
                &title,
                digest(html.as_bytes()),
            ))?);
            Ok((title, key, html))
        };
        match input {
            Request::Options { source } => {
                let (title, key, _) = source_key(&source)?;
                Ok(links.preview.broker.options(&actor, title, key, now))
            }
            Request::Begin {
                source,
                ticket,
                target,
            } => {
                let frozen = source_key(&source)?;
                links
                    .preview
                    .broker
                    .begin(&actor, (&ticket, &target), frozen, now)
            }
            Request::Retire { instance } => {
                ensure!(instance.len() == 36, tls::REVOKED);
                links.preview.broker.retire(&actor, instance, now);
                Ok(Value::Null)
            }
            Request::Feedback { instance, receipt } => {
                let device = links.preview_device(&actor, &instance)?;
                links
                    .preview
                    .broker
                    .report(&actor, device, instance, receipt, now)
            }
            cmd => links.preview.broker.control(&actor, cmd, now),
        }
    }
    pub(super) async fn set_preview(&self, enabled: bool, workspace: &str) -> Result<Value> {
        #[cfg(target_os = "android")]
        {
            let _ = (enabled, workspace);
            anyhow::bail!(Invalid("请在用来预览网页的电脑上开启。"))
        }
        #[cfg(not(target_os = "android"))]
        {
            let mut links = self.links.lock().await;
            let invalid = Invalid("设备已切换。请重新核对。");
            ensure!(
                workspace == links.active().map_or("", |d| d.id.as_str()),
                invalid
            );
            links.preview.attempt = links.preview.attempt.wrapping_add(1);
            let attempt = links.preview.attempt;
            if enabled {
                let remote = links.connection();
                drop(links);
                if let Some(c) = remote {
                    let result = c
                        .channel
                        .send(
                            "/v1/command",
                            &json!({"op":"overview"}),
                            Some(&c.target.secret),
                        )
                        .await?;
                    ensure!(
                        result["page_preview"] == true,
                        Invalid("请先更新主服务，再开启网页预览。")
                    );
                }
                worker::probe().await?;
                links = self.links.lock().await;
                ensure!(
                    workspace == links.active().map_or("", |d| d.id.as_str())
                        && links.preview.attempt == attempt,
                    invalid
                );
            }
            let mut next = links.config.clone();
            next.page_preview = enabled;
            links.commit(&self.db, next)?;
            links.stop_preview_worker();
            links.preview.ready = enabled.then(agent_protocol::new_id);
            links.preview.problem = None;
            self.changed();
            Ok(links.snapshot())
        }
    }
}
