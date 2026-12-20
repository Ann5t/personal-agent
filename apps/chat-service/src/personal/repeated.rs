use super::*;
use crate::{recall, store::Store};

const OLD: &str = "我平时习惯先看原理。";
const NEW: &str = "今后我习惯先看结论。";

#[test]
fn forgetting_removes_relabelled_entries_and_blocks_rebuilding_and_late_import() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut s = Store::open(dir.path())?;
    let (a, origin) = remember(&mut s, "讲解", OLD, "")?;
    let (b, _) = remember(&mut s, "讲解顺序", OLD.trim_end_matches('。'), "")?;
    let (c, independent) = remember(&mut s, "不同", "我平时不习惯先看原理。", "")?;
    let reader = s.begin(s.thread()?.unwrap().as_str(), "参考过去的偏好")?;
    search(&s.db, reader, &json!({"query":"先看原理","cursor":0}))?;
    s.finish(reader, "照此做", "complete")?;
    s.manage("open", 0, "")?;
    let next = s.begin("recipient", "再说明")?;
    s.db.execute(
        "INSERT INTO prior_reads(turn,source) VALUES(?,?)",
        [next, reader],
    )?;
    s.finish(next, "", "complete")?;
    s.manage("open", 0, "")?;
    let late = s.begin("late", OLD)?;
    let mut pending = Episode::new(OLD);
    pending.stage(
        &s.db,
        late,
        &json!({"quote":OLD,"topic":"习惯","kind":"lesson","replaces":0}),
    )?;
    let view = recall::evidence(&s.db, a, origin, 1)?;
    let id = view["entry"].as_i64().unwrap();
    assert!(forget(&s.db, b, origin, id).is_err());
    let changed = forget(&s.db, a, origin, id)?;
    assert!(changed.contains(&a) && changed.contains(&b) && changed.contains(&c));
    assert!(forget(&s.db, a, origin, id).is_err());
    pending.commit(&s.db, late)?;
    s.finish(late, "", "complete")?;
    drop(s);
    let s = Store::open(dir.path())?;
    crate::history_graph::tick(&s.db)?;
    for t in [origin, reader, next, late] {
        assert!(s.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM stale_personal WHERE turn=?)",
            [t],
            |r| r.get::<_, bool>(0)
        )?);
    }
    assert!(adopt(&s.db, late, OLD, "旧助手偏好").is_err());
    assert_eq!(
        s.db.query_row("SELECT count(*) FROM personal", [], |r| r.get::<_, i64>(0))?,
        1
    );
    assert!(s.db.query_row(
        "SELECT EXISTS(SELECT 1 FROM available_statements WHERE source=?)",
        [independent],
        |r| r.get::<_, bool>(0)
    )?);
    assert_eq!(
        s.db.query_row("SELECT prompt FROM turns WHERE seq=?", [origin], |r| r
            .get::<_, String>(
            0
        ))?,
        OLD
    );
    assert!(recall::evidence(&s.db, a, origin, 1).is_err());
    Ok(())
}
fn remember(s: &mut Store, label: &str, text: &str, old: &str) -> Result<(i64, i64)> {
    s.manage("open", 0, "")?;
    let turn = s.begin(&uuid::Uuid::new_v4().to_string(), text)?;
    let mut ep = Episode::new(text);
    let previous = if old.is_empty() {
        json!(0)
    } else {
        let rows = ep.call(
            &s.db,
            s.active,
            turn,
            &json!({"action":"search","query":old,"cursor":0}),
        )?;
        rows["items"][0]["id"].clone()
    };
    let result=ep.call(&s.db,s.active,turn,&json!({"action":"remember","topic":label,"quote":text,"kind":"preference","replaces":previous}))?;
    assert_eq!(result["staged"], true);
    let tx = s.db.unchecked_transaction()?;
    s.finish(turn, "好。", "complete")?;
    ep.commit(&tx, turn)?;
    tx.commit()?;
    Ok((s.active, turn))
}

#[test]
fn a_correction_covers_relabelled_copies_even_after_restore_and_restart() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    let (a, _) = remember(&mut s, "讲解顺序", OLD, "")?;
    s.project_select(-1, "常用阅读")?;
    let (b, _) = remember(&mut s, "回答方式", OLD.trim_end_matches('。'), "")?;
    let (c, _) = remember(&mut s, "另一种问法", "我平时不习惯先看原理。", "")?;
    assert_ne!(a, b);
    s.manage("open", 0, "")?;
    let reader = s.begin("reader", "之前怎么要求的")?;
    let room = s.active;
    let rows = search(&s.db, reader, &json!({"query":"","cursor":0}))?;
    assert_eq!(rows["items"].as_array().unwrap().len(), 2);
    assert_eq!(recall::evidence(&s.db, room, reader, 1)?["count"], 3);
    recall::bind(&s.db, room, "reader")?;
    s.finish(reader, "明白", "complete")?;
    // A user may have the evidence open on another device. Even an alias
    // not returned as a separate id needs to invalidate that view.
    assert!(dependents(&s.db, a, 0)?.contains(&room));
    s.manage("move", b, "trash")?;
    let (corrected, turn) = remember(&mut s, "新标题", NEW, "讲解顺序")?;
    assert!(dependents(&s.db, corrected, turn)?.contains(&b));
    let mut status = json!({});
    summary(&s.db, turn, &mut status)?;
    assert_eq!(status["memory_corrected"], true);
    assert!(!recall::valid(&s.db, room, "reader")?);
    s.manage("move", b, "inbox")?;
    s.manage("move", c, "archive")?;
    drop(s);
    let mut s = Store::open(tmp.path())?;
    s.manage("open", 0, "")?;
    let ask = s.begin("after", "以后怎么回答")?;
    let hits = search(&s.db, ask, &json!({"query":"","cursor":0}))?;
    assert_eq!(hits["items"].as_array().unwrap().len(), 2);
    assert_eq!(hits["items"][0]["statement"], NEW);
    assert_eq!(hits["items"][1]["statement"], "我平时不习惯先看原理。");
    Ok(())
}

