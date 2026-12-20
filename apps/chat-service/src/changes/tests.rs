use super::*;
use crate::store::Store;

fn question(s: &mut Store, remote: &str, prompt: &str) -> Result<(i64, i64)> {
    s.manage("open", 0, "")?;
    let turn = s.begin(remote, prompt)?;
    Ok((s.active, turn))
}
fn read(s: &Store, room: i64, turn: i64) -> Result<Value> {
    call(
        &s.db,
        room,
        turn,
        &json!({"action":"read","target":0,"cursor":0,"quote":""}),
    )
}
fn prompt(s: &Store, room: i64) -> Value {
    command(&s.db, room, 0, &json!({"action":"show","id":room}))
}
fn correct(s: &Store, room: i64, v: &Value, action: &str) -> Value {
    command(
        &s.db,
        room,
        0,
        &json!({"id":room,"action":action,"change":v["entry"]["event"],"turn":v["entry"]["turn"],"stamp":v["status"]["stamp"]}),
    )
}

#[test]
fn new_turn_reads_by_effect_order_and_acknowledgement_cannot_approve_a_step() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    let (r, t) = question(&mut s, "first", "实现界面中的按钮")?;
    let (r2, t2) = question(&mut s, "second", "界面还有个想法")?;
    let (_, t3) = question(&mut s, "third", "界面全部停")?;
    s.finish(t3, "先停", "complete")?;
    s.finish(t2, "更早开始但更晚到达的答复", "complete")?;
    let result = read(&s, r, t)?;
    let items = result["items"].as_array().unwrap();
    assert_eq!(items.last().unwrap()["turn"], t2);
    assert_eq!(items.last().unwrap()["kind"], "answer");
    assert_eq!(result["blocked"], true);
    assert!(
        crate::recall::read(
            &s.db,
            r,
            t,
            &json!({"turn":t3,"query":"","cursor":0,"room_only":false})
        )
        .is_err()
    );
    let before = prompt(&s, r);
    assert_eq!(before["entry"]["source"], t3, "{before}");
    assert_ne!(before["entry"]["source_room"], r2);
    let (_, t4) = question(&mut s, "fourth", "界面改为纯文本")?;
    s.finish(t4, "第二次改动", "complete")?;
    assert!(!check(&s.db, t, false)?);
    assert_eq!(correct(&s, r, &before, "dismiss")["ok"], false);
    let v = prompt(&s, r);
    assert_eq!(v["entry"]["source"], t4);
    let remaining = correct(&s, r, &v, "dismiss");
    assert_eq!(remaining["entry"]["source"], t3);
    let noted = correct(&s, r, &remaining, "noted");
    assert!(noted["entry"].is_null());
    assert!(!allowed(&s.db, t, false)?);
    Ok(())
}

#[test]
fn a_hidden_or_unrelated_message_cannot_leak_but_a_stop_is_enforced() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    let (room, step) = question(&mut s, "here", "界面第一版")?;
    s.db.execute("INSERT INTO local_context VALUES(?)", [room])?;
    s.db.execute("UPDATE change_steps SET isolated=1 WHERE turn=?", [step])?;
    let (_, update) = question(&mut s, "separate", "界面全部停，私人备注")?;
    s.finish(update, "私人回复", "complete")?;
    let v = read(&s, room, step)?;
    assert_eq!(v["blocked"], true);
    assert!(!v.to_string().contains("私人"));
    let tip = prompt(&s, room);
    assert!(
        tip["entry"]["hidden"] == true && tip["entry"]["source_room"].is_null(),
        "{tip}"
    );
    assert!(!tip.to_string().contains("私人"));
    assert_eq!(correct(&s, room, &tip, "dismiss")["ok"], false);
    s.project_select(-1, "另一个课题")?;
    let (_, t2) = question(&mut s, "another project", "界面第一版")?;
    assert!(check(&s.db, t2, true)?);
    Ok(())
}

#[test]
fn a_model_can_request_a_review_of_a_seen_target_but_cannot_clear_it_or_guess_an_id() -> Result<()>
{
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    let (r, t) = question(&mut s, "prior", "设计棱镜")?;
    let (source, new) = question(&mut s, "new", "保持光程恒定")?;
    let args = json!({"action":"flag","target":t,"cursor":0,"quote":"保持光程恒定"});
    assert!(call(&s.db, source, new, &args).is_err());
    let tx = s.db.unchecked_transaction()?;
    let m = prime(&tx, source, new, "保持光程恒定", false)?.unwrap();
    assert!(m.to_string().contains("设计棱镜"));
    tx.commit()?;
    assert!(
        call(
            &s.db,
            source,
            new,
            &json!({"action":"flag","target":t,"cursor":0,"quote":"不属于原话"})
        )
        .is_err()
    );
    assert_eq!(call(&s.db, source, new, &args)?["permission"], false);
    assert!(
        call(
            &s.db,
            source,
            new,
            &json!({"action":"dismiss","target":t,"cursor":0})
        )
        .is_err()
    );
    assert!(!check(&s.db, t, false)?);
    s.finish(new, "提醒", "complete")?;
    let tip = prompt(&s, r);
    assert_eq!(tip["entry"]["kind"], "flag");
    assert_eq!(correct(&s, r, &tip, "dismiss")["ok"], true);
    assert!(check(&s.db, t, false)?);
    Ok(())
}

#[test]
fn the_gap_between_scheduling_and_actual_dispatch_only_blocks_affected_work() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    let (_, t) = question(&mut s, "import", "导入全部课堂资料")?;
    let (_, c) = question(&mut s, "design", "实现界面")?;
    let mut latest = 0;
    refresh(&s.db, &mut latest)?;
    question(&mut s, "control", "界面全部停")?;
    assert!(allowed(&s.db, t, false)?);
    assert!(!allowed(&s.db, c, false)?);
    refresh(&s.db, &mut latest)?;
    assert!(allowed(&s.db, t, false)?);
    assert!(!allowed(&s.db, c, false)?);
    Ok(())
}

#[test]
fn repeated_queued_edits_cannot_leave_a_stale_stop_or_skip_a_new_one() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    let (room, t) = question(&mut s, "old", "转速测量")?;
    let (other, _) = question(&mut s, "other", "看看进度")?;
    s.db.execute(
        "INSERT INTO waiting(room,body) VALUES(?,'暂停转速测量')",
        [other],
    )?;
    assert!(!check(&s.db, t, false)?);
    let tip = prompt(&s, room);
    s.db.execute(
        "UPDATE waiting SET body='以后要不要试一下转速测量？' WHERE room=?",
        [other],
    )?;
    assert!(check(&s.db, t, false)?);
    assert_eq!(correct(&s, room, &tip, "dismiss")["ok"], false);
    s.db.execute(
        "UPDATE waiting SET body='转速测量改为新方法' WHERE room=?",
        [other],
    )?;
    assert!(!check(&s.db, t, false)?);
    s.db.execute("DELETE FROM waiting WHERE room=?", [other])?;
    assert!(check(&s.db, t, false)?);
    Ok(())
}
