//! Only the client that initiated the login can relay a callback. This route
//! runs on the client loopback port, never the public device listener.
use super::{App, SESSION, now, public_error};
use agent_domain::Invalid;
use anyhow::{Result, ensure};
use axum::{
    extract::{Query, State},
    http::{HeaderMap, HeaderValue, header},
    response::Html,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

pub(super) struct Local {
    workspace: HeaderValue,
    expires: i64,
    status: &'static str,
    error: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Callback {
    state: String,
    code: Option<String>,
    client_id: Option<String>,
    error: Option<String>,
}
fn scope(headers: &HeaderMap) -> HeaderValue {
    headers
        .get("x-workspace")
        .cloned()
        .unwrap_or(HeaderValue::from_static(""))
}

impl App {
    pub(crate) async fn browser_action(
        &self,
        headers: &HeaderMap,
        command: Value,
    ) -> Result<Value> {
        let workspace = scope(headers);
        if command["op"] == "chatgpt_login" {
            let port = headers
                .get(header::HOST)
                .and_then(|h| h.to_str().ok())
                .and_then(|s| s.strip_prefix("127.0.0.1:"))
                .and_then(|p| p.parse::<u16>().ok())
                .ok_or(SESSION)?;
            let output=self.client_action(headers,json!({"op":"chatgpt","input":{"action":"begin","port":port,"id":command["id"]}})).await?;
            let attempt = output["attempt"].as_str().ok_or(SESSION)?;
            let auth = url::Url::parse(output["url"].as_str().ok_or(SESSION)?)?;
            ensure!(
                auth.scheme() == "https"
                    && auth.host_str() == Some("auth.openai.com")
                    && auth.port().is_none()
                    && auth.username().is_empty()
                    && auth.password().is_none()
                    && auth.path() == "/api/accounts/authorize"
                    && auth
                        .query_pairs()
                        .filter(|(k, _)| k == "redirect_uri")
                        .map(|(_, v)| v.into_owned())
                        .eq([format!("http://127.0.0.1:{port}/auth/callback")])
                    && auth
                        .query_pairs()
                        .any(|(k, v)| k == "state" && v == attempt),
                SESSION
            );
            let mut local = self.plan.browser.lock().await;
            local.retain(|_, s| s.expires > now());
            ensure!(
                local.len() < 12,
                Invalid("等待登录的窗口过多，请稍后再试。")
            );
            local.insert(
                attempt.into(),
                Local {
                    workspace,
                    expires: now() + 600,
                    status: "waiting",
                    error: None,
                },
            );
            return Ok(output);
        }
        let state = command["attempt"].as_str().ok_or(SESSION)?;
        let mut local = self.plan.browser.lock().await;
        let here = local
            .get(state)
            .filter(|l| l.workspace == workspace && l.expires > now())
            .ok_or(SESSION)?;
        if command["op"] == "chatgpt_cancel" {
            let can_cancel = here.status == "waiting";
            local.remove(state);
            drop(local);
            if can_cancel {
                self.client_action(
                    headers,
                    json!({"op":"chatgpt","input":{"action":"cancel","state":state}}),
                )
                .await?;
            }
            return Ok(Value::Null);
        }
        let value = json!({"status":here.status,"message":here.error});
        if matches!(here.status, "success" | "error") {
            local.remove(state);
        }
        Ok(value)
    }
    async fn receive_callback(&self, callback: Callback) -> Result<()> {
        let state = &callback.state;
        let mut headers = HeaderMap::new();
        {
            let mut local = self.plan.browser.lock().await;
            let here = local
                .get_mut(state)
                .filter(|s| s.expires > now() && s.status == "waiting")
                .ok_or(SESSION)?;
            headers.insert("x-workspace", here.workspace.clone());
            here.status = "verifying";
        }
        let res = if callback.error.is_some() || callback.code.is_none() {
            let _ = self
                .client_action(
                    &headers,
                    json!({"op":"chatgpt","input":{"action":"cancel","state":state}}),
                )
                .await;
            Err(Invalid("未授予 ChatGPT 权限，原来的模型设置没有变化。").into())
        } else {
            self.client_action(
                &headers,
                json!({"op":"chatgpt","input":{"action":"finish","state":state,
                "code":callback.code,"client_id":callback.client_id}}),
            )
            .await
        };
        if let Some(local) = self.plan.browser.lock().await.get_mut(state) {
            local.status = if res.is_ok() { "success" } else { "error" };
            local.expires = now() + 180;
            local.error = res.as_ref().err().map(public_error);
        }
        res.map(|_| ())
    }
}

pub(crate) async fn callback(
    State(app): State<Arc<App>>,
    Query(input): Query<Callback>,
) -> Html<String> {
    // Finish even if the user switches back to the app mid-request.
    let done = tokio::spawn(async move { app.receive_callback(input).await })
        .await
        .is_ok_and(|r| r.is_ok());
    let message = if done {
        "ChatGPT 已连接"
    } else {
        "这次登录没有完成"
    };
    Html(format!(
        r#"<!doctype html><html lang="zh-CN"><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>个人助手</title><script src="/login-result.js"></script><style>body{{font:17px/1.6 system-ui,sans-serif;color:#213a34;margin:16vh 8%;text-align:center}}h1{{font-size:24px}}</style><h1>{message}</h1><p>可以关闭此页，回到个人助手查看。</p></html>"#
    ))
}
