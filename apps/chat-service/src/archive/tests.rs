use super::*;
use std::io::{Cursor, Write};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

const RAW: &[u8] = b"local patch\n";
fn fixture() -> Vec<Value> {
    vec![
        json!({"kind":"project","id":"a","title":"Physics"}),
        json!({"kind":"project","id":"b","title":"Physics"}),
        json!({"kind":"chat","id":"c","title":"Current","project":"a","state":"archived"}),
        json!({"kind":"chat","id":"other","title":"Other","project":"b"}),
        json!({"kind":"message","id":"m","role":"user","chat":"c","selected":true,"text":"我喜欢蓝色。","order":1}),
        json!({"kind":"message","id":"n","role":"assistant","chat":"c","selected":false,"text":"old answer","order":2}),
        json!({"kind":"message","id":"l","role":"assistant","chat":"c","selected":true,"text":"final","order":2}),
        json!({"kind":"message","id":"x","role":"assistant","chat":"other","selected":true,"text":"other project"}),
        json!({"kind":"file","id":"f","project":"a","title":"hand.diff","digest":sha(RAW),"bytes":RAW.len()}),
        json!({"kind":"file","id":"g","project":"b","title":"copy.diff","digest":sha(RAW),"bytes":RAW.len()}),
        json!({"kind":"file","id":"h","project":"a","chat":"c","title":"missing.pdf","state":"missing"}),
        json!({"kind":"file","id":"i","project":"a","chat":"private","title":"private.txt","digest":sha(RAW),"bytes":RAW.len()}),
        json!({"kind":"memory","id":"forbidden","role":"user","text":"仅限本次，我喜欢绿色。"}),
        json!({"kind":"memory","id":"guess","role":"assistant","state":"inferred","text":"喜欢绿色。"}),
        json!({"kind":"task","id":"work","state":"unfinished","text":"run old job"}),
        json!({"kind":"plugin","id":"p","state":"installed","title":"example"}),
        json!({"kind":"setting","id":"s","text":"grant permissions"}),
    ]
}
fn bundle(rows: &[Value], account: &str, data: &[u8]) -> Result<Vec<u8>> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let opt = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let mut content = String::new();
    let mut counts = json!({});
    let mut file = false;
    for row in rows {
        let k = row["kind"].as_str().unwrap();
        counts[k] = json!(counts[k].as_u64().unwrap_or_default() + 1);
        content.push_str(&row.to_string());
        content.push('\n');
        file |= row["digest"].is_string();
    }
    let mut meta = json!({"format":"personal-agent-history/1","provider":"Test","account":account,"counts":counts,"omissions":{},
  "records_sha256":sha(content.as_bytes()),"objects":usize::from(file)});
    if rows.iter().any(|r| r["state"] == "summary") {
        meta["summary"] = true.into();
    }
    zip.start_file("manifest.json", opt)?;
    zip.write_all(meta.to_string().as_bytes())?;
    zip.start_file("records.jsonl", opt)?;
    zip.write_all(content.as_bytes())?;
    if file {
        zip.start_file(format!("objects/{}", sha(RAW)), opt)?;
        zip.write_all(data)?;
    }
    Ok(zip.finish()?.into_inner())
}
fn stage(db: &Connection, client: &str, bytes: &[u8]) -> Result<i64> {
    let (file, offset) = resume(db, client, &sha(bytes))?;
    if offset < 0 {
        return Ok(-file);
    }
    for b in bytes[offset as usize..].chunks(131) {
        append(db, file, bytes.len() as i64, b)?
    }
    db.execute("UPDATE old_packs SET phase='read' WHERE id=?", [-file])?;
    package::run(Path::new(db.path().unwrap()), -file);
    Ok(-file)
}
fn count(db: &Connection, table: &str) -> i64 {
    db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}
fn lookup(db: &Connection, uid: &str) -> i64 {
    db.query_row("SELECT id FROM old_current WHERE uid=?", [uid], |r| {
        r.get(0)
    })
    .unwrap()
}
fn token(db: &Connection, uid: &str) -> Value {
    let detail = catalog::detail(db, lookup(db, uid), 0).unwrap();
    json!({"stamp":detail["stamp"],"confirm":true,"topic":"颜色"})
}

