use agent_protocol::{Api, Model};
use serde_json::Value;
use std::collections::HashSet;

fn strings(value: &Value) -> impl Iterator<Item = &str> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

pub fn catalog(raw: &Value, api: Api) -> Vec<Model> {
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for row in raw["data"].as_array().into_iter().flatten() {
        let Some(id) = row["id"].as_str().map(str::trim) else {
            continue;
        };
        if agent_domain::label(id).is_err() || !seen.insert(id) {
            continue;
        }
        let mut effort = vec![];
        for level in strings(&row["effort"]["supported_levels"]) {
            if matches!(
                level,
                "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
            ) && !effort.iter().any(|s| s == level)
            {
                effort.push(level.to_string());
            }
        }
        if api == Api::Deepseek && !effort.is_empty() && !effort.iter().any(|s| s == "none") {
            effort.insert(0, "none".into());
        }
        let mut model = Model {
            id: id.to_owned(),
            name: row["name"]
                .as_str()
                .and_then(|n| agent_domain::label(n).ok())
                .unwrap_or_else(|| id.to_owned()),
            images: strings(&row["input_modalities"]).any(|s| s == "image"),
            native_search: (api == Api::Responses
                && strings(&row["tools"]).any(|s| s == "web_search"))
                || (api == Api::Deepseek
                    && (strings(&row["tools"]).any(|s| s == "deepseek_web_search")
                        || (row["tools"].is_null()
                            && id == "deepseek-flash"
                            && row["owned_by"] == "deepseek"))),
            effort,
        };
        // The standard OpenAI model catalog can be ID-only. Only fill verified profiles.
        if api == Api::Responses && id == "gpt-6.3-astra" {
            if model.name == id {
                model.name = "GPT-6.3 Astra".into();
            }
            if row["input_modalities"].is_null() {
                model.images = true;
            }
            if row["tools"].is_null() {
                model.native_search = true;
            }
            if model.effort.is_empty() {
                model.effort = ["low", "medium", "high", "xhigh", "max"]
                    .map(String::from)
                    .into();
            }
        }
        result.push(model);
        if result.len() == 3000 {
            break;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn metadata_is_preferred_and_unknowns_do_not_inherit_features() {
        let rows = json!({"data":[{"id":"some","name":"厂商全名","effort":{"supported_levels":["high","unknown","high","max"]},"input_modalities":["image"]},{"id":"some"},{"id":"text"}]});
        let result = catalog(&rows, Api::Deepseek);
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].name, "厂商全名");
        assert!(result[0].images);
        assert_eq!(result[0].effort, ["none", "high", "max"]);
        assert!(!result[1].images);
        assert!(result[1].effort.is_empty());
    }
}
