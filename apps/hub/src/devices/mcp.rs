//! Client-only MCP integration. Device-local setup can discover tools.
//! A signed device ticket binds one action, its arguments and its schema.
//! No automatic re-init or resubmission of a call after a network problem.
use super::programs::Registration;
use agent_domain::{Invalid, digest};
use agent_protocol::runs::{ARTIFACT_BYTES, Artifact, McpTool, OUTPUT_LIMIT};
use agent_runner::{Outcome, Report, native::Entry};
use anyhow::{Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use rmcp::{
    ClientLifecycleMode, ClientServiceExt, RoleClient,
    model::{CallToolRequestParams, CallToolResponse, ProtocolVersion},
    service::RunningService,
    transport::{
        StreamableHttpClientTransport, TokioChildProcess,
        streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::time::timeout;
use url::Url;

type Client = RunningService<RoleClient, ()>;
type Delivery = (Report, Vec<Artifact>);
const PAYLOAD: usize = 12 * 1024 * 1024;

pub(super) enum Source {
    Address(Url),
    Stdio(Entry),
}
impl Source {
    pub(super) fn load(path: &Path) -> Result<Self> {
        let text = path.to_str().ok_or(Invalid("请检查工具地址。"))?;
        if text.contains("://") {
            let url =
                Url::parse(text).map_err(|_| Invalid("地址无效，请使用完整的 MCP 服务地址。"))?;
            let local = match url.host() {
                Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
                Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
                _ => false,
            };
            ensure!(
                url.has_host()
                    && (url.scheme() == "https" || (local && url.scheme() == "http"))
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none()
                    && url.as_str().len() <= 2048,
                Invalid("请使用 HTTPS 或本机回环地址。请勿在地址里附加账号、密钥或查询参数。")
            );
            return Ok(Self::Address(url));
        }
        Entry::inspect(path)
            .map(Self::Stdio)
            .map_err(|_| Invalid("请填写可直接启动的 MCP 程序或 Python 脚本的完整路径。").into())
    }
    pub(super) fn path(&self) -> PathBuf {
        match self {
            Self::Address(u) => PathBuf::from(u.as_str()),
            Self::Stdio(e) => e.path().to_owned(),
        }
    }
    pub(super) fn digest(&self) -> String {
        match self {
            Self::Address(u) => digest(u.as_str().as_bytes()),
            Self::Stdio(e) => e.digest().to_string(),
        }
    }
    fn origin(&self) -> String {
        match self {
            Self::Address(url) => url.origin().ascii_serialization(),
            Self::Stdio(_) => "stdio".into(),
        }
    }
    pub(super) fn validate(&self, m: &McpTool) -> Result<()> {
        ensure!(
            m.origin == self.origin() && agent_domain::runs::valid_mcp(m),
            Invalid("所选工具与服务不匹配，请重新读取列表。")
        );
        ensure!(
            jsonschema::validator_for(&m.schema).is_ok(),
            Invalid("这个工具的参数说明不能在本机校验。")
        );
        Ok(())
    }
    async fn connect(&self, dir: &Path) -> Result<Client> {
        let mode = ClientLifecycleMode::Auto {
            preferred_versions: vec![ProtocolVersion::V_2026_07_28],
            legacy_version: None,
        };
        match self {
            Self::Stdio(entry) => {
                let cmd = entry.trusted_command(dir)?;
                let mut wrap =
                    process_wrap::tokio::CommandWrap::from(tokio::process::Command::from(cmd));
                #[cfg(windows)]
                wrap.wrap(process_wrap::tokio::CreationFlags(
                    windows_sys::Win32::System::Threading::CREATE_NO_WINDOW,
                ))
                .wrap(process_wrap::tokio::JobObject);
                #[cfg(unix)]
                wrap.wrap(process_wrap::tokio::ProcessSession);
                wrap.wrap(process_wrap::tokio::KillOnDrop);
                let (process, _) = TokioChildProcess::builder(wrap)
                    .stderr(Stdio::null())
                    .max_line_length(PAYLOAD)
                    .spawn()?;
                Ok(().serve_with_lifecycle(process, mode).await?)
            }
            Self::Address(url) => {
                let tls = crate::public::client_tls()?;
                let mut builder = mcp_http::Client::builder()
                    .tls_backend_preconfigured(tls)
                    .redirect(mcp_http::redirect::Policy::none())
                    .retry(mcp_http::retry::never())
                    .connect_timeout(Duration::from_secs(8));
                if url.host_str().is_some_and(|s| {
                    s.trim_matches(['[', ']'])
                        .parse::<std::net::IpAddr>()
                        .is_ok_and(|ip| ip.is_loopback())
                }) {
                    builder = builder.no_proxy();
                }
                let mut config =
                    StreamableHttpClientTransportConfig::with_uri(url.as_str().to_owned())
                        .max_json_response_size(PAYLOAD)
                        .max_sse_event_size(PAYLOAD)
                        .max_error_response_size(1024);
                config.reinit_on_expired_session = false;
                let transport =
                    StreamableHttpClientTransport::with_client(builder.build()?, config);
                Ok(().serve_with_lifecycle(transport, mode).await?)
            }
        }
    }
    async fn definitions(&self, client: &Client) -> Result<Vec<(McpTool, String)>> {
        let reply = client.list_all_tools_with_max_pages(12).await?;
        let mut names = std::collections::HashSet::new();
        let mut output = Vec::new();
        let mut bytes = 0;
        for item in reply.items {
            ensure!(names.insert(item.name.clone()), "duplicate action");
            let fingerprint = digest(&serde_json::to_vec(&(self.digest(), &item))?);
            let definition = McpTool {
                name: item.name.to_string(),
                schema: json!(item.input_schema),
                origin: self.origin(),
                fingerprint,
            };
            if !agent_domain::runs::valid_mcp(&definition) {
                continue;
            }
            let label = item
                .description
                .as_deref()
                .unwrap_or_default()
                .chars()
                .filter(|c| !c.is_control())
                .take(600)
                .collect::<String>();
            bytes += definition.schema.to_string().len() + label.len();
            ensure!(
                bytes <= 3 * 1024 * 1024 && output.len() < 512,
                "tool list too large"
            );
            output.push((definition, label))
        }
        Ok(output)
    }
}
pub(super) async fn discover(path: String) -> Result<Value> {
    let source =
        tokio::task::spawn_blocking(move || Source::load(Path::new(path.trim()))).await??;
    let dir = tempfile::tempdir()?;
    let list = timeout(Duration::from_secs(24), async {
        let client = source.connect(dir.path()).await?;
        let list = source.definitions(&client).await;
        let _ = client.cancel().await;
        list
    })
    .await
    .map_err(|_| Invalid("读取工具列表超时，请确认服务正在运行。"))?
    .map_err(|_| Invalid("无法读取 MCP 工具列表，请核对地址、启动方式和访问权限。"))?;
    ensure!(
        !list.is_empty(),
        Invalid("没有找到当前可以使用的 MCP 工具。")
    );
    Ok(json!(
        list.into_iter()
            .map(|(mcp, description)| json!({"mcp":mcp,"description":description}))
            .collect::<Vec<_>>()
    ))
}

pub(super) struct Call {
    source: Source,
    target: McpTool,
    args: Value,
    deadline: Duration,
}
fn failed(msg: &str) -> Delivery {
    (
        Report {
            outcome: Outcome::Failed,
            output: msg.into(),
        },
        vec![],
    )
}
impl Call {
    pub(super) fn check(slot: Registration, params: String) -> Result<Self> {
        let source = Source::load(&slot.path)?;
        ensure!(source.digest() == slot.digest, "registration changed");
        let target = slot.tool.mcp.ok_or(Invalid("工具已移除。"))?;
        ensure!(source.origin() == target.origin, "endpoint changed");
        let args: Value = serde_json::from_str(&params)?;
        ensure!(
            args.is_object() && jsonschema::validator_for(&target.schema)?.is_valid(&args),
            "invocation mismatch"
        );
        Ok(Self {
            source,
            target,
            args,
            deadline: Duration::from_secs(u64::from(slot.tool.seconds)),
        })
    }
    pub(super) async fn run(
        self,
        stop: Arc<AtomicBool>,
        authorized: impl Future<Output = bool>,
    ) -> Result<Delivery> {
        let dir = tempfile::tempdir()?;
        let run = async {
            let client = self.source.connect(dir.path()).await?;
            let options = self.source.definitions(&client).await?;
            if !options.iter().any(|(m, _)| *m == self.target) {
                let _ = client.cancel().await;
                return Ok(failed("服务或工具定义已改变，没有调用。请重新核对并登记。"));
            }
            if !authorized.await || stop.load(Ordering::Acquire) {
                let _ = client.cancel().await;
                return Ok(failed("没有再次确认到有效授权，未发送工具调用。"));
            }
            let request = CallToolRequestParams::new(self.target.name)
                .with_arguments(self.args.as_object().expect("validated object").clone());
            let response = client.call_tool_once(request).await;
            let _ = timeout(Duration::from_secs(1), client.cancel()).await;
            match response? {
                CallToolResponse::Complete(output) => collect(serde_json::to_value(output)?),
                _ => bail!("awaiting further input or external acknowledgment"),
            }
        };
        let cancel = async {
            while !stop.load(Ordering::Acquire) {
                tokio::time::sleep(Duration::from_millis(80)).await
            }
        };
        tokio::select! {biased;
            _=cancel=>bail!("cancelled while waiting for MCP"),
            value=timeout(self.deadline,run)=>value?,
        }
    }
}

fn collect(result: Value) -> Result<Delivery> {
    let mut lines = Vec::<String>::new();
    let failed = result["isError"].as_bool() == Some(true);
    let mut files = Vec::new();
    let mut total = 0;
    for item in result["content"].as_array().into_iter().flatten() {
        match item["type"].as_str() {
            Some("text") => lines.push(item["text"].as_str().unwrap_or_default().to_owned()),
            Some("image" | "audio") if !failed => {
                let ext = match item["mimeType"].as_str() {
                    Some("image/png") => "png",
                    Some("image/jpeg") => "jpg",
                    Some("image/webp") => "webp",
                    Some("audio/mpeg") => "mp3",
                    Some("audio/wav") => "wav",
                    _ => {
                        lines.push("有未识别的音频或图像，未保存。".into());
                        continue;
                    }
                };
                let data = item["data"].as_str().unwrap_or_default();
                let Ok(bytes) = STANDARD.decode(data) else {
                    lines.push("媒体内容格式错误，未保存。".into());
                    continue;
                };
                if bytes.is_empty() || files.len() >= 12 || total + bytes.len() > ARTIFACT_BYTES {
                    lines.push("部分工具附件超过本次输出预算，未保存。".into());
                    continue;
                }
                total += bytes.len();
                files.push(Artifact {
                    name: format!("result-{}.{}", files.len() + 1, ext),
                    data: data.into(),
                })
            }
            Some("resource") if item["resource"]["text"].is_string() => lines.push(
                item["resource"]["text"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
            ),
            _ => lines.push("包含未自动打开的资源。".into()),
        }
    }
    if !result["structuredContent"].is_null() {
        let data = result["structuredContent"].to_string();
        if !lines.contains(&data) {
            lines.push(data)
        }
    }
    let mut output = lines.join("\n");
    if output.trim().is_empty() {
        output = if failed {
            "服务报告调用失败。"
        } else {
            "服务已返回，未附文字。"
        }
        .into()
    }
    if output.len() > OUTPUT_LIMIT {
        let note = "\n（以上为工具输出节选）";
        output.truncate(output.floor_char_boundary(OUTPUT_LIMIT - note.len()));
        output.push_str(note);
    }
    Ok((
        Report {
            outcome: if failed {
                Outcome::Failed
            } else {
                Outcome::Complete
            },
            output,
        },
        files,
    ))
}
