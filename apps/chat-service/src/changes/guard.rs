//! Cheap, deterministic checks run before admitting a new effect. They can
//! put a step on hold. A guess can never clear an existing hold or add scope.
use super::*;

pub(super) fn current(db: &Connection) -> Result<i64> {
    Ok(db
        .prepare_cached("SELECT revision FROM changes_latest")?
        .query_row([], |r| r.get(0))?)
}

fn has(text: &str, terms: &[&str]) -> bool {
    terms.iter().any(|s| text.contains(s))
}

// Only a clear, targeted stop gets an immediate interlock. A plan, an
// example, a progress question or a suggested alternative stays advisory.
// Model interpretation of otherwise ambiguous prose is a separate input.
pub(super) fn impact(task: &str, message: &str) -> Option<&'static str> {
    let m = message.trim().to_lowercase();
    if m.is_empty()
        || has(
            &m,
            &[
                "也许",
                "或许",
                "是不是",
                "要不要",
                "如果",
                "假如",
                "举个例子",
                "比如说",
                "可以考虑",
                "有空",
                "以后",
                "先讨论",
                "备选",
                "进度怎么样",
                "做到哪",
                "多久了",
                "不要停",
                "不用停",
                "别停",
                "不用暂停",
                "不停",
                "不暂停",
                "不用改",
                "无需改",
                "might ",
                "maybe ",
                "what if ",
                "how far",
                "don't stop",
                "do not stop",
            ],
        )
        || m.ends_with(['？', '?'])
    {
        return None;
    }
    let stop = has(
        &m,
        &[
            "停一下",
            "先停",
            "都停",
            "全停",
            "全部停",
            "停掉",
            "停止",
            "暂停",
            "停下",
            "先别做",
            "先别动",
            "不再做",
            "取消",
            "不要做",
            "别再",
            "stop ",
            "pause ",
            "cancel ",
        ],
    );
    let change = has(
        &m,
        &[
            "改成",
            "改为",
            "换成",
            "为准",
            "不对",
            "弄错",
            "说错",
            "只用",
            "不要用",
            "作废",
            "更正",
            "推翻",
            "撤回",
            "改用",
            "纠正",
            "instead",
            "replace ",
            "only use ",
        ],
    );
    if !stop && !change {
        return Some("uncertain");
    }
    let all = has(
        &m,
        &[
            "整个项目",
            "所有工作",
            "全部工作",
            "所有任务",
            "全部任务",
            "everything",
            "all tasks",
        ],
    );
    let mut subject = m;
    for verb in [
        "全部", "所有", "整个", "请把", "先把", "不要", "这个", "一下", "帮我", "停止", "暂停",
        "改成", "改为", "任务", "工作", "stop", "cancel", "pause", "all ",
    ] {
        subject = subject.replace(verb, " ");
    }
    let relevant = context::overlaps(task, &subject);
    if stop && (all || relevant) {
        Some("hold")
    } else if change && relevant {
        Some("revised")
    } else {
        Some("uncertain")
    }
}

struct Event {
    id: i64,
    source: i64,
    kind: String,
    reference: i64,
    room: i64,
}

fn uses(db: &Connection, turn: i64, source: i64) -> Result<bool> {
    if source == turn {
        return Ok(true);
    }
    Ok(db.prepare_cached(
      "WITH RECURSIVE lineage(id) AS (
          VALUES(?1) UNION SELECT c.source FROM context_links c JOIN lineage l ON c.turn=l.id)
       SELECT EXISTS(SELECT 1 FROM lineage l WHERE l.id=?2 OR
        EXISTS(SELECT 1 FROM prior_reads p WHERE p.turn=l.id AND p.source=?2)
        OR EXISTS(SELECT 1 FROM change_inputs i WHERE i.turn=l.id AND i.source=?2 AND i.kind='turn'))")?
        .query_row([turn,source],|r|r.get(0))?)
}

