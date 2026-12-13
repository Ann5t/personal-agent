//! Pure validation and workflows. No disk, transport or provider access.
pub mod goals;
pub mod inbox;
pub mod pages;
mod reading;
mod retrieval;
pub mod runs;
pub mod tables;
pub mod web;
use agent_protocol::{
    Api, Choice, MAX_SOURCE_BYTES, MAX_TURN_BYTES, Model, Service, Upload, WebMode,
};
use base64::{Engine, engine::general_purpose::STANDARD};
pub use reading::{excerpt, pdf_text};
use sha2::{Digest, Sha256};
use url::{Host, Url};

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct Invalid(pub &'static str);
type Result<T> = std::result::Result<T, Invalid>;

pub fn label(input: &str) -> Result<String> {
    let input = input.trim();
    if input.is_empty() || input.chars().count() > 120 || input.chars().any(char::is_control) {
        return Err(Invalid("名称请填 1 到 120 个字，不能包含换行。"));
    }
    Ok(input.to_owned())
}

pub fn summary(text: &str, limit: usize) -> String {
    let compact = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = compact.chars();
    let mut result: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        result.push('…');
    }
    result
}

pub fn endpoint(input: &str) -> Result<String> {
    let error = || Invalid("请填写完整的 HTTPS 地址。本机服务也可以使用 http://127.0.0.1。");
    let url = Url::parse(input.trim()).map_err(|_| error())?;
    let local = match url.host() {
        Some(Host::Domain(host)) => host == "localhost",
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    };
    if !(url.scheme() == "https" || local && url.scheme() == "http")
        || url.host().is_none()
        || url.fragment().is_some()
        || url.query().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(error());
    }
    let mut base = url.as_str().trim_end_matches('/');
    for suffix in ["/chat/completions", "/models", "/responses"] {
        if let Some(prefix) = base.strip_suffix(suffix) {
            base = prefix;
            break;
        }
    }
    Ok(base.trim_end_matches('/').to_string())
}

/// An existing credential must never be moved to another site. The only
/// protocol upgrade is from the official DeepSeek search endpoint to its
/// combined model/search service on that exact same endpoint.
pub fn same_credentials(old: &Service, new: &Service) -> bool {
    old.endpoint == new.endpoint
        && (old.api == new.api
            || (old.api == Api::DeepseekSearch
                && new.api == Api::Deepseek
                && matches!(
                    old.endpoint.as_str(),
                    "https://api.deepseek.com" | "https://api.deepseek.com/v1"
                )))
}

pub const CHATGPT_API: &str = "https://api.openai.com/v1";
pub const CHATGPT_ORIGINATOR: &str = "personal_agent";
pub const USE_CHATGPT: Invalid =
    Invalid("OpenAI 请使用 ChatGPT 登录。其他厂商和自建接口可在“其他服务”中添加。");
pub fn openai_endpoint(endpoint: &str) -> bool {
    url::Url::parse(endpoint)
        .ok()
        .and_then(|u| {
            u.host_str().map(|host| {
                matches!(
                    host.trim_end_matches('.'),
                    "api.openai.com" | "auth.openai.com" | "chatgpt.com"
                )
            })
        })
        .unwrap_or_default()
}
pub fn check_provider(api: Api, endpoint: &str) -> Result<()> {
    if (api == Api::Chatgpt && endpoint != CHATGPT_API)
        || (api != Api::Chatgpt && openai_endpoint(endpoint))
    {
        return Err(USE_CHATGPT);
    }
    Ok(())
}

