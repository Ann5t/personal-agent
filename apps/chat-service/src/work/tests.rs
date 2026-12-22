use super::*;

fn running_inspection(dir: &Path) -> Result<(Session, Value)> {
    let mut store = Store::open(dir)?;
    store
        .db
        .execute("INSERT INTO devices VALUES('desk','desktop',0,0)", [])?;
    store.device = "desk".into();
    let seq = store.begin("source", "我的方案有没有遗漏？")?;
    let room = store.active;
    store.finish(seq, "提议 A", "complete")?;
    let v = json!({"id":room,"action":"assign","source":seq,"manual":true,"revision":0,
        "key":"once","scope":"看看遗漏的假设"});
    let first = inspection(&store.db, room)?;
    assert_eq!(first["source"], seq);
    assert!(first["can_assign"] == true);
    let mut s = Session::new(store, mpsc::channel().1);
    s.online = true;
    manual(&s.db, room, &v)?;
    manual(&s.db, room, &v)?;
    let mut stale = v.clone();
    stale["key"] = json!("other");
    assert!(manual(&s.db, room, &stale).is_err());
    s.next_check(dir)?;
    s.acknowledge(
        dir,
        json!({"id":1,"result":{"thread":{"id":"a","ephemeral":true},"model":MODEL}}),
    )?;
    s.acknowledge(dir, json!({"id":2,"result":{"turn":{"id":"task"}}}))?;
    s.acknowledge(dir,json!({"method":"item/agentMessage/delta","params":{"threadId":"a","turnId":"task","delta":"缺少边界情况"}}))?;
    Ok((s, stale))
}

fn finish_inspection(s: &mut Session, dir: &Path) -> Result<i64> {
    s.acknowledge(dir,json!({"method":"turn/completed","params":{"threadId":"a","turn":{"id":"task","status":"completed"}}}))?;
    Ok(s.db
        .db
        .query_row("SELECT output FROM work_steps", [], |r| r.get(0))?)
}

#[test]
fn manual_alert_survives_both_completion_orders_before_delivery() -> Result<()> {
    for inspection_first in [false, true] {
        let temp = tempfile::tempdir()?;
        let (mut s, _) = running_inspection(temp.path())?;
        let reply = s.db.begin("source", "下一个问题")?;
        if !inspection_first {
            s.db.finish(reply, "提议 B", "complete")?;
        }
        let output = finish_inspection(&mut s, temp.path())?;
        assert!(output > reply);
        if inspection_first {
            s.db.finish(reply, "提议 B", "complete")?;
        }
        s.db.db.execute("UPDATE attention SET due=0", [])?;
        let alert = s.next_alert("desk")?.context("missing latest alert")?;
        assert_eq!(alert["target"], s.db.active);
        assert_eq!(alert["sequence"], output);
        assert!(s.next_alert("phone")?.is_none());
    }
    Ok(())
}

#[test]
fn manual_alert_keeps_its_lease_when_a_slower_answer_fails() -> Result<()> {
    let temp = tempfile::tempdir()?;

    let (mut s, _) = running_inspection(temp.path())?;
    let reply = s.db.begin("source", "下一个问题")?;
    let output = finish_inspection(&mut s, temp.path())?;
    s.db.db.execute("UPDATE attention SET due=0", [])?;
    assert_eq!(s.next_alert("desk")?.unwrap()["sequence"], output);
    s.db.finish(reply, "无法完成", "failed")?;
    s.delivery_ack("desk", output)?;
    assert!(s.db.db.query_row(
        "SELECT EXISTS(SELECT 1 FROM attention WHERE seq=? AND destination='desk' AND delivered IS NOT NULL)",
        [output],
        |r| r.get::<_, bool>(0)
    )?);
    assert!(s.next_alert("phone")?.is_none());
    Ok(())
}

