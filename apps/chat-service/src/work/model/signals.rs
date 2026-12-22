//! Routing hints can invite a read, never permission to act.
use super::*;
use std::collections::HashSet;

pub(super) fn collect(db: &Connection) -> Result<()> {
    if !db
        .prepare_cached("SELECT EXISTS(SELECT 1 FROM work_signals)")?
        .query_row([], |r| r.get::<_, bool>(0))?
    {
        return Ok(());
    }
    let tx = crate::store::immediate(db)?;
    let turns = tx
        .prepare_cached("SELECT turn FROM work_signals ORDER BY turn LIMIT 24")?
        .query_map([], |r| r.get::<_, i64>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for turn in turns {
        route(&tx, turn)?;
        tx.execute("DELETE FROM work_signals WHERE turn=?", [turn])?;
    }
    tx.commit()?;
    Ok(())
}

fn route(db: &Connection, turn: i64) -> Result<()> {
    let Some((project, text)) = db
        .prepare_cached(
            "SELECT r.project,t.prompt FROM turns t
        JOIN rooms r ON r.id=t.room AND r.folder='inbox'
        JOIN follows f ON f.project=r.project AND f.allowed=1
        JOIN turn_trace u ON u.turn=t.seq WHERE t.seq=? AND t.state='complete'
        AND NOT EXISTS(SELECT 1 FROM local_context WHERE room=t.room)
        AND NOT EXISTS(SELECT 1 FROM discoveries WHERE room=t.room)
        AND NOT EXISTS(SELECT 1 FROM stale_personal WHERE turn=t.seq)
        AND NOT EXISTS(SELECT 1 FROM work_blocked WHERE turn=t.seq)",
        )?
        .query_row([turn], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })
        .optional()?
    else {
        return Ok(());
    };
    if speech::command(&text).is_some() {
        return Ok(());
    }
    let keys = crate::changes::keys(&text)
        .into_iter()
        .collect::<HashSet<_>>();
    if keys.is_empty() {
        return Ok(());
    }
    let signature = discovery::branches::key(&text);
    let mut q=db.prepare_cached("SELECT w.id,w.source,t.reply,EXISTS(SELECT 1 FROM prior_reads p
        WHERE p.turn=?2 AND (p.source=w.source OR p.source IN (SELECT source FROM prior_reads WHERE turn=w.source)))
        FROM work_visible w JOIN turns t ON t.seq=w.source
        WHERE w.watching=1 AND w.project=?1 AND w.source<?2 AND NOT EXISTS(
           SELECT 1 FROM work_clues c WHERE c.item=w.id AND c.signature=?3)")?;
    let mut rows = q.query(params![project, turn, signature])?;
    while let Some(r) = rows.next()? {
        let (item, source) = (r.get::<_, i64>(0)?, r.get::<_, i64>(1)?);
        let matches = |s: &str| {
            let terms = crate::changes::keys(s);
            let count = terms.iter().filter(|v| keys.contains(v)).take(2).count();
            count >= 2 || (count > 0 && terms.len().min(keys.len()) == 1)
        };
        let finding = r.get_ref(2)?.as_str()?;
        let mut related = r.get::<_, bool>(3)? || matches(finding);
        if !related {
            let mut original = db.prepare_cached(
                "SELECT t.prompt FROM prior_reads p
                JOIN turns t ON t.seq=p.source JOIN rooms r ON t.room=r.id
                WHERE p.turn=? AND r.project=? AND r.folder='inbox'
                AND NOT EXISTS(SELECT 1 FROM local_context WHERE room=t.room)
                AND NOT EXISTS(SELECT 1 FROM stale_personal WHERE turn=t.seq)",
            )?;
            let mut origins = original.query([source, project])?;
            while let Some(o) = origins.next()? {
                if matches(o.get_ref(0)?.as_str()?) {
                    related = true;
                    break;
                }
            }
        }
        if related && !crate::changes::stopped_since(db, project, source, finding)? {
            db.execute(
                "INSERT OR IGNORE INTO work_clues(item,turn,signature) VALUES(?,?,?)",
                params![item, turn, signature],
            )?;
        }
    }
    Ok(())
}
