//! Date changes are owner messages about an existing assignment. They do not
//! create work or edit a manuscript. Resolve relative words once at the source.
use super::*;
use inputs::Task;

const MOVES: &[&str] = &[
    "提前到",
    "提前至",
    "提前为",
    "推迟到",
    "推迟至",
    "延后到",
    "延后至",
    "延期到",
    "延期至",
    "延至",
    "改期到",
    "改期至",
    "改到",
    "改至",
    "改为",
    "调整为",
    "调整到",
    "调整至",
];

pub(super) fn date_message(msg: &str) -> bool {
    msg.contains('考')
        && (exam_day(msg).is_some()
            || MOVES.iter().any(|m| {
                msg.split_once(m)
                    .is_some_and(|(_, rhs)| day(rhs.trim_start()).is_some())
            }))
}

// A question or a negative statement can mention a date without granting
// permission to write. Only parse() below can authorize a schedule change.
pub(super) fn mentions_date(s: &str) -> bool {
    s.contains('考')
        && (date_message(s)
            || s.char_indices().any(|(i, _)| {
                let rest = &s[i..];
                day(rest).is_some_and(|d| {
                    let tail = rest[d.len()..].trim_start();
                    let tail = tail.strip_prefix(['才', '就', '不']).unwrap_or(tail);
                    tail.starts_with('考') || tail.starts_with("开考")
                })
            }))
}

fn day(s: &str) -> Option<&str> {
    if let Some(iso) = s.get(..10)
        && iso.is_ascii()
        && iso.as_bytes()[4] == b'-'
        && iso.as_bytes()[7] == b'-'
        && iso
            .bytes()
            .enumerate()
            .all(|(i, b)| matches!(i, 4 | 7) || b.is_ascii_digit())
    {
        return Some(iso);
    }
    if let Some(d) = ["今天", "明天", "后天"]
        .into_iter()
        .find(|d| s.starts_with(d))
    {
        return Some(d);
    }
    let rest = s.strip_prefix(['本', '这', '下']).unwrap_or(s);
    let rest = rest
        .strip_prefix("星期")
        .or_else(|| rest.strip_prefix('周'))?;
    let c = rest.chars().next()?;
    "一二三四五六日天"
        .contains(c)
        .then(|| &s[..s.len() - rest.len() + c.len_utf8()])
}

struct Move<'a> {
    prefix: &'a str,
    verb: &'a str,
    day: &'a str,
    time: &'a str,
    from: Option<&'a str>,
}

// Recognise the *whole* time predicate. A date inside a question, a
// description of a different exam, or a file-delivery clause is not enough.
fn exam_day(msg: &str) -> Option<&str> {
    let s = msg.trim().trim_end_matches(['。', '！', '!', '.']);
    let s = s.strip_suffix('了').unwrap_or(s);
    let s = s
        .strip_suffix("考试")
        .or_else(|| s.strip_suffix("开考"))
        .or_else(|| s.strip_suffix('考'))?;
    let s = s.strip_suffix(['才', '就']).unwrap_or(s).trim();
    let clause = if let Some((intro, clause)) = s.split_once(['，', ',', '：', ':', '。']) {
        if !unqualified(intro.trim()) {
            return None;
        }
        clause.trim()
    } else {
        s
    };
    let date = clause.strip_prefix('是').unwrap_or(clause).trim();
    day(date).filter(|d| *d == date)
}

// Only a first-person correction or a checked source can precede an
// unqualified date. Never discard an arbitrary subject or modal clause.
fn source_or_correction(intro: &str) -> bool {
    let s = intro.strip_prefix('我').unwrap_or(intro);
    let s = ["刚才", "刚刚", "刚"]
        .iter()
        .find_map(|p| s.strip_prefix(p))
        .unwrap_or(s);
    if let Some(stem) = s.trim_end_matches('了').strip_suffix('错') {
        return matches!(stem, "记" | "看" | "说" | "听" | "写" | "弄" | "搞" | "算");
    }
    ["看", "查", "收到", "确认", "核对"].iter().any(|verb| {
        s.strip_prefix(verb).is_some_and(|rest| {
            matches!(
                rest.trim_start_matches(['了', '过', '到']),
                "群里"
                    | "班群"
                    | "群消息"
                    | "群通知"
                    | "通知"
                    | "课表"
                    | "考试安排"
                    | "时间表"
                    | "教务系统"
            )
        })
    })
}

