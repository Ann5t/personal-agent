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
    let meta = json!({"format":"personal-agent-history/1","provider":"Test","account":account,"counts":counts,"omissions":{},
  "records_sha256":sha(content.as_bytes()),"objects":usize::from(file)});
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
