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

fn paused_experiment(s: &mut Store, remote: &str) -> Result<(i64, i64)> {
    let (_, turn) = question(s, remote, "复核光路")?;
    s.finish(turn, "已准备", "complete")?;
    s.db.execute(
        "INSERT INTO experiments(project,turn,key,plan,origin,background,state)
         VALUES(?,?,?,json_object('title','复核光路'),'chat',0,'paused')",
        params![s.project, turn, remote],
    )?;
    Ok((turn, s.db.last_insert_rowid()))
}

fn resume(s: &Store, experiment: i64) -> Value {
    crate::execution::lab::command(
        &s.db,
        s.project,
        true,
        &json!({"project":s.project,"experiment":experiment,"control":1,"action":"resume"}),
    )
}

#[test]
fn withdrawal_blocks_stale_experiments_across_restarts() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    let (old, experiment) = paused_experiment(&mut s, "old")?;
    let (missed, _) = paused_experiment(&mut s, "another")?;
    let (independent, _) = paused_experiment(&mut s, "other")?;

    s.db.execute("INSERT INTO stale_personal VALUES(?),(?)", [old, missed])?;
    drop(s);

    for _ in 0..2 {
        let s = Store::open(tmp.path())?;
        assert!(!allowed(&s.db, old, false)?);
        assert!(!check(&s.db, missed, false)?);
        assert!(check(&s.db, independent, false)?);
        assert!(
            resume(&s, experiment)["failure"]
                .as_str()
                .unwrap()
                .contains("依据")
        );
    }
    let s = Store::open(tmp.path())?;
    s.db.execute("INSERT INTO stale_personal VALUES(?)", [independent])?;
    assert!(!allowed(&s.db, independent, false)?);
    Ok(())
}

#[test]
fn restart_preserves_read_only_materials_when_a_paused_experiment_resumes() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    s.project_select(-1, "实验")?;
    s.db.execute(
        "INSERT INTO assets(id,project,name,kind,content)
         VALUES(61,?1,'条件.txt','text','旧条件'),(62,?1,'条件.txt','text','新条件')",
        [s.project],
    )?;
    assert_eq!(s.choose_version(61, 2)?, Some(1));
    let (old, experiment) = paused_experiment(&mut s, "old")?;

    s.db.execute(
        "INSERT INTO material_spans(turn,asset,first,last) VALUES(?1,61,1,2),(?1,61,3,3)",
        [old],
    )?;
    drop(s);

    let mut s = Store::open(tmp.path())?;
    assert!(allowed(&s.db, old, false)?);
    let (recent, _) = paused_experiment(&mut s, "recent")?;
    s.db.execute(
        "INSERT INTO material_spans(turn,asset,first,last) VALUES(?,61,1,1)",
        [recent],
    )?;
    let recorded = guard::current(&s.db)?;
    let (independent, other) = paused_experiment(&mut s, "other")?;
    drop(s);

    let mut s = Store::open(tmp.path())?;
    assert_eq!(s.choose_version(62, 3)?, Some(2));
    assert!(!allowed(&s.db, old, false)?);
    assert!(!check(&s.db, recent, false)?);
    assert!(
        resume(&s, experiment)["failure"]
            .as_str()
            .unwrap()
            .contains("依据")
    );
    assert!(check(&s.db, independent, false)?);
    assert_eq!(resume(&s, other)["page"]["state"], "queued");
    let inputs = s.db.query_row(
        "SELECT count(*),max(at_revision) FILTER (WHERE turn=? AND source=61)
         FROM change_inputs WHERE kind='asset'",
        [recent],
        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
    )?;
    assert_eq!(inputs, (2, recorded));
    Ok(())
}