fn parse(msg: &str) -> Option<Move<'_>> {
    if limits::historical(msg, "")
        || any(
            msg,
            &[
                "?",
                "？",
                "吗",
                "猜",
                "如果",
                "或许",
                "可能",
                "听说",
                "据说",
                "传闻",
                "别的班",
                "其他班",
                "隔壁班",
                "不确定",
                "假设",
                "假如",
                "示例",
                "模拟通知",
                "演示",
                "引用",
                "原话",
                "作废",
                "未确认",
                "暂定",
                "待定",
                "好像",
                "不一定",
                "说不定",
                "要是",
                "会不会",
                "是不是",
                "之前的通知",
                "早先",
                "转述",
                "并非",
                "不是",
                "没有",
                "别改",
                "不要",
                "取消",
                "非正式",
                "不改",
                "原来的通知",
                "开玩笑",
                "据传",
                "“",
                "「",
                "\"",
            ],
        )
    {
        return None;
    }
    let mut markers = MOVES.iter().flat_map(|m| msg.match_indices(m));
    let Some((idx, verb)) = markers.next() else {
        return Some(Move {
            prefix: "",
            verb: "",
            day: exam_day(msg)?,
            time: "",
            from: None,
        });
    };
    if markers.next().is_some() {
        return None;
    }
    let prefix = msg[..idx].trim_end();
    let target = msg[idx + verb.len()..].trim_start();
    let d = day(target)?;
    let tail = target[d.len()..]
        .trim()
        .trim_end_matches(['。', '！', '!', '.']);
    let (prefix, subject) = match prefix.rsplit_once("考试") {
        Some((p, s))
            if matches!(
                s,
                "" | "时间"
                    | "日期"
                    | "已"
                    | "已经"
                    | "时间已"
                    | "时间已经"
                    | "确定"
                    | "正式"
                    | "现"
                    | "结束时间"
            ) || s
                .strip_prefix('从')
                .is_some_and(|from| day(from) == Some(from)) =>
        {
            (p, s)
        }
        None if matches!(tail, "考" | "考试" | "考了" | "开考" | "考试了") => {
            (prefix, "")
        }
        _ => return None,
    };
    let time = if subject == "结束时间" || tail.ends_with("结束") {
        tail.trim_end_matches("结束")
            .trim()
            .trim_start_matches(['，', ','])
            .trim()
    } else {
        if !matches!(
            tail,
            "" | "了" | "进行" | "举行" | "考试" | "考" | "开考" | "考了" | "考试了"
        ) {
            return None;
        }
        ""
    };
    if !time.is_empty() && !time.contains([':', '：']) {
        return None;
    }
    Some(Move {
        prefix: if unqualified(prefix) { "" } else { prefix },
        verb,
        day: d,
        time,
        from: subject.strip_prefix('从'),
    })
}

fn matches_exam(t: &Task, room: i64, prefix: &str) -> bool {
    if !any(&t.request, &["考场", "考试", "开卷", "期末考"]) {
        return false;
    }
    if prefix.is_empty() {
        return t.room == room;
    }
    let class = limits::class(&t.request);
    if (t.room != room || limits::class(prefix).is_some()) && limits::class(prefix) != class {
        return false;
    }
    let plain = fold(prefix);
    t.needs[0].iter().all(|term| plain.contains(&fold(term)))
}

fn unqualified(prefix: &str) -> bool {
    let pre = prefix.trim_end_matches(['，', ',', '：', ':']).trim_end();
    source_or_correction(pre)
        || matches!(
            pre,
            "" | "这次"
                | "我的"
                | "老师通知"
                | "老师正式通知"
                | "老师刚说"
                | "老师说"
                | "刚发通知"
                | "正式通知"
                | "刚接到通知"
                | "刚收到通知"
                | "老师刚通知"
                | "老师确认"
                | "老师确认了"
                | "不对"
        )
}

