use super::*;
mod sequence;

fn watch(project: bool) -> Result<(tempfile::TempDir, Store, i64, i64)> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    let db = &s.db;
    db.execute("INSERT INTO devices VALUES('desk','desktop',0,0)", [])?;
    if project {
        s.project_select(-1, "复习")?;
    }
    let origin = s.project;
    discovery::authorize(&s.db, origin, true)?;
    let room = discovery::deliver(&s.db, origin, "exam", "发现", "初始材料中的条件")?.unwrap();
    s.project = 0;
    s.active = room;
    change(
        &s.db,
        &Change {
            device: "desk",
            request: "watch",
            room,
            item: 1,
            expected: 1,
            step: 0,
            action: "watch",
            scope: "",
        },
    )?;
    Ok((tmp, s, room, origin))
}
fn supplement(s: &mut Store) -> Result<i64> {
    let seq = s.begin(&s.thread()?.unwrap(), "补充一条需要撤回的依据")?;
    s.db.execute("INSERT INTO turn_trace(turn,tag) VALUES(?,'new')", [seq])?;
    s.finish(seq, "个人答案中的旧条件", "complete")?;
    Ok(seq)
}
fn pending(db: &Connection) -> Result<Vec<i64>> {
    Ok(db
        .prepare(
            "SELECT coalesce(basis,source) FROM work_allowed WHERE state='queued' ORDER BY id",
        )?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

#[test]
fn restart_counts_dispatched_background_work_but_new_evidence_still_qualifies() -> Result<()> {
    let (tmp, mut s, room, _) = watch(false)?;
    let seen = supplement(&mut s)?;
    schedule(&s.db)?;
    assert_eq!(pending(&s.db)?, [seen]);
    s.db.execute(
        "UPDATE work_steps SET state='running',issued=unixepoch(),charge=mode",
        [],
    )?;
    drop(s);
    for _ in 0..2 {
        let s = Store::open(tmp.path())?;
        schedule(&s.db)?;
        assert_eq!(status(&s.db, room)?["state"], "interrupted");
        assert!(pending(&s.db)?.is_empty());
    }
    let mut s = Store::open(tmp.path())?;
    s.active = room;
    let new = supplement(&mut s)?;
    schedule(&s.db)?;
    assert_eq!(pending(&s.db)?, [new]);
    Ok(())
}

#[test]
fn stopping_or_finishing_one_assignment_never_rewinds_a_previous_follow_up() -> Result<()> {
    for stop in [true, false] {
        let (_tmp, mut s, room, _) = watch(false)?;
        let seen = supplement(&mut s)?;
        s.db.execute("UPDATE work_items SET checked=?", [seen])?;
        let assign = Change {
            device: "desk",
            request: "manual",
            room,
            item: 1,
            expected: 2,
            step: 0,
            action: "assign",
            scope: "仅核对题目",
        };
        change(&s.db, &assign)?;
        if stop {
            change(
                &s.db,
                &Change {
                    action: "stop",
                    request: "stop",
                    step: 1,
                    expected: 3,
                    ..assign
                },
            )?;
        } else {
            s.db.execute(
                "UPDATE work_steps SET state='running',issued=unixepoch()",
                [],
            )?;
            let mut session = Session::new(s, mpsc::channel().1);
            Check {
                id: 1,
                room,
                device: "desk".into(),
                attempt: 0,
                reading: pages::Reading::default(),
                spare: false,
            }
            .finish(&mut session, "complete", "已核对")?;
            s = session.db;
        }
        schedule(&s.db)?;
        assert!(pending(&s.db)?.is_empty(), "stop={stop}");
    }
    Ok(())
}

#[test]
fn a_project_finding_uses_relevant_sibling_evidence_without_opening_private_chat() -> Result<()> {
    let (tmp, mut s, room, project) = watch(true)?;
    let _private = supplement(&mut s)?;
    schedule(&s.db)?;
    s.db.execute(
        "UPDATE work_steps SET issued=unixepoch(),state='done',ended=unixepoch()",
        [],
    )?;
    // Age actual persisted activity, including the last charged step. Merely
    // running the scheduler sixty times would still be a same-day test.
    for day in 1..=60 {
        s.db.execute_batch(
            "UPDATE work_items SET touched=touched-86400;
           UPDATE work_steps SET created=created-86400,issued=issued-86400,ended=ended-86400;
           UPDATE history_events SET created=created-86400;
           UPDATE news_state SET opened=opened-86400;",
        )?;
        if day == 30 || day == 60 {
            drop(s);
            s = Store::open(tmp.path())?;
            s.active = room;
        }
        schedule(&s.db)?;
        assert!(pending(&s.db)?.is_empty());
    }
    let (steps, age, issued): (i64, i64, i64) = s.db.query_row(
        "SELECT count(*),unixepoch()-max(ended),count(issued) FROM work_steps",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    assert_eq!((steps, issued), (1, 1));
    assert!(age >= 60 * 86_400);
    let extra = |s: &mut Store, prompt: &str, tag: &str, local: bool| -> Result<i64> {
        s.project = project;
        s.manage("open", 0, "")?;
        let seq = s.begin(tag, prompt)?;
        s.db.execute("INSERT INTO turn_trace(turn,tag) VALUES(?,'new')", [seq])?;
        if local {
            s.db.execute("INSERT INTO local_context VALUES(?)", [s.active])?;
        }
        s.finish(seq, "同项目的另一处回复", "complete")?;
        Ok(seq)
    };
    extra(&mut s, "初始材料中的条件是隐藏的 680 毫米", "hidden", true)?;
    extra(&mut s, "下周运动会买蓝色横幅", "banner", false)?;
    schedule(&s.db)?;
    assert!(pending(&s.db)?.is_empty());
    let source = extra(&mut s, "初始材料中的条件改成 935.2 毫米", "update", false)?;
    let origin_room = s.active;
    schedule(&s.db)?;
    let (c, input) =
        candidate(&s.db, true, &mut 0, |_, _| Ok(true))?.context("new evidence ignored")?;
    assert!(c.spare && input.contains("935.2 毫米"), "{input}");
    assert!(
        !input.contains("680 毫米") && !input.contains("横幅") && !input.contains("需要撤回"),
        "{input}"
    );
    assert!(c.quoted(&s.db, "改成 935.2 毫米")?);
    s.db.execute(
        "UPDATE work_steps SET issued=unixepoch(),attempt=1,state='running' WHERE id=?",
        [c.id],
    )?;
    let mut ses = Session::new(s, mpsc::channel().1);
    c.finish(
        &mut ses,
        "complete",
        r#"{"quote":"改成 935.2 毫米","result":"需复核实际宽度"}"#,
    )?;
    let s = &mut ses.db;
    assert!(s.db.query_row("SELECT EXISTS(SELECT 1 FROM prior_reads p JOIN work_steps s ON s.output=p.turn WHERE p.source=?)",[source],|r|r.get::<_,bool>(0))?);
    assert_eq!(status(&s.db, room)?["has_result"], true);
    extra(s, "初始材料中的条件改成 935.2 毫米。", "repeat", false)?;
    schedule(&s.db)?;
    assert!(pending(&s.db)?.is_empty());
    s.manage("move", origin_room, "trash")?;
    assert!(s.db.query_row(
        "SELECT EXISTS(SELECT 1 FROM stale_personal p JOIN work_steps s ON p.turn=s.output)",
        [],
        |r| r.get::<_, bool>(0)
    )?);
    Ok(())
}

#[test]
fn project_permission_does_not_open_the_independent_conversation() -> Result<()> {
    let (_tmp, mut s, room, project) = watch(true)?;
    let basis = supplement(&mut s)?;
    schedule(&s.db)?;
    assert_eq!(pending(&s.db)?, [1]);
    s.db.execute("UPDATE work_steps SET state='done',ended=unixepoch()", [])?;
    s.db.execute("UPDATE work_items SET checked=source", [])?;
    discovery::authorize(&s.db, 0, true)?;
    schedule(&s.db)?;
    assert_eq!(pending(&s.db)?, [basis]);
    s.db.execute(
        "UPDATE work_steps SET state='running' WHERE ended IS NULL",
        [],
    )?;
    let check = Check {
        id: 2,
        room,
        device: "desk".into(),
        spare: true,
        attempt: 0,
        reading: pages::Reading::default(),
    };
    assert!(check.allowed(&s.db)?);
    discovery::authorize(&s.db, 0, false)?;
    assert!(discovery::allowed(&s.db, project));
    assert!(!check.allowed(&s.db)?);
    discovery::authorize(&s.db, 0, true)?;
    assert!(!check.allowed(&s.db)?);
    assert_eq!(status(&s.db, room)?["state"], "interrupted");
    Ok(())
}

#[test]
fn the_latest_supplement_is_checked_before_and_after_issuing() -> Result<()> {
    for late in [true, false] {
        let (_tmp, mut s, room, _) = watch(false)?;
        let basis = supplement(&mut s)?;
        let mark = |db: &Connection| -> Result<()> {
            if late {
                db.execute("UPDATE change_steps SET late=1 WHERE turn=?", [basis])?;
            } else {
                db.execute(
                    "INSERT INTO change_alerts(turn,event,level) VALUES(?,1,'revised')",
                    [basis],
                )?;
            }
            Ok(())
        };
        mark(&s.db)?;
        schedule(&s.db)?;
        assert!(pending(&s.db)?.is_empty(), "late={late}");
        s.db.execute("UPDATE change_steps SET late=0 WHERE turn=?", [basis])?;
        s.db.execute("DELETE FROM change_alerts WHERE turn=?", [basis])?;
        schedule(&s.db)?;
        assert_eq!(pending(&s.db)?, [basis]);
        s.db.execute(
            "UPDATE work_steps SET state='running',issued=unixepoch()",
            [],
        )?;
        let check = Check {
            id: 1,
            room,
            device: "desk".into(),
            spare: true,
            attempt: 0,
            reading: pages::Reading::default(),
        };
        assert!(check.allowed(&s.db)?);
        mark(&s.db)?;
        assert!(!check.allowed(&s.db)?);
        let mut session = Session::new(s, mpsc::channel().1);
        check.finish(
            &mut session,
            "complete",
            r#"{"quote":"需要撤回的依据","result":"不可展示"}"#,
        )?;
        assert_eq!(status(&session.db.db, room)?["state"], "interrupted");
        assert_eq!(discovery::results::list(&session.db.db, room)?, json!([]));
    }
    Ok(())
}

#[test]
fn withdrawing_a_finding_or_its_supplement_reaches_prior_and_new_results() -> Result<()> {
    for restart in [false, true] {
        for source in [true, false] {
            let (tmp, mut s, room, _) = watch(false)?;
            let basis = supplement(&mut s)?;
            schedule(&s.db)?;
            s.db.execute(
                "UPDATE work_steps SET state='running',issued=unixepoch()",
                [],
            )?;
            let mut session = Session::new(s, mpsc::channel().1);
            let check = Check {
                id: 1,
                room,
                device: "desk".into(),
                spare: true,
                attempt: 0,
                reading: pages::Reading::default(),
            };
            check.finish(
                &mut session,
                "complete",
                r#"{"quote":"需要撤回的依据","result":"关于条件的判断"}"#,
            )?;
            let stale = if source { 1 } else { basis };
            let mut s = session.db;
            let output = discovery::results::list(&s.db, room)?[0]["seq"]
                .as_i64()
                .unwrap();
            let consumer = s.begin(&s.thread()?.unwrap(), "引用跟进结果")?;
            s.db.execute(
                "INSERT OR IGNORE INTO prior_reads VALUES(?,?)",
                [consumer, output],
            )?;
            s.finish(consumer, "依赖结论", "complete")?;

            s.db.execute("INSERT INTO stale_personal VALUES(?)", [stale])?;
            if restart {
                drop(s);
                s = Store::open(tmp.path())?;
            }
            let count: i64 = s.db.query_row(
                "SELECT count(*) FROM stale_personal WHERE turn IN (?,?)",
                [output, consumer],
                |r| r.get(0),
            )?;
            assert_eq!(count, 2, "restart={restart}, source={source}");
        }
    }
    Ok(())
}

#[test]
fn a_short_check_can_pass_a_cold_long_request_without_changing_their_order_of_priority()
-> Result<()> {
    let (_tmp, s, room, _) = watch(false)?;
    s.db.execute(
        "UPDATE turns SET reply=? WHERE room=?",
        params!["长".repeat(12000), room],
    )?;
    schedule(&s.db)?;
    let other = discovery::deliver(&s.db, 0, "second", "题目", "短材料")?.unwrap();
    let watch = Change {
        device: "desk",
        request: "also",
        room: other,
        item: 2,
        expected: 1,
        step: 0,
        action: "watch",
        scope: "",
    };
    change(&s.db, &watch)?;
    schedule(&s.db)?;
    let choose = |idle, bytes| -> Result<_> {
        Ok(candidate(&s.db, idle, &mut 0, |_, size| Ok(size <= bytes))?
            .map(|(c, _)| (c.room, c.spare)))
    };
    assert_eq!(choose(false, 800)?, None);
    assert_eq!(choose(true, 800)?, Some((other, true)));
    assert_eq!(choose(true, 200000)?, Some((room, true)));
    change(
        &s.db,
        &Change {
            action: "assign",
            expected: 2,
            request: "owner",
            ..watch
        },
    )?;
    assert_eq!(choose(false, 0)?, Some((other, false)));
    assert_eq!(choose(true, 0)?, Some((other, false)));
    Ok(())
}

#[test]
fn more_than_one_slice_of_waiting_checks_does_not_starve_the_tail() -> Result<()> {
    let (_tmp, s, _, _) = watch(false)?;
    s.db.execute("UPDATE turns SET reply=?", ["长".repeat(3000)])?;
    schedule(&s.db)?;
    let mut last = 0;
    for item in 2..=16 {
        let key = format!("q{item}");
        let body = if item == 16 {
            "短问题".to_owned()
        } else {
            "长".repeat(3000)
        };
        last = discovery::deliver(&s.db, 0, &key, "一条线索", &body)?.unwrap();
        change(
            &s.db,
            &Change {
                device: "desk",
                request: &key,
                room: last,
                item,
                expected: 1,
                step: 0,
                action: "watch",
                scope: "",
            },
        )?;
        schedule(&s.db)?;
    }
    let mut after = 0;
    assert!(candidate(&s.db, true, &mut after, |_, size| Ok(size < 800))?.is_none());
    assert!(after > 0);
    assert_eq!(
        candidate(&s.db, true, &mut after, |_, size| Ok(size < 800))?
            .unwrap()
            .0
            .room,
        last
    );
    assert_eq!(pending(&s.db)?.len(), 16);
    Ok(())
}

#[derive(Default, Clone)]
struct Model(std::rc::Rc<std::cell::RefCell<Vec<u8>>>);
impl std::io::Write for Model {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl Model {
    fn packets(&self) -> Vec<Value> {
        self.0
            .borrow()
            .split(|&b| b == b'\n')
            .filter(|s| !s.is_empty())
            .map(|s| serde_json::from_slice(s).unwrap())
            .collect()
    }
}

#[test]
fn assignment_wire_includes_sent_supplements_from_the_other_device() -> Result<()> {
    let (tmp, mut store, room, project) = watch(true)?;
    store
        .db
        .execute("INSERT INTO devices VALUES('phone','mobile',0,0)", [])?;
    store.device = "phone".into();
    let extra = supplement(&mut store)?;
    let remote = store.thread()?.unwrap();
    let reply = store.begin(&remote, "再补一个硬指标，投影宽度要有 935.2 毫米。")?;
    store.db.execute(
        "INSERT INTO turn_trace(turn,tag) VALUES(?,'mobile')",
        [reply],
    )?;
    store.finish(reply, "会一起核对。", "complete")?;
    store.device = "desk".into();
    assert!(!discovery::allowed(&store.db, 0) && discovery::allowed(&store.db, project));
    let scope = "请按刚补充的硬指标重新核对原方案";
    change(
        &store.db,
        &Change {
            device: "desk",
            request: "one",
            room,
            item: 1,
            expected: 2,
            step: 0,
            action: "assign",
            scope,
        },
    )?;
    let mut s = Session::new(store, mpsc::channel().1);
    let wire = Model::default();
    s.model = Box::new(wire.clone());
    s.online = true;
    s.next_check(tmp.path())?;
    s.acknowledge(
        tmp.path(),
        json!({"id":1,"result":{"thread":{"id":"check","ephemeral":true},"model":MODEL}}),
    )?;
    let packets = wire.packets();
    let start = &packets.last().unwrap()["params"]["input"][0]["text"];
    let fields: Value = serde_json::from_str(start.as_str().unwrap())?;
    assert_eq!(fields["request"], scope);
    assert_eq!(
        fields["update"],
        "再补一个硬指标，投影宽度要有 935.2 毫米。"
    );
    assert_eq!(
        fields["earlier_updates"][0]["question"],
        "补充一条需要撤回的依据"
    );
    assert!(start.as_str().unwrap().contains("初始材料中的条件"));
    s.db.db
        .execute("INSERT INTO stale_personal VALUES(?)", [extra])?;
    assert!(pages::page(&s.db.db, 1, 0).is_err());
    Ok(())
}

#[test]
fn manual_review_reports_result_files_without_reading_or_resurrecting_them() -> Result<()> {
    for case in ["available", "incomplete", "removed"] {
        let tmp = tempfile::tempdir()?;
        let mut store = Store::open(tmp.path())?;
        store
            .db
            .execute("INSERT INTO devices VALUES('desk','desktop',0,0)", [])?;
        store.device = "desk".into();
        let prior = store.begin("main", "先算第一组")?;
        store.finish(prior, "第一组算完了。", "complete")?;
        let seq = store.begin("main", "算一下，能给我张表吗")?;
        let room = store.active;
        store.finish(seq, "算完了，结果在表里。", "complete")?;
        for (id, turn) in [(51, seq), (52, prior)] {
            store.db.execute(
                "INSERT INTO assets(id,project,room,turn,name,bytes,kind)
                 VALUES(?,0,?,?,'private-name.csv',12,'text')",
                params![id, room, turn],
            )?;
            store.db.execute(
                "INSERT INTO parts(asset,data) VALUES(?,CAST('private-data' AS BLOB))",
                [id],
            )?;
        }
        store.db.execute(
            "INSERT INTO calculations(turn,request,program,file_name,state,asset)
             VALUES(?,'req','private-code','private-name.csv','complete',51)",
            [seq],
        )?;
        manual(
            &store,
            room,
            &json!({"action":"assign","source":seq,"revision":0,"key":"one","scope":"核对这张表"}),
        )?;
        let mut s = Session::new(store, mpsc::channel().1);
        let wire = Model::default();
        s.model = Box::new(wire.clone());
        s.online = true;
        s.next_check(tmp.path())?;
        s.acknowledge(
            tmp.path(),
            json!({"id":1,"result":{"thread":{"id":"check","ephemeral":true},"model":MODEL}}),
        )?;
        s.acknowledge(tmp.path(), json!({"id":2,"result":{"turn":{"id":"one"}}}))?;
        let packets = wire.packets();
        let sent = packets.last().unwrap()["params"]["input"][0]["text"]
            .as_str()
            .unwrap();
        assert!(sent.contains("结果在表里"));
        assert!(!sent.contains("private-"));
        // Another turn's identically named file must never satisfy this check.
        if case == "removed" {
            s.db.db.execute("DELETE FROM assets WHERE id=51", [])?;
        } else if case == "incomplete" {
            s.db.db.execute("DELETE FROM parts WHERE asset=51", [])?;
        }
        s.acknowledge(tmp.path(),json!({"method":"item/agentMessage/delta","params":{"threadId":"check","turnId":"one","delta":"没有列出数值。"}}))?;
        s.acknowledge(tmp.path(),json!({"method":"turn/completed","params":{"threadId":"check","turn":{"id":"one","status":"completed"}}}))?;
        if case == "removed" {
            // Removing the source invalidates the whole pending review.
            let withdrawn: bool = s.db.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM work_steps WHERE state='interrupted' AND output IS NULL)
                 AND NOT EXISTS(SELECT 1 FROM turns WHERE prompt='')",
                [],
                |r| r.get(0),
            )?;
            assert!(withdrawn);
            continue;
        }
        let reply: String =
            s.db.db
                .query_row("SELECT reply FROM turns WHERE prompt=''", [], |r| r.get(0))?;
        assert!(reply.contains("没有列出数值。"));
        assert!(reply.contains("生成 1 个文件"));
        assert!(reply.contains(if case == "incomplete" {
            "0 个可下载"
        } else {
            "1 个可下载"
        }));
        assert!(reply.contains("未检查文件内容"));
        assert!(!reply.contains("private-"));
    }
    Ok(())
}

#[test]
fn a_check_can_read_the_correction_at_the_end_and_discloses_missing_pages() -> Result<()> {
    for continue_reading in [true, false] {
        let tmp = tempfile::tempdir()?;
        let mut store = Store::open(tmp.path())?;
        store
            .db
            .execute("INSERT INTO devices VALUES('desk','desktop',0,0)", [])?;
        store.device = "desk".into();
        let question = format!("{}末尾的更正", "长".repeat(8000));
        let answer = format!("{}末尾的反例", "行".repeat(20000));
        let seq = store.begin("main", &question)?;
        store.finish(seq, &answer, "complete")?;
        let room = store.active;
        manual(
            &store,
            room,
            &json!({"action":"assign","source":seq,"revision":0,"key":"one","scope":"核对最后一段"}),
        )?;
        let mut s = Session::new(store, mpsc::channel().1);
        let wire = Model::default();
        s.model = Box::new(wire.clone());
        s.online = true;
        s.next_check(tmp.path())?;
        let tools = wire.packets()[0]["params"]["dynamicTools"].clone();
        assert_eq!(tools.as_array().unwrap().len(), 1);
        assert_eq!(tools[0]["name"], "read_check_page");
        s.acknowledge(
            tmp.path(),
            json!({"id":1,"result":{"thread":{"id":"check","ephemeral":true},"model":MODEL}}),
        )?;
        s.acknowledge(tmp.path(), json!({"id":2,"result":{"turn":{"id":"one"}}}))?;
        let packets = wire.packets();
        let start: Value = serde_json::from_str(
            packets.last().unwrap()["params"]["input"][0]["text"]
                .as_str()
                .unwrap(),
        )?;
        assert_eq!(start["next"], 1);
        assert!(!start.to_string().contains("末尾的"));
        let mut call = |id: i64, turn: &str, args: Value| -> Result<Value> {
            s.acknowledge(tmp.path(),json!({"id":id,"method":"item/tool/call","params":{"threadId":"check","turnId":turn,"tool":"read_check_page","arguments":args}}))?;
            let packet = wire.packets().pop().unwrap();
            assert_eq!(packet["id"], id);
            Ok(packet["result"].clone())
        };
        assert_eq!(call(40, "other", json!({"cursor":1}))?["success"], false);
        assert_eq!(
            call(41, "one", json!({"cursor":1,"source":3}))?["success"],
            false
        );
        assert_eq!(call(42, "one", json!({"cursor":2}))?["success"], false);
        if continue_reading {
            let part = call(43, "one", json!({"cursor":1}))?;
            assert_eq!(part["success"], true);
            let page: Value =
                serde_json::from_str(part["contentItems"][0]["text"].as_str().unwrap())?;
            assert!(page["next"].is_null());
            assert_eq!(page["question"], "末尾的更正");
            assert_eq!(page["reference"], "末尾的反例");
            assert_eq!(call(44, "one", json!({"cursor":1}))?["success"], false);
        }
        s.acknowledge(tmp.path(),json!({"method":"item/agentMessage/delta","params":{"threadId":"check","turnId":"one","delta":"这是一轮核对"}}))?;
        s.acknowledge(tmp.path(),json!({"method":"turn/completed","params":{"threadId":"check","turn":{"id":"one","status":"completed"}}}))?;
        let body: String =
            s.db.db
                .query_row("SELECT reply FROM turns WHERE prompt=''", [], |r| r.get(0))?;
        assert_eq!(body.contains("未读"), !continue_reading);
        assert_eq!(
            inspection(&s.db.db, room)?["state"],
            if continue_reading { "done" } else { "partial" }
        );
        assert_eq!(
            wire.packets()
                .iter()
                .filter(|p| p["method"] == "turn/start")
                .count(),
            1
        );
    }
    Ok(())
}

#[test]
fn watched_supplement_quotes_only_sent_text_and_stops_on_revocation() -> Result<()> {
    let (_tmp, mut s, _, origin) = watch(false)?;
    let seen = supplement(&mut s)?;
    let prompt = format!("{}补充更正", "行".repeat(8000));
    let reply = format!("{}二次实测", "长".repeat(20000));
    s.db.execute(
        "UPDATE turns SET prompt=?,reply=? WHERE seq=?",
        params![prompt, reply, seen],
    )?;
    schedule(&s.db)?;
    let (mut c, input) = candidate(&s.db, true, &mut 0, |_, _| Ok(true))?.unwrap();
    assert!(c.spare);
    let first: Value = serde_json::from_str(&input)?;
    assert_eq!(first["next"], 1);
    assert!(!input.contains("补充更正"));
    s.db.execute(
        "UPDATE work_steps SET state='running',attempt=attempt+1 WHERE id=?",
        [c.id],
    )?;
    assert!(c.allowed(&s.db)?);
    assert!(c.quoted(&s.db, "初始材料")?);
    assert!(!c.quoted(&s.db, "补充更正")?);
    assert!(!c.quoted(&s.db, "二次实测")?);
    let (part, unread) = pages::page(&s.db, c.id, 1)?;
    assert_eq!(unread, 0);
    let v: Value = serde_json::from_str(&part)?;
    assert_eq!(v["update"], "补充更正");
    assert_eq!(v["answer"], "二次实测");
    discovery::authorize(&s.db, origin, false)?;
    assert!(!c.allowed(&s.db)?);
    assert!(c.more(&s.db, &json!({"cursor":1})).is_err());
    assert!(pages::page(&s.db, c.id, 1).is_err());
    Ok(())
}

#[test]
fn pending_checks_merge_every_intervening_supplement_and_keep_its_provenance() -> Result<()> {
    for long in [false, true] {
        let (_tmp, mut s, room, _) = watch(false)?;
        schedule(&s.db)?;
        let budget = supplement(&mut s)?;
        s.db.execute(
            "UPDATE turns SET prompt=?1,reply='仅考虑方案 A' WHERE seq=?2",
            params![
                format!(
                    "预算 2000 元{}中间段末尾",
                    if long {
                        "远".repeat(8000)
                    } else {
                        String::new()
                    }
                ),
                budget
            ],
        )?;
        let fov = supplement(&mut s)?;
        s.db.execute(
            "UPDATE turns SET prompt='视场角 60 度',reply='确认视场' WHERE seq=?",
            [fov],
        )?;
        schedule(&s.db)?;
        assert_eq!(pending(&s.db)?, [fov]);
        let (c, first) = candidate(&s.db, true, &mut 0, |_, _| Ok(true))?.unwrap();
        assert!(
            first.contains("预算 2000 元") && first.contains("视场角 60 度"),
            "{first}"
        );
        assert_eq!(c.reading.unread > 0, long);
        assert!(c.quoted(&s.db, "预算 2000 元")?);
        assert_eq!(c.quoted(&s.db, "中间段末尾")?, !long);
        if long {
            let (page, n) = pages::page(&s.db, c.id, 1)?;
            assert!(page.contains("中间段末尾") && page.contains("仅考虑方案 A"));
            assert_eq!(n, 0);
        }
        s.db.execute(
            "UPDATE work_steps SET state='running',attempt=1,issued=unixepoch() WHERE id=?",
            [c.id],
        )?;
        assert!(c.allowed(&s.db)?);
        let mut session = Session::new(s, mpsc::channel().1);
        c.finish(
            &mut session,
            "complete",
            r#"{"quote":"预算 2000 元","result":"需要按预算筛选"}"#,
        )?;
        let db = &session.db.db;
        assert_eq!(status(db, room)?["has_result"], true);
        assert_eq!(
            db.query_row("SELECT count(*) FROM work_references", [], |r| r
                .get::<_, i64>(0))?,
            3
        );
        db.execute("INSERT INTO stale_personal VALUES(?)", [budget])?;
        assert!(db.query_row("SELECT EXISTS(SELECT 1 FROM stale_personal WHERE turn=(SELECT output FROM work_steps WHERE output IS NOT NULL))",[],|r|r.get::<_,bool>(0))?);
    }
    Ok(())
}

#[test]
fn invalid_output_is_not_evidence_of_an_empty_review() -> Result<()> {
    for (answer, state) in [
        ("{}", "done"),
        ("not json", "failed"),
        (r#"{"quote":"虚构的引用","result":"猜测"}"#, "failed"),
    ] {
        let (_d, s, room, _) = watch(false)?;
        schedule(&s.db)?;
        let (c, _) = candidate(&s.db, true, &mut 0, |_, _| Ok(true))?.unwrap();
        s.db.execute(
            "UPDATE work_steps SET state='running',attempt=1,issued=unixepoch()",
            [],
        )?;
        let mut session = Session::new(s, mpsc::channel().1);
        c.finish(&mut session, "complete", answer)?;
        let db = &session.db.db;
        let v = status(db, room)?;
        assert_eq!(v["state"], state);
        assert_eq!(v["has_result"], false);
        assert!(db.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM discovery_results)",
            [],
            |r| r.get::<_, bool>(0)
        )?);
        schedule(db)?;
        assert!(pending(db)?.is_empty());
        db.execute(
            "INSERT INTO waiting(room,body) VALUES(?,'汇报进度')",
            [room],
        )?;
        let id = db.last_insert_rowid();
        assert!(speech::reply(db, room, "desk", "q", "汇报进度", id)?);
        let response: String = db.query_row(
            "SELECT reply FROM turns WHERE room=? ORDER BY seq DESC LIMIT 1",
            [room],
            |r| r.get(0),
        )?;
        assert!(!response.contains("查看结果"), "{response}");
        assert_eq!(response.contains("未通过"), state == "failed");
    }
    Ok(())
}

#[test]
fn repeated_failure_before_sending_is_bounded_per_subject_and_new_basis_recovers() -> Result<()> {
    let (_tmp, s, room, _) = watch(false)?;
    schedule(&s.db)?;
    let mut session = Session::new(s, mpsc::channel().1);
    for i in 1..=3 {
        let db = &session.db.db;
        db.execute("UPDATE work_steps SET retry_at=0", [])?;
        let (c, _) = candidate(db, true, &mut 0, |_, _| Ok(true))?.unwrap();
        db.execute(
            "UPDATE work_steps SET state='running',attempt=attempt+1",
            [],
        )?;
        c.finish(&mut session, "failed", "")?;
        let db = &session.db.db;
        schedule(db)?;
        assert!(candidate(db, true, &mut 0, |_, _| Ok(true))?.is_none());
        assert_eq!(
            status(db, room)?["state"],
            if i < 3 { "queued" } else { "failed" }
        );
        assert_eq!(
            db.query_row("SELECT count(*) FROM work_steps", [], |r| r
                .get::<_, i64>(0))?,
            1
        );
    }
    let next = supplement(&mut session.db)?;
    schedule(&session.db.db)?;
    assert_eq!(pending(&session.db.db)?, [next]);
    Ok(())
}

#[test]
fn a_spare_check_cannot_take_the_last_foreground_slot() -> Result<()> {
    let (d, s, room, _) = watch(false)?;
    let mut session = Session::new(s, mpsc::channel().1);
    for id in 1..=7 {
        assert!(session.margins.spare_slot());
        session.start_check(
            Check {
                id,
                room,
                device: "desk".into(),
                spare: true,
                attempt: 1,
                reading: Default::default(),
            },
            String::new(),
            d.path(),
        )?;
    }
    assert!(!session.margins.spare_slot());
    assert!(session.margins.slot());
    change(
        &session.db.db,
        &Change {
            device: "desk",
            request: "owner",
            room,
            item: 1,
            expected: 2,
            step: 0,
            action: "assign",
            scope: "先看这个",
        },
    )?;
    session.next_check(d.path())?;
    assert!(!session.margins.slot());
    assert_eq!(status(&session.db.db, room)?["state"], "running");
    Ok(())
}
