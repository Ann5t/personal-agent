//! Project state is separate from the folder of each conversation. Preserve
//! those folders on restore. Membership never transfers ownership of a chat.
use crate::{Session, Store};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, TransactionBehavior, params};
use serde_json::{Value, json};

pub fn schema(db: &Connection) -> Result<()> {
    db.execute_batch("
      INSERT INTO chat_ids VALUES('project',0);
      CREATE TABLE project_state(
        project INTEGER PRIMARY KEY,folder TEXT NOT NULL DEFAULT 'inbox', revision INTEGER NOT NULL DEFAULT 1);

      CREATE TABLE project_folders(
        room INTEGER PRIMARY KEY,project INTEGER NOT NULL,folder TEXT NOT NULL);
      CREATE TRIGGER new_project AFTER INSERT ON projects BEGIN
        UPDATE chat_ids SET high=max(high,NEW.id) WHERE kind='project';
        INSERT INTO project_state(project) VALUES(NEW.id);
      END;
      CREATE TRIGGER project_renamed AFTER UPDATE OF name ON projects BEGIN
        UPDATE project_state SET revision=revision+1 WHERE project=NEW.id;
      END;
      CREATE TRIGGER forget_project_folder AFTER DELETE ON rooms BEGIN
        DELETE FROM project_folders WHERE room=OLD.id;
      END;")?;
    Ok(())
}

pub fn active(db: &Connection, project: i64) -> Result<bool> {
    Ok(project == 0
        || db.query_row(
            "SELECT EXISTS(SELECT 1 FROM project_state WHERE project=? AND folder='inbox')",
            [project],
            |r| r.get(0),
        )?)
}

fn name_key(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn check_name(db: &Connection, except: i64, name: &str) -> Result<()> {
    let key = name_key(name);
    ensure!(!key.is_empty(), "empty project");
    ensure!(available(db, except, &key)?, "duplicate project");
    Ok(())
}
fn available(db: &Connection, except: i64, key: &str) -> Result<bool> {
    let mut q = db.prepare("SELECT name FROM projects WHERE id<>?")?;
    let mut rows = q.query([except])?;
    while let Some(r) = rows.next()? {
        if name_key(&r.get::<_, String>(0)?) == key {
            return Ok(false);
        }
    }
    Ok(true)
}
pub(crate) fn name_available(db: &Connection, name: &str) -> Result<bool> {
    available(db, 0, &name_key(name))
}

pub fn create(db: &Connection, name: &str) -> Result<i64> {
    check_name(db, 0, name)?;
    Ok(db.query_row("INSERT INTO projects(id,name) VALUES((SELECT high+1 FROM chat_ids WHERE kind='project'),?) RETURNING id",
        [name.trim()],|r|r.get(0))?)
}

fn ensure_quiet(db: &Connection, id: i64) -> Result<()> {
    ensure!(!db.query_row(
        "WITH members AS (SELECT id FROM rooms WHERE project=?1
                       UNION SELECT room FROM discoveries WHERE project=?1)
        SELECT EXISTS(SELECT 1 FROM turns WHERE state='running' AND room IN members)
            OR EXISTS(SELECT 1 FROM waiting WHERE room IN members)
            OR EXISTS(SELECT 1 FROM assets a LEFT JOIN conversions c ON c.pdf=a.id
                      LEFT JOIN source_tasks t ON t.asset=a.id
                      WHERE a.project=?1 AND (a.kind='indexing' OR c.running=1 OR t.state='extract'))",
        [id],|r|r.get::<_,bool>(0))?, "project busy");
    Ok(())
}

impl Store {
    pub fn rename_project(&self, id: i64, name: &str) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        ensure!(
            id > 0 && id == self.project && active(&tx, id)?,
            "invalid project"
        );
        check_name(&tx, id, name)?;
        ensure!(
            tx.execute(
                "UPDATE projects SET name=? WHERE id=?",
                params![name.trim(), id]
            )? == 1,
            "invalid project"
        );
        tx.commit()?;
        Ok(())
    }

    pub fn projects(&self) -> Result<Vec<Value>> {
        let mut q = self.db.prepare(
            "SELECT p.id,p.name,s.folder,s.revision,
            (SELECT count(*) FROM rooms WHERE project=p.id),
            (SELECT count(*) FROM assets WHERE project=p.id AND (room IS NULL OR room=0))
            FROM projects p JOIN project_state s ON s.project=p.id
            LEFT JOIN nav_order n ON n.item=-p.id ORDER BY n.position,p.id",
        )?;
        Ok(q.query_map([], |r| {
            Ok(
                json!({"id":r.get::<_,i64>(0)?,"title":r.get::<_,String>(1)?,
            "folder":r.get::<_,String>(2)?,"revision":r.get::<_,i64>(3)?,
            "chats":r.get::<_,i64>(4)?,"materials":r.get::<_,i64>(5)?}),
            )
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub(crate) fn change_project(
        &mut self,
        id: i64,
        target: &str,
        revision: i64,
    ) -> Result<Vec<i64>> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let old: String = tx.query_row(
            "SELECT folder FROM project_state WHERE project=? AND revision=?",
            [id, revision],
            |r| r.get(0),
        )?;
        ensure!(
            id > 0
                && matches!(
                    (old.as_str(), target),
                    ("inbox", "archive" | "trash")
                        | ("archive", "inbox" | "trash")
                        | ("trash", "inbox" | "purge")
                ),
            "stale project"
        );
        ensure_quiet(&tx, id)?;
        let affected=tx.prepare("SELECT id FROM rooms WHERE project=?1 UNION SELECT room FROM discoveries WHERE project=?1")?
            .query_map([id],|r|r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        let mut clean = Vec::new();
        if target == "purge" {
            clean = purge(&tx, id)?;
        } else {
            if target == "inbox" {
                restore_folders(&tx, id)?;
            } else {
                // No background grants survive putting a project away.
                crate::discovery::set_grant(&tx, id, false)?;
                tx.execute("INSERT OR IGNORE INTO project_folders(room,project,folder)
                    SELECT id,?1,folder FROM rooms WHERE project=?1 OR id IN (
                     SELECT d.room FROM discoveries d WHERE d.project=?1 AND d.room NOT IN (SELECT room FROM discovery_dialog))",[id])?;
                tx.execute(
                    "UPDATE rooms SET folder=?1 WHERE id IN
                    (SELECT room FROM project_folders WHERE project=?2)
                    AND folder<>?1 AND (folder!='trash' OR ?1='trash')",
                    params![target, id],
                )?;
            }
            tx.execute(
                "UPDATE project_state SET folder=?,revision=revision+1 WHERE project=?",
                params![target, id],
            )?;
        }
        tx.execute(
            "UPDATE focus SET id=0,project=0 WHERE project=? OR id IN
            (SELECT room FROM project_folders WHERE project=?)",
            [id, id],
        )?;
        tx.commit()?;
        if self.project == id || affected.contains(&self.active) {
            self.active = 0;
            self.project = 0;
        }
        self.remove_conversions(clean);
        Ok(affected)
    }
}

fn restore_folders(tx: &Connection, id: i64) -> Result<()> {
    tx.execute(
        "UPDATE rooms SET folder=(SELECT folder FROM project_folders WHERE room=rooms.id)
       WHERE id IN (SELECT room FROM project_folders WHERE project=?)",
        [id],
    )?;
    tx.execute("DELETE FROM project_folders WHERE project=?", [id])?;
    Ok(())
}

fn purge(tx: &Connection, id: i64) -> Result<Vec<i64>> {
    // Keep independent conversations, even those originally created here.
    // Detach references to shared material and invalidate remote context.
    crate::documents::retention::project(tx, id)?;
    restore_folders(tx, id)?;
    tx.execute(
        "DELETE FROM prior_reads WHERE turn IN
        (SELECT t.seq FROM turns t JOIN rooms r ON r.id=t.room WHERE r.project=?)",
        [id],
    )?;
    tx.execute(
        "DELETE FROM material_spans WHERE asset IN
        (SELECT id FROM assets WHERE project=? AND room IS NULL)",
        [id],
    )?;
    tx.execute(
        "DELETE FROM nav_order WHERE item IN (SELECT id FROM rooms WHERE project=?) OR item=-?",
        [id, id],
    )?;
    tx.execute(
        "UPDATE assets SET project=0 WHERE room IN (SELECT id FROM rooms WHERE project=?)",
        [id],
    )?;
    tx.execute("UPDATE rooms SET project=0 WHERE project=?", [id])?;
    let clean = tx
        .prepare("SELECT c.pdf FROM conversions c JOIN assets a ON a.id=c.pdf WHERE a.project=?")?
        .query_map([id], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    tx.execute(
        "DELETE FROM parts WHERE asset IN (SELECT id FROM assets WHERE project=?)",
        [id],
    )?;
    tx.execute(
        "DELETE FROM passages WHERE asset IN (SELECT id FROM assets WHERE project=?)",
        [id],
    )?;
    tx.execute("DELETE FROM assets WHERE project=?", [id])?;
    // A finding belongs to its originating project. Later messages belong to
    // the user. Keep those and remove only the initial automatic message.
    let findings=tx.prepare("SELECT d.room,d.initial,r.last_seq FROM discoveries d JOIN rooms r ON r.id=d.room WHERE d.project=?")?
        .query_map([id],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (room, first, last) in findings {
        tx.execute(
            "DELETE FROM turns WHERE seq IN (SELECT seq FROM discovery_results WHERE room=?)",
            [room],
        )?;
        tx.execute("DELETE FROM turns WHERE seq=?", [first])?;
        if first == last {
            ensure!(
                !tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM assets WHERE room=?)",
                    [room],
                    |r| r.get::<_, bool>(0)
                )?,
                "finding draft"
            );
            tx.execute("DELETE FROM reading WHERE room=?", [room])?;
            tx.execute("DELETE FROM seen WHERE room=?", [room])?;
            tx.execute("DELETE FROM nav_order WHERE item=?", [room])?;
            tx.execute("DELETE FROM rooms WHERE id=?", [room])?;
        } else {
            tx.execute(
                "UPDATE rooms SET title=coalesce((SELECT substr(prompt,1,32) FROM turns
                WHERE room=?1 ORDER BY seq LIMIT 1),'独立对话') WHERE id=?1 AND EXISTS(
                  SELECT 1 FROM news_state WHERE room=?1 AND generated_title)",
                [room],
            )?;
            tx.execute("DELETE FROM source_news WHERE room=?", [room])?;
            tx.execute("DELETE FROM news_state WHERE room=?", [room])?;
            tx.execute("DELETE FROM finding_feedback WHERE room=?", [room])?;
            tx.execute("DELETE FROM discoveries WHERE room=?", [room])?;
        }
    }
    tx.execute("DELETE FROM discovery_failures WHERE project=?", [id])?;
    tx.execute("DELETE FROM exploration WHERE project=?", [id])?;
    tx.execute("DELETE FROM follows WHERE project=?", [id])?;
    tx.execute("DELETE FROM project_state WHERE project=?", [id])?;
    tx.execute("DELETE FROM projects WHERE id=?", [id])?;
    Ok(clean)
}

impl Session {
    pub(super) fn project_change(&mut self, id: i64, arg: &str) -> Result<()> {
        let (target, stamp) = arg.split_once(':').context("project revision")?;
        ensure!(
            !self.pending.values().any(|p| p.project == id)
                && !self
                    .views
                    .values()
                    .any(|v| v.project == id && v.upload.is_some()),
            "project busy"
        );
        for pending in self.pending.values().filter(|p| p.room > 0) {
            ensure!(
                !self.db.db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM discoveries WHERE project=? AND room=?)",
                    [id, pending.room],
                    |row| row.get::<_, bool>(0)
                )?,
                "project busy"
            );
        }
        let affected = self.db.change_project(id, target, stamp.parse()?)?;
        let client = self.current;
        self.live.retain(|room, _| !affected.contains(room));
        let mut refresh = vec![];
        for (peer, view) in &mut self.views {
            if view.device.is_empty() {
                continue;
            }
            view.search.cancel();
            let reset = view.project == id || affected.contains(&view.active);
            if reset {
                view.project = 0;
                view.active = 0;
                view.depth = 30;
                view.through = None;
                view.jump = None;
            }
            view.deliver(json!({"event":"project_changed","project":id,"folder":target,"reset":reset,"own":client==*peer}).to_string());
            refresh.push(*peer);
        }
        for peer in refresh {
            self.select(peer);
            self.history(peer == client)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
