//! Task history is part of the turn. Keep only known event types, measured
//! time since dispatch and optional plan counts, never model/tool payloads.
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::time::Instant;

pub mod usage;

const PAGE: usize = 24;

pub fn schema(db: &Connection) -> Result<()> {
    db.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS task_usage(
            turn INTEGER PRIMARY KEY, scope TEXT NOT NULL, high INTEGER, tokens INTEGER, partial INTEGER NOT NULL);
        CREATE TRIGGER IF NOT EXISTS remove_usage AFTER DELETE ON turns BEGIN
            DELETE FROM task_usage WHERE turn=OLD.seq;
        END;
        CREATE TABLE IF NOT EXISTS turn_trace(turn INTEGER PRIMARY KEY, tag TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS waiting_trace(message INTEGER PRIMARY KEY, tag TEXT NOT NULL);
        CREATE TRIGGER IF NOT EXISTS remove_trace AFTER DELETE ON turns BEGIN
            DELETE FROM turn_trace WHERE turn=OLD.seq;
        END;
        CREATE TRIGGER IF NOT EXISTS remove_waiting_trace AFTER DELETE ON waiting BEGIN
            DELETE FROM waiting_trace WHERE message=OLD.id;
        END;
        CREATE TABLE IF NOT EXISTS task_steps(
            id INTEGER PRIMARY KEY, turn INTEGER NOT NULL, elapsed INTEGER NOT NULL,
            kind TEXT NOT NULL, done INTEGER, total INTEGER);
        CREATE INDEX IF NOT EXISTS steps_for_turn ON task_steps(turn,id);
        CREATE TRIGGER IF NOT EXISTS remove_steps AFTER DELETE ON turns BEGIN
            DELETE FROM task_steps WHERE turn=OLD.seq;
        END;",
    )?;
    Ok(())
}

pub fn trace(db: &Connection, seq: i64) -> Option<String> {
    db.prepare_cached("SELECT tag FROM turn_trace WHERE turn=?")
        .ok()?
        .query_row([seq], |r| r.get::<_, String>(0))
        .ok()
        .filter(|s| crate::diagnostics::valid_tag(s))
}

pub fn elapsed(start: Instant) -> i64 {
    start.elapsed().as_millis() as i64
}

pub fn record(
    db: &Connection,
    seq: i64,
    start: Instant,
    kind: &'static str,
    plan: Option<(i64, i64)>,
) -> Result<()> {
    let (done, total) = plan.unzip();
    let ms = elapsed(start);
    db.execute(
        "INSERT INTO task_steps(turn,elapsed,kind,done,total) VALUES (?,?,?,?,?)",
        params![seq, ms, kind, done, total],
    )?;
    crate::diagnostics::tagged(
        kind,
        trace(db, seq).as_deref(),
        Some(seq),
        Some(ms as u64),
        None,
    );
    Ok(())
}

// Only public protocol codes. Never retain or forward arbitrary model errors.
pub fn reason(info: &Value) -> Option<&'static str> {
    match info.as_str() {
        Some("unauthorized") => Some("login_required"),
        Some("usageLimitExceeded") => Some("limited"),
        Some("contextWindowExceeded") => Some("context_full"),
        Some("serverOverloaded") => Some("upstream"),
        _ => match info["httpConnectionFailed"]["httpStatusCode"].as_i64() {
            Some(401) => Some("login_required"),
            Some(429) => Some("limited"),
            Some(500..=599) => Some("upstream"),
            _ => None,
        },
    }
}

pub fn plan(p: &Value) -> Option<(i64, i64)> {
    let rows = p["plan"].as_array()?;
    if rows.is_empty() {
        return None;
    }
    let mut done = 0;
    for step in rows {
        match step["status"].as_str()? {
            "completed" => done += 1,
            "pending" | "inProgress" => (),
            _ => return None,
        }
    }
    Some((done, rows.len() as i64))
}

fn event(r: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    Ok(
        json!({"id":r.get::<_,i64>(0)?,"kind":r.get::<_,String>(1)?,"ms":r.get::<_,i64>(2)?,
        "done":r.get::<_,Option<i64>>(3)?,"total":r.get::<_,Option<i64>>(4)?}),
    )
}

