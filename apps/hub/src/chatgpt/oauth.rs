use super::{
    AUTH,
    errors::{self, Stage},
    identity, now,
};
use agent_domain::{CHATGPT_API, CHATGPT_ORIGINATOR, Invalid};
use agent_protocol::Model;
use anyhow::{Result, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use reqwest::{Client, RequestBuilder, StatusCode, redirect::Policy};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{collections::HashSet, time::Duration};
use url::Url;
use zeroize::{Zeroize, Zeroizing};

pub(super) const PERMISSION: Invalid =
    Invalid("身份已验证，尚未授权使用 ChatGPT 套餐。请在浏览器中允许使用套餐额度。");
const MISSING_SCOPE: Invalid =
    Invalid("授权响应中没有权限列表，无法确认能否使用 ChatGPT 套餐。请重新登录。");
const BAD_CATALOG: Invalid = Invalid("未能识别 ChatGPT 返回的模型列表。请稍后重新读取。");
const EXPIRED: Invalid = Invalid("ChatGPT 登录已失效。请在模型设置中重新登录。");
const FORMAT: Invalid = Invalid("ChatGPT 返回的登录信息不完整，请重新登录。");
pub(super) const NEW: &str = "dynamic_agent_client";
const SCOPE: &str = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
pub(super) fn random() -> Result<String> {
    let mut b = [0u8; 32];
    SystemRandom::new().fill(&mut b).map_err(|_| FORMAT)?;
    Ok(B64.encode(b))
}

pub(super) fn valid_client(s: &str) -> bool {
    (3..=256).contains(&s.len())
        && s != NEW
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

pub(super) struct Attempt {
    pub expires: i64,
    pub actor: Option<String>,
    pub service: Option<String>,
    pub client: Option<String>,
    pub state: String,
    pub nonce: String,
    pub verifier: Zeroizing<String>,
    pub redirect: String,
}
impl Attempt {
    pub fn new(
        port: u16,
        actor: Option<String>,
        service: Option<String>,
        client: Option<String>,
    ) -> Result<Self> {
        ensure!(port > 0, FORMAT);
        Ok(Self {
            expires: now() + 600,
            actor,
            service,
            client,
            state: random()?,
            nonce: random()?,
            verifier: Zeroizing::new(random()?),
            redirect: format!("http://127.0.0.1:{port}/auth/callback"),
        })
    }
    pub fn authorize(&self, host: &str, consent: bool) -> Result<String> {
        let mut url = Url::parse("https://auth.openai.com/api/accounts/authorize")?;
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("response_type", "code")
                .append_pair("client_id", self.client.as_deref().unwrap_or(NEW))
                .append_pair("originator", CHATGPT_ORIGINATOR)
                .append_pair("redirect_uri", &self.redirect)
                .append_pair("resource", CHATGPT_API)
                .append_pair("scope", SCOPE)
                .append_pair("ext_agent_host_id", host)
                .append_pair("state", &self.state)
                .append_pair("nonce", &self.nonce)
                .append_pair("code_challenge_method", "S256")
                .append_pair(
                    "code_challenge",
                    &B64.encode(Sha256::digest(self.verifier.as_bytes())),
                );
            // No token or login hint crosses the device boundary. The browser
            // lets a returning user select the registered account.
            if self.client.is_none() {
                q.append_pair("agent_name_hint", "Personal Agent");
            } else if consent {
                q.append_pair("prompt", "consent");
            }
        }
        Ok(url.into())
    }
    pub fn issued(&self, client: Option<String>) -> Result<String> {
        match (&self.client, client) {
            (Some(prev), Some(new)) if prev != &new => Err(identity::INVALID.into()),
            (Some(prev), _) => Ok(prev.clone()),
            (None, Some(new)) if valid_client(&new) => Ok(new),
            _ => Err(FORMAT.into()),
        }
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct Grant {
    pub client: String,
    pub sub: String,
    pub email: Option<String>,
    pub access: String,
    refresh: String,
    id_token: String,
    scope: String,
    expires: i64,
    earliest: i64,
}
impl Drop for Grant {
    fn drop(&mut self) {
        self.clear()
    }
}
impl Grant {
    fn clear(&mut self) {
        self.access.zeroize();
        self.refresh.zeroize();
        self.id_token.zeroize();
        self.expires = 0;
    }
    pub fn active(&self) -> bool {
        !self.needs_consent() && !self.access.is_empty() && !self.refresh.is_empty()
    }
    pub fn needs_consent(&self) -> bool {
        !valid_scope(&self.scope)
    }
    pub fn renew(&self) -> bool {
        self.expires <= now() || (self.expires <= now() + 120 && now() >= self.earliest)
    }
}
#[derive(Deserialize)]
struct Tokens {
    #[serde(default)]
    token_type: String,
    #[serde(default)]
    access_token: String,
    refresh_token: Option<String>,
    id_token: Option<String>,
    #[serde(default)]
    expires_in: i64,
    scope: Option<String>,
    earliest_refresh_at: Option<Value>,
}
fn valid_scope(s: &str) -> bool {
    // Check the granted plan scope, never the scopes echoed by the browser.
    s.split_ascii_whitespace()
        .any(|s| s == "chatgpt.tokens.use.direct")
}
fn check_token(value: &str) -> Result<()> {
    ensure!(
        !value.is_empty() && value.len() <= 32768 && value.bytes().all(|b| b.is_ascii_graphic()),
        FORMAT
    );
    Ok(())
}
impl Tokens {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.token_type.eq_ignore_ascii_case("Bearer")
                && (1..=86400 * 7).contains(&self.expires_in),
            FORMAT
        );
        check_token(&self.access_token)?;
        if let Some(v) = &self.refresh_token {
            check_token(v)?;
        }
        if let Some(v) = &self.scope {
            ensure!(valid_scope(v), PERMISSION);
        }
        Ok(())
    }
    fn earliest(&self) -> i64 {
        self.earliest_refresh_at
            .as_ref()
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .min(now() + self.expires_in)
    }
}

pub(super) struct OpenAI {
    http: Client,
    issuer: String,
    api: String,
}
async fn content(
    mut response: reqwest::Response,
    limit: usize,
    stage: Stage,
) -> Result<Zeroizing<Vec<u8>>> {
    let mut raw = Zeroizing::new(Vec::new());
    while let Some(chunk) = response.chunk().await.map_err(|_| stage.offline())? {
        ensure!(
            raw.len() + chunk.len() <= limit,
            if matches!(stage, Stage::Models) {
                BAD_CATALOG
            } else {
                FORMAT
            }
        );
        raw.extend_from_slice(&chunk);
    }
    Ok(raw)
}

async fn request(req: RequestBuilder, stage: Stage, limit: usize) -> Result<Zeroizing<Vec<u8>>> {
    let res = req.send().await.map_err(|_| stage.offline())?;
    let status = res.status();
    if status != StatusCode::OK {
        let body = content(res, 32 * 1024, stage).await.unwrap_or_default();
        bail!(stage.response(status.as_u16(), &body));
    }
    content(res, limit, stage).await
}
impl OpenAI {
    pub fn new() -> Result<Self> {
        Ok(Self {
            http: Client::builder()
                .redirect(Policy::none())
                .retry(reqwest::retry::never())
                .user_agent(concat!("PersonalAgent/", env!("CARGO_PKG_VERSION")))
                .connect_timeout(Duration::from_secs(8))
                // Exchange + key verification + catalog must fit the paired RPC.
                .timeout(Duration::from_secs(12))
                .build()?,
            issuer: AUTH.into(),
            api: CHATGPT_API.into(),
        })
    }
    #[cfg(test)]
    pub(super) fn fixture(base: String) -> Self {
        Self {
            http: Client::builder()
                .no_proxy()
                .redirect(Policy::none())
                .build()
                .unwrap(),
            api: format!("{base}/v1"),
            issuer: base,
        }
    }
    fn token(&self) -> RequestBuilder {
        self.http
            .post(format!("{}/api/accounts/oauth/token", self.issuer))
            .header("originator", CHATGPT_ORIGINATOR)
    }
    fn public_keys(&self) -> RequestBuilder {
        self.http
            .get(format!("{}/.well-known/jwks.json", self.issuer))
    }
    fn catalog_request(&self) -> RequestBuilder {
        self.http
            .get(format!("{}/models", self.api))
            .header("originator", CHATGPT_ORIGINATOR)
    }
    // Opt-in transport check from the selected host. No account, token,
    // URL from the client, inference request or untrusted body is involved.
    pub async fn check(&self) -> Value {
        let probe = |req: RequestBuilder, keys: bool| async move {
            let req = req.timeout(Duration::from_secs(7));
            let Ok(response) = req.send().await else {
                return "连接失败，请检查主服务的网络和系统时间".to_string();
            };
            let status = response.status();
            if status == StatusCode::FORBIDDEN {
                return "访问被拒绝（HTTP 403）".into();
            }
            if status != StatusCode::OK && (keys || status != StatusCode::UNAUTHORIZED) {
                return format!("收到意外响应（HTTP {}）", status.as_u16());
            }
            let data = content(response, 256 * 1024, Stage::Keys)
                .await
                .ok()
                .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok())
                .unwrap_or_default();
            if keys && data["keys"].as_array().is_some_and(|v| !v.is_empty()) {
                "已读取签名公钥".into()
            } else if !keys && status == StatusCode::UNAUTHORIZED && data["error"].is_object() {
                "接口可达（未带账号，HTTP 401 符合预期）".into()
            } else if !keys && (data["models"].is_array() || data["data"].is_array()) {
                "接口可达".into()
            } else {
                "响应内容异常，请检查网络中间页".into()
            }
        };
        let (auth, models) = tokio::join!(
            probe(self.public_keys(), true),
            probe(self.catalog_request(), false)
        );
        serde_json::json!({"auth":auth,"models":models})
    }
    async fn keys(&self) -> Result<Value> {
        let raw = request(self.public_keys(), Stage::Keys, 256 * 1024).await?;
        let value: Value = serde_json::from_slice(&raw).map_err(|_| identity::INVALID)?;
        ensure!(
            value["keys"]
                .as_array()
                .is_some_and(|keys| !keys.is_empty()),
            identity::INVALID
        );
        Ok(value)
    }
    pub async fn exchange(&self, attempt: &Attempt, client: String, code: &str) -> Result<Grant> {
        ensure!(
            !code.is_empty() && code.len() <= 8192 && !code.chars().any(char::is_control),
            FORMAT
        );
        let req = self.token().form(&[
            ("grant_type", "authorization_code"),
            ("client_id", client.as_str()),
            ("code", code),
            ("code_verifier", attempt.verifier.as_str()),
            ("redirect_uri", &attempt.redirect),
            ("resource", CHATGPT_API),
        ]);
        let raw = request(req, Stage::Exchange, 120 * 1024).await?;
        let mut tokens: Tokens = serde_json::from_slice(&raw).map_err(|_| FORMAT)?;
        let jwt = tokens.id_token.take().ok_or(FORMAT)?;
        let scope = tokens
            .scope
            .take()
            .filter(|s| !s.trim().is_empty())
            .ok_or(MISSING_SCOPE)?;
        let allowed = valid_scope(&scope);
        if allowed {
            tokens.validate()?;
            ensure!(tokens.refresh_token.is_some(), FORMAT);
        } else {
            // Keep only a verified registration for a later user-initiated
            // consent. Do not retain an unusable credential or call /models.
            tokens.access_token.zeroize();
            tokens.refresh_token.zeroize();
            tokens.expires_in = 0;
        }
        let earliest = tokens.earliest();
        let claims = identity::validate(&jwt, &self.keys().await?, &client, Some(&attempt.nonce))?;
        Ok(Grant {
            client,
            sub: claims.sub,
            email: claims.email,
            access: tokens.access_token,
            refresh: tokens.refresh_token.unwrap_or_default(),
            id_token: jwt,
            scope,
            expires: now() + tokens.expires_in,
            earliest,
        })
    }
    pub async fn refresh(&self, grant: &mut Grant) -> Result<()> {
        ensure!(grant.active(), EXPIRED);
        let res = self
            .token()
            .form(&[
                ("grant_type", "refresh_token"),
                ("client_id", grant.client.as_str()),
                ("refresh_token", &grant.refresh),
                ("resource", CHATGPT_API),
            ])
            .send()
            .await
            .map_err(|_| Stage::Refresh.offline())?;
        let status = res.status();
        if status != StatusCode::OK {
            let body = content(res, 32 * 1024, Stage::Refresh)
                .await
                .unwrap_or_default();
            if matches!(status.as_u16(), 400 | 401) {
                let error: Value = serde_json::from_slice(&body).unwrap_or_default();
                if matches!(
                    errors::code(&error),
                    Some(
                        "invalid_grant"
                            | "invalid_refresh_token"
                            | "token_expired"
                            | "refresh_token_expired"
                            | "refresh_token_invalidated"
                            | "refresh_token_reused"
                    )
                ) {
                    grant.clear();
                    bail!(EXPIRED);
                }
            }
            bail!(Stage::Refresh.response(status.as_u16(), &body))
        }
        let body = content(res, 120 * 1024, Stage::Refresh).await?;
        let tokens: Tokens = serde_json::from_slice(&body).map_err(|_| FORMAT)?;
        if let Err(e) = tokens.validate() {
            grant.clear();
            return Err(e);
        }
        let earliest = tokens.earliest();
        // Refresh returns a replacement credential. Discard the old secret as
        // soon as an accepted replacement can be durably stored.
        let Some(refresh) = tokens.refresh_token else {
            grant.clear();
            bail!(EXPIRED)
        };
        if let Some(jwt) = tokens.id_token {
            let verified = identity::validate(&jwt, &self.keys().await?, &grant.client, None);
            if !verified.is_ok_and(|c| c.sub == grant.sub) {
                grant.clear();
                bail!(identity::INVALID)
            }
            grant.id_token.zeroize();
            grant.id_token = jwt;
        }
        if let Some(scope) = tokens.scope {
            grant.scope = scope
        }
        grant.access.zeroize();
        grant.refresh.zeroize();
        grant.access = tokens.access_token;
        grant.refresh = refresh;
        grant.earliest = earliest;
        grant.expires = now() + tokens.expires_in;
        Ok(())
    }
    pub async fn revoke(&self, grant: &Grant) -> bool {
        if !grant.active() {
            return true;
        }
        for retry in 0..2 {
            if retry > 0 {
                tokio::time::sleep(Duration::from_millis(550)).await;
            }
            let res = self
                .http
                .post(format!("{}/api/accounts/oauth/revoke", self.issuer))
                .form(&[
                    ("token", grant.refresh.as_str()),
                    ("token_type_hint", "refresh_token"),
                    ("client_id", grant.client.as_str()),
                ])
                .timeout(Duration::from_secs(6))
                .send()
                .await;
            if let Ok(r) = res
                && !r.status().is_server_error()
            {
                return r.status() == StatusCode::OK;
            }
        }
        false
    }
    pub async fn models(&self, grant: &Grant) -> Result<Vec<Model>> {
        ensure!(grant.active(), EXPIRED);
        let req = self.catalog_request().bearer_auth(&grant.access);
        let raw = request(req, Stage::Models, 4 * 1024 * 1024).await?;
        let value: Value = serde_json::from_slice(&raw).map_err(|_| BAD_CATALOG)?;
        catalog(&value)
    }
}

