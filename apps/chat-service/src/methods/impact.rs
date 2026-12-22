//! Re-evaluate a version against real applications, inside one existing
//! spare-allowance discovery pass. Never replay tools, files or commissions.
use super::*;
use crate::discovery::branches::key;
mod packet;
mod replay;
mod report;
pub(crate) use packet::Packet;
#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::samples;

pub(super) fn history(db: &Connection, note: i64, project: i64) -> Result<Vec<Value>> {
    let mut q=db.prepare_cached("SELECT i.turn,i.kind,i.detail,i.output,datetime(i.created,'unixepoch','localtime')
        FROM method_impact i JOIN history_turns t ON t.seq=i.turn AND NOT t.stale
        JOIN history_turns r ON r.seq=i.output AND NOT r.stale
        WHERE i.note=? AND t.origin=? AND t.project=t.origin AND t.room NOT IN(SELECT room FROM local_context)
        ORDER BY i.id DESC LIMIT 12")?;
    Ok(q.query_map([note, project], |r| {
        Ok(
            json!({"turn":r.get::<_,i64>(0)?,"kind":r.get::<_,String>(1)?,
        "detail":r.get::<_,String>(2)?,"report":r.get::<_,i64>(3)?,"at":r.get::<_,String>(4)?}),
        )
    })?
    .collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn valid(db: &Connection, project: i64, stamp: &str) -> Result<bool> {
    Ok(Packet::next(db, project)?.is_some_and(|p| p.stamp == stamp))
}

pub(crate) fn decorate(db: &Connection, room: i64, turns: &mut [Value]) -> Result<()> {
    if room <= 0
        || crate::changes::local_room(db, room)?
        || !db.query_row("SELECT EXISTS(SELECT 1 FROM method_impact)", [], |r| {
            r.get::<_, bool>(0)
        })?
    {
        return Ok(());
    }
    let mut q=db.prepare_cached("SELECT * FROM (
        SELECT h.room,i.output,'number'=i.kind AS number,0 AS backlink FROM method_impact i
          JOIN history_turns h ON h.seq=i.output AND NOT h.stale
          WHERE (i.turn=?1 OR i.linked=?1) AND i.kind IN ('route','number')
          AND h.room NOT IN (SELECT room FROM local_context)
        UNION
        SELECT h.room,h.seq,0,1 FROM method_impact i JOIN history_turns h ON h.seq=i.turn OR h.seq=i.linked
          WHERE i.output=?1 AND NOT h.stale AND h.room NOT IN (SELECT room FROM local_context)
          AND NOT EXISTS(SELECT 1 FROM project_folders WHERE room=h.room)
          AND i.kind IN ('route','number'))
        ORDER BY 2 DESC LIMIT 16")?;
    for row in turns {
        if row["state"] != "complete" || row["stale"] == true {
            continue;
        }
        let Some(seq) = row["seq"].as_i64() else {
            continue;
        };
        let links = q
            .query_map([seq], |r| {
                let id = r.get::<_, i64>(1)?;
                let text = if r.get::<_, bool>(3)? {
                    format!("查看原记录 · 消息 {id}")
                } else if r.get::<_, bool>(2)? {
                    "数值有更正 · 查看复算".into()
                } else {
                    "旧依据有变 · 查看对方案的影响".into()
                };
                Ok(json!({"room":r.get::<_,i64>(0)?,"seq":id,"label":text}))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if !links.is_empty() {
            row["method_links"] = json!(links)
        }
    }
    Ok(())
}

// A new turn reading an old answer must get its scoped correction too.
// Never copy another consumer's history out of the combined notice.
pub(crate) fn annotate(db: &Connection, seq: i64, item: &mut Value) -> Result<()> {
    let mut q=db.prepare_cached("SELECT i.kind,i.detail FROM method_impact i JOIN history_turns t ON t.seq=i.turn AND NOT t.stale
        JOIN history_turns r ON r.seq=i.output AND NOT r.stale
        JOIN history_turns s ON s.seq=?1 AND NOT s.stale AND t.origin=s.origin
        WHERE (i.turn=?1 OR i.linked=?1) AND i.kind!='unchanged'
         AND t.room NOT IN (SELECT room FROM local_context) AND s.room NOT IN (SELECT room FROM local_context)
        ORDER BY i.id DESC LIMIT 3")?;
    let impacts = q
        .query_map([seq], |r| {
            Ok(json!({"kind":r.get::<_,String>(0)?,"review":r.get::<_,String>(1)?}))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if !impacts.is_empty() {
        item["later_recheck"] = json!(impacts)
    }
    Ok(())
}
