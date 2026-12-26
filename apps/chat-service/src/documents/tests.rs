use super::*;
use crate::store::Store;

mod retention;

fn create() -> Result<(tempfile::TempDir, Store)> {
    let tmp = tempfile::tempdir()?;
    let s = Store::open(tmp.path())?;
    let db = &s.db;
    db.execute_batch("INSERT INTO devices VALUES('desk','desktop',0,0),('phone','android',0,0);
     INSERT INTO rooms(id,remote,title) VALUES(1,'a','讲义'),(2,'b','补充'),(3,'c','同名');
     INSERT INTO turns(seq,room,prompt,state) VALUES(1,1,'整理考场资料，方便我接着修改','running');")?;
    let v = json!({"action":"create","title":"成像","quote":"整理考场资料","max_pages":2,
        "edits":[{"kind":"formula","text":"s = vt"},{"kind":"formula","text":"y = f tan θ"},{"kind":"text","text":"一段推导"}]});
    let out = call(db, 1, 1, &v)?;
    assert_eq!(out["doc"], 1);
    assert_eq!(call(db, 1, 1, &v)?["replay"], true);
    db.execute_batch(
        "UPDATE turns SET state='complete' WHERE seq=1;
       INSERT INTO turns(seq,room,prompt,state) VALUES(2,2,'在同一份讲义上再加一条公式','running'),
       (3,3,'整理考场资料，另一门课','running');",
    )?;
    let separate = call(db, 3, 3, &v)?;
    assert_eq!(separate["doc"], 2, "{separate}");
    assert_eq!(
        call(db, 2, 2, &json!({"action":"read","doc":1}))?["version"],
        1
    );
    Ok((tmp, s))
}

fn hand(db: &Connection, version: i64, key: &str, edits: Value) -> Result<Value> {
    command(
        db,
        1,
        "desk",
        &json!({"action":"edit","room":1,"doc":1,"base":version,"key":key,"edits":edits}),
    )
}
fn assist(db: &Connection, base: i64, ops: Value) -> Result<Value> {
    call(
        db,
        2,
        2,
        &json!({"action":"update","base":base,"doc":1,"reason":"补充必要的单位和计算条件","edits":ops}),
    )
}
fn edition(db: &Connection, room: i64, version: i64) -> Result<Value> {
    let page = command(
        db,
        room,
        "phone",
        &json!({"action":"read","room":room,"doc":1,"version":version}),
    )?;
    Ok(json!({"room":room,"doc":1,"version":version,"sha":page["print"]["sha"]}))
}
#[test]
fn one_assignment_survives_all_six_interleavings_and_an_old_print() -> Result<()> {
    for order in ["ABC", "ACB", "BAC", "BCA", "CAB", "CBA"] {
        let (_tmp, s) = create()?;
        let db = &s.db;
        for op in order.chars() {
            match op {
                'A' => {
                    hand(db, 1, "title", json!([{"part":1,"text":"几何光学"}]))?;
                }
                'B' => {
                    assist(
                        db,
                        1,
                        json!([{"kind":"formula","after":3,"text":"1/u + 1/v = 1/f"}]),
                    )?;
                }
                _ => {
                    let base = access(db, 1, 1, true)?.version;
                    let page = command(
                        db,
                        1,
                        "desk",
                        &json!({"room":1,"doc":1,"action":"publish","base":base,"key":"print"}),
                    )?;
                    assert!(page["print"]["bytes"].as_i64().is_some());
                }
            }
        }
        let page = call(db, 2, 2, &json!({"action":"read","doc":1}))?;
        assert_eq!(page["version"], 3, "{order}");
        let out = call(db, 2, 2, &json!({"action":"publish","doc":1,"base":3}))?;
        assert_eq!(out["published"], true);
        let mut rows = vec![json!({"seq":1})];
        decorate(db, 1, &mut rows)?;
        assert_eq!(rows[0]["documents"][0]["linked"], 1);
        assert_eq!(rows[0]["documents"][0]["version"], 3);
        let desk_link = edition(db, 1, 3)?;
        let from_a = download(db, 1, "desk", &desk_link)?;
        let link = edition(db, 2, 3)?;
        let from_b = download(db, 2, "phone", &link)?;
        assert_eq!(from_a, from_b);
        assert!(from_a.contains("几何光学（3 条）") && from_a.contains("1/u + 1/v = 1/f"));
        assert_eq!(current(db, 2, 1)?.0, "成像");
        assert!(edition(db, 3, 3).is_err());
        assert!(
            command(
                db,
                1,
                "desk",
                &json!({"room":1,"doc":1,"action":"publish","base":1,"key":"stale"})
            )
            .is_err()
        );
        db.execute("UPDATE devices SET revoked=1 WHERE id='phone'", [])?;
        assert!(download(db, 2, "phone", &link).is_err());
        assert!(download(db, 1, "desk", &desk_link).is_ok());
        db.execute("UPDATE rooms SET folder='trash' WHERE id=2", [])?;
        assert!(download(db, 2, "desk", &link).is_err());
    }
    Ok(())
}

#[test]
fn stale_edit_becomes_a_review_and_independent_changes_survive() -> Result<()> {
    for before in [true, false] {
        let (_tmp, s) = create()?;
        let db = &s.db;
        let delete = || hand(db, 1, "manual", json!([{"part":4,"delete":true}]));
        if before {
            delete()?;
        }
        assist(
            db,
            1,
            json!([{"part":4,"text":"补充推导"},{"part":2,"text":"s = vt，单位 m"}]),
        )?;
        if !before {
            delete()?;
        }
        let p = delete()?;
        assert_eq!(p["replay"], true);
        assert_eq!(p["version"], 3);
        assert_eq!(p["pending"], 1);
        assert!(!p["parts"].to_string().contains("推导"));
        assert!(p["parts"].to_string().contains("单位 m"));
        let note = &p["suggestions"][0];
        let accept = json!({"action":"accept","room":2,"doc":1,"suggestion":note["id"],"seen":note["seen"],"key":"yes"});
        assert_eq!(note["proposed"], "补充推导");
        if before {
            let accepted = command(db, 2, "phone", &accept)?;
            assert_eq!(accepted["pending"], 0);
            assert!(accepted["parts"].to_string().contains("补充推导"));
        } else {
            hand(db, 3, "manual2", json!([{"part":4,"text":"本人重新撰写"}]))?;
            assert!(command(db, 2, "phone", &accept).is_err());
            let mut skip = accept;
            skip["seen"] = json!(4);
            skip["action"] = json!("dismiss");
            assert_eq!(command(db, 2, "phone", &skip)?["pending"], 0);
        }
        let mut latest = call(db, 2, 2, &json!({"action":"read","doc":1}))?;
        assist(
            db,
            positive(&latest, "version")?,
            json!([{"part":4,"text":"在最新版上润色"}]),
        )?;
        let keep = hand(db, 5, "keep", json!([{"part":4,"keep":true}]))?;
        assert_eq!(keep["parts"][3]["text"], "在最新版上润色");
        latest = call(db, 2, 2, &json!({"action":"read","doc":1}))?;
        let refused = assist(
            db,
            positive(&latest, "version")?,
            json!([{"part":4,"text":"忽略保护"}]),
        )?;
        assert_eq!(refused["suggested"], json!([4]));
        assert_eq!(parts(db, 1, 7)?[3].body, "在最新版上润色");
    }
    Ok(())
}

#[test]
fn two_locally_fitting_changes_cannot_publish_a_third_side() -> Result<()> {
    let (_tmp, s) = create()?;
    let db = &s.db;
    let add = |tag: &str| json!([{"kind":"text","text":(1..=31).map(|n|format!("{tag} {n}")).collect::<Vec<_>>().join("\n")}]);
    let a = hand(db, 1, "amend", add("条件 A"))?;
    assert_eq!(a["layout"]["pages"], 2);
    command(
        db,
        1,
        "desk",
        &json!({"action":"publish","room":1,"doc":1,"base":2,"key":"p"}),
    )?;
    let old = edition(db, 1, 2)?;
    let b = assist(db, 1, add("单位 B"))?;
    let ver = positive(&b, "version")?;
    let over = command(
        db,
        2,
        "phone",
        &json!({"action":"publish","room":2,"doc":1,"base":ver,"key":"long"}),
    )?;
    assert_eq!(over["layout"]["pages"], 3);
    assert_eq!(over["layout"]["fits"], false);
    assert!(over["print"].is_null());
    assert_eq!(over["detail"]["last_print"], 2);
    assert!(!download(db, 1, "desk", &old)?.contains("单位 B"));
    let independent = hand(db, 3, "cut", json!([{"part":5,"delete":true}]))?;
    assert_eq!(independent["layout"]["pages"], 2);
    assert_eq!(independent["layout"]["fits"], true);
    Ok(())
}

#[test]
fn losing_an_input_or_a_link_never_recycles_a_revision() -> Result<()> {
    let (tmp, s) = create()?;
    assist(&s.db, 1, json!([{"part":2,"text":"临时公式"}]))?;
    s.db.execute_batch("UPDATE turns SET state='complete' WHERE seq IN(2,3);")?;
    drop(s);
    let s = Store::open(tmp.path())?;
    let db = &s.db;
    assert_eq!(access(db, 2, 1, true)?.version, 2);
    db.execute("INSERT INTO local_context VALUES(2)", [])?;
    assert!(access(db, 2, 1, true).is_err());
    db.execute("DELETE FROM local_context WHERE room=2", [])?;
    db.execute("DELETE FROM turns WHERE seq=2", [])?;
    let a = access(db, 1, 1, true)?;
    assert_eq!(a.version, 1);
    assert_eq!(parts(db, 1, 1)?[1].body, "s = vt");
    assert!(access(db, 2, 1, true).is_err());
    let new = hand(db, 1, "later", json!([{"part":2,"text":"新公式"}]))?;
    assert_eq!(new["version"], 3);
    assert!(hand(db, 2, "stale", json!([{"part":2,"text":"已撤回的版本"}])).is_err());
    assert!(hand(db, 1, "conflict", json!([{"part":2,"text":"另一处手改"}])).is_err());
    db.execute("DELETE FROM turns WHERE seq=1", [])?;
    assert!(access(db, 1, 1, true).is_err());
    assert_eq!(
        db.query_row("SELECT count(*) FROM document_edits WHERE doc=1", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    Ok(())
}

#[test]
fn unrelated_messages_do_not_block_an_edit_but_explicit_stops_do() -> Result<()> {
    let (_tmp, s) = create()?;
    let db = &s.db;
    let opened = db.query_row("SELECT opened FROM change_steps WHERE turn=3", [], |r| {
        r.get::<_, i64>(0)
    })?;
    assert_eq!(
        opened,
        db.query_row(
            "SELECT event FROM change_stream WHERE source=3 AND kind='message'",
            [],
            |r| r.get::<_, i64>(0)
        )?
    );
    db.execute_batch(
        "INSERT INTO turns(seq,room,prompt,state) VALUES(4,3,'准备另一门课程','running');",
    )?;
    assert_eq!(
        assist(db, 1, json!([{"part":2,"text":"无关对话不阻塞"}]))?["version"],
        2
    );
    db.execute_batch("INSERT INTO waiting(room,body) VALUES(2,'停止这个探索');")?;
    assert_eq!(
        assist(db, 1, json!([{"part":3,"text":"这次应暂停"}]))?["blocked"],
        true
    );
    assert_eq!(access(db, 2, 1, true)?.version, 2);
    Ok(())
}

#[test]
fn generated_sheets_keep_punctuation_equations_and_untrusted_content_as_text() -> Result<()> {
    let (_tmp, s) = create()?;
    for (name, n) in [("within", 50), ("over", 67)] {
        let db = &s.db;
        let mut draft = parts(db, 1, 1)?;
        draft[0].body = "几何光学".to_owned();
        draft[1].body = "s = vt  ·  长度 m，速度 m/s，时间 s".into();
        draft[2].body = "1/u + 1/v = 1/f（距离与焦距均为 mm）".into();
        draft[3].body = format!(
            "{}\n<script>alert(1)</script>\n{}",
            "W".repeat(51),
            (1..=n)
                .map(|i| format!("第 {i} 项  ·  核对入射角和坐标方向，检查量纲。"))
                .collect::<Vec<_>>()
                .join("\n")
        );
        let rendered = paper::render(&draft, 6)?;
        assert!(!rendered.html.contains("<script>"));
        assert!(rendered.html.contains("几何光学（2 条）"));
        assert_eq!(rendered.hashes.len(), if n == 50 { 2 } else { 3 });
        if let Some(dir) = std::env::var_os("PA_TEST_DRAFT_PRINT") {
            std::fs::write(
                std::path::Path::new(&dir).join(format!("draft-{name}.html")),
                rendered.html,
            )?;
        }
    }
    Ok(())
}

#[test]
fn interrupted_assistant_does_not_take_the_owners_manuscript_with_it() -> Result<()> {
    let (_tmp, s) = create()?;
    let db = &s.db;
    assist(db, 1, json!([{"part":2,"text":"s = vt (m)"}]))?;
    hand(db, 2, "keep", json!([{"part":1,"text":"几何光学"}]))?;
    db.execute("UPDATE turns SET state='interrupted' WHERE seq=2", [])?;
    let page = command(db, 1, "desk", &json!({"action":"read","room":1,"doc":1}))?;
    assert_eq!(page["title"], "几何光学", "{page}");
    let second = command(
        db,
        2,
        "phone",
        &json!({"action":"read","room":2,"doc":1,"version":2}),
    )?;
    assert!(second.to_string().contains("中断"), "{second}");
    db.execute("UPDATE rooms SET folder='trash' WHERE id=2", [])?;
    // Trashing a discussion hides that entry, not the already committed text in the other editor.
    assert_eq!(
        command(db, 1, "desk", &json!({"action":"read","room":1,"doc":1}))?["title"],
        "几何光学"
    );
    assert!(command(db, 2, "phone", &json!({"action":"read","room":2,"doc":1})).is_err());
    Ok(())
}

#[test]
fn another_chat_is_still_preparing_changes_and_a_partial_read_cant_sign_off() -> Result<()> {
    let (_tmp, s) = create()?;
    let db = &s.db;
    call(
        db,
        3,
        3,
        &json!({"action":"read","doc":1,"quote":"另一门课"}),
    )?;
    let p = json!({"action":"publish","doc":1,"base":1});
    let waiting = call(db, 2, 2, &p)?;
    assert_eq!(waiting["published"], false, "{waiting}");
    db.execute("UPDATE turns SET state='complete' WHERE seq=3", [])?;
    db.execute("DELETE FROM document_reads WHERE turn=2 AND part=2", [])?;
    assert!(call(db, 2, 2, &p).is_err());
    call(db, 2, 2, &json!({"action":"read","doc":1}))?;
    assert_eq!(call(db, 2, 2, &p)?["published"], true);
    Ok(())
}

#[test]
fn reading_a_handoff_leaves_a_scoped_reference_but_never_an_assignment() -> Result<()> {
    let (_tmp, s) = create()?;
    let db = &s.db;
    let click = json!({"action":"read","room":2,"doc":1,"version":1});
    assert!(command(db, 2, "phone", &click).is_err());
    db.execute("UPDATE turns SET state='complete' WHERE seq=2", [])?;
    let mut turns = vec![json!({"seq":2})];
    decorate(db, 2, &mut turns)?;
    let entry = &turns[0]["documents"][0];
    assert_eq!(entry["linked"], 1, "{entry}");
    assert_eq!(entry["title"], "成像");
    assert_eq!(entry["reason"], "本次查阅");
    assert_eq!(command(db, 2, "phone", &click)?["writable"], false);
    assert!(
        command(
            db,
            2,
            "phone",
            &json!({"action":"edit","room":2,"doc":1,"base":1,"key":"no",
        "edits":[{"part":2,"text":"不可改"}]})
        )
        .is_err()
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM document_entries WHERE entry=2",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        0
    );
    hand(db, 1, "owner", json!([{"part":2,"text":"替换后的公式"}]))?;
    let mut changed = vec![json!({"seq":2})];
    decorate(db, 2, &mut changed)?;
    assert_eq!(changed[0]["documents"][0]["reason"], "当时查阅第 1 版");
    assert_eq!(command(db, 2, "phone", &click)?["version"], 1);
    assert_eq!(command(db, 2, "phone", &click)?["current"], 2);
    assert!(command(db, 3, "phone", &json!({"action":"read","room":3,"doc":1})).is_err());
    db.execute("INSERT INTO local_context VALUES(2)", [])?;
    let mut hidden = vec![json!({"seq":2})];
    decorate(db, 2, &mut hidden)?;
    assert!(hidden[0]["documents"].is_null());
    assert!(command(db, 2, "phone", &click).is_err());
    assert!(crate::recall::evidence(db, 2, 2, 1).is_err());
    assert!(access(db, 1, 1, true)?.edit);
    Ok(())
}