#[test]
fn daily_an_active_step_gets_only_the_scoped_correction() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    s.db.execute("INSERT INTO devices VALUES('desk','desktop',0,0)", [])?;
    s.device = "desk".into();
    s.project_select(-1, "加工")?;
    let save = |s: &mut Store, label: &str, quote: &str, replaces: i64| -> Result<i64> {
        let full = format!("{quote}顺带解释这次的私人图纸。");
        let (room, id) = question(s, label, &full)?;
        let mut e = crate::personal::Episode::new(&full);
        if replaces > 0 {
            e.call(
                &s.db,
                room,
                id,
                &json!({"action":"search","query":"打印机","cursor":0}),
            )?;
        }
        e.call(&s.db,room,id,&json!({"action":"remember","kind":"fact","topic":"打印机","quote":quote,"replaces":replaces}))?;
        let tx = s.db.unchecked_transaction()?;
        s.finish(id, "旧答还引用了旧条件", "complete")?;
        e.commit(&tx, id)?;
        tx.commit()?;
        Ok(id)
    };
    save(&mut s, "start", "我的打印机能用。", 0)?;
    let (_, other) = question(&mut s, "other", "整理风景相册")?;
    let (room, active) = question(&mut s, "task", "打印机制作支架的步骤")?;
    let update = "我的打印机坏了。";
    let correction = save(&mut s, "new", update, 1)?;
    let changed = read(&s, room, active)?;
    let items = changed["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{changed}");
    assert_eq!(items[0]["turn"], correction);
    assert_eq!(items[0]["excerpt"], update);
    assert_eq!(changed["blocked"], true);
    assert!(check(&s.db, other, false)?);
    let visible = command(&s.db, room, s.project, &json!({"action":"show","id":room}));
    assert_eq!(visible["entry"]["excerpt"], update);
    assert_eq!(visible["entry"]["can_dismiss"], true);
    let result = command(
        &s.db,
        room,
        s.project,
        &json!({"action":"dismiss","id":room,"stamp":visible["status"]["stamp"],"change":visible["entry"]["event"],"turn":active}),
    );
    assert_eq!(result["ok"], true);
    assert!(check(&s.db, active, false)?);
    assert!(!s.db.query_row(
        "SELECT EXISTS(SELECT 1 FROM prior_reads WHERE source=?)",
        [correction],
        |row| row.get::<_, bool>(0)
    )?);
    save(&mut s, "again", "我的打印机修好了。", 2)?;
    assert!(!allowed(&s.db, active, false)?);
    Ok(())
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
fn refresh_retries_after_a_stale_wal_snapshot_or_a_busy_writer() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    let (room, turn) = question(&mut s, "running", "复核光路")?;
    let mut seen = guard::current(&s.db)?;
    let before = seen;
    question(&mut s, "control", "暂停所有任务")?;
    let latest = guard::current(&s.db)?;
    assert!(latest > before);
    s.db.busy_timeout(std::time::Duration::ZERO)?;
    let peer = Connection::open(tmp.path().join("chat.sqlite3"))?;

    // Pin the service's read snapshot while another connection commits.
    {
        let mut stmt = s.db.prepare("SELECT seq FROM turns")?;
        let mut rows = stmt.query([])?;
        assert!(rows.next()?.is_some());
        peer.execute("INSERT INTO nav_order VALUES(-123456,1)", [])?;
        assert!(refresh(&s.db, &mut seen)?.is_empty());
        assert_eq!(seen, before);
    }
    let writer = crate::store::immediate(&peer)?;
    assert!(refresh(&s.db, &mut seen)?.is_empty());
    assert_eq!(seen, before);
    assert_eq!(status(&s.db, room)?["count"], 0);
    assert!(!allowed(&peer, turn, false)?);
    writer.commit()?;

    assert_eq!(refresh(&s.db, &mut seen)?, [room]);
    assert_eq!(seen, latest);
    assert_eq!(status(&s.db, room)?["count"], 1);
    s.db.pragma_update(None, "query_only", true)?;
    assert!(refresh(&s.db, &mut seen)?.is_empty());
    Ok(())
}

#[test]
fn a_progress_question_does_not_cancel_an_explicit_stop_before_dispatch() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    let (room, turn) = question(&mut s, "running", "复核光路")?;
    question(&mut s, "report", "不要停，做到哪了？")?;
    assert!(allowed(&s.db, turn, true)?);
    assert!(check(&s.db, turn, true)?);
    let (_, source) = question(&mut s, "control", "暂停所有任务。现在做到哪了？")?;
    assert!(!allowed(&s.db, turn, false)?);
    assert!(!check(&s.db, turn, false)?);
    let alert = prompt(&s, room);
    assert_eq!(alert["entry"]["source"], source);
    assert!(alert["entry"]["reason"].as_str().unwrap().contains("暂停"));
    Ok(())
}

