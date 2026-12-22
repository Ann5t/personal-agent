use super::*;
use std::fmt::Write;

fn label(mode: &str) -> &'static str {
    match mode {
        "draft" => "候选步骤，尚未开始跟进",
        "paused" => "加工准备已暂停",
        "stopped" => "按要求暂停，不继续查价",
        "done" => "已结题，沿用前请重查条件",
        "available" => "设备情况已更新，重新核对可用性",
        "expired" => "已过最晚到货日，先确认新日期",
        "drawing" => "图纸不可用或版本已变，需重新核对",
        "later" => "自制条件变化，到期再核价",
        "source" => "自制设备不可用，改为准备询价",
        _ => "正在跟进加工条件",
    }
}

fn detail(db: &Connection, p: &Part, day: &str) -> Result<Value> {
    let status = signals::status(db, p, day)?;
    let state = status.state;
    let mut response = json!({"state":state,"revision":p.rev,"mode":p.mode,"live":p.live,
       "title":label(state),"step":p.step,"part":p.part,"tool":p.tool,
       "original":p.turn,"deadline":p.due,"reviewOn":p.review,"checklist":[],
       "sent":false,"ordered":false});
    if state == "done" {
        response["checklist"] = json!(archive(db, p)?);
        return Ok(response);
    }
    if matches!(state, "stopped" | "paused" | "draft") {
        response["checklist"] = json!([format!("原方案　{}", p.step)]);
        return Ok(response);
    }
    let mut items = Vec::new();
    if let Some(seq) = status.cause {
        response["change"] = json!(seq);
        let raw: String =
            db.query_row("SELECT prompt FROM build_inputs WHERE seq=?", [seq], |r| {
                r.get(0)
            })?;
        let source = raw
            .split(['。', '；', '\n'])
            .rev()
            .find(|s| s.to_lowercase().contains(&p.word))
            .unwrap_or(&raw);
        response["basis"] = json!(format!(
            "消息 {seq}　{}",
            source.chars().take(150).collect::<String>()
        ));
    }
    let drawing = status.drawing.as_deref().unwrap_or("未确认可用版本");
    let material = p.spec["material"].as_str().unwrap_or("待确认");
    let tolerance = p.spec["tolerance"].as_str().unwrap_or("待确认");
    let number = p.spec["quantity"]
        .as_i64()
        .map(|v| format!("{v} 件"))
        .unwrap_or_else(|| "待确认".into());
    let by = p.due.as_deref().unwrap_or("待确认");
    if matches!(state, "later" | "source") {
        items.push(format!(
            "暂停「{}」。改查外协加工，核对图纸后再决定。",
            p.step
        ));
    } else if state == "drawing" {
        items.push("原图纸已失效或有多个版本。请核对本次应使用的图纸，重新准备报价。".into());
    } else if state == "expired" {
        items.push("旧价格和到货承诺仅供回看。".into());
    } else {
        items.push(format!("{}。执行前核对设备、可用材料和加工精度。", p.step));
    }
    items.push(format!(
        "图纸　{drawing}\n材料　{material}　数量　{number}\n公差　{tolerance}\n最晚到货　{by}"
    ));
    if let (Some(make), Some(ship)) = (p.spec["makeDays"].as_i64(), p.spec["shipDays"].as_i64()) {
        let mut timing = format!("按加工 {make} 天、运输 {ship} 天估算。");
        if state == "later"
            && let Some(date) = &p.review
        {
            write!(timing, "{date} 开始重查，届时再比较价格和交期。")?;
        }
        items.push(timing);
    } else {
        items.push("加工或运输时间待核实，暂不承诺能赶上。".into());
    }
    if state == "source" {
        let prices = offers::options(db, p, day)?;
        response["comparison"] = json!(offers::compare(db, p, day, &prices)?);
        response["offers"] = json!(
            prices
                .into_iter()
                .map(|q| json!({"available":q.valid,"source":q.source,"text":q.line}))
                .collect::<Vec<_>>()
        );
        let (lookup, links) = channels(db, p, &status)?;
        response["channels"] = json!(links);
        items.push(lookup);
        response["relay"] = json!(format!(
            "请帮我问一下，{material} 加工 {number}，公差 {tolerance}，能否在 {by} 前到货？请分别报加工、税费和运费。"
        ));
        response["inquiry"] = json!(format!(
            "您好，我在评估一批零件的加工可行性，尚未决定下单。材料为{material}，数量{number}，公差{tolerance}，希望 {by} 前收到。请告知能否加工、含税价、运费、预计到货日和报价有效期。如需图纸，请先说明所需的文件格式和参数。谢谢。"
        ));
        items.push("核对加工条件和收货安排。未发图、未联系厂家、未下单。".into());
    }
    response["checklist"] = json!(items);
    Ok(response)
}

