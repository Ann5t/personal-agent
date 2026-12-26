//! Scope changes are transactions. Old references, device snapshots and idempotency
//! keys must never end up referring to a different conversation.
use crate::store::Store;
use anyhow::{Result, ensure};
use rusqlite::{Connection, TransactionBehavior};

pub fn schema(db: &Connection) -> Result<()> {
    db.execute_batch(
        "
      CREATE TABLE chat_ids(kind TEXT PRIMARY KEY, high INTEGER NOT NULL);
      INSERT INTO chat_ids VALUES('room',0),('turn',0);
      CREATE TRIGGER bump_chat AFTER INSERT ON rooms BEGIN
        UPDATE chat_ids SET high=max(high,new.id) WHERE kind='room';
      END;
      CREATE TRIGGER bump_turn AFTER INSERT ON turns BEGIN
        UPDATE chat_ids SET high=max(high,new.seq) WHERE kind='turn';
      END;
      CREATE TABLE held_notes(asset INTEGER NOT NULL,idx INTEGER NOT NULL,
          body TEXT NOT NULL,PRIMARY KEY(asset,idx));
      CREATE TRIGGER drop_held_notes AFTER DELETE ON assets BEGIN
        DELETE FROM held_notes WHERE asset=old.id;
      END;
      CREATE TABLE forgotten_discoveries(fingerprint TEXT PRIMARY KEY);
      CREATE TRIGGER remember_withdrawal BEFORE DELETE ON rooms BEGIN
        INSERT OR IGNORE INTO forgotten_discoveries
          SELECT fingerprint FROM discoveries WHERE room=old.id AND fingerprint IS NOT NULL;
      END;",
    )?;
    Ok(())
}

enum Evidence {
    Room(i64),
    Material(i64),
    RemainingTrash,
}

// Project notes can cite chat turns and earlier notes. Follow both edges, but never
// interpret a fact number from the *same* input as a link to an earlier alert.
fn dependent_notes(
    tx: &Connection,
    project: i64,
    origin: Evidence,
) -> Result<std::collections::HashSet<(i64, i64)>> {
    let (room, file) = match origin {
        Evidence::Room(id) => (Some(id), None),
        Evidence::Material(id) => (None, Some(id)),
        Evidence::RemainingTrash => (None, None),
    };
    let mut query = tx.prepare(
        "WITH RECURSIVE refs(asset,idx,ref) AS MATERIALIZED (
            SELECT a.id,n.key,ref.value
            FROM assets a JOIN source_tasks s ON s.asset=a.id
            JOIN json_each(s.notes) n
            LEFT JOIN held_notes h ON h.asset=a.id AND h.idx=n.key
            JOIN json_each(coalesce(h.body,n.value),'$.related') ref
            WHERE a.project=?1 AND a.room IS NULL AND s.state='done'
        ), hidden(asset,idx) AS (
            SELECT asset,idx FROM refs WHERE ?3 IS NULL AND ref IN (
                SELECT 'chat:'||t.seq FROM turns t JOIN rooms r ON r.id=t.room
                WHERE r.project=?1 AND (r.id=?2 OR (?2 IS NULL AND r.folder='trash'))
            )
            UNION
            SELECT asset,idx FROM refs WHERE ?3 IS NOT NULL AND asset<>?3 AND
              (ref GLOB (?3||':*') OR ref GLOB ('doc:'||?3||':*'))
            UNION
            SELECT r.asset,r.idx FROM hidden h JOIN refs r ON r.asset<>h.asset
              AND r.ref IN (h.asset||':'||h.idx, 'doc:'||h.asset||':'||h.idx)
        )
        SELECT asset,idx FROM hidden",
    )?;
    Ok(query
        .query_map(rusqlite::params![project, room, file], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?
        .collect::<rusqlite::Result<_>>()?)
}

