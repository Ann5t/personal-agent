use super::*;

fn swap(db: &Connection, doc: i64, edition: i64) -> Result<String> {
    let old = db
        .query_row(
            "SELECT version FROM printed_copies WHERE doc=?",
            [doc],
            |r| r.get::<_, i64>(0),
        )
        .optional()?;
    let Some(old) = old else {
        return Ok(
            if db.query_row(
                "SELECT count(*)>1 FROM document_prints WHERE doc=?",
                [doc],
                |r| r.get::<_, bool>(0),
            )? {
                "若已打印，请在实际打印的版本点「我印了这版」，再看换页说明。".to_string()
            } else {
                String::new()
            },
        );
    };
    if old == edition {
        return Ok(format!("你印的是第 {old} 版。"));
    }
    let render = |version| paper::render(&parts(db, doc, version)?, version);
    let old_pages = render(old)?.hashes;
    let new_pages = render(edition)?.hashes;
    let prefix = format!("纸质第 {old} 版 → 打印版第 {edition} 版");
    if old_pages.len() != new_pages.len() {
        return Ok(format!(
            "{prefix}。页数有变，请改用整份新版，避免正反面错位。"
        ));
    }
    let changed: Vec<_> = old_pages
        .chunks(2)
        .zip(new_pages.chunks(2))
        .enumerate()
        .filter(|(_, (a, b))| a != b)
        .map(|(i, _)| i * 2 + 1)
        .collect();
    if changed.is_empty() {
        return Ok(format!("{prefix}。正文、目录和页码相同，无需换页。"));
    }
    if changed.len() == new_pages.len().div_ceil(2) || changed.len() > 12 {
        return Ok(format!(
            "{prefix}。{} 张有变化，建议整份重印。",
            changed.len()
        ));
    }
    let sheets = changed
        .iter()
        .map(|&page| {
            let sheet = page.div_ceil(2);
            if page == new_pages.len() {
                format!("第 {sheet} 张（正面第 {page} 页，背面留空）")
            } else {
                format!("第 {sheet} 张（正面 {page}，反面 {}）", page + 1)
            }
        })
        .collect::<Vec<_>>()
        .join("、");
    Ok(format!("{prefix}。双面重印并替换{sheets}，其他页可留用。"))
}

