//! Permission to mention a transferable lesson is distinct from permission
//! to apply it once. Neither exposes the original files, prompts or tools.
use super::*;
use crate::ingest::fold;

pub(super) fn portable(db: &Connection, id: i64) -> Result<Option<Value>> {
    let raw = db.query_row("SELECT body FROM method_defs WHERE note=?", [id], |r| {
        r.get::<_, String>(0)
    })?;
    let card = serde_json::from_str::<Value>(&raw)?;
    let mut out = json!({});
    let safe = |s: &str| {
        crate::personal::safe_text(s)
            && !s.contains(['[', ']', '\u{202d}', '\u{2066}', '\u{2067}', '\u{2068}'])
    };
    for k in [
        "name",
        "when",
        "principle",
        "verify",
        "exception",
        "counterexample",
    ] {
        if !card[k].as_str().is_some_and(safe) {
            return Ok(None);
        }
        out[k] = card[k].clone();
    }
    if !card["steps"]
        .as_array()
        .is_some_and(|ss| !ss.is_empty() && ss.iter().all(|v| v.as_str().is_some_and(safe)))
    {
        return Ok(None);
    }
    out["steps"] = card["steps"].clone();
    Ok(Some(out))
}
fn any(s: &str, keys: &[&str]) -> bool {
    keys.iter().any(|word| s.contains(word))
}
fn topic_card(body: &Value) -> bool {
    let label = format!("{} {}", body["name"], body["principle"]);
    any(&label, &["题型", "按题", "解题"]) && any(&label, &["目录", "索引", "查找", "查阅", "检索"])
}
fn hit(body: &Value, prompt: &str) -> Option<(String, bool, usize)> {
    let topic = topic_card(body);
    if topic
        && (any(
            prompt,
            &[
                "只按章节",
                "严格按",
                "必须按",
                "按教材章节提交",
                "照课本顺序",
                "不要索引",
                "不要目录",
                "不加索引",
                "闭卷",
                "不能带",
            ],
        ) || !any(
            prompt,
            &["资料", "速查", "复习", "索引", "开卷", "题型", "讲义"],
        ))
    {
        return None;
    }
    let terms = body["signals"].as_array()?;
    let mut matches: Vec<String> = terms
        .iter()
        .filter_map(Value::as_str)
        .map(fold)
        .filter(|w| w.chars().count() >= 2 && prompt.contains(w) && crate::personal::safe_text(w))
        .collect();
    if topic && any(prompt, &["开卷", "考场速查", "考试速查", "题型检索"]) {
        matches.insert(0, "考场查找资料".into());
    }
    matches.sort_by_key(|s| std::cmp::Reverse(s.chars().count()));
    let top = matches.first()?;
    if matches.len() == 1
        && matches!(
            top.as_str(),
            "需要"
                | "问题"
                | "资料"
                | "设计"
                | "整理"
                | "改进"
                | "开工"
                | "讲义"
                | "帮我"
                | "测试"
                | "使用"
        )
    {
        return None;
    }
    Some((top.clone(), topic, matches.len()))
}

// A quoted suggestion, an ASR question with no punctuation and a later
// retraction can all contain the same imperative. Account for every clause
// before allowing a scoped transfer, including what must stay unchanged.
fn single_index(message: &str) -> bool {
    let mut requested = false;
    let mut preserve = false;
    for (i, clause) in message.split(['，', ',', '。', '、']).enumerate() {
        match clause {
            "好" | "好的" | "可以" | "行" | "同意" if i == 0 => {}
            "正文按章节"
            | "正文还是按章节"
            | "保留章节顺序"
            | "正文不动"
            | "别动正文"
            | "保留正文"
                if !preserve =>
            {
                preserve = true
            }
            _ if !requested => {
                let clause = clause
                    .strip_prefix("但是")
                    .or_else(|| clause.strip_prefix('但'))
                    .unwrap_or(clause);
                let clause = clause.strip_prefix("这次").unwrap_or(clause);
                let clause = clause.strip_prefix('就').unwrap_or(clause);
                if !matches!(
                    clause,
                    "只加一张题型索引"
                        | "只加一页题型索引"
                        | "只加一页索引"
                        | "只加一张索引"
                        | "只加题型索引"
                        | "加一页题型索引"
                        | "加一张题型索引"
                ) {
                    return false;
                }
                requested = true;
            }
            _ => return false,
        }
    }
    requested
}