#[test]
fn one_manual_inspection_needs_neither_a_discovery_nor_a_follow_grant() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let (mut s, mut stale) = running_inspection(temp.path())?;
    let room = s.db.active;
    finish_inspection(&mut s, temp.path())?;
    assert_eq!(inspection(&s.db.db, room)?["state"], "done");
    assert_eq!(
        s.db.db.query_row(
            "SELECT count(*) FROM turns WHERE room=? AND prompt='' AND reply LIKE '%缺少边界情况%'",
            [room],
            |r| r.get::<_, i64>(0)
        )?,
        1
    );
    assert_eq!(
        s.db.db.query_row(
            "SELECT (SELECT count(*) FROM discoveries)+(SELECT count(*) FROM follows)",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        0
    );
    let next = s.db.begin("source", "下一个问题")?;
    s.db.finish(next, "提议 B", "complete")?;
    stale["revision"] = inspection(&s.db.db, room)?["revision"].clone();
    assert!(manual(&s.db, room, &stale).is_err());
    assert_eq!(inspection(&s.db.db, room)?["source"], next);
    Ok(())
}
fn seeded() -> Result<(tempfile::TempDir, Store, i64)> {
    let tmp = tempfile::tempdir()?;
    let s = Store::open(tmp.path())?;
    s.db.execute_batch("INSERT INTO devices VALUES('phone','mobile',0,0),('desk','desktop',0,0);")?;
    discovery::authorize(&s.db, 0, true)?;
    let room = discovery::deliver(&s.db, 0, "topic", "两种选择", "A 与 B 是并行提议")?.unwrap();
    Ok((tmp, s, room))
}
fn act(db: &Connection, c: &Change<'_>) -> Result<bool> {
    let tx = db.unchecked_transaction()?;
    let applied = change(&tx, c)?;
    tx.commit()?;
    Ok(applied)
}
fn first(room: i64) -> Change<'static> {
    Change {
        device: "phone",
        request: "click",
        room,
        item: 1,
        expected: 1,
        step: 0,
        action: "watch",
        scope: "",
    }
}
#[test]
fn independent_interest_survives_a_single_assignment_and_stale_replay() -> Result<()> {
    let (tmp, s, room) = seeded()?;
    let db = &s.db;
    let watch = first(room);
    assert!(act(db, &watch)?);
    assert!(!act(db, &watch)?);
    assert!(
        act(
            db,
            &Change {
                action: "assign",
                ..watch
            }
        )
        .is_err()
    );
    assert_eq!(s.index()?[0]["continued"], false);
    let other = discovery::deliver(db, 0, "B", "另一个问题", "只考虑 B")?.unwrap();
    act(
        db,
        &Change {
            item: 2,
            room: other,
            request: "B",
            ..watch
        },
    )?;
    let assign = Change {
        device: "desk",
        action: "assign",
        request: "check",
        expected: 2,
        scope: "只验证 A",
        ..watch
    };
    act(db, &assign)?;
    assert_eq!(status(db, room)?["scope"], "只验证 A");
    let back = Change {
        action: "return",
        request: "back",
        expected: 3,
        step: 1,
        ..watch
    };
    act(db, &back)?;
    assert!(!act(db, &assign)?);
    assert!(
        act(
            db,
            &Change {
                request: "old",
                ..assign
            }
        )
        .is_err()
    );
    assert_eq!(status(db, other)?["watch"], true);
    assert_eq!(status(db, other)?["active"], false);
    drop(s);
    let s = Store::open(tmp.path())?;
    let db = &s.db;
    let v = status(db, room)?;
    assert_eq!(v["mode"], "spare");
    assert_eq!(v["watch"], true);
    assert_eq!(v["state"], "queued");
    assert_eq!(v["normal"], false);
    discovery::authorize(db, 0, false)?;
    assert_eq!(status(db, room)?["active"], false);
    assert_eq!(status(db, room)?["allowed"], false);
    assert!(
        act(
            db,
            &Change {
                request: "restore",
                expected: 4,
                ..assign
            }
        )
        .is_err()
    );
    act(
        db,
        &Change {
            action: "unwatch",
            request: "cancel",
            expected: 4,
            ..watch
        },
    )?;
    assert_eq!(status(db, room)?["watch"], false);
    assert_eq!(status(db, other)?["watch"], true);
    Ok(())
}