#[test]
fn interrupt_review_and_confirm_only_on_the_originating_device() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let data = bundle(&fixture(), "one", RAW)?;
    {
        let s = Store::open(dir.path())?;
        let (id, off) = resume(&s.db, "phone", &sha(&data))?;
        assert!(id < 0 && off == 0);
        append(&s.db, id, 37, &data[..37])?;
        assert_eq!(resume(&s.db, "pc", &sha(&data))?.1, 0);
    }
    let s = Store::open(dir.path())?;
    let db = &s.db;
    assert_eq!(resume(db, "phone", &sha(&data))?.1, 37);
    let id = stage(db, "phone", &data)?;
    let v = status(db, "phone", id)?;
    assert_eq!(v["phase"], "review", "{v}");
    assert_eq!(v["report"]["added"], fixture().len());
    assert_eq!(v["report"]["clues"], 1);
    assert!(status(db, "pc", id).is_err() && approved(db, "pc", id).is_err());
    assert_eq!(count(db, "old_history"), 0);
    assert_eq!(count(db, "old_bytes"), 1);
    assert_eq!(
        catalog::index(db, "phone", &json!({"kind":"pending"}))?["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    approved(db, "phone", id)?;
    assert_eq!(approved(db, "phone", id)?["phase"], "ready");
    assert_eq!(resume(db, "phone", &sha(&data))?.1, -1);
    let same = stage(db, "pc", &data)?;
    assert_eq!(
        status(db, "pc", same)?["report"]["duplicates"],
        fixture().len()
    );
    approved(db, "pc", same)?;
    assert_eq!(count(db, "old_history"), fixture().len() as i64);
    for table in [
        "rooms", "turns", "personal", "waiting", "projects", "assets", "bindings",
    ] {
        assert_eq!(count(db, table), 0, "{table}");
    }
    let result = catalog::index(db, "pc", &json!({"query":"old answer"}))?;
    assert_eq!(result["items"][0]["selected"], false);
    assert_eq!(result["items"][0]["label"], "Test · one");
    assert_eq!(
        catalog::index(db, "pc", &json!({"kind":"clue"}))?["items"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    Ok(())
}

#[test]
fn copy_only_selected_scope_and_reopen_without_replaying_tasks() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut s = Store::open(dir.path())?;
    let data = bundle(&fixture(), "one", RAW)?;
    let db = &s.db;
    approved(db, "a", stage(db, "a", &data)?)?;
    let chat = lookup(db, "c");
    let key = token(db, "c");
    let d = catalog::detail(db, chat, 0)?;
    assert_eq!(d["state"], "archived");
    assert_eq!(
        (d["available"].clone(), d["missing"].clone()),
        (json!(1), json!(1))
    );
    let first = activate::apply(db, chat, "chat", &key)?;
    let room = first["room"].as_i64().unwrap();
    assert_eq!(count(db, "turns"), 1);
    assert_eq!(count(db, "projects") + count(db, "assets"), 0);
    assert_eq!(count(db, "waiting") + count(db, "bindings"), 0);
    assert_eq!(activate::apply(db, chat, "chat", &key)?["room"], room);
    let bridge = crate::recall::bridge(db, room)?.unwrap().1.to_string();
    assert!(
        bridge.contains("final")
            && !bridge.contains("old answer")
            && !bridge.contains("other project")
    );
    let full = activate::apply(db, chat, "with", &key)?;
    let project = full["project"].as_i64().unwrap();
    assert_ne!(project, 0);
    assert_eq!(full["files"], 1);
    assert_eq!(
        activate::apply(db, lookup(db, "a"), "project", &key)?["files"],
        0
    );
    let second = activate::apply(db, lookup(db, "b"), "project", &key)?;
    assert_ne!(second["project"], project);
    assert_eq!(count(db, "assets"), 2);
    assert_eq!(count(db, "(SELECT DISTINCT name FROM projects)"), 2);
    let file = db.query_row("SELECT id FROM assets WHERE project=?", [project], |r| {
        r.get(0)
    })?;
    s.project = project;
    assert_eq!(s.bytes(file)?, RAW);
    s.project = second["project"].as_i64().unwrap();
    assert!(s.bytes(file).is_err());
    Ok(())
}

#[test]
fn changed_history_keeps_versions_requires_fresh_confirmation_and_blocks_resurrection() -> Result<()>
{
    let dir = tempfile::tempdir()?;
    let s = Store::open(dir.path())?;
    let db = &s.db;
    let mut rows = fixture();
    let data = bundle(&rows, "one", RAW)?;
    approved(db, "a", stage(db, "a", &data)?)?;
    let before = token(db, "c");
    rows[6]["text"] = "amended".into();
    let new = bundle(&rows, "one", RAW)?;
    let id = stage(db, "a", &new)?;
    assert_eq!(status(db, "a", id)?["report"]["revisions"], 1);
    approved(db, "a", id)?;
    assert_eq!(catalog::detail(db, lookup(db, "l"), 0)?["versions"], 2);
    assert!(activate::apply(db, lookup(db, "c"), "chat", &before).is_err());
    approved(db, "b", stage(db, "b", &data)?)?;
    assert_eq!(catalog::detail(db, lookup(db, "l"), 0)?["body"], "amended");
    catalog::forget(db, lookup(db, "c"), &token(db, "c"))?;
    let again = stage(db, "c", &data)?;
    assert_eq!(status(db, "c", again)?["report"]["removed"], 5);
    approved(db, "c", again)?;
    assert_eq!(count(db, "old_history WHERE chat='c' OR uid='c'"), 0);
    assert_eq!(count(db, "old_bytes"), 1);
    let v = catalog::index(db, "c", &json!({"kind":"sources"}))?;
    let mut all = v["items"][0].clone();
    all["confirm"] = true.into();
    all["action"] = "forget_source".into();
    catalog::forget(db, all["id"].as_i64().unwrap(), &all)?;
    assert_eq!(count(db, "old_bytes") + count(db, "old_data"), 0);
    let reloaded = stage(db, "a", &new)?;
    assert_eq!(status(db, "a", reloaded)?["phase"], "failed");
    let different = bundle(&rows, "another", RAW)?;
    approved(db, "d", stage(db, "d", &different)?)?;
    assert_eq!(count(db, "old_current"), rows.len() as i64);
    Ok(())
}

#[test]
fn adopting_a_confirmed_quote_protects_existing_corrections_and_scopes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let s = Store::open(dir.path())?;
    let db = &s.db;
    let data = bundle(&fixture(), "one", RAW)?;
    approved(db, "a", stage(db, "a", &data)?)?;
    for uid in ["forbidden", "guess", "l", "x", "s"] {
        assert!(
            activate::apply(db, lookup(db, uid), "adopt", &token(db, uid)).is_err(),
            "{uid}"
        );
    }
    assert_eq!(count(db, "turns"), 0);
    let id = lookup(db, "m");
    activate::apply(db, id, "adopt", &token(db, "m"))?;
    assert_eq!(
        count(db, "available_statements WHERE quote='我喜欢蓝色。'"),
        1
    );
    assert_eq!(count(db, "rooms WHERE folder='inbox'"), 0);
    assert!(activate::apply(db, id, "adopt", &token(db, "m")).is_err());
    let copy = bundle(
        &[json!({"kind":"memory","id":"copy","role":"user","text":"我喜欢蓝色"})],
        "another",
        RAW,
    )?;
    approved(db, "b", stage(db, "b", &copy)?)?;
    let mut v = token(db, "copy");
    v["topic"] = json!("喜欢的颜色");
    assert!(activate::apply(db, lookup(db, "copy"), "adopt", &v).is_err());
    let second = bundle(
        &[json!({"kind":"memory","id":"z","role":"user","text":"我喜欢红色。"})],
        "two",
        RAW,
    )?;
    approved(db, "a", stage(db, "a", &second)?)?;
    assert!(activate::apply(db, lookup(db, "z"), "adopt", &token(db, "z")).is_err());
    assert_eq!(
        count(db, "available_statements WHERE quote='我喜欢蓝色。'"),
        1
    );
    Ok(())
}

#[test]
fn invalid_object_undoes_staging_and_cancelling_removes_unshared_bytes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let s = Store::open(dir.path())?;
    let db = &s.db;
    let bad = bundle(&fixture(), "one", b"wrong patch\n")?;
    let id = stage(db, "pc", &bad)?;
    assert_eq!(status(db, "pc", id)?["phase"], "failed");
    assert_eq!(
        count(db, "old_data") + count(db, "old_parts") + count(db, "old_bytes"),
        0
    );
    let valid = bundle(&fixture(), "one", RAW)?;
    let id = stage(db, "pc", &valid)?;
    discard(db, "pc", id)?;
    assert_eq!(
        count(db, "old_data") + count(db, "old_parts") + count(db, "old_bytes"),
        0
    );
    Ok(())
}

