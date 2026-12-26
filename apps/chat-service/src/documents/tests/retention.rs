use super::*;

fn purge(s: &mut Store, room: i64, last: i64) -> Result<()> {
    s.manage("move", room, "trash")?;
    s.navigate(room)?;
    s.purge(room, last)
}

fn shared() -> Result<(tempfile::TempDir, Store)> {
    let (tmp, s) = create()?;
    assist(&s.db, 1, json!([{"part":2,"text":"s = vt（米）"}]))?;
    hand(
        &s.db,
        2,
        "foreword",
        json!([{"part":4,"text":"我的前言","keep":true}]),
    )?;
    command(
        &s.db,
        1,
        "desk",
        &json!({"action":"publish","room":1,"doc":1,"base":3,"key":"issue"}),
    )?;
    command(
        &s.db,
        1,
        "desk",
        &json!({"action":"printed","room":1,"doc":1,"base":3,"key":"on-paper"}),
    )?;
    s.db.execute_batch(
        "UPDATE turns SET state='complete' WHERE seq IN (2,3);
        UPDATE rooms SET last_seq=id;",
    )?;
    Ok((tmp, s))
}

fn check_print(db: &Connection, room: i64, html: &str) -> Result<()> {
    let p = command(
        db,
        room,
        "desk",
        &json!({"action":"read","doc":1,"room":room}),
    )?;
    assert_eq!(p["current"], 3);
    assert_eq!(p["parts"][1]["text"], "s = vt（米）");
    assert_eq!(p["parts"][3]["text"], "我的前言");
    assert_eq!(p["parts"][3]["kept"], true);
    assert_eq!(p["follow"]["printed"], true);
    assert_eq!(download(db, room, "phone", &edition(db, room, 3)?)?, html);
    assert_eq!(parts(db, 1, 1)?[1].body, "s = vt");
    assert_eq!(parts(db, 1, 2)?[1].body, "s = vt（米）");
    Ok(())
}

