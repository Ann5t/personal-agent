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
fn manual_alert_keeps_its_lease_after_upgrading_an_older_trigger() -> Result<()> {
    let temp = tempfile::tempdir()?;
    Store::open(temp.path())?.db.execute_batch(
        "DROP TRIGGER attention_done;
         CREATE TRIGGER attention_done AFTER UPDATE OF state ON turns
         WHEN OLD.state='running' AND NEW.state IN ('complete','failed') BEGIN
           INSERT OR REPLACE INTO attention(room,seq,kind) VALUES(NEW.room,NEW.seq,NEW.state);
         END;",
    )?;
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