#[test]
fn stop_targets_the_current_step_while_unwatch_leaves_normal_work_intact() -> Result<()> {
    let (_tmp, s, room) = seeded()?;
    let db = &s.db;
    let base = first(room);
    act(db, &base)?;
    act(
        db,
        &Change {
            expected: 2,
            request: "a",
            action: "assign",
            ..base
        },
    )?;
    act(
        db,
        &Change {
            expected: 3,
            request: "b",
            action: "unwatch",
            ..base
        },
    )?;
    assert_eq!(status(db, room)?["normal"], true);
    act(
        db,
        &Change {
            action: "stop",
            request: "stop",
            expected: 3,
            step: 1,
            ..base
        },
    )?;
    act(
        db,
        &Change {
            action: "assign",
            request: "another",
            expected: 5,
            ..base
        },
    )?;
    assert!(
        act(
            db,
            &Change {
                action: "stop",
                request: "late",
                expected: 3,
                step: 1,
                ..base
            }
        )
        .is_err()
    );
    db.execute("UPDATE devices SET revoked=1 WHERE id='phone'", [])?;
    assert_eq!(status(db, room)?["active"], false);
    assert!(
        act(
            db,
            &Change {
                action: "assign",
                request: "old",
                expected: 7,
                ..base
            }
        )
        .is_err()
    );
    Ok(())
}
#[test]
fn stopping_before_ack_interrupts_the_real_turn_and_drops_late_output() -> Result<()> {
    let (tmp, store, room) = seeded()?;
    act(
        &store.db,
        &Change {
            action: "assign",
            ..first(room)
        },
    )?;
    let mut s = Session::new(store, mpsc::channel().1);
    s.online = true;
    s.next_check(tmp.path())?;
    s.acknowledge(
        tmp.path(),
        json!({"id":1,"result":{"thread":{"id":"a","ephemeral":true},"model":MODEL}}),
    )?;
    act(
        &s.db.db,
        &Change {
            action: "stop",
            step: 1,
            expected: 2,
            request: "stop",
            ..first(room)
        },
    )?;
    s.acknowledge(tmp.path(), json!({"id":2,"result":{"turn":{"id":"task"}}}))?;
    assert_eq!(s.seq, 4, "interrupt and unsubscribe");
    assert_eq!(status(&s.db.db, room)?["state"], "cancelled");
    s.acknowledge(tmp.path(),json!({"method":"turn/completed","params":{"threadId":"a","turn":{"id":"task","status":"completed"}}}))?;
    assert_eq!(discovery::results::list(&s.db.db, room)?, json!([]));
    Ok(())
}

#[test]
fn a_midflight_return_does_not_send_twice_or_start_a_chat() -> Result<()> {
    let (tmp, store, room) = seeded()?;
    act(
        &store.db,
        &Change {
            action: "assign",
            ..first(room)
        },
    )?;
    let mut s = Session::new(store, mpsc::channel().1);
    s.online = true;
    s.next_check(tmp.path())?;
    s.acknowledge(
        tmp.path(),
        json!({"id":1,"result":{"thread":{"id":"a","ephemeral":true},"model":MODEL}}),
    )?;
    s.acknowledge(tmp.path(), json!({"id":2,"result":{"turn":{"id":"task"}}}))?;
    act(
        &s.db.db,
        &Change {
            action: "return",
            step: 1,
            expected: 2,
            request: "handover",
            ..first(room)
        },
    )?;
    s.next_check(tmp.path())?;
    assert_eq!(s.seq, 2);
    assert_eq!(status(&s.db.db, room)?["state"], "returning");
    s.acknowledge(tmp.path(),json!({"method":"item/agentMessage/delta","params":{"threadId":"a","turnId":"task","delta":"核对结果"}}))?;
    s.acknowledge(tmp.path(),json!({"method":"turn/completed","params":{"threadId":"a","turn":{"id":"task","status":"completed"}}}))?;
    assert_eq!(status(&s.db.db, room)?["watch"], true);
    assert_eq!(status(&s.db.db, room)?["state"], "done");
    assert_eq!(s.db.index()?[0]["continued"], false);
    assert_eq!(
        discovery::results::list(&s.db.db, room)?
            .as_array()
            .unwrap()
            .len(),
        1
    );
    Ok(())
}

#[test]
fn automatic_routing_does_not_send_plain_progress_or_control_to_the_model() -> Result<()> {
    let (_d, mut store, room) = seeded()?;
    store.navigate(room)?;
    store.device = "phone".into();
    act(
        &store.db,
        &Change {
            action: "assign",
            ..first(room)
        },
    )?;
    let mut s = Session::new(store, mpsc::channel().1);
    let (out, _rx) = mpsc::sync_channel(128);
    s.views.insert(
        s.current,
        crate::View {
            out: Some(out),
            device: "phone".into(),
            active: room,
            depth: 30,
            paired: true,
            ..Default::default()
        },
    );
    let mut send = |text: &str, target: Option<execution::remote::Target>| -> Result<Value> {
        let v =
            json!({"op":"send","id":room,"text":text,"key":text,"executor":"","automatic":true});
        s.receive_reply(&v, text, target)?;
        status(&s.db.db, room)
    };
    let auto = || Some(execution::remote::Target::Auto(vec!["desk".into()]));
    for text in [
        "汇报进度",
        "汇报一下进度",
        "进度怎么样了？",
        "看看进度",
        "现在怎么样",
        "现在怎么样了？",
    ] {
        let flag = send(text, auto())?;
        assert_eq!(flag["state"], "queued");
        assert_eq!(flag["revision"], 2);
    }
    assert_eq!(send("替我跟进。", auto())?["watch"], true);
    let stopped = send("停止这个探索", auto())?;
    assert_eq!(stopped["state"], "cancelled");
    assert_eq!(stopped["watch"], false);
    assert_eq!(send("替我跟进", auto())?["watch"], true);
    assert_eq!(send("取消关注", auto())?["watch"], false);
    send(
        "先暂停",
        Some(execution::remote::Target::Host("explicit".into())),
    )?;
    send("汇报一下进度，然后比较两个新方案", auto())?;
    assert_eq!(
        s.db.db
            .query_row("SELECT count(*) FROM waiting", [], |r| r.get::<_, i64>(0))?,
        2
    );
    Ok(())
}

