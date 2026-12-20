//! Only expose indexed quotes in the finding's project. A note's own text
//! is a generated summary, never a substitute for a supporting quotation.
use super::*;

// A single line may cross several passages. Start with the last block
// beginning before it and stop at the end of the line.
fn matches(db: &Connection, asset: i64, line: i64, quote: &str) -> Result<bool> {
    if line < 1 || quote.trim().is_empty() || quote.contains('\n') {
        return Ok(false);
    }
    let mut q = db.prepare_cached(
        "SELECT line,body FROM passages
      WHERE asset=?1 AND line<=?2 AND part>=coalesce((
         SELECT max(part) FROM passages WHERE asset=?1 AND line<?2),0) ORDER BY part",
    )?;
    let mut rows = q.query([asset, line])?;
    let mut text = String::new();
    while let Some(row) = rows.next()? {
        let start = row.get::<_, i64>(0)?;
        let Some(piece) = row
            .get_ref(1)?
            .as_str()?
            .split('\n')
            .nth((line - start) as usize)
        else {
            continue;
        };
        text.push_str(piece);
    }
    Ok(text.contains(quote))
}

fn source(db: &Connection, project: i64, asset: i64, idx: i64) -> Result<Option<(String, Value)>> {
    let Some((name,entry,number,selected))=db.query_row(
       "SELECT a.name,n.value,m.number,g.selected FROM assets a JOIN source_tasks s ON s.asset=a.id
        LEFT JOIN version_members m ON m.asset=a.id
        LEFT JOIN version_groups g ON g.project=a.project AND g.name=a.name,json_each(s.notes) n
        WHERE a.project=? AND a.room IS NULL AND a.id=? AND n.key=? AND s.state='done'",
        params![project,asset,idx],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,Option<i64>>(2)?,r.get::<_,Option<i64>>(3)?))
    ).optional()? else {return Ok(None)};
    let note: Value = serde_json::from_str(&entry)?;
    let (Some(line), Some(quote)) = (note["line"].as_i64(), note["quote"].as_str()) else {
        return Ok(None);
    };
    if !matches(db, asset, line, quote)? {
        return Ok(None);
    }
    let status = if selected == Some(asset) {
        " · 当前采用"
    } else if selected.is_some() {
        " · 备选"
    } else {
        ""
    };
    let edition = if let Some(n) = number.filter(|n| *n > 1 || selected.is_some()) {
        format!(" · 第 {n} 份")
    } else {
        String::new()
    };
    Ok(Some((
        format!("{name}{edition}{status} · 第 {line} 行\n{quote}"),
        note,
    )))
}

fn related(db: &Connection, project: i64, key: &str) -> Result<Option<String>> {
    if let Some(id) = key
        .strip_prefix("chat:")
        .and_then(|s| s.parse::<i64>().ok())
    {
        return Ok(db.query_row("SELECT t.prompt FROM turns t JOIN rooms r ON r.id=t.room
           WHERE t.seq=? AND r.project=? AND r.folder!='trash' AND t.state='complete' AND t.prompt!=''
           AND t.room NOT IN (SELECT room FROM local_context)",
            params![id,project],|r|r.get::<_,String>(0)).optional()?.map(|p|format!("你在项目中说过\n{p}")));
    }
    let Some((asset, idx)) = key.strip_prefix("doc:").unwrap_or(key).split_once(':') else {
        return Ok(None);
    };
    let (Ok(asset), Ok(idx)) = (asset.parse::<i64>(), idx.parse::<i64>()) else {
        return Ok(None);
    };
    Ok(source(db, project, asset, idx)?.map(|(s, _)| s))
}

pub(super) fn preview(
    db: &Connection,
    project: i64,
    asset: i64,
    idx: i64,
) -> Result<Option<Value>> {
    if project <= 0 || idx < 0 {
        return Ok(None);
    }
    let Some((first, note)) = source(db, project, asset, idx)? else {
        return Ok(None);
    };
    let conflicts = note["conflicts"]
        .as_array()
        .map_or(&[][..], |v| v.as_slice());
    let changes = note["replaces"]
        .as_array()
        .map_or(&[][..], |v| v.as_slice());
    let caption = if !conflicts.is_empty() {
        "说法不一致，尚待核实"
    } else if !changes.is_empty() {
        "更正前后的原文"
    } else {
        "资料原文"
    };
    let mut texts = vec![first];
    for reference in conflicts
        .iter()
        .chain(note["related"].as_array().into_iter().flatten())
        .chain(changes.iter())
    {
        let Some(key) = reference.as_str() else {
            return Ok(None);
        };
        if let Some(text) = related(db, project, key)? {
            if !texts.contains(&text) {
                texts.push(text);
            }
        } else if conflicts.contains(reference) {
            return Ok(None);
        }
    }
    if !conflicts.is_empty() && texts.len() < 2 {
        return Ok(None);
    }
    Ok(Some(
        json!({"event":"preview","position":caption,"asset":asset,"proof_index":idx,"proof_project":project,"part":1,"count":1,"text":texts.join("\n\n")}),
    ))
}