#[test]
fn pagination_reaches_last_multibyte_character_and_non_first_search_page() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let s = Store::open(dir.path())?;
    let db = &s.db;
    let mut rows:Vec<_>=(1..=62).map(|i|json!({"kind":"message","id":format!("{i}"),"chat":"c","selected":true,"role":"user","text":format!("原文 · {i}"),"order":i})).collect();
    rows.push(json!({"kind":"chat","id":"c","title":"分页"}));
    let content = format!("{}🪶最后", "光".repeat(4800));
    rows.push(json!({"kind":"message","id":"finish","chat":"c","selected":true,"role":"assistant","text":content,"order":63}));
    let data = bundle(&rows, "one", RAW)?;
    approved(db, "a", stage(db, "a", &data)?)?;
    let id = lookup(db, "finish");
    let mut all = String::new();
    for i in 0..3 {
        let d = catalog::detail(db, id, i * 2400)?;
        all.push_str(d["body"].as_str().unwrap());
        assert_eq!(d["more"], i < 2)
    }
    assert_eq!(all, content);
    let mut query = json!({"query":"原文"});
    let mut ids = std::collections::HashSet::new();
    loop {
        let page = catalog::index(db, "a", &query)?;
        for row in page["items"].as_array().unwrap() {
            assert!(ids.insert(row["id"].as_i64().unwrap()));
        }
        if page["more"] != true {
            break;
        }
        query["offset"] = page["next"].clone();
    }
    assert_eq!(ids.len(), 62);
    let entry = catalog::index(db, "a", &json!({"query":"最后"}))?;
    assert_eq!(entry["items"][0]["id"], id);
    Ok(())
}

