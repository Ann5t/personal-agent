use super::*;

pub(super) fn key(tool: &str) -> String {
    let t = compact(tool);
    if matches!(
        t.as_str(),
        "3d打印机" | "三维打印机" | "3d打印设备" | "自有打印机" | "家里的打印机"
    ) {
        "打印机".to_owned()
    } else {
        t
    }
}
fn compact(raw: &str) -> String {
    raw.to_lowercase().split_whitespace().collect()
}
fn has(s: &str, words: &[&str]) -> bool {
    words.iter().any(|w| s.contains(w))
}
pub(super) fn hypothetical(s: &str) -> bool {
    has(
        s,
        &[
            "举个例子",
            "举例",
            "假如",
            "假设",
            "如果",
            "要是",
            "万一",
            "可能没有",
            "我不确定",
            "不知道",
            "好像",
            "是不是",
            "比如",
            "仅供参考",
            "听说",
            "对方说",
            "原话是",
            "?",
            "？",
            "“",
            "「",
            "『",
            "\"",
            "\u{60}",
        ],
    )
}
pub(super) fn incidental(s: &str) -> bool {
    has(
        s,
        &[
            "并不需要",
            "不用",
            "不使用",
            "无需",
            "不靠",
            "不依赖",
            "不打算",
            "不涉及",
            "只提到",
            "只是提到",
            "讨论一下",
            "可能用",
            "没说要",
            "不要",
            "不必",
            "不考虑",
            "不用我",
            "可选",
            "备选",
            "先别",
            "没有要",
            "假设",
            "比如",
        ],
    )
}

// A mention is only a candidate. Facts must belong to the owner and
// describe availability of the same device, not a lost accessory.
fn condition(p: &Part, s: &str) -> Option<&'static str> {
    let s = compact(s);
    let mut result = None;
    for sentence in s.split_inclusive(['。', '！', '!', '?', '？', '；', ';', '\n']) {
        if !sentence.contains(&p.word)
            || hypothetical(sentence)
            || has(
                sentence,
                &[
                    "同学",
                    "朋友",
                    "邻居",
                    "客户",
                    "老师",
                    "别人",
                    "他没有",
                    "她没有",
                    "厂家",
                    "并没有说",
                    "我没说",
                    "不是没有",
                    "我没说过",
                    "不能说",
                    "没说我",
                    "没有说",
                    "未必",
                    "别人的",
                ],
            )
        {
            continue;
        }
        if p.word == "打印机"
            && has(
                sentence,
                &[
                    "激光打印机",
                    "喷墨打印机",
                    "纸张打印机",
                    "文档打印机",
                    "普通打印机",
                ],
            )
            && !p.tool.contains("普通")
        {
            continue;
        }
        let lower_tool = compact(&p.tool);
        let sentence = sentence
            .replace(&lower_tool, &p.word)
            .replace("3d打印机", "打印机")
            .replace("三维打印机", "打印机");
        for clause in sentence.split(['，', ',', '。', '！', '!', '；', ';']) {
            let Some((before, after)) = clause.split_once(&p.word) else {
                continue;
            };
            if has(
                before,
                &[
                    "并非",
                    "没说",
                    "没有说",
                    "不是",
                    "引用",
                    "别理解成",
                    "不代表",
                    "不等于",
                ],
            ) || has(
                after,
                &[
                    "的耗材",
                    "的图纸",
                    "的材料",
                    "不一定",
                    "没坏",
                    "还没坏",
                    "并没坏",
                    "也许",
                    "的话",
                    "能不能",
                ],
            ) {
                continue;
            }
            // Only trim classifiers when matching a quantity ("我没有一台…").
            // In "我那台…" the classifier is part of the subject.
            let subject = before;
            let before = before.trim_end_matches(['台', '个']).trim_end_matches('一');
            let after = after.trim_start_matches(
                ["目前", "现在", "已经"]
                    .iter()
                    .find(|x| after.starts_with(**x))
                    .copied()
                    .unwrap_or(" "),
            );
            if ([
                "我没有",
                "我也没有",
                "没有",
                "我没",
                "手头没有",
                "家里没有",
                "我这里没有",
                "我手上没有",
                "我现在没有",
                "我目前没有",
                "我没买",
                "没买",
                "卖掉了",
                "拆掉了",
                "卖了",
                "拆了",
                "没法用",
                "我用不了",
                "我没有自己的",
                "我还没有",
            ]
            .iter()
            .any(|w| before.ends_with(w))
                && matches!(
                    after,
                    "" | "了"
                        | "呀"
                        | "啊"
                        | "的"
                        | "了呀"
                        | "可用"
                        | "能用"
                        | "可以用"
                        | "可以用了"
                ))
                || (matches!(
                    subject,
                    "" | "我的"
                        | "我家"
                        | "我"
                        | "我手头的"
                        | "那台"
                        | "家里的"
                        | "这台"
                        | "我那台"
                        | "现在"
                        | "这部"
                ) && [
                    "坏了",
                    "不可用",
                    "用不了",
                    "被拆",
                    "拆了",
                    "拆成",
                    "无法使用",
                    "已经拆",
                    "没了",
                    "没有了",
                    "卖掉了",
                    "卖了",
                    "不在",
                    "送人了",
                    "被卖",
                    "我没有",
                    "也没有",
                    "不能用",
                ]
                .iter()
                .any(|w| after.starts_with(w)))
            {
                result = Some("missing");
            } else if [
                "修好了",
                "已经修好",
                "又能用了",
                "又可用了",
                "能用了",
                "恢复了",
                "没有拆",
                "没拆",
                "能正常用",
                "可以用了",
                "还在用",
            ]
            .iter()
            .any(|w| after.starts_with(w))
                || (["我有", "我买了", "我又有", "我现在有"]
                    .iter()
                    .any(|w| before.ends_with(w))
                    && matches!(after, "" | "了" | "可用" | "能用"))
            {
                result = Some("available");
            }
        }
    }
    result
}