// Always expose the current job and unsuccessful turns. A quick plain reply
// shouldn't add a permanent control between each question and its answer.
pub fn summary(db: &Connection, seq: i64, state: &str) -> Result<Option<Value>> {
    let Some(last) = latest(db, seq, state)? else {
        return Ok(None);
    };
    if state == "complete" && last["ms"].as_i64().is_some_and(|n| n < 10_000) {
        let mut stmt=db.prepare_cached("SELECT EXISTS(SELECT 1 FROM task_steps WHERE turn=? AND kind NOT IN ('start','reply','complete'))")?;
        if !stmt.query_row([seq], |r| r.get::<_, bool>(0))? {
            return Ok(None);
        }
    }
    Ok(Some(last))
}
fn latest(db: &Connection, seq: i64, state: &str) -> Result<Option<Value>> {
    let mut stmt = db.prepare_cached(
        "SELECT id,kind,elapsed,done,total FROM task_steps
        WHERE turn=?1 ORDER BY id DESC LIMIT 1",
    )?;
    let Some(mut last) = stmt.query_row([seq], event).optional()? else {
        return Ok(None);
    };
    // A service restart interrupts running turns before a final timing
    // sample can be written. The previous sample is not the total duration.
    if state != "running" && last["kind"] != state {
        last["ms"] = Value::Null;
        last["kind"] = json!(state);
    }
    Ok(Some(last))
}

pub fn page(
    db: &Connection,
    room: i64,
    seq: i64,
    before: i64,
    started: Option<Instant>,
) -> Result<Value> {
    ensure!(room > 0 && seq > 0 && before >= 0, "invalid task");
    let state: String = db.query_row(
        "SELECT t.state FROM turns t JOIN rooms r ON r.id=t.room
        WHERE t.room=?1 AND t.seq=?2 AND r.folder!='trash'",
        [room, seq],
        |r| r.get(0),
    )?;
    let latest = latest(db, seq, &state)?;
    let mut stmt = db.prepare_cached(
        "SELECT id,kind,elapsed,done,total FROM task_steps
        WHERE turn=? AND id<? ORDER BY id DESC LIMIT ?",
    )?;
    let mut rows = stmt
        .query_map(
            [
                seq,
                if before == 0 { i64::MAX } else { before },
                (PAGE + 1) as i64,
            ],
            event,
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut next = 0;
    if rows.len() > PAGE {
        rows.pop();
        next = rows[PAGE - 1]["id"].as_i64().unwrap_or_default();
    }
    let ms = if state == "running" {
        started.map(elapsed)
    } else {
        latest.as_ref().and_then(|v| v["ms"].as_i64())
    };
    Ok(
        json!({"event":"progress","room":room,"seq":seq,"state":state,"ms":ms,
        "before":before,"next":next,"steps":rows,"trace":trace(db,seq),"usage":usage::summary(db,seq)?}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;
    #[test]
    fn failures_keep_only_known_categories() {
        assert_eq!(reason(&json!("unauthorized")), Some("login_required"));
        assert_eq!(
            reason(&json!({"httpConnectionFailed":{"httpStatusCode":401,"body":"private"}})),
            Some("login_required")
        );
        assert_eq!(
            reason(&json!({"httpConnectionFailed":{"httpStatusCode":503}})),
            Some("upstream")
        );
        assert_eq!(reason(&json!("private error contains 401")), None);
    }
    #[test]
    fn older_events_remain_reachable_and_private_after_switching() -> Result<()> {
        let d = tempfile::tempdir()?;
        let mut s = Store::open(d.path())?;
        let seq = s.begin("t", "private prompt")?;
        let room = s.active;
        let start = Instant::now();
        let p = json!({"plan":[{"step":"private task description","status":"completed"},{"step":"private filename","status":"inProgress"}]});
        assert_eq!(plan(&p), Some((1, 2)));
        assert!(plan(&json!({"plan":[{"status":"unknown"}]})).is_none());
        for _ in 0..(PAGE * 2 + 3) {
            record(&s.db, seq, start, "plan", plan(&p))?;
        }
        let first = page(&s.db, room, seq, 0, Some(start))?;
        assert_eq!(first["steps"][0]["done"], 1);
        assert!(!first.to_string().contains("private"));
        let mut cursor = first["next"].as_i64().unwrap();
        let mut ids = vec![];
        record(&s.db, seq, start, "web", None)?;
        while cursor > 0 {
            let block = page(&s.db, room, seq, cursor, Some(start))?;
            for event in block["steps"].as_array().unwrap() {
                let id = event["id"].as_i64().unwrap();
                assert!(id < cursor && !ids.contains(&id));
                ids.push(id);
            }
            cursor = block["next"].as_i64().unwrap();
        }
        assert_eq!(ids.len(), PAGE + 3);
        assert!(page(&s.db, room + 1, seq, 0, None).is_err());
        drop(s);
        let mut s = Store::open(d.path())?;
        let closed = page(&s.db, room, seq, 0, None)?;
        assert_eq!(closed["state"], "interrupted");
        assert!(closed["ms"].is_null());
        s.manage("move", room, "trash")?;
        assert!(page(&s.db, room, seq, 0, None).is_err());
        s.db.execute("DELETE FROM turns WHERE seq=?", [seq])?;
        assert!(summary(&s.db, seq, "interrupted")?.is_none());
        Ok(())
    }
}
