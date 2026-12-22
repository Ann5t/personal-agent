//! Authoritative changes are ordered by when they took effect. Message numbers
//! are addresses only. A model can flag a conflict but can never clear a hold,
//! change a decision, approve a purchase or extend a device grant.
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

mod context;
mod guard;
mod model;
mod owner;
#[cfg(test)]
mod tests;
pub use context::prime;
pub(crate) use context::{index_decision, keys};
pub(crate) use guard::check_lookup;
pub use guard::{allowed, check, refresh};
pub(crate) use guard::{automatic_ok, current, impact};

// A newly proposed route from old evidence must also obey a stop that
// predates the creation of the route. Read only subsequent instructions
// in its own scope. The original remains available as history.
pub(crate) fn stopped_since(
    db: &Connection,
    project: i64,
    source: i64,
    topic: &str,
) -> Result<bool> {
    let mut query = db.prepare_cached(
        "SELECT t.prompt,t.room=(SELECT room FROM turns WHERE seq=?2) FROM change_stream e JOIN turns t ON t.seq=e.source
         JOIN rooms r ON r.id=t.room
         WHERE e.project=?1 AND e.kind='message' AND e.event>(
            SELECT coalesce(min(event),0) FROM change_stream WHERE source=?2 AND kind='message')
         AND r.folder!='trash' AND r.project=e.project AND t.state='complete'
         AND t.seq!=?2 AND t.room NOT IN (SELECT room FROM local_context)
         AND (instr(t.prompt,'停') OR instr(t.prompt,'取消') OR instr(t.prompt,'别')
          OR instr(t.prompt,'不要') OR instr(t.prompt,'不再') OR t.prompt LIKE '%stop %'
          OR t.prompt LIKE '%pause %' OR t.prompt LIKE '%cancel %')",
    )?;
    let mut rows = query.query([project, source])?;
    while let Some(r) = rows.next()? {
        let note = r.get::<_, String>(0)?;
        if guard::impact(topic, &note) == Some("hold")
            || (r.get::<_, Option<bool>>(1)? == Some(true)
                && matches!(
                    crate::work::speech::command(&note),
                    Some("stop" | "stop_branch")
                ))
        {
            return Ok(true);
        }
    }
    Ok(false)
}
pub use model::{DATES, RULES, call, spec};
pub use owner::{command, status};

pub fn local_room(db: &Connection, room: i64) -> Result<bool> {
    Ok(db
        .prepare_cached("SELECT EXISTS(SELECT 1 FROM local_context WHERE room=?)")?
        .query_row([room], |r| r.get(0))?)
}

pub fn schema(db: &Connection) -> Result<()> {
    db.execute_batch(include_str!("changes/schema.sql"))?;
    Ok(())
}

pub fn isolated(db: &Connection, turn: i64) -> Result<bool> {
    Ok(db
        .prepare_cached("SELECT EXISTS(SELECT 1 FROM change_steps WHERE turn=? AND isolated)")?
        .query_row([turn], |r| r.get(0))?)
}

#[derive(Debug)]
pub(crate) struct SelectionChanged;

impl std::fmt::Display for SelectionChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the selected input changed")
    }
}

impl std::error::Error for SelectionChanged {}

pub fn check_input(db: &Connection, turn: i64, asset: i64) -> Result<()> {
    let room = db.query_row("SELECT room FROM turns WHERE seq=?", [turn], |r| r.get(0))?;
    ensure!(
        !crate::versions::excludes_asset(db, room, asset)?,
        "chat locked to a different original"
    );
    // A model may have seen a catalog before it actually named an input.
    // Check at first use even if the change cursor already passed that event.
    ensure!(!db.query_row("SELECT EXISTS(SELECT 1 FROM change_steps step JOIN assets original ON original.id=?2
        JOIN version_groups g ON g.project=original.project AND g.name=original.name
        JOIN change_stream e ON e.project=g.project AND e.kind='selection' AND e.ref=g.selected
        WHERE step.turn=?1 AND e.event>step.opened AND original.room IS NULL AND g.selected!=original.id
        AND (e.room=0 OR e.room=step.room)
        AND NOT EXISTS(SELECT 1 FROM material_pins p WHERE p.asset=original.id AND p.room=step.room))",
        [turn,asset],|r|r.get::<_,bool>(0))?,SelectionChanged);
    ensure!(
        !isolated(db, turn)?
            || db.query_row(
                "SELECT EXISTS(SELECT 1 FROM assets a JOIN turns t ON a.room=t.room
      WHERE a.id=? AND t.seq=? AND a.turn IS NOT NULL)",
                [asset, turn],
                |r| r.get::<_, bool>(0)
            )?,
        "current chat only"
    );
    db.execute("INSERT INTO change_inputs SELECT ?1,'asset',?2,revision FROM changes_latest WHERE 1 ON CONFLICT DO NOTHING",[turn,asset])?;
    Ok(())
}

