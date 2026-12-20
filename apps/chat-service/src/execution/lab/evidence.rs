//! What was requested, what actually ran, and what the adapter returned
//! have separate sources of truth. No model-provided field can certify a run.
use super::{hex, key};
use crate::execution::remote::inventory;
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const FIELDS: [&str; 9] = [
    "unit",
    "tolerance",
    "baseline",
    "conditions",
    "next",
    "parts",
    "assembly",
    "calibration",
    "risks",
];

pub(in crate::execution) fn spec() -> Value {
    let properties: serde_json::Map<_, _> = FIELDS
        .iter()
        .map(|k| (k.to_string(), json!({"type":"string","maxLength":600})))
        .collect();
    json!({"type":"object","description":"If relevant, describe the test in the user's language. Include units, tolerance, baseline, controlled conditions, part and drawing versions, assembly, calibration, risks and the next discriminating measurement. Unknowns stay unknown. This describes a test, never an observation or an approval.","properties":properties,"additionalProperties":false})
}

pub(super) fn validate(plan: &Value) -> Result<()> {
    let Some(protocol) = plan.get("protocol") else {
        return Ok(());
    };
    let fields = protocol.as_object().context("test conditions")?;
    for (key, value) in fields {
        ensure!(
            FIELDS.contains(&key.as_str())
                && value
                    .as_str()
                    .is_some_and(|s| s.chars().count() <= 600
                        && !s.chars().any(|c| c.is_control() && c != '\n')),
            "invalid test condition"
        );
    }
    Ok(())
}

pub(super) fn protocol(plan: &Value) -> Value {
    let (origin, label, limit) = match plan["bench"]["tool"].as_str() {
        Some("serial-demo") => (
            "mock",
            "虚拟接口",
            "固定示例只检查采集路径，不能证明传感器或实物表现。",
        ),
        Some("serial") => (
            "serial",
            "串口采集",
            "确认收到端口数据。设备型号、装配、校准和测量条件仍需核对。",
        ),
        Some("avr" | "ngspice" | "iverilog") => (
            "simulation",
            "仿真",
            "只说明模型在给定条件下的表现，实物仍待验证。",
        ),
        Some(_) => ("unknown", "来源待核", "无法确认采集方式。"),
        None => (
            "calculation",
            "程序推算",
            "程序达到数值目标不代表实物达标。请另用独立数据核对。",
        ),
    };
    let mut out = json!({"origin":origin,"label":label,"limit":limit,"independent":false});
    for k in FIELDS {
        out[k] = plan["protocol"][k]
            .as_str()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map_or(Value::Null, |v| json!(v));
    }
    out
}

pub(super) fn schema(db: &Connection) -> Result<()> {
    db.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS trial_receipts(
            trial INTEGER PRIMARY KEY, snapshot TEXT NOT NULL, program TEXT NOT NULL,
            program_digest TEXT NOT NULL, output BLOB, output_digest TEXT, success INTEGER,
            received INTEGER);
        CREATE TRIGGER IF NOT EXISTS forget_trial_receipt AFTER DELETE ON trials BEGIN
            DELETE FROM trial_receipts WHERE trial=old.id;
        END;",
    )?;
    Ok(())
}

fn environment(db: &Connection, id: i64) -> Result<Value> {
    let remote = db
        .query_row(
            "SELECT rt.device,rt.arch,e.version,b.python,rt.stamp FROM run_routes rt
        LEFT JOIN executor_bindings b ON b.device=rt.device AND b.stamp=rt.stamp
        LEFT JOIN executors e ON e.device=b.device WHERE rt.run=? AND rt.device!=''",
            [-id],
            |r| {
                Ok(
                    json!({"route":"remote","os":"linux","id":r.get::<_,String>(0)?,
            "arch":r.get::<_,String>(1)?,"version":r.get::<_,Option<String>>(2)?,
            "python":r.get::<_,Option<String>>(3)?,"installation":r.get::<_,String>(4)?}),
                )
            },
        )
        .optional()?;
    if let Some(v) = remote {
        return Ok(v);
    }
    let host = inventory::host(db)?;
    Ok(
        json!({"route":"host","os":host["os"],"arch":host["arch"],"version":host["version"],
        "python":host["python"],"installation":host["selection"]}),
    )
}

