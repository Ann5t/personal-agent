//! Distinguish new dated notices on a stable page from cosmetic snippet
//! changes and mirrors. Store only digests of observations that aren't sent.
use crate::{digest, relevance, web};
use agent_protocol::Citation;
use regex_lite::Regex;
use std::collections::BTreeSet;
use std::sync::OnceLock;
use time::{Date, Month, OffsetDateTime};

fn dated(text: &str) -> Option<Date> {
    static DATE: OnceLock<Regex> = OnceLock::new();
    let re=DATE.get_or_init(||Regex::new(r"(?:^|[^0-9])(20[0-9]{2})\s*[年./-]\s*([01]?[0-9])\s*[月./-]\s*([0-3]?[0-9])(?:[^0-9]|$)").expect("fixed calendar pattern"));
    let d = re.captures(text)?;
    Date::from_calendar_date(
        d[1].parse().ok()?,
        Month::try_from(d[2].parse::<u8>().ok()?).ok()?,
        d[3].parse().ok()?,
    )
    .ok()
}

pub fn ended(c: &Citation, now: i64, offset_minutes: i32) -> bool {
    let Ok(today) =
        OffsetDateTime::from_unix_timestamp(now.div_euclid(1000) + i64::from(offset_minutes) * 60)
    else {
        return true;
    };
    let value = format!("{} {}", c.title, c.excerpt).to_lowercase();
    let mut last = None;
    for marker in [
        "报名截止",
        "申请截止",
        "投递截止",
        "提交截止",
        "截止时间",
        "截止日期",
        "有效期至",
        "截止至",
        "截止到",
        "deadline",
        "apply by",
        "expires on",
    ] {
        if let Some((_, rest)) = value.rsplit_once(marker) {
            let next = rest.chars().take(36).collect::<String>();
            last = last.max(dated(&next));
        }
    }
    last.is_some_and(|d| d < today.date())
}

// A fresh publication day *and* a meaningful title are needed before a page
// whose URL did not change can be treated as a new edition.
pub fn identity(c: &Citation) -> String {
    let base = web::identity(&c.url);
    if let Some(date) = dated(&c.page_date).or_else(|| dated(&c.title)) {
        format!("{base}\n{date}")
    } else {
        base
    }
}
fn primary_title(c: &Citation) -> (&str, bool) {
    let mut title = c.title.trim();
    for prefix in [
        "转载：",
        "转载:",
        "【转载】",
        "【转发】",
        "转发：",
        "[转载]",
        "【转自】",
        "[转发]",
        "[Repost]",
        "[REPOST]",
    ] {
        title = title.trim_start_matches(prefix).trim()
    }
    let mirror = title != c.title.trim();
    for divider in [" | ", " - ", "_", "丨", "｜"] {
        if let Some((before, _)) = title.split_once(divider)
            && before.chars().count() >= 8
        {
            title = before.trim()
        }
    }
    (title, mirror)
}

pub fn headline(c: &Citation) -> Option<String> {
    let value = super::interests::compact(primary_title(c).0);
    (value.chars().count() >= 8).then(|| digest(format!("headline:{value}").as_bytes()))
}

/// Mirrors frequently pad the same headline with extra search terms. Rank
/// the shared headline first, prefer an unmarked result in that group, then
/// consider the excerpt. Absence of a marker is not proof of authorship.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Priority {
    title: usize,
    unmarked: bool,
    excerpt: usize,
}

pub fn priority(query: &str, c: &Citation) -> Priority {
    let (title, mirror) = primary_title(c);
    Priority {
        title: relevance(query, title, ""),
        unmarked: !mirror,
        excerpt: relevance(query, &c.title, &c.excerpt),
    }
}

fn host(url: &str) -> Option<&str> {
    url.split_once("://")?.1.split('/').next()
}

/// A short follow-up from the same site may abbreviate a name. Do not rely
/// on a single character for a new site, or an incidental date for any site.
pub fn related(query: &str, previous: &BTreeSet<String>, c: &Citation) -> bool {
    if relevance(query, &c.title, &c.excerpt) > 0 {
        return true;
    }
    host(&c.url).is_some_and(|h| previous.iter().any(|p| host(p) == Some(h)))
        && query
            .chars()
            .filter(|&ch| {
                ('\u{4e00}'..='\u{9fff}').contains(&ch)
                    && !"我的有了是和个你它去这那新年日月".contains(ch)
            })
            .any(|ch| c.title.contains(ch))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_headlines_stale_deadlines_and_time_zones() {
        let mut a = web::citation(
            "https://example.org/posts",
            "软件开发实习项目秋季招聘",
            "申请截止时间 2026-12-13",
        )
        .unwrap();
        let mut b = web::citation(
            "https://mirror.example.org/posts",
            "【转载】软件开发实习项目秋季招聘 - 招聘网",
            "",
        )
        .unwrap();
        assert!(headline(&a).is_some());
        assert_eq!(headline(&a), headline(&b));
        b.excerpt = "实习 招聘 软件开发".into();
        assert!(priority("软件开发 实习 招聘", &a) > priority("软件开发 实习 招聘", &b));
        let other = web::citation("https://example.org/other", "实习生入职指南", "").unwrap();
        assert!(priority("软件开发 实习 招聘", &b) > priority("软件开发 实习 招聘", &other));
        let now = OffsetDateTime::from_unix_timestamp(1_797_192_000).unwrap();
        let date = Date::from_calendar_date(2026, Month::December, 13)
            .unwrap()
            .with_hms(17, 2, 1)
            .unwrap()
            .assume_utc();
        assert!(ended(&a, date.unix_timestamp() * 1000, 480));
        assert!(!ended(&a, date.unix_timestamp() * 1000, 0));
        a.excerpt = "申请截止时间 2026年12月13日，延长，申请截止日期 2027年1月3日".into();
        assert!(!ended(&a, now.unix_timestamp() * 1000, 480));
        b.url.clone_from(&a.url);
        assert_eq!(identity(&a), identity(&b));
        b.page_date = "2026-12-12".into();
        assert_ne!(identity(&a), identity(&b));
    }
}