// Omitted subjects are local to the conversation. Count all eligible exams
// before checking turn order so a late message cannot pick a different one.
fn candidates(db: &Connection, room: i64, seq: i64, prefix: &str) -> Result<Vec<(Task, i64)>> {
    let rows = db
        .prepare_cached(
            "SELECT id,deadline FROM eligible_document_tasks WHERE kind='use'
         AND project=(SELECT project FROM rooms WHERE id=?1) AND (room=?1 OR (project>0 AND ?2))
         AND origin<?3",
        )?
        .query_map(params![room, !prefix.is_empty(), seq], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut found = Vec::new();
    for (id, old) in rows {
        if let Some(t) = Task::lookup(db, id, true)?
            && matches_exam(&t, room, prefix)
            && !t.stopped(db)?
        {
            found.push((t, old));
            if found.len() > 1 {
                break;
            }
        }
    }
    Ok(found)
}

// Pin the subject while accepting the message. Losing a second exam
// during a long reply must not turn an ambiguous date into a decision.
pub(crate) fn bind_date(db: &Connection, room: i64, seq: i64, msg: &str) -> Result<()> {
    if msg.contains('考') && matches!(parse(msg.trim()), Some(Move { prefix: "", .. })) {
        let task = match candidates(db, room, seq, "")?.as_slice() {
            [] => return Ok(()),
            [(t, _)] => t.id,
            _ => 0,
        };
        db.execute(
            "UPDATE request_files SET exam_task=? WHERE turn=?",
            [task, seq],
        )?;
    }
    Ok(())
}

pub(crate) fn date_context(db: &Connection, seq: i64, msg: &str) -> Result<Option<Value>> {
    if !msg.contains('考') {
        return Ok(None);
    }
    let task = db
        .prepare_cached(
            "SELECT exam_task FROM request_files WHERE turn=? AND exam_task IS NOT NULL",
        )?
        .query_row([seq], |r| r.get::<_, i64>(0))
        .optional()?;
    let instruction = match task {
        None if matches!(parse(msg.trim()), Some(Move { prefix: "", .. })) => {
            "本对话没有可确定的考试跟进，未调整期限。若需要改期，请先问清课程。不要声称已经改好或另建任务。"
        }
        None => return Ok(None),
        Some(0) => {
            "当前对话有多场考试，未调整跟进。请用户把课程、必要的班级和改到哪天放在一起说。不要猜测或修改文稿。"
        }
        Some(_) => {
            "本对话有一项相关的考试跟进。服务将在本轮结束时核对日期和权限。不要另建任务、改写正文或声称已办妥。"
        }
    };
    Ok(Some(json!({"type":"text","text":instruction})))
}

pub(crate) fn reschedule(db: &Connection, seq: i64) -> Result<()> {
    let Some((room, msg, created, through, exam_task)) = db
        .prepare_cached(
            "SELECT m.room,m.prompt,e.created,f.through,f.exam_task FROM schedule_messages m
        JOIN history_events e ON e.turn=m.seq AND e.kind='user' AND e.ref=m.seq
        JOIN request_files f ON f.turn=m.seq WHERE m.seq=? AND instr(m.prompt,'考')
        AND EXISTS (SELECT 1 FROM document_tasks w WHERE w.project=m.project AND w.kind='use'
         AND w.state IN ('open','running','check') AND w.origin<m.seq AND w.deadline>unixepoch())",
        )?
        .query_row([seq], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, Option<i64>>(4)?,
            ))
        })
        .optional()?
    else {
        return Ok(());
    };
    let Some(Move {
        verb,
        day,
        time,
        prefix,
        from,
    }) = parse(msg.trim())
    else {
        return Ok(());
    };
    let Ok((until, _)) = dates::resolve(db, &msg, &json!({"day":day,"time":time}), created) else {
        return Ok(());
    };
    let found = candidates(db, room, seq, prefix)?;
    let [(t, old)] = found.as_slice() else {
        return Ok(());
    };
    let old = *old;
    if (prefix.is_empty() && exam_task != Some(t.id))
        || t.schedule_source.is_some_and(|last| last >= seq)
    {
        return Ok(());
    }
    if let Some(from) = from {
        let Ok((before, _)) = dates::resolve(db, &msg, &json!({"day":from}), created) else {
            return Ok(());
        };
        if !db.query_row(
            "SELECT date(?1,'unixepoch','localtime')=date(?2,'unixepoch','localtime')",
            [before, old],
            |r| r.get::<_, bool>(0),
        )? {
            return Ok(());
        }
    }
    if old == until
        || verb.starts_with("提前") && until > old
        || (verb.starts_with('延') || verb.starts_with("推迟")) && until < old
    {
        return Ok(());
    }
    let label: String = db.query_row(
        "SELECT strftime('%Y-%m-%d %H:%M',?,'unixepoch','localtime')",
        [until],
        |r| r.get(0),
    )?;
    // Restating the day does not cancel an earlier, more precise cutoff.
    if time.is_empty() && label.starts_with(&t.end) {
        return Ok(());
    }
    // The service already holds its completion transaction. Both kinds share
    // the same bound, but a recording can still be useful after the date moves.
    db.execute(
        "UPDATE document_tasks SET deadline=?1,occasion=?2,schedule_source=?3,
      first_file=CASE WHEN kind='use' THEN max(first_file,?4) ELSE first_file END,
      state=CASE WHEN state='running' THEN 'open' ELSE state END,round=round+1,dirty=1,
      accepted=NULL,reason=CASE WHEN state='running' THEN '' ELSE reason END
      WHERE doc=?5 AND state IN ('open','running','check') AND deadline=?6 AND deadline>unixepoch()
      AND (id=?7 OR kind='wait')",
        params![until, label, seq, through, t.doc, old, t.id],
    )?;
    db.execute(
        "UPDATE document_runs SET state='interrupted' WHERE state IN ('preparing','sent')
        AND task IN (SELECT id FROM document_tasks WHERE doc=? AND schedule_source=?)",
        [t.doc, seq],
    )?;
    db.execute("DELETE FROM document_reads WHERE turn IN (SELECT -r.id FROM document_runs r
        JOIN document_tasks w ON w.id=r.task WHERE w.doc=? AND w.schedule_source=? AND r.state='interrupted')",[t.doc,seq])?;
    Ok(())
}
