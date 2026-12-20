//! A failed background check must not keep spending calls after a restart.
//! The normal research schedule and its evidence version stay untouched.
use anyhow::Result;
use rusqlite::{Connection, params};
use serde_json::{Value, json};

pub(super) fn schema(db: &Connection) -> Result<()> {
    let tx = db.unchecked_transaction()?;
    if !tx.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('discovery_failures') WHERE name='retry_at')",[],|r|r.get::<_,bool>(0))? {
        tx.execute_batch("
          ALTER TABLE discovery_failures ADD COLUMN attempts INTEGER NOT NULL DEFAULT 1;
          ALTER TABLE discovery_failures ADD COLUMN retry_at INTEGER NOT NULL DEFAULT 0;
          ALTER TABLE discovery_failures ADD COLUMN ticket TEXT NOT NULL DEFAULT '';
        ")?;
    }
    if !tx.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('discovery_failures') WHERE name='stalled_at')",[],|r|r.get::<_,bool>(0))? {
        tx.execute("ALTER TABLE discovery_failures ADD COLUMN stalled_at INTEGER",[])?;
    }
    tx.commit()?;
    Ok(())
}

// Check the exact grant and foreground state again inside the write. A stale
// failure must never change the schedule after revocation or a new message.
pub(super) fn failed(db: &Connection, project: i64, expected: &str, now: i64) -> Result<bool> {
    let changed = db.execute(
        "INSERT INTO discovery_failures(project,attempts,retry_at,ticket)
         SELECT project,1,?3+60,hex(randomblob(12)) FROM follows
         WHERE project=?1 AND allowed=1 AND CAST(revision AS TEXT)=?2
           AND NOT EXISTS(SELECT 1 FROM turns WHERE state='running')
         ON CONFLICT(project) DO UPDATE SET attempts=attempts+1,
           retry_at=?3+min(3600,60 << min(attempts,6)),ticket=excluded.ticket,stalled_at=NULL",
        params![project, expected, now],
    )?;
    Ok(changed > 0)
}

// Identical evidence is not a transient failure. Wait for the owner to
// retry or for new context in this scope, even across a process restart.
pub(super) fn paused(db: &Connection, project: i64, expected: &str) -> Result<bool> {
    Ok(db.execute(
        "INSERT INTO discovery_failures(project,attempts,retry_at,ticket,stalled_at)
         SELECT project,0,0,hex(randomblob(12)),revision FROM follows
         WHERE project=?1 AND allowed=1 AND CAST(revision AS TEXT)=?2
           AND NOT EXISTS(SELECT 1 FROM turns WHERE state='running')
         ON CONFLICT(project) DO UPDATE SET attempts=0,retry_at=0,
           ticket=excluded.ticket,stalled_at=excluded.stalled_at",
        params![project, expected],
    )? > 0)
}