#[test]
fn separate_clauses_keep_stops_and_corrections_on_their_own_subjects() {
    let mixed = "光路改用新参数，暂停界面开发。资料导入现在做到哪了？";
    assert_eq!(guard::impact("复核光路", mixed), Some("revised"));
    assert_eq!(guard::impact("界面开发", mixed), Some("hold"));
    assert_eq!(guard::impact("资料导入", mixed), Some("uncertain"));
    assert_eq!(
        guard::impact("复核光路", "请调整「光路」参数"),
        Some("uncertain")
    );
    for text in [
        "现在做到哪了？光路先停。",
        "暂停「光路」，现在做到哪了？",
        "光路，先停。其他任务进度怎么样？",
        "也许可以改用棱镜。请暂停光路，进度怎么样？",
        "不要停界面开发，暂停光路。",
        "“不要停”是上一条。光路先停。",
    ] {
        assert_eq!(guard::impact("复核光路", text), Some("hold"), "{text}");
    }
    for text in [
        "不要停，做到哪了",
        "问一下，复核光路现在做到哪了？",
        "别暂停所有任务。现在做到哪了？",
        "光路要不要暂停？",
        "如果光路失败，暂停所有任务。",
        "比如说，暂停所有任务。现在做到哪了？",
        "“暂停所有任务。现在做到哪了？”",
        "请解释「暂停所有任务」的意思。",
        "How far? Don't pause all tasks.",
    ] {
        assert_eq!(guard::impact("复核光路", text), None, "{text}");
    }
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

#[test]
fn local_chat_does_not_become_other_chats_history_or_project_watch_input() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    s.project_select(-1, "同一门课")?;
    let project = s.project;
    let (r, step) = question(&mut s, "open", "整理资料")?;
    let (private, source) = question(&mut s, "private", "整理资料全部停，密笺")?;
    s.db.execute("INSERT INTO local_context VALUES(?)", [private])?;
    s.db.execute("UPDATE change_steps SET isolated=1 WHERE turn=?", [source])?;
    s.finish(source, "密笺 https://hidden.example/", "complete")?;
    let node: i64 = s.db.query_row(
        "SELECT node FROM history_nodes WHERE seq=? AND kind='user'",
        [source],
        |r| r.get(0),
    )?;
    s.db.execute(
        "INSERT INTO history_events(turn,kind,ref) VALUES(?,'review',?)",
        [source, node],
    )?;
    s.db.execute("INSERT INTO history_reviews(id,node,project,prior,adopted,split,correction,undoable) VALUES(?,?,?,0,1,0,0,1)",[s.db.last_insert_rowid(),node,project])?;
    let updates = read(&s, r, step)?;
    assert_eq!(updates["blocked"], true);
    let alert = command(&s.db, r, project, &json!({"action":"show","id":r}));
    let (public, current) = question(&mut s, "read", "继续整理资料")?;
    let history = |turn| {
        crate::recall::read(
            &s.db,
            public,
            current,
            &json!({"turn":turn,"cursor":0,"room_only":false,"query":""}),
        )
    };
    let decisions = call(
        &s.db,
        public,
        current,
        &json!({"action":"decisions","target":0,"cursor":0,"quote":""}),
    )?;
    let brief = context::decisions(&s.db, public, current, false, "继续", 4)?;
    let watched = crate::memory::query(&s.db, project, &json!({"ids":[source],"query":""}))?;
    let hosts = crate::memory::query(&s.db, project, &json!({"public_hosts":["hidden.example"]}))?;
    let mut leaked = vec![];
    for (key, body) in [
        ("direct", format!("{:?}", history(source))),
        ("search", format!("{:?}", history(0)?)),
        ("updates", updates.to_string()),
        ("owner", alert.to_string()),
        ("review", decisions.to_string()),
        ("brief", format!("{brief:?}")),
        ("watch", watched.to_string()),
        ("hosts", hosts.to_string()),
    ] {
        if body.contains("密笺") || body.contains("hidden.example") {
            leaked.push(key);
        }
    }
    assert_eq!(leaked, Vec::<&str>::new());
    assert!(history(source).is_err());
    assert_eq!(alert["entry"]["hidden"], true);
    s.manage("open", private, "")?;
    let same = s.begin("private", "继续")?;
    let prior = crate::recall::read(
        &s.db,
        private,
        same,
        &json!({"turn":source,"cursor":0,"query":"","room_only":false}),
    )?;
    assert!(format!("{prior:?}").contains("密笺"));
    Ok(())
}