fn choice(message: &str, topic: bool) -> Option<&'static str> {
    let m = fold(message);
    let m = m.trim_end_matches(['。', '！', '!', '吧', '啊', '呀', '.']);
    if matches!(
        m,
        "可以"
            | "行"
            | "好"
            | "好的"
            | "没问题"
            | "按你说的来"
            | "好，按你说的来"
            | "行，那就按你说的来"
            | "用"
            | "同意"
            | "就用这个"
            | "试一下"
            | "这次可以"
            | "按这个来"
            | "可以用"
            | "就按上次的来"
            | "用上次的"
            | "按上次的来"
            | "yes"
            | "ok"
    ) {
        return Some("yes");
    }
    if matches!(
        m,
        "不用"
            | "不"
            | "不了"
            | "不要"
            | "不用了"
            | "不需要"
            | "别用"
            | "不采纳"
            | "这次不用"
            | "还是按原来的"
            | "no"
    ) {
        return Some("no");
    }
    if topic && single_index(m) {
        return Some("one");
    }
    if topic && m.contains("索引") && (m.ends_with(['吗', '呢', '?', '？']) || m.contains("够不够"))
    {
        return Some("ask");
    }
    if any(
        m,
        &[
            "上次效果",
            "上次有什么用",
            "为什么",
            "怎么验证",
            "有什么依据",
            "具体怎么",
            "这个方法",
            "怎么做的",
            "有用吗",
            "靠谱吗",
            "有多大用",
            "上次用",
            "上次的效果",
            "这套做法",
            "上次做法",
            "这种方法",
        ],
    ) {
        return Some("ask");
    }
    None
}

struct Offer {
    id: i64,
    stamp: i64,
    exam: i64,
    version: i64,
    held: i64,
    improved: i64,
    when: String,
    body: Value,
}
fn offer(db: &Connection, id: i64) -> Result<Option<Offer>> {
    let info = db
        .query_row(
            "SELECT sharing,exam,version,strftime('%Y-%m-%d',created,'unixepoch','localtime'),body
        FROM current_portable WHERE id=?",
            [id],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            },
        )
        .optional()?;
    let Some((stamp, exam, version, when, raw)) = info else {
        return Ok(None);
    };
    let proof = exams::evidence(db, id)?;
    if proof["objective"] != true || proof["id"] != exam || portable(db, id)?.is_none() {
        return Ok(None);
    }
    Ok(Some(Offer {
        id,
        stamp,
        exam,
        version,
        when,
        held: proof["held"].as_i64().unwrap_or(0),
        improved: proof["improved"].as_i64().unwrap_or(0),
        body: serde_json::from_str(&raw)?,
    }))
}
impl Offer {
    fn question(&self, signal: &str, topic: bool) -> String {
        let name = self.body["name"].as_str().unwrap_or("");
        let placement = if topic {
            "这次要给开卷资料加份题型索引，方便从题目找公式和适用条件吗？".into()
        } else {
            format!(
                "这次也涉及「{signal}」。要用它来处理「{}」吗？",
                self.body["when"].as_str().unwrap_or("")
            )
        };
        format!(
            "{} 总结的「{name}」第 {} 版，在 {} 道独立测试题中，有 {} 道从答错变成答对。\n{placement}",
            self.when, self.version, self.held, self.improved
        )
    }
}
fn input(text: String) -> Value {
    json!({"type":"text","text":text})
}