#[test]
fn same_project_title_gets_context_before_choosing_a_destination() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let s = Store::open(dir.path())?;
    let db = &s.db;
    approved(db, "a", stage(db, "a", &bundle(&fixture(), "one", RAW)?)?)?;
    let list = catalog::index(db, "a", &json!({"kind":"project"}))?;
    let a = &list["items"][0];
    let b = &list["items"][1];
    assert_eq!(a["title"], b["title"]);
    assert_ne!(a["snippet"], b["snippet"]);
    assert!(a["snippet"].as_str().unwrap().contains("Other"));
    assert!(b["snippet"].as_str().unwrap().contains("Current"));
    Ok(())
}

#[test]
fn summaries_are_unverified_and_only_the_chosen_note_enters_its_own_scope() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let s = Store::open(dir.path())?;
    let db = &s.db;
    let project = "summary:project:a";
    let task = "summary:task:t";
    let background = "summary:background:b";
    let tail = format!("{}尾部的来源说明", "光".repeat(2600));
    let mut rows = vec![
        json!({"kind":"project","id":project,"title":"同名项目","role":"assistant","state":"summary","text":"甲的进展"}),
        json!({"kind":"project","id":"summary:project:b","title":"同名项目","role":"assistant","state":"summary","text":"乙的进展"}),
        json!({"kind":"task","id":task,"project":project,"title":"未完成项","role":"assistant","state":"summary","text":tail,"at":"时间未知"}),
        json!({"kind":"memory","id":background,"title":"个人背景","role":"assistant","state":"summary","text":"我喜欢蓝色。"}),
        json!({"kind":"memory","id":"summary:source:s","title":"来源说明","role":"assistant","state":"summary","text":"旧授权和脚本只供查阅"}),
    ];
    let data = bundle(&rows, "one", RAW)?;
    let id = stage(db, "phone", &data)?;
    assert_eq!(status(db, "phone", id)?["report"]["summary"], true);
    assert_eq!(count(db, "old_current"), 0);
    approved(db, "phone", id)?;
    assert_eq!(count(db, "rooms") + count(db, "projects"), 0);
    let bg = lookup(db, background);
    assert!(activate::apply(db, bg, "adopt", &token(db, background)).is_err());
    assert!(activate::apply(db, bg, "summary", &json!({})).is_err());
    let detail = catalog::detail(db, lookup(db, task), 0)?;
    assert_eq!(detail["at"], "时间未知");
    assert_eq!(detail["project_id"], lookup(db, project));
    let open = |uid| activate::apply(db, lookup(db, uid), "summary", &token(db, uid));
    let t = open(task)?;
    let room = t["room"].as_i64().unwrap();
    assert_eq!(open(task)?["room"], room);
    assert_eq!(count(db, "turns"), 1);
    let (prompt, reply): (String, String) = db.query_row(
        "SELECT t.prompt,t.reply FROM turns t JOIN old_links l ON t.seq=l.dest
         WHERE l.kind='summary' AND t.room=? AND t.state='complete'",
        [room],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert!(prompt.is_empty());
    for text in ["尾部的来源说明", "未核实", "原件", "Test · one", "时间未知"] {
        assert!(reply.contains(text), "{text}");
    }
    assert!(!reply.contains("进展") && !reply.contains("旧授权"));
    assert_eq!(open(project)?["project"], t["project"]);
    assert_ne!(open("summary:project:b")?["project"], t["project"]);
    assert_eq!(open(background)?["project"], 0);
    for table in ["personal", "waiting", "assets", "bindings", "old_bytes"] {
        assert_eq!(count(db, table), 0, "{table}");
    }
    let old = lookup(db, task);
    let stale = token(db, task);
    rows[2]["text"] = "更正后的待办".into();
    let updated = bundle(&rows, "one", RAW)?;
    approved(db, "pc", stage(db, "pc", &updated)?)?;
    assert!(activate::apply(db, old, "summary", &stale).is_err());
    assert_ne!(open(task)?["room"], room);
    catalog::forget(db, lookup(db, project), &token(db, project))?;
    assert_eq!(count(db, "old_links WHERE kind='summary'"), 2);
    assert_eq!(count(db, "turns"), 5); // Explicitly copied conversations are independent.
    let again = stage(db, "second", &data)?;
    assert_eq!(status(db, "second", again)?["report"]["removed"], 2);
    approved(db, "second", again)?;
    assert_eq!(count(db, "old_current"), 3);
    assert_eq!(count(db, "old_history WHERE kind='task'"), 0);
    Ok(())
}