fn reference(db: &Connection, turn: i64, source: i64) -> Result<()> {
    ensure!(source != turn, "self reference");
    db.prepare_cached("INSERT INTO prior_reads(turn,source) VALUES(?,?) ON CONFLICT DO NOTHING")?
        .execute([turn, source])?;
    Ok(())
}

// A single answer may propose several experiments. A review's revision
// identifies the change, not the proposal the owner was talking about.
fn proposal_subject(row: &rusqlite::Row<'_>, item: &mut Value) -> Result<()> {
    if let Some(id) = row.get::<_, Option<i64>>("experiment")? {
        item["experiment"] = json!(id);
        item["proposal_title"] = json!(row.get::<_, Option<String>>("proposal_title")?);
    }
    Ok(())
}

// Keep the literal passages unchanged. A historical read cannot see a newer
// message through an annotation either. Newer decisions have a separate path.
pub fn annotate(
    db: &Connection,
    turn: i64,
    source: i64,
    local: bool,
    item: &mut Value,
) -> Result<()> {
    annotate_at(db, turn, source, local, false, item)
}

fn annotate_at(
    db: &Connection,
    turn: i64,
    source: i64,
    local: bool,
    live: bool,
    item: &mut Value,
) -> Result<()> {
    let mut stmt=db.prepare_cached("SELECT n.kind,n.adopted,n.split,n.correction,n.revision,
        t.seq,substr(t.prompt,1,360),length(t.prompt)>360,
        e.id AS experiment,CASE WHEN json_valid(e.plan) THEN substr(json_extract(e.plan,'$.title'),1,180) END AS proposal_title
        FROM history_current n JOIN turns here ON here.seq=?2
        LEFT JOIN turns t ON t.seq=n.correction_turn AND (t.seq<?2 OR ?4) AND t.seq!=?2
          AND (t.room=here.room OR (?3=0 AND t.room NOT IN (SELECT room FROM local_context)))
        LEFT JOIN experiments e ON e.id=n.ref AND n.kind='proposal'
        WHERE n.seq=?1 AND (n.adopted OR n.split OR n.correction!=0) ORDER BY n.revision DESC LIMIT 8")?;
    let mut rows = stmt.query(params![source, turn, local, live])?;
    let mut reviews = vec![];
    while let Some(r) = rows.next()? {
        let mut d = json!({"part":r.get::<_,String>(0)?,"revision":r.get::<_,i64>(4)?});
        proposal_subject(r, &mut d)?;
        if r.get::<_, bool>(2)? {
            d["state"] = json!("detached");
        } else if r.get::<_, i64>(3)? != 0 {
            d["state"] = json!("superseded");
            if let Some(replacement) = r.get::<_, Option<i64>>(5)? {
                reference(db, turn, replacement)?;
                d["replacement"] = json!({"turn":replacement,"user":r.get::<_,String>(6)?,"partial":r.get::<_,bool>(7)?,
                    "timing":crate::history_graph::timing::source(db,replacement)?});
            }
        } else {
            d["state"] = json!("adopted");
        }
        reviews.push(d);
    }
    if db
        .prepare_cached("SELECT EXISTS(SELECT 1 FROM change_steps WHERE turn=? AND late)")?
        .query_row([source], |r| r.get::<_, bool>(0))?
    {
        item["late"] = json!(true);
        item["warning"] =
            json!("Produced against an earlier revision. The answer is not the current decision.");
    }
    if !reviews.is_empty() {
        item["reviews"] = json!(reviews);
    }
    Ok(())
}
