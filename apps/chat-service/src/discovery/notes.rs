//! Deliver verified project findings once, without granting the independent reply thread
//! access to the entire project. Only an explicit click can open the linked evidence.
use super::*;
mod proof;

pub fn collect(db: &Connection) -> Result<()> {
    let tx = db.unchecked_transaction()?;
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
    // A correction must pass the same source check as the notice it would
    // publish. Resolve the batch together so arrival order cannot revive it.
    let mut verified = vec![];
    let mut retired = std::collections::HashSet::new();
    for (asset, project, name, idx, raw) in entries {
        let note: Value = serde_json::from_str(&raw)?;
        tx.execute(
            "INSERT OR IGNORE INTO seen_notes VALUES(?,?)",
            params![asset, idx],
        )?;
        if note["text"].as_str().is_none_or(|s| s.trim().is_empty())
            || proof::preview(&tx, project, asset, idx)?.is_none()
        {
            continue;
        }
        let conflict = note["conflicts"]
            .as_array()
            .is_some_and(|refs| !refs.is_empty());
        if !conflict {
            for prior in note["replaces"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                retired.insert((project, prior.to_owned()));
            }
        }
        verified.push((asset, project, name, idx, note, conflict));
    }
    for (project, prior) in &retired {
        tx.execute(
            "UPDATE source_news SET retired=1 WHERE retired=0 AND asset||':'||idx=? AND
            EXISTS(SELECT 1 FROM assets WHERE id=source_news.asset AND project=? AND room IS NULL)",
            params![prior, project],
        )?;
    }
    if !retired.is_empty() {
        tx.execute(
            "UPDATE news_state SET opened=unixepoch() WHERE opened IS NULL AND room IN
          (SELECT room FROM source_news WHERE retired=1)",
            [],
        )?;
    }
    for (asset, project, name, idx, note, conflict) in verified {
        if retired.contains(&(project, format!("{asset}:{idx}"))) {
            continue;
        }
        let line = note["line"].as_i64().context("no verified line")?;
        let body = note["text"].as_str().context("no text")?;
        let label = name.replace(['[', ']', '\n', '\r'], " ");
        let title = note["title"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&label);
        let (title, body) = if conflict {
            (
                format!("待核实 · {title}"),
                format!("资料说法不一致，请对照原文。\n\n{body}"),
            )
        } else {
            (title.to_string(), body.to_string())
        };
        let message = format!("{body}\n\n[{label} · 第 {line} 行](pa:{asset}:{line})");
        let key = format!("{project}:{:?}", Sha256::digest(body.trim().as_bytes()));
        if let Some(room) = deliver(&tx, project, &key, &title, &message)? {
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
    let Some((idx, project))=db.query_row("SELECT n.idx, a.project
        FROM source_news n JOIN discoveries d ON d.room=n.room JOIN rooms r ON r.id=d.room
        JOIN assets a ON a.id=n.asset JOIN source_tasks s ON s.asset=n.asset
        WHERE n.room=? AND d.initial=? AND n.asset=? AND n.line=? AND n.retired=0 AND r.folder!='trash'
          AND a.room IS NULL AND a.project=d.project
          AND json_extract(s.notes,'$['||n.idx||'].line')=n.line",
        params![room,turn,asset,line],|row|Ok((row.get::<_,i64>(0)?,row.get::<_,i64>(1)?))).optional()? else {return Ok(None)};
    proof::preview(db, project, asset, idx)
}

pub fn compare_note(db: &Connection, project: i64, asset: i64, idx: i64) -> Result<Value> {
    ensure!(
        !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM source_news WHERE asset=? AND idx=? AND retired=1)",
            [asset, idx],
            |r| r.get::<_, bool>(0)
        )?,
        "outdated"
    );
    proof::preview(db, project, asset, idx)?.context("source no longer available")
}

#[cfg(test)]
mod tests {
    use super::*;
    fn document(s: &Store, name: &str, contents: &str, notes: Value) -> Result<i64> {
        let asset = s.upload(name, true)?;
        s.append(asset, contents.as_bytes())?;
        s.finish_upload(asset, contents.len() as i64)?;
        crate::ingest::build(&s.db, asset)?;
        s.db.execute(
            "INSERT OR REPLACE INTO source_tasks VALUES(?,'document','done',?)",
            params![asset, notes.to_string()],
        )?;
        Ok(asset)
    }

