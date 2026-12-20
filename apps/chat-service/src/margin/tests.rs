use super::*;
use crate::{Event, MODEL};
use std::sync::{Arc, Mutex, mpsc};

const COPY: &str = "一。红花，红花🌿。";
fn seeded() -> Result<(tempfile::TempDir, Store)> {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path())?;
    let seq = store.begin("main", "private main prompt")?;
    store.finish(seq, COPY, "complete")?;
    Ok((dir, store))
}
fn new_doc(doc: bool) -> Value {
    json!({"op":"margin","action":"create","id":1,"project":0,"ticket":"create-0001",
        "anchor":"1/0","text":COPY,"document":doc})
}
fn replacement(id: i64) -> Value {
    let a = COPY.rfind("红花").unwrap();
    json!({"op":"margin","action":"rewrite","id":1,"project":0,"margin":id,"ticket":"rewrite-0001",
        "base":1,"start":a,"end":a+6,"selection":"红花","text":"换成白花"})
}

#[derive(Clone, Default)]
struct ModelLog(Arc<Mutex<Vec<u8>>>);
impl std::io::Write for ModelLog {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn two_devices_rewrite_second_occurrence_and_reject_stale_changes() -> Result<()> {
    let (dir, store) = seeded()?;
    let (tx, rx) = mpsc::channel();
    let mut service = Session::new(store, rx);
    let capture = ModelLog::default();
    service.model = Box::new(capture.clone());
    service.online = true;
    let mut outputs = vec![];
    for i in [1, 2] {
        let (a, b) = mpsc::sync_channel(64);
        outputs.push(b);
        tx.send(Event::Join(i, a))?;
        tx.send(Event::Ui(
            i,
            json!({"op":"attach","id":1,"device":i.to_string()}),
        ))?;
    }
    tx.send(Event::Ui(1, new_doc(true)))?;
    tx.send(Event::Ui(1, replacement(1)))?;
    tx.send(Event::Ui(1, replacement(1)))?;
    tx.send(Event::Model(
        json!({"id":1,"result":{"thread":{"id":"separate","ephemeral":true},"model":MODEL}}),
    ))?;
    tx.send(Event::Model(
        json!({"id":2,"result":{"turn":{"id":"revision"}}}),
    ))?;
    for (thread, text) in [("other", "wrong"), ("separate", "thinking")] {
        tx.send(Event::Model(json!({"method":"item/agentMessage/delta","params":{"threadId":thread,"turnId":"revision","delta":text}})))?;
    }
    tx.send(Event::Model(
        json!({"method":"item/completed","params":{"threadId":"separate","turnId":"revision",
        "item":{"type":"agentMessage","phase":"final_answer","text":"白花"}}}),
    ))?;
    tx.send(Event::Model(json!({"method":"turn/completed","params":{"threadId":"separate","turn":{"id":"revision","status":"completed"}}})))?;
    tx.send(Event::Ui(
        2,
        json!({"op":"margin","id":1,"project":0,"margin":1,"ticket":"read-000001","action":"read"}),
    ))?;
    tx.send(Event::Ui(2,json!({"op":"margin","id":1,"project":0,"margin":1,"ticket":"adopt-00001","action":"adopt","base":1,"post":1})))?;
    tx.send(Event::Ui(
        1,
        json!({"op":"margin","action":"save","id":1,"project":0,
        "margin":1,"ticket":"save-00001","base":1,"text":"overwrite"}),
    ))?;
    drop(tx);
    service.serve(dir.path())?;
    let events = |n: usize| {
        outputs[n]
            .try_iter()
            .map(|s| serde_json::from_str::<Value>(&s).unwrap())
            .collect::<Vec<_>>()
    };
    assert!(
        events(0)
            .iter()
            .any(|v| v["failure"].as_str().is_some_and(|s| s.contains("另一台")))
    );
    let peer = events(1);
    let first = peer.iter().find(|v| v["ticket"] == "read-000001").unwrap();
    assert_eq!(first["page"]["posts"][0]["answer"], "白花");
    assert_eq!(first["page"]["body"], COPY);
    assert_eq!(list(&service.db.db, 1)?[0]["count"], 1);
    let page = page(&service.db.db, 1, 1, 0, 0)?;
    assert_eq!(page["body"], "一。红花，白花🌿。");
    assert_eq!(page["previous"], COPY);
    assert_eq!(page["posts"][0]["applied"], 2);
    assert_eq!(service.db.recent(30)?.len(), 1);
    assert_eq!(service.db.thread()?.as_deref(), Some("main"));
    let log = String::from_utf8(capture.0.lock().unwrap().clone())?;
    assert!(!log.contains("private main prompt"));
    let request: Value = serde_json::from_str(log.lines().next().unwrap())?;
    assert_eq!(request["params"]["dynamicTools"], json!([]));
    assert_eq!(request["params"]["isolatedDynamicTools"], true);
    assert_eq!(request["params"]["ephemeral"], true);
    assert_eq!(request["params"]["config"]["web_search"], "disabled");
    assert_eq!(request["params"]["config"]["features.shell_tool"], false);
    edit(
        &mut service.db,
        1,
        "restore",
        &json!({"base":2,"revision":1}),
    )?;
    assert_eq!(version(&service.db.db, 1, 3)?, COPY);
    assert_eq!(version(&service.db.db, 1, 2)?, "一。红花，白花🌿。");
    Ok(())
}

#[test]
fn discussion_never_joins_primary_history_or_restarts_after_interruption() -> Result<()> {
    let (dir, mut store) = seeded()?;
    let id = create(&mut store, &new_doc(false))?;
    assert_eq!(id, create(&mut store, &new_doc(false))?);
    let (_, rx) = mpsc::channel();
    let mut s = Session::new(store, rx);
    s.online = true;
    s.margin_start(
        id,
        dir.path(),
        &json!({"action":"ask","base":0,"ticket":"ask-12345","text":"why?"}),
    )?;
    assert!(s.margin_start(id, dir.path(), &replacement(id)).is_err());
    assert!(page(&s.db.db, 2, id, 0, 0).is_err());
    assert!(edit(&mut s.db, id, "delete", &json!({"base":0,"count":1})).is_err());
    drop(s);
    let mut store = Store::open(dir.path())?;
    assert_eq!(
        page(&store.db, 1, id, 0, 0)?["posts"][0]["state"],
        "interrupted"
    );
    assert!(
        !store
            .recent(100)?
            .iter()
            .any(|v| v.to_string().contains("why?"))
    );
    let mut invalid = new_doc(false);
    invalid["anchor"] = json!("2/0");
    assert!(create(&mut store, &invalid).is_err());
    let bad = json!({"base":0,"count":0});
    assert!(edit(&mut store, id, "delete", &bad).is_err());
    store.db.execute("DELETE FROM rooms WHERE id=1", [])?;
    for t in ["margins", "margin_versions", "margin_posts"] {
        assert_eq!(
            store
                .db
                .query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r
                    .get::<_, i64>(0))?,
            0
        );
    }
    Ok(())
}

#[test]
fn invalid_utf8_offsets_and_stale_replies_cannot_replace_text() -> Result<()> {
    let (dir, mut store) = seeded()?;
    let id = create(&mut store, &new_doc(true))?;
    let (_, rx) = mpsc::channel();
    let mut s = Session::new(store, rx);
    s.online = true;
    let mut request = replacement(id);
    request["start"] = json!(1);
    assert!(s.margin_start(id, dir.path(), &request).is_err());
    request = replacement(id);
    request["selection"] = json!("wrong");
    assert!(s.margin_start(id, dir.path(), &request).is_err());
    s.margin_start(id, dir.path(), &replacement(id))?;
    assert!(s.margin_stop(1, id, &json!({"post":0})).is_err());
    s.margin_stop(1, id, &json!({"post":1}))?;
    assert!(edit(&mut s.db, id, "adopt", &json!({"base":1,"post":1})).is_err());
    assert_eq!(
        page(&s.db.db, 1, id, 0, 0)?["posts"][0]["state"],
        "interrupted"
    );
    assert_eq!(head(&s.db.db, 1, id)?, 1);
    Ok(())
}
