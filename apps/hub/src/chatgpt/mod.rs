//! Sign in with ChatGPT for one person's local or paired self-hosted runtime.
//! The initiating device owns the loopback callback. Only its short-lived
//! code goes over the paired channel. The selected host owns PKCE, exchange,
//! encrypted storage, renewal, and inference. Never return grants to a client.
mod browser;
mod errors;
mod identity;
mod oauth;
#[cfg(test)]
mod tests;

use crate::App;
use agent_domain::{CHATGPT_API, Invalid};
use agent_protocol::{Api, Service, now_ms};
use anyhow::{Result, ensure};
pub(crate) use browser::{callback, declined, incomplete, received};
use oauth::{Attempt, Grant, OpenAI};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use tokio::sync::Mutex;
use zeroize::Zeroizing;

const AUTH: &str = "https://auth.openai.com";
const SESSION: Invalid = Invalid("这次 ChatGPT 登录已过期或取消，请重新登录。");
const UPDATED: Invalid = Invalid("模型或账号已变化，请重新选择后发送。");
fn now() -> i64 {
    now_ms() / 1000
}

pub(crate) struct Plan {
    api: OpenAI,
    registrations: Mutex<HashMap<String, Attempt>>,
    // Serialize rotation and reauthorization. Only one process can open
    // this workspace, so a grant cannot be refreshed by a second instance.
    update: Mutex<()>,
    browser: Mutex<HashMap<String, browser::Local>>,
}
impl Plan {
    pub(crate) fn new() -> Result<Self> {
        Ok(Self {
            api: OpenAI::new()?,
            registrations: Mutex::default(),
            update: Mutex::default(),
            browser: Mutex::default(),
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", tag = "action", deny_unknown_fields)]
pub enum Action {
    Check,
    Begin {
        port: u16,
        id: Option<String>,
    },
    Finish {
        state: String,
        code: String,
        client_id: Option<String>,
    },
    Cancel {
        state: String,
    },
    Logout {
        id: String,
    },
    Models {
        id: String,
    },
}

fn public_error(e: &anyhow::Error) -> String {
    if let Some(e) = e.downcast_ref::<Invalid>() {
        e.to_string()
    } else if let Some(e) = e.downcast_ref::<agent_providers::Fault>() {
        e.to_string()
    } else if let Some(e) = e.downcast_ref::<crate::devices::RemoteError>() {
        e.to_string()
    } else {
        "无法读取或保存授权，请检查主服务后重试。".into()
    }
}

impl App {
    fn account(&self, id: &str) -> Result<(Service, Grant)> {
        let (item, raw) = self.db.chatgpt_grant(id)?;
        let grant = serde_json::from_str(&raw)
            .map_err(|_| Invalid("无法读取 ChatGPT 注册信息，请移除后重新登录。"))?;
        Ok((item, grant))
    }
    fn save_account(&self, service: Service, grant: &Grant) -> Result<Service> {
        let saved = self
            .db
            .save_chatgpt(service, serde_json::to_string(grant)?)?;
        self.changed();
        Ok(saved)
    }
    async fn fresh(&self, service: &Service, grant: &mut Grant) -> Result<()> {
        ensure!(!grant.needs_consent(), oauth::PERMISSION);
        if grant.renew() {
            let result = self.plan.api.refresh(grant).await;
            if result.is_ok() || !grant.active() {
                self.save_account(service.clone(), grant)?;
            }
            result?;
        }
        Ok(())
    }
    pub(crate) async fn model_key(&self, service: &Service) -> Result<Zeroizing<String>, String> {
        if service.api != Api::Chatgpt {
            return self
                .db
                .credential(service)
                .map_err(|_| "模型服务或凭据已变化，请重新检查接入设置。".into());
        }
        let _lock = self.plan.update.lock().await;
        let (latest, mut grant) = self.account(&service.id).map_err(|e| public_error(&e))?;
        if latest != *service {
            return Err(UPDATED.to_string());
        }
        self.fresh(service, &mut grant)
            .await
            .map_err(|e| public_error(&e))?;
        Ok(Zeroizing::new(std::mem::take(&mut grant.access)))
    }

    async fn still_paired(&self, actor: &Option<String>) -> Result<()> {
        if let Some(id) = actor {
            ensure!(
                self.links.lock().await.has_peer(id),
                Invalid("设备已断开，无法更改登录。")
            );
        }
        Ok(())
    }
    pub(crate) async fn plan_action(&self, actor: Option<String>, action: Action) -> Result<Value> {
        self.still_paired(&actor).await?;
        match action {
            Action::Check => Ok(self.plan.api.check().await),
            Action::Begin { port, id } => {
                let registration = id
                    .as_deref()
                    .map(|id| {
                        self.account(id)
                            .map(|(_, g)| (g.client.clone(), g.needs_consent()))
                    })
                    .transpose()?;
                let consent = registration.as_ref().is_some_and(|(_, needs)| *needs);
                let client = registration.map(|(client, _)| client);
                let a = Attempt::new(port, actor, id, client)?;
                let mut all = self.plan.registrations.lock().await;
                all.retain(|_, r| r.expires > now());
                ensure!(
                    all.len() < 10,
                    Invalid("等待登录的窗口过多，请先关闭旧窗口。")
                );
                let url = a.authorize(&self.db.chatgpt_host()?, consent)?;
                self.changed();
                let ret = json!({"url":url,"attempt":a.state,"needs_consent":consent});
                all.insert(a.state.clone(), a);
                Ok(ret)
            }
            Action::Cancel { state } => {
                let mut all = self.plan.registrations.lock().await;
                if all.get(&state).is_some_and(|p| p.actor == actor) {
                    all.remove(&state);
                }
                Ok(Value::Null)
            }
            Action::Finish {
                state,
                code,
                client_id,
            } => {
                let attempt = {
                    let mut all = self.plan.registrations.lock().await;
                    ensure!(
                        all.get(&state)
                            .is_some_and(|p| p.actor == actor && p.expires > now()),
                        SESSION
                    );
                    all.remove(&state).ok_or(SESSION)?
                };
                let client = attempt.issued(client_id)?;
                let grant = self.plan.api.exchange(&attempt, client, &code).await?;
                let _lock = self.plan.update.lock().await;
                let existing = if let Some(id) = &attempt.service {
                    let (service, prev) = self.account(id)?;
                    ensure!(
                        grant.client == prev.client && grant.sub == prev.sub,
                        identity::INVALID
                    );
                    Some(service)
                } else {
                    // Never key records by email, which may be shared by workspaces.
                    self.db
                        .overview()?
                        .services
                        .into_iter()
                        .filter(|s| s.api == Api::Chatgpt)
                        .find(|s| {
                            self.account(&s.id).is_ok_and(|(_, old)| {
                                old.client == grant.client && old.sub == grant.sub
                            })
                        })
                };
                let mut service = existing.unwrap_or_else(|| {
                    let alias = agent_domain::digest(grant.client.as_bytes());
                    Service {
                        id: String::new(),
                        name: format!("ChatGPT · {}", &alias[..6]),
                        api: Api::Chatgpt,
                        endpoint: CHATGPT_API.into(),
                        models: vec![],
                        has_key: true,
                    }
                });
                // A valid registration outlives a temporary catalog failure. Only
                // publish models after receiving plan permission and a catalog.
                let pending = if grant.needs_consent() {
                    // A new incomplete attempt must not replace a working setup.
                    ensure!(
                        service.models.is_empty(),
                        Invalid("本次未授权使用 ChatGPT 套餐，原来的设置已保留。")
                    );
                    Some(("needs_consent", oauth::PERMISSION.to_string()))
                } else {
                    match self.plan.api.models(&grant).await {
                        Ok(models) => {
                            service.models = models;
                            None
                        }
                        Err(e) => Some(("needs_models", public_error(&e))),
                    }
                };
                self.still_paired(&actor).await?;
                let saved = self.save_account(service, &grant)?;
                Ok(match pending {
                    Some((status, message)) => {
                        json!({"id":saved.id, "status":status, "message":message})
                    }
                    None => json!({"id":saved.id, "status":"success"}),
                })
            }
            Action::Models { id } => {
                let _lock = self.plan.update.lock().await;
                let (mut latest, mut grant) = self.account(&id)?;
                self.fresh(&latest, &mut grant).await?;
                latest.models = self.plan.api.models(&grant).await?;
                self.still_paired(&actor).await?;
                self.save_account(latest, &grant)?;
                Ok(Value::Null)
            }
            Action::Logout { id } => {
                let _lock = self.plan.update.lock().await;
                self.still_paired(&actor).await?;
                let (_, grant) = self.account(&id)?;
                self.plan
                    .registrations
                    .lock()
                    .await
                    .retain(|_, a| a.service.as_deref() != Some(id.as_str()));
                self.db.forget_chatgpt(&id)?;
                self.changed();
                let revoked = self.plan.api.revoke(&grant).await;
                Ok(json!({"revoked":revoked}))
            }
        }
    }
}
