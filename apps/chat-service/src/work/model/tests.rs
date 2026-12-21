use super::*;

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
    for legacy in [false, true] {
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
            if legacy {
                s.db.execute_batch("DROP TRIGGER detach_history;")?;
                s.db.execute("DELETE FROM prior_reads WHERE turn=?", [output])?;
            }
            s.db.execute("INSERT INTO stale_personal VALUES(?)", [stale])?;
            if legacy {
                drop(s);
                s = Store::open(tmp.path())?;
            }
            let count: i64 = s.db.query_row(
                "SELECT count(*) FROM stale_personal WHERE turn IN (?,?)",
                [output, consumer],
                |r| r.get(0),
            )?;
            assert_eq!(count, 2, "legacy={legacy}, source={source}");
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
        Ok(candidate(&s.db, idle, &mut 0, |size| Ok(size <= bytes))?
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
    assert!(candidate(&s.db, true, &mut after, |size| Ok(size < 800))?.is_none());
    assert!(after > 0);
    assert_eq!(
        candidate(&s.db, true, &mut after, |size| Ok(size < 800))?
            .unwrap()
            .0
            .room,
        last
    );
    assert_eq!(pending(&s.db)?.len(), 16);
    Ok(())
}
