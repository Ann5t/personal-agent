//! An editor sees one complete instruction at a time. Viewing pauses the
//! remaining queue. Saving, removing and resuming require the same snapshot.
use super::*;
use rusqlite::Connection;

pub fn schema(db: &Connection) -> Result<()> {
    db.execute_batch("
      CREATE INDEX waiting_order ON waiting(room,id);
      CREATE TABLE queue_stamp(room INTEGER PRIMARY KEY, stamp TEXT NOT NULL);

      CREATE TRIGGER queued AFTER INSERT ON waiting BEGIN
        INSERT OR REPLACE INTO queue_stamp VALUES(NEW.room,hex(randomblob(16)));
      END;
      CREATE TRIGGER edited_instruction AFTER UPDATE OF body ON waiting BEGIN
        UPDATE queue_stamp SET stamp=hex(randomblob(16)) WHERE room=NEW.room;
      END;
      CREATE TRIGGER dequeued AFTER DELETE ON waiting BEGIN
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

fn inspect(store: &Store, room: i64, v: &Value) -> Result<Value> {
    let db = &store.db;
    let mut returned = 0;
    let mut released = 0;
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
            released = tx.query_row(
                "SELECT count(*) FROM reply_files WHERE message=?",
                [id],
                |r| r.get::<_, i64>(0),
            )?;
            // A restored queue keeps its files, but deliberately loses all
            // device identities. Reclaim only unowned drafts before dequeue.
            returned = tx.execute(
                "INSERT INTO drafts_owner(asset,device)
                 SELECT a.id,?3 FROM reply_files f JOIN assets a ON a.id=f.asset
                 WHERE f.message=?1 AND a.room=?2 AND a.turn IS NULL
                 AND NOT EXISTS(SELECT 1 FROM drafts_owner WHERE asset=a.id)",
                params![id, room, store.device],
            )?;
            tx.execute("DELETE FROM waiting WHERE room=? AND id=?", [room, id])?;
        }
    }
    let count = tx.query_row("SELECT count(*) FROM waiting WHERE room=?", [room], |r| {
        r.get::<_, i64>(0)
    })?;
    let mut item = json!({"event":"queue_item","room":room,"count":count,"stamp":stamp(&tx,room)?,"action":op,"returned":returned,"released":released});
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
        let (files, first) = tx.query_row(
            "SELECT count(*), substr(min(a.name),1,80) FROM reply_files f JOIN assets a ON a.id=f.asset
            WHERE f.message=? AND a.room=? AND a.turn IS NULL", [id, room],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?)),
        )?;
        item["attachments"] = json!(files);
        item["first_file"] = json!(first);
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
        let item = inspect(&self.db, room, v)?;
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
    fn cancelling_a_restored_reply_returns_only_its_unclaimed_files() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut store = Store::open(tmp.path())?;
        store.device = "desk".into();
        let db = &store.db;
        db.execute_batch(
            "INSERT INTO rooms(id,remote,title) VALUES(1,'a','test');
          INSERT INTO waiting(room,body) VALUES(1,'old'),(1,'keep');
          INSERT INTO assets(id,project,room,name,kind) VALUES
            (1,0,1,'old','text'),(2,0,1,'owned','text'),(3,0,1,'keep','text');
          INSERT INTO drafts_owner VALUES(2,'other');
          INSERT INTO reply_files VALUES(1,1),(2,1),(3,2)",
        )?;
        let cancel = json!({"op":"queue_cancel","position":0,"message":1,"stamp":stamp(db,1)?});
        let page = inspect(&store, 1, &json!({"op":"queue_view","position":0}))?;
        assert_eq!(page["attachments"], 2);
        assert_eq!(page["first_file"], "old");
        let reply = inspect(&store, 1, &cancel)?;
        assert_eq!(reply["returned"], 1);
        assert_eq!(reply["released"], 2);
        assert_eq!(reply["attachments"], 1);
        assert_eq!(reply["text"], "keep");
        assert!(inspect(&store, 1, &cancel).is_err());
        assert_eq!(
            db.query_row("SELECT device FROM drafts_owner WHERE asset=2", [], |r| {
                r.get::<_, String>(0)
            })?,
            "other"
        );
        assert_eq!(
            db.query_row("SELECT message FROM reply_files WHERE asset=3", [], |r| r
                .get::<_, i64>(
                0
            ))?,
            2
        );
        drop(store);
        let mut next = Store::open(tmp.path())?;
        next.active = 1;
        next.device = "phone".into();
        next.begin("a", "plain")?;
        assert_eq!(
            next.db.query_row(
                "SELECT count(*) FROM assets WHERE turn IS NOT NULL",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            0
        );
        assert_eq!(
            next.db
                .query_row("SELECT device FROM drafts_owner WHERE asset=1", [], |r| {
                    r.get::<_, String>(0)
                })?,
            "desk"
        );
        Ok(())
    }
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
        let second = inspect(&s, 1, &read)?;
        assert_eq!(second["count"], 2);
        assert_eq!(second["text"], "second");
        assert!(second["target"].as_str().unwrap().contains("书房"));
        let mut edit = json!({"op":"queue_edit","message":2,"position":1,"stamp":second["stamp"],"text":"修改\n第二行"});
        assert!(inspect(&s, 2, &edit).is_err());
        let updated = inspect(&s, 1, &edit)?;
        assert_eq!(updated["text"], "修改\n第二行");
        assert_eq!(updated["target"], second["target"]);
        assert!(inspect(&s, 1, &edit).is_err());
        edit["op"] = json!("queue_cancel");
        assert!(inspect(&s, 1, &edit).is_err());
        edit["stamp"] = updated["stamp"].clone();
        let last = inspect(&s, 1, &edit)?;
        assert_eq!(last["text"], "first");
        assert_eq!(last["position"], 0);
        assert!(execution::remote::Target::queued(db, 2)?.is_none());
        let old = last["stamp"].as_str().unwrap();
        check(db, 1, old)?;
        drop(s);
        let s = Store::open(tmp.path())?;
        assert!(check(&s.db, 1, old).is_err());
        assert_eq!(inspect(&s, 2, &read)?["text"], "private");
        Ok(())
    }
}
