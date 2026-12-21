//! User-selected history archives. Staging, private history and the live workspace
//! are separate. No archive record is an instruction, a grant or a model call.
use super::{Session, Store, ingest};
use crate::store::sha256_hex as sha;
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{path::Path, thread::JoinHandle};

mod activate;
mod catalog;
mod package;
#[cfg(test)]
mod tests;

const LIMIT: i64 = 2 * 1024 * 1024 * 1024;
const KINDS: [&str; 8] = [
    "project", "chat", "message", "memory", "task", "setting", "plugin", "file",
];

pub(super) fn schema(db: &Connection) -> Result<()> {
    db.execute_batch("
 CREATE TABLE old_packs(
 id INTEGER PRIMARY KEY AUTOINCREMENT,device TEXT NOT NULL,sha TEXT NOT NULL,
 phase TEXT NOT NULL DEFAULT 'parts', source TEXT NOT NULL DEFAULT '',
 label TEXT NOT NULL DEFAULT '', records TEXT NOT NULL DEFAULT '', report TEXT NOT NULL DEFAULT '{}',
 UNIQUE(device,sha));
 CREATE INDEX old_states ON old_packs(source,phase);
 CREATE TABLE old_parts(pack INTEGER,idx INTEGER PRIMARY KEY,data BLOB NOT NULL);
 CREATE INDEX old_upload ON old_parts(pack,idx);
 CREATE TABLE old_bytes(digest TEXT,pos INTEGER, data BLOB NOT NULL,
 PRIMARY KEY(digest,pos)) WITHOUT ROWID;
 CREATE TABLE old_data(
 id INTEGER PRIMARY KEY AUTOINCREMENT,pack INTEGER NOT NULL,source TEXT NOT NULL,
 kind TEXT NOT NULL,uid TEXT NOT NULL,revision TEXT NOT NULL,
 project TEXT NOT NULL,chat TEXT NOT NULL,ordinal INTEGER NOT NULL,selected INTEGER NOT NULL,
 title TEXT NOT NULL,body TEXT NOT NULL,stamp TEXT NOT NULL,role TEXT NOT NULL,
 state TEXT NOT NULL,node TEXT NOT NULL,parent TEXT NOT NULL,original TEXT NOT NULL,
 digest TEXT NOT NULL,size INTEGER NOT NULL,hint INTEGER NOT NULL,
 UNIQUE(source,kind,uid,revision));
 CREATE INDEX old_pack ON old_data(pack);
 CREATE INDEX old_objects ON old_data(digest);
 CREATE INDEX old_thread ON old_data(source,chat,kind,ordinal);
 CREATE INDEX old_project ON old_data(source,project,kind);
 CREATE INDEX old_latest ON old_data(source,kind,uid,id);
 CREATE INDEX old_records ON old_data(kind,id);
 -- A known revision can be chosen again. Keep review choices independent of storage order.
 CREATE TABLE old_incoming(pack INTEGER,kind TEXT,uid TEXT,record INTEGER NOT NULL,full_chat INTEGER NOT NULL,
 PRIMARY KEY(pack,kind,uid)) WITHOUT ROWID;
 CREATE TABLE old_heads(id INTEGER PRIMARY KEY, selected INTEGER NOT NULL);
 CREATE TRIGGER old_drop_head AFTER DELETE ON old_data BEGIN DELETE FROM old_heads WHERE id=old.id; END;
 CREATE TABLE old_removed(source TEXT,kind TEXT,uid TEXT,PRIMARY KEY(source,kind,uid)) WITHOUT ROWID;
 CREATE TABLE old_links(source TEXT,kind TEXT,uid TEXT,dest INTEGER NOT NULL,signature TEXT NOT NULL DEFAULT '',
 PRIMARY KEY(source,kind,uid)) WITHOUT ROWID;
 CREATE INDEX old_destinations ON old_links(kind,dest);
 CREATE TABLE old_copies(asset INTEGER PRIMARY KEY, source TEXT NOT NULL,uid TEXT NOT NULL);
 CREATE TRIGGER old_drop_copy AFTER DELETE ON assets BEGIN DELETE FROM old_copies WHERE asset=old.id; END;
 CREATE TRIGGER old_drop_room AFTER DELETE ON rooms BEGIN
 DELETE FROM old_links WHERE kind IN ('chat','with','memory') AND dest=old.id;
 END;
 CREATE TRIGGER old_drop_summary_turn AFTER DELETE ON turns BEGIN
 DELETE FROM old_links WHERE kind='summary' AND dest=old.seq;
 END;
 CREATE TRIGGER old_drop_summary_source AFTER DELETE ON old_data WHEN old.state='summary' BEGIN
 DELETE FROM old_links WHERE source=old.source AND kind='summary' AND uid=CAST(old.id AS TEXT);
 END;
 CREATE TRIGGER old_drop_project AFTER DELETE ON projects BEGIN
 DELETE FROM old_links WHERE kind='project' AND dest=old.id;
 END;
 CREATE TRIGGER old_clear AFTER DELETE ON old_packs BEGIN
 DELETE FROM old_incoming WHERE pack=old.id;
 DELETE FROM old_data WHERE pack=old.id;
 DELETE FROM old_parts WHERE pack=old.id;
 END;
 CREATE VIEW old_history AS
 SELECT d.*,p.label FROM old_data d JOIN old_packs p ON p.id=d.pack WHERE p.phase='ready';
 CREATE VIEW old_current AS
 SELECT h.id,h.pack,h.source,h.kind,h.uid,h.revision,h.project,h.chat,h.ordinal,c.selected,
 h.title,h.body,h.stamp,h.role,h.state,h.node,h.parent,h.original,h.digest,h.size,h.hint,h.label
 FROM old_history h JOIN old_heads c ON c.id=h.id;
 CREATE VIEW old_branch_files AS
 SELECT f.* FROM old_current f WHERE f.kind='file' AND
 (f.chat='' OR f.node='' OR EXISTS(SELECT 1 FROM old_current m WHERE m.source=f.source
 AND m.kind='message' AND m.chat=f.chat AND m.node=f.node AND m.selected
 AND (m.project='' OR f.project='' OR m.project=f.project)));
 ")?;
    Ok(())
}

pub(super) fn recover(db: &Connection) -> Result<()> {
    db.execute_batch(
        "
 -- A process interruption is resumable from the acknowledged input.
 DELETE FROM old_incoming WHERE pack IN (SELECT id FROM old_packs WHERE phase='read');
 DELETE FROM old_data WHERE pack IN (SELECT id FROM old_packs WHERE phase='read');
 UPDATE old_packs SET phase='parts',source='',label='',report='{}' WHERE phase='read';
 ",
    )?;
    if db.changes() > 0 {
        prune(db)?;
    }
    Ok(())
}

fn prune(db: &Connection) -> Result<()> {
    db.execute("DELETE FROM old_bytes WHERE NOT EXISTS(SELECT 1 FROM old_data WHERE digest=old_bytes.digest)",[])?;
    Ok(())
}

fn valid_sha(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn hex(buf: &[u8]) -> String {
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

pub(super) fn resume(db: &Connection, device: &str, sha: &str) -> Result<(i64, i64)> {
    ensure!(valid_sha(sha) && !device.is_empty(), "digest");
    let tx = db.unchecked_transaction()?;
    tx.execute(
        "DELETE FROM old_packs WHERE device=? AND sha=? AND phase='failed'",
        params![device, sha],
    )?;
    tx.execute(
        "INSERT OR IGNORE INTO old_packs(device,sha) VALUES(?,?)",
        params![device, sha],
    )?;
    let (pack, phase): (i64, String) = tx.query_row(
        "SELECT id,phase FROM old_packs WHERE device=? AND sha=?",
        params![device, sha],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    // Re-selecting a completed package returns its report without transferring it again.
    let offset = tx.query_row(
        "SELECT coalesce(sum(length(data)),0) FROM old_parts WHERE pack=?",
        [pack],
        |r| r.get(0),
    )?;
    tx.commit()?;
    Ok((-pack, if phase == "parts" { offset } else { -1 }))
}

pub(super) fn append(db: &Connection, id: i64, offset: i64, chunk: &[u8]) -> Result<()> {
    ensure!(
        id < 0 && offset <= LIMIT && !chunk.is_empty() && chunk.len() <= 256 * 1024,
        "size"
    );
    ensure!(db.execute("INSERT INTO old_parts(pack,data) SELECT id,?2 FROM old_packs WHERE id=?1 AND phase='parts'",params![-id,chunk])?==1,"missing");
    Ok(())
}

pub(super) type Job = JoinHandle<i64>;

fn status(db: &Connection, device: &str, id: i64) -> Result<Value> {
    let (phase,label,text,size):(String,String,String,i64)=db.query_row(
 "SELECT phase,label,report,coalesce((SELECT sum(length(data)) FROM old_parts WHERE pack=p.id),0)
 FROM old_packs p WHERE id=? AND device=?",params![id,device],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
    let report: Value = serde_json::from_str(&text)?;
    Ok(json!({"mode":"report","id":id,"phase":phase,"label":label,"report":report,"size":size}))
}

fn approved(db: &Connection, device: &str, id: i64) -> Result<Value> {
    let tx = db.unchecked_transaction()?;
    ensure!(tx.execute("UPDATE old_packs SET phase='ready' WHERE id=? AND device=? AND phase IN ('review','ready')",params![id,device])?==1,"pending");
    // Replaying a previously approved bundle from another device must not roll
    // back later edits. An incremental inventory never revives a duplicate.
    tx.execute("DELETE FROM old_incoming WHERE pack=?1 AND record IN (
        SELECT d.id FROM old_data d JOIN old_incoming i ON i.record=d.id
        WHERE i.pack=?1 AND NOT i.full_chat AND d.pack!=?1 AND NOT (d.kind='message' AND EXISTS(
          SELECT 1 FROM old_incoming c WHERE c.pack=?1 AND c.kind='chat' AND c.uid=d.chat AND c.full_chat)))",
        [id])?;
    tx.execute(
        "DELETE FROM old_incoming WHERE pack=?1 AND EXISTS(
        SELECT 1 FROM old_packs a JOIN old_packs b ON a.source=b.source AND a.records=b.records
        WHERE a.id=?1 AND b.id!=?1 AND b.phase='ready')",
        [id],
    )?;
    // A complete conversation replaces its selected path, not its history. Incremental
    // inventories have no full_chat marker and affect only named records.
    tx.execute(
        "UPDATE old_heads SET selected=0 WHERE id IN (
      SELECT m.id FROM old_incoming i JOIN old_data c ON c.id=i.record
      JOIN old_data m ON m.source=c.source AND m.kind='message' AND m.chat=c.uid
      WHERE i.pack=? AND i.full_chat)",
        [id],
    )?;
    tx.execute(
        "DELETE FROM old_heads WHERE id IN (
      SELECT prev.id FROM old_incoming i JOIN old_data d ON d.id=i.record
      JOIN old_data prev ON prev.source=d.source AND prev.kind=d.kind AND prev.uid=d.uid
      WHERE i.pack=?)",
        [id],
    )?;
    tx.execute(
        "INSERT INTO old_heads SELECT d.id,d.selected FROM old_incoming i
        JOIN old_data d ON d.id=i.record WHERE i.pack=?",
        [id],
    )?;
    tx.execute("DELETE FROM old_incoming WHERE pack=?", [id])?;
    tx.commit()?;
    status(db, device, id)
}

pub(super) fn discard(db: &Connection, device: &str, id: i64) -> Result<()> {
    let tx = db.unchecked_transaction()?;
    ensure!(tx.execute("DELETE FROM old_packs WHERE id=? AND device=? AND phase IN ('parts','review','failed')",params![id,device])?==1,"busy");
    prune(&tx)?;
    Ok(tx.commit()?)
}

impl Session {
    pub(super) fn archive_upload(&mut self, file: i64, size: i64) -> Result<()> {
        let result = (|| -> Result<Value> {
            let db = &self.db.db;
            let id = -file;
            let device = &self.db.device;
            let view = status(db, device, id)?;
            if view["phase"] != "parts" {
                return Ok(view);
            }
            ensure!(size == view["size"] && size > 0 && size <= LIMIT, "size");
            if self.archive_job.is_some() {
                return Ok(view);
            }
            let path = Path::new(db.path().context("database")?).to_owned();
            db.execute("UPDATE old_packs SET phase='read' WHERE id=?", [id])?;
            self.archive_job = Some(std::thread::spawn(move || {
                package::run(&path, id);
                id
            }));
            status(db, device, id)
        })();
        self.notify(json!({"event":"transferred"}))?;
        self.archive_result("", result)
    }
    pub(super) fn archive_poll(&mut self) -> Result<()> {
        self.poll_readers();
        if self
            .archive_job
            .as_ref()
            .is_some_and(JoinHandle::is_finished)
        {
            let joined = self.archive_job.take().unwrap().join();
            let db = &self.db.db;
            db.execute_batch(
                "DELETE FROM old_incoming WHERE pack IN (SELECT id FROM old_packs WHERE phase='read');
 DELETE FROM old_data WHERE pack IN (SELECT id FROM old_packs WHERE phase='read');
    UPDATE old_packs SET phase='parts',source='',label='',report='{}' WHERE phase='read';",
            )?;
            if let Ok(id) = joined
                && let Some(owner) = db
                    .query_row("SELECT device FROM old_packs WHERE id=?", [id], |r| {
                        r.get::<_, String>(0)
                    })
                    .optional()?
            {
                let page = status(db, &owner, id)?;
                let line = json!({"event":"archive_done","page":page}).to_string();
                for view in self.views.values_mut().filter(|v| v.device == owner) {
                    view.deliver(line.clone())
                }
            }
        }
        Ok(())
    }
}

pub(super) struct Reader {
    task: JoinHandle<Result<Value>>,
    ticket: String,
    owner: String,
    cancelled: bool,
}

fn response(ticket: &str, result: Result<Value>) -> Value {
    match result {
        Ok(data) => json!({"event":"archive","ticket":ticket,"page":data}),
        Err(e) => {
            let msg = match e.to_string().as_str() {
                "busy" => "另一份迁入包正在核对，请稍后重试。",
                "pending" => "状态有变化，请重新打开待确认的迁入包。",
                "branch" => {
                    "没有能确定的当前分支。可以查阅全部原文，或在旧助手选好分支后重新打包。"
                }
                "changed" => "另一台设备更新了记录。请返回重开，核对后再试。",
                "conflict" => "已有同主题或相同内容的记忆。请在当前对话中核对并说明更正。",
                "inactive" => "曾带回的项目或对话已经归档或移入回收站。请先恢复。",
                "remembered" => "已经采用过。后续更正请在对话中说明。",
                "memory" => "只可采用亲自核对的简短原话，不能含敏感信息、项目限制或多句内容。",
                "size" => "请检查文件大小。单包最多 2 GiB。",
                _ => "无法完成。请重新打开核对，或确认主服务和客户端版本一致。",
            };
            json!({"event":"archive","ticket":ticket,"failure":msg})
        }
    }
}

impl Session {
    fn archive_result(&mut self, ticket: &str, value: Result<Value>) -> Result<()> {
        self.notify(response(ticket, value))
    }
    fn poll_readers(&mut self) {
        let ready: Vec<_> = self
            .archive_readers
            .iter()
            .filter(|(_, r)| r.task.is_finished())
            .map(|(&id, _)| id)
            .collect();
        for id in ready {
            if let Some(r) = self.archive_readers.remove(&id)
                && self.views.get(&id).is_some_and(|p| p.device == r.owner)
            {
                let result = if r.cancelled {
                    Err(anyhow::anyhow!("changed"))
                } else {
                    r.task
                        .join()
                        .unwrap_or_else(|_| Err(anyhow::anyhow!("read")))
                };
                self.emit(id, response(&r.ticket, result));
            }
        }
    }
    pub(super) fn archive_command(&mut self, v: &Value, worker: &ingest::Worker) -> Result<()> {
        let action = v["action"].as_str().unwrap_or_default();
        let id = v["id"].as_i64().unwrap_or_default();
        let ticket = v["ticket"].as_str().unwrap_or_default();
        ensure!(!ticket.is_empty() && ticket.len() <= 100, "ticket");
        if action == "browse" || action == "read" {
            let key = self.current;
            self.poll_readers();
            if self.archive_readers.contains_key(&key) {
                return self.archive_result(ticket, Err(anyhow::anyhow!("busy")));
            }
            let path = Path::new(self.db.db.path().context("path")?).to_owned();
            let cmd = v.clone();
            let device = self.db.device.clone();
            let task = std::thread::spawn(move || -> Result<Value> {
                let db =
                    Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
                let tx = db.unchecked_transaction()?;
                if cmd["action"] == "browse" {
                    catalog::index(&tx, &device, &cmd)
                } else {
                    catalog::detail(&tx, id, cmd["offset"].as_i64().unwrap_or_default())
                }
            });
            self.archive_readers.insert(
                key,
                Reader {
                    task,
                    owner: self.db.device.clone(),
                    ticket: ticket.into(),
                    cancelled: false,
                },
            );
            return Ok(());
        }
        if action == "retry" {
            let s = status(&self.db.db, &self.db.device, id)?;
            return self.archive_upload(-id, s["size"].as_i64().unwrap_or(0));
        }
        let result = (|| -> Result<Value> {
            let Store { db, device, .. } = &self.db;
            match action {
                "report" => status(db, device, id),
                "approve" => {
                    ensure!(v["confirm"] == true, "pending");
                    approved(db, device, id)
                }
                "discard" => {
                    ensure!(
                        self.archive_job.is_none()
                            && v["confirm"] == true
                            && !self
                                .views
                                .values()
                                .any(|p| p.upload.is_some_and(|(f, _)| f == -id)),
                        "busy"
                    );
                    discard(db, device, id)?;
                    Ok(json!({"mode":"discarded"}))
                }
                "forget" | "forget_source" => {
                    ensure!(self.archive_job.is_none(), "busy");
                    catalog::forget(db, id, v)
                }
                "chat" | "with" | "project" | "adopt" | "summary" => {
                    activate::apply(db, id, action, v)
                }
                _ => bail!("action"),
            }
        })();
        if let Ok(page) = result.as_ref() {
            if page["mode"] == "forgotten" {
                for reader in self.archive_readers.values_mut() {
                    reader.cancelled = true
                }
                for (&key, p) in &mut self.views {
                    if key != self.current && !p.device.is_empty() {
                        p.deliver(json!({"event":"archive_removed"}).to_string())
                    }
                }
            }
            if page["mode"] == "open" {
                let room = page["room"].as_i64().context("room")?;
                if room == 0 {
                    self.db
                        .project_select(page["project"].as_i64().context("project")?, "")?
                } else {
                    self.db.navigate(room)?;
                }
                let view = self.views.get_mut(&self.current).unwrap();
                view.search.cancel();
                view.through = None;
                view.depth = 30;
                view.jump = None;
                self.save();
                if page["files"].as_u64().unwrap_or(0) > 0 {
                    worker.queue()?;
                }
                self.updated.push(0);
                self.history(true)?;
            } else if page["mode"] == "adopted" {
                self.updated.push(0);
                self.history(true)?;
            }
        }
        self.archive_result(ticket, result)
    }
}

pub(super) fn download(
    db: &Connection,
    id: i64,
    out: std::sync::mpsc::SyncSender<String>,
) -> Result<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let path = Path::new(db.path().context("database")?).to_owned();
    std::thread::spawn(move || {
        let stream = || -> Result<()> {
            let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            let mut q=db.prepare("SELECT b.data FROM old_bytes b JOIN old_current c ON b.digest=c.digest WHERE c.id=? AND c.kind='file' ORDER BY b.pos")?;
            let mut rows = q.query([id])?;
            let mut any = false;
            while let Some(r) = rows.next()? {
                let chunk = STANDARD.encode(r.get_ref(0)?.as_blob()?);
                out.send(json!({"event":"part","data":chunk}).to_string())?;
                any = true;
            }
            ensure!(any, "absent");
            Ok(())
        };
        if stream().is_err() {
            let _ = out.send(json!({"event":"upload_failed"}).to_string());
        }
        let _ = out.send(json!({"event":"transferred"}).to_string());
    });
    Ok(())
}
