//! Removing a file affects the whole version chain, never its source on disk.
//! Keep the original rows until the owner explicitly purges the file.
use crate::{Store, spaces};
use agent_domain::Invalid;
use agent_protocol::{RemovedFile, now_ms};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::BTreeMap;

const STALE: Invalid = Invalid("资料已变化，请刷新后再试。");
const IN_USE: Invalid = Invalid("有未结束的工作正使用这份资料。等工作结束或先停止它，再永久删除。");

// Historical citations keep their position, name and version. They are not a
// second copy of the file. Never delete input from a pending, running or paused
// operation, including when a project file was used in a child conversation.
const NOT_IN_USE: &str = "NOT EXISTS(SELECT 1 FROM messages m
     WHERE m.phase IN ('pending','running') AND instr(m.details,d.id)>0)
 AND NOT EXISTS(SELECT 1 FROM runs r WHERE r.active=1 AND instr(r.data,d.id)>0)
 AND NOT EXISTS(SELECT 1 FROM goals g WHERE g.prepared IS NOT NULL AND instr(g.prepared,d.id)>0)";

pub(super) fn counts(db: &Connection) -> Result<BTreeMap<String, i64>> {
    let mut s = db
        .prepare("SELECT space,count(*) FROM documents WHERE removed IS NOT NULL AND space IN(SELECT id FROM spaces WHERE removed IS NULL) GROUP BY space")?;
    Ok(s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

fn writable(db: &Connection, space: &str) -> Result<()> {
    let item = spaces::get(db, space)?;
    ensure!(!item.archived, Invalid("请先恢复已归档的项目或对话。"));
    Ok(())
}

impl Store {
    pub fn trash(&self, space: Option<&str>) -> Result<Vec<RemovedFile>> {
        let db = self.lock()?;
        let mut s = db.prepare(&format!(
            "SELECT d.id,d.space,d.name,d.version,d.removed,{NOT_IN_USE}
        FROM documents d WHERE d.removed IS NOT NULL AND d.space IN(SELECT id FROM spaces WHERE removed IS NULL) AND (?1 IS NULL OR d.space=?1)
        ORDER BY d.removed DESC,d.rowid DESC"
        ))?;
        Ok(s.query_map([space], |r| {
            Ok(RemovedFile {
                id: r.get(0)?,
                space: r.get(1)?,
                name: r.get(2)?,
                version: r.get(3)?,
                removed: r.get(4)?,
                can_purge: r.get(5)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
    }

    pub fn delete_file(&self, space: &str, id: &str, base: i64) -> Result<()> {
        self.write(|db|{
            writable(db,space)?;
            let changed=db.execute(
                "UPDATE documents SET removed=max(?1,updated+1) WHERE id=?2 AND space=?3 AND version=?4 AND removed IS NULL",
                params![now_ms(),id,space,base])?;
            ensure!(changed==1,STALE);
            Ok(())
        })
    }

    pub fn recover_file(&self, space: &str, id: &str, removed: i64) -> Result<()> {
        self.write(|db|{
            writable(db,space)?;
            // A fresh upload of the same name is an independent identity.
            // Never merge or overwrite the newer file on recovery.
            let changed=db.execute(
                "UPDATE documents SET updated=max(?1,removed),removed=NULL WHERE id=?2 AND space=?3 AND removed=?4",
                params![now_ms(),id,space,removed])?;
            ensure!(changed==1,STALE);
            Ok(())
        })
    }

    pub fn purge_file(&self, space: &str, id: &str, removed: i64) -> Result<()> {
        self.write(|db|{
            writable(db,space)?;
            let allowed=db.query_row(&format!("SELECT {NOT_IN_USE} FROM documents d WHERE d.id=?1 AND d.space=?2 AND d.removed=?3"),
                params![id,space,removed],|r|r.get::<_,bool>(0)).optional()?.ok_or(STALE)?;
            ensure!(allowed,IN_USE);
            // Preserve the original ticket and its fingerprint. A restored
            // history must distinguish intentional removal from a corrupt backup.
            db.execute("UPDATE runs SET data=json_set(data,'$.input_removed',json('true'))
                WHERE active=0 AND json_extract(data,'$.ticket.input.id')=?1",[id])?;
            db.execute("DELETE FROM project_notes WHERE document=?1",[id])?;
            db.execute("DELETE FROM run_results WHERE document=?1",[id])?;
            db.execute("DELETE FROM revisions WHERE document=?1",[id])?;
            ensure!(db.execute("DELETE FROM documents WHERE id=?1 AND removed=?2",params![id,removed])?==1,STALE);
            Ok(())
        })
    }
}