#[test]
fn summary_package_cannot_claim_user_words_or_smuggle_an_original() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let s = Store::open(dir.path())?;
    let db = &s.db;
    let mut rows = vec![
        json!({"kind":"memory","id":"summary:background:b","role":"user","state":"summary","text":"我喜欢蓝色。"}),
    ];
    for attempt in 0..2 {
        let id = stage(db, "phone", &bundle(&rows, "one", RAW)?)?;
        assert_eq!(status(db, "phone", id)?["phase"], "failed");
        assert_eq!(count(db, "old_data") + count(db, "old_bytes"), 0);
        if attempt == 0 {
            rows[0]["role"] = "assistant".into();
            rows.push(fixture()[8].clone());
        }
    }
    Ok(())
}

#[test]
fn switching_branches_does_not_reopen_an_earlier_copy_or_attach_sibling_files() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let s = Store::open(dir.path())?;
    let db = &s.db;
    let mut rows = fixture();
    rows[5]["node"] = "alternate".into();
    rows[6]["node"] = "chosen".into();
    rows.push(
        json!({"kind":"file","id":"other-file","chat":"c","project":"a","node":"alternate",
        "title":"another.txt","digest":sha(RAW),"bytes":RAW.len()}),
    );
    approved(db, "pc", stage(db, "pc", &bundle(&rows, "one", RAW)?)?)?;
    let id = lookup(db, "c");
    assert_eq!(catalog::detail(db, id, 0)?["available"], 1);
    let before = activate::apply(db, id, "with", &token(db, "c"))?;
    assert_eq!(before["files"], 1);
    rows[5]["selected"] = true.into();
    rows[6]["selected"] = false.into();
    approved(db, "pc", stage(db, "pc", &bundle(&rows, "one", RAW)?)?)?;
    assert_eq!(catalog::detail(db, id, 0)?["available"], 2);
    let after = activate::apply(db, id, "with", &token(db, "c"))?;
    assert_ne!(before["room"], after["room"]);
    assert_eq!(after["files"], 1);
    assert_eq!(count(db, "turns WHERE reply='old answer'"), 1);
    assert_eq!(
        activate::apply(db, id, "with", &token(db, "c"))?["room"],
        after["room"]
    );
    Ok(())
}

