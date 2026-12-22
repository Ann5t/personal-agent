//! Resolve one already-authorized page inside the same read snapshot as the
//! graph traversal. No private payload is kept in the graph after this call.
use super::*;

pub(super) fn label(kind: &str) -> &'static str {
    match kind {
        "user" => "你的原话",
        "assistant" => "助手回复",
        "finding" => "助手发现",
        "result" => "后续结果",
        "material" => "原始材料",
        "statement" => "个人记忆原话",
        "proposal" => "实验提案",
        "approval" => "已同意运行",
        "trial" => "实验记录",
        "observation" => "跟进时的仿真记录",
        "run" => "程序回执",
        "assignment" => "明确交办",
        "route" => "路线与依据",
        "method" => "方法记录",
        "preference" => "你的标记",
        "query" => "查证提议",
        "lookup" => "公开索引回执",
        _ => "来源",
    }
}

fn trial(db: &Connection, id: i64, value: &mut Value) -> Result<String> {
    let (experiment, step, state, score, note, tool) = db
        .prepare_cached(
            "SELECT t.experiment,t.step,t.state,t.score,substr(t.note,1,140),
         CASE WHEN json_valid(e.plan) THEN json_extract(e.plan,'$.bench.tool') END
         FROM trials t JOIN experiments e ON e.id=t.experiment WHERE t.id=?",
        )?
        .query_row([id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<f64>>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, Option<String>>(5)?,
            ))
        })?;
    value["experiment"] = json!(experiment);
    let method = match tool.as_deref() {
        Some("serial-demo") => "虚拟串口",
        Some("serial") => "串口程序",
        Some(_) => "仿真",
        None => "程序",
    };
    let outcome = match state.as_str() {
        "ok" => score.map_or_else(
            || "已返回".into(),
            |s| format!("记录值 {}", crate::measurement::summary(s)),
        ),
        "unknown" => "结果未知".into(),
        "unavailable" => "设备不可用".into(),
        _ => "本次未完成".into(),
    };
    Ok(format!("第 {step} 轮 · {method} · {outcome} {note}")
        .trim_end()
        .to_string())
}

pub(super) fn excerpt(db: &Connection, kind: &str, id: i64, value: &mut Value) -> Result<String> {
    match kind {
        "observation" => {
            let (title,project,scope)=db.query_row("SELECT substr(json_extract(e.plan,'$.title'),1,80),e.project,coalesce(p.name,'普通对话')
                 FROM trials t JOIN experiments e ON e.id=t.experiment LEFT JOIN projects p ON p.id=e.project WHERE t.id=?",
                 [id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,String>(2)?)))?;
            let detail=trial(db,id,value)?;
            if project!=0 {value["experiment"]=json!(0);}
            Ok(format!("{title} · {detail}。在「{scope}」的实验中核对原始输出。"))
        }
        "method"=>crate::methods::excerpt(db,value["node"].as_i64().context("method event")?),
        "route"=>Ok(db.query_row("SELECT substr(json_extract(document,'$.goal')||' · '||json_extract(document,'$.judgement'),1,192)
                FROM route_notes WHERE id=?",[id],|r|r.get(0))?),
        "preference"=>Ok(db.query_row("SELECT substr(body,1,192) FROM route_preferences WHERE event=?",
                 [value["node"].as_i64().context("node")?],|r|r.get(0))?),
        "query"|"lookup"=>{
            let (term,count,state)=db.query_row("SELECT term||' · 第 '||page||' 页',coalesce(json_array_length(response),0),state FROM public_checks WHERE id=?",
                  [id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,String>(2)?)))?;
            Ok(if kind=="query"{term}else if state=="done"{format!("{term} · {count} 条待核实的索引摘要")}else{format!("{term} · 没有可用回执")})
        }
        "user" => Ok(db
            .prepare_cached("SELECT substr(prompt,1,192) FROM turns WHERE seq=?")?
            .query_row([id], |r| r.get(0))?),
        "assistant" | "finding" | "result" => Ok(db
            .prepare_cached("SELECT substr(reply,1,192) FROM turns WHERE seq=?")?
            .query_row([id], |r| r.get(0))?),
        "material" => {
            let (name, version) = db
                .prepare_cached(
                    "SELECT a.name,coalesce(m.number,0) FROM assets a
                LEFT JOIN version_members m ON m.asset=a.id WHERE a.id=?",
                )?
                .query_row([id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
            value["asset"] = json!(id);
            value["version"] = json!(version);
            Ok(if version > 0 {
                format!("{name} · 第 {version} 份原件")
            } else {
                name
            })
        }
        "assignment" => Ok(db
            .prepare_cached("SELECT substr(scope,1,192) FROM work_steps WHERE id=?")?
            .query_row([id], |r| r.get(0))?),
        "statement" => Ok(db
            .prepare_cached("SELECT substr(quote,1,192) FROM personal WHERE id=?")?
            .query_row([id], |r| r.get(0))?),
        "proposal" | "approval" => {
            value["experiment"] = json!(id);
            Ok(db.prepare_cached("SELECT CASE WHEN json_valid(plan) THEN
             coalesce(substr(json_extract(plan,'$.title'),1,192),'实验') ELSE '实验' END FROM experiments WHERE id=?")?
             .query_row([id],|r|r.get(0))?)
        }
        "trial" => trial(db, id, value),
        "run" => {
            let (state, time, output) = db
                .prepare_cached(
                    "SELECT c.state,c.elapsed_ms,(SELECT substr(body,1,144) FROM calculation_output
                 WHERE run=c.id ORDER BY part LIMIT 1) FROM calculations c WHERE c.id=?",
                )?
                .query_row([id], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<i64>>(1)?,
                        r.get::<_, Option<String>>(2)?,
                    ))
                })?;
            let status = match state.as_str() {
                "complete" => "执行已结束",
                "error" => "程序报错",
                "interrupted" => "执行中断",
                _ => "执行结果未知",
            };
            let elapsed = time.map(|t| format!(" · {t} 毫秒")).unwrap_or_default();
            let result = output.map(|s| format!(" · {s}")).unwrap_or_default();
            Ok(format!("{status}{elapsed}{result}"))
        }
        _ => anyhow::bail!("unknown source"),
    }
}