#[test]
fn queued_copy_of_an_old_statement_cannot_undo_a_correction() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    remember(&mut s, "讲解顺序", OLD, "")?;
    s.manage("open", 0, "")?;
    let turn = s.begin("slow", OLD)?;
    let slow_room = s.active;
    let mut ep = Episode::new(OLD);
    let cmd = json!({"action":"remember","topic":"另一种说法","quote":OLD,"kind":"preference","replaces":0});
    assert_eq!(ep.call(&s.db, s.active, turn, &cmd)?["staged"], true);
    remember(&mut s, "回答", NEW, "讲解顺序")?;
    s.finish(turn, "好", "complete")?;
    ep.commit(&s.db, turn)?;
    let mut info = json!({});
    summary(&s.db, turn, &mut info)?;
    assert_eq!(info["memory_conflict"], true);
    assert_eq!(info["memory"], Value::Null);
    assert!(recall::bridge(&s.db, slow_room)?.is_none());
    s.manage("open", 0, "")?;
    let more = s.begin("last", OLD)?;
    assert_eq!(
        Episode::new(OLD).call(&s.db, s.active, more, &cmd)?["staged"],
        false
    );
    s.finish(more, "旧的未采用", "complete")?;
    // An explicit correction after reading the current preference can change it back.
    remember(&mut s, "回答", OLD, "讲解顺序")?;
    Ok(())
}

#[test]
fn upgrade_uses_proven_replacements_and_keeps_later_changes_of_mind() -> Result<()> {
    for change_back in [false, true] {
        let tmp = tempfile::tempdir()?;
        let mut s = Store::open(tmp.path())?;
        remember(&mut s, "讲解顺序", OLD, "")?;
        let (other, source) = remember(&mut s, "另一个标题", OLD.trim_end_matches('。'), "")?;
        remember(&mut s, "回答", NEW, "讲解顺序")?;
        if change_back {
            remember(&mut s, "回答", OLD, "讲解顺序")?;
        }
        // In an older database only the original label was retired.
        s.db.execute_batch(
            "UPDATE personal SET retired=0 WHERE topic='另一个标题';
            DELETE FROM personal_checks WHERE version=2;
            DELETE FROM stale_personal;",
        )?;
        recall::bind(&s.db, other, "old-thread")?;
        drop(s);
        for _ in 0..2 {
            let s = Store::open(tmp.path())?;
            assert!(!recall::valid(&s.db, other, "old-thread")?);
            assert_eq!(
                s.db.query_row("SELECT quote FROM available_statements", [], |r| r
                    .get::<_, String>(0))?,
                if change_back { OLD } else { NEW }
            );
            assert_eq!(
                s.db.query_row("SELECT count(*) FROM available_statements", [], |r| r
                    .get::<_, i64>(0))?,
                1
            );
            assert_eq!(
                s.db.query_row("SELECT prompt FROM turns WHERE seq=?", [source], |r| r
                    .get::<_, String>(
                    0
                ))?,
                OLD.trim_end_matches('。')
            );
        }
    }
    Ok(())
}

#[test]
fn repeated_suggestions_across_pages_do_not_hide_distinct_numbers() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    remember(&mut s, "初次记录", OLD, "")?;
    for i in 1..=13 {
        remember(
            &mut s,
            &format!("练习{i}"),
            &format!("第{i}项我习惯做{i}次。"),
            "",
        )?;
    }
    remember(&mut s, "另一标题", OLD, "")?;
    s.manage("open", 0, "")?;
    let ask = s.begin("reader", "全部")?;
    let first = search(&s.db, ask, &json!({"query":"","cursor":0}))?;
    let last = search(&s.db, ask, &json!({"query":"","cursor":first["next"]}))?;
    assert_eq!(first["items"].as_array().unwrap().len(), 12);
    assert_eq!(last["items"].as_array().unwrap().len(), 2);
    assert_eq!(last["items"][1]["statement"], "第1项我习惯做1次。");
    assert!(last["next"].is_null());
    assert_eq!(recall::evidence(&s.db, s.active, ask, 1)?["count"], 15);
    Ok(())
}