fn channels(db: &Connection, p: &Part, s: &signals::Status) -> Result<(String, Vec<Value>)> {
    if let Some(id)=p.query && s.stamp==p.stamp &&
        let Some((state,raw))=db.query_row("SELECT q.state,q.response FROM public_checks q WHERE q.id=? AND q.turn=? AND q.project=? AND q.room=?
             AND (q.device IS NULL OR q.device IN (SELECT id FROM devices WHERE NOT revoked))",
             [id,p.turn,p.project,p.room],|r|Ok((r.get::<_,String>(0)?,r.get::<_,Option<String>>(1)?))).optional()? {
        let results:Vec<Value>=raw.as_deref().and_then(|s|serde_json::from_str(s).ok()).unwrap_or_default();
        let msg=match state.as_str(){
            "pending"=>"已备好公开查询。核对关键词和目标网址后再决定是否查。",
            "approved"|"sent"=>"正在查渠道，等待返回。",
            "done" if results.is_empty()=>"这次没有找到可核实的渠道。",
            "done"=>"找到了候选渠道。网站摘要不等于厂家给你的报价。",
            "refused"=>"已按你的决定取消这次查询。",
            _=>"没有取得有效查证结果。",
        };
        let links=if state=="done"{results.into_iter().take(5).collect()}else{Vec::new()};
        return Ok((msg.to_owned(),links))
    }
    Ok((
        if gateway::providers()
            .as_array()
            .is_some_and(|v| v.iter().any(|p| p == "web"))
        {
            "可以把报价发到对话里，或在「路线与查证」核对新的查询。"
        } else {
            "主服务未配置网页检索。可复制询价稿，有回复后发到这个对话里核价。"
        }
        .into(),
        Vec::new(),
    ))
}

pub(in crate::routes) fn attach(db: &Connection, n: &mut Value) -> Result<()> {
    let Some(id) = n["id"].as_i64() else {
        return Ok(());
    };
    if !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM build_steps WHERE note=?)",
        [id],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(());
    }
    if let Some(p) = get(db, id)? {
        n["build"] = detail(db, &p, &date(db, now(db)?)?)?;
    } else {
        n["build"] = json!({"title":"来源需要重新核对","state":"unknown","live":false,"checklist":["仅保留原方案，暂停跟进。"]});
    }
    Ok(())
}

pub(in crate::routes) fn related(db: &Connection, room: i64) -> Result<Vec<Value>> {
    if room <= 0
        || !db.query_row("SELECT EXISTS(SELECT 1 FROM build_steps)", [], |r| {
            r.get::<_, bool>(0)
        })?
    {
        return Ok(vec![]);
    }
    let mut q = db.prepare_cached(
        "SELECT DISTINCT b.note FROM rooms r JOIN build_visible b ON b.project=r.project
        WHERE r.id=?1 AND r.folder='inbox' AND b.mode='active' AND b.folder='inbox'
        AND NOT EXISTS(SELECT 1 FROM local_context WHERE room=?1)
        AND (b.room=?1 OR EXISTS(SELECT 1 FROM build_mentions m JOIN build_inputs t ON t.seq=m.turn
           WHERE m.note=b.note AND t.room=?1)) ORDER BY b.note DESC LIMIT 16",
    )?;
    let ids = q
        .query_map([room], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<i64>>>()?;
    let mut out = Vec::new();
    let day = date(db, now(db)?)?;
    for id in ids {
        let Some(p) = get(db, id)? else { continue };
        let s = signals::status(db, &p, &day)?;
        if p.room != room
            && (!matches!(s.state, "source" | "later" | "drawing")
                || !db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM build_inputs WHERE seq=? AND room=?)",
                    params![s.cause, room],
                    |r| r.get::<_, bool>(0),
                )?)
        {
            continue;
        }
        if matches!(s.state, "paused" | "stopped" | "done") {
            continue;
        }
        let mut item = json!({"plan":id,"room":p.room,"part":p.part,"state":s.state,"action":label(s.state),
          "when":p.due,"review":p.review,"quantity":p.spec["quantity"],"change":s.cause});
        if p.room == room && s.state == "source" {
            item["next"] = json!(offers::compare(
                db,
                &p,
                &day,
                &offers::options(db, &p, &day)?
            )?);
        }
        out.push(item);
    }
    Ok(out)
}

fn archive(db: &Connection, p: &Part) -> Result<Vec<String>> {
    let mut out = vec![format!("原方案　{}", p.step)];
    if let Some((day, state, source)) = db
        .query_row(
            "SELECT date(at,'unixepoch','localtime'),state,source FROM build_closed WHERE note=?",
            [p.note],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                ))
            },
        )
        .optional()?
    {
        out.push(format!(
            "{day} 结题。结题时的记录仅供回看。\n{}",
            label(&state)
        ));
        if let Some(t) = source
            && let Some(fact) = db
                .query_row(
                    "SELECT substr(prompt,1,160) FROM build_inputs WHERE seq=? AND project=?",
                    [t, p.project],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
        {
            out.push(format!("当时依据 · 消息 {t}　{fact}"));
        }
        let mut q=db.prepare_cached("SELECT o.origin,o.evidence FROM build_archive a JOIN build_offers o ON o.id=a.offer
            JOIN build_inputs i ON i.seq=o.origin AND i.project=?1 LEFT JOIN public_checks h ON h.id=o.check_id
            JOIN build_closed c ON c.note=a.note JOIN build_lines l ON l.note=a.note AND l.offer=a.offer AND l.stamp=c.stamp
            WHERE a.note=?2 AND (o.check_id IS NULL OR (h.state='done' AND h.project=i.project AND h.device IN (SELECT id FROM devices WHERE NOT revoked)))
            AND NOT EXISTS(SELECT 1 FROM build_lines x WHERE x.offer=o.id AND NOT EXISTS(SELECT 1 FROM build_visible b WHERE b.note=x.note AND b.project=i.project))
            ORDER BY o.id DESC LIMIT 8")?;
        let mut rows = q.query([p.project, p.note])?;
        while let Some(row) = rows.next()? {
            let v: Value = serde_json::from_str(&row.get::<_, String>(1)?)?;
            out.push(format!(
                "当时报价 · 消息 {}　{} {}",
                row.get::<_, i64>(0)?,
                v["quote"].as_str().unwrap_or_default(),
                v["url"].as_str().unwrap_or_default()
            ));
        }
    }
    Ok(out)
}
