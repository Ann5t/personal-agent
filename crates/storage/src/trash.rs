//! Removing a project file affects the whole version chain, never its source on disk.
//! Keep the original rows until the owner explicitly purges an unreferenced file.
use crate::{Store, spaces};
use agent_domain::Invalid;
use agent_protocol::{RemovedFile, SpaceKind, now_ms};
use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use std::collections::BTreeMap;

const STALE: Invalid = Invalid("资料已变化，请刷新后再试。");
const REFERENCED: Invalid =
    Invalid("已有对话、笔记或计算使用了这份资料。为保留记录，只能移到最近删除。");

// Citations and run inputs are stored as immutable JSON snapshots. Look for
// the opaque id (not a user-controlled name), also checking the FK relations.
const UNREFERENCED: &str = "NOT EXISTS(SELECT 1 FROM project_notes WHERE document=d.id)
 AND NOT EXISTS(SELECT 1 FROM run_results WHERE document=d.id)
 AND NOT EXISTS(SELECT 1 FROM messages m WHERE m.space=d.space AND instr(m.details,d.id)>0)
 AND NOT EXISTS(SELECT 1 FROM runs r WHERE r.space=d.space AND instr(r.data,d.id)>0)
 AND NOT EXISTS(SELECT 1 FROM goals g JOIN messages m ON g.message=m.id
                 WHERE m.space=d.space AND g.prepared IS NOT NULL AND instr(g.prepared,d.id)>0)";

pub(super) fn counts(db: &Connection) -> Result<BTreeMap<String, i64>> {
    let mut s = db
        .prepare("SELECT space,count(*) FROM documents WHERE removed IS NOT NULL GROUP BY space")?;
    Ok(s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

fn writable(db: &Connection, space: &str) -> Result<()> {
    let item = spaces::get(db, space)?;
    ensure!(
        item.kind == SpaceKind::Project && !item.archived,
        Invalid("请先打开一个未归档的项目。")
    );
    Ok(())
}

impl Store {
    pub fn trash(&self, space: Option<&str>) -> Result<Vec<RemovedFile>> {
        let db = self.lock()?;
        let mut s = db.prepare(&format!(
            "SELECT d.id,d.space,d.name,d.version,d.removed,{UNREFERENCED}
        FROM documents d WHERE d.removed IS NOT NULL AND (?1 IS NULL OR d.space=?1)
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
                "UPDATE documents SET removed=max(?1,updated+1) WHERE id=?2 AND space=?3 AND version=?4 AND shared=1 AND removed IS NULL",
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
            let allowed=db.query_row(&format!("SELECT EXISTS(SELECT 1 FROM documents d WHERE d.id=?1 AND d.space=?2 AND d.removed=?3 AND {UNREFERENCED})"),
                params![id,space,removed],|r|r.get::<_,bool>(0))?;
            ensure!(allowed,REFERENCED);
            db.execute("DELETE FROM revisions WHERE document=?1",[id])?;
            ensure!(db.execute("DELETE FROM documents WHERE id=?1 AND removed=?2",params![id,removed])?==1,STALE);
            Ok(())
        })
    }
}
