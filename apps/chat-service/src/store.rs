use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{fs::File, path::Path};

pub(crate) fn immediate(db: &Connection) -> Result<rusqlite::Transaction<'_>> {
    Ok(rusqlite::Transaction::new_unchecked(
        db,
        rusqlite::TransactionBehavior::Immediate,
    )?)
}

// Release the other connection's lock only when SQLite can wait safely.
// Upgrading a pinned WAL read skips this handler entirely.
#[cfg(test)]
pub(crate) fn competing_writer(db: &mut Connection) -> Result<()> {
    let peer = Connection::open(db.path().unwrap())?;
    peer.execute_batch("BEGIN IMMEDIATE")?;
    db.busy_handler(Some(move |count| {
        count == 0 && peer.execute_batch("ROLLBACK").is_ok()
    }))?;
    Ok(())
}

pub(crate) fn device_ok(db: &Connection, device: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM devices WHERE id=? AND revoked=0)",
        [device],
        |r| r.get(0),
    )?)
}

pub(crate) fn sha256_text(s: &str) -> String {
    sha256_hex(s.as_bytes())
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

// Its name identifies the workspace before SQLite can touch a foreign
// journal. The lock stays in place across crashes and same-build restarts.
const LOCK: &str = concat!("chat-", env!("CARGO_PKG_VERSION"), ".lock");

fn can_initialize(dir: &Path) -> Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        ensure!(
            entry.file_type()?.is_file()
                && (name == LOCK || (name == "chat.sqlite3" && entry.metadata()?.len() == 0)),
            "{FRESH_DIRECTORY}"
        );
    }
    Ok(())
}

pub(crate) fn current_directory(dir: &Path) -> Result<bool> {
    let lock = dir.join(LOCK);
    if lock.try_exists()? {
        ensure!(lock.symlink_metadata()?.is_file(), "{FRESH_DIRECTORY}");
        let path = dir.join("chat.sqlite3");
        if path.try_exists()? {
            let meta = path.symlink_metadata()?;
            ensure!(meta.is_file(), "{FRESH_DIRECTORY}");
            if meta.len() > 0 {
                return Ok(true);
            }
        }
    }
    can_initialize(dir)?;
    Ok(false)
}

struct StoreLock(File);
impl Drop for StoreLock {
    fn drop(&mut self) {
        // Closing our descriptor alone may leave the lock held until a child execs.
        let _ = self.0.unlock();
    }
}

const FRESH_DIRECTORY: &str = concat!(
    "这份数据不属于当前预览版 ",
    env!("CARGO_PKG_VERSION"),
    "，请使用空目录重新开始。"
);

pub(crate) fn require_current(db: &Connection) -> Result<()> {
    let marked: bool = db.query_row(
        "SELECT user_version=5 AND EXISTS(SELECT 1 FROM sqlite_schema
          WHERE type='table' AND name='runtime') FROM pragma_user_version",
        [],
        |r| r.get(0),
    )?;
    ensure!(marked, "{FRESH_DIRECTORY}");
    let review = db
        .query_row(
            "SELECT restore_review IS NOT NULL FROM runtime WHERE id=1 AND service=?",
            [env!("CARGO_PKG_VERSION")],
            |r| r.get::<_, bool>(0),
        )
        .optional()?;
    match review {
        Some(false) => Ok(()),
        Some(true) => {
            anyhow::bail!("同版恢复副本待核对。请在原服务目录用 pa review-restore 查看差异。")
        }
        None => anyhow::bail!("{FRESH_DIRECTORY}"),
    }
}