#[derive(Clone)]
pub(super) struct Status {
    pub state: &'static str,
    pub cause: Option<i64>,
    pub basis: Option<String>,
    pub stamp: String,
    pub drawing: Option<String>,
}
pub(super) fn status(db: &Connection, p: &Part, today: &str) -> Result<Status> {
    let mut failure = None;
    let mut recent = None;
    let mut basis = None;
    let mut rows = db.prepare_cached(
        "SELECT i.seq,i.prompt,i.fact FROM build_mentions m JOIN build_conditions i ON i.seq=m.turn
        WHERE m.note=? AND i.project=? AND (i.project!=0 OR i.room=?)
        ORDER BY i.seq DESC,i.fact DESC",
    )?;
    let mut values = rows.query([p.note, p.project, p.room])?;
    while let Some(r) = values.next()? {
        let prompt = r.get::<_, String>(1)?;
        let Some((line, fact)) = prompt
            .split_inclusive(['。', '！', '!', '?', '？', '；', ';', '\n'])
            .filter_map(|line| condition(p, line).map(|fact| (line, fact)))
            .next_back()
        else {
            continue;
        };
        let seq = r.get::<_, i64>(0)?;
        let label = if r.get::<_, i64>(2)? > 0 {
            "你更新的设备情况"
        } else {
            "消息"
        };
        basis = Some(format!(
            "{label} {seq}　{}",
            line.trim().chars().take(150).collect::<String>()
        ));
        recent = Some(seq);
        failure = Some(fact);
        break;
    }
    let draw = if let Some(asset) = p.asset {
        drawing(db, p.project, p.room, asset)?
            .filter(|(_, n)| p.number == Some(*n))
            .map(|(name, n)| {
                if n == 0 {
                    name
                } else {
                    format!("{name} · 第 {n} 版")
                }
            })
    } else {
        None
    };
    let state = if p.mode == "done" {
        "done"
    } else if !p.live || p.mode == "paused" {
        "paused"
    } else if p.mode == "draft" {
        "draft"
    } else if crate::changes::stopped_since(
        db,
        p.project,
        p.turn,
        &format!("{} {}", p.part, p.step),
    )? {
        "stopped"
    } else if p.due.as_deref().is_some_and(|d| d < today) {
        "expired"
    } else if p.asset.is_some() && draw.is_none() {
        "drawing"
    } else if failure == Some("available") {
        "available"
    } else if failure != Some("missing") {
        "planned"
    } else if p.review.as_deref().is_some_and(|d| d > today) && p.spec["immediate"] != true {
        "later"
    } else {
        "source"
    };
    // Quotes can't silently switch to a different drawing after a restore,
    // or survive a newly reported change or a pause and reactivation.
    let stamp = sha256_text(
        &json!([
            p.note,
            p.rev,
            recent,
            p.asset,
            p.number,
            draw.is_some(),
            state,
            p.due,
            p.spec
        ])
        .to_string(),
    );
    Ok(Status {
        state,
        cause: recent,
        basis,
        stamp,
        drawing: draw,
    })
}