pub(super) fn item(db: &Connection, row: &rusqlite::Row<'_>, live: bool) -> Result<Value> {
    let kind = row.get::<_, String>(1)?;
    let id = row.get::<_, i64>(3)?;
    let mut value = json!({
        "node":row.get::<_,i64>(0)?,"kind":kind,"label":label(&kind),"kind_label":label(&kind),
        "seq":row.get::<_,i64>(2)?,"room":row.get::<_,i64>(4)?,
        "created":row.get::<_,Option<i64>>(5)?,"revision":row.get::<_,i64>(6)?,
        "adopted":row.get::<_,bool>(7)?,"split":row.get::<_,bool>(8)?,
        "corrected":row.get::<_,i64>(9)?!=0,"can_restore":live && row.get::<_,bool>(10)?,
        "can_edit":live && editable(&kind),"relation":row.get::<_,String>(11)?,
        "asset":0,"version":0,"experiment":0,"reviewed":row.get::<_,Option<i64>>(12)?,
        "selection":row.get::<_,i64>(13)?,
        "linked":row.get::<_,bool>(14)?,
        "related":row.get::<_,Option<i64>>(15)?,
    });
    let text = excerpt(db, &kind, id, &mut value)?;
    if kind == "user" {
        value["timing"] = timing::frame(&text, value["created"].as_i64());
    }
    value["excerpt"] = json!(text);
    Ok(value)
}

pub(super) fn summary(db: &Connection, turn: i64, at: i64) -> Result<(String, bool)> {
    let cached=db.prepare_cached(
        "SELECT owner,answer,outcome FROM history_stages WHERE turn=? AND latest=covered AND covered<=?")?
        .query_row([turn,at],|r| Ok([r.get::<_,Option<i64>>(0)?,r.get(1)?,r.get(2)?])).optional()?;
    let ids = if let Some(ids) = cached {
        ids
    } else {
        db.prepare_cached("SELECT max(id) FILTER(WHERE kind='user'),max(id) FILTER(WHERE kind='assistant'),
            max(id) FILTER(WHERE kind IN ('run','trial')) FROM history_events WHERE turn=? AND id<=?")?
        .query_row([turn,at], |r| Ok([r.get(0)?,r.get(1)?,r.get(2)?]))?
    };
    let mut lines = Vec::new();
    for node in ids.into_iter().flatten() {
        let Some((kind, id)) = db
            .prepare_cached("SELECT kind,ref FROM history_nodes WHERE node=? AND seq=?")?
            .query_row([node, turn], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            })
            .optional()?
        else {
            lines.push("部分依据已失效，未引用旧内容。".to_string());
            continue;
        };
        let change = review(db, node, at)?;
        if change.split {
            continue;
        }
        // Keep the original in its own row. Never put it under a heading that
        // would present it as today's correction, even if the source vanished.
        let (subject, text) = if change.correction != 0 {
            let source = db
                .prepare_cached(
                    "SELECT u.ref FROM history_nodes n JOIN history_nodes u
                ON u.node=?2 AND u.node<=?3 AND u.kind='user' AND u.project=n.project
                AND (u.origin=n.project OR u.room=n.room) WHERE n.node=?1",
                )?
                .query_row([node, change.correction, at], |row| row.get::<_, i64>(0))
                .optional()?;
            let check = review(db, change.correction, at)?;
            let Some(source) = source.filter(|_| !check.split && check.correction == 0) else {
                lines.push("这条记录有过更正，依据已变动，请重新核对。".into());
                continue;
            };
            ("你更正为", excerpt(db, "user", source, &mut json!({}))?)
        } else {
            (
                if change.adopted {
                    "你已采纳"
                } else {
                    label(&kind)
                },
                excerpt(db, &kind, id, &mut json!({}))?,
            )
        };
        let brief = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut chars = brief.chars();
        let mut part = chars.by_ref().take(46).collect::<String>();
        if chars.next().is_some() {
            part.push('…');
        }
        lines.push(format!("{subject} · {part}"));
    }
    lines.dedup();
    if db
        .prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM change_steps s JOIN history_events e ON s.turn=e.turn
           WHERE s.turn=? AND s.late AND e.kind='assistant' AND e.id<=?)",
        )?
        .query_row([turn, at], |r| r.get::<_, bool>(0))?
    {
        lines.insert(0, "本轮答复基于较早的条件，使用前请核对变动。".into());
    }
    if lines.is_empty() {
        lines.push("暂时没有可概括的原文。请查看仍可用的记录。".into());
    }
    Ok((lines.join("\n"), cached.is_some()))
}
