//! Track a local fabrication step by its actual dependency and deadline.
//! Descriptions in the source plan are immutable. The checklist, an estimate
//! and a human decision are separate. There is no checkout or upload adapter.
use super::*;
use crate::{documents::tracking, store::sha256_text};
use std::collections::{BTreeMap, BTreeSet};
mod offers;
mod signals;
#[cfg(test)]
mod tests;
mod view;
pub(super) use offers::{offer, price_spec};
pub(super) use signals::lookup_active;
pub(crate) use signals::tick;
pub(super) use view::attach;
pub(super) use view::related;

pub(super) fn part_spec() -> Value {
    let word = json!({"type":"string"});
    let days = json!({"type":"integer","minimum":0,"maximum":365});
    json!({"type":"object","description":"One actual fabrication dependency for this plan. Use the exact step in options.effect or devices and a specific tool (not merely mentioned or a supplier). quote=verbatim assignment. Only explicit requests start the checklist. drawing=accessible asset id, quantity in pieces, day=actual arrival deadline as written, makeDays/shipDays=calendar-day estimates. Omit unknowns. Never invent a date or drawing.",
        "properties":{"part":word,"tool":word,"step":word,"quote":word,"day":word,"drawing":{"type":"integer","minimum":1},
        "quantity":{"type":"integer","minimum":1},"material":word,"tolerance":word,"makeDays":days,"shipDays":days},
        "required":["part","tool","step"],"additionalProperties":false})
}

fn now(db: &Connection) -> Result<i64> {
    Ok(db.query_row("SELECT unixepoch()", [], |r| r.get(0))?)
}
fn date(db: &Connection, at: i64) -> Result<String> {
    Ok(db.query_row("SELECT date(?,'unixepoch','localtime')", [at], |r| r.get(0))?)
}

fn optional(v: &Value, k: &str, max: i64) -> Result<Option<i64>> {
    if v[k].is_null() {
        return Ok(None);
    }
    Ok(Some(
        v[k].as_i64()
            .filter(|n| (0..=max).contains(n))
            .context("invalid amount")?,
    ))
}

// Do not bind by basename. A pinned older version and today's default
// can legitimately differ. Loading and unrelated chat attachments don't count.
fn drawing(db: &Connection, project: i64, room: i64, asset: i64) -> Result<Option<(String, i64)>> {
    let r = db
        .query_row(
            "SELECT a.name,coalesce(m.number,0) FROM assets a
        LEFT JOIN version_members m ON m.asset=a.id
        WHERE a.id=? AND a.project=? AND a.kind!='loading' AND a.bytes>0
        AND ((a.room IS NULL AND a.project>0) OR (a.room=? AND a.turn IS NOT NULL
          AND NOT EXISTS(SELECT 1 FROM stale_personal WHERE turn=a.turn)))",
            [asset, project, room],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()?;
    if let Some((_, n)) = &r
        && *n > 0
    {
        let list = crate::versions::visible(db, room, project)?;
        let Some(v) = list.get(&asset) else {
            return Ok(None);
        };
        let chosen = v["locked"].as_i64().or(v["current"].as_i64());
        if chosen.is_some_and(|c| c != *n) || chosen.is_none() && v["multiple"] == true {
            return Ok(None);
        }
    }
    Ok(r)
}

pub(super) fn register(db: &Connection, note: i64, v: &Value) -> Result<()> {
    let (room, project, turn, prompt, device, doc) = db.query_row(
        "SELECT n.room,n.project,n.turn,t.prompt,s.device,n.document
        FROM route_notes n JOIN turns t ON t.seq=n.turn JOIN turn_senders s ON s.turn=t.seq
        JOIN devices d ON d.id=s.device AND NOT d.revoked
        WHERE n.id=? AND NOT EXISTS(SELECT 1 FROM local_context WHERE room=n.room)",
        [note],
        |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
            ))
        },
    )?;
    let doc: Value = serde_json::from_str(&doc)?;
    let part = text(v, "part", 60)?;
    let tool = text(v, "tool", 40)?;
    let step = text(v, "step", 180)?;
    let word = signals::key(tool);
    ensure!(
        part.chars().count() >= 2
            && word.chars().count() >= 2
            && step.to_lowercase().contains(&word)
            && !signals::incidental(step)
            && doc["options"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|o| ["effect", "devices"]
                    .iter()
                    .any(|k| o[*k].as_str().is_some_and(|s| s.contains(step)))),
        "identify the actual step"
    );
    let request = v["quote"].as_str().unwrap_or_default();
    let active = tracking::asks(&prompt, request, "use")
        && request.contains(part)
        && (request.to_lowercase().contains(&word)
            || [
                "开始备料",
                "准备加工",
                "按这个方案做",
                "跟进加工",
                "安排加工",
            ]
            .iter()
            .any(|s| request.contains(s)))
        && !signals::incidental(request)
        && !signals::hypothetical(&prompt);
    let state = if active { "active" } else { "draft" };
    let mut spec = json!({"immediate":active && ["立刻","马上","现在就","现在开始","正在做","现在做","今天就","现在要","现在用"].iter().any(|s|request.contains(s))});
    for k in ["material", "tolerance"] {
        if !v[k].is_null() {
            spec[k] = json!(text(v, k, 72)?);
        }
    }
    if let Some(q) = optional(v, "quantity", 1_000_000)? {
        ensure!(q > 0, "quantity");
        spec["quantity"] = json!(q);
    }
    let make = optional(v, "makeDays", 365)?;
    let ship = optional(v, "shipDays", 365)?;
    spec["makeDays"] = json!(make);
    spec["shipDays"] = json!(ship);
    let due = if v["day"].is_string() {
        let now = now(db)?;
        let (end, _) = tracking::dates::resolve(db, &prompt, v, now)?;
        Some(date(db, end)?)
    } else {
        None
    };
    let review = if let (Some(day), Some(a), Some(b)) = (&due, make, ship) {
        Some(
            db.query_row("SELECT date(?1,?2||' days')", params![day, -(a + b)], |r| {
                r.get::<_, String>(0)
            })?,
        )
    } else {
        None
    };
    let asset = optional(v, "drawing", i64::MAX)?;
    let number = if let Some(a) = asset {
        Some(
            drawing(db, project, room, a)?
                .context("use a current drawing")?
                .1,
        )
    } else {
        None
    };
    db.execute("INSERT INTO build_steps(note,part,tool,word,step,spec,drawing,number,due,review,mode,device)
       VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",params![note,part,tool,word,step,spec.to_string(),asset,number,due,review,state,device])?;
    if let Some(a) = asset {
        db.execute(
            "INSERT OR IGNORE INTO change_inputs SELECT ?1,'asset',?2,revision FROM changes_latest",
            [turn, a],
        )?;
    }
    Ok(())
}