fn withdraw(db: &Connection, check: i64, note: i64) -> Result<()> {
    if !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM build_steps WHERE lookup=? AND note!=?)",
        [check, note],
        |r| r.get::<_, bool>(0),
    )? {
        db.execute("UPDATE public_checks SET state=CASE state WHEN 'sent' THEN 'late' ELSE 'withdrawn' END
            WHERE state IN ('pending','approved','sent') AND (id=?1 OR (series>0 AND series=(SELECT series FROM public_checks WHERE id=?1)))",[check])?;
    }
    Ok(())
}

pub(in crate::routes) fn lookup_active(db: &Connection, check: i64) -> Result<bool> {
    let mut q = db.prepare_cached("SELECT note,stamp,check_id FROM build_requests WHERE id=?")?;
    let mut rows = q.query([check])?;
    while let Some(r) = rows.next()? {
        let Some(p) = get(db, r.get(0)?)? else {
            continue;
        };
        let s = status(db, &p, &date(db, now(db)?)?)?;
        if p.query == Some(r.get(2)?) && s.state == "source" && s.stamp == r.get::<_, String>(1)? {
            return Ok(true);
        }
    }
    db.query_row("SELECT series=0 AND NOT EXISTS(SELECT 1 FROM build_queries WHERE check_id=?1) FROM public_checks WHERE id=?1",[check],|r|r.get(0)).optional().map(|v|v.unwrap_or(false)).map_err(Into::into)
}

// An unopened proposal may serve several parts in the same request.
// After approval, even an identical search on a new basis gets a fresh ID.
fn proposal(db: &Connection, p: &Part, s: &Status, series: i64) -> Result<Option<i64>> {
    let term = "3D打印 代打 打样 计价 交期";
    let prior = db.query_row("SELECT id,state FROM public_checks WHERE turn=? AND provider='web' AND term=? AND series>0 AND page=1 ORDER BY id DESC LIMIT 1",params![p.turn,term],
        |r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?))).optional()?;
    let id = match prior {
        Some((_, state)) if state == "refused" => return Ok(None),
        Some((id, state))
            if state == "pending"
                && !db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM build_queries WHERE check_id=? AND note=?)",
                    [id, p.note],
                    |r| r.get::<_, bool>(0),
                )? =>
        {
            id
        }
        _ => {
            let request = lookup::prepare(
                db,
                lookup::Suggestion {
                    room: p.room,
                    turn: p.turn,
                    watch: None,
                    provider: "web",
                    term,
                    reason: "核对代打渠道的计价方式和交期。只发送这里显示的公开词，不含图纸或项目内容。",
                },
                series,
            );
            match request {
                Ok(v) => v["id"].as_i64().context("lookup id")?,
                Err(e) if e.downcast_ref::<rusqlite::Error>().is_some() => return Err(e),
                Err(_) => return Ok(None),
            }
        }
    };
    db.execute(
        "INSERT INTO build_queries VALUES(?,?,?)",
        params![id, p.note, s.stamp],
    )?;
    Ok(Some(id))
}

