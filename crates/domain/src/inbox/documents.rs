//! Passive handling of public notices. This module has no network client.
use dom_query::Document;
use url::Url;

pub fn public_page(raw: &str) -> Option<Url> {
    if raw.len() > 2048 || raw.contains(['\\', '\n', '\r', '\t']) {
        return None;
    }
    let mut url = Url::parse(raw).ok()?;
    url.set_fragment(None);
    let domain = url.domain()?;
    if url.scheme() != "https"
        || url.port_or_known_default() != Some(443)
        || !url.username().is_empty()
        || url.password().is_some()
        || !domain.contains('.')
        || domain.len() > 253
        || domain.split('.').any(|s| {
            s.is_empty()
                || s.len() > 63
                || s.starts_with('-')
                || s.ends_with('-')
                || !s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
        || [
            ".local",
            ".lan",
            ".localhost",
            ".arpa",
            ".internal",
            ".home",
            ".localdomain",
            ".onion",
        ]
        .iter()
        .any(|s| domain.ends_with(s))
        || domain.rsplit('.').next()?.len() < 2
    {
        return None;
    }
    // Do not follow opaque URLs with session tokens, redirections, signatures or tracking IDs.
    let mut items = vec![];
    for (name, value) in url.query_pairs() {
        let key = name.to_ascii_lowercase();
        if key.starts_with("utm_") || matches!(key.as_str(), "gclid" | "fbclid") {
            continue;
        }
        if !matches!(
            key.as_str(),
            "id" | "aid"
                | "page"
                | "article"
                | "articleid"
                | "fileid"
                | "catid"
                | "newsid"
                | "type"
                | "p"
        ) || value.len() > 16
            || !value.bytes().all(|c| c.is_ascii_digit())
            || items.len() >= 4
        {
            return None;
        }
        items.push((name.into_owned(), value.into_owned()));
    }
    url.set_query(None);
    if !items.is_empty() {
        url.query_pairs_mut().extend_pairs(items);
    }
    Some(url)
}

fn clean_name(label: &str, ext: &str) -> String {
    let safe=label.chars().filter(|c|!c.is_control()&&!matches!(c,'\\'|'/'|':'|'*'|'?'|'"'|'<'|'>'|'|'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')).collect::<String>();
    let base = safe.trim().trim_end_matches([' ', '.']);
    let stem = base
        .rsplit_once('.')
        .filter(|(_, suffix)| suffix.eq_ignore_ascii_case(ext))
        .map_or(base, |(s, _)| s);
    let title = crate::summary(stem, 64);
    if title.is_empty() {
        format!("通知附件.{ext}")
    } else {
        format!("{title}.{ext}")
    }
}

/// A passive attachment needs both a safe extension and the expected signature.
/// Neither an HTTP Content-Type nor a download label alone gets to choose a filename.
fn suffix(raw: &str, extra: bool) -> Option<String> {
    let ext = raw.trim().rsplit_once('.')?.1.to_ascii_lowercase();
    (ext == "pdf"
        || extra
            && matches!(
                ext.as_str(),
                "docx"
                    | "pptx"
                    | "xlsx"
                    | "doc"
                    | "xls"
                    | "ppt"
                    | "odt"
                    | "ods"
                    | "odp"
                    | "zip"
                    | "png"
                    | "jpg"
                    | "jpeg"
                    | "webp"
                    | "gif"
            ))
    .then_some(ext)
}

pub fn verified_name(
    link: &Url,
    label: &str,
    head: &[u8],
    tail: &[u8],
    extra: bool,
) -> Option<String> {
    let ext = if (head.starts_with(b"%PDF-1.") || head.starts_with(b"%PDF-2."))
        && head.len() >= 16
        && tail.windows(5).any(|w| w == b"%%EOF")
    {
        "pdf".to_string()
    } else {
        let ext = suffix(link.path(), extra).or_else(|| suffix(label, extra))?;
        let valid = match ext.as_str() {
            "docx" | "xlsx" | "pptx" | "zip" | "odt" | "ods" | "odp" => {
                head.starts_with(b"PK\x03\x04") && tail.windows(4).any(|w| w == b"PK\x05\x06")
            }
            "doc" | "xls" | "ppt" => {
                head.starts_with(b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1") && head.len() >= 512
            }
            "png" => {
                head.starts_with(b"\x89PNG\r\n\x1a\n") && tail.windows(4).any(|w| w == b"IEND")
            }
            "jpg" | "jpeg" => {
                head.starts_with(&[0xff, 0xd8, 0xff]) && tail.ends_with(&[0xff, 0xd9])
            }
            "webp" => head.starts_with(b"RIFF") && head.get(8..12) == Some(b"WEBP"),
            "gif" => head.starts_with(b"GIF89a") || head.starts_with(b"GIF87a"),
            _ => false,
        };
        if !valid {
            return None;
        }
        ext
    };
    Some(clean_name(label, &ext))
}

/// Only public same-origin links. Ignore scripts, document-supplied base
/// URLs and frames. Fetching a notice never recurses into linked pages.
pub fn attachments(base: &Url, html: &str, extra: bool) -> Vec<(Url, String)> {
    let doc = Document::from(html);
    let mut out = Vec::new();
    doc.select("nav,footer,header,aside,script,style,iframe,template")
        .remove();
    for link in doc.select("a[href]").iter().take(240) {
        let Some(href) = link.attr("href") else {
            continue;
        };
        let Some(file) = base
            .join(href.as_ref())
            .ok()
            .and_then(|url| public_page(url.as_str()))
        else {
            continue;
        };
        let label = link.text();
        if file.origin() != base.origin() || out.iter().any(|(url, _)| url == &file) {
            continue;
        }
        let Some(ext) = suffix(file.path(), extra).or_else(|| suffix(&label, extra)) else {
            continue;
        };
        let title = if label.trim().is_empty() {
            format!("附件 {}", out.len() + 1)
        } else {
            label.to_string()
        };
        out.push((file, clean_name(&title, &ext)));
        if out.len() == 8 {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn never_follow_cross_origin_or_authenticated_links() {
        for link in [
            "http://events.org/file.pdf",
            "https://127.1/file.pdf",
            "https://[::1]/",
            "https://host.local/a",
            "https://app.localhost/",
            "https://name:password@event.org/",
            "https://event.org:8443/",
            "https://event.org/?token=1",
            "https://event.org/?id=%2fetc",
            "https://news/",
            "file:///a.pdf",
        ] {
            assert!(public_page(link).is_none(), "{link}");
        }
        let url =
            public_page("https://events.example.org/item/?id=12&utm_source=tag#more").unwrap();
        assert_eq!(url.as_str(), "https://events.example.org/item/?id=12");
        let files = attachments(
            &url,
            r#"<base href="https://other.org">
           <a href="//other.org/a.pdf">另一个网站</a><a href="javascript:void(0)">展开.pdf</a>
           <a href="../notice.pdf?token=123">私密</a>
           <footer><a href="/copyright.pdf">版权</a></footer>
           <a href="/doc.pdf">报名通知</a><a href="/doc.pdf">重复</a>
           <a href="GetFile?id=2">附表.PDF</a><a href="other.pdf">更多</a><a href="/other.xlsx">报名表</a>"#,
            false,
        );
        assert_eq!(files.len(), 3);
        assert_eq!(files[0].0.as_str(), "https://events.example.org/doc.pdf");
        assert_eq!(files[0].1, "报名通知.pdf");
        assert_eq!(
            files[1].0.as_str(),
            "https://events.example.org/item/GetFile?id=2"
        );
        for fake in [
            b"%PDF-1.5 truncated content".as_slice(),
            b"<html>not a PDF</html>",
            b"MZ executable",
        ] {
            assert!(verified_name(&files[0].0, "test.pdf", fake, fake, true).is_none())
        }
        let extra = attachments(
            &url,
            r#"<a href="form.xlsx">登记</a><a href="/a.docx">章程</a><a href="/x.exe">安装</a>"#,
            true,
        );
        assert_eq!(extra.len(), 2);
        assert_eq!(extra[0].1, "登记.xlsx");
        assert_eq!(
            verified_name(&extra[1].0, "章程", b"PK\x03\x04", b"PK\x05\x06", true).as_deref(),
            Some("章程.docx")
        );
        assert!(verified_name(&extra[1].0, "章程", b"PK\x03\x04", b"PK\x05\x06", false).is_none());
    }
}