#[derive(Clone)]
struct Part {
    note: i64,
    room: i64,
    project: i64,
    turn: i64,
    part: String,
    tool: String,
    word: String,
    step: String,
    spec: Value,
    asset: Option<i64>,
    number: Option<i64>,
    due: Option<String>,
    review: Option<String>,
    mode: String,
    rev: i64,
    live: bool,
    query: Option<i64>,
    stamp: String,
}
fn get(db: &Connection, id: i64) -> Result<Option<Part>> {
    let r = db
        .prepare_cached(
            "SELECT note,room,project,turn,part,tool,word,step,spec,drawing,number,due,
        review,mode,rev,folder='inbox',lookup,stamp FROM build_visible WHERE note=?",
        )?
        .query_row([id], |r| {
            Ok(Part {
                note: r.get(0)?,
                room: r.get(1)?,
                project: r.get(2)?,
                turn: r.get(3)?,
                part: r.get(4)?,
                tool: r.get(5)?,
                word: r.get(6)?,
                step: r.get(7)?,
                spec: serde_json::from_str(&r.get::<_, String>(8)?).unwrap_or_default(),
                asset: r.get(9)?,
                number: r.get(10)?,
                due: r.get(11)?,
                review: r.get(12)?,
                mode: r.get(13)?,
                rev: r.get(14)?,
                live: r.get(15)?,
                query: r.get(16)?,
                stamp: r.get(17)?,
            })
        })
        .optional()?;
    Ok(r)
}

pub(super) fn owner(
    db: &Connection,
    room: i64,
    project: i64,
    device: &str,
    v: &Value,
) -> Result<()> {
    let tx = immediate(db)?;
    let p = get(&tx, v["id"].as_i64().context("id")?)?.context("step")?;
    ensure!(
        device_ok(&tx, device)?
            && p.live
            && p.room == room
            && p.project == project
            && v["revision"] == p.rev,
        "scope or stale"
    );
    let next = match (p.mode.as_str(), v["cmd"].as_str()) {
        ("active", Some("pause")) => "paused",
        ("active" | "paused", Some("finish")) => "done",
        ("draft" | "paused", Some("start")) => "active",
        _ => anyhow::bail!("transition"),
    };
    if next == "done" {
        let status = signals::status(&tx, &p, &date(&tx, now(&tx)?)?)?;
        tx.execute(
            "INSERT INTO build_closed SELECT ?,?,?,?,unixepoch()",
            params![p.note, status.cause, status.state, status.stamp],
        )?;
        tx.execute("INSERT INTO build_archive SELECT ?1,l.offer FROM build_lines l WHERE l.note=?1 AND l.stamp=?2",params![p.note,status.stamp])?;
    }
    tx.execute(
        "UPDATE build_steps SET mode=?,rev=rev+1,device=?,dirty=1 WHERE note=?",
        params![next, device, p.note],
    )?;
    tx.execute(
        "INSERT INTO build_log(note,kind,device) VALUES(?,?,?)",
        params![p.note, next, device],
    )?;
    signals::sync(&tx, p.note, now(&tx)?)?;
    tx.commit()?;
    Ok(())
}
