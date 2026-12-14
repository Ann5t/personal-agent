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
        // Some local servers expose modalities under architecture. Respect an
        // explicit top-level declaration, including text-only and empty lists.
        let inputs = if row["input_modalities"].is_null() {
            &row["architecture"]["input_modalities"]
        } else {
            &row["input_modalities"]
        };
        let mut model = Model {
            id: id.to_owned(),
            no_functions: row["supports_function_calling"].as_bool() == Some(false)
                || row["supports_tools"].as_bool() == Some(false)
                || row["supported_parameters"]
                    .as_array()
                    .is_some_and(|parameters| {
                        !parameters.is_empty()
                            && parameters.iter().all(|v| v.is_string())
                            && !parameters.iter().any(|p| p == "tools" || p == "functions")
                    }),
            persistent: api == Api::Responses
                && row["supports_persistent_reasoning"]
                    .as_bool()
                    .unwrap_or(id == "gpt-6.3-astra"),
            name: row["name"]
                .as_str()
                .and_then(|n| agent_domain::label(n).ok())
                .unwrap_or_else(|| id.to_owned()),
            images: strings(inputs).any(|s| s == "image")
                || (api == Api::Deepseek
                    && inputs.is_null()
                    && id == "deepseek-flash"
                    && row["owned_by"] == "deepseek"),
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
            if inputs.is_null() {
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
    fn nested_input_capabilities_are_discovered_without_guessing_from_the_name() {
        let rows = json!({"data":[
            {"id":"local","architecture":{"input_modalities":["text","image"]}},
            {"id":"local-vl","input_modalities":["text"],"architecture":{"input_modalities":["image"]}},
            {"id":"pictures","architecture":{"output_modalities":["image"]},"supports_tools":false},
            {"id":"plain","supported_parameters":["top_p","max_tokens"]},
            {"id":"agent","supported_parameters":["tools"]}
        ]});
        for api in [Api::Chat, Api::Responses] {
            let result = catalog(&rows, api);
            assert!(result[0].images);
            assert!(!result[1].images);
            assert!(!result[2].images);
            assert!(!result[0].no_functions && result[2].no_functions && result[3].no_functions);
            assert!(!result[4].no_functions);
        }
    }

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
