//! Local, source-backed stages. Capture has no model call. Neither a graph
//! edge, an experiment receipt nor a user review gives permission to act.
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

mod browse;
mod detail;
#[cfg(test)]
mod tests;

pub fn schema(db: &Connection) -> Result<()> {
    let first: bool = db.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='history_events')",
        [],
        |r| r.get(0),
    )?;
    db.execute_batch(include_str!("history_graph/schema.sql"))?;
    db.execute_batch(include_str!("history_graph/capture.sql"))?;
    if first {
        db.execute_batch(include_str!("history_graph/backfill.sql"))?;
        // Old rows entered together. Their database order says nothing about
        // the sequence in which an imported conversation actually happened.
        db.execute("INSERT INTO history_baseline VALUES(?)", [revision(db)?])?;
    }
    Ok(())
}

pub fn tick(db: &Connection) -> Result<()> {
    let pending = db
        .prepare_cached("SELECT EXISTS(SELECT 1 FROM history_stages WHERE latest>covered)")?
        .query_row([], |r| r.get::<_, bool>(0))?;
    if pending {
        db.prepare_cached(include_str!("history_graph/tick.sql"))?
            .execute([])?;
    }
    Ok(())
}

fn revision(db: &Connection) -> Result<i64> {
    Ok(db.query_row(
        "SELECT coalesce((SELECT seq FROM sqlite_sequence WHERE name='history_events'),0)",
        [],
        |r| r.get(0),
    )?)
}
pub(super) fn invalidations(db: &Connection) -> Result<i64> {
    Ok(db.query_row(
        "SELECT revision FROM history_invalidations WHERE id=1",
        [],
        |r| r.get(0),
    )?)
}

#[derive(Default)]
struct Review {
    id: i64,
    prior: i64,
    adopted: bool,
    split: bool,
    correction: i64,
    undoable: bool,
}

fn review(db: &Connection, node: i64, at: i64) -> Result<Review> {
    Ok(db
        .prepare_cached(
            "SELECT id,prior,adopted,split,correction,undoable FROM history_reviews
         WHERE node=?1 AND id<=?2 AND project=(SELECT project FROM history_nodes WHERE node=?1)
         ORDER BY id DESC LIMIT 1",
        )?
        .query_row([node, at], |r| {
            Ok(Review {
                id: r.get(0)?,
                prior: r.get(1)?,
                adopted: r.get(2)?,
                split: r.get(3)?,
                correction: r.get(4)?,
                undoable: r.get(5)?,
            })
        })
        .optional()?
        .unwrap_or_default())
}

fn editable(kind: &str) -> bool {
    matches!(
        kind,
        "user" | "assistant" | "finding" | "proposal" | "result"
    )
}

struct Scope {
    project: i64,
    room: i64,
    seq: i64,
    node: i64,
    at: i64,
    latest: i64,
}

