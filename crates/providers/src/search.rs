//! Standalone adapters accept only the public query, never a conversation.
use super::{Fault, Result, Transport, auth, checked, limited};
use agent_domain::web::{self, MAX_HITS};
use agent_protocol::{Api, Citation, Service};
use serde_json::{Value, json};
use std::time::Duration;

fn results(api: Api, value: &Value) -> Result<Vec<Citation>> {
    if !value["error"].is_null()
        || !value["errors"].is_null()
            && value["errors"]
                .as_array()
                .is_none_or(|rows| !rows.is_empty())
    {
        return Err(Fault::Rejected);
    }
    let raw = if api == Api::Brave {
        if value["web"].is_null() && value["query"].is_object() && value["type"] == "search" {
            return Ok(vec![]);
        }
        &value["web"]["results"]
    } else if api == Api::Firecrawl {
        if value["success"] == false {
            return Err(Fault::Rejected);
        }
        &value["data"]["web"]
    } else if api == Api::Bocha {
        if !value["code"].is_null() && value["code"] != 200 && value["code"] != "200" {
            return Err(Fault::Rejected);
        }
        &value["data"]["webPages"]["value"]
    } else if api == Api::YouCom {
        &value["results"]["web"]
    } else {
        &value["results"]
    };
    let rows = raw.as_array().ok_or(Fault::Format)?;
    if rows.is_empty()
        && matches!(api, Api::Searxng | Api::Duckduckgo)
        && value["unresponsive_engines"]
            .as_array()
            .is_some_and(|a| !a.is_empty())
    {
        return Err(if api == Api::Duckduckgo {
            Fault::Duckduckgo
        } else {
            Fault::Unavailable
        });
    }
    let mut out = vec![];
    let fields: &[&str] = match api {
        Api::Brave | Api::Firecrawl => &["description"],
        Api::Deepseek | Api::DeepseekSearch => &["snippet", "summary"],
        Api::Perplexity => &["snippet"],
        Api::Searxng | Api::Duckduckgo | Api::Tavily => &["content"],
        Api::Exa => &["highlights", "text"],
        Api::Bocha => &["summary", "snippet"],
        Api::YouCom => &["snippets", "description", "highlights"],
        Api::CustomSearch => &["snippet", "content", "description"],
        _ => return Err(Fault::Format),
    };
    for row in rows.iter().take(80) {
        // Instances can fall back to their default engines when a requested engine is missing.
        if api == Api::Duckduckgo
            && row["engine"] != "duckduckgo"
            && !row["engines"]
                .as_array()
                .is_some_and(|list| list.iter().any(|engine| engine == "duckduckgo"))
        {
            continue;
        }
        let excerpt = fields
            .iter()
            .find_map(|&field| {
                let v = if api == Api::YouCom && field == "highlights" {
                    &row["contents"][field]
                } else {
                    &row[field]
                };
                v.as_str()
                    .or_else(|| v.as_array()?.iter().find_map(Value::as_str))
                    .filter(|s| !s.trim().is_empty())
            })
            .unwrap_or_default();
        if let Some(mut link) = web::citation(
            row["url"].as_str().unwrap_or_default(),
            row[if api == Api::Bocha { "name" } else { "title" }]
                .as_str()
                .unwrap_or_default(),
            excerpt,
        ) {
            let date = match api {
                Api::Deepseek | Api::DeepseekSearch | Api::Perplexity => &row["date"],
                Api::Brave => &row["page_age"],
                Api::Exa | Api::Searxng | Api::Duckduckgo => &row["publishedDate"],
                _ => &row["published_at"],
            };
            link.page_date = web::page_date(date.as_str().unwrap_or_default());
            web::merge(&mut out, link);
        }
        if out.len() >= MAX_HITS {
            break;
        }
    }
    if out.is_empty() && !rows.is_empty() {
        if api == Api::Duckduckgo {
            return Err(Fault::Duckduckgo);
        }
        return Err(Fault::Format);
    }
    Ok(out)
}

