//! Only the client that initiated the login can relay a callback. This route
//! runs on the client loopback port, never the public device listener.
use super::{App, SESSION, now, public_error};
use agent_domain::Invalid;
use anyhow::{Result, ensure};
use axum::{
    extract::{Query, State, rejection::QueryRejection},
    http::{HeaderMap, HeaderValue, Method, header},
    response::{Html, Redirect},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

pub(super) struct Local {
    workspace: HeaderValue,
    expires: i64,
    status: &'static str,
    error: Option<String>,
    id: Option<String>,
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
            let begin = json!({
                "op": "chatgpt",
                "input": {"action": "begin", "port": port, "id": command["id"]}
            });
            let output = self.client_action(headers, begin).await?;
            let attempt = output["attempt"].as_str().ok_or(SESSION)?;
            let auth = url::Url::parse(output["url"].as_str().ok_or(SESSION)?)?;
            if !auth
                .query_pairs()
                .filter(|(k, _)| k == "originator")
                .map(|(_, v)| v)
                .eq([agent_domain::CHATGPT_ORIGINATOR])
            {
                let _ = self
                    .client_action(
                        headers,
                        json!({"op":"chatgpt","input":{"action":"cancel","state":attempt}}),
                    )
                    .await;
                return Err(
                    Invalid("登录链接缺少正确的应用来源，请先更新主服务并重新生成链接。").into(),
                );
            }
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
                        .filter(|(k, _)| k == "state")
                        .map(|(_, v)| v)
                        .eq([attempt]),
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
                    id: None,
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
        let value = json!({"status":here.status,"message":here.error,"id":here.id});
        if !matches!(here.status, "waiting" | "verifying") {
            local.remove(state);
        }
        Ok(value)
    }
    async fn claim_callback(&self, state: &str) -> Result<HeaderMap> {
        let mut headers = HeaderMap::new();
        {
            let local = self.plan.browser.lock().await;
            let here = local
                .get(state)
                .filter(|s| s.expires > now() && s.status == "waiting")
                .ok_or(SESSION)?;
            headers.insert("x-workspace", here.workspace.clone());
        }
        self.ensure_workspace(&headers).await?;
        let mut local = self.plan.browser.lock().await;
        let here = local
            .get_mut(state)
            .filter(|s| s.expires > now() && s.status == "waiting")
            .ok_or(SESSION)?;
        here.status = "verifying";
        here.expires = now() + 180;
        Ok(headers)
    }

    async fn receive_callback(&self, callback: Callback, headers: HeaderMap) {
        let state = &callback.state;
        let res = if let Some(error) = &callback.error {
            let _ = self
                .client_action(
                    &headers,
                    json!({"op":"chatgpt","input":{"action":"cancel","state":state}}),
                )
                .await;
            Err(match error.as_str() {
                "access_denied" => Invalid("未授予 ChatGPT 权限，原来的模型设置没有变化。"),
                "missing_originator" => Invalid("OpenAI 提示缺少应用来源（Missing originator），请更新主服务后重新生成登录链接。"),
                _ => Invalid("浏览器未返回有效授权码，请重新生成登录链接。"),
            }.into())
        } else {
            self.client_action(
                &headers,
                json!({"op":"chatgpt","input":{"action":"finish","state":state,
                "code":callback.code,"client_id":callback.client_id}}),
            )
            .await
        };
        if let Some(local) = self.plan.browser.lock().await.get_mut(state) {
            match res {
                Ok(data) => {
                    local.id = data["id"].as_str().map(str::to_owned);
                    local.status = match data["status"].as_str() {
                        Some("needs_consent") => "needs_consent",
                        Some("needs_models") => "needs_models",
                        Some("success") if local.id.is_some() => "success",
                        _ => "error",
                    };
                    local.error = data["message"].as_str().map(str::to_owned);
                }
                Err(e) => {
                    local.status = "error";
                    local.error = Some(public_error(&e));
                }
            }
            local.expires = now() + 180;
        }
    }
}

pub(crate) async fn callback(
    State(app): State<Arc<App>>,
    method: Method,
    query: Result<Query<Callback>, QueryRejection>,
) -> Redirect {
    // Never guess which login owns a missing, duplicate or malformed state.
    // Redirect to a parameter-free page so reloads cannot replay the code.
    let Ok(Query(input)) = query else {
        return Redirect::to("/auth/incomplete");
    };
    if method != Method::GET || input.state.is_empty() {
        return Redirect::to("/auth/incomplete");
    }
    // Claim the one-use state before acknowledging the redirect. The browser
    // can close while the paired host verifies the grant and reads its models.
    let destination = match (input.code.as_deref(), input.error.as_deref()) {
        (Some(code), None) if !code.trim().is_empty() => "/auth/received",
        (None, Some(error)) if !error.trim().is_empty() => "/auth/declined",
        _ => return Redirect::to("/auth/incomplete"),
    };
    let Ok(headers) = app.claim_callback(&input.state).await else {
        return Redirect::to("/auth/incomplete");
    };
    tokio::spawn(async move { app.receive_callback(input, headers).await });
    Redirect::to(destination)
}

pub(crate) async fn received() -> Html<String> {
    page(
        "已收到登录结果",
        "请回到个人助手查看验证进度，无需刷新此页。",
    )
}
pub(crate) async fn declined() -> Html<String> {
    page(
        "这次登录没有完成",
        "没有收到授权码。请回到个人助手查看原因。",
    )
}
pub(crate) async fn incomplete() -> Html<String> {
    page(
        "这次登录没有完成",
        "链接不完整或已用过。请先回到个人助手查看结果。若仍在等待，请重新生成登录链接。",
    )
}
fn page(message: &str, detail: &str) -> Html<String> {
    // This link just resumes the activity. It never carries an OAuth value
    // and has no authority to finish an attempt.
    let back = if cfg!(target_os = "android") {
        r#"<a href="intent://login/return#Intent;scheme=io.github.ann5t.personalagent;package=io.github.ann5t.personalagent;end">返回个人助手</a><small>无法跳转时，请手动切回应用。</small>"#
    } else {
        ""
    };
    Html(format!(
        r#"<!doctype html><html lang="zh-CN"><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>个人助手 · ChatGPT 登录</title><link rel="icon" href="/mark.svg">
<style>body{{font:16px/1.7 system-ui,sans-serif;color:#182623;margin:15vh auto;max-width:24em;padding:0 24px;text-align:center}}h1{{font-size:23px}}p,small{{color:#536561}}a{{display:block;background:#096b5e;color:white;padding:11px 18px;text-decoration:none;border-radius:12px;margin:24px 0 10px}}</style>
<body><img src="/mark.svg" alt="" width="48" height="48"><h1>{message}</h1><p>{detail}</p>{back}</body></html>"#
    ))
}
