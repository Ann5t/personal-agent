//! A conversation is an entry to an assignment. Local edits, model proposals,
//! and printable editions all refer to the same revisioned manuscript.
use crate::store::{device_ok, immediate, sha256_text};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

mod editing;
mod model;
mod owner;
mod paper;
pub(crate) mod retention;
#[cfg(test)]
mod tests;
pub(crate) mod tracking;

pub(crate) use model::{RULES, call, spec};
pub(crate) use owner::{check_print, command, decorate, download};
pub(crate) use tracking::Revision;

pub(crate) fn schema(db: &Connection) -> Result<()> {
    db.execute_batch(include_str!("documents/schema.sql"))?;
    db.execute_batch(include_str!("documents/tracking.sql"))?;
    db.execute_batch(include_str!("documents/tracking/notices.sql"))?;
    Ok(())
}

fn positive(v: &Value, key: &str) -> Result<i64> {
    v[key]
        .as_i64()
        .filter(|&id| id > 0)
        .context("missing reference")
}

fn text<'a>(v: &'a Value, key: &str, max: usize) -> Result<&'a str> {
    v[key]
        .as_str()
        .map(str::trim)
        .filter(|s| {
            !s.is_empty()
                && s.chars().count() <= max
                && !s.chars().any(|c| {
                    (c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
                        || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
                })
        })
        .context("missing or invalid text")
}

#[derive(Debug, Clone)]
struct Part {
    id: i64,
    version: i64,
    anchor: i64,
    kind: String,
    body: String,
    kept: bool,
    owner: bool,
}
impl Part {
    fn value(&self) -> Value {
        json!({"part":self.id,"kind":self.kind,"text":self.body,"changed":self.version,
           "kept":self.kept,"manual":self.owner,"removed":self.body.is_empty()})
    }
    fn write(&self, db: &Connection, doc: i64) -> Result<()> {
        db.execute(
            "INSERT INTO document_edits VALUES(?,?,?,?,?,?,?,?)",
            params![
                doc,
                self.id,
                self.version,
                self.anchor,
                self.kind,
                self.body,
                self.kept,
                self.owner
            ],
        )?;
        Ok(())
    }
}

fn parts(db: &Connection, doc: i64, version: i64) -> Result<Vec<Part>> {
    if version == 0 {
        return Ok(vec![]);
    }
    let mut query=db.prepare_cached("SELECT e.part,e.version,e.anchor,e.kind,e.body,e.kept,e.owner
      FROM (SELECT part,max(version) AS last FROM document_edits WHERE doc=?1 AND version<=?2 GROUP BY part) p
      JOIN document_edits e ON e.doc=?1 AND e.part=p.part AND e.version=p.last ORDER BY e.part")?;
    let mut children = HashMap::<i64, Vec<Part>>::new();
    for row in query.query_map([doc, version], |r| {
        Ok(Part {
            id: r.get(0)?,
            version: r.get(1)?,
            anchor: r.get(2)?,
            kind: r.get(3)?,
            body: r.get(4)?,
            kept: r.get(5)?,
            owner: r.get(6)?,
        })
    })? {
        let part = row?;
        children.entry(part.anchor).or_default().push(part);
    }
    let mut stack = children.remove(&0).context("missing title")?;
    let mut out = Vec::new();
    while let Some(p) = stack.pop() {
        if let Some(list) = children.remove(&p.id) {
            stack.extend(list);
        }
        out.push(p);
    }
    ensure!(
        children.is_empty() && out[0].kind == "title",
        "broken order"
    );
    Ok(out)
}

struct Access {
    doc: i64,
    version: i64,
    edit: bool,
}
fn access(db: &Connection, room: i64, doc: i64, linked: bool) -> Result<Access> {
    Ok(db.query_row(
        "SELECT version,
        (SELECT folder FROM rooms WHERE id=d.entry)='inbox' AND
        (SELECT folder FROM rooms WHERE id=d.room) IN ('inbox','trash')
        FROM accessible_documents d WHERE d.doc=?1 AND d.entry=?2
        AND (NOT ?3 OR EXISTS (SELECT 1 FROM document_links l JOIN turns t ON l.turn=t.seq
            WHERE l.doc=?1 AND t.room=?2))",
        params![doc, room, linked],
        |r| {
            Ok(Access {
                doc,
                version: r.get(0)?,
                edit: r.get(1)?,
            })
        },
    )?)
}

fn current(db: &Connection, doc: i64, version: i64) -> Result<(String, i64)> {
    Ok(db.query_row(
        "SELECT (SELECT body FROM document_edits WHERE doc=?1 AND part=1 AND version<=?2
        ORDER BY version DESC LIMIT 1), pages FROM document_versions WHERE doc=?1 AND version=?2",
        [doc, version],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?)
}

fn max_pages(v: &Value, default: i64) -> Result<i64> {
    let pages = v
        .get("max_pages")
        .map(|x| x.as_i64().context("invalid pages"))
        .transpose()?
        .unwrap_or(default);
    ensure!((0..=500).contains(&pages), "invalid pages");
    Ok(pages)
}

fn link(db: &Connection, doc: i64, version: i64, turn: i64, reason: &str) -> Result<()> {
    db.execute(
        "INSERT OR IGNORE INTO document_links VALUES(?,?,?,?)",
        params![doc, turn, version, reason],
    )?;
    Ok(())
}

// A retry has to carry the same body. Replaying a receipt is never permission
// to replay its update over newer text.
fn receipt(db: &Connection, who: &str, key: &str, signature: &str) -> Result<Option<(i64, i64)>> {
    let hit = db
        .query_row(
            "SELECT doc,version,signature FROM document_requests WHERE origin=? AND key=?",
            [who, key],
            |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?)),
        )
        .optional()?;
    if let Some((doc, ver, stored)) = hit {
        ensure!(stored == signature, "request reused");
        Ok(Some((doc, ver)))
    } else {
        Ok(None)
    }
}
fn remember(
    db: &Connection,
    who: &str,
    key: &str,
    sig: &str,
    doc: i64,
    version: i64,
) -> Result<()> {
    db.execute(
        "INSERT INTO document_requests VALUES(?,?,?,?,?)",
        params![who, key, doc, version, sig],
    )?;
    Ok(())
}