fn new_file(db: &Connection, turn: i64, selection: i64) -> Result<bool> {
    Ok(db.prepare_cached(
       "SELECT EXISTS(SELECT 1 FROM assets picked JOIN assets used
         ON used.project=picked.project AND used.name=picked.name AND used.id!=picked.id AND used.room IS NULL
         WHERE picked.id=?1 AND
         NOT EXISTS(SELECT 1 FROM material_pins p JOIN turns t ON p.room=t.room
                    WHERE p.asset=used.id AND t.seq=?2) AND
         (EXISTS(SELECT 1 FROM change_inputs i WHERE i.kind='asset' AND i.source=used.id AND i.turn=?2)
         OR EXISTS(SELECT 1 FROM lab_inputs l JOIN experiments e ON e.id=l.experiment WHERE l.asset=used.id AND e.turn=?2)
         OR EXISTS(SELECT 1 FROM calculation_inputs i JOIN calculations c ON c.id=i.run
                    WHERE i.asset=used.id AND c.turn=?2)))")?.query_row([selection,turn],|r|r.get(0))?)
}

fn evaluate(
    db: &Connection,
    turn: i64,
    room: i64,
    task: &str,
    e: &Event,
    save: bool,
) -> Result<Option<&'static str>> {
    match e.kind.as_str() {
        "review" if uses(db, turn, e.source)? => {
            // Re-evaluate the newest state of just the node the user changed.
            // Different nodes and later revisions have independent lifetimes.
            if save {
                db.prepare_cached("UPDATE change_alerts SET level='superseded' WHERE turn=?1 AND event IN(
                SELECT c.event FROM change_stream c JOIN history_reviews old ON c.kind='review' AND c.ref=old.id
                 JOIN history_reviews changed ON changed.id=?2 AND old.node=changed.node AND old.id<changed.id)")?
                .execute([turn,e.reference])?;
            }
            let live = db
                .prepare_cached(
                    "SELECT EXISTS(SELECT 1 FROM history_current n WHERE n.revision=?1
                AND (n.split OR n.correction!=0 OR n.adopted))",
                )?
                .query_row([e.reference], |r| r.get::<_, bool>(0))?;
            Ok(live.then_some("revised"))
        }
        "selection" if (e.room == 0 || e.room == room) && new_file(db, turn, e.reference)? => {
            Ok(Some("input"))
        }
        "preference" if e.source != turn && (e.room == room || uses(db, turn, e.source)?) => {
            Ok(Some("revised"))
        }
        "flag" if e.reference == turn => Ok(Some("question")),
        "message" | "queued" if e.source != turn && e.room != room => {
            let message: Option<String> = if e.kind == "queued" {
                db.prepare_cached("SELECT substr(w.body,1,6000) FROM waiting w JOIN rooms r ON r.id=w.room WHERE w.id=?1 AND r.folder='inbox'")?
                    .query_row([e.reference],|r|r.get(0)).optional()?
            } else {
                db.prepare_cached("SELECT substr(t.prompt,1,6000) FROM history_turns h JOIN turns t ON t.seq=h.seq
                    WHERE h.seq=?1 AND h.origin=h.project AND NOT h.stale")?
                    .query_row([e.source],|r|r.get(0)).optional()?
            };
            Ok(message.as_deref().and_then(|raw| impact(task, raw)))
        }
        _ => Ok(None),
    }
}

fn advance(db: &Connection, turn: i64, to: i64) -> Result<bool> {
    scan(db, turn, to, None)
}