pub(crate) fn invite(db: &Connection, room: i64, turn: i64, direct: bool) -> Result<Option<Value>> {
    let current = db
        .query_row(
            "SELECT r.project,t.prompt FROM turns t JOIN rooms r ON r.id=t.room
      JOIN turn_senders s ON s.turn=t.seq JOIN devices d ON d.id=s.device AND NOT d.revoked
      WHERE t.seq=? AND t.room=? AND r.project>0 AND t.state='running' AND r.folder='inbox'
        AND NOT EXISTS(SELECT 1 FROM local_context WHERE room=r.id)",
            [turn, room],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?;
    let Some((project, prompt)) = current else {
        return Ok(None);
    };
    let old=db.query_row("SELECT q.asked,q.note,q.topic,q.stamp,q.exam,(instr(t.reply,'？') OR instr(t.reply,'?')) FROM method_questions q
       JOIN turns t ON t.seq=q.last_question AND t.room=?1 AND t.state='complete'
       JOIN turns b ON b.seq=q.asked AND b.room=t.room AND b.state='complete'
       WHERE q.destination=?2 AND q.answer IS NULL AND q.last_question=(SELECT max(seq) FROM turns WHERE room=?1 AND seq<?3)
       AND NOT EXISTS(SELECT 1 FROM stale_personal WHERE turn IN (q.asked,q.last_question))",
        [room,project,turn],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,bool>(2)?,r.get::<_,i64>(3)?,r.get::<_,i64>(4)?,r.get::<_,bool>(5)?))).optional()?;
    if direct
        && let Some((asked, id, topic, stamp, exam, ambiguous)) = old
        && let Some(candidate) = offer(db, id)?
        && candidate.stamp == stamp
        && candidate.exam == exam
        && let Some(mode) = choice(&prompt, topic)
    {
        if mode == "ask" || (ambiguous && matches!(mode, "yes" | "no")) {
            db.execute(
                "INSERT INTO method_clarifications VALUES(?,?)",
                [turn, asked],
            )?;
            db.execute(
                "UPDATE method_questions SET last_question=? WHERE asked=?",
                [turn, asked],
            )?;
            if mode != "ask" {
                return Ok(Some(input("The previous reply contained more than one question. This answer is ambiguous. Do not apply the method or infer a decision. The app will clarify which method it is asking about. Do not ask another question.".into())));
            }
            return Ok(Some(input(format!(
                "The owner asks about a suggestion, not consent. Explain only this prior scoped comparison. {} new cases, {} improved, none failed. No evidence about their preference, hardware or this project. The app asks again. Do not apply it, finalize the relevant layout, or repeat the question.",
                candidate.held, candidate.improved
            ))));
        }
        ensure!(
            db.execute(
                "UPDATE method_questions SET answer=?,mode=? WHERE asked=? AND answer IS NULL",
                params![turn, mode, asked]
            )? == 1,
            "already answered"
        );
        let original = db.query_row(
            "SELECT substr(prompt,1,1400) FROM turns WHERE seq=?",
            [asked],
            |r| r.get::<_, String>(0),
        )?;
        if mode == "no" {
            return Ok(Some(input(format!(
                "Do not use the proposed method. Continue the original assignment using only existing scope. The original request was {original:?}"
            ))));
        }
        let limit = if mode == "one" {
            "Only add one question-type index page. Preserve chapter order."
        } else {
            "This assignment only."
        };
        return Ok(Some(input(format!(
            "Owner answered the app's method question. {limit} Original assignment {original:?}. Read method_book id {id} for the permitted lesson, no source access. If suitable, record use with a reason. For a study guide supply topics in study_guide notes; the renderer handles the approved index. Do not treat this as success, a preference, permission for other tools or a permanent setting."
        ))));
    }
    let folded = fold(&prompt);
    if prompt.trim().ends_with(['?', '？'])
        || crate::work::speech::command(&prompt).is_some()
        || any(
            &folded,
            &[
                "不需要",
                "不用",
                "不要",
                "只想问",
                "先讨论",
                "先别",
                "举例",
                "只解释",
                "比如",
                "假设",
                "如果",
                "为什么",
                "怎么样",
                "进度",
                "讲讲",
                "暂停",
                "停止",
            ],
        )
        || !any(
            &folded,
            &[
                "帮",
                "准备",
                "整理",
                "做",
                "制作",
                "写",
                "检查",
                "验证",
                "开发",
                "实现",
                "设计",
                "分析",
                "调试",
                "验收",
                "测试",
                "安排",
                "生成",
                "修复",
                "修改",
                "计划",
                "研究",
                "排查",
                "我需要",
                "也需要",
                "build",
                "test",
                "prepare",
                "design",
                "develop",
            ],
        )
    {
        return Ok(None);
    }
    let mut best = None;
    let mut rank = 0;
    let mut q=db.prepare_cached("SELECT id,json_extract(body,'$.name'),json_extract(body,'$.signals'),json_extract(body,'$.principle')
      FROM current_portable m WHERE project!=?1 AND m.turn<?2 AND NOT EXISTS(
        SELECT 1 FROM method_questions x JOIN turns t ON t.seq=x.asked
         WHERE x.note=m.id AND t.room=?3 AND x.destination=?1 AND (x.answer IS NULL OR x.mode='no' OR t.prompt=?4))
      ORDER BY id DESC")?;
    let mut rows = q.query(params![project, turn, room, prompt])?;
    while let Some(row) = rows.next()? {
        let brief = json!({"name":row.get::<_,String>(1)?,"signals":serde_json::from_str::<Value>(&row.get::<_,String>(2)?)?,
             "principle":row.get::<_,String>(3)?});
        if let Some((signal, topic, n)) = hit(&brief, &folded)
            && n > rank
            && let Some(candidate) = offer(db, row.get(0)?)?
        {
            best = Some((candidate, signal, topic));
            rank = n;
        }
    }
    let Some((o, signal, topic)) = best else {
        return Ok(None);
    };
    db.execute(
        "INSERT INTO method_questions(asked,note,stamp,exam,destination,topic,signal,last_question)
           VALUES(?1,?2,?3,?4,?5,?6,?7,?1)",
        params![turn, o.id, o.stamp, o.exam, project, topic, signal],
    )?;
    Ok(Some(input("A prior technique may help. The app will ask the owner separately at the end of this reply. Do not ask twice, infer consent or apply a previous method. You may still check materials and do independent work. Wait for the owner's choice before finalizing the affected layout.".into())))
}