// Check the release before writing. A crash during creation leaves
// either an empty file or the entire current schema, including its identity.
pub(crate) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(include_str!("store/initialize.sql"))?;
    db.execute(
        "INSERT INTO runtime(id,service,model) VALUES(1,?,?)",
        (env!("CARGO_PKG_VERSION"), crate::MODEL),
    )?;
    crate::mineru::init(db)?;
    crate::media::init(db)?;
    crate::discovery::schema(db)?;
    crate::recall::schema(db)?;
    crate::progress::schema(db)?;
    crate::queue::schema(db)?;
    crate::personal::schema(db)?;
    crate::versions::schema(db)?;
    crate::margin::schema(db)?;
    crate::archive::schema(db)?;
    crate::lifecycle::schema(db)?;
    crate::projects::schema(db)?;
    crate::peers::schema(db)?;
    crate::attention::schema(db)?;
    crate::push::schema(db)?;
    crate::discovery::results::schema(db)?;
    crate::work::schema(db)?;
    crate::execution::schema(db)?;
    db.execute_batch(include_str!("work/probes.sql"))?;
    crate::budget::schema(db)?;
    crate::history_graph::schema(db)?;
    crate::changes::schema(db)?;
    crate::routes::schema(db)?;
    crate::methods::schema(db)?;
    crate::documents::schema(db)?;
    Ok(())
}

