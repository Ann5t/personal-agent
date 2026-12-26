//! Cheap, deterministic checks run before admitting a new effect. They can
//! put a step on hold. A guess can never clear an existing hold or add scope.
use super::*;

pub(crate) fn current(db: &Connection) -> Result<i64> {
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
pub(crate) fn impact(task: &str, message: &str) -> Option<&'static str> {
    let message = message.trim().to_lowercase();
    let mut result = None;
    let mut conditional = false;
    let mut quoted = None;
    let mut words = String::new();
    let mut start = 0;
    let mut topic = "";
    for (pos, c) in message.char_indices().chain([(message.len(), '\n')]) {
        // Only unquoted words can give an instruction. Keep the original
        // subject so that e.g. 暂停「光路」 still names the right step.
        if pos < message.len() {
            if let Some(end) = quoted {
                if c == end {
                    quoted = None;
                }
                continue;
            }
            quoted = match c {
                '“' => Some('”'),
                '‘' => Some('’'),
                '「' => Some('」'),
                '『' => Some('』'),
                '"' | '`' => Some(c),
                '\'' if !words.ends_with(|ch: char| ch.is_ascii_alphanumeric()) => Some(c),
                _ => None,
            };
            if quoted.is_some() {
                words.push(' ');
                continue;
            }
            if !matches!(
                c,
                '，' | ',' | '。' | '.' | '！' | '!' | '？' | '?' | '；' | ';' | '\n'
            ) {
                words.push(c);
                continue;
            }
        }
        // A condition or example can introduce the next comma clause.
        conditional |= has(&words, &["如果", "假如", "举个例子", "比如说", "what if "]);
        let question = matches!(c, '？' | '?');
        if !conditional && !question {
            let raw = message[start..pos].trim();
            match clause_impact(task, words.trim(), raw, topic) {
                Some("hold") => return Some("hold"),
                Some("revised") => result = Some("revised"),
                Some("uncertain") => topic = raw,
                _ => (),
            }
        }
        if !matches!(c, '，' | ',') {
            // A leading topic can belong to a question ("光路，做到哪了？").
            // Only keep unresolved text for critical checks after the sentence.
            if !topic.is_empty() && !question {
                result.get_or_insert("uncertain");
            }
            topic = "";
            conditional = false;
        }
        words.clear();
        start = pos + c.len_utf8();
    }
    result
}

fn clause_impact(task: &str, m: &str, raw: &str, topic: &str) -> Option<&'static str> {
    if m.is_empty()
        || has(
            m,
            &[
                "也许",
                "或许",
                "是不是",
                "要不要",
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
                "不要暂停",
                "别暂停",
                "不用暂停",
                "不要取消",
                "别取消",
                "不停",
                "不暂停",
                "不用改",
                "无需改",
                "不要改",
                "别改成",
                "might ",
                "maybe ",
                "how far",
                "don't stop",
                "do not stop",
                "don't pause",
                "do not pause",
                "don't cancel",
                "do not cancel",
            ],
        )
        || m.ends_with('吗')
    {
        return None;
    }
    let stop = has(
        m,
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
        m,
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
        if m != raw && has(m, &["解释", "意思", "引用", "原话", "例子", "翻译"]) {
            return None;
        }
        return Some("uncertain");
    }
    // Only a bare imperative borrows a topic ("光路，先停").
    let use_topic = !topic.is_empty()
        && m == raw
        && matches!(
            m,
            "先停" | "暂停" | "停止" | "先暂停" | "停一下" | "先停一下" | "取消"
        );
    let all = has(
        if use_topic { topic } else { m },
        &[
            "整个项目",
            "所有工作",
            "全部工作",
            "所有任务",
            "所有实验",
            "全部实验",
            "全部任务",
            "everything",
            "all tasks",
        ],
    );
    let mut subject = if use_topic { topic } else { raw }.to_owned();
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
        "method_error" if uses(db, turn, e.source)? => Ok(Some("revised")),
        // The original comparison can still receive an approved public
        // search. Work relying on that comparison needs a fresh decision.
        "supply" if (turn != e.source || room == 0) && uses(db, turn, e.source)? => {
            Ok(Some("revised"))
        }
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
                    "SELECT EXISTS(SELECT 1 FROM history_reviews r JOIN history_current n
                 ON n.node=r.node AND n.revision=r.id WHERE r.id=?1
                 AND (n.split OR n.correction!=0 OR (n.adopted AND NOT (n.seq=?2 AND n.kind='proposal'))))",
                )?
                .query_row([e.reference,turn], |r| r.get::<_, bool>(0))?;
            Ok(live.then_some("revised"))
        }
        "selection" if (e.room == 0 || e.room == room) && new_file(db, turn, e.reference)? => {
            Ok(Some("input"))
        }
        "preference" if e.source != turn && (e.room == room || uses(db, turn, e.source)?) => {
            Ok(Some("revised"))
        }
        "correction" if e.source != turn => {
            let topic = db
                .prepare_cached(
                    "SELECT c.topic FROM current_corrections c JOIN change_steps w ON w.turn=?1
                 WHERE c.event=?2 AND NOT w.isolated AND c.project=w.project
                 AND (c.project>0 OR c.room=w.room)
                 AND w.room NOT IN (SELECT room FROM local_context)",
                )?
                .query_row([turn, e.id], |r| r.get::<_, String>(0))
                .optional()?;
            // A topic can request review of an existing dependency, never
            // consent to a new action. Do not block on shared filler words.
            Ok(topic
                .filter(|label| label.chars().count() >= 2 && task.to_lowercase().contains(label))
                .map(|_| "revised"))
        }
        "flag" if e.reference == turn => Ok(Some("question")),
        "message" | "queued" if e.source != turn => {
            let message: Option<String> = if e.kind == "queued" {
                db.prepare_cached("SELECT w.body FROM waiting w JOIN rooms r ON r.id=w.room WHERE w.id=?1 AND r.folder='inbox'")?
                    .query_row([e.reference],|r|r.get(0)).optional()?
            } else {
                db.prepare_cached(
                    "SELECT t.prompt FROM history_turns h JOIN turns t ON t.seq=h.seq
                    WHERE h.seq=?1 AND h.origin=h.project AND NOT h.stale",
                )?
                .query_row([e.source], |r| r.get(0))
                .optional()?
            };
            Ok(message
                .as_deref()
                .and_then(|raw| match crate::work::speech::command(raw) {
                    Some("status") => None,
                    Some("stop" | "stop_branch") if e.room == room => Some("hold"),
                    _ => impact(task, raw).filter(|level| e.room != room || *level != "uncertain"),
                }))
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
    // Another connection may still be writing. The next service tick retries
    // the same range, and allowed() checks it independently before dispatch.
    match refresh_once(db, seen) {
        Err(error)
            if error
                .downcast_ref::<rusqlite::Error>()
                .and_then(rusqlite::Error::sqlite_error_code)
                == Some(rusqlite::ErrorCode::DatabaseBusy) =>
        {
            Ok(Vec::new())
        }
        result => result,
    }
}

