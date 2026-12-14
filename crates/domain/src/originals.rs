//! Opt-in remote parsing is separate from accepting/storing local files.
use crate::Invalid;
use agent_protocol::{Api, Document, Service};

pub fn deepseek_root(service: &Service, model: &str) -> Option<String> {
    let base = crate::endpoint(&service.endpoint).ok()?;
    let root = base.strip_suffix("/v1").unwrap_or(&base);
    // Loopback supports a self-hosted adapter with the same Files contract.
    (service.api == Api::Deepseek
        && model == "deepseek-flash"
        && (root == "https://api.deepseek.com"
            || root.starts_with("http://127.0.0.1:")
            || root.starts_with("http://localhost:")))
    .then(|| root.to_owned())
}

pub fn purpose(d: &Document) -> Result<&'static str, Invalid> {
    let ext = d
        .name
        .rsplit_once('.')
        .map(|(_, s)| s.to_ascii_lowercase())
        .unwrap_or_default();
    let layout = matches!(
        d.mime.as_str(),
        "application/pdf"
            | "application/msword"
            | "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
            | "application/vnd.openxmlformats-officedocument.presentationml.presentation"
            | "application/vnd.ms-powerpoint"
            | "image/jpeg"
            | "image/png"
            | "image/webp"
            | "image/gif"
            | "image/bmp"
            | "image/tiff"
    );
    let user = d.mime.starts_with("text/")
        || matches!(
            d.mime.as_str(),
            "application/epub+zip"
                | "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
                | "application/vnd.ms-excel"
                | "application/json"
                | "application/xml"
        )
        || ext == "mobi";
    if layout {
        if d.size > 100 * 1024 * 1024 {
            return Err(Invalid(
                "这份原件超出 DeepSeek 解析接口的 100 MiB 上限。取消整份解析，仍可保存和按需读取。",
            ));
        }
        return Ok("rich_layout_recognition");
    }
    if user {
        if d.size > 32 * 1024 * 1024 {
            return Err(Invalid(
                "这份原件超出 DeepSeek 数据文件接口的 32 MiB 上限。取消整份解析，仍可保存和按需读取。",
            ));
        }
        return Ok("user_data");
    }
    Err(Invalid(
        "DeepSeek 不能直接解析所选格式。取消整份解析后，仍可保存和按需读取。",
    ))
}