fn catalog(value: &Value) -> Result<Vec<Model>> {
    let mut seen = HashSet::new();
    let mut out = vec![];
    for row in value["models"].as_array().ok_or(BAD_CATALOG)? {
        if row["visibility"] != "list" {
            continue;
        }
        let Some(id) = row["slug"]
            .as_str()
            .and_then(|s| agent_domain::label(s).ok())
        else {
            continue;
        };
        if !seen.insert(id.clone()) {
            continue;
        }
        let name = row["display_name"]
            .as_str()
            .and_then(|s| agent_domain::label(s).ok())
            .unwrap_or_else(|| id.clone());
        let images = row["input_modalities"]
            .as_array()
            .is_some_and(|items| items.iter().any(|v| v == "image"));
        let native_search = row["supports_web_search"].as_bool().unwrap_or_else(|| {
            row["tools"].as_array().is_none_or(|items| {
                items
                    .iter()
                    .any(|t| t == "web_search" || t["type"] == "web_search")
            })
        });
        let mut effort = vec![];
        for level in row["supported_reasoning_levels"]
            .as_array()
            .or_else(|| row["reasoning_efforts"].as_array())
            .into_iter()
            .flatten()
        {
            if let Some(s) = level["effort"].as_str().or_else(|| level.as_str())
                && matches!(
                    s,
                    "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
                )
                && !effort.iter().any(|x| x == s)
            {
                effort.push(s.to_owned());
            }
        }
        out.push(Model {
            id,
            name,
            effort,
            native_search,
            images,
        });
        if out.len() >= 256 {
            break;
        }
    }
    ensure!(
        !out.is_empty(),
        Invalid("ChatGPT 返回了空的可用模型列表。请核对所选工作区或稍后重试。")
    );
    Ok(out)
}
