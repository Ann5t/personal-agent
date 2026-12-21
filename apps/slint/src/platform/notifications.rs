//! Both mobile hosts withdraw a posted notice only on authoritative evidence.
//! A partial event without the room list is not a reason to clear it.
use serde_json::Value;

#[cfg(any(target_os = "android", test))]
pub(super) fn retired_result(index: &Value, room: i64, sequence: i64) -> bool {
    let state = &index["result_notice"];
    index["rooms"].is_array()
        && room > 0
        && sequence > 0
        && state["room"] == room
        && state["seq"] == sequence
        && state["unread"] == false
}
pub(super) fn retired(index: &Value, sequence: i64) -> bool {
    if index["result_notice"]["seq"] == sequence && index["rooms"].is_array() {
        return sequence > 0 && index["result_notice"]["unread"] == false;
    }
    sequence > 0
        && index["rooms"].as_array().is_some_and(|rows| {
            !rows.iter().any(|r| {
                r["folder"] == "inbox"
                    && ((r["seq"] == sequence
                        && r.get("answer_unread").unwrap_or(&r["new"]) == true)
                        || r["results"].as_array().is_some_and(|rows| {
                            rows.iter()
                                .any(|row| row["seq"] == sequence && row["unread"] == true)
                        }))
                    && (r["retired"] != true || r["continued"] == true)
            })
        })
}

#[cfg(any(target_env = "ohos", test))]
pub(super) fn routing_only(event: &Value) -> Option<(i64, Value)> {
    let sequence = event["sequence"].as_i64().filter(|n| *n > 0)?;
    let room = event["target"].as_i64().filter(|n| *n > 0)?;
    let kind = match event["kind"].as_str() {
        Some("discovery") => "discovery",
        Some("result") => "result",
        Some("failed") => "failed",
        Some("complete") => "complete",
        _ => "update",
    };
    // Keep numeric identifiers exact when passed through ArkTS.
    let mut notice = serde_json::json!({
        "event":"attention", "kind":kind,
        "sequence":sequence.to_string(), "target": room.to_string()
    });
    if let Some(id) = event["message_id"]
        .as_str()
        .filter(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        notice["messageId"] = Value::String(id.to_owned());
    }
    Some((sequence, notice))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn mobile_withdrawal_needs_a_room_index_and_an_obsolete_result() {
        assert!(!retired(&json!({"event":"ping"}), 4));
        let mut index = json!({"rooms":[{"seq":4, "new":true, "folder":"inbox"}]});
        assert!(!retired(&index, 4));
        index["rooms"][0]["new"] = json!(false);
        assert!(retired(&index, 4));
        assert!(retired(&json!({"rooms":[]}), 4));
        assert!(!retired(&index, 0));
        let mut feed = json!({"rooms":[{"seq":9,"new":true,"folder":"inbox","results":[
            {"seq":4,"unread":true},{"seq":7,"unread":false}]}]});
        assert!(!retired(&feed, 4));
        let mut compact = json!({"rooms":[],"result_notice":{"room":22,"seq":4,"unread":true}});
        assert!(!retired(&compact, 4));
        compact["result_notice"]["unread"] = json!(false);
        assert!(retired(&compact, 4));
        assert!(retired(&feed, 7));
        feed["rooms"][0]["folder"] = json!("trash");
        assert!(retired(&feed, 4));
    }

    #[test]
    fn an_unexpanded_or_unrelated_page_does_not_retract_an_android_result() {
        let mut index = json!({"rooms":[{"id":6,"folder":"inbox","result_unread":9}]});
        assert!(!retired_result(&index, 6, 12));
        index["result_notice"] = json!({"room":8,"seq":12,"unread":false});
        assert!(!retired_result(&index, 6, 12));
        index["result_notice"] = json!({"room":6,"seq":12,"unread":true});
        assert!(!retired_result(&index, 6, 12));
        index["result_notice"]["unread"] = json!(false);
        assert!(retired_result(&index, 6, 12));
    }

    #[test]
    fn system_bridge_drops_private_fields_and_preserves_exact_ids() {
        let data = json!({"sequence":i64::MAX,"target":5,"kind":"private title","body":"不要显示"});
        let (id, route) = routing_only(&data).unwrap();
        assert_eq!(id, i64::MAX);
        assert_eq!(
            route,
            json!({"event":"attention","sequence":i64::MAX.to_string(),
            "target":"5", "kind":"update"})
        );
        assert!(routing_only(&json!({"sequence":1,"target":-1})).is_none());
        for id in ["a".repeat(32), "不应显示的项目名".into(), "z".repeat(32)] {
            let (_, route) =
                routing_only(&json!({"sequence":1,"target":2,"message_id":id})).unwrap();
            assert_eq!(
                route["messageId"].as_str(),
                id.starts_with('a').then_some(id.as_str())
            );
        }
    }
}