pub(crate) fn decorate(db: &Connection, room: i64, turns: &mut [Value]) -> Result<()> {
    if room <= 0 || crate::changes::local_room(db, room)? {
        return Ok(());
    }
    let mut q = db.prepare_cached(
        "SELECT q.note,q.signal,q.topic,q.stamp,q.exam,q.mode,q.asked,q.last_question
       FROM method_questions q JOIN turns b ON b.seq=q.asked JOIN rooms r ON r.id=b.room
       WHERE b.room=?1 AND q.destination=r.project AND r.folder IN ('inbox','archive')
        AND (q.asked=?2 OR q.asked=(SELECT asked FROM method_clarifications WHERE turn=?2))
        AND b.state='complete' AND NOT EXISTS(SELECT 1 FROM stale_personal WHERE turn=b.seq)",
    )?;
    for row in turns {
        let Some(seq) = row["seq"].as_i64().filter(|_| row["state"] == "complete") else {
            continue;
        };
        let mut items = q.query([room, seq])?;
        if let Some(x) = items.next()?
            && let Some(o) = offer(db, x.get(0)?)?
            && o.stamp == x.get::<_, i64>(3)?
            && o.exam == x.get::<_, i64>(4)?
        {
            if x.get::<_, i64>(6)? != seq {
                if x.get::<_, i64>(7)? == seq && x.get::<_, Option<String>>(5)?.is_none() {
                    row["method_question"] = json!(format!(
                        "这次要借鉴「{}」吗？",
                        o.body["name"].as_str().unwrap_or("")
                    ));
                }
                continue;
            }
            let mut question = o.question(&x.get::<_, String>(1)?, x.get(2)?);
            if let Some(mode) = x.get::<_, Option<String>>(5)? {
                question.push_str(match mode.as_str() {
                    "no" => "\n已答复 · 这次不用",
                    "one" => "\n已答复 · 只加一页索引，正文按章节",
                    _ => "\n已答复 · 仅本次借鉴",
                });
            }
            row["method_question"] = json!(question)
        }
    }
    Ok(())
}