// Keep stable array offsets for citations. Only recoverable trash retains a
// private copy outside the library and the background reader. Delivery receipts
// stay retired even when the supporting conversations become readable again.
fn withdraw(tx: &Connection, project: i64, origin: Evidence, permanent: bool) -> Result<()> {
    for (asset, idx) in dependent_notes(tx, project, origin)? {
        if permanent {
            tx.execute(
                "DELETE FROM held_notes WHERE asset=? AND idx=?",
                [asset, idx],
            )?;
        } else {
            tx.execute(
                "INSERT OR IGNORE INTO held_notes(asset,idx,body)
                SELECT asset,?2,json_extract(notes,'$['||?2||']') FROM source_tasks WHERE asset=?1",
                [asset, idx],
            )?;
        }
        tx.execute("INSERT OR IGNORE INTO seen_notes VALUES(?,?)", [asset, idx])?;
        tx.execute(
            "UPDATE source_news SET retired=1 WHERE asset=? AND idx=?",
            [asset, idx],
        )?;
        tx.execute("UPDATE source_tasks SET notes=json_set(notes,'$['||?1||']',json_object()) WHERE asset=?2",[idx,asset])?;
    }
    tx.execute(
        "UPDATE news_state SET opened=unixepoch() WHERE opened IS NULL AND room IN
        (SELECT room FROM source_news WHERE retired=1)",
        [],
    )?;
    Ok(())
}

pub fn forget_material(tx: &Connection, project: i64, asset: i64) -> Result<()> {
    if tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM assets
               WHERE id=? AND project=? AND room IS NULL AND kind!='loading')",
        [asset, project],
        |r| r.get::<_, bool>(0),
    )? {
        // Invalidate background reviews that already saw this document.
        tx.execute(
            "UPDATE follows SET revision=revision+1 WHERE project=?",
            [project],
        )?;
        withdraw(tx, project, Evidence::Material(asset), true)?;
    }
    Ok(())
}

