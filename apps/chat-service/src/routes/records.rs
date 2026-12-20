//! Keep the material and the interpretation separate. Whitelisted fields
//! are proposals. Only a service receipt identifies how a run was made.
use super::*;
use sha2::{Digest, Sha256};
mod source;
pub(crate) use source::bind;
pub(super) use source::receipts;

const SHARED: &[&str] = &[
    "version",
    "conditions",
    "finding",
    "risk",
    "missing",
    "next",
];
const FIELD: &[&str] = &[
    "parts",
    "drawing",
    "assembly",
    "calibration",
    "cohort",
    "metric",
    "unit",
    "movePart",
    "signal",
    "resume",
];
const PLATFORM: &[&str] = &[
    "system",
    "architecture",
    "package",
    "host",
    "permissions",
    "operation",
    "outcome",
    "environment",
];
const QUOTE: &[&str] = &[
    "date",
    "quantity",
    "precision",
    "tax",
    "delivery",
    "drawing",
    "amount",
    "validUntil",
];

pub(super) fn spec() -> Value {
    let mut fields = json!({
        "form":{"type":"string","enum":["field","compatibility","quote"]},
        "source":{"type":"string","enum":["report","file","trial","proposal"]},
        "excerpt":{"type":"string"},"asset":{"type":"integer"},"trial":{"type":"integer"},
        "baseline":{"type":"integer"},"value":{"type":"number"},"target":{"type":"number"},"tolerance":{"type":"number"},
        "priceKind":{"type":"string","enum":["estimate","requested","reply"]}
    });
    for key in SHARED.iter().chain(FIELD).chain(PLATFORM).chain(QUOTE) {
        fields[*key] = json!({"type":"string"});
    }
    json!({"type":"object","properties":fields,"additionalProperties":false,
        "required":["form","source","version","conditions","missing","next","risk"],
        "description":"record with goal. report requires exact excerpt from this user message. file needs original asset id. trial needs trial id in this conversation. proposal is unverified. Describe variants separately. Set finding, missing, risk and next. For field use metric, unit, sample cohort, assembly & calibration. Only put comparable numbers in value, target and absolute tolerance. baseline is a local record id. For any physical move give movePart, signal and resume together. For compatibility include actual environment (build, emulation, remote device, physical or unknown), host, system, architecture, package, initial permissions, operation and outcome. For quote use priceKind estimate, requested (inquiry draft) or reply with provenance, date, quantity, drawing, precision, tax, amount and delivery. State unknowns explicitly. This never authorizes actions."})
}

fn numeric(test: &Value) -> Result<Value> {
    let mut out = json!({});
    for key in ["value", "target", "tolerance"] {
        if let Some(value) = test.get(key) {
            let n = value
                .as_f64()
                .filter(|n| n.is_finite())
                .context("not a number")?;
            ensure!(key != "tolerance" || n >= 0.0, "absolute tolerance");
            out[key] = json!(n);
        }
    }
    if !out["value"].is_null() || !out["target"].is_null() || !out["tolerance"].is_null() {
        text(test, "metric", 200)?;
        text(test, "unit", 60)?;
    }
    if let (Some(a), Some(b)) = (out["value"].as_f64(), out["target"].as_f64()) {
        let delta = a - b;
        ensure!(delta.is_finite(), "overflow");
        out["error"] = json!(delta);
        if let Some(limit) = out["tolerance"].as_f64() {
            out["within"] = json!(delta.abs() <= limit);
        }
    }
    Ok(out)
}

pub(super) fn draft(db: &Connection, room: i64, turn: i64, v: &Value) -> Result<Value> {
    let s = &v["test"];
    let form = text(s, "form", 20)?;
    let src = source::bind(db, room, turn, s)?;
    let mut doc = json!({"kind":"test","form":form,"goal":text(v,"goal",360)?,"source":src,
        "independent":false,"options":[{"name":"核对过记录"},{"name":"用于拟合"},{"name":"留作复核"},{"name":"需要更正"}]});
    let group = match form {
        "compatibility" => PLATFORM,
        "quote" => {
            let kind = text(s, "priceKind", 24)?;
            ensure!(
                matches!(kind, "estimate" | "requested")
                    || (kind == "reply" && matches!(src["kind"].as_str(), Some("report" | "file"))),
                "need quoted reply"
            );
            doc["priceKind"] = json!(kind);
            QUOTE
        }
        "field" => {
            if ["movePart", "signal", "resume"]
                .iter()
                .any(|k| s.get(*k).is_some())
            {
                for k in ["movePart", "signal", "resume"] {
                    text(s, k, 400)?;
                }
            }
            doc["numeric"] = numeric(s)?;
            FIELD
        }
        _ => anyhow::bail!("form"),
    };
    for &key in SHARED.iter().chain(group) {
        if s.get(key).is_some() || (SHARED.contains(&key) && key != "finding") {
            doc[key] = json!(text(s, key, 600)?);
        } else if (group != FIELD || matches!(key, "assembly" | "calibration"))
            && key != "validUntil"
        {
            doc[key] = json!("待核对");
        }
    }
    if let Some(id) = s.get("baseline") {
        let id = id.as_i64().context("number")?;
        ensure!(
            form == "field" && prior(db, id, room)?.is_some(),
            "invalid baseline"
        );
        doc["baseline"] = json!(id);
    }
    let origin = src["label"].as_str().context("origin")?;
    let line = doc["finding"].as_str().unwrap_or("待核对");
    doc["judgement"] = json!(format!("{origin} · {line}"));
    Ok(doc)
}