#[test]
fn correction_identifies_only_the_reviewed_proposal_in_a_shared_turn() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    let (original, turn) = question(&mut s, "plans", "比较两种采样方式")?;
    s.finish(turn, "两个方案都还在讨论。", "complete")?;
    for title in ["等间隔采样", "随速度采样"] {
        s.db.execute(
            "INSERT INTO experiments(project,turn,key,plan,origin,background,state)
             VALUES(0,?1,?2,json_object('title',?2,'program','非公开代码'),'chat',0,'proposal')",
            params![turn, title],
        )?;
    }
    let experiment = s.db.last_insert_rowid();
    let (other, source) = question(&mut s, "change", "仅限低速时使用。")?;
    s.finish(source, "已记录条件。", "complete")?;
    s.navigate(original)?;
    let graph = |args: Value| crate::history_graph::command(&s.db, s.project, original, &args);
    let stage = graph(json!({"id":original,"seq":turn}));
    let proposals = stage["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["kind"] == "proposal")
        .collect::<Vec<_>>();
    assert_eq!(proposals.len(), 2);
    let node = &proposals
        .iter()
        .find(|p| p["experiment"] == experiment)
        .unwrap()["node"];
    let changed = graph(
        json!({"id":original,"seq":turn,"action":"correct","node":node,
        "source":source,"revision":stage["revision"]}),
    );
    assert_eq!(changed["ok"], true, "{changed}");

    // Only the original proposal title matches this new conversation.
    let (room, current) = question(&mut s, "reader", "随速度")?;
    let brief = || context::decisions(&s.db, room, current, false, "随速度", 4);
    let reviews = || {
        call(
            &s.db,
            room,
            current,
            &json!({"action":"decisions","target":0,"cursor":0,"quote":""}),
        )
    };
    let decisions = brief()?;
    let page = reviews()?;
    let notes = page["items"][0]["reviews"].as_array().unwrap();
    assert_eq!(decisions.len(), 1);
    assert_eq!(notes.len(), 1);
    assert_eq!(decisions[0]["state"], "corrected_by_user");
    assert_eq!(decisions[0]["excerpt"], "仅限低速时使用。");
    assert_eq!(decisions[0]["source_turn"], source);
    assert_eq!(notes[0]["state"], "superseded");
    assert_eq!(notes[0]["replacement"]["turn"], source);
    for item in [&decisions[0], &notes[0]] {
        assert_eq!(item["experiment"], experiment, "{item}");
        assert_eq!(item["proposal_title"], "随速度采样");
        assert!(!item.to_string().contains("等间隔采样"));
        assert!(!item.to_string().contains("非公开代码"));
    }

    s.db.execute("INSERT INTO local_context VALUES(?)", [other])?;
    assert!(brief()?.is_empty());
    let hidden = reviews()?;
    assert!(hidden["items"][0]["reviews"][0]["replacement"].is_null());
    assert!(!hidden.to_string().contains("低速"));
    s.db.execute("DELETE FROM local_context WHERE room=?", [other])?;
    s.db.execute("INSERT INTO local_context VALUES(?)", [original])?;
    assert!(brief()?.is_empty());
    assert!(reviews()?["items"].as_array().unwrap().is_empty());
    Ok(())
}

#[test]
fn late_answers_keep_the_history_warning_on_every_live_page() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    let (room, reader) = question(&mut s, "read", "核对当前决策")?;
    let (_, source) = question(&mut s, "old", "计算旧版")?;
    let (_, stop) = question(&mut s, "stop", "全部暂停")?;
    s.finish(stop, "已停", "complete")?;
    s.db.execute("UPDATE change_steps SET late=1 WHERE turn=?", [source])?;
    s.finish(source, &"旧".repeat(6001), "complete")?;
    let batch = read(&s, room, reader)?;
    let answer = &batch["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["turn"] == source && v["kind"] == "answer")
        .unwrap();
    assert_eq!(answer["late"], true);
    let mut cursor = 0;
    let mut amount = 0;
    loop {
        let page = call(
            &s.db,
            room,
            reader,
            &json!({"action":"passage","target":answer["event"],"cursor":cursor,"quote":""}),
        )?;
        let item = &page["items"][0];
        assert_eq!(item["warning"], answer["warning"]);
        assert!(
            item["warning"]
                .as_str()
                .unwrap()
                .contains("earlier revision")
        );
        amount += item["excerpt"].as_str().unwrap().chars().count();
        if let Some(next) = page["next"].as_i64() {
            cursor = next;
        } else {
            break;
        }
    }
    assert_eq!(amount, 6001);
    Ok(())
}
