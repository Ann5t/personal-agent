use super::*;

const NOW: i64 = 1_800_000_000;

fn single() -> Value {
    json!({
        "accountId":"workspace-one",
        "ordinaryUsageAllowed":true,
        "rateLimitsByLimitId":null,
        "rateLimits":{
            "limitId":"codex", "primary":{"usedPercent":14.5,"windowDurationMins":300,"resetsAt":NOW+300},
            "secondary":null, "spendControlReached":false, "individualLimit":null, "rateLimitReachedType":null,
        }
    })
}

fn grouped() -> Value {
    let mut raw = single();
    let mut primary = raw["rateLimits"].clone();
    primary["secondary"] =
        json!({"usedPercent":87,"windowDurationMins":5760,"resetsAt":NOW+64_000});
    let mut other = raw["rateLimits"].clone();
    other["limitId"] = Value::Null;
    raw["rateLimitsByLimitId"] = json!({"codex":primary, "other":other});
    raw["rateLimits"]["primary"]["usedPercent"] = json!(100);
    raw
}

fn read(raw: &Value) -> Book {
    let mut book = Book::default();
    book.begin(1, NOW);
    assert!(book.full(raw, 1, NOW));
    book
}

#[test]
fn group_keys_define_distinct_buckets_and_the_legacy_mirror_is_not_counted() {
    let b = read(&grouped());
    assert_eq!(b.eligible(NOW, 60), Ok(()));
    assert_eq!(b.windows.len(), 3);
    assert_eq!(b.windows[0].used, 14.5);
    assert_eq!(b.windows[1].minutes, 5760);
    assert_eq!(b.windows[1].reset, NOW + 64_000);
    assert_eq!(b.windows[2].limit, "other");
    let mut raw = grouped();
    raw["rateLimitsByLimitId"]["codex"]["secondary"]["usedPercent"] = json!(100);
    assert!(read(&raw).eligible(NOW, 60).is_err());
    for broken in [
        json!({}),
        json!([]),
        json!({"codex":null}),
        json!({"other":single()["rateLimits"]}),
    ] {
        let mut raw = single();
        raw["rateLimitsByLimitId"] = broken;
        assert!(read(&raw).eligible(NOW, 60).is_err());
    }
}

#[test]
fn only_explicit_ordinary_usage_and_valid_windows_can_authorize() {
    let mut raw = single();
    assert_eq!(read(&raw).eligible(NOW, 60), Ok(()));
    raw.as_object_mut().unwrap().remove("rateLimitsByLimitId");
    assert_eq!(read(&raw).eligible(NOW, 60), Ok(()));
    for (path, value) in [
        ("/accountId", Value::Null),
        ("/accountId", json!("  ")),
        ("/ordinaryUsageAllowed", Value::Null),
        ("/ordinaryUsageAllowed", json!(false)),
        ("/rateLimits/limitId", Value::Null),
        ("/rateLimits/primary", Value::Null),
        ("/rateLimits/primary/usedPercent", json!(-1)),
        ("/rateLimits/primary/usedPercent", json!("0")),
        ("/rateLimits/primary/windowDurationMins", json!(0)),
        ("/rateLimits/primary/resetsAt", json!(NOW)),
        ("/rateLimits/primary/resetsAt", Value::Null),
        ("/rateLimits/spendControlReached", json!(true)),
        ("/rateLimits/spendControlReached", Value::Null),
        (
            "/rateLimits/rateLimitReachedType",
            json!("rate_limit_reached"),
        ),
        (
            "/rateLimits/individualLimit",
            json!({"unit":"usd","limit":"50","used":"0","remainingPercent":100}),
        ),
    ] {
        let mut v = raw.clone();
        *v.pointer_mut(path).unwrap() = value;
        v["rateLimits"]["credits"] = json!({"hasCredits":true,"unlimited":true});
        v["rateLimitResetCredits"] = json!({"availableCount":3});
        assert!(read(&v).eligible(NOW, 60).is_err(), "{path}");
    }
    raw["rateLimits"]
        .as_object_mut()
        .unwrap()
        .remove("secondary");
    assert!(read(&raw).eligible(NOW, 60).is_err());
}

#[test]
fn sparse_events_tighten_only_matching_windows_and_never_renew_permission() {
    let mut b = read(&grouped());
    let event = |used| {
        json!({"rateLimits":{"limitId":"codex","spendControlReached":null,
        "primary":{"usedPercent":used},"secondary":null}})
    };
    b.update(&event(88), 1, NOW + 22);
    b.update(&event(7), 1, NOW + 23);
    assert_eq!(b.windows[0].used, 88.);
    assert_eq!(b.windows[0].observed, NOW + 22);
    assert_eq!(b.windows[1].observed, NOW);
    assert_eq!(b.windows[2].observed, NOW);
    assert_eq!(b.eligible(NOW + 23, 30), Ok(()));
    assert!(b.eligible(NOW + 31, 30).is_err());
    b.begin(2, NOW + 32);
    assert!(b.full(&grouped(), 2, NOW + 33));
    assert_eq!(b.windows[0].used, 88.);
    assert_eq!(b.eligible(NOW + 33, 30), Ok(()));
    b.update(&event(99), 1, NOW + 34);
    assert_eq!(b.windows[0].used, 88.);
}

