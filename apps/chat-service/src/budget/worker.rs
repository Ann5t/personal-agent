//! The reader can claim a single call only inside an active, server-created
//! review. A source change invalidates the next claim, never the receipt.
use super::*;
use std::{path::Path, process::Command};

const TOKEN: &str = "PA_REVIEW_TICKET";
pub(crate) struct Review<'a> {
    db: &'a Connection,
    key: String,
}
impl<'a> Review<'a> {
    pub(crate) fn open(
        db: &'a Connection,
        project: i64,
        rev: i64,
        asset: i64,
        command: &mut Command,
    ) -> Result<Self> {
        let key = uuid::Uuid::new_v4().to_string();
        db.execute(
            "INSERT INTO quota_workers(key,project,rev,asset,started) VALUES(?,?,?,?,(SELECT revision FROM changes_latest))",
            params![key, project, rev, asset],
        )?;
        command.env(TOKEN, &key);
        Ok(Self { db, key })
    }
}
impl Drop for Review<'_> {
    fn drop(&mut self) {
        let _ = self
            .db
            .execute("DELETE FROM quota_workers WHERE key=?", [&self.key]);
    }
}

pub(crate) fn material_ready(db: &Connection, asset: i64) -> Result<bool> {
    let project = db.query_row(
        "SELECT project FROM assets WHERE id=? AND room IS NULL",
        [asset],
        |r| r.get(0),
    )?;
    quota_ready(db, project, asset)
}

pub(crate) fn worker_ready(db: &Connection, project: i64, asset: i64) -> Result<bool> {
    Ok(quota_ready(db, project, asset)? && execution::spare_ready(db))
}

fn quota_ready(db: &Connection, project: i64, asset: i64) -> Result<bool> {
    let Some((kind,bytes))=db.query_row(
        "SELECT coalesce(d.category,'review'),coalesce(d.bytes,0)
         FROM follows f LEFT JOIN quota_deferred d ON d.project=f.project AND d.asset=? AND f.revision=d.rev
         WHERE f.project=? AND f.allowed=1 AND (d.checked IS NULL OR d.checked<=unixepoch()-10)",
        params![asset,project],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?))).optional()? else{return Ok(false)};
    Ok(assess(db, &kind, bytes, now())?.allowed)
}

pub(crate) fn worker_op(path: &Path, project: i64, v: &Value) -> Result<Value> {
    let key = std::env::var(TOKEN)?;
    let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.busy_timeout(std::time::Duration::from_secs(3))?;
    if v["quota"] == "propose_lookup" {
        return crate::routes::from_watch(&db, &key, project, v);
    }
    if v["quota"] == "branch" {
        return crate::discovery::branches::inspect(&db, &key, project, v);
    }
    claim(&db, &key, project, v, execution::spare_ready)
}
pub(super) fn claim(
    db: &Connection,
    key: &str,
    project: i64,
    v: &Value,
    available: fn(&Connection) -> bool,
) -> Result<Value> {
    let tx = immediate(db)?;
    let (rev, asset): (i64, i64) = tx.query_row(
        "SELECT rev,asset FROM quota_workers WHERE key=? AND project=?",
        params![key, project],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let at = now();
    let page = v["page"]
        .as_str()
        .filter(|p| p.len() == 64 && p.bytes().all(|b| b.is_ascii_hexdigit()));
    if v["quota"] == "finish" {
        let ticket = v["lease"].as_str().context("ticket")?;
        let state = if v["state"] == "spent" {
            "spent"
        } else {
            "unknown"
        };
        let mut usage = json!({});
        for name in ["input_tokens", "output_tokens", "cached_input_tokens"] {
            if let Some(n) = v["usage"][name].as_u64() {
                usage[name] = json!(n);
            }
        }
        let updated=tx.execute("UPDATE quota_calls SET closed=?,state=?,usage=? WHERE ticket=? AND owner=? AND state='sent'",
            params![at,state,usage.to_string(),ticket,key])?;
        if updated == 1
            && state == "spent"
            && let Some(page) = page
            && v["decision"].is_object()
        {
            // The checkpoint and the receipt belong to this worker, project and
            // original subscription. Withdrawal during a call must still bill it.
            tx.execute("INSERT OR REPLACE INTO review_progress(project,asset,rev,account,page,decision,owner,started)
                SELECT ?1,?2,?3,c.account,?4,?5,?6,w.started FROM quota_calls c JOIN quota_workers w ON w.key=c.owner
                JOIN follows f ON f.project=?1 AND f.allowed AND f.revision=?3
                WHERE c.ticket=?7 AND c.category='review' AND c.account=?8
                AND (?2=0 OR EXISTS(SELECT 1 FROM source_tasks s JOIN assets a ON a.id=s.asset
                   WHERE a.project=?1 AND a.id=?2 AND a.room IS NULL AND s.state='review'))",
                params![project,asset,rev,page,v["decision"].to_string(),key,ticket,current(&tx)?.account])?;
        }
        tx.commit()?;
        return Ok(json!({"ok":updated==1}));
    }
    ensure!(v["quota"] == "claim", "invalid operation");
    let category = v["kind"]
        .as_str()
        .filter(|x| *x == "review" || (*x == "search" && asset == 0))
        .context("kind")?;
    let bytes = v["size"].as_i64().filter(|n| *n > 0).context("size")?;
    let granted = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM follows WHERE project=?1 AND revision=?2 AND allowed=1)
        AND (?3=0 OR EXISTS(SELECT 1 FROM source_tasks s JOIN assets a ON a.id=s.asset
            WHERE a.id=?3 AND a.room IS NULL AND a.project=?1 AND s.state='review'))
        AND NOT EXISTS(SELECT 1 FROM quota_calls WHERE owner=?4 AND state='sent')",
        params![project, rev, asset, key],
        |r| r.get::<_, bool>(0),
    )?;
    if !granted || !crate::projects::active(&tx, project)? {
        return Ok(json!({}));
    }
    if let Some(stamp) = v["method_review"].as_str()
        && (asset != 0
            || category != "review"
            || !crate::methods::impact::valid(&tx, project, stamp)?)
    {
        return Ok(json!({}));
    }
    if category == "review"
        && let Some(page) = page
        && !active(&tx)?
    {
        let prior = tx
            .query_row(
                "UPDATE review_progress SET owner=?6 WHERE project=?1 AND asset=?2 AND rev=?3
             AND account=?4 AND page=?5 AND owner!=?6 RETURNING decision",
                params![project, asset, rev, current(&tx)?.account, page, key],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        if let Some(value) = prior {
            tx.commit()?;
            return Ok(json!({"resume":serde_json::from_str::<Value>(&value)?}));
        }
    }
    let ticket = uuid::Uuid::new_v4().to_string();
    let enough = available(&tx);
    if enough && reserve(&tx, &ticket, category, bytes, key, at)?.is_some() {
        tx.execute(
            "DELETE FROM quota_deferred WHERE project=? AND asset=?",
            params![project, asset],
        )?;
        tx.commit()?;
        return Ok(json!({"lease":ticket}));
    }
    let reason = if enough {
        assess(&tx, category, bytes, at)?.reason
    } else {
        "等待主服务的负载和磁盘空间恢复".into()
    };
    tx.execute("INSERT OR REPLACE INTO quota_deferred(project,asset,reason,category,bytes,rev) VALUES(?,?,?,?,?,?)",
        params![project,asset,reason,category,bytes,rev])?;
    tx.commit()?;
    Ok(json!({}))
}
