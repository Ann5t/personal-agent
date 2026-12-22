//! Durable intake precedes the (potentially slow) connection to a model.
//! A committed message can be resumed from the queue, never from a resend.
use super::*;

pub(super) fn schema(db: &Connection) -> Result<()> {
    db.execute_batch(
        "
        CREATE TABLE discovery_dialog(
          room INTEGER PRIMARY KEY, quoted INTEGER);
        CREATE TRIGGER dialog_on_user_turn AFTER INSERT ON turns
        WHEN trim(NEW.prompt)!='' AND EXISTS(SELECT 1 FROM discoveries WHERE room=NEW.room) BEGIN
          INSERT OR IGNORE INTO discovery_dialog(room) VALUES(NEW.room);
        END;

        CREATE TABLE discovery_receipts(
          device TEXT NOT NULL, request TEXT NOT NULL, signature TEXT NOT NULL,
          room INTEGER NOT NULL, project INTEGER NOT NULL, message INTEGER NOT NULL UNIQUE,
          received INTEGER NOT NULL DEFAULT(unixepoch()), turn INTEGER, cancelled INTEGER,
          PRIMARY KEY(device,request));
        CREATE INDEX reply_room ON discovery_receipts(room);
        CREATE TABLE reply_files(
          asset INTEGER PRIMARY KEY, message INTEGER NOT NULL);
        CREATE TRIGGER reply_dequeued AFTER DELETE ON waiting BEGIN
          UPDATE discovery_receipts SET cancelled=unixepoch() WHERE message=OLD.id AND turn IS NULL;
          DELETE FROM reply_files WHERE message=OLD.id;
        END;
        CREATE TRIGGER release_reply_file AFTER DELETE ON assets BEGIN
          DELETE FROM reply_files WHERE asset=OLD.id;
        END;
        CREATE TRIGGER forget_dialog AFTER DELETE ON discoveries BEGIN
          DELETE FROM discovery_dialog WHERE room=OLD.room;
        END;
        CREATE TRIGGER forget_replies AFTER DELETE ON rooms BEGIN
          DELETE FROM discovery_receipts WHERE room=OLD.id;
        END;",
    )?;
    Ok(())
}

pub fn receipt(db: &Connection, device: &str, key: &str) -> Result<Option<i64>> {
    Ok(db
        .query_row(
            "SELECT room FROM discovery_receipts WHERE device=?1 AND request=?2
        UNION ALL SELECT room FROM actions WHERE key=?2 LIMIT 1",
            params![device, key],
            |r| r.get(0),
        )
        .optional()?)
}

pub fn owner(db: &Connection, message: i64, project: i64) -> Result<String> {
    let row = db
        .query_row(
            "SELECT q.device,q.project,d.revoked FROM discovery_receipts q
        LEFT JOIN devices d ON d.id=q.device WHERE q.message=?",
            [message],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, Option<bool>>(2)?,
                ))
            },
        )
        .optional()?;
    match row {
        Some((device, pinned, Some(false))) if pinned == project => Ok(device),
        None => Ok(String::new()),
        _ => bail!("reply access changed"),
    }
}

impl Session {
    /// Check receipt identity before resolving any device that might now be offline.
    pub(crate) fn reply_signature(&mut self, v: &Value) -> Result<Option<String>> {
        let key = v["key"].as_str().filter(|k| !k.is_empty()).context("key")?;
        let sig = base64::Engine::encode(
            &base64::engine::general_purpose::URL_SAFE_NO_PAD,
            Sha256::digest(
                json!([
                    v["op"],
                    v["id"],
                    v["text"],
                    v["executor"],
                    v["automatic"],
                    v["generation"]
                ])
                .to_string(),
            ),
        );
        if let Some((room, original, status))=self.db.db.query_row(
            "SELECT q.room,q.signature,CASE WHEN cancelled IS NOT NULL THEN 'cancelled'
             WHEN q.turn IS NULL THEN 'queued' ELSE coalesce(t.state,'interrupted') END
             FROM discovery_receipts q LEFT JOIN turns t ON t.seq=q.turn WHERE device=? AND request=?",
            params![self.db.device,key],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?))).optional()? {
            ensure!(original==sig,"reply conflict");
            self.notify(json!({"event":"accepted","key":key,"destination":room,"status":status,"replay":true}))?;
            self.history(true)?;
            return Ok(None);
        }
        Ok(Some(sig))
    }

    pub(crate) fn receive_reply(
        &mut self,
        v: &Value,
        signature: &str,
        target: Option<execution::remote::Target>,
    ) -> Result<()> {
        let room = self.db.active;
        let device = &self.db.device;
        let key = v["key"].as_str().context("key")?;
        let tx = self
            .db
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let first: bool = tx.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM waiting WHERE room=?)",
            [room],
            |r| r.get(0),
        )?;
        tx.execute(
            "INSERT INTO waiting(room,body) VALUES(?,?)",
            params![room, v["text"].as_str()],
        )?;
        let message = tx.last_insert_rowid();
        let plain =
            matches!(&target, None | Some(execution::remote::Target::Auto(_))) && v["op"] == "send";
        if let Some(t) = target {
            t.queue(&tx, message)?;
        }
        tx.execute(
            "INSERT INTO waiting_trace(message,tag) VALUES(?,?)",
            params![message, diagnostics::trace_id(key)],
        )?;
        tx.execute(
            "INSERT INTO discovery_receipts(device,request,signature,room,project,message)
          VALUES(?,?,?,?,?,?)",
            params![device, key, signature, room, self.db.project, message],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO discovery_dialog(room) SELECT room FROM discoveries WHERE room=?",
            [room],
        )?;
        tx.execute(
            "INSERT INTO reply_files SELECT id,? FROM assets a
          WHERE room=? AND project=? AND turn IS NULL AND kind!='loading'
          AND NOT EXISTS(SELECT 1 FROM drafts_owner WHERE asset=a.id AND device!=?)
          AND NOT EXISTS(SELECT 1 FROM reply_files WHERE asset=a.id)",
            params![message, room, self.db.project, device],
        )?;
        tx.execute(
            "UPDATE news_state SET opened=coalesce(opened,unixepoch()) WHERE room=?",
            [room],
        )?;
        tx.execute(
            "UPDATE reading SET offset=-1,anchor='',ratio=0 WHERE room=?",
            [room],
        )?;
        let local = plain
            && crate::work::speech::reply(
                &tx,
                room,
                device,
                key,
                v["text"].as_str().context("text")?,
                message,
            )?;
        tx.commit()?;
        if v["op"] == "queue" {
            diagnostics::record("queued", Some(key), None, None, None);
        }
        self.emit(
            self.current,
            json!({"event":"accepted","key":key,"destination":room,"status":if local{"complete"}else{"queued"}}),
        );
        if first && !local {
            if let Some(job) = self
                .jobs
                .values()
                .find(|g| g.room == room && g.stop.is_none())
            {
                self.chain.insert(job.seq);
            } else if !self.reserved(room) && !self.model_closed {
                self.advance.push(room);
            }
        }
        self.history(true)?;
        self.updated.push(room);
        Ok(())
    }
}
