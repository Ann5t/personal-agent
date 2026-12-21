//! Combine the latest operator-run comparison with observed use. A lab result
//! never widens scope by itself and is invalid after a conflicting decision.
use super::*;

pub(super) fn evidence(db: &Connection, id: i64) -> Result<Value> {
    let actual = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM method_reviews v
        JOIN method_turns u ON u.note=v.note AND u.turn=v.turn
        JOIN turns t ON t.seq=v.turn JOIN rooms r ON r.id=t.room
        JOIN available_methods m ON m.id=v.note AND m.project=r.project
        WHERE v.note=? AND v.feedback='good' AND t.state='complete' AND r.folder='inbox'
        AND u.opened IS NOT NULL AND u.applied IS NOT NULL
        AND NOT EXISTS(SELECT 1 FROM stale_personal WHERE turn=t.seq)
        AND NOT EXISTS(SELECT 1 FROM change_steps s WHERE s.turn IN (t.seq,m.turn) AND (s.stale OR s.late))
        AND (t.room=m.room OR t.room NOT IN (SELECT room FROM local_context))
        AND NOT EXISTS(SELECT 1 FROM project_folders WHERE room=t.room)
        AND NOT EXISTS(SELECT 1 FROM method_reviews b WHERE b.note=v.note
            AND b.revision>v.revision AND b.feedback IN ('wrong','failed','missed','regression')))",
        [id],
        |r| r.get::<_, bool>(0),
    )?;
    let result = db.query_row(
        "SELECT e.id,e.held,e.improved,e.errors,e.receipt,e.summary,
         (e.fingerprint=m.fingerprint AND e.version=m.version AND e.service=?2 AND e.model=?3),
         datetime(e.created,'unixepoch','localtime')
         FROM method_exams e JOIN available_methods m ON m.id=e.note
         WHERE e.note=?1 ORDER BY e.id DESC LIMIT 1", params![id,env!("CARGO_PKG_VERSION"),crate::MODEL],
        |r| {
            let held=r.get::<_,i64>(1)?;
            let improved=r.get::<_,i64>(2)?;
            let errors=r.get::<_,i64>(3)?;
            let current=r.get::<_,bool>(6)?;
            let qualified=current && held>=3 && (1..=held).contains(&improved) && errors==0;
            let totals=serde_json::from_str::<Value>(&r.get::<_,String>(5)?).unwrap_or_default();
            Ok(json!({"id":r.get::<_,i64>(0)?,"held":held,"improved":improved,"errors":errors,
                "receipt":r.get::<_,String>(4)?,"summary":totals,"stamp":r.get::<_,String>(7)?,
                "current":current,"qualified":qualified,"feedback":actual,"eligible":qualified && actual}))
        }).optional()?;
    let mut result = result.unwrap_or_else(|| json!({"feedback":actual,"eligible":false}));
    if db.query_row("SELECT EXISTS(SELECT 1 FROM route_notes n JOIN local_context c ON c.room=n.room WHERE n.id=?)",[id],|r|r.get::<_,bool>(0))?{
        result["localOnly"]=json!(true);
        result["eligible"]=json!(false);
    }
    Ok(result)
}

pub(super) fn eligible(db: &Connection, id: i64) -> Result<bool> {
    Ok(evidence(db, id)?["eligible"] == true)
}
