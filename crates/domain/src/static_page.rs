//! Freeze a static page with only the visible web assets underneath it. Neither
//! an archive name nor a URL supplied by the renderer is a filesystem path.
use crate::Result;
use crate::{Invalid, workfiles::portable};
use agent_protocol::preview::{Asset, MAX_ASSETS, PAGE_BYTES, Page, RESOURCE_BYTES};
use base64::{Engine, engine::general_purpose::STANDARD};

fn require(valid: bool, message: Invalid) -> Result<()> {
    valid.then_some(()).ok_or(message)
}

fn visible(path: &str) -> bool {
    portable(path)
        && !path.split('/').any(|s| {
            s.starts_with('.')
                || ["node_modules", "__MACOSX", "__pycache__"]
                    .iter()
                    .any(|t| t.eq_ignore_ascii_case(s))
        })
}
fn mime(path: &str) -> Option<&'static str> {
    if !visible(path) {
        return None;
    }
    let ext = path.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match ext.as_str() {
        "js" | "mjs" => "text/javascript",
        "css" => "text/css",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "avif" => "image/avif",
        "svg" => "image/svg+xml",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        _ => return None,
    })
}
pub fn resource_of(entry: &str, name: &str) -> bool {
    let prefix = entry.rfind('/').map_or("", |i| &entry[..=i]);
    name.strip_prefix(prefix).and_then(mime).is_some()
}
pub fn usable(html: &str) -> bool {
    !html.trim().is_empty() && !html.contains('\0') && html.len() <= PAGE_BYTES
}

pub fn static_site<'a>(
    entry: &str,
    files: impl IntoIterator<Item = (&'a str, &'a [u8])>,
) -> Result<Page> {
    const ENTRY: Invalid = Invalid("请选择文件夹里的 UTF-8 HTML 网页作为入口。");
    const LARGE: Invalid = Invalid(
        "这个网页包含过多资源。可单独提交构建好的静态网页目录，包含最多 512 份、合计 12 MiB 的脚本、样式、图片和字体。",
    );
    require(
        visible(entry)
            && entry.rsplit_once('.').is_some_and(|(_, x)| {
                x.eq_ignore_ascii_case("html") || x.eq_ignore_ascii_case("htm")
            }),
        ENTRY,
    )?;
    let root = entry.rfind('/').map_or("", |i| &entry[..=i]);
    let mut out = Page::default();
    let mut size = 0;
    for (full, data) in files {
        let Some(name) = full.strip_prefix(root) else {
            continue;
        };
        if full == entry {
            require(
                out.html.is_empty() && data.len() <= PAGE_BYTES,
                Invalid("预览入口需要是 2 MiB 以内的单份 HTML。"),
            )?;
            out.html = std::str::from_utf8(data).map_err(|_| ENTRY)?.to_owned();
        } else if let Some(kind) = mime(name) {
            require(
                out.assets.len() < MAX_ASSETS && data.len() <= RESOURCE_BYTES - size,
                LARGE,
            )?;
            size += data.len();
            let asset = Asset {
                mime: kind.into(),
                data: STANDARD.encode(data),
            };
            require(out.assets.insert(name.into(), asset).is_none(), ENTRY)?;
        }
    }
    require(usable(&out.html), ENTRY)?;
    Ok(out)
}
pub fn valid(site: &Page) -> bool {
    if !usable(&site.html) || site.assets.len() > MAX_ASSETS {
        return false;
    }
    let mut remaining = RESOURCE_BYTES;
    for (name, asset) in &site.assets {
        if mime(name) != Some(&asset.mime) || asset.data.len() > remaining.div_ceil(3) * 4 {
            return false;
        }
        let Ok(data) = STANDARD.decode(&asset.data) else {
            return false;
        };
        if data.len() > remaining {
            return false;
        }
        remaining -= data.len();
    }
    true
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn limits_to_static_assets_in_the_selected_folder() {
        let raw = [
            "index.html",
            "app/env.json",
            "app/server.sh",
            "app/index.html",
            "app/other.html",
            "app/.git/config.js",
            "main.js",
            "app/node_modules/track.js",
            "app/.hidden.css",
            "app/风 格.css",
            "app/src/app.mjs",
            "app/assets/chart.png",
            "app/../other.js",
        ];
        let files = raw.iter().map(|p| (*p, b"ok".as_slice()));
        let mut page = static_site("app/index.html", files).unwrap();
        assert!(valid(&page));
        assert_eq!(page.assets.len(), 3);
        assert!(page.assets.contains_key("风 格.css"));
        page.assets.get_mut("风 格.css").unwrap().mime = "text/html".into();
        assert!(!valid(&page));
    }
}