pub(in crate::documents) fn describe(db: &Connection, doc: i64, version: i64) -> Result<Value> {
    let mut lines = vec![];
    let mut active = false;
    let mut retry = None;
    let mut query=db.prepare_cached("SELECT id,kind,state,reason,needs,occasion,deadline<=unixepoch(),cue,schedule_source, id IN (SELECT id FROM lost_deadlines) FROM document_tasks
      WHERE doc=? AND id IN (SELECT max(id) FROM document_tasks WHERE doc=? GROUP BY kind)
      AND EXISTS(SELECT 1 FROM history_turns WHERE seq=document_tasks.origin AND NOT stale) ORDER BY id DESC")?;
    let mut rows = query.query([doc, doc])?;
    while let Some(row) = rows.next()? {
        let id = row.get::<_, i64>(0)?;
        let tracking = row.get::<_, String>(1)? == "use";
        let state = row.get::<_, String>(2)?;
        let reason = row.get::<_, String>(3)?;
        let until = row.get::<_, String>(5)?;
        let expired = row.get::<_, Option<bool>>(6)?.unwrap_or(false);
        let cue = row.get::<_, String>(7)?;
        if row.get::<_, bool>(9)? {
            lines.push("改期消息已失效，已停止跟进。请重新交代使用日期。".to_owned());
            continue;
        }
        let ongoing = matches!(state.as_str(), "open" | "running" | "check") && !expired;
        if ongoing && let Some(seq) = row.get::<_, Option<i64>>(8)? {
            lines.push(format!("已按消息 {seq} 调整跟进期限，至{until}。"));
        }
        active |= ongoing;
        if expired && state != "closed" {
            lines.push("已到使用期限，本次跟进结束".into());
        } else if state == "check" {
            retry = Some(id);
            lines.push(reason)
        } else if !ongoing {
            lines.push(reason)
        } else {
            if tracking && row.get::<_, Option<i64>>(8)?.is_none() {
                let published = db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM document_prints WHERE doc=?)",
                    [doc],
                    |r| r.get::<_, bool>(0),
                )?;
                lines.push(format!(
                    "{}最晚跟进至{until}。\n按服务端时间，只核对现有消息和新交的资料。",
                    if published { "已交付，" } else { "" }
                ));
            }
            if !reason.is_empty() {
                lines.push(reason)
            } else if !tracking {
                let needs: Vec<Vec<String>> = serde_json::from_str(&row.get::<_, String>(4)?)?;
                let what = needs
                    .iter()
                    .map(|k| k.join(" "))
                    .collect::<Vec<_>>()
                    .join("、");
                let then = if cue == "*" {
                    "等你确认后继续".to_owned()
                } else if cue.is_empty() {
                    "可读后继续".to_owned()
                } else {
                    format!("等你说「{cue}」再继续")
                };
                lines.push(format!("等「{what}」，{then}"))
            }
        }
    }
    let last = db.query_row(
        "SELECT max(version) FROM document_prints WHERE doc=?",
        [doc],
        |r| r.get::<_, Option<i64>>(0),
    )?;
    let swap = match last {
        Some(ver) => swap(db, doc, ver)?,
        None => String::new(),
    };
    let marked = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM printed_copies WHERE doc=? AND version=?)",
        [doc, version],
        |r| r.get::<_, bool>(0),
    )?;
    let mut sources = vec![];
    let mut q = db.prepare_cached(
        "SELECT a.name,b.asset,b.turn,b.quote,p.page,p.line,b.part,(SELECT room FROM turns WHERE seq=b.turn) FROM document_bases b
      JOIN document_runs r ON r.id=b.run JOIN document_tasks w ON w.id=r.task
      LEFT JOIN assets a ON a.id=b.asset LEFT JOIN passages p ON p.asset=b.asset AND p.part=b.part
      WHERE coalesce(r.companion,w.doc)=?1 AND r.state='applied' AND (r.version=?2 OR r.companion IS NOT NULL)
      AND (b.turn=0 OR EXISTS(SELECT 1 FROM history_turns h WHERE h.seq=b.turn AND NOT h.stale))
      AND EXISTS(SELECT 1 FROM history_turns h WHERE h.seq=w.origin AND NOT h.stale)
      ORDER BY b.run,b.asset",
    )?;
    let mut r = q.query([doc, version])?;
    while let Some(r) = r.next()? {
        sources.push(
            json!({"name":r.get::<_,Option<String>>(0)?.unwrap_or_else(||"补充消息".into()),
          "asset":r.get::<_,i64>(1)?,"turn":r.get::<_,i64>(2)?,"quote":r.get::<_,String>(3)?,
          "page":r.get::<_,Option<i64>>(4)?,"line":r.get::<_,Option<i64>>(5)?,
          "part":r.get::<_,Option<i64>>(6)?,"room":r.get::<_,Option<i64>>(7)?}),
        )
    }
    if let Some((base,cur,limit))=db.query_row("SELECT r.base,d.version,r.page_limit FROM document_runs r JOIN document_tasks w ON r.task=w.id JOIN documents d ON d.id=w.doc WHERE r.companion=? AND r.state='applied'",[doc],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?))).optional()?{
        let sides=if limit==1{"单面"}else{"双面"};
        lines.push(format!("从完整稿第 {base} 版摘录。限一张 A4 纸，{sides}。"));
        if cur!=base{ lines.push(format!("完整稿已到第 {cur} 版，打印前请核对新改动。")); }
    }
    let mut shown = HashSet::new();
    lines.retain(|s| shown.insert(s.clone()));
    Ok(
        json!({"status":lines.join("\n"),"active":active,"retry":retry,"printed":marked,"replacement":swap,"sources":sources}),
    )
}

pub(in crate::documents) fn owner_action(
    db: &Connection,
    a: &Access,
    v: &Value,
) -> Result<&'static str> {
    let action = text(v, "action", 16)?;
    let version = positive(v, "base")?;
    if action == "printed" {
        ensure!(db.execute("INSERT INTO printed_copies SELECT doc,version FROM document_prints WHERE doc=? AND version=?
                  ON CONFLICT(doc) DO UPDATE SET version=excluded.version",[a.doc,version])?==1,"unknown print");
        return Ok("已记下纸质版本。");
    }
    ensure!(a.version == version, "refresh first");
    if action == "retry" {
        ensure!(
            db.execute(
                "UPDATE document_tasks SET state='open',dirty=1,round=round+1,reason='正在重新核对'
            WHERE doc=? AND id=? AND state='check' AND (deadline IS NULL OR deadline>unixepoch())",
                [a.doc, positive(v, "task")?]
            )? == 1,
            "task changed"
        );
        return Ok("已重新核对这项委托的条件。");
    }
    ensure!(action == "stop_follow", "action");
    db.execute("UPDATE document_tasks SET state='closed',reason='已停止，不再自动改稿' WHERE doc=? AND state IN ('running','open','check')",[a.doc])?;
    Ok("已停止，本次文稿和历史版本保留。")
}