    #[test]
    fn conflicting_sources_need_two_real_quotes_and_never_displace_each_other() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut s = Store::open(tmp.path())?;
        s.project_select(-1, "其他项目")?;
        let other = document(
            &s,
            "第三方.txt",
            "不公开",
            json!([{"quote":"不公开","line":1,"text":"内容"}]),
        )?;
        s.project_select(-1, "出行")?;
        let project = s.project;
        authorize(&s.db, project, true)?;
        let a = document(
            &s,
            "通知.txt",
            &format!("{}北门集合\n", "路".repeat(1598)),
            json!([{"attention":true,"line":1,"quote":"北门集合","text":"原计划"}]),
        )?;
        collect(&s.db)?;
        let old = format!("{a}:0");
        let b = document(
            &s,
            "补充.txt",
            "补充\n南门集合",
            json!([
            {"attention":true,"line":2,"quote":"南门集合","text":"待定地点","replaces":[old],"related":[old],"conflicts":[old]},
            {"attention":true,"line":1,"quote":"南门集合","text":"错行","replaces":[old]},
            {"attention":true,"line":2,"quote":"南门集合","text":"越权","conflicts":[format!("doc:{other}:0")]},
            {"attention":true,"line":2,"quote":"不在材料里的话","text":"引用无效","replaces":[old]}]),
        )?;
        collect(&s.db)?;
        let count = |s: &Store| {
            s.db.query_row(
                "SELECT count(*) FROM source_news WHERE retired=0",
                [],
                |r| r.get::<_, i64>(0),
            )
        };
        assert_eq!(count(&s)?, 2);
        let (room,initial):(i64,i64)=s.db.query_row("SELECT n.room,d.initial FROM source_news n JOIN discoveries d ON d.room=n.room WHERE n.asset=?",[b],|r|Ok((r.get(0)?,r.get(1)?)))?;
        let view = evidence(&s.db, room, initial, b, 2)?.unwrap();
        assert_eq!(view, compare_note(&s.db, project, b, 0)?);
        let text = view["text"].as_str().unwrap();
        assert!(text.contains("北门集合") && text.contains("南门集合") && text.contains("第 2 行"));
        assert!(!text.contains("不公开"));
        assert!(compare_note(&s.db, project, b, 1).is_err());
        assert!(compare_note(&s.db, project, b, 2).is_err());
        assert!(compare_note(&s.db, project + 1, b, 0).is_err());
        s.discard(a)?;
        assert!(compare_note(&s.db, project, b, 0).is_err());
        assert!(evidence(&s.db, room, initial, b, 2)?.is_none());
        assert_eq!(count(&s)?, 0);
        Ok(())
    }

    #[test]
    fn explicit_correction_supersedes_only_the_matching_event() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut s = Store::open(tmp.path())?;
        s.project_select(-1, "出行")?;
        authorize(&s.db, s.project, true)?;
        let a = document(
            &s,
            "通知.txt",
            "东门集合\n带水",
            json!([
            {"attention":true,"line":1,"quote":"东门","text":"在东门"},
            {"attention":true,"line":2,"quote":"带水","text":"需要水"}]),
        )?;
        collect(&s.db)?;
        let b = document(
            &s,
            "更正.txt",
            "改到北门",
            json!([
            {"attention":true,"line":1,"quote":"改到北门","text":"地点更正","replaces":[format!("{a}:0")]}]),
        )?;
        collect(&s.db)?;
        let view = compare_note(&s.db, s.project, b, 0)?;
        assert!(view.to_string().contains("东门") && view.to_string().contains("北门"));
        let live = || {
            s.db.query_row("SELECT sum(retired),count(*) FROM source_news", [], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
            })
        };
        assert_eq!(live()?, (1, 3));
        let room = s.db.query_row(
            "SELECT room FROM source_news WHERE asset=? AND idx=0",
            [a],
            |r| r.get::<_, i64>(0),
        )?;
        let notice = s.index()?.into_iter().find(|r| r["id"] == room).unwrap();
        assert!(
            notice["assistant"] == true && notice["retired"] == true && notice["excerpt"].is_null()
        );
        s.navigate(room)?;
        let history = s.read_window(4, 0)?;
        assert!(!history[0]["reply"].as_str().unwrap().contains("东门"));
        assert!(history[0]["reply"].as_str().unwrap().contains("来源已移除"));
        s.project_select(notice["discovery_project"].as_i64().unwrap(), "")?;
        assert!(s.db.query_row(
            "SELECT retired FROM source_news WHERE asset=? AND idx=0",
            [a],
            |r| r.get::<_, bool>(0)
        )?);
        s.discard(b)?;
        collect(&s.db)?;
        assert_eq!(
            s.db.query_row(
                "SELECT count(*) FROM source_news WHERE retired=0",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            1
        );
        Ok(())
    }
    #[test]
    fn only_surface_live_evidence_once_in_approved_scope() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut s = Store::open(tmp.path())?;
        s.project_select(-1, "旅程")?;
        let project = s.project;
        let asset = s.upload("变更.txt", true)?;
        s.append(asset, b"abc")?;
        s.finish_upload(asset, 3)?;
        crate::ingest::build(&s.db, asset)?;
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