fn refresh_once(db: &Connection, seen: &mut i64) -> Result<Vec<i64>> {
    let latest = current(db)?;
    if *seen == latest {
        return Ok(Vec::new());
    }
    let tx = crate::store::immediate(db)?;
    let mut list = vec![];
    {
        let mut stmt=tx.prepare_cached("SELECT a.turn,a.room FROM change_targets g JOIN change_steps a ON a.turn=g.turn WHERE a.checked<?")?;
        let steps = stmt
            .query_map([latest], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut automatic=tx.prepare_cached("SELECT id FROM experiments WHERE turn=0 AND state IN ('queued','running') AND checked<?")?;
        let experiments = automatic
            .query_map([latest], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for id in experiments {
            automatic_ok(&tx, id, true)?;
        }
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
// The owner sees the new constraint before approving the exact, generic
// query it caused. That one informational message no longer needs a second
// approval for this lookup. Never dismiss it for the underlying work.
pub(crate) fn check_lookup(db: &Connection, turn: i64, query: i64) -> Result<bool> {
    let source = db
        .query_row(
            "SELECT b.source FROM build_requests q JOIN build_visible b
        ON q.note=b.note AND q.stamp=b.stamp AND q.check_id=b.lookup
        WHERE q.id=? AND b.turn=? AND b.state='source' AND b.source IS NOT NULL",
            [query, turn],
            |r| r.get::<_, i64>(0),
        )
        .optional()?;
    if let Some(source) = source {
        advance(db, turn, current(db)?)?;
        if db.query_row(
            "SELECT EXISTS(SELECT 1 FROM change_steps a WHERE a.turn=?1
             AND NOT a.stale AND NOT a.late AND NOT EXISTS(SELECT 1 FROM change_holds h
             JOIN change_stream m ON m.event=h.event WHERE h.turn=a.turn AND NOT
             (h.level='uncertain' AND m.kind='message' AND m.source=?2)))",
            [turn, source],
            |r| r.get::<_, bool>(0),
        )? {
            return Ok(true);
        }
    }
    check(db, turn, true)
}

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

// Automatic trials have no chat turn. Track each experiment independently so
// that neither its project nor its evidence can leak to another turn=0 plan.
pub(crate) fn automatic_ok(db: &Connection, experiment: i64, save: bool) -> Result<bool> {
    let to = current(db)?;
    let source=db.prepare_cached("SELECT checked,project,coalesce(json_extract(plan,'$.title'),'')||' '||coalesce(json_extract(plan,'$.question'),'')
        FROM experiments WHERE id=? AND turn=0 AND checked<? AND state IN ('queued','running','paused')")?
        .query_row([experiment,to], |r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,String>(2)?))).optional()?;
    let Some((from, project, title)) = source else {
        return Ok(true);
    };
    let mut q=db.prepare_cached("SELECT event,source,kind,ref,room FROM change_stream
       WHERE project=?1 AND event>?2 AND event<=?3 AND
        (kind IN ('message','queued') OR (kind IN ('review','preference','method_error','supply') AND EXISTS(
          SELECT 1 FROM lab_sources s WHERE s.experiment=?4 AND s.turn=change_stream.source))) ORDER BY event")?;
    let mut events = q.query([project, from, to, experiment])?;
    let mut ok = true;
    while let Some(r) = events.next()? {
        let e = Event {
            id: r.get(0)?,
            source: r.get(1)?,
            kind: r.get(2)?,
            reference: r.get(3)?,
            room: r.get(4)?,
        };
        // A queued instruction has source=0. Give it a distinct consumer.
        let consumer = if matches!(e.kind.as_str(), "review" | "method_error" | "supply") {
            e.source
        } else {
            -experiment
        };
        let level = evaluate(db, consumer, 0, &title, &e, false)?;
        if matches!(level, Some("hold" | "revised" | "question")) || e.kind == "preference" {
            ok = false;
            break;
        }
    }
    if save {
        db.prepare_cached("UPDATE experiments SET checked=? WHERE id=? AND checked=?")?
            .execute([to, experiment, from])?;
        if !ok {
            db.execute("UPDATE experiments SET state='paused',reason='项目要求或实验依据有变动，请核对后再继续',control=control+1,rev=rev+1 WHERE id=?",[experiment])?;
        }
    }
    Ok(ok)
}
