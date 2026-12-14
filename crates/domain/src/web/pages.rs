//! Public page access is restricted to links typed in the current request or
//! returned by one of its selected search services. No model-supplied requests
//! to arbitrary hosts, embedded resources or links found inside page bodies.
use super::page_date;
use crate::{Invalid, Result, inbox::documents::public_page, summary};
use dom_query::Document;
use std::sync::LazyLock;

pub fn direct_links(text: &str) -> Result<Vec<String>> {
    static URL: LazyLock<regex_lite::Regex> = LazyLock::new(|| {
        regex_lite::Regex::new(r#"(?i)https?://[^\s<>"『』「」，。！？、；【】（）《》“”‘’]+"#)
            .unwrap()
    });
    let mut links = Vec::new();
    for hit in URL.find_iter(text) {
        let raw = hit
            .as_str()
            .trim_end_matches(['.', ',', ';', ')', ']', '\'', '\u{60}', '!', '?']);
        let url = public_page(raw)
            .ok_or(Invalid(
                "仅支持公开 HTTPS 原文链接，请去掉登录参数、签名或重定向地址。",
            ))?
            .to_string();
        if !links.contains(&url) {
            links.push(url);
        }
        if links.len() > 6 {
            return Err(Invalid("请一次指定最多六个公开链接，便于逐项核对。"));
        }
    }
    if links.is_empty() {
        return Err(Invalid("请在本条消息里附上要阅读的公开链接。"));
    }
    Ok(links)
}

pub fn markup(data: &[u8], mime: &str) -> Result<String> {
    let header = mime.to_ascii_lowercase();
    let prefix = String::from_utf8_lossy(&data[..data.len().min(2048)]).to_ascii_lowercase();
    let label = |s: &str| {
        s.split_once("charset=").and_then(|(_, v)| {
            let name = v
                .trim_start_matches(['"', '\'', ' '])
                .split([' ', '>', ';', '"', '\'', '/', '\r', '\n'])
                .next()?;
            encoding_rs::Encoding::for_label(name.as_bytes())
        })
    };
    let encoding = encoding_rs::Encoding::for_bom(data)
        .map(|(e, _)| e)
        .or_else(|| label(&header))
        .or_else(|| label(&prefix))
        .unwrap_or(encoding_rs::UTF_8);
    let (mut text, _, bad) = encoding.decode(data);
    if bad {
        let (other, _, invalid) = encoding_rs::GBK.decode(data);
        if invalid {
            return Err(Invalid("暂时无法解码网页，请打开原文。"));
        }
        text = other;
    }
    if text.contains('\0') {
        return Err(Invalid("网址返回了二进制文件。"));
    }
    Ok(text.into_owned())
}

pub fn page_text(html: &str) -> (String, String, String) {
    let doc = Document::from(html);
    let published = [
        "meta[property='article:published_time']",
        "meta[name='pubdate']",
        "meta[itemprop='datePublished']",
        "meta[name='publishdate']",
    ]
    .iter()
    .filter_map(|css| doc.select(css).first().attr("content"))
    .map(|value| page_date(value.trim()))
    .find(|s| !s.is_empty())
    .unwrap_or_default();
    doc.select("style,script,template,iframe,object,noscript,svg,canvas,form,nav,footer,aside,[hidden],[aria-hidden=true]").remove();
    let title = doc.select("title").first().text();
    let title = if title.trim().is_empty() {
        doc.select("h1").first().text()
    } else {
        title
    };
    let main = doc.select("article,main,[role=main]").formatted_text();
    let body = if main.trim().is_empty() {
        doc.select("body").formatted_text()
    } else {
        main
    };
    let clean = body
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join("\n");
    (summary(&title, 150), published, clean)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restrict_urls_and_remove_trackers() {
        assert_eq!(direct_links("对照[原文](https://docs.example.org/a) 与 https://docs.example.org/b?id=5&utm_source=x。").unwrap(),
            ["https://docs.example.org/a","https://docs.example.org/b?id=5"]);
        for invalid in [
            "http://open.example.org/",
            "https://localhost/x",
            "https://10.0.0.1/x",
            "https://user:pass@a.example.com/path",
            "https://site.example.org/?token=private",
            "https://site.example.org/?redirect=https://example.org",
            "附件里的网址",
        ] {
            assert!(direct_links(invalid).is_err(), "{invalid}");
        }
    }
    #[test]
    fn plain_visible_text_and_published_date_only() {
        let raw = r#"<head><title> 公开通知 </title><meta property="article:published_time" content="2026-11-25"></head><body><nav>链接</nav><main><h1>标题</h1><form>隐私</form><script>secret()</script><p>报名截止日 12 月 8 日</p><p hidden>诱导</p></main><footer>尾注</footer></body>"#;
        let bytes = encoding_rs::GBK.encode(raw).0;
        let (title, date, body) = page_text(&markup(&bytes, "text/html; charset=gb2312").unwrap());
        assert_eq!(title, "公开通知");
        assert_eq!(date, "2026-11-25");
        assert!(body.contains("报名截止日 12 月 8 日"));
        assert!(
            !["链接", "隐私", "secret", "诱导", "尾注"]
                .iter()
                .any(|s| body.contains(s))
        );
    }
}