fn inputs(db: &Connection, exp: i64, project: i64) -> Result<Vec<Value>> {
    let mut rows = db
        .prepare(
            "SELECT asset,title,bytes,digest FROM lab_inputs WHERE experiment=? ORDER BY asset",
        )?
        .query_map([exp], |r| {
            Ok(json!({"id":r.get::<_,i64>(0)?,"name":r.get::<_,String>(1)?,
            "bytes":r.get::<_,i64>(2)?,"digest":r.get::<_,String>(3)?}))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if !rows.is_empty() && project > 0 {
        let versions = crate::versions::catalog(db, project)?;
        for row in &mut rows {
            if let Some(v) = row["id"].as_i64().and_then(|k| versions.get(&k)) {
                row["version"] = v["number"].clone();
            }
        }
    }
    Ok(rows)
}

// This insert shares the transaction that selects the destination. No task
// is sent if recording its actual code, inputs or target fails.
pub(super) fn prepare(
    db: &Connection,
    id: i64,
    exp: i64,
    project: i64,
    plan: &Value,
    program: &str,
    ready: bool,
) -> Result<()> {
    let environment = if ready {
        environment(db, id)?
    } else {
        json!({"route":"not_started"})
    };
    let mut public_plan = plan.clone();
    if let Some(map) = public_plan.get_mut("bench").and_then(Value::as_object_mut) {
        map.retain(|k, _| matches!(k.as_str(), "tool" | "label" | "arch" | "machine"));
    }
    let snapshot = json!({
        "format":1,"service":env!("CARGO_PKG_VERSION"),"environment":environment,
        "protocol":protocol(plan),"inputs":inputs(db,exp,project)?,"tool":plan["bench"]["tool"],
        "adapter":plan["bench"]["label"],"analysis_digest":key(plan["program"].as_str().context("program")?),
        "goal":plan["question"],"metric":plan["metric"],"threshold":plan["target"],
        "direction":plan["direction"],"rounds":plan["rounds"],"patience":plan["patience"],
        "seconds":plan["seconds"],"plan_digest":key(&public_plan.to_string())
    });
    db.execute(
        "INSERT INTO trial_receipts(trial,snapshot,program,program_digest) VALUES(?,?,?,?)",
        params![id, snapshot.to_string(), program, key(program)],
    )?;
    Ok(())
}

// The bytes are exactly what the adapter returned to this service, possibly
// already decoded/filtered by the adapter. Not an electronic sensor trace.
pub(super) fn arrived(db: &Connection, id: i64, ok: bool, raw: &str) -> Result<()> {
    ensure!(
        db.execute(
            "UPDATE trial_receipts SET output=?,output_digest=?,success=?,received=unixepoch()
        WHERE trial=? AND received IS NULL",
            params![raw.as_bytes(), key(raw), ok, id]
        )? == 1,
        "missing or duplicate receipt"
    );
    Ok(())
}

pub(super) fn summary(db: &Connection, id: i64) -> Result<Value> {
    let row = db
        .query_row(
            "SELECT snapshot,program_digest,output_digest,length(output),success,received
        FROM trial_receipts WHERE trial=?",
            [id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    json!({"recorded":true,
            "program_digest":r.get::<_,String>(1)?,"output_digest":r.get::<_,Option<String>>(2)?,
            "bytes":r.get::<_,Option<i64>>(3)?,"success":r.get::<_,Option<bool>>(4)?,
            "received":r.get::<_,Option<i64>>(5)?}),
                ))
            },
        )
        .optional()?;
    let Some((snapshot, mut status)) = row else {
        return Ok(json!({"recorded":false}));
    };
    status["snapshot"] = serde_json::from_str(&snapshot)?;
    Ok(status)
}

pub(super) fn program(db: &Connection, id: i64) -> Result<Option<String>> {
    let row = db
        .query_row(
            "SELECT program,program_digest FROM trial_receipts WHERE trial=?",
            [id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?;
    row.map(|(s, digest)| {
        ensure!(key(&s) == digest, "bad receipt");
        Ok(s)
    })
    .transpose()
}

pub(super) fn raw(db: &Connection, id: i64) -> Result<String> {
    let (bytes,digest)=db.query_row("SELECT output,output_digest FROM trial_receipts WHERE trial=? AND received IS NOT NULL",[id],
        |r|Ok((r.get::<_,Vec<u8>>(0)?,r.get::<_,String>(1)?))).optional()?.context("no output")?;
    ensure!(hex(&Sha256::digest(&bytes)) == digest, "bad receipt");
    Ok(String::from_utf8(bytes)?)
}
