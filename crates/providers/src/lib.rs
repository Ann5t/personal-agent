//! Explicit service transports. No storage, desktop access, logging of bodies or retries.
mod models;
mod request;
mod search;
mod stream;
mod tools;

use agent_protocol::{Api, Choice, Model, Prompt, Service};
use reqwest::{Client, RequestBuilder, Response, redirect::Policy};
use serde_json::Value;
use std::time::Duration;
pub use stream::Output;

type Result<T> = std::result::Result<T, Fault>;
#[derive(Clone)]
pub struct Transport(Client);

#[derive(Debug, thiserror::Error)]
pub enum Fault {
    #[error("模型返回的执行请求不完整或目标不匹配，未运行任何代码。可让它直接给出 Python 代码。")]
    Tool,
    #[error("无法连接。请核对服务地址、网络和 HTTPS 证书。")]
    Connect,
    #[error("服务响应超时，请稍后重试。")]
    Timeout,
    #[error("密钥无效或无权使用此模型。请检查接入设置。")]
    Unauthorized,
    #[error("服务未找到接口或模型。请检查地址和模型标识。")]
    NotFound,
    #[error("服务额度不足或请求过于频繁，请稍后再试。")]
    Busy,
    #[error("ChatGPT 方案的额度或频率已受限，请在 ChatGPT 用量设置中查看。")]
    PlanLimit,
    #[error("ChatGPT 授权无效或当前不可用。请在模型设置中核对账号并重新登录。")]
    SignIn,
    #[error("服务拒绝了请求，请核对模型和所选功能。")]
    Rejected,
    #[error("连接已中断或输出未完成，已保留收到的部分。")]
    Incomplete,
    #[error("服务没有返回可显示的回答。")]
    Empty,
    #[error("没有获取到模型列表。可以按服务商给出的标识手动添加。")]
    NoCatalog,
    #[error("服务返回的格式与所选接口不符。")]
    Format,
    #[error("返回内容过大，已停止读取。")]
    Size,
    #[error("服务暂不可用，请稍后重试。")]
    Unavailable,
    #[error(
        "没有收到 DuckDuckGo 的结果。请核对 SearXNG 实例是否允许 JSON、启用了 DuckDuckGo 并能访问它。"
    )]
    Duckduckgo,
    #[error("DuckDuckGo 专用来源不接受切换搜索引擎的命令，请去掉检索词中的 ! 命令。")]
    EngineOverride,
}

impl From<reqwest::Error> for Fault {
    fn from(err: reqwest::Error) -> Self {
        if err.is_timeout() {
            Self::Timeout
        } else if err.is_body() || err.is_decode() {
            Self::Incomplete
        } else {
            Self::Connect
        }
    }
}

fn auth(request: RequestBuilder, key: &str) -> RequestBuilder {
    if key.trim().is_empty() {
        request
    } else {
        request.bearer_auth(key.trim())
    }
}

async fn checked(request: RequestBuilder) -> Result<Response> {
    let response = request.send().await?;
    match response.status().as_u16() {
        200..=299 => Ok(response),
        401 | 403 => Err(Fault::Unauthorized),
        402 | 429 => Err(Fault::Busy),
        404 | 405 => Err(Fault::NotFound),
        408 | 504 => Err(Fault::Timeout),
        500..=599 => Err(Fault::Unavailable),
        _ => Err(Fault::Rejected),
    }
}

async fn limited(mut response: Response, limit: usize) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if data.len() + chunk.len() > limit {
            return Err(Fault::Size);
        }
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}

impl Transport {
    pub fn new() -> Result<Self> {
        Ok(Self(
            Client::builder()
                .redirect(Policy::none())
                .connect_timeout(Duration::from_secs(12))
                .timeout(Duration::from_secs(600))
                .read_timeout(Duration::from_secs(150))
                .user_agent(concat!("PersonalAgent/", env!("CARGO_PKG_VERSION")))
                .retry(reqwest::retry::never())
                .build()?,
        ))
    }

    pub async fn discover(&self, service: &Service, key: &str) -> Result<Vec<Model>> {
        let base = agent_domain::endpoint(&service.endpoint).map_err(|_| Fault::Connect)?;
        if !service.api.is_model()
            || service.api == Api::Chatgpt
            || agent_domain::openai_endpoint(&base)
        {
            return Err(Fault::NoCatalog);
        }
        let req = self
            .0
            .get(format!("{base}/models"))
            .timeout(Duration::from_secs(15));
        let bytes = limited(checked(auth(req, key)).await?, 4 * 1024 * 1024).await?;
        let raw: Value = serde_json::from_slice(&bytes).map_err(|_| Fault::Format)?;
        let rows = models::catalog(&raw, service.api);
        if rows.is_empty() {
            Err(Fault::NoCatalog)
        } else {
            Ok(rows)
        }
    }

    pub async fn respond(
        &self,
        service: &Service,
        key: &str,
        choice: &Choice,
        prompt: &Prompt,
        mut partial: impl FnMut(&str),
    ) -> Result<Output> {
        let base = agent_domain::endpoint(&service.endpoint).map_err(|_| Fault::Connect)?;
        let route = match service.api {
            Api::Chat | Api::Deepseek => "chat/completions",
            Api::Responses | Api::Chatgpt => "responses",
            _ => return Err(Fault::Format),
        };
        agent_domain::check_provider(service.api, &base).map_err(|_| Fault::SignIn)?;
        let req = self.0.post(format!("{base}/{route}")).json(&request::build(
            service.api,
            choice,
            prompt,
        ));
        let req = if service.api == Api::Chatgpt {
            req.header("originator", agent_domain::CHATGPT_ORIGINATOR)
        } else {
            req
        };
        let mut response = checked(auth(req, key))
            .await
            .map_err(|e| match (service.api, e) {
                (Api::Chatgpt, Fault::Busy) => Fault::PlanLimit,
                (Api::Chatgpt, Fault::Unauthorized) => Fault::SignIn,
                (_, other) => other,
            })?;
        let is_json = response
            .headers()
            .get("content-type")
            .and_then(|s| s.to_str().ok())
            .is_some_and(|s| s.contains("application/json"));
        let mut decoder = stream::Decoder::for_targets(&prompt.targets);
        if is_json {
            return decoder.single(service.api, &limited(response, 8 * 1024 * 1024).await?);
        }
        while let Some(chunk) = response.chunk().await? {
            if decoder.push(service.api, &chunk, &mut partial)? {
                return decoder.finish();
            }
        }
        decoder.push(service.api, b"\n", &mut partial)?;
        decoder.finish()
    }
}
