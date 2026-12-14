//! Limits and identity rules shared by interactive searches and the personal inbox.
mod calendar;
mod pages;
use crate::{Invalid, Result, summary};
use agent_protocol::{Choice, Citation, Details, Model, SearchCheck, Service, WebMode, now_ms};
pub use calendar::{calendar, evidence_error, on_day, page_date, query_for_day, usable_sources};
pub use pages::{direct_links, markup, page_text};
use url::Url;

pub const MAX_HITS: usize = 5;
pub const MAX_WORDS: usize = 120;

/// Only this value can reach a standalone search adapter. Never fall back to the
/// user's original message, an attachment, a project title or a previous query.
pub fn public_terms(value: &str) -> Result<String> {
    let terms = value.trim();
    if terms.is_empty() || terms.chars().count() > MAX_WORDS || terms.chars().any(char::is_control)
    {
        return Err(Invalid("请填写不超过 120 个字的公开检索词。"));
    }
    let lower = terms.to_lowercase();
    if [
        "sk-",
        "bearer ",
        "api_key=",
        "token=",
        "-----begin ",
        "password=",
        "ghp_",
        "github_pat_",
    ]
    .iter()
    .any(|s| lower.contains(s))
    {
        return Err(Invalid("检索词里可能有密钥，请移除后再试。"));
    }
    Ok(terms.to_string())
}

pub fn native(choice: &Choice, model: &Model) -> bool {
    model.native_search
        && match choice.web {
            WebMode::Off => false,
            WebMode::Model => true,
            WebMode::Multiple => !choice.sources.contains(&choice.service),
        }
}

pub fn select(choice: &Choice, query: &str, services: &[Service]) -> Result<Vec<Service>> {
    if choice.web != WebMode::Multiple {
        if !query.is_empty() {
            return Err(Invalid("联网选项已更改，请重新确认检索范围。"));
        }
        return Ok(vec![]);
    }
    public_terms(query)?;
    let mut out: Vec<Service> = Vec::new();
    for id in &choice.sources {
        let source = services
            .iter()
            .find(|s| &s.id == id && s.api.independent_search())
            .ok_or(Invalid("搜索服务已更改，请重新选择。"))?;
        if out
            .iter()
            .any(|s| s.endpoint == source.endpoint && s.api == source.api)
        {
            return Err(Invalid("同一搜索接口只需选一次。"));
        }
        out.push(source.clone());
    }
    Ok(out)
}

/// A result can be opened by the user. It is never fetched just because it
/// appeared in web results or because the model emitted a link.
pub fn citation(url: &str, title: &str, excerpt: &str) -> Option<Citation> {
    if url.len() > 2048 || url.chars().any(char::is_control) {
        return None;
    }
    let link = Url::parse(url).ok()?;
    if !matches!(link.scheme(), "http" | "https")
        || !link.username().is_empty()
        || link.password().is_some()
    {
        return None;
    }
    let domain = link.host_str()?;
    Some(Citation {
        url: link.as_str().to_string(),
        title: summary(
            if title.trim().is_empty() {
                domain
            } else {
                title
            },
            160,
        ),
        excerpt: summary(excerpt, 360),
        ..Citation::default()
    })
}

pub fn identity(raw: &str) -> String {
    let Ok(mut url) = Url::parse(raw) else {
        return raw.to_string();
    };
    if !url
        .fragment()
        .is_some_and(|frag| frag.starts_with('/') || frag.starts_with('!'))
    {
        url.set_fragment(None);
    }
    if url.query().is_some() {
        let args: Vec<_> = url
            .query_pairs()
            .filter(|(key, _)| {
                let name = key.to_ascii_lowercase();
                !name.starts_with("utm_")
                    && !matches!(name.as_str(), "gclid" | "fbclid" | "msclkid")
            })
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        url.set_query(None);
        if !args.is_empty() {
            url.query_pairs_mut().extend_pairs(args);
        }
    }
    url.to_string()
}

pub fn merge(links: &mut Vec<Citation>, incoming: Citation) {
    let key = identity(&incoming.url);
    let Some(existing) = links
        .iter_mut()
        .find(|c| !c.url.is_empty() && identity(&c.url) == key)
    else {
        links.push(incoming);
        return;
    };
    for id in incoming.via {
        if !existing.via.contains(&id) {
            existing.via.push(id);
        }
    }
    for pos in incoming.anchors {
        if existing.anchors.len() < 24 && !existing.anchors.contains(&pos) {
            existing.anchors.push(pos);
        }
    }
    if incoming.opened_at.is_some() && incoming.opened_at >= existing.opened_at {
        existing.opened_at = incoming.opened_at;
        if !incoming.title.is_empty() {
            existing.title = incoming.title;
        }
        if !incoming.page_date.is_empty() {
            existing.page_date.clone_from(&incoming.page_date);
        }
        if !incoming.excerpt.is_empty() {
            existing.excerpt.clone_from(&incoming.excerpt);
        }
    }
    if existing.excerpt.is_empty() {
        existing.excerpt = incoming.excerpt;
    }
    if existing.page_date.is_empty() {
        existing.page_date = incoming.page_date;
    }
}

pub fn record(
    details: &mut Details,
    service: &Service,
    native: bool,
    result: std::result::Result<Vec<Citation>, String>,
) {
    let mut check = SearchCheck {
        source: service.id.clone(),
        name: service.name.clone(),
        native,
        checked: now_ms(),
        ..SearchCheck::default()
    };
    match result {
        Ok(rows) => {
            check.count = rows.len();
            for mut row in rows {
                row.via = vec![service.id.clone()];
                merge(&mut details.citations, row);
            }
        }
        Err(error) => check.error = error,
    }
    if let Some(old) = details
        .checks
        .iter_mut()
        .find(|c| c.source == service.id && c.native == native)
    {
        check.attempt = old.attempt.saturating_add(1);
        *old = check;
    } else {
        details.checks.push(check);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserve_page_distinctions_and_discard_tracking() {
        let url = "https://example.org/a?id=8";
        assert_eq!(
            identity("https://EXAMPLE.org/a?utm_source=a&id=8#section"),
            url
        );
        assert_ne!(identity(url), identity("https://example.org/a?id=7"));
        assert_ne!(
            identity("https://example.org/#/a"),
            identity("https://example.org/#/b")
        );
        assert!(citation("javascript:alert(1)", "", "").is_none());
        assert!(citation("https://secret@site.example", "", "").is_none());
        let mut c = vec![];
        for (source, suffix) in [("one", "&fbclid=1"), ("two", "#aa"), ("two", "")] {
            let mut row = citation(&format!("{url}{suffix}"), "文献", "").unwrap();
            row.via.push(source.into());
            merge(&mut c, row);
        }
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].via, ["one", "two"]);
    }
    #[test]
    fn no_inferred_search() {
        assert!(select(&Choice::default(), "secret", &[]).is_err());
        assert!(select(&Choice::default(), "", &[]).unwrap().is_empty());
        assert!(public_terms("login?token=abc").is_err());
        assert!(public_terms("abc\nsecond").is_err());
        assert!(public_terms(" ").is_err());
        assert_eq!(public_terms("天气  上海").unwrap(), "天气  上海");
    }
}