fn accepted(db: &Connection, room: i64, turn: i64) -> Result<Option<(Offer, String, bool)>> {
    let result=db.query_row("SELECT q.note,q.mode,q.topic,q.stamp,q.exam FROM method_questions q
        JOIN turns t ON t.seq=q.asked JOIN rooms r ON r.id=t.room JOIN turn_senders s ON s.turn=q.answer
        JOIN devices d ON d.id=s.device AND NOT d.revoked
        WHERE q.answer=?1 AND q.mode IN ('yes','one') AND t.room=?2 AND t.state='complete'
        AND r.project=q.destination AND r.folder='inbox' AND r.id NOT IN (SELECT room FROM local_context)
        AND NOT EXISTS(SELECT 1 FROM stale_personal WHERE turn IN (q.asked,q.answer))",
        [turn,room],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,bool>(2)?,r.get::<_,i64>(3)?,r.get::<_,i64>(4)?))).optional()?;
    if let Some((id, mode, topic, stamp, exam)) = result
        && let Some(item) = offer(db, id)?
        && item.stamp == stamp
        && item.exam == exam
    {
        return Ok(Some((item, mode, topic)));
    }
    Ok(None)
}

// No prior_reads, source pointer, tool definitions or foreign history. A
// narrowed instruction grants only the explicitly selected operation.
pub(super) fn borrowed(db: &Connection, room: i64, turn: i64, v: &Value) -> Result<Option<Value>> {
    let Some((o, mode, _)) = accepted(db, room, turn)? else {
        return Ok(None);
    };
    if v["id"] != o.id {
        return Ok(None);
    }
    let action = text(v, "action", 10)?;
    if action == "read" {
        db.execute(
            "UPDATE method_questions SET opened=coalesce(opened,unixepoch()) WHERE answer=?",
            [turn],
        )?;
        let method = if mode == "one" {
            json!({"name":"单页题型索引","steps":["在章节正文前只补一页题型与原文页码对照，正文顺序不动。"]})
        } else {
            portable(db, o.id)?.context("lesson unavailable")?
        };
        return Ok(Some(
            json!({"method":method,"scope":"this assignment only","version":o.version,
            "held":o.held,"improved":o.improved,"history":[],"next":null,"verified":false,
            "limits":"Tested on these examples only. No access to previous prompts, files, tools or projects."}),
        ));
    }
    let reason = text(v, "reason", 420)?;
    ensure!(crate::changes::check(db, turn, false)?, "recheck");
    let n=match action{
        "use"=>db.execute("UPDATE method_questions SET applied=unixepoch(),decision=?
            WHERE answer=? AND opened IS NOT NULL AND decision IS NULL",params![reason,turn])?,
        "skip"=>db.execute("UPDATE method_questions SET decision=? WHERE answer=? AND decision IS NULL",params![reason,turn])?,
        "effect"=>db.execute("UPDATE method_questions SET effect=? WHERE answer=? AND applied IS NOT NULL AND effect IS NULL",
                 params![reason,turn])?,
        _=>bail!("action"),
    };
    ensure!(n == 1, "read first or already decided");
    Ok(Some(json!({"recorded":true,"verified":false})))
}

// Zero is the default layout. Only the specific owner's answer can alter
// this turn's index. The model cannot set a flag on study_guide to opt in.
pub(crate) fn layout(db: &Connection, room: i64, turn: i64) -> Result<Option<usize>> {
    let mode=db.query_row("SELECT coalesce(q.mode,'pending') FROM method_questions q
      WHERE q.topic AND (q.asked=?1 OR q.answer=?1 OR q.asked=(SELECT asked FROM method_clarifications WHERE turn=?1))",
       [turn],|r|r.get::<_,String>(0)).optional()?;
    match mode.as_deref() {
        Some("pending") => return Ok(None),
        Some("yes" | "one") => {}
        _ => return Ok(Some(0)),
    }
    let Some((_o, kind, true)) = accepted(db, room, turn)? else {
        return Ok(None);
    };
    if db.query_row(
        "SELECT decision IS NOT NULL AND applied IS NULL FROM method_questions WHERE answer=?",
        [turn],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(Some(0));
    }
    Ok(Some(if kind == "one" { 1 } else { usize::MAX }))
}
pub(crate) fn record_layout(db: &Connection, turn: i64) -> Result<()> {
    ensure!(db.execute("UPDATE method_questions SET applied=coalesce(applied,unixepoch()),
        decision=coalesce(decision,'按本次答复增加题型索引') WHERE answer=? AND topic AND mode IN ('one','yes')",[turn])?==1,"no permission");
    Ok(())
}