#[test]
fn unknown_groups_resets_and_spend_blocks_require_a_new_full_read() {
    for patch in [
        json!({"limitId":"unknown"}),
        json!({"limitId":"codex","primary":{"usedPercent":"2"}}),
        json!({"limitId":"codex","primary":{"resetsAt":NOW+302,"usedPercent":0}}),
        json!({"limitId":"codex","secondary":{"usedPercent":1}}),
        json!({"limitId":"codex","spendControlReached":true}),
        json!({"limitId":"codex","rateLimitReachedType":"rate_limit_reached"}),
    ] {
        let mut b = read(&single());
        b.update(&json!({"rateLimits":patch}), 1, NOW + 1);
        b.update(&single(), 1, NOW + 2);
        assert!(b.eligible(NOW + 2, 60).is_err(), "{patch}");
    }
    let mut b = read(&single());
    assert!(b.eligible(NOW + 300, 600).is_err());
    let mut next = single();
    next["rateLimits"]["primary"]["resetsAt"] = json!(NOW + 900);
    next["rateLimits"]["primary"]["usedPercent"] = json!(1);
    b.update(&next, 1, NOW + 301);
    assert!(b.eligible(NOW + 301, 600).is_err());
    b.begin(2, NOW + 302);
    assert!(b.full(&next, 2, NOW + 303));
    assert_eq!(b.eligible(NOW + 303, 60), Ok(()));
    assert_eq!(b.windows[0].used, 1.);
}

#[test]
fn latest_request_wins_and_an_account_change_needs_confirmation() {
    let mut b = read(&single());
    b.begin(2, NOW + 1);
    assert!(b.eligible(NOW + 1, 60).is_err());
    b.begin(3, NOW + 1);
    let mut other = single();
    other["accountId"] = json!("workspace-two");
    assert!(!b.full(&single(), 2, NOW + 2));
    assert!(b.full(&other, 3, NOW + 2));
    assert!(b.conflict);
    assert!(b.eligible(NOW + 2, 60).is_err());
    assert!(!b.full(&single(), 3, NOW + 3));
    b.begin(4, NOW + 4);
    assert!(b.full(&other, 4, NOW + 5));
    assert!(!b.conflict);
    assert_eq!(b.eligible(NOW + 5, 60), Ok(()));
    assert!(!b.full(&single(), 2, NOW + 6));
    b.update(&single(), 4, NOW + 7);
    assert!(b.conflict);
    assert!(b.eligible(NOW + 7, 60).is_err());
}

#[test]
fn a_reset_or_a_notification_during_a_read_cannot_be_undone_by_its_reply() {
    let mut b = read(&single());
    b.begin(2, NOW + 10);
    b.update(
        &json!({"rateLimits":{"limitId":"codex","spendControlReached":true}}),
        2,
        NOW + 11,
    );
    assert!(!b.full(&single(), 2, NOW + 12));
    assert!(b.eligible(NOW + 12, 60).is_err());
    let mut next = single();
    next["rateLimits"]["primary"]["resetsAt"] = json!(NOW + 800);
    next["rateLimits"]["primary"]["usedPercent"] = json!(0);
    b.begin(3, NOW + 299);
    assert!(b.full(&next, 3, NOW + 301));
    assert!(b.eligible(NOW + 301, 60).is_err());
    b.begin(4, NOW + 302);
    assert!(b.full(&next, 4, NOW + 303));
    assert_eq!(b.eligible(NOW + 303, 60), Ok(()));
}

#[test]
fn blocked_usage_stays_blocked_across_storage_and_sparse_updates() {
    let mut raw = single();
    raw["ordinaryUsageAllowed"] = Value::Null;
    let mut b = Book::load(&read(&raw).snapshot());
    b.update(&single(), 1, NOW + 2);
    assert!(b.eligible(NOW + 2, 60).is_err());
    b.begin(2, NOW + 3);
    assert!(b.full(&single(), 2, NOW + 5));
    assert_eq!(b.eligible(NOW + 6, 60), Ok(()));
    b.update(
        &json!({"rateLimits":{"limitId":"codex","primary":{"usedPercent":100}}}),
        2,
        NOW + 6,
    );
    b.begin(3, NOW + 5);
    assert!(b.full(&single(), 3, NOW + 7));
    assert!(b.eligible(NOW + 7, 60).is_err());
}

#[test]
fn only_sanitized_evidence_survives_storage_and_malformed_state_stays_closed() {
    let mut raw = grouped();
    raw["rateLimitUpsell"] = json!({"name":"private-message"});
    let mut b = read(&raw);
    b.begin(2, NOW + 2);
    let mut b = Book::load(&b.snapshot());
    assert!(b.eligible(NOW + 2, 60).is_err());
    assert!(b.full(&raw, 2, NOW + 4));
    let saved = b.snapshot();
    assert!(!saved.to_string().contains("workspace-one"));
    assert!(!saved.to_string().contains("private-message"));
    let restored = Book::load(&saved);
    assert_eq!(restored.account.len(), 64);
    assert_eq!(restored.snapshot(), saved);
    assert_eq!(restored.eligible(NOW + 4, 60), Ok(()));
    assert!(restored.eligible(NOW - 1, 60).is_err());
    for key in ["account", "observed", "windows", "epoch"] {
        let mut broken = saved.clone();
        broken.as_object_mut().unwrap().remove(key);
        assert!(Book::load(&broken).eligible(NOW + 4, 60).is_err());
    }
    let mut broken = saved;
    broken["windows"][0]["used"] = json!(-1);
    assert!(Book::load(&broken).eligible(NOW + 4, 60).is_err());
}

#[test]
fn method_comparison_and_service_agree_on_ordinary_window_fixtures() {
    let cases: Value = serde_json::from_str(include_str!(
        "../../../../../tools/fixtures/ordinary-windows.json"
    ))
    .unwrap();
    for case in cases.as_array().unwrap() {
        assert_eq!(
            read(&case["raw"]).eligible(NOW, 60).is_ok(),
            case["allowed"] == true,
            "{}",
            case["name"]
        );
    }
}
