//! Deliver verified project findings once, without granting the independent reply thread
//! access to the entire project. Only an explicit click can open the linked evidence.
use super::*;

pub fn collect(db: &Connection) -> Result<()> {
    let tx = db.unchecked_transaction()?;
    // Do not resurrect an obsolete item when its replacement is removed later.
    // A replacement can only retire a finding in the same project.
    tx.execute_batch("UPDATE source_news AS old SET retired=1 WHERE old.retired=0 AND EXISTS (
        SELECT 1 FROM assets a JOIN source_tasks s ON s.asset=a.id JOIN assets src ON src.id=old.asset,
          json_each(s.notes) AS n, json_each(n.value,'$.replaces') AS replacement
        WHERE a.project=src.project AND a.room IS NULL AND s.state='done'
          AND replacement.value=old.asset || ':' || old.idx);
        UPDATE news_state SET opened=unixepoch() WHERE opened IS NULL AND room IN
          (SELECT room FROM source_news WHERE retired=1);")?;
    let mut q=tx.prepare("SELECT a.id,a.project,a.name,n.key,n.value FROM source_tasks s
        JOIN assets a ON a.id=s.asset JOIN follows f ON f.project=a.project,json_each(s.notes) n
        WHERE s.state='done' AND f.allowed=1 AND a.room IS NULL AND a.project>0 AND json_extract(n.value,'$.attention')=1
        AND NOT EXISTS(SELECT 1 FROM seen_notes WHERE asset=a.id AND idx=n.key)
        AND NOT EXISTS(SELECT 1 FROM source_news WHERE asset=a.id AND idx=n.key)
        AND NOT EXISTS(SELECT 1 FROM repeated_material WHERE asset=a.id)
        ORDER BY a.id,n.key")?;
    let entries = q
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(q);
    for (asset, project, name, idx, raw) in entries {
        let note: Value = serde_json::from_str(&raw)?;
        let (Some(line), Some(quote), Some(body)) = (
            note["line"].as_i64(),
            note["quote"].as_str(),
            note["text"].as_str(),
        ) else {
            continue;
        };
        if line < 1 || quote.is_empty() || body.trim().is_empty() {
            continue;
        }
        let replaced: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM source_tasks s JOIN assets a ON a.id=s.asset,
              json_each(s.notes) n,json_each(n.value,'$.replaces') r
              WHERE a.project=? AND a.room IS NULL AND s.state='done' AND r.value=?)",
            params![project, format!("{asset}:{idx}")],
            |r| r.get(0),
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO seen_notes VALUES(?,?)",
            params![asset, idx],
        )?;
        if replaced {
            continue;
        }
        let label = name.replace(['[', ']', '\n', '\r'], " ");
        let title = note["title"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&label);
        let message = format!("{body}\n\n[{label} · 第 {line} 行](pa:{asset}:{line})");
        let key = format!("{project}:{:?}", Sha256::digest(body.trim().as_bytes()));
        if let Some(room) = deliver(&tx, project, &key, title, &message)? {
            tx.execute(
                "INSERT INTO source_news(room,asset,idx,line) VALUES (?,?,?,?)",
                params![room, asset, idx, line],
            )?;
        }
    }
    tx.commit()?;
    Ok(())
}

pub fn evidence(
    db: &Connection,
    room: i64,
    turn: i64,
    asset: i64,
    line: i64,
) -> Result<Option<Value>> {
    let Some((name, raw, project))=db.query_row("SELECT a.name, json_extract(s.notes,'$['||n.idx||']'), a.project
        FROM source_news n JOIN discoveries d ON d.room=n.room JOIN rooms r ON r.id=d.room
        JOIN assets a ON a.id=n.asset JOIN source_tasks s ON s.asset=n.asset
        WHERE n.room=? AND d.initial=? AND n.asset=? AND n.line=? AND n.retired=0 AND r.folder!='trash'
          AND a.room IS NULL AND a.project=d.project",
        params![room,turn,asset,line],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,i64>(2)?))).optional()? else {return Ok(None)};
    let note: Value = serde_json::from_str(&raw)?;
    let quote = note["quote"].as_str().context("no quote")?;
    ensure!(note["line"] == line && !quote.is_empty(), "anchor changed");
    let mut text = format!("资料原文\n\n{quote}");
    for id in note["related"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str()?.strip_prefix("chat:")?.parse::<i64>().ok())
    {
        let prompt=db.query_row("SELECT t.prompt FROM turns t JOIN rooms r ON r.id=t.room
           WHERE t.seq=? AND r.project=? AND r.folder!='trash' AND t.state='complete' AND t.prompt!=''",
           params![id,project],|r|r.get::<_,String>(0)).optional()?;
        if let Some(original) = prompt {
            text.push_str(&format!("\n\n你在项目中说过\n\n{original}"));
        }
    }
    Ok(Some(
        json!({"event":"preview","position":format!("{name} · 第 {line} 行"),"text":text}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_surface_live_evidence_once_in_approved_scope() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut s = Store::open(tmp.path())?;
        s.project_select(-1, "旅程")?;
        let project = s.project;
        let asset = s.upload("变更.txt", true)?;
        s.append(asset, b"abc")?;
        s.finish_upload(asset, 3)?;
        let old = s.begin("abc", "在西门")?;
        s.finish(old, "好", "complete")?;
        let notes = json!([{"line":1,"text":"有变化","quote":"abc","related":[format!("chat:{old}")],"attention":true}]);
        s.db.execute(
            "INSERT OR REPLACE INTO source_tasks VALUES(?,'document','done',?)",
            params![asset, notes.to_string()],
        )?;
        collect(&s.db)?;
        assert_eq!(
            s.db.query_row("SELECT count(*) FROM source_news", [], |r| r
                .get::<_, i64>(0))?,
            0
        );
        authorize(&s.db, project, true)?;
        collect(&s.db)?;
        collect(&s.db)?;
        let (id, seq): (i64, i64) =
            s.db.query_row("SELECT room,initial FROM discoveries", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
        assert!(evidence(&s.db, id, seq, asset, 2)?.is_none());
        assert!(evidence(&s.db, id + 1, seq, asset, 1)?.is_none());
        assert!(
            evidence(&s.db, id, seq, asset, 1)?.unwrap()["text"]
                .as_str()
                .unwrap()
                .contains("西门")
        );
        s.db.execute("UPDATE rooms SET folder='trash' WHERE id=?", [s.active])?;
        assert!(
            !evidence(&s.db, id, seq, asset, 1)?.unwrap()["text"]
                .as_str()
                .unwrap()
                .contains("西门")
        );
        drop(s);
        let s = Store::open(tmp.path())?;
        collect(&s.db)?;
        assert_eq!(
            s.db.query_row("SELECT count(*) FROM source_news", [], |r| r
                .get::<_, i64>(0))?,
            1
        );
        s.db.execute("DELETE FROM assets WHERE id=?", [asset])?;
        assert!(evidence(&s.db, id, seq, asset, 1)?.is_none());
        assert!(
            s.index()?
                .iter()
                .any(|r| r["id"] == id && r["retired"] == true)
        );
        Ok(())
    }
}