impl Transport {
    pub async fn search(&self, service: &Service, key: &str, terms: &str) -> Result<Vec<Citation>> {
        let base = agent_domain::endpoint(&service.endpoint).map_err(|_| Fault::Connect)?;
        let query = web::public_terms(terms).map_err(|_| Fault::Rejected)?;
        let request=match service.api {
            Api::Brave=>self.0.post(format!("{base}/web/search"))
                .header("X-Subscription-Token",key)
                .json(&json!({"q":query,"count":MAX_HITS,"text_decorations":false})),
            Api::Searxng=>auth(self.0.post(format!("{base}/search"))
                .form(&[("q",query.as_str()),("format","json")]),key),
            Api::Duckduckgo=>{
                if query.split_whitespace().any(|word| word.starts_with('!')) {
                    return Err(Fault::EngineOverride);
                }
                auth(self.0.post(format!("{base}/search"))
                    .form(&[("q",query.as_str()),("format","json"),("engines","duckduckgo")]),key)
            },
            Api::Tavily=>auth(self.0.post(format!("{base}/search"))
                .json(&json!({"query":query,"max_results":MAX_HITS,"search_depth":"basic","include_answer":false})),key),
            Api::Perplexity=>auth(self.0.post(format!("{base}/search"))
                .json(&json!({"query":query,"max_results":MAX_HITS})),key),
            Api::Exa=>self.0.post(format!("{base}/search")).header("x-api-key",key)
                .json(&json!({"query":query,"numResults":MAX_HITS,"contents":{"highlights":true}})),
            Api::Bocha=>auth(self.0.post(format!("{base}/web-search"))
                .json(&json!({"query":query,"count":MAX_HITS,"summary":true})),key),
            Api::YouCom=>self.0.post(format!("{base}/search")).header("X-API-Key",key)
                .json(&json!({"query":query,"count":MAX_HITS})),
            Api::Firecrawl=>auth(self.0.post(format!("{base}/search"))
                .json(&json!({"query":query,"limit":MAX_HITS,"sources":[{"type":"web"}]})),key),
            Api::CustomSearch=>auth(self.0.post(base).json(&json!({"query":query,"max_results":MAX_HITS})),key),
            Api::Deepseek | Api::DeepseekSearch=>{
                let root=base.strip_suffix("/v1").unwrap_or(&base);
                auth(self.0.post(format!("{root}/v1/tools/search"))
                    .json(&json!({"query":query,"count":MAX_HITS,"need_content":false})),key)
            }
            _=>return Err(Fault::Format)
        };
        let response = checked(
            request
                .header("Accept", "application/json")
                .timeout(Duration::from_secs(9)),
        )
        .await?;
        let data = limited(response, 2 * 1024 * 1024).await?;
        let parsed = serde_json::from_slice(&data).map_err(|_| {
            if service.api == Api::Duckduckgo {
                Fault::Duckduckgo
            } else {
                Fault::Format
            }
        })?;
        results(service.api, &parsed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn duckduckgo_does_not_mislabel_fallbacks() {
        let other = json!({"url":"https://other.example/", "engine":"other"});
        for response in [
            json!({"results":[other]}),
            json!({"results":[{"url":"https://anonymous.example/"}]}),
            json!({"results":[], "unresponsive_engines":[["duckduckgo", "timeout"]]}),
        ] {
            assert!(matches!(
                results(Api::Duckduckgo, &response),
                Err(Fault::Duckduckgo)
            ));
        }
        let links = results(Api::Duckduckgo, &json!({"results":[
            other, {"url":"https://match.example/a","engine":"duckduckgo","content":"first"},
            {"url":"https://match.example/b","engines":["other","duckduckgo"],"content":"second"}
        ]})).unwrap();
        assert_eq!(links.len(), 2);
        assert_eq!(links[1].excerpt, "second");
    }
    #[test]
    fn errors_are_not_empty_results() {
        assert!(
            results(
                Api::Searxng,
                &json!({"results":[],"unresponsive_engines":[["a","timeout"]]})
            )
            .is_err()
        );
        assert!(results(Api::Brave, &json!({"message":"unavailable"})).is_err());
        assert!(results(Api::Tavily, &json!({"results":[{"url":"file:///hidden"}]})).is_err());
        assert!(
            results(Api::Deepseek, &json!({"results":[]}))
                .unwrap()
                .is_empty()
        );
    }
    #[test]
    fn each_adapter_retains_links_and_bounded_excerpts() {
        for (api, field) in [
            (Api::Deepseek, "snippet"),
            (Api::DeepseekSearch, "snippet"),
            (Api::Brave, "description"),
            (Api::Tavily, "content"),
            (Api::Searxng, "content"),
        ] {
            let mut rows = json!({"results":[{"url":"https://example.org/a","title":"早班",(field):"7 点"},{"url":"https://example.org/a#same"},{"url":"https://example.org/b",(field):"字".repeat(800)}]});
            if api == Api::Brave {
                rows = json!({"web":rows});
            }
            let citations = results(api, &rows).unwrap();
            assert_eq!(citations.len(), 2);
            assert_eq!(citations[0].excerpt, "7 点");
            assert_eq!(citations[1].excerpt.chars().count(), 361);
        }
    }
}