pub fn service(input: &mut Service) -> Result<()> {
    input.name = label(&input.name)?;
    input.endpoint = endpoint(&input.endpoint)?;
    check_provider(input.api, &input.endpoint)?;
    // A verified ChatGPT registration may still need consent or a catalog retry.
    // It cannot be configured via the general provider command.
    if input.api.is_model() && input.api != Api::Chatgpt && input.models.is_empty() {
        return Err(Invalid("请选择或输入一个模型。"));
    }
    if !input.api.is_model() && !input.models.is_empty() {
        return Err(Invalid("搜索来源不需要模型。"));
    }
    if input.models.len() > 256 {
        return Err(Invalid("一次最多接入 256 个模型。"));
    }
    let mut found = std::collections::HashSet::new();
    for model in &mut input.models {
        model.id = label(&model.id)?;
        model.name = if model.name.trim().is_empty() {
            model.id.clone()
        } else {
            label(&model.name)?
        };
        if !found.insert(model.id.clone()) {
            return Err(Invalid("这个模型已在名单里。"));
        }
        if model.effort.len() > 9
            || model.effort.iter().any(|e| {
                !matches!(
                    e.as_str(),
                    "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | "off"
                )
            })
        {
            return Err(Invalid("请选择接口支持的思考强度。"));
        }
        if model.native_search
            && !matches!(input.api, Api::Responses | Api::Deepseek | Api::Chatgpt)
        {
            return Err(Invalid("当前接口没有提供可调用的内置搜索。"));
        }
    }
    Ok(())
}

pub fn check_choice<'a>(
    choice: &Choice,
    services: &'a [Service],
) -> Result<(&'a Service, &'a Model)> {
    let service = services
        .iter()
        .find(|s| s.id == choice.service && s.api.is_model())
        .ok_or(Invalid("请先接入一个模型，再发送消息。"))?;
    check_provider(service.api, &service.endpoint)?;
    let model = service
        .models
        .iter()
        .find(|m| m.id == choice.model)
        .ok_or(Invalid("原来的模型不可用，请选择其他模型。"))?;
    if !choice.effort.is_empty() && !model.effort.contains(&choice.effort) {
        return Err(Invalid("这个模型不支持所选的思考强度。"));
    }
    if choice.web == WebMode::Model && !model.native_search {
        return Err(Invalid("当前模型没有已接入的内置搜索。"));
    }
    if choice.web == WebMode::Multiple {
        let ids: std::collections::HashSet<_> = choice.sources.iter().collect();
        if ids.is_empty()
            || ids.len() != choice.sources.len()
            || ids.len() > 6
            || ids.iter().any(|id| {
                !services
                    .iter()
                    .any(|s| s.api.independent_search() && &s.id == *id)
            })
        {
            return Err(Invalid("请选择 1 至 6 个已接入的独立搜索来源。"));
        }
    } else if !choice.sources.is_empty() {
        return Err(Invalid("只在多源搜索时可以指定搜索来源。"));
    }
    Ok((service, model))
}

pub fn digest(data: &[u8]) -> String {
    use std::fmt::Write;
    let mut output = String::with_capacity(64);
    for byte in Sha256::digest(data) {
        write!(&mut output, "{byte:02x}").expect("string formatting is infallible");
    }
    output
}

pub struct PreparedFile {
    pub name: String,
    pub mime: String,
    pub data: Vec<u8>,
    pub text: String,
    pub shared: bool,
    pub digest: String,
}

fn detect(name: &str, data: &[u8]) -> &'static str {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        return "image/png";
    }
    if data.starts_with(b"\xff\xd8\xff") {
        return "image/jpeg";
    }
    if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        return "image/gif";
    }
    if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP") {
        return "image/webp";
    }
    if data.starts_with(b"%PDF-") {
        return "application/pdf";
    }
    let ext = name
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if matches!(
        ext.as_str(),
        "txt"
            | "md"
            | "markdown"
            | "csv"
            | "tsv"
            | "json"
            | "yaml"
            | "yml"
            | "ini"
            | "toml"
            | "py"
            | "rs"
            | "js"
            | "ts"
            | "java"
            | "log"
            | "xml"
            | "html"
            | "htm"
            | "c"
            | "h"
            | "cpp"
            | "s"
            | "sh"
            | "tex"
            | "css"
            | "kt"
            | "go"
            | "sql"
    ) && !data.contains(&0)
        && std::str::from_utf8(data).is_ok()
    {
        return if ext == "md" || ext == "markdown" {
            "text/markdown"
        } else {
            "text/plain"
        };
    }
    "application/octet-stream"
}

