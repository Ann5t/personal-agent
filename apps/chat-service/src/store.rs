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

struct StoreLock(File);
impl Drop for StoreLock {
    fn drop(&mut self) {
        // Closing our descriptor alone may leave the lock held until a child execs.
        let _ = self.0.unlock();
    }
}

pub(crate) fn require_reviewed(db: &Connection) -> Result<()> {
    ensure!(!db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='restore_review')",
        [], |r|r.get::<_,bool>(0))?,
        "恢复副本待核对。请在原服务目录用 pa review-restore 查看旧数据差异。");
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
        let guard = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(dir.join("chat.lock"))?;
        guard.try_lock()?;
        let guard = StoreLock(guard);
        let mut db = Connection::open(dir.join("chat.sqlite3"))?;
        require_reviewed(&db)?;
        ensure!(
            db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))? <= 4,
            "unsupported newer database"
        );
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;
    CREATE TABLE IF NOT EXISTS nav_order(item INTEGER PRIMARY KEY, position INTEGER NOT NULL);
    CREATE TABLE IF NOT EXISTS conversation(id INTEGER PRIMARY KEY CHECK(id=1),remote TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS turns(seq INTEGER PRIMARY KEY, prompt TEXT NOT NULL, reply TEXT NOT NULL DEFAULT '',state TEXT NOT NULL CHECK(state IN ('running','complete','interrupted','failed')));
    UPDATE turns SET state='interrupted' WHERE state='running';")?;
        if db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))? == 0 {
            let tx = db.transaction()?;
            tx.execute_batch("CREATE TABLE rooms(id INTEGER PRIMARY KEY, remote TEXT UNIQUE NOT NULL,title TEXT NOT NULL, folder TEXT NOT NULL DEFAULT 'inbox', last_seq INTEGER NOT NULL DEFAULT 0);
 ALTER TABLE turns ADD COLUMN room INTEGER NOT NULL DEFAULT 1;")?;
            tx.execute_batch("INSERT INTO rooms(id,remote,title) SELECT id,remote,COALESCE((SELECT substr(prompt,1,32) FROM turns ORDER BY seq LIMIT 1),'历史会话') FROM conversation;
 CREATE INDEX turns_room ON turns(room,seq);
 CREATE TABLE focus(id INTEGER NOT NULL);
 INSERT INTO focus VALUES(COALESCE((SELECT id FROM rooms LIMIT 1),0));
 PRAGMA user_version=1;")?;
            tx.commit()?;
        }
        if db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))? == 1 {
            let tx = db.transaction()?;
            tx.execute_batch("ALTER TABLE rooms ADD COLUMN project INTEGER NOT NULL DEFAULT 0;
 ALTER TABLE focus ADD COLUMN project INTEGER NOT NULL DEFAULT 0;
 CREATE TABLE projects(id INTEGER PRIMARY KEY,name TEXT NOT NULL);
 CREATE TABLE assets(id INTEGER PRIMARY KEY,project INTEGER NOT NULL,room INTEGER,turn INTEGER,name TEXT NOT NULL,bytes INTEGER NOT NULL DEFAULT 0,kind TEXT NOT NULL DEFAULT 'loading',content TEXT NOT NULL DEFAULT '');
 CREATE TABLE parts(asset INTEGER NOT NULL,idx INTEGER PRIMARY KEY,data BLOB NOT NULL);
 CREATE INDEX parts_by_asset ON parts(asset,idx);
 CREATE INDEX assets_by_owner ON assets(project,room,turn);
 PRAGMA user_version=2;")?;
            tx.commit()?;
        }
        // Repair legacy dependency edges before asset cleanup can fire any
        // source-retirement trigger that cascades into turns.
        if db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='stale_personal')
            AND NOT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='context_links')",
            [],
            |r| r.get::<_, bool>(0),
        )? {
            crate::personal::schema(&db)?;
        }
        db.execute_batch("CREATE TABLE IF NOT EXISTS uploads(asset INTEGER PRIMARY KEY, device TEXT NOT NULL, digest TEXT NOT NULL);
        CREATE INDEX IF NOT EXISTS uploads_digest ON uploads(digest,asset);
        -- Preserve existing ids for direct citations. For discovery/search prefer
        -- a readable copy, then the oldest original in this project.
        CREATE VIEW IF NOT EXISTS repeated_material AS
        SELECT asset FROM (
          SELECT u.asset,row_number() OVER (
            PARTITION BY a.project,u.digest ORDER BY (a.kind='text') DESC,a.id
          ) AS position
          FROM uploads u JOIN assets a ON a.id=u.asset
          WHERE a.room IS NULL AND a.kind!='loading'
        ) WHERE position>1;
        CREATE TRIGGER IF NOT EXISTS remove_upload AFTER DELETE ON assets BEGIN DELETE FROM uploads WHERE asset=OLD.id; END;
        DELETE FROM parts WHERE asset IN (SELECT id FROM assets WHERE kind='loading' AND id NOT IN (SELECT asset FROM uploads));
        DELETE FROM assets WHERE kind='loading' AND id NOT IN (SELECT asset FROM uploads);")?;
        crate::ingest::migrate(&mut db)?;
        crate::mineru::init(&db)?;
        crate::media::init(&db)?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS material_reads(turn INTEGER NOT NULL,chars INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS material_spans(turn INTEGER NOT NULL,asset INTEGER NOT NULL,first INTEGER NOT NULL,last INTEGER NOT NULL,PRIMARY KEY(turn,asset,first,last)) WITHOUT ROWID")?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS drafts_owner(asset INTEGER PRIMARY KEY,device TEXT NOT NULL);
        CREATE TRIGGER IF NOT EXISTS remove_owner AFTER DELETE ON assets BEGIN DELETE FROM drafts_owner WHERE asset=OLD.id; END;
        CREATE TABLE IF NOT EXISTS waiting(id INTEGER PRIMARY KEY AUTOINCREMENT,room INTEGER NOT NULL,body TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS devices(id TEXT PRIMARY KEY,kind TEXT NOT NULL,last_attach INTEGER NOT NULL,revoked INTEGER NOT NULL DEFAULT 0);
        CREATE TABLE IF NOT EXISTS reading(room INTEGER PRIMARY KEY,offset REAL,depth INTEGER,anchor TEXT,ratio REAL);
        CREATE TABLE IF NOT EXISTS actions(key TEXT PRIMARY KEY,room INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS seen(device TEXT,room INTEGER,seq INTEGER,PRIMARY KEY(device,room));
        CREATE INDEX IF NOT EXISTS seen_by_room ON seen(room,seq);")?;
        crate::discovery::schema(&db)?;
        // Older stores kept failed reviews after the owner stopped following
        // a project. Do not offer a retry the server would have to refuse.
        db.execute(
            "UPDATE source_tasks SET state='indexed' WHERE state IN ('unreviewed','stalled')
            AND NOT EXISTS(SELECT 1 FROM assets a JOIN follows f ON f.project=a.project
            WHERE a.id=source_tasks.asset AND a.room IS NULL AND f.allowed=1)",
            [],
        )?;
        crate::recall::schema(&db)?;
        crate::progress::schema(&db)?;
        crate::queue::schema(&db)?;
        crate::personal::schema(&db)?;
        crate::versions::schema(&db)?;
        crate::margin::schema(&db)?;
        crate::archive::schema(&db)?;
        crate::lifecycle::schema(&db)?;
        crate::projects::schema(&db)?;
        crate::peers::schema(&db)?;
        {
            let tx = db.transaction()?;
            crate::attention::schema(&tx)?;
            crate::push::schema(&tx)?;
            crate::discovery::results::schema(&tx)?;
            crate::work::schema(&tx)?;
            crate::execution::schema(&tx)?;
            crate::budget::schema(&tx)?;
            crate::history_graph::schema(&tx)?;
            crate::changes::schema(&tx)?;
            crate::routes::schema(&tx)?;
            crate::methods::schema(&tx)?;
            tx.pragma_update(None, "user_version", 4)?;
            tx.commit()?;
        }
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
             (SELECT v.revision FROM finding_feedback v WHERE v.room=rooms.id)
             FROM rooms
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
            "feedback_revision":r.get::<_,Option<i64>>(14)?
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
             state,seq,EXISTS(SELECT 1 FROM prior_reads p WHERE p.turn=turns.seq
                 AND NOT EXISTS(SELECT 1 FROM stale_personal WHERE turn=p.source)),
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
    fn a_copy_waits_for_review_before_migration_search_or_dispatch() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("chat.sqlite3");
        let db = Connection::open(&path)?;
        db.execute_batch(
            "CREATE TABLE restore_review(salt TEXT NOT NULL);
            INSERT INTO restore_review VALUES('fixture');",
        )?;
        assert!(Store::open(dir.path()).is_err());
        assert!(crate::memory::serve(&path, 0).is_err());
        assert_eq!(
            db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))?,
            0
        );
        db.execute_batch("DROP TABLE restore_review;")?;
        drop(db);
        let _store = Store::open(dir.path())?;
        Ok(())
    }

    #[test]
    fn migrate_and_page_old_history() -> Result<()> {
        let d = tempfile::tempdir()?;
        let db = Connection::open(d.path().join("chat.sqlite3"))?;
        db.execute_batch(
            "CREATE TABLE conversation(id INTEGER PRIMARY KEY, remote TEXT);
       INSERT INTO conversation VALUES(1,'legacy');
       CREATE TABLE turns(seq INTEGER PRIMARY KEY,prompt TEXT,reply TEXT,state TEXT);
       WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<35)
       INSERT INTO turns SELECT i,printf('old%d',i),'text','complete' FROM n;",
        )?;
        drop(db);
        for _ in 0..2 {
            let s = Store::open(d.path())?;
            assert_eq!(s.thread()?.as_deref(), Some("legacy"));
            assert_eq!(s.recent(30)?[0]["prompt"], "old6");
            assert_eq!(s.recent(60)?.len(), 35);
            assert_eq!(s.index()?.len(), 1);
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