impl Scope {
    // Use the same scope for expansion and changes. In particular a node id
    // supplied by a client is never proof that the node is still visible.
    fn resolve(&self, db: &Connection) -> Result<(i64, String)> {
        Ok(db.query_row(
            "SELECT seq,kind FROM history_nodes WHERE node=?1 AND node<=?2
             AND project=?3 AND (origin=?3 OR room=?4)",
            [self.node, self.at, self.project, self.room],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?)
    }

    fn change(&mut self, db: &Connection, action: &str, v: &Value) -> Result<()> {
        ensure!(
            self.at == self.latest && v["revision"] == self.latest,
            "stale"
        );
        if matches!(action, "link" | "unlink") {
            return self.relate(db, action, v);
        }
        let (seq, kind) = self.resolve(db)?;
        ensure!(self.writable(db, seq)?, "archive");
        ensure!(editable(&kind), "source");
        let mut r = review(db, self.node, self.latest)?;
        if action == "restore" {
            ensure!(r.undoable, "unchanged");
            r = review(db, self.node, r.prior)?;
        } else {
            ensure!(!r.split, "detached");
            r.prior = r.id;
            r.undoable = true;
            match action {
                "adopt" => {
                    ensure!(crate::changes::check(db, seq, false)?, "stale");
                    ensure!(!r.adopted && r.correction == 0, "superseded");
                    r.adopted = true;
                }
                "split" => {
                    r.split = true;
                    r.adopted = false;
                }
                "correct" => {
                    let source = v["source"].as_i64().context("source")?;
                    let replacement = db.query_row(
                        "SELECT node FROM history_nodes WHERE seq=?1 AND kind='user'
                         AND project=?2 AND (origin=?2 OR room=?3)",
                        [source, self.project, self.room],
                        |row| row.get::<_, i64>(0),
                    )?;
                    ensure!(
                        replacement != self.node && replacement != r.correction,
                        "unchanged"
                    );
                    let source_review = review(db, replacement, self.latest)?;
                    ensure!(
                        !source_review.split && source_review.correction == 0,
                        "obsolete statement"
                    );
                    r.correction = replacement;
                    r.adopted = false;
                }
                _ => anyhow::bail!("action"),
            }
        }
        db.execute(
            "INSERT INTO history_events(turn,kind,ref,created) VALUES(?,'review',?,unixepoch())",
            [seq, self.node],
        )?;
        self.latest = db.last_insert_rowid();
        self.at = self.latest;
        db.execute(
            "INSERT INTO history_reviews(id,node,project,prior,adopted,split,correction,undoable)
            VALUES(?,?,?,?,?,?,?,?)",
            params![
                self.latest,
                self.node,
                self.project,
                r.prior,
                r.adopted,
                r.split,
                r.correction,
                r.undoable
            ],
        )?;
        Ok(())
    }

    fn page(&self, db: &Connection, after: i64, floor: i64) -> Result<Value> {
        let focus = if self.node == 0 {
            self.seq
        } else {
            self.resolve(db)?.0
        };
        let mut stmt = db.prepare_cached(include_str!("history_graph/adjacent.sql"))?;
        const PAGE: i64 = 12;
        let mut rows = stmt.query([
            focus,
            self.at,
            self.node,
            self.project,
            self.room,
            PAGE + 1,
            after,
        ])?;
        let mut items = Vec::new();
        let mut next = 0;
        while let Some(row) = rows.next()? {
            if items.len() == PAGE as usize {
                next = after + PAGE;
                break;
            }
            items.push(detail::item(db, row, self.at == self.latest)?);
        }
        let (summary, ready) = detail::summary(db, focus, self.at)?;
        let prior_anchor: i64 = db.query_row(
            "SELECT coalesce(min(node),0) FROM history_nodes WHERE seq=? AND node<=?",
            [focus, self.at],
            |r| r.get(0),
        )?;
        let previous: i64 = db.query_row(
            "SELECT coalesce(max(id)-1,0) FROM history_events
             WHERE ((turn=?1 AND (via>0 OR kind IN ('review','trial','run','approval')))
               OR (via=?1 AND via>0)) AND id<=?2 AND id>?3
               AND id>(SELECT min(id) FROM history_events WHERE turn=?1 AND via=0)",
            [focus, self.at, floor],
            |r| r.get(0),
        )?;
        Ok(
            json!({"event":"history_graph","ok":true,"room":self.room,"seq":self.seq,
           "node":self.node,"focus":focus,"as_of":self.at,"previous":previous,"revision":self.latest,
           "summary":summary,"ready":ready,"items":items,"next":next,"reason":"",
           "earliest":prior_anchor,"writable":self.writable(db,focus)?}),
        )
    }
}

fn number(v: &Value, key: &str) -> Result<i64> {
    if v[key].is_null() {
        return Ok(0);
    }
    v[key].as_i64().filter(|n| *n >= 0).context("number")
}

fn request(db: &Connection, project: i64, room: i64, v: &Value) -> Result<Value> {
    ensure!(room > 0 && v["id"] == room, "room");
    let tx = db.unchecked_transaction()?;
    let requested = number(v, "seq")?;
    let seq = tx.query_row(
        "SELECT seq FROM history_turns WHERE room=?1 AND project=?2 AND (?3=0 OR seq=?3)
         ORDER BY seq DESC LIMIT 1",
        [room, project, requested],
        |r| r.get::<_, i64>(0),
    )?;
    let latest = revision(&tx)?;
    let floor = tx.query_row("SELECT through FROM history_baseline", [], |r| {
        r.get::<_, i64>(0)
    })?;
    let at = match number(v, "as_of")? {
        0 => latest,
        id => id,
    };
    ensure!(at >= floor && at <= latest, "revision");
    let mut scope = Scope {
        room,
        seq,
        node: number(v, "node")?,
        project,
        latest,
        at,
    };
    let action = v["action"].as_str().unwrap_or("show");
    let after = number(v, "after")?;
    let mut response = if matches!(action, "timeline" | "sources") {
        scope.browse(&tx, action, after)?
    } else {
        if action != "show" {
            scope.change(&tx, action, v)?;
        }
        scope.page(&tx, after, floor)?
    };
    response["after"] = json!(after);
    response["invalidations"] = json!(invalidations(&tx)?);
    for row in response["items"].as_array_mut().context("items")? {
        if row["can_edit"] == true && !scope.writable(&tx, row["seq"].as_i64().context("seq")?)? {
            row["can_edit"] = json!(false);
            row["can_restore"] = json!(false);
        }
        for (key, out) in [
            ("created", "recorded"),
            ("reviewed", "changed"),
            ("related", "joined"),
        ] {
            if let Some(time) = row[key].as_i64() {
                let stamp: Option<String> = tx
                    .prepare_cached("SELECT strftime('%Y-%m-%d %H:%M',?,'unixepoch','localtime')")?
                    .query_row([time], |r| r.get(0))?;
                row[out] = json!(stamp);
            }
        }
    }
    tx.commit()?;
    Ok(response)
}

pub fn command(db: &Connection, project: i64, room: i64, v: &Value) -> Value {
    request(db, project, room, v).unwrap_or_else(|_| {
        json!({
            "event":"history_graph","room":room,"ok":false,"items":[],"next":0,
            "reason":"这段依据可能已变化或不可用。请回到原对话，重新查看。"
        })
    })
}