/// Uploaded files and imported versions use the same name, type and text rules.
/// The caller passes original bytes. Never trust archived MIME or text copies.
pub fn prepare_bytes(
    file_name: &str,
    data: Vec<u8>,
    shared: bool,
    pages: &[String],
) -> Result<PreparedFile> {
    if data.len() > MAX_SOURCE_BYTES {
        return Err(Invalid("单份文件不能超过 16 MB。"));
    }
    let name = file_name.trim();
    if name.is_empty()
        || name.chars().count() > 255
        || name.contains(['/', '\\'])
        || matches!(name, "." | "..")
        || name
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
    {
        return Err(Invalid("文件名无效，请重命名后再添加。"));
    }
    let mime = detect(name, &data);
    let text = if mime == "application/pdf" {
        pdf_text(pages)?
    } else if mime.starts_with("text/") {
        let raw = std::str::from_utf8(&data)
            .unwrap_or_default()
            .trim_start_matches('\u{feff}');
        raw.chars().take(400_000).collect()
    } else {
        String::new()
    };
    let digest = digest(&data);
    Ok(PreparedFile {
        name: name.to_owned(),
        mime: mime.to_string(),
        data,
        text,
        shared,
        digest,
    })
}

pub fn prepare(files: &[Upload]) -> Result<Vec<PreparedFile>> {
    if files.len() > 12 {
        return Err(Invalid("一次最多添加 12 份文件。"));
    }
    let mut total = 0;
    files
        .iter()
        .map(|file| {
            if file.data.len() > MAX_SOURCE_BYTES.div_ceil(3) * 4 {
                return Err(Invalid("单份文件不能超过 16 MB。"));
            }
            let data = STANDARD
                .decode(&file.data)
                .map_err(|_| Invalid("读取文件失败，请重新选择。"))?;
            total += data.len();
            if data.len() > MAX_SOURCE_BYTES || total > MAX_TURN_BYTES {
                return Err(Invalid("单份不超过 16 MB，一次最多 24 MB。请分批添加。"));
            }
            prepare_bytes(&file.name, data, file.shared, &file.pages)
        })
        .collect()
}

/// Uses contiguous fragments so a two-character Chinese term is never lost to a trigram index.
pub fn relevance(query: &str, name: &str, body: &str) -> usize {
    let q = query.to_lowercase();
    let name = name.to_lowercase();
    let text = body.to_lowercase();
    let mut terms = std::collections::BTreeSet::new();
    for token in q
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
    {
        terms.insert(token.to_string());
        let letters: Vec<_> = token.chars().take(90).collect();
        if letters.iter().any(|c| *c >= '\u{3400}') {
            for pair in letters.windows(2) {
                terms.insert(pair.iter().collect());
            }
        }
    }
    let lexical: usize = terms
        .iter()
        .filter(|t| t.chars().count() > 1 && !retrieval::stop_word(t))
        .take(96)
        .map(|term| {
            let weight = term.chars().count().min(16);
            if name.contains(term) {
                5 * weight
            } else if text.contains(term) {
                weight
            } else {
                0
            }
        })
        .sum();
    lexical + retrieval::hints(&q, &name, &text)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn endpoint_excludes_credentials_and_plain_internet() {
        assert_eq!(
            endpoint("  https://example.org/v1/chat/completions/ ").unwrap(),
            "https://example.org/v1"
        );
        assert!(endpoint("http://[::1]:8021/v1").is_ok());
        for url in [
            "http://example.org/v1",
            "https://user:pass@example.org",
            "https://x.test?k=123",
            "file:///a",
            "https://host/#abc",
        ] {
            assert!(endpoint(url).is_err());
        }
    }
    #[test]
    fn unicode_search_and_truncation() {
        assert!(
            relevance("读书会要准备什么？", "本周读书会.md", "")
                > relevance("读书会要准备什么？", "方案", "维护需求")
        );
        assert_eq!(summary("  简单\n 举例😊 ", 4), "简单 举…");
        assert!(relevance("ARM64", "arm64", "") > 0);
    }
    #[test]
    fn file_type_does_not_come_from_client() {
        let mut upload = Upload {
            name: "摘录.txt".into(),
            data: STANDARD.encode("一行文字"),
            pages: vec![],
            mime: "image/png".into(),
            shared: true,
        };
        assert_eq!(prepare(&[upload.clone()]).unwrap()[0].mime, "text/plain");
        upload.name = "../原件.txt".into();
        assert!(prepare(&[upload]).is_err());
    }
}