#[test]
fn return_to_a_known_path_after_an_intervening_import() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let s = Store::open(dir.path())?;
    let db = &s.db;
    let mut a = fixture();
    a[2]["full_chat"] = true.into();
    a[5]["node"] = "b".into();
    a[6]["node"] = "a".into();
    a.push(json!({"kind":"file","id":"onlyB","chat":"c","node":"b","title":"b.txt","digest":sha(RAW),"bytes":RAW.len()}));
    approved(db, "pc", stage(db, "pc", &bundle(&a, "one", RAW)?)?)?;
    let id = lookup(db, "c");
    let room_a = activate::apply(db, id, "with", &token(db, "c"))?["room"].clone();
    let mut b = a.clone();
    b[5]["selected"] = true.into();
    b[6]["selected"] = false.into();
    let second = stage(db, "pc", &bundle(&b, "one", RAW)?)?;
    approved(db, "pc", second)?;
    let room_b = activate::apply(db, id, "with", &token(db, "c"))?["room"].clone();
    assert_ne!(room_b, room_a);
    a.remove(5); // B no longer in this export.
    a.push(json!({"kind":"message","id":"a2","role":"user","chat":"c","selected":true,"text":"A2","order":3}));
    let pack = bundle(&a, "one", RAW)?;
    let pending = stage(db, "pc", &pack)?;
    assert_eq!(catalog::detail(db, id, 0)?["available"], 2);
    discard(db, "pc", pending)?;
    assert_eq!(count(db, "old_incoming"), 0);
    approved(db, "pc", stage(db, "pc", &pack)?)?;
    approved(db, "pc", second)?; // Replayed approval cannot roll back choices.
    assert_eq!(catalog::detail(db, id, 0)?["available"], 1);
    assert_eq!(count(db, "old_current WHERE uid='n' AND selected"), 0);
    assert_eq!(count(db, "old_current WHERE uid='l' AND selected"), 1);
    assert_eq!(count(db, "old_history WHERE uid='l'"), 2);
    let last = activate::apply(db, id, "with", &token(db, "c"))?;
    assert_ne!(last["room"], room_b);
    assert_eq!(last["files"], 0);
    assert_eq!(count(db, "turns WHERE reply='old answer'"), 1);
    assert_eq!(count(db, "turns WHERE reply='final'"), 2);
    assert_eq!(count(db, "turns WHERE prompt='A2'"), 1);
    assert_eq!(
        activate::apply(db, id, "with", &token(db, "c"))?["room"],
        last["room"]
    );
    Ok(())
}

#[test]
fn only_refresh_file_copies_when_their_available_set_changes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let s = Store::open(dir.path())?;
    let db = &s.db;
    approved(db, "pc", stage(db, "pc", &bundle(&fixture(), "one", RAW)?)?)?;
    let id = lookup(db, "c");
    let plain = activate::apply(db, id, "chat", &token(db, "c"))?;
    let mut before = activate::apply(db, id, "with", &token(db, "c"))?;
    let mut row = json!({"kind":"file","id":"new","project":"a","chat":"c","title":"notes.txt","digest":sha(RAW),"bytes":RAW.len()});
    for chat in ["c", "", "private"] {
        row["chat"] = chat.into();
        approved(
            db,
            "pc",
            stage(db, "pc", &bundle(std::slice::from_ref(&row), "one", RAW)?)?,
        )?;
        let after = activate::apply(db, id, "with", &token(db, "c"))?;
        assert_ne!(after["room"], before["room"]);
        assert_eq!(
            activate::apply(db, id, "chat", &token(db, "c"))?["room"],
            plain["room"]
        );
        assert_eq!(
            activate::apply(db, id, "with", &token(db, "c"))?["room"],
            after["room"]
        );
        before = after;
    }
    assert_eq!(count(db, "rooms WHERE folder='inbox'"), 5);
    Ok(())
}