#[test]
fn every_order_of_two_editor_purges_and_project_removal_preserves_the_book() -> Result<()> {
    // Match the two editors, one citation and one unrelated room in
    // verification/Retention.lean. Observe every prefix on the real DB.
    const PROJECT: i64 = 0;
    for order in [
        [PROJECT, 1, 2],
        [PROJECT, 2, 1],
        [1, PROJECT, 2],
        [2, PROJECT, 1],
        [1, 2, PROJECT],
        [2, 1, PROJECT],
    ] {
        let (_tmp, mut s) = shared()?;
        s.db.execute_batch(
            "INSERT INTO projects VALUES(1,'成像');
             UPDATE rooms SET project=1;
             UPDATE documents SET project=1;
             INSERT INTO rooms(id,remote,title) VALUES(4,'outside','无关');
             INSERT INTO document_citations VALUES(3,1,3);",
        )?;
        let html = download(&s.db, 1, "desk", &edition(&s.db, 1, 3)?)?;
        let mut editors = vec![1, 2];
        for action in order {
            if action == PROJECT {
                s.change_project(1, "trash", 1)?;
                s.change_project(1, "purge", 2)?;
            } else {
                s.navigate(action)?;
                purge(&mut s, action, action).with_context(|| format!("{order:?} at {action}"))?;
                editors.retain(|&room| room != action);
            }
            for room in 1..=4 {
                let v = json!({"action":"read","doc":1,"room":room,"version":1});
                let result = command(&s.db, room, "phone", &v);
                if editors.contains(&room) {
                    assert_eq!(result?["can_reuse"], true);
                    check_print(&s.db, room, &html)?;
                } else if room == 3 && !editors.is_empty() {
                    assert_eq!(result?["can_reuse"], false);
                    check_print(&s.db, room, &html)?;
                } else {
                    assert!(result.is_err(), "{order:?} at {action}: room {room}");
                }
            }
            let mut q = s.db.prepare("SELECT room FROM local_context")?;
            let kept = q
                .query_map([], |r| r.get::<_, i64>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            assert_eq!(kept.len(), usize::from(editors.is_empty()));
            if let Some(&room) = kept.first() {
                assert!(room > 4 && access(&s.db, room, 1, true)?.edit);
                check_print(&s.db, room, &html)?;
            }
        }
    }
    Ok(())
}

#[test]
fn discussion_purge_preserves_merged_history_and_exact_print_after_restart() -> Result<()> {
    let (tmp, mut s) = shared()?;
    let html = download(&s.db, 1, "desk", &edition(&s.db, 1, 3)?)?;
    purge(&mut s, 2, 2)?;
    drop(s);
    let s = Store::open(tmp.path())?;
    check_print(&s.db, 1, &html)?;
    assert!(access(&s.db, 2, 1, false).is_err());
    assert_eq!(
        s.db.query_row(
            "SELECT (SELECT count(*) FROM document_links WHERE turn=2)
        +(SELECT count(*) FROM document_versions WHERE author=2)
        +(SELECT count(*) FROM document_requests WHERE origin='turn/2')",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        0
    );
    assert_eq!(
        hand(&s.db, 3, "new", json!([{"part":1,"text":"新版"}]))?["version"],
        4
    );
    Ok(())
}

#[test]
fn a_surviving_citation_never_grants_edit_rights_or_discussion_access() -> Result<()> {
    for removed in [1, 2] {
        let (_tmp, mut s) = shared()?;
        s.db.execute(
            "INSERT INTO turns(seq,room,prompt,state) VALUES(4,3,'查一下这份稿','running')",
            [],
        )?;
        call(&s.db, 3, 4, &json!({"action":"read","doc":1}))?;
        s.db.execute("UPDATE turns SET state='complete' WHERE seq=4", [])?;
        let read = || json!({"action":"read","room":3,"doc":1});
        assert_eq!(command(&s.db, 3, "desk", &read())?["writable"], false);
        s.manage("move", removed, "trash")?;
        assert_eq!(command(&s.db, 3, "desk", &read())?["writable"], false);
        s.navigate(removed)?;
        s.purge(removed, removed)?;
        assert_eq!(command(&s.db, 3, "desk", &read())?["writable"], false);
        assert_eq!(
            s.db.query_row(
                "SELECT count(*) FROM prior_reads WHERE turn=4 AND source=?",
                [removed],
                |r| r.get::<_, i64>(0)
            )?,
            0
        );
        assert!(access(&s.db, 3, 1, true).is_err());
    }
    Ok(())
}

#[test]
fn trash_and_restore_leave_other_editors_their_copy() -> Result<()> {
    for (hidden, kept) in [(1, 2), (2, 1)] {
        let (_tmp, mut s) = shared()?;
        let html = download(&s.db, 1, "desk", &edition(&s.db, 1, 3)?)?;
        s.manage("move", hidden, "trash")?;
        check_print(&s.db, kept, &html)?;
        assert!(edition(&s.db, hidden, 3).is_err());
        s.manage("move", hidden, "inbox")?;
        check_print(&s.db, hidden, &html)?;
    }
    Ok(())
}

#[test]
fn deleted_discussion_removes_proposals_even_when_manual_save_won_the_race() -> Result<()> {
    for manual_first in [true, false] {
        let (_tmp, mut s) = create()?;
        if manual_first {
            hand(&s.db, 1, "mine", json!([{"part":4,"text":"保留文字"}]))?;
        }
        assist(&s.db, 1, json!([{"part":4,"text":"原讨论的提议"}]))?;
        if !manual_first {
            hand(&s.db, 1, "mine", json!([{"part":4,"text":"保留文字"}]))?;
        }
        s.db.execute_batch(
            "UPDATE turns SET state='complete' WHERE seq IN (2,3); UPDATE rooms SET last_seq=id;",
        )?;
        let p = command(&s.db, 1, "desk", &json!({"action":"read","doc":1,"room":1}))?;
        assert_eq!(p["pending"], 1);
        let note = &p["suggestions"][0];
        let accept = json!({"action":"accept","doc":1,"room":1,"suggestion":note["id"],"seen":note["seen"],"key":"late"});
        s.manage("move", 2, "trash")?;
        assert!(command(&s.db, 1, "desk", &accept).is_err());
        let in_trash = command(&s.db, 1, "desk", &json!({"action":"read","doc":1,"room":1}))?;
        assert_eq!(in_trash["pending"], 0);
        s.manage("move", 2, "inbox")?;
        let restored = command(&s.db, 1, "desk", &json!({"action":"read","doc":1,"room":1}))?;
        assert_eq!(restored["pending"], 1);
        purge(&mut s, 2, 2)?;
        assert!(command(&s.db, 1, "desk", &accept).is_err());
        let after = command(&s.db, 1, "desk", &json!({"action":"read","doc":1,"room":1}))?;
        assert_eq!(after["pending"], 0);
        assert_eq!(after["parts"][3]["text"], "保留文字");
    }
    Ok(())
}

#[test]
fn accepted_changes_outlive_the_original_suggestion() -> Result<()> {
    let (_tmp, mut s) = create()?;
    hand(&s.db, 1, "mine", json!([{"part":4,"text":"保留文字"}]))?;
    assist(&s.db, 1, json!([{"part":4,"text":"已经接纳的改动"}]))?;
    s.db.execute_batch(
        "UPDATE turns SET state='complete' WHERE seq IN (2,3); UPDATE rooms SET last_seq=id;",
    )?;
    command(
        &s.db,
        1,
        "desk",
        &json!({"action":"accept","room":1,"doc":1,"suggestion":1,"seen":2,"key":"accept"}),
    )?;
    purge(&mut s, 2, 2)?;
    assert_eq!(parts(&s.db, 1, 4)?[3].body, "已经接纳的改动");
    assert_eq!(
        s.db.query_row("SELECT count(*) FROM document_reviews", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    Ok(())
}

#[test]
fn last_editor_leaves_a_private_manuscript_with_no_original_conversation() -> Result<()> {
    let (tmp, mut s) = create()?;
    s.db.execute_batch(
        "UPDATE turns SET state='complete' WHERE seq IN (2,3); UPDATE rooms SET last_seq=id;",
    )?;
    purge(&mut s, 1, 1)?;
    drop(s);
    let mut s = Store::open(tmp.path())?;
    let (room,last):(i64,i64)=s.db.query_row("SELECT t.room,t.seq FROM documents d JOIN turns t ON t.seq=d.source
       JOIN local_context c ON c.room=t.room WHERE d.id=1 AND t.prompt='' AND t.reply NOT LIKE '%整理考场资料%'",[],|r|Ok((r.get(0)?,r.get(1)?)))?;
    assert_ne!(room, 2);
    assert!(access(&s.db, 2, 1, false).is_err());
    assert!(access(&s.db, 3, 1, false).is_err());
    let mut rows = vec![json!({"seq":last})];
    decorate(&s.db, room, &mut rows)?;
    assert_eq!(rows[0]["documents"][0]["title"], "成像");
    assert!(access(&s.db, room, 1, true)?.edit);
    s.manage("move", room, "trash")?;
    s.navigate(room)?;
    let index = s.index()?;
    let row = index.iter().find(|r| r["id"] == room).unwrap();
    assert_eq!(row["private_manuscript"], "1:1");
    assert_eq!(row["private_title"], "成像");
    assert!(s.purge(room, last).is_err());
    assert!(s.purge_selection(room, last, Some((1, 2))).is_err());
    s.purge_selection(room, last, Some((1, 1)))?;
    assert_eq!(
        s.db.query_row("SELECT count(*) FROM documents WHERE id=1", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    Ok(())
}

#[test]
fn deleting_an_isolated_link_must_not_reveal_the_shared_body() -> Result<()> {
    for room in [1, 2] {
        let (_tmp, mut s) = shared()?;
        s.db.execute("INSERT INTO local_context VALUES(2)", [])?;
        let err = purge(&mut s, room, room).unwrap_err();
        assert!(err.is::<super::super::retention::Notice>() && err.to_string().contains("成像"));
        assert!(access(&s.db, 3 - room, 1, true).is_err());
        assert_eq!(
            s.db.query_row("SELECT count(*) FROM turns WHERE room=?", [room], |r| r
                .get::<_, i64>(0))?,
            1
        );
        s.manage("move", room, "inbox")?;
        s.db.execute("DELETE FROM local_context WHERE room=2", [])?;
        assert_eq!(access(&s.db, room, 1, true)?.version, 3);
    }
    Ok(())
}

#[test]
fn stale_reader_cannot_publish_after_discussion_deletion() -> Result<()> {
    let (_tmp, mut s) = shared()?;
    s.db.execute(
        "INSERT INTO turns(seq,room,prompt,state) VALUES(4,1,'再加一行','running')",
        [],
    )?;
    call(
        &s.db,
        1,
        4,
        &json!({"action":"read","doc":1,"quote":"再加一行"}),
    )?;
    purge(&mut s, 2, 2)?;
    let op = json!({"action":"update","doc":1,"reason":"迟到的改动","base":3,
        "edits":[{"kind":"text","text":"旧请求"}]});
    if let Ok(answer) = call(&s.db, 1, 4, &op) {
        assert_eq!(answer["blocked"], true);
    }
    assert_eq!(access(&s.db, 1, 1, true)?.version, 3);
    assert_eq!(
        s.db.query_row(
            "SELECT (SELECT count(*) FROM document_intents)+(SELECT count(*) FROM document_reads)",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        0
    );
    Ok(())
}

#[test]
fn deleting_creator_uses_an_existing_editor_not_a_reader() -> Result<()> {
    let (_tmp, mut s) = shared()?;
    let html = download(&s.db, 1, "desk", &edition(&s.db, 1, 3)?)?;
    purge(&mut s, 1, 1)?;
    check_print(&s.db, 2, &html)?;
    assert!(
        command(
            &s.db,
            2,
            "desk",
            &json!({"action":"edit","doc":1,"room":2,"base":3,
        "key":"after","edits":[{"part":1,"text":"接着写"}]})
        )?["writable"]
            == true
    );
    let (source, goal): (i64, String) =
        s.db.query_row("SELECT source,goal FROM documents WHERE id=1", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    assert_eq!(source, 2);
    assert!(!goal.contains("整理考场资料"));
    Ok(())
}