pub(crate) fn details(db: &Connection) -> Result<Vec<Value>> {
    let mut q = db.prepare(
        "SELECT d.project,d.attempts,CASE WHEN d.retry_at>unixepoch() OR d.stalled_at=f.revision THEN d.ticket ELSE '' END,
        d.stalled_at IS f.revision
        FROM discovery_failures d JOIN follows f ON f.project=d.project
        WHERE f.allowed=1 ORDER BY d.project",
    )?;
    let rows = q.query_map([], |r| {
        Ok(json!({"project":r.get::<_,i64>(0)?,
        "attempts":r.get::<_,i64>(1)?,"ticket":r.get::<_,String>(2)?,"paused":r.get::<_,bool>(3)?}))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

// Only shorten an existing delay. A second device with an outdated button
// cannot enable a scope, create another job, or override a later failure.
pub(crate) fn request(db: &Connection, project: i64, ticket: &str) -> Result<bool> {
    Ok(db.execute(
        "UPDATE discovery_failures SET retry_at=0,ticket='',stalled_at=NULL
        WHERE project=?1 AND ticket=?2 AND ticket!=''
         AND EXISTS(SELECT 1 FROM follows WHERE project=?1 AND allowed=1
                    AND (retry_at>unixepoch() OR stalled_at=revision))",
        params![project, ticket],
    )? > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        discovery::{authorize, pending, publish, stamp},
        store::Store,
    };

    fn delay(db: &Connection, project: i64, now: i64) -> Result<i64> {
        Ok(db.query_row(
            "SELECT retry_at-? FROM discovery_failures WHERE project=?",
            [now, project],
            |row| row.get(0),
        )?)
    }

    #[test]
    fn pause_survives_restart_until_new_evidence_or_an_explicit_retry() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut s = Store::open(dir.path())?;
        authorize(&s.db, 0, true)?;
        let version = stamp(&s.db, 0)?;
        assert!(paused(&s.db, 0, &version)?);
        let info = &details(&s.db)?[0];
        assert_eq!(info["paused"], true);
        let first = info["ticket"].as_str().unwrap().to_owned();
        assert!(!first.is_empty());
        s.project_select(-1, "无关范围")?;
        let other = s.project;
        authorize(&s.db, other, true)?;
        drop(s);
        let mut s = Store::open(dir.path())?;
        assert_eq!(pending(&s.db)?, vec![other]);
        assert!(request(&s.db, 0, &first)?);
        assert!(!request(&s.db, 0, &first)?);
        assert!(pending(&s.db)?.contains(&0));
        assert!(paused(&s.db, 0, &version)?);
        let second = details(&s.db)?[0]["ticket"].as_str().unwrap().to_owned();
        assert_ne!(first, second);
        assert!(!request(&s.db, 0, &first)?);
        s.project_select(0, "")?;
        let turn = s.begin("new", "今天有新安排了")?;
        assert!(!paused(&s.db, 0, &version)?);
        assert!(pending(&s.db)?.is_empty());
        s.finish(turn, "收到", "complete")?;
        assert!(!paused(&s.db, 0, &version)?);
        assert!(!request(&s.db, 0, &second)?);
        assert!(pending(&s.db)?.contains(&0));
        let current = stamp(&s.db, 0)?;
        assert!(paused(&s.db, 0, &current)?);
        authorize(&s.db, 0, false)?;
        assert!(details(&s.db)?.is_empty());
        assert!(!paused(&s.db, 0, &current)?);
        assert!(!pending(&s.db)?.contains(&0));
        Ok(())
    }

    #[test]
    fn failure_survives_restart_respects_foreground_and_clears_on_success() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let s = Store::open(dir.path())?;
        authorize(&s.db, 0, true)?;
        let mark = stamp(&s.db, 0)?;
        let now = 4_000_000_000;
        assert!(failed(&s.db, 0, &mark, now)?);
        assert_eq!(delay(&s.db, 0, now)?, 60);
        let first = details(&s.db)?[0]["ticket"].as_str().unwrap().to_owned();
        drop(s);
        let mut s = Store::open(dir.path())?;
        assert!(pending(&s.db)?.is_empty());
        assert!(request(&s.db, 0, &first)?);
        assert!(!request(&s.db, 0, &first)?);
        assert_eq!(pending(&s.db)?, vec![0]);
        assert!(failed(&s.db, 0, &mark, now)?);
        assert_eq!(delay(&s.db, 0, now)?, 120);
        assert!(!request(&s.db, 0, &first)?);
        let seq = s.begin("desktop", "正在回答")?;
        assert!(!failed(&s.db, 0, &mark, now)?);
        let token = details(&s.db)?[0]["ticket"].as_str().unwrap().to_owned();
        assert!(request(&s.db, 0, &token)?);
        assert!(pending(&s.db)?.is_empty());
        s.finish(seq, "收到", "complete")?;
        assert!(!failed(&s.db, 0, &mark, now)?);
        assert_eq!(pending(&s.db)?, vec![0]);
        let fresh = stamp(&s.db, 0)?;
        assert!(publish(
            &mut s.db,
            0,
            &fresh,
            &json!({"items":[],"next":4102444800_i64})
        )?);
        assert!(details(&s.db)?.is_empty());
        assert!(pending(&s.db)?.is_empty());
        Ok(())
    }

    #[test]
    fn failures_do_not_block_other_projects_or_revive_withdrawn_access() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut s = Store::open(dir.path())?;
        authorize(&s.db, 0, true)?;
        let mark = stamp(&s.db, 0)?;
        s.project_select(-1, "未失败的项目")?;
        let project = s.project;
        authorize(&s.db, project, true)?;
        let now = 4_000_000_000;
        for _ in 0..25 {
            assert!(failed(&s.db, 0, &mark, now)?);
        }
        assert_eq!(delay(&s.db, 0, now)?, 3600);
        assert_eq!(pending(&s.db)?, vec![project]);
        let ticket = details(&s.db)?[0]["ticket"].as_str().unwrap().to_owned();
        authorize(&s.db, 0, false)?;
        assert!(!request(&s.db, 0, &ticket)?);
        assert!(!failed(&s.db, 0, &mark, now)?);
        authorize(&s.db, 0, true)?;
        assert!(!failed(&s.db, 0, &mark, now)?);
        assert!(details(&s.db)?.is_empty());
        assert!(pending(&s.db)?.contains(&0));
        Ok(())
    }
}
