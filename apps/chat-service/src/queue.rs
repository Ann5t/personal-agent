//! An editor sees one complete instruction at a time. Viewing pauses the
//! remaining queue. Saving, removing and resuming require the same snapshot.
use super::*;
use rusqlite::Connection;

pub fn schema(db: &Connection) -> Result<()> {
    db.execute_batch("
      CREATE INDEX IF NOT EXISTS waiting_order ON waiting(room,id);
      CREATE TABLE IF NOT EXISTS queue_stamp(room INTEGER PRIMARY KEY, stamp TEXT NOT NULL);
      DELETE FROM queue_stamp;
      INSERT INTO queue_stamp SELECT room,hex(randomblob(16)) FROM waiting GROUP BY room;
      CREATE TRIGGER IF NOT EXISTS queued AFTER INSERT ON waiting BEGIN
        INSERT OR REPLACE INTO queue_stamp VALUES(NEW.room,hex(randomblob(16)));
      END;
      CREATE TRIGGER IF NOT EXISTS edited_instruction AFTER UPDATE OF body ON waiting BEGIN
        UPDATE queue_stamp SET stamp=hex(randomblob(16)) WHERE room=NEW.room;
      END;
      CREATE TRIGGER IF NOT EXISTS dequeued AFTER DELETE ON waiting BEGIN
        UPDATE queue_stamp SET stamp=hex(randomblob(16)) WHERE room=OLD.room;
        DELETE FROM queue_stamp WHERE room=OLD.room AND NOT EXISTS(SELECT 1 FROM waiting WHERE room=OLD.room);
      END;")?;
    Ok(())
}

pub(super) fn stamp(db: &Connection, room: i64) -> Result<String> {
    Ok(db
        .query_row("SELECT stamp FROM queue_stamp WHERE room=?", [room], |r| {
            r.get(0)
        })
        .optional()?
        .unwrap_or_default())
}

pub(super) fn check(db: &Connection, room: i64, token: &str) -> Result<()> {
    ensure!(
        !token.is_empty() && stamp(db, room)? == token,
        "stale queue"
    );
    Ok(())
}

fn inspect(db: &Connection, room: i64, v: &Value) -> Result<Value> {
    let op = v["op"].as_str().context("operation")?;
    let pos = v["position"]
        .as_i64()
        .filter(|i| *i >= 0)
        .context("position")?;
    let token = v["stamp"].as_str().unwrap_or_default();
    let tx = db.unchecked_transaction()?;
    if op != "queue_view" || !token.is_empty() {
        check(&tx, room, token)?;
    }
    if matches!(op, "queue_edit" | "queue_cancel") {
        let id = v["message"].as_i64().context("message")?;
        ensure!(
            tx.query_row(
                "SELECT id FROM waiting WHERE room=? ORDER BY id LIMIT 1 OFFSET ?",
                [room, pos],
                |r| r.get::<_, i64>(0)
            )? == id,
            "stale queue"
        );
        if op == "queue_edit" {
            let text = v["text"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .context("empty message")?;
            tx.execute(
                "UPDATE waiting SET body=? WHERE room=? AND id=?",
                params![text, room, id],
            )?;
        } else {
            tx.execute("DELETE FROM waiting WHERE room=? AND id=?", [room, id])?;
        }
    }
    let count = tx.query_row("SELECT count(*) FROM waiting WHERE room=?", [room], |r| {
        r.get::<_, i64>(0)
    })?;
    let mut item = json!({"event":"queue_item","room":room,"count":count,"stamp":stamp(&tx,room)?,"action":op});
    if count > 0 {
        let position = pos.min(count - 1);
        let (id, body) = tx.query_row(
            "SELECT id,body FROM waiting WHERE room=? ORDER BY id LIMIT 1 OFFSET ?",
            [room, position],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
        )?;
        let target = execution::remote::Target::queued(&tx, id)?;
        item["position"] = json!(position);
        item["message"] = json!(id);
        item["text"] = json!(body);
        item["target"] = json!(target.map(|t| t.caption()).unwrap_or_default());
    }
    tx.commit()?;
    Ok(item)
}

impl Session {
    pub(super) fn queue_control(&mut self, room: i64, v: &Value) -> Result<()> {
        ensure!(
            room > 0 && room == self.db.active && self.db.writable()?,
            "inactive"
        );
        let running = self.jobs.values().find(|g| g.room == room).map(|g| g.seq);
        ensure!(running.is_some() || !self.reserved(room), "queue starting");
        let item = inspect(&self.db.db, room, v)?;
        let paused = running.is_some_and(|seq| self.chain.remove(&seq));
        self.notify(item)?;
        if paused || v["op"] != "queue_view" {
            self.updated.push(room);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn old_edit_cancel_and_resume_are_not_replayed_after_changes_or_restart() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let s = Store::open(tmp.path())?;
        let db = &s.db;
        db.execute_batch(
            "INSERT INTO waiting(room,body) VALUES(1,'first'),(1,'second'),(2,'private')",
        )?;
        let target = execution::remote::Target::Pinned {
            stamp: String::new(),
            device: "one".into(),
            label: "书房".into(),
            arch: "arm64".into(),
        };
        target.queue(db, 2)?;
        let read = json!({"op":"queue_view","position":1});
        let second = inspect(db, 1, &read)?;
        assert_eq!(second["count"], 2);
        assert_eq!(second["text"], "second");
        assert!(second["target"].as_str().unwrap().contains("书房"));
        let mut edit = json!({"op":"queue_edit","message":2,"position":1,"stamp":second["stamp"],"text":"修改\n第二行"});
        assert!(inspect(db, 2, &edit).is_err());
        let updated = inspect(db, 1, &edit)?;
        assert_eq!(updated["text"], "修改\n第二行");
        assert_eq!(updated["target"], second["target"]);
        assert!(inspect(db, 1, &edit).is_err());
        edit["op"] = json!("queue_cancel");
        assert!(inspect(db, 1, &edit).is_err());
        edit["stamp"] = updated["stamp"].clone();
        let last = inspect(db, 1, &edit)?;
        assert_eq!(last["text"], "first");
        assert_eq!(last["position"], 0);
        assert!(execution::remote::Target::queued(db, 2)?.is_none());
        let old = last["stamp"].as_str().unwrap();
        check(db, 1, old)?;
        drop(s);
        let s = Store::open(tmp.path())?;
        assert!(check(&s.db, 1, old).is_err());
        assert_eq!(inspect(&s.db, 2, &read)?["text"], "private");
        Ok(())
    }
}
