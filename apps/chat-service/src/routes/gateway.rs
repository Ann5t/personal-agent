//! Only this module can build an outbound request. The model can suggest a
//! query but never supplies a URL, credentials, headers or follow-up actions.
use super::*;
use reqwest::Url;
use std::time::Duration;

fn clean(s: &str) -> bool {
    !s.chars().any(|c|c.is_control()||matches!(c,'\u{00ad}'|'\u{061c}'|'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}'))
}

pub fn external(s: &str) -> Option<Url> {
    let u = Url::parse(s).ok()?;
    let host = u.domain()?;
    (s.starts_with("https://")
        && clean(s)
        && !s.contains(['\\', '@'])
        && !s.chars().any(|c| c.is_whitespace())
        && u.username().is_empty()
        && u.password().is_none()
        && u.port().is_none()
        && host.contains('.')
        && ![
            ".localhost",
            ".local",
            ".internal",
            ".lan",
            ".home",
            ".arpa",
            ".test",
        ]
        .iter()
        .any(|tail| host.ends_with(tail)))
    .then_some(u)
}

fn web() -> Option<Url> {
    let mut origin = external(&std::env::var("PA_SEARXNG_ORIGIN").ok()?)?;
    if origin.path() != "/" || origin.query().is_some() || origin.fragment().is_some() {
        return None;
    }
    origin.set_path("/search");
    Some(origin)
}

pub fn providers() -> Value {
    let mut p = vec!["github", "crossref", "wiki"];
    if web().is_some() {
        p.push("web")
    }
    json!(p)
}

pub fn address(provider: &str, query: &str) -> Result<String> {
    page_address(provider, query, 1)
}

pub(super) fn page_address(provider: &str, query: &str, page: i64) -> Result<String> {
    ensure!((1..=2001).contains(&page), "page");
    ensure!(
        !query.is_empty()
            && query.trim() == query
            && clean(query)
            && query.chars().count() <= 120
            && !query.contains(['@', '/', '\\'])
            && !query.to_lowercase().contains("sk-")
            && !query.contains("验证码")
            && !query.contains("密钥")
            && !query
                .split(|c: char| !c.is_ascii_digit())
                .any(|s| s.len() >= 8),
        "invalid query"
    );
    let (mut url, args) = match provider {
        "github" => (
            Url::parse("https://api.github.com/search/repositories")?,
            vec![("q", query), ("per_page", "5")],
        ),
        "crossref" => (
            Url::parse("https://api.crossref.org/works")?,
            vec![("query", query), ("rows", "5")],
        ),
        "wiki" => (
            Url::parse("https://zh.wikipedia.org/w/api.php")?,
            vec![
                ("action", "query"),
                ("list", "search"),
                ("srsearch", query),
                ("srlimit", "5"),
                ("format", "json"),
            ],
        ),
        "web" => (
            web().context("search host disabled")?,
            vec![("q", query), ("format", "json")],
        ),
        _ => anyhow::bail!("unknown source"),
    };
    url.query_pairs_mut().extend_pairs(args);
    if page > 1 {
        let (key, number) = match provider {
            "github" if page <= 200 => ("page", page),
            "crossref" => ("offset", (page - 1) * 5),
            "wiki" => ("sroffset", (page - 1) * 5),
            "web" => ("pageno", page),
            _ => anyhow::bail!("no further page"),
        };
        url.query_pairs_mut().append_pair(key, &number.to_string());
    }
    Ok(url.into())
}

// A provider may hint at another page. Never follow a returned link,
// cursor or arbitrary offset, even when it is on the same host.
pub(super) fn has_more(provider: &str, page: i64, data: &Value) -> bool {
    let count = (page * 5) as u64;
    match provider {
        "github" => page < 200 && data["total_count"].as_u64().is_some_and(|n| n > count),
        "crossref" => {
            page <= 2000
                && data["message"]["total-results"]
                    .as_u64()
                    .is_some_and(|n| n > count)
        }
        "wiki" => page <= 2000 && data["continue"]["sroffset"].as_u64() == Some(count),
        "web" => page <= 2000 && data["results"].as_array().is_some_and(|v| !v.is_empty()),
        _ => false,
    }
}

fn plain(s: &Value, n: usize) -> String {
    let mut tag = false;
    let raw = s.as_str().unwrap_or_default();
    raw.chars()
        .filter(|&c| {
            if c == '<' {
                tag = true;
            }
            let include = !tag && !c.is_control();
            if c == '>' {
                tag = false;
            }
            include
        })
        .take(n)
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn sources(provider: &str, data: &Value) -> Result<Vec<Value>> {
    let items = match provider {
        "github" => &data["items"],
        "crossref" => &data["message"]["items"],
        "wiki" => &data["query"]["search"],
        "web" => &data["results"],
        _ => anyhow::bail!("invalid provider"),
    };
    let mut results = vec![];
    for i in items
        .as_array()
        .context("unexpected response")?
        .iter()
        .take(if provider == "web" { usize::MAX } else { 5 })
    {
        let (title, url, body) = match provider {
            "github" => (
                plain(&i["full_name"], 160),
                plain(&i["html_url"], 620),
                plain(&i["description"], 420),
            ),
            "crossref" => (
                plain(&i["title"][0], 160),
                plain(&i["URL"], 620),
                format!(
                    "{} {}  {}",
                    plain(&i["publisher"], 90),
                    i["published"]["date-parts"][0][0]
                        .as_u64()
                        .map(|n| n.to_string())
                        .unwrap_or_default(),
                    plain(&i["abstract"], 300)
                ),
            ),
            "wiki" => {
                let Some(id) = i["pageid"].as_u64() else {
                    continue;
                };
                (
                    plain(&i["title"], 160),
                    format!("https://zh.wikipedia.org/?curid={id}"),
                    plain(&i["snippet"], 420),
                )
            }
            _ => (
                plain(&i["title"], 160),
                plain(&i["url"], 620),
                plain(&i["content"], 420),
            ),
        };
        let Some(link) = external(&url) else { continue };
        let host = link.domain().unwrap_or_default();
        if title.is_empty()
            || !clean(&title)
            || !clean(&body)
            || provider == "github" && host != "github.com"
            || provider == "crossref" && !matches!(host, "doi.org" | "dx.doi.org")
        {
            continue;
        }
        results.push(json!({"title":title,"url":link.as_str(),"extract":body.trim()}));
    }
    Ok(results)
}

/// Runs on a dedicated worker. No ambient proxy credentials, automatic
/// redirect, cookie store, referrer, or execution of links from responses.
pub fn fetch(address: &str) -> Result<Value> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let client = reqwest::Client::builder()
                .https_only(true)
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .referer(false)
                .timeout(Duration::from_secs(14))
                .connect_timeout(Duration::from_secs(6))
                .user_agent("PersonalAgent/1 (+https://github.com/Ann5t/personal-agent)")
                .build()?;
            let mut response = client
                .get(address)
                .header(reqwest::header::ACCEPT, "application/json")
                .send()
                .await?;
            ensure!(response.status().is_success(), "provider unavailable");
            let mut bytes = Vec::new();
            while let Some(chunk) = response.chunk().await? {
                ensure!(
                    bytes.len() + chunk.len() <= 2 * 1024 * 1024,
                    "response too large"
                );
                bytes.extend_from_slice(&chunk);
            }
            Ok(serde_json::from_slice(&bytes)?)
        })
}
