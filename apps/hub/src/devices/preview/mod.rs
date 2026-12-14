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
use agent_protocol::preview::{Action, Frame, Page, Source};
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
    pub(super) fn ready(&self) -> bool {
        self.ready.is_some()
    }
    pub(super) fn available(&self, id: &str) -> bool {
        self.broker.available(id)
    }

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
    #[cfg(not(target_os = "android"))]
    pub(crate) fn page_permit(&self) -> Option<&str> {
        if cfg!(target_os = "android") || self.config.selected || !self.preview.ready() {
            return None;
        }
        self.config.page_checks.as_deref()
    }
    pub(super) fn preview_status(&self) -> Value {
        json!({"checks":self.config.page_checks.is_some(),"enabled":self.config.page_preview,"ready":self.preview.ready.is_some(),"problem":self.preview.problem})
    }
    fn preview_device(&self, actor: &str, instance: &str) -> Result<(String, String)> {
        if actor == LOCAL {
            ensure!(
                self.config.page_preview && self.preview.ready.as_deref() == Some(instance),
                Invalid("本机没有启用网页预览。")
            );
            let name = self.display_name(self.local_device());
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
        Ok((self.display_name(d), d.platform.clone()))
    }
}

impl App {
    #[cfg(not(target_os = "android"))]
    async fn preview_directory(
        &self,
        id: String,
        version: i64,
        entry: String,
    ) -> Result<(Page, String)> {
        static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
        let slot = SLOTS.acquire().await?;
        let store = self.db.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = slot;
            store.preview_archive(&id, version)?;
            let entries = agent_runner::bundle::open(store.original(&id, version)?)
                .map_err(|_| Invalid("无法打开该网页目录，请检查压缩格式、路径和内容大小。"))?;
            let page = agent_domain::static_page::static_site(
                &entry,
                entries
                    .iter()
                    .filter(|(_, v)| !v.directory)
                    .map(|(k, v)| (k.as_str(), v.data.as_ref())),
            )?;
            let checksum = digest(&serde_json::to_vec(&page)?);
            Ok((page, checksum))
        })
        .await?
    }
    pub(crate) async fn preview(&self, secret: Option<&str>, input: Request) -> Result<Value> {
        let mut links = self.links.lock().await;
        ensure!(!links.config.selected, super::proxy::STALE);
        let actor = match secret {
            Some(secret) => links.authenticate(secret).ok_or(tls::REVOKED)?,
            None => LOCAL.to_owned(),
        };
        // Never wait on ZIP extraction while holding the device mutex. Validate
        // both the caller and latest source again at the moment of approval.
        let prepared = match &input {
            Request::Options { source } | Request::Begin { source, .. } => match source {
                Source::Bundle { id, version, entry } => {
                    #[cfg(target_os = "android")]
                    {
                        let _ = (id, version, entry);
                        return Err(Invalid("请在开启网页预览的主设备上操作。").into());
                    }
                    #[cfg(not(target_os = "android"))]
                    {
                        ensure!(entry.len() <= 225, Invalid("网页路径无效。"));
                        drop(links);
                        let site = self
                            .preview_directory(id.to_owned(), *version, entry.to_owned())
                            .await?;
                        links = self.links.lock().await;
                        ensure!(
                            !links.config.selected
                                && secret.is_none_or(
                                    |s| links.authenticate(s).as_deref() == Some(&actor)
                                ),
                            tls::REVOKED
                        );
                        Some(site)
                    }
                }
                _ => None,
            },
            _ => None,
        };
        let now = Instant::now();
        links.preview.broker.expire(now);
        let source_key = |source: &Source| -> Result<(String, String, Page)> {
            let (title, page, hash) = if let Source::Bundle { id, version, entry } = source {
                let name = self.db.preview_archive(id, *version)?;
                let (page, hash) = prepared.ok_or(tls::REVOKED)?;
                (format!("{name} / {entry}"), page, hash)
            } else {
                let (title, html) = self.db.preview_source(source)?;
                let hash = digest(html.as_bytes());
                (
                    title,
                    Page {
                        html,
                        ..Page::default()
                    },
                    hash,
                )
            };
            let key = digest(&serde_json::to_vec(&(source, &title, hash))?);
            Ok((title, key, page))
        };
        match input {
            Request::Options { source } => {
                let (title, key, page) = source_key(&source)?;
                let mut review = links.preview.broker.options(&actor, title, key, now);
                if review.get("ticket").is_some() && matches!(source, Source::Bundle { .. }) {
                    review["assets"] = json!(page.assets.keys().collect::<Vec<_>>());
                }
                Ok(review)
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
                drop(links);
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