pub(super) fn sync(db: &Connection, id: i64, at: i64) -> Result<Option<i64>> {
    let Some(p) = get(db, id)? else {
        if let Some(q) = db
            .query_row(
                "SELECT lookup FROM build_steps WHERE note=? AND lookup IS NOT NULL",
                [id],
                |r| r.get(0),
            )
            .optional()?
        {
            withdraw(db, q, id)?
        }
        db.execute("UPDATE build_steps SET dirty=0,lookup=NULL,state=NULL,source=NULL,revisit=NULL,stamp='' WHERE note=?",[id])?;
        return Ok(None);
    };
    let today = date(db, at)?;
    let s = status(db, &p, &today)?;
    let changed = p.stamp != s.stamp;
    let mut check = p.query;
    if changed {
        if let Some(q) = check.take() {
            withdraw(db, q, id)?;
        }
        db.execute(
            "INSERT INTO build_log(note,kind,source) VALUES(?,?,?)",
            params![id, s.state, s.cause],
        )?;
        if s.state == "source"
            && p.word == "打印机"
            && gateway::providers()
                .as_array()
                .is_some_and(|a| a.iter().any(|v| v == "web"))
        {
            check = proposal(db, &p, &s, db.last_insert_rowid())?;
        }
    }
    if let Some(q) = check
        && !changed
        && s.state == "source"
    {
        let pages=db.prepare_cached("SELECT c.id FROM public_checks c WHERE c.state='done' AND
            (c.id=?1 OR (c.series>0 AND c.series=(SELECT series FROM public_checks WHERE id=?1))) ORDER BY c.page")?
            .query_map([q],|r|r.get::<_,i64>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        for page in pages {
            offers::harvest(db, &p, page)?;
        }
    }
    let next = if s.state == "later" {
        p.review.clone()
    } else if p.mode == "active" && p.live && s.state != "expired" {
        db.query_row("SELECT date(?1,'+1 day')", [today], |r| {
            r.get::<_, Option<String>>(0)
        })?
    } else {
        None
    };
    db.execute(
        "UPDATE build_steps SET dirty=0,revisit=?,source=?,state=?,stamp=?,lookup=? WHERE note=?",
        params![next, s.cause, s.state, s.stamp, check, id],
    )?;
    Ok(Some(p.room))
}

pub(crate) fn tick(db: &Connection, at: i64) -> Result<Vec<i64>> {
    match advance(db, at) {
        Err(e)
            if e.downcast_ref::<rusqlite::Error>()
                .and_then(rusqlite::Error::sqlite_error_code)
                == Some(rusqlite::ErrorCode::DatabaseBusy) =>
        {
            Ok(Vec::new())
        }
        result => result,
    }
}
fn advance(db: &Connection, at: i64) -> Result<Vec<i64>> {
    let mut q=db.prepare_cached("SELECT note FROM build_steps WHERE dirty=1
        UNION SELECT note FROM build_steps WHERE mode='active' AND revisit<=date(?,'unixepoch','localtime') LIMIT 24")?;
    let ids = q
        .query_map([at], |r| r.get::<_, i64>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if ids.is_empty()
        && !db.query_row("SELECT EXISTS(SELECT 1 FROM build_notices)", [], |r| {
            r.get::<_, bool>(0)
        })?
    {
        return Ok(vec![]);
    }
    let tx = immediate(db)?;
    let mut rooms = BTreeSet::new();
    for id in ids {
        if let Some(r) = sync(&tx, id, at)? {
            rooms.insert(r);
        }
    }
    rooms.extend(
        tx.prepare_cached("SELECT room FROM build_notices")?
            .query_map([], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?,
    );
    tx.execute("DELETE FROM build_notices", [])?;
    tx.commit()?;
    Ok(rooms.into_iter().collect())
}