fn prior(db: &Connection, id: i64, room: i64) -> Result<Option<Value>> {
    let raw=db.query_row("SELECT n.document FROM route_notes n JOIN rooms r ON r.id=n.room AND r.project=n.project
        WHERE n.id=? AND n.room=? AND json_extract(n.document,'$.form')='field'
        AND NOT EXISTS(SELECT 1 FROM change_steps s WHERE s.turn=n.turn AND s.stale)
        AND coalesce((SELECT preference FROM route_choices WHERE note=n.id ORDER BY rev DESC LIMIT 1),0)!=4",
        [id,room],|r|r.get::<_,String>(0)).optional()?;
    Ok(raw.map(|s| serde_json::from_str(&s)).transpose()?)
}

fn compare(db: &Connection, room: i64, id: i64, current: &Value) -> Result<Value> {
    let Some(old) = prior(db, id, room)? else {
        return Ok(json!({"aligned":false,"why":["原记录不可用或需要更正"]}));
    };
    let mut why = vec![];
    for (key, label) in [
        ("metric", "指标"),
        ("unit", "单位"),
        ("conditions", "测试条件"),
    ] {
        if old[key] != current[key]
            || old[key]
                .as_str()
                .is_none_or(|s| ["待核对", "不详", "未知", "待定", "?", "unknown"].contains(&s))
        {
            why.push(label);
        }
    }
    let a = current["numeric"]["value"].as_f64();
    let b = old["numeric"]["value"].as_f64();
    let delta = a.zip(b).map(|(a, b)| a - b).filter(|x| x.is_finite());
    if delta.is_none() {
        why.push("原值");
    }
    Ok(
        json!({"aligned":why.is_empty(),"why":why,"version":old["version"],"label":old["source"]["label"],
        "conditions":old["conditions"],"metric":old["metric"],"unit":old["unit"],"value":b,
        "delta":if why.is_empty(){delta}else{None}}),
    )
}

pub(super) fn enrich(db: &Connection, n: &mut Value) -> Result<()> {
    let d = &n["document"];
    if d["kind"] != "test" {
        return Ok(());
    }
    let room = n["room"].as_i64().context("room")?;
    if let Some(id) = d["baseline"].as_i64() {
        let c = compare(db, room, id, d)?;
        n["document"]["comparison"] = c;
    }
    let d = &n["document"];
    let mut roles = vec![1, 4];
    let mut restricted = vec![];
    for (purpose, name) in [(2, "用于拟合"), (3, "留作复核")] {
        if let Some(tokens) = tokens(d, purpose, group_scope(n)) {
            if compatible(db, &tokens, purpose)? {
                roles.push(purpose);
            } else {
                restricted.push(name);
            }
        }
    }
    n["allowed"] = json!(roles);
    n["blocked"] = json!(restricted);
    Ok(())
}

fn tokens(doc: &Value, purpose: i64, group_scope: i64) -> Option<Vec<[u8; 32]>> {
    let kind = doc["source"]["kind"].as_str()?;
    if doc["form"] != "field"
        || kind == "proposal"
        || (purpose == 3 && !matches!(kind, "file" | "serial"))
    {
        return None;
    }
    let digest = doc["source"]["digest"].as_str()?;
    if doc["source"]["runFinished"] == false {
        return None;
    }
    if kind == "report" && doc["numeric"]["value"].is_null() {
        return None;
    }
    let mut keys = vec![format!("raw:{digest}")];
    if let Some(group) = doc["cohort"].as_str() {
        let g = group.split_whitespace().collect::<String>().to_lowercase();
        if !["未知", "待核对", "待定", "unknown", "?"].contains(&g.as_str()) {
            keys.push(format!("group:{group_scope}:{g}"));
        }
    }
    if keys.len() == 1 && purpose == 3 {
        return None;
    }
    Some(
        keys.iter()
            .map(|s| Sha256::digest(s.as_bytes()).into())
            .collect(),
    )
}

fn group_scope(n: &Value) -> i64 {
    n["project"]
        .as_i64()
        .filter(|p| *p > 0)
        .unwrap_or(-n["room"].as_i64().unwrap_or_default())
}

fn compatible(db: &Connection, keys: &[[u8; 32]], purpose: i64) -> Result<bool> {
    let mut stmt = db.prepare_cached("SELECT purpose FROM record_uses WHERE token=?")?;
    for key in keys {
        if stmt
            .query_row([key], |r| r.get::<_, i64>(0))
            .optional()?
            .is_some_and(|i| i != purpose)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(super) fn mark(db: &Connection, n: &Value, choice: i64) -> Result<()> {
    if choice == 0 {
        return Ok(());
    }
    ensure!(
        n["allowed"]
            .as_array()
            .is_some_and(|a| a.contains(&json!(choice))),
        "role conflict"
    );
    if matches!(choice, 2 | 3) {
        let keys = tokens(&n["document"], choice, group_scope(n)).context("no raw sample")?;
        ensure!(compatible(db, &keys, choice)?, "already used");
        for token in keys {
            db.execute(
                "INSERT INTO record_uses VALUES(?,?) ON CONFLICT DO NOTHING",
                params![token, choice],
            )?;
        }
    }
    Ok(())
}