// Some workers can observe the message in the short gap before the main
// loop. Evaluate the same predicate there, without mutating the room.
fn scan(db: &Connection, turn: i64, to: i64, probe: Option<bool>) -> Result<bool> {
    let row=db.prepare_cached("SELECT a.checked,a.project,a.room,substr(t.prompt,1,2400)||
      coalesce((SELECT group_concat(json_extract(e.plan,'$.title'),' ') FROM experiments e WHERE e.turn=a.turn AND json_valid(e.plan)),'')
      ||coalesce((SELECT group_concat(substr(s.scope,1,360),' ') FROM work_items w JOIN work_steps s ON s.item=w.id
          WHERE w.source=a.turn AND s.ended IS NULL),'')
      FROM change_steps a JOIN turns t ON t.seq=a.turn WHERE a.turn=? AND a.checked<?")?
       .query_row([turn,to],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,String>(3)?))).optional()?;
    let Some((from, project, room, task)) = row else {
        return Ok(false);
    };
    let mut stmt = db.prepare_cached(
        "SELECT event,source,kind,ref,room FROM change_stream
        WHERE project=? AND event>? AND event<=? AND kind!='answer' ORDER BY event",
    )?;
    let entries = stmt.query_map([project, from, to], |r| {
        Ok(Event {
            id: r.get(0)?,
            source: r.get(1)?,
            kind: r.get(2)?,
            reference: r.get(3)?,
            room: r.get(4)?,
        })
    })?;
    let mut changed = false;
    for item in entries {
        let e = item?;
        if let Some(mut level) = evaluate(db, turn, room, &task, &e, probe.is_none())? {
            if let Some(critical) = probe {
                if level != "uncertain" || critical {
                    return Ok(true);
                }
                continue;
            }
            if level=="uncertain" && db.prepare_cached("SELECT EXISTS(SELECT 1 FROM experiments WHERE turn=? AND json_valid(plan)
                     AND json_extract(plan,'$.bench.tool')='serial' AND state IN ('proposal','queued','running','paused'))")?
                     .query_row([turn],|r|r.get::<_,bool>(0))?{
                level="question";
            }
            changed|=db.prepare_cached("INSERT INTO change_alerts(turn,event,level) VALUES(?,?,?) ON CONFLICT DO NOTHING")?
                   .execute(params![turn,e.id,level])?>0 && level!="uncertain";
        }
    }
    if probe.is_some() {
        return Ok(false);
    }
    db.prepare_cached("UPDATE change_steps SET checked=? WHERE turn=? AND checked=?")?
        .execute([to, turn, from])?;
    if changed {
        db.prepare_cached("DELETE FROM bindings WHERE room=?")?
            .execute([room])?;
    }
    Ok(changed)
}

pub fn refresh(db: &Connection, seen: &mut i64) -> Result<Vec<i64>> {
    let latest = current(db)?;
    if *seen == latest {
        return Ok(Vec::new());
    }
    let tx = db.unchecked_transaction()?;
    let mut list = vec![];
    {
        let mut stmt=tx.prepare_cached("SELECT a.turn,a.room FROM change_targets g JOIN change_steps a ON a.turn=g.turn WHERE a.checked<?")?;
        let steps = stmt
            .query_map([latest], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (turn, room) in steps {
            if advance(&tx, turn, latest)? {
                list.push(room)
            }
        }
    }
    tx.commit()?;
    *seen = latest;
    Ok(list)
}

// Used on the service loop, including within the same transaction as the
// action. Re-read the gap even if an earlier UI or model already checked it.
pub fn check(db: &Connection, turn: i64, critical: bool) -> Result<bool> {
    if turn <= 0 {
        return Ok(true);
    }
    advance(db, turn, current(db)?)?;
    if critical {
        db.prepare_cached("UPDATE change_alerts SET level='question' WHERE turn=? AND dismissed=0 AND level='uncertain'")?.execute([turn])?;
    }
    allowed(db, turn, critical)
}

// Worker connections are read-only. A newer unchecked event means the
// service needs to settle that event before an outside effect can be sent.
pub fn allowed(db: &Connection, turn: i64, critical: bool) -> Result<bool> {
    let held=db.prepare_cached("SELECT EXISTS(SELECT 1 FROM change_steps a WHERE a.turn=?1 AND
       (a.stale OR EXISTS(SELECT 1 FROM change_holds h WHERE h.turn=a.turn AND (h.level!='uncertain' OR ?2))))")?
       .query_row(params![turn,critical],|r|r.get::<_,bool>(0))?;
    Ok(!held && !scan(db, turn, current(db)?, Some(critical))?)
}
