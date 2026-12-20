use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
mod gateway;
mod lookup;
mod model;
mod records;
pub(crate) use records::bind as bind_source;
mod review;
mod study;
pub(crate) use study::spec as guide_spec;

// Used only by the separate, owner-invoked CLI experiment with a reviewed
// query file. There is no equivalent raw dispatch op on a device connection.
pub fn reviewed_lookup(v: &Value) -> Result<Value> {
    let provider = text(v, "provider", 12)?;
    let address = gateway::address(provider, v["query"].as_str().context("term")?)?;
    if v.get("approved").is_none() {
        return Ok(json!({"address":address}));
    }
    ensure!(v["approved"] == address, "unexpected query destination");
    let results = gateway::sources(provider, &gateway::fetch(&address)?)?;
    Ok(json!({"sources":results}))
}
#[cfg(test)]
mod tests;
pub use lookup::{Worker, from_watch};
#[cfg(test)]
use lookup::{authorize, run};
pub use model::{RULES, call, spec};
use review::page;
pub use review::{command, context, summary};

pub fn schema(db: &Connection) -> Result<()> {
    db.execute_batch(include_str!("routes/schema.sql"))?;
    db.execute_batch(include_str!("routes/study/schema.sql"))?;
    Ok(())
}

pub(crate) fn immediate(db: &Connection) -> Result<rusqlite::Transaction<'_>> {
    Ok(rusqlite::Transaction::new_unchecked(
        db,
        rusqlite::TransactionBehavior::Immediate,
    )?)
}

pub(crate) fn device_ok(db: &Connection, device: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM devices WHERE id=? AND revoked=0)",
        [device],
        |r| r.get(0),
    )?)
}

pub(crate) fn text<'a>(v: &'a Value, name: &str, limit: usize) -> Result<&'a str> {
    v[name]
        .as_str()
        .map(str::trim)
        .filter(|s| {
            !s.is_empty()
                && s.chars().count() <= limit
                && !s.contains(['\0', '\u{202e}', '\u{2066}', '\u{2067}', '\u{2068}'])
        })
        .context("missing or oversized field")
}

pub(crate) fn origin(db: &Connection, room: i64, turn: i64) -> Result<i64> {
    let project = db.query_row(
        "SELECT r.project FROM rooms r JOIN turns t ON t.room=r.id
        WHERE r.id=? AND t.seq=? AND r.folder='inbox' AND t.state IN ('running','complete')
          AND NOT EXISTS(SELECT 1 FROM project_folders WHERE room=r.id)
          AND NOT EXISTS(SELECT 1 FROM stale_personal WHERE turn=t.seq)",
        [room, turn],
        |r| r.get(0),
    )?;
    ensure!(crate::projects::active(db, project)?, "inactive project");
    Ok(project)
}