#[test]
fn returning_an_issued_check_with_scope_closed_keeps_the_owners_result() -> Result<()> {
    let (d, store, room) = seeded()?;
    act(
        &store.db,
        &Change {
            action: "assign",
            ..first(room)
        },
    )?;
    let mut s = Session::new(store, mpsc::channel().1);
    s.online = true;
    s.next_check(d.path())?;
    s.acknowledge(
        d.path(),
        json!({"id":1,"result":{"thread":{"id":"a","ephemeral":true},"model":MODEL}}),
    )?;
    s.acknowledge(d.path(), json!({"id":2,"result":{"turn":{"id":"task"}}}))?;
    discovery::authorize(&s.db.db, 0, false)?;
    let v = status(&s.db.db, room)?;
    assert_eq!(v["issued"], true);
    let request = Change {
        device: "desk",
        action: "return",
        request: "back",
        step: 1,
        expected: v["revision"].as_i64().unwrap(),
        ..first(room)
    };
    assert_eq!(act(&s.db.db, &request).unwrap_err().to_string(), "closed");
    assert!(s.db.db.query_row(
        "SELECT mode='normal' AND charge='normal' AND device='phone' FROM work_steps",
        [],
        |r| r.get::<_, bool>(0)
    )?);
    s.acknowledge(d.path(),json!({"method":"item/agentMessage/delta","params":{"threadId":"a","turnId":"task","delta":"本轮仍有结论"}}))?;
    s.acknowledge(d.path(),json!({"method":"turn/completed","params":{"threadId":"a","turn":{"id":"task","status":"completed"}}}))?;
    assert_eq!(status(&s.db.db, room)?["has_result"], true);
    assert_eq!(status(&s.db.db, room)?["watch"], false);
    Ok(())
}

#[test]
fn retry_stop_only_after_reopening_the_exact_original_inspection() -> Result<()> {
    let d = tempfile::tempdir()?;
    let (mut s, _) = running_inspection(d.path())?;
    let room = s.db.active;
    let mut req = inspection(&s.db.db, room)?;
    req["action"] = "stop".into();
    req["key"] = "stop-here".into();
    s.db.manage("open", 0, "")?;
    assert!(manual(&s.db, room, &req).is_err());
    assert_eq!(status(&s.db.db, room)?["state"], "running");
    s.db.navigate(room)?;
    manual(&s.db, room, &req)?;
    manual(&s.db, room, &req)?;
    assert_eq!(status(&s.db.db, room)?["state"], "stopping");
    Ok(())
}

#[test]
fn late_current_answer_never_falls_back_and_releases_old_manual_checks() -> Result<()> {
    for restart in [false, true] {
        let d = tempfile::tempdir()?;
        let mut s = Store::open(d.path())?;
        s.db.execute("INSERT INTO devices VALUES('desk','desktop',0,0)", [])?;
        s.device = "desk".into();
        let old = s.begin("thread", "旧问题")?;
        s.finish(old, "旧回复", "complete")?;
        let t = s.begin("thread", "本轮问题")?;
        let room = s.active;
        s.finish(t, "本轮回复", "complete")?;
        let req = json!({"action":"assign","key":"once","source":t,"revision":0});
        manual(&s, room, &req)?;
        s.db.execute("UPDATE change_steps SET late=1 WHERE turn=?", [t])?;
        if restart {
            drop(s);
            s = Store::open(d.path())?;
        }
        let mut session = Session::new(s, mpsc::channel().1);
        session.next_idle_check = Instant::now();
        session.next_check(d.path())?;
        let v = inspection(&session.db.db, room)?;
        assert_eq!(v["source"], t);
        assert_eq!(v["state"], "interrupted");
        assert_eq!(v["can_assign"], false);
        assert!(v["label"].as_str().unwrap().contains("过期"));
        assert!(
            manual(
                &session.db,
                room,
                &json!({"action":"assign","key":"again","source":t,"revision":v["revision"]})
            )
            .is_err()
        );
    }
    Ok(())
}