pub fn move_folder(tx: &Connection, project: i64, room: i64, folder: &str) -> Result<()> {
    let old: String = tx.query_row(
        "SELECT folder FROM rooms WHERE id=? AND project=?",
        [room, project],
        |r| r.get(0),
    )?;
    if old == folder {
        return Ok(());
    }
    tx.execute(
        "UPDATE rooms SET folder=?1 WHERE id=?2 AND project=?3",
        rusqlite::params![folder, room, project],
    )?;
    if folder == "trash" {
        return withdraw(tx, project, Evidence::Room(room), false);
    }
    if old != "trash" {
        return Ok(());
    }
    let held = tx
        .prepare(
            "SELECT h.asset,h.idx,h.body FROM held_notes h JOIN assets a ON a.id=h.asset
          WHERE a.project=? AND a.room IS NULL",
        )?
        .query_map([project], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if held.is_empty() {
        return Ok(());
    }
    let hidden = dependent_notes(tx, project, Evidence::RemainingTrash)?;
    for (asset, idx, body) in held {
        if hidden.contains(&(asset, idx)) {
            continue;
        }
        tx.execute(
            "UPDATE source_tasks SET notes=json_set(notes,'$['||?1||']',json(?2))
            WHERE asset=?3 AND state='done' AND json_extract(notes,'$['||?1||']')='{}'",
            rusqlite::params![idx, body, asset],
        )?;
        tx.execute(
            "DELETE FROM held_notes WHERE asset=? AND idx=?",
            [asset, idx],
        )?;
    }
    Ok(())
}

fn idle(db: &Connection, id: i64) -> Result<()> {
    ensure!(
        id > 0
            && !db.query_row(
                "SELECT EXISTS(SELECT 1 FROM turns WHERE room=?1 AND state='running')
          OR EXISTS(SELECT 1 FROM waiting WHERE room=?1)
          OR EXISTS(SELECT 1 FROM assets a LEFT JOIN conversions c ON a.id=c.pdf
                     WHERE a.room=?1 AND (a.kind='indexing' OR c.running))",
                [id],
                |r| r.get::<_, bool>(0)
            )?,
        "room busy"
    );
    Ok(())
}

impl Store {
    // A conversation brings its own files. A shared file stays with the source project.
    pub fn relocate(&mut self, room: i64, from: i64, target: &str) -> Result<i64> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        idle(&tx, room)?;
        ensure!(crate::projects::active(&tx, from)?, "project inactive");
        ensure!(tx.query_row("SELECT EXISTS(SELECT 1 FROM rooms r WHERE r.id=? AND r.project=? AND r.folder='inbox'
            AND NOT EXISTS(SELECT 1 FROM discoveries d WHERE d.room=r.id AND d.room NOT IN (SELECT room FROM discovery_dialog)))",
            [room,from],|r|r.get::<_,bool>(0))?,"scope changed");
        let to = if let Some(name) = target.strip_prefix("new:") {
            crate::projects::create(&tx, name)?
        } else {
            let p = target.parse::<i64>()?;
            ensure!(crate::projects::active(&tx, p)?, "missing project");
            p
        };
        ensure!(from != to, "already there");
        withdraw(&tx, from, Evidence::Room(room), true)?;
        tx.execute(
            "DELETE FROM prior_reads WHERE turn IN (SELECT seq FROM turns WHERE room=?)",
            [room],
        )?;
        tx.execute(
            "DELETE FROM material_spans WHERE turn IN (SELECT seq FROM turns WHERE room=?1)
            AND asset NOT IN (SELECT id FROM assets WHERE room=?1)",
            [room],
        )?;
        tx.execute("UPDATE assets SET project=? WHERE room=?", [to, room])?;
        tx.execute("DELETE FROM nav_order WHERE item=?", [room])?;
        tx.execute("UPDATE rooms SET project=? WHERE id=?", [to, room])?;
        tx.execute("UPDATE focus SET id=?,project=?", [room, to])?;
        tx.commit()?;
        self.active = room;
        self.project = to;
        Ok(to)
    }

    // A single explicit confirmation applies to this version of this trashed
    // conversation. Stale dialogs, open rooms and archived conversations are rejected.
    pub fn purge(&mut self, id: i64, last: i64) -> Result<()> {
        self.purge_selection(id, last, None)
    }
    pub fn purge_selection(
        &mut self,
        id: i64,
        last: i64,
        discard: Option<(i64, i64)>,
    ) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        idle(&tx, id)?;
        ensure!(
            crate::projects::active(&tx, self.project)?,
            "project inactive"
        );
        ensure!(
            last > 0
                && self.active == id
                && tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM rooms
            WHERE id=? AND project=? AND folder='trash' AND last_seq=?)",
                    [id, self.project, last],
                    |r| r.get::<_, bool>(0)
                )?,
            "stale confirmation"
        );
        crate::documents::retention::room(&tx, id, discard)?;
        withdraw(&tx, self.project, Evidence::Room(id), true)?;
        let conversions = tx
            .prepare("SELECT pdf FROM conversions JOIN assets a ON a.id=pdf WHERE a.room=?")?
            .query_map([id], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        tx.execute(
            "DELETE FROM parts WHERE asset IN (SELECT id FROM assets WHERE room=?)",
            [id],
        )?;
        tx.execute(
            "DELETE FROM passages WHERE asset IN (SELECT id FROM assets WHERE room=?)",
            [id],
        )?;
        tx.execute("DELETE FROM assets WHERE room=?", [id])?;
        tx.execute("DELETE FROM turns WHERE room=?", [id])?;
        tx.execute("DELETE FROM reading WHERE room=?", [id])?;
        tx.execute("DELETE FROM seen WHERE room=?", [id])?;
        tx.execute("DELETE FROM nav_order WHERE item=?", [id])?;
        // Keep only the opaque request token, so a lost acknowledgement cannot cause another send.
        tx.execute("UPDATE actions SET room=0 WHERE room=?", [id])?;
        tx.execute("DELETE FROM rooms WHERE id=?", [id])?;
        tx.execute("UPDATE focus SET id=0 WHERE id=?", [id])?;
        tx.commit()?;
        self.active = 0;
        self.remove_conversions(conversions);
        Ok(())
    }
    pub(super) fn remove_conversions(&self, conversions: Vec<i64>) {
        if let Some(root) = self
            .db
            .path()
            .and_then(|p| std::path::Path::new(p).parent())
        {
            for asset in conversions {
                if asset > 0 {
                    let _ = std::fs::remove_dir_all(root.join("mineru").join(asset.to_string()));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;
    use serde_json::json;

    #[test]
    fn deleting_a_document_during_trash_does_not_restore_its_claims() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut s = Store::open(dir.path())?;
        s.project_select(-1, "换乘")?;
        crate::discovery::authorize(&s.db, s.project, true)?;
        let turn = s.begin("trip", "要坐公交")?;
        s.finish(turn, "好的", "complete")?;
        let room = s.active;
        let add = |name, notes: serde_json::Value| -> Result<i64> {
            let id = s.upload(name, true)?;
            s.append(id, name.as_bytes())?;
            s.finish_upload(id, name.len() as i64)?;
            crate::ingest::build(&s.db, id)?;
            s.db.execute(
                "INSERT OR REPLACE INTO source_tasks VALUES(?,'document','done',?)",
                params![id, notes.to_string()],
            )?;
            Ok(id)
        };
        let source = add("路线.txt", json!([{"text":"经停南门"}]))?;
        let other = add(
            "时刻.txt",
            json!([
                {"text":"南门乘车","attention":true,"related":[format!("chat:{turn}"),format!("doc:{source}:0")]},
                {"text":"地铁照常运行"}
            ]),
        )?;
        s.manage("move", room, "trash")?;
        let revision = || {
            s.db.query_row(
                "SELECT revision FROM follows WHERE project=?",
                [s.project],
                |r| r.get::<_, i64>(0),
            )
        };
        let before = revision()?;
        s.discard(source)?;
        assert!(
            s.db.query_row(
                "SELECT revision FROM follows WHERE project=?",
                [s.project],
                |r| r.get::<_, i64>(0)
            )? > before
        );
        s.manage("move", room, "inbox")?;
        let notes: String = s.db.query_row(
            "SELECT notes FROM source_tasks WHERE asset=?",
            [other],
            |r| r.get(0),
        )?;
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&notes)?,
            json!([{}, {"text":"地铁照常运行"}])
        );
        assert_eq!(
            s.db.query_row("SELECT count(*) FROM held_notes", [], |r| r
                .get::<_, i64>(0))?,
            0
        );
        Ok(())
    }

    #[test]
    fn trash_hides_dependent_notes_until_all_sources_return() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut s = Store::open(dir.path())?;
        s.project_select(-1, "行程")?;
        let project = s.project;
        let mut chat = |prompt| -> Result<_> {
            s.manage("open", 0, "")?;
            let turn = s.begin(&uuid::Uuid::new_v4().to_string(), prompt)?;
            s.finish(turn, "好的", "complete")?;
            Ok((s.active, turn))
        };
        let (one, a) = chat("我在东门")?;
        let (two, b) = chat("我九点才有空")?;
        let upload = |name, notes: serde_json::Value| -> Result<i64> {
            let id = s.upload(name, true)?;
            s.append(id, "改期".as_bytes())?;
            s.finish_upload(id, 6)?;
            crate::ingest::build(&s.db, id)?;
            s.db.execute(
                "INSERT OR REPLACE INTO source_tasks VALUES(?,'document','done',?)",
                params![id, notes.to_string()],
            )?;
            Ok(id)
        };
        let base = upload(
            "通知.txt",
            json!([
                {"text":"东门集合","line":1,"quote":"改期","attention":true,
                  "related":[format!("chat:{a}")]},
                {"text":"保留的原文","line":1,"quote":"改期"}
            ]),
        )?;
        let next = upload(
            "补充.txt",
            json!([
                {"text":"从东门九点出发","line":1,"quote":"改期","attention":true,
                  "related":[format!("{base}:0"),format!("chat:{b}")]}
            ]),
        )?;
        crate::discovery::authorize(&s.db, project, true)?;
        crate::discovery::notes::collect(&s.db)?;
        let visible = |s: &Store| -> Result<String> { Ok(s.library()?["files"].to_string()) };
        let live = |s: &Store| -> Result<i64> {
            Ok(s.db.query_row(
                "SELECT count(*) FROM source_news WHERE retired=0",
                [],
                |r| r.get(0),
            )?)
        };
        assert_eq!(live(&s)?, 2);
        s.manage("move", one, "archive")?;
        assert!(visible(&s)?.contains("东门集合"));
        s.manage("move", one, "trash")?;
        assert!(!visible(&s)?.contains("东门"));
        assert!(visible(&s)?.contains("保留的原文"));
        assert_eq!(live(&s)?, 0);
        s.manage("move", two, "trash")?;
        drop(s);
        let mut s = Store::open(dir.path())?;
        s.project_select(project, "")?;
        s.manage("move", one, "archive")?;
        assert!(visible(&s)?.contains("东门集合"));
        assert!(!visible(&s)?.contains("九点出发"));
        s.manage("move", two, "inbox")?;
        assert!(visible(&s)?.contains("九点出发"));
        crate::discovery::notes::collect(&s.db)?;
        assert_eq!(live(&s)?, 0, "恢复旧证据不能重发消息");
        s.manage("move", two, "trash")?;
        s.manage("move", one, "trash")?;
        s.navigate(one)?;
        s.purge(one, a)?;
        s.manage("move", two, "inbox")?;
        assert!(!visible(&s)?.contains("东门"));
        assert!(visible(&s)?.contains("保留的原文"));
        assert!(
            s.db.query_row(
                "SELECT notes FROM source_tasks WHERE asset=?",
                [next],
                |r| r.get::<_, String>(0)
            )? == "[{}]"
        );
        Ok(())
    }

    #[test]
    fn disconnected_upload_does_not_block_purge_or_accept_late_bytes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut s = Store::open(dir.path())?;
        s.device = "alpha".into();
        let last = s.begin("first", "附件")?;
        let room = s.active;
        s.finish(last, "ok", "complete")?;
        let (asset, _) = s.resume("partial", false, &crate::store::sha256_text("ab"))?;
        s.append_upload(asset, b"a")?;
        drop(s);
        let mut s = Store::open(dir.path())?;
        s.device = "beta".into();
        s.manage("move", room, "trash")?;
        s.navigate(room)?;
        assert!(s.purge(room, last + 1).is_err());
        let stored = |s: &Store| {
            s.db.query_row("SELECT count(*) FROM parts WHERE asset=?", [asset], |r| {
                r.get::<_, i64>(0)
            })
        };
        assert_eq!(stored(&s)?, 1);
        s.purge(room, last)?;
        s.device = "alpha".into();
        assert!(s.append_upload(asset, b"b").is_err());
        assert!(s.append(asset, b"b").is_err());
        assert_eq!(stored(&s)?, 0);
        Ok(())
    }

    #[test]
    fn move_permissions_purge_and_reopen() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut s = Store::open(dir.path())?;
        s.project_select(-1, "书架")?;
        let old = s.project;
        let add = |shared| -> Result<i64> {
            let id = s.upload("观测.md", shared)?;
            s.append(id, "云".as_bytes())?;
            s.finish_upload(id, 3)?;
            crate::ingest::build(&s.db, id)?;
            Ok(id)
        };
        let shared = add(true)?;
        let local = add(false)?;
        let first = s.begin("cloud", "我在东岸")?;
        let room = s.active;
        assert!(s.relocate(room, old, "new:不应创建").is_err());
        s.finish(first, "有雨", "complete")?;
        let notes = json!([{"attention":true,"text":"地点有变","line":1,"quote":"云","related":[format!("chat:{first}")]},{"text":"其他"}]);
        s.db.execute(
            "INSERT OR REPLACE INTO source_tasks VALUES(?,'document','done',?)",
            params![shared, notes.to_string()],
        )?;
        s.db.execute("INSERT INTO bindings VALUES(?,'cloud')", [room])?;
        s.db.execute(
            "INSERT INTO material_spans(turn,asset,first,last) VALUES(?,?,1,1)",
            [first, shared],
        )?;
        s.db.execute(
            "INSERT INTO material_spans(turn,asset,first,last) VALUES(?,?,1,1)",
            [first, local],
        )?;
        let new = s.relocate(room, old, "new:天气")?;
        assert_eq!(
            s.db.query_row("SELECT count(*) FROM projects", [], |r| r.get::<_, i64>(0))?,
            2
        );
        assert_eq!(
            s.db.query_row("SELECT project FROM assets WHERE id=?", [local], |r| r
                .get::<_, i64>(0))?,
            new
        );
        assert_eq!(
            s.db.query_row("SELECT project FROM assets WHERE id=?", [shared], |r| r
                .get::<_, i64>(0))?,
            old
        );
        assert_eq!(
            s.db.query_row(
                "SELECT notes FROM source_tasks WHERE asset=?",
                [shared],
                |r| r.get::<_, String>(0)
            )?,
            r#"[{},{"text":"其他"}]"#
        );
        assert_eq!(
            s.db.query_row("SELECT count(*) FROM bindings", [], |r| r.get::<_, i64>(0))?,
            0
        );
        assert_eq!(
            s.db.query_row("SELECT asset FROM material_spans", [], |r| r
                .get::<_, i64>(0))?,
            local
        );
        assert!(s.relocate(room, old, "0").is_err());
        assert!(s.purge(room, first).is_err());
        s.manage("move", room, "trash")?;
        s.navigate(room)?;
        assert!(s.purge(room, first + 1).is_err());
        s.purge(room, first)?;
        assert_eq!(
            s.db.query_row("SELECT count(*) FROM turns", [], |r| r.get::<_, i64>(0))?,
            0
        );
        assert_eq!(
            s.db.query_row("SELECT count(*) FROM parts WHERE asset=?", [local], |r| r
                .get::<_, i64>(
                0
            ))?,
            0
        );
        assert_eq!(
            s.db.query_row("SELECT count(*) FROM assets", [], |r| r.get::<_, i64>(0))?,
            1
        );
        drop(s);
        let mut next = Store::open(dir.path())?;
        let seq = next.begin("cloud2", "新任务")?;
        assert!(next.active > room && seq > first && next.navigate(room).is_err());
        Ok(())
    }
}
