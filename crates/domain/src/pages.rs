//! Plain text for file cards and readers. Never send document markup into
//! the app as a DOM tree. This parser has no network or script runtime.
use dom_query::Document;

pub fn is_page(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm"))
}

fn heading(doc: &Document) -> String {
    let title = doc.select("head > title").first().text();
    if title.trim().is_empty() {
        super::summary(&doc.select("body h1").first().text(), 90)
    } else {
        super::summary(&title, 90)
    }
}

/// This receives the same short excerpt as other file cards, not the entire
/// source. Even if the title is missing, avoid showing arbitrary tags or JS.
pub fn card(snippet: &str) -> String {
    let title = heading(&Document::from(snippet));
    if title.trim().is_empty() {
        "HTML 网页".into()
    } else {
        title
    }
}

pub fn readable(name: &str, source: &str) -> Option<(String, String)> {
    if !is_page(name) {
        return None;
    }
    let doc = Document::from(&source[..source.floor_char_boundary(96 * 1024)]);
    doc.select(
        "style,script,template,iframe,object,noscript,svg,canvas,[hidden],[aria-hidden=true]",
    )
    .remove();
    let title = heading(&doc);
    let text = doc.select("body").formatted_text();
    let mut lines = Vec::new();
    let mut total = 0;
    for line in text.lines().map(str::trim).filter(|s| !s.is_empty()) {
        if lines.is_empty() && line == title {
            continue;
        }
        let clean = line.split_whitespace().collect::<Vec<_>>().join(" ");
        let part = clean.chars().take(2200 - total + 1).collect::<String>();
        let length = part.chars().count();
        if total + length > 2200 || lines.len() >= 24 {
            if lines.len() < 24 {
                lines.push(part.chars().take(2200 - total).collect())
            }
            lines.push("…".to_owned());
            break;
        }
        lines.push(part);
        total += length
    }
    Some((title, lines.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn excerpts_do_not_render_resources_or_show_code() {
        let source = r#"<title> 车票 &amp; 预约 </title><style>BODY{color:green}</style><body><p>预约</p>
          <img src="https://single-page.invalid"><script>alert(3)</script>
          <iframe>拦截</iframe><span hidden>不要读</span><em>明早八点</em><b>到</b></body>"#;
        let (title, text) = readable("车票.HTM", source).unwrap();
        assert_eq!(title, "车票 & 预约");
        assert_eq!(card(source), title);
        assert!(text.contains("预约") && text.contains("明早八点"));
        for excluded in ["color:", "alert", "invalid", "不要读", "拦截", "<img"] {
            assert!(!text.contains(excluded))
        }
        assert!(readable("车票.txt", source).is_none());
        assert_eq!(card("<!doctype html><script>alert(1)"), "HTML 网页");
    }
    #[test]
    fn no_static_copy_and_long_text_are_explicit() {
        let (title, body) = readable("inline.html", "<h1>标题</h1><script>run()</script>").unwrap();
        assert_eq!(title, "标题");
        assert_eq!(body, "");
        let (_, body) = readable("inline.html", &"说明".repeat(70000)).unwrap();
        assert!(body.ends_with('…'));
        assert!(body.chars().count() < 2210);
    }
}