pub struct Store {
    pub(crate) db: Connection,
    pub project: i64,
    // Fields drop in declaration order. Release exclusivity after SQLite closes.
    _guard: StoreLock,
    pub active: i64,
    pub device: String,
}
impl Store {
    pub fn open(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir)?;
        current_directory(dir)?;
        let guard = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(dir.join(LOCK))?;
        guard.try_lock()?;
        let guard = StoreLock(guard);
        let mut db = Connection::open(dir.join("chat.sqlite3"))?;
        let empty = db.query_row(
            "SELECT user_version=0 AND NOT EXISTS(SELECT 1 FROM sqlite_schema) FROM pragma_user_version",
            [], |r| r.get::<_,bool>(0))?;
        if empty {
            // A new owner may not adopt orphaned credentials or unrelated files.
            for entry in std::fs::read_dir(dir)? {
                let entry = entry?;
                ensure!(
                    entry.file_type()?.is_file()
                        && matches!(
                            entry.file_name().to_str(),
                            Some(
                                LOCK | "chat.sqlite3"
                                    | "chat.sqlite3-wal"
                                    | "chat.sqlite3-shm"
                                    | "chat.sqlite3-journal"
                            )
                        ),
                    "{FRESH_DIRECTORY}"
                );
            }
        } else {
            require_current(&db)?;
        }
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;")?;
        let tx = db.transaction()?;
        if empty {
            initialize(&tx)?;
        } else {
            tx.execute_batch(include_str!("store/recover.sql"))?;
            crate::archive::recover(&tx)?;
        }
        tx.commit()?;
        let project = db.query_row("SELECT project FROM focus", [], |r| r.get(0))?;
        let active = db.query_row("SELECT id FROM focus", [], |r| r.get(0))?;
        Ok(Self {
            db,
            _guard: guard,
            device: String::new(),
            project,
            active,
        })
    }
    pub fn thread(&self) -> Result<Option<String>> {
        Ok(self
            .db
            .query_row("SELECT remote FROM rooms WHERE id=?1", [self.active], |r| {
                r.get(0)
            })
            .optional()?)
    }
    #[cfg(test)]
    pub fn begin(&mut self, remote: &str, prompt: &str) -> Result<i64> {
        self.begin_queued(remote, prompt, None, None)
    }
    #[cfg(test)]
    pub fn begin_queued(
        &mut self,
        remote: &str,
        prompt: &str,
        queued: Option<i64>,
        target: Option<&crate::execution::remote::Target>,
    ) -> Result<i64> {
        let tx = self.db.unchecked_transaction()?;
        let (room, id) = self.begin_in(&tx, remote, prompt, queued, target)?;
        tx.commit()?;
        self.active = room;
        Ok(id)
    }
    pub fn begin_in(
        &self,
        t: &Connection,
        remote: &str,
        prompt: &str,
        queued: Option<i64>,
        target: Option<&crate::execution::remote::Target>,
    ) -> Result<(i64, i64)> {
        ensure!(
            !t.is_autocommit() && !prompt.trim().is_empty(),
            "empty message or no snapshot"
        );
        let room = if self.active == 0 {
            t.execute(
                "INSERT INTO rooms(id,remote,title,project,reader) VALUES((SELECT high+1 FROM chat_ids WHERE kind='room'),?1,substr(trim(?2),1,32),?3,1)",
                params![remote, prompt, self.project],
            )?;
            t.last_insert_rowid()
        } else {
            self.active
        };
        ensure!(
            t.query_row(
                "SELECT remote=?1 AND folder='inbox' FROM rooms WHERE id=?2",
                params![remote, room],
                |r| r.get::<_, bool>(0)
            )?,
            "thread mismatch"
        );
        t.execute(
            "INSERT INTO turns(seq,room,prompt,state) VALUES((SELECT high+1 FROM chat_ids WHERE kind='turn'),?1,?2,'running')",
            params![room, prompt],
        )?;
        let id = t.last_insert_rowid();
        if !self.device.is_empty() {
            t.execute(
                "INSERT INTO turn_senders VALUES(?,?)",
                params![id, self.device],
            )?;
            crate::documents::tracking::bind_date(t, room, id, prompt)?;
        }
        if let Some(target) = target {
            target.attach(t, id)?;
        }
        t.execute(
            "UPDATE rooms SET last_seq=?1 WHERE id=?2",
            params![id, room],
        )?;
        t.execute("UPDATE assets SET room=?1,turn=?2 WHERE project=?3 AND room=?4 AND turn IS NULL AND kind!='loading'
          AND NOT EXISTS(SELECT 1 FROM drafts_owner WHERE asset=assets.id AND device!=?5)
          AND (CASE WHEN ?6 IS NULL THEN NOT EXISTS(SELECT 1 FROM reply_files WHERE asset=assets.id)
               ELSE EXISTS(SELECT 1 FROM reply_files WHERE asset=assets.id AND message=?6) END)",
          params![room,id,self.project,self.active,self.device,queued])?;
        if let Some(message) = queued {
            t.execute(
                "UPDATE discovery_receipts SET turn=? WHERE message=?",
                params![id, message],
            )?;
            ensure!(
                t.execute(
                    "DELETE FROM waiting WHERE id=?1 AND room=?2",
                    params![message, room]
                )? == 1,
                "queue changed"
            );
        }
        t.execute("UPDATE focus SET id=?1", [room])?;
        Ok((room, id))
    }
    pub fn checkpoint(&self, id: i64, text: &str) -> Result<()> {
        ensure!(
            self.db.execute(
                "UPDATE turns SET reply=?1 WHERE seq=?2 AND state='running'",
                params![text, id]
            )? == 1,
            "stale checkpoint"
        );
        Ok(())
    }
    pub fn finish(&self, id: i64, text: &str, status: &str) -> Result<()> {
        ensure!(
            status != "running"
                && self.db.execute(
                    "UPDATE turns SET reply=?1,state=?2 WHERE seq=?3 AND state='running'",
                    params![text, status, id]
                )? == 1,
            "stale completion"
        );
        if status == "complete" {
            crate::documents::tracking::reschedule(&self.db, id)?;
        }
        Ok(())
    }
    pub fn manage(&mut self, op: &str, id: i64, arg: &str) -> Result<()> {
        let mut next = self.active;
        let tx = self.db.transaction()?;
        match op {
            "open" => {
                ensure!(
                    id == 0
                        || tx.query_row(
                            "SELECT EXISTS(SELECT 1 FROM rooms WHERE id=?1 AND project=?2)",
                            [id, self.project],
                            |r| r.get::<_, bool>(0)
                        )?,
                    "unknown room"
                );
                next = id;
            }
            "rename" if !arg.trim().is_empty() => {
                tx.execute(
                    "UPDATE rooms SET title=trim(?1) WHERE id=?2 AND project=?3",
                    params![arg, id, self.project],
                )?;
            }
            "move" if matches!(arg, "inbox" | "archive" | "trash") => {
                ensure!(
                    crate::projects::active(&tx, self.project)?
                        && !tx.query_row(
                            "SELECT EXISTS(SELECT 1 FROM project_folders WHERE room=?)",
                            [id],
                            |r| r.get::<_, bool>(0)
                        )?,
                    "project inactive"
                );
                ensure!(id > 0 && tx.query_row("SELECT EXISTS(SELECT 1 FROM rooms WHERE id=? AND project=?)
                    AND NOT EXISTS(SELECT 1 FROM waiting WHERE room=?) AND NOT EXISTS(SELECT 1 FROM turns WHERE room=? AND state='running')",
                    [id,self.project,id,id],|r|r.get::<_,bool>(0))?,"invalid move");
                crate::lifecycle::move_folder(&tx, self.project, id, arg)?;
                if id == next && arg != "inbox" {
                    next = 0;
                }
            }
            _ => anyhow::bail!("invalid operation"),
        }
        tx.execute("UPDATE focus SET id=?1", [next])?;
        tx.commit()?;
        self.active = next;
        Ok(())
    }
    // The sidebar can see titles across projects. Material access and model context
    // continue to use the selected project, never this navigation index.
    pub fn index(&self) -> Result<Vec<Value>> {
        let mut stmt = self.db.prepare(
            "SELECT id,CASE WHEN title LIKE '助手 · %' AND EXISTS(SELECT 1 FROM source_news
                WHERE room=rooms.id AND retired=1) THEN '助手 · 原提醒已失效' ELSE title END,
             folder,last_seq,project,(SELECT t.reply FROM discoveries d
                JOIN turns t ON t.seq=d.initial WHERE d.room=rooms.id
                  AND NOT EXISTS(SELECT 1 FROM source_news WHERE room=d.room AND retired=1)),
             EXISTS(SELECT 1 FROM discovery_dialog d WHERE d.room=rooms.id),
             EXISTS(SELECT 1 FROM news_state n WHERE n.room=rooms.id AND n.opened IS NOT NULL),
             (SELECT COALESCE(p.name,'独立对话') FROM discoveries d LEFT JOIN projects p ON p.id=d.project WHERE d.room=rooms.id),
             (SELECT strftime('%m-%d',n.created,'unixepoch','localtime') FROM news_state n WHERE n.room=rooms.id AND n.created>0),
             (SELECT d.initial FROM discoveries d WHERE d.room=rooms.id),
             EXISTS(SELECT 1 FROM source_news n WHERE n.room=rooms.id AND n.retired=1),
             (SELECT d.project FROM discoveries d WHERE d.room=rooms.id),
             (SELECT v.value FROM finding_feedback v WHERE v.room=rooms.id),
             (SELECT v.revision FROM finding_feedback v WHERE v.room=rooms.id),
             saved.stamp,saved.caption
             FROM rooms LEFT JOIN (
                SELECT t.room AS entry,d.id||':'||d.version AS stamp,
                  (SELECT e.body FROM document_edits e WHERE e.doc=d.id AND e.part=1
                   ORDER BY e.version DESC LIMIT 1) AS caption
                FROM documents d JOIN turns t ON t.seq=d.source WHERE d.scope='private'
             ) saved ON rooms.folder='trash' AND saved.entry=rooms.id
             ORDER BY (SELECT position FROM nav_order WHERE item=rooms.id),last_seq DESC,id DESC"
        )?;
        Ok(stmt.query_map([], |r| Ok(json!({
            "id":r.get::<_,i64>(0)?, "title":r.get::<_,String>(1)?,
            "folder":r.get::<_,String>(2)?, "seq":r.get::<_,i64>(3)?,
            "project":r.get::<_,i64>(4)?, "assistant":r.get::<_,Option<i64>>(10)?.is_some(), "retired":r.get::<_,bool>(11)?,
            "excerpt":r.get::<_,Option<String>>(5)?, "continued":r.get::<_,bool>(6)?,
            "opened":r.get::<_,bool>(7)?, "origin":r.get::<_,Option<String>>(8)?,
            "date":r.get::<_,Option<String>>(9)?, "initial":r.get::<_,Option<i64>>(10)?,
            "discovery_project":r.get::<_,Option<i64>>(12)?, "feedback":r.get::<_,Option<String>>(13)?,
            "feedback_revision":r.get::<_,Option<i64>>(14)?,
            "private_manuscript":r.get::<_,Option<String>>(15)?,
            "private_title":r.get::<_,Option<String>>(16)?
        })))?.collect::<rusqlite::Result<_>>()?)
    }

    pub fn navigate(&mut self, id: i64) -> Result<()> {
        let project = self
            .db
            .query_row("SELECT project FROM rooms WHERE id=?", [id], |r| r.get(0))?;
        self.db
            .execute("UPDATE focus SET id=?,project=?", [id, project])?;
        self.project = project;
        self.active = id;
        Ok(())
    }

    // Negative keys are projects. A drag changes display order only.
    pub fn reorder(&mut self, key: i64, delta: i64) -> Result<()> {
        let tx = self.db.transaction()?;
        let sql = if key < 0 {
            "SELECT -id FROM projects WHERE ?1<0 AND id IN (SELECT project FROM project_state WHERE folder='inbox') ORDER BY (SELECT position FROM nav_order WHERE item=-projects.id),id"
        } else {
            "SELECT id FROM rooms WHERE folder='inbox'
             AND project=(SELECT project FROM rooms WHERE id=?1)
             AND NOT EXISTS(SELECT 1 FROM discoveries WHERE room=rooms.id AND room NOT IN (SELECT room FROM discovery_dialog))
             ORDER BY (SELECT position FROM nav_order WHERE item=rooms.id),last_seq DESC,id DESC"
        };
        let mut keys = tx
            .prepare(sql)?
            .query_map([key], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let from = keys
            .iter()
            .position(|k| *k == key)
            .ok_or_else(|| anyhow::anyhow!("unknown row"))?;
        let to = (from as i64)
            .saturating_add(delta)
            .clamp(0, keys.len() as i64 - 1) as usize;
        if from != to {
            keys.remove(from);
            keys.insert(to, key);
            let mut put = tx.prepare("INSERT OR REPLACE INTO nav_order VALUES(?,?)")?;
            for (pos, k) in keys.iter().enumerate() {
                put.execute(params![k, pos as i64])?;
            }
        }
        tx.commit()?;
        Ok(())
    }
    pub fn writable(&self) -> Result<bool> {
        if !crate::projects::active(&self.db, self.project)? {
            return Ok(false);
        }
        Ok(self.active == 0
            || self.db.query_row(
                "SELECT folder='inbox' FROM rooms WHERE id=?1",
                [self.active],
                |r| r.get(0),
            )?)
    }
    #[cfg(test)]
    pub fn recent(&self, limit: i64) -> Result<Vec<Value>> {
        self.read_window(limit, 0)
    }

    // End a reading window after the requested number of *turns in this room*.
    // Zero follows the tail. Never use a global sequence number as a row count.
    pub fn window_after(&self, at: i64, count: i64) -> Result<i64> {
        use rusqlite::OptionalExtension;
        let edge = self
            .db
            .query_row(
                "SELECT seq FROM turns WHERE room=? AND seq>? ORDER BY seq LIMIT 1 OFFSET ?",
                params![self.active, at, count - 1],
                |r| r.get::<_, i64>(0),
            )
            .optional()?;
        if let Some(edge) = edge
            && self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM turns WHERE room=? AND seq>?)",
                params![self.active, edge],
                |r| r.get::<_, bool>(0),
            )?
        {
            Ok(edge)
        } else {
            Ok(0)
        }
    }

    pub fn read_window(&self, limit: i64, through: i64) -> Result<Vec<Value>> {
        let mut s = self.db.prepare(
            "SELECT prompt,CASE WHEN seq=(SELECT d.initial FROM discoveries d JOIN source_news n
                  ON d.room=n.room WHERE d.room=?1 AND n.retired=1)
                  THEN '这条提醒已更新或来源已移除。请到助手查看最新消息。' ELSE reply END,
             state,seq,EXISTS(SELECT 1 FROM visible_prior_reads p WHERE p.turn=turns.seq AND p.room=?1),
             (SELECT tag FROM turn_trace WHERE turn=turns.seq)
             FROM turns WHERE room=?1 AND seq<=?3 ORDER BY seq DESC LIMIT ?2",
        )?;
        let mut out=s.query_map([self.active,limit,if through>0{through}else{i64::MAX}],|r|Ok(json!({"prompt":r.get::<_,String>(0)?,"reply":r.get::<_,String>(1)?,"state":r.get::<_,String>(2)?,"seq":r.get::<_,i64>(3)?,"recalled":r.get::<_,bool>(4)?,"trace":r.get::<_,Option<String>>(5)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
        for row in &mut out {
            if let Some(seq) = row["seq"].as_i64() {
                crate::execution::summary(&self.db, seq, row)?;
                crate::personal::summary(&self.db, seq, row)?;
                if let Some(last) = crate::progress::summary(
                    &self.db,
                    seq,
                    row["state"].as_str().unwrap_or_default(),
                )? {
                    row["progress"] = last;
                }
            }
        }
        out.reverse();
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restored_copy_waits_for_review_before_search_or_dispatch() -> Result<()> {
        let dir = tempfile::tempdir()?;
        drop(Store::open(dir.path())?);
        let path = dir.path().join("chat.sqlite3");
        let db = Connection::open(&path)?;
        db.execute("UPDATE runtime SET restore_review='fixture'", [])?;
        assert!(Store::open(dir.path()).is_err());
        assert!(crate::memory::serve(&path, 0).is_err());
        db.execute("UPDATE runtime SET restore_review=NULL", [])?;
        drop(db);
        drop(Store::open(dir.path())?);
        Ok(())
    }

    #[test]
    fn fresh_store_never_inherits_device_authority() -> Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::write(dir.path().join("trusted-test"), "previous")?;
        assert!(Store::open(dir.path()).is_err());
        assert_eq!(std::fs::read_dir(dir.path())?.count(), 1);
        Ok(())
    }

    #[test]
    fn initial_open_retries_an_empty_file_but_never_claims_a_foreign_journal() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path();
        File::create(path.join("chat.sqlite3"))?;
        assert!(!current_directory(path)?);
        let journal = path.join("chat.sqlite3-wal");
        std::fs::write(&journal, b"older")?;
        assert!(Store::open(path).is_err());
        assert_eq!(std::fs::read(&journal)?, b"older");
        assert!(!path.join(LOCK).exists());
        std::fs::remove_file(journal)?;
        drop(Store::open(path)?);
        assert!(current_directory(path)?);
        Ok(())
    }

    #[test]
    fn foreign_store_is_refused_before_any_write() -> Result<()> {
        for generation in [0, 3, 4, 5, 65535] {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("chat.sqlite3");
            let db = Connection::open(&path)?;
            db.execute_batch(
                "CREATE TABLE conversation(id INTEGER PRIMARY KEY, remote TEXT);
                INSERT INTO conversation VALUES(1,'older');
                CREATE TABLE turns(seq INTEGER PRIMARY KEY,prompt TEXT,reply TEXT,state TEXT);
                INSERT INTO turns VALUES(1,'private','','running');",
            )?;
            db.pragma_update(None, "user_version", generation)?;
            drop(db);
            let original = std::fs::read(&path)?;
            let error = Store::open(dir.path()).err().expect("foreign data");
            assert!(error.to_string().contains("空目录"), "{error}");
            assert!(crate::memory::serve(&path, 0).is_err());
            assert_eq!(original, std::fs::read(path)?);
            assert_eq!(std::fs::read_dir(dir.path())?.count(), 1);
        }
        Ok(())
    }

    #[test]
    fn even_the_same_schema_from_a_different_preview_is_not_reused() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(dir.path())?;
        store.begin("stale", "pending")?;
        store
            .db
            .execute("UPDATE runtime SET service='different-preview'", [])?;
        drop(store);
        assert!(Store::open(dir.path()).is_err());
        let path = dir.path().join("chat.sqlite3");
        assert!(crate::memory::serve(&path, 0).is_err());
        let db = Connection::open(path)?;
        assert_eq!(
            db.query_row("SELECT state FROM turns", [], |r| r.get::<_, String>(0))?,
            "running"
        );
        Ok(())
    }

    #[test]
    fn same_release_reopens_without_rebuilding_history() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut s = Store::open(dir.path())?;
        for i in 1..=35 {
            let seq = s.begin("same", &format!("note{i}"))?;
            s.finish(seq, "text", "complete")?;
        }
        let version: i64 =
            s.db.pragma_query_value(None, "schema_version", |r| r.get(0))?;
        drop(s);
        for _ in 0..2 {
            let s = Store::open(dir.path())?;
            assert_eq!(s.thread()?.as_deref(), Some("same"));
            assert_eq!(s.recent(30)?[0]["prompt"], "note6");
            assert_eq!(s.recent(60)?.len(), 35);
            assert_eq!(s.index()?.len(), 1);
            assert_eq!(
                s.db.pragma_query_value(None, "schema_version", |r| r.get::<_, i64>(0))?,
                version
            );
        }
        Ok(())
    }
    #[test]
    fn navigate_across_projects_preserves_scope() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut s = Store::open(dir.path())?;
        s.project_select(-1, "物理光学")?;
        let project = s.project;
        let seq = s.begin("a", "干涉条纹")?;
        s.finish(seq, "暗纹", "complete")?;
        let room = s.active;
        s.project_select(0, "")?;
        assert_eq!(s.index()?[0]["project"], project);
        assert!(s.manage("open", room, "").is_err());
        let other = s.begin("other", "独立问题")?;
        s.finish(other, "不共享", "complete")?;
        let independent = s.active;
        s.reorder(room, 1)?;
        assert!(s.reorder(9999, -1).is_err());
        assert_eq!((s.project, s.active), (0, independent));
        s.navigate(room)?;
        assert_eq!((s.project, s.active), (project, room));
        assert!(s.navigate(-1).is_err());
        assert_eq!((s.project, s.active), (project, room));
        Ok(())
    }
    #[test]
    fn isolate_and_restore() -> Result<()> {
        let d = tempfile::tempdir()?;
        let mut s = Store::open(d.path())?;
        let a = s.begin("a", "一")?;
        s.finish(a, "正文", "complete")?;
        let first = s.active;
        s.manage("open", 0, "")?;
        s.begin("b", "二")?;
        assert_eq!(s.recent(30)?.len(), 1);
        assert!(
            s.index()?
                .iter()
                .any(|room| room["id"] == first && room["title"] == "一")
        );
        s.manage("rename", first, "历史")?;
        for folder in ["archive", "trash", "inbox"] {
            s.manage("move", first, folder)?;
            s.manage("open", first, "")?;
            assert_eq!(s.writable()?, folder == "inbox");
            assert_eq!(s.recent(30)?[0]["reply"], "正文");
        }
        assert_eq!(s.thread()?.as_deref(), Some("a"));
        Ok(())
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn immediate_reopen_while_a_child_still_has_the_lock_descriptor() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path())?;
        // Model the duplicate that exists between another thread's fork and exec.
        let inherited = store._guard.0.try_clone()?;
        assert!(Store::open(dir.path()).is_err());
        drop(store);
        let reopened = Store::open(dir.path())?;
        drop(inherited);
        assert!(Store::open(dir.path()).is_err());
        drop(reopened);
        Ok(())
    }
    #[test]
    fn exclusive_reopen_does_not_replay_or_accept_stale_finish() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut s = Store::open(dir.path())?;
        assert!(Store::open(dir.path()).is_err());
        let first = s.begin("one", "你好")?;
        s.finish(first, "答复", "complete")?;
        let pending = s.begin("one", "second")?;
        s.checkpoint(pending, "部分")?;
        assert!(s.checkpoint(first, "stale").is_err());
        drop(s);
        let mut s = Store::open(dir.path())?;
        assert_eq!(s.thread()?.as_deref(), Some("one"));
        assert!(s.finish(pending, "late", "complete").is_err());
        assert!(s.begin("wrong", "third").is_err());
        let rows = s.recent(30)?;
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["reply"], "答复");
        assert_eq!(rows[1]["reply"], "部分");
        assert_eq!(rows[1]["state"], "interrupted");
        Ok(())
    }
}
