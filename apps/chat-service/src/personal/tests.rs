use super::*;
use crate::{recall, store::Store};

const FIRST: &str = "我平时希望先讲原理。";
const UPDATE: &str = "以后请先给我结论。";
fn help(text: &str, id: i64) -> Value {
    json!({"action":"remember","quote":text,"kind":"preference","topic":"回答顺序","replaces":id})
}
fn query(q: &str) -> Value {
    json!({"action":"search","query":q,"cursor":0})
}
fn complete(s: &Store, seq: i64, ep: &Episode) -> Result<()> {
    let tx = s.db.unchecked_transaction()?;
    s.finish(seq, "回答", "complete")?;
    ep.commit(&tx, seq)?;
    tx.commit()?;
    Ok(())
}
fn save(s: &mut Store, remote: &str) -> Result<(i64, i64)> {
    let message = format!("{FIRST}\n本项目独有的蓝皮资料。");
    let seq = s.begin(remote, &message)?;
    let mut turn = Episode::new(&message);
    let staged = turn.call(&s.db, s.active, seq, &help(FIRST, 0))?;
    assert_eq!(staged["staged"], true);
    complete(s, seq, &turn)?;
    Ok((s.active, seq))
}

#[test]
fn cross_project_only_statement_with_original_and_rebuild_after_correction() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut s = Store::open(temp.path())?;
    let (source, first) = save(&mut s, "alpha")?;
    s.manage("move", source, "archive")?;
    s.project_select(-1, "另一个项目")?;
    let seq = s.begin("beta", "按我习惯讲一遍")?;
    let here = s.active;
    recall::bind(&s.db, here, "beta")?;
    let mut b = Episode::default();
    let hit = b.call(&s.db, here, seq, &query("顺序"))?;
    assert_eq!(hit["items"][0]["statement"], FIRST);
    assert!(!hit.to_string().contains("蓝皮"));
    assert!(
        recall::read(
            &s.db,
            here,
            seq,
            &json!({"query":"","cursor":0,"room_only":false,"turn":first})
        )
        .is_err()
    );
    let detail = recall::evidence(&s.db, here, seq, 1)?;
    assert_eq!(detail["text"], FIRST);
    assert!(detail.get("reply").is_none());
    assert!(recall::evidence(&s.db, source, seq, 1).is_err());
    assert!(recall::evidence(&s.db, here, seq, 2).is_err());
    s.finish(seq, "为你先讲原理", "complete")?;
    assert_eq!(s.recent(1)?[0]["memory"], "read");
    s.project_select(0, "")?;
    let c = s.begin("gamma", UPDATE)?;
    let mut ep = Episode::new(UPDATE);
    let id = hit["items"][0]["id"].as_i64().unwrap();
    assert!(ep.call(&s.db, s.active, c, &help(UPDATE, id)).is_err());
    ep.call(&s.db, s.active, c, &query(""))?;
    assert_eq!(
        ep.call(&s.db, s.active, c, &help(UPDATE, 0))?["staged"],
        false
    );
    let mut renamed = help(UPDATE, id);
    renamed["topic"] = json!("讲解风格");
    ep.call(&s.db, s.active, c, &renamed)?;
    complete(&s, c, &ep)?;
    let rooms = dependents(&s.db, s.active, c)?;
    assert!(rooms.contains(&here) && rooms.contains(&source));
    assert_eq!(s.recent(1)?[0]["memory"], "saved");
    assert!(!recall::valid(&s.db, here, "beta")?);
    assert!(recall::bridge(&s.db, here)?.is_none());
    assert!(recall::evidence(&s.db, here, seq, 1).is_err());
    drop(s);
    let mut s = Store::open(temp.path())?;
    s.project_select(-1, "重启后的新项目")?;
    let ask = s.begin("delta", "重新回答")?;
    let res = Episode::default().call(&s.db, s.active, ask, &query(""))?;
    assert_eq!(res["items"].as_array().unwrap().len(), 1);
    assert_eq!(res["items"][0]["statement"], UPDATE);
    assert!(!res.to_string().contains("原理"));
    Ok(())
}

#[test]
fn shared_sources_hide_restore_and_purge_without_replay() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    let (one, a) = save(&mut s, "first")?;
    s.manage("open", 0, "")?;
    let (two, b) = save(&mut s, "second")?;
    s.manage("open", 0, "")?;
    let current = s.begin("third", "怎样回答")?;
    let reader = s.active;
    let mut episode = Episode::default();
    let result = episode.call(&s.db, reader, current, &query(""))?;
    assert_eq!(result["items"].as_array().unwrap().len(), 1);
    assert_eq!(recall::evidence(&s.db, reader, current, 1)?["count"], 2);
    s.manage("move", one, "trash")?;
    s.manage("open", one, "")?;
    s.purge(one, a)?;
    assert_eq!(recall::evidence(&s.db, reader, current, 1)?["count"], 1);
    s.manage("move", two, "trash")?;
    assert_eq!(
        episode.call(&s.db, reader, current, &query(""))?["items"],
        json!([])
    );
    assert!(recall::evidence(&s.db, reader, current, 1).is_err());
    s.manage("move", two, "inbox")?;
    assert_eq!(
        episode.call(&s.db, reader, current, &query(""))?["items"][0]["statement"],
        FIRST
    );
    s.manage("move", two, "trash")?;
    s.manage("open", two, "")?;
    s.purge(two, b)?;
    assert_eq!(
        s.db.query_row("SELECT count(*) FROM personal", [], |r| r.get::<_, i64>(0))?,
        0
    );
    assert!(
        Episode::new(FIRST)
            .call(&s.db, two, b, &help(FIRST, 0))
            .is_err()
    );
    assert_eq!(
        episode.call(&s.db, reader, current, &query(""))?["items"],
        json!([])
    );
    Ok(())
}

#[test]
fn stale_correction_cannot_overwrite_or_revive_a_newer_statement() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    save(&mut s, "alpha")?;
    let mut change = |name: &str, text: &str| -> Result<_> {
        s.manage("open", 0, "")?;
        let seq = s.begin(name, text)?;
        let mut ep = Episode::new(text);
        let id = ep.call(&s.db, s.active, seq, &query(""))?["items"][0]["id"]
            .as_i64()
            .unwrap();
        ep.call(&s.db, s.active, seq, &help(text, id))?;
        Ok((s.active, seq, ep))
    };
    let (room, a, slow) = change("slow", "我喜欢先讲例子。")?;
    let (fast, b, new) = change("fast", UPDATE)?;
    complete(&s, b, &new)?;
    complete(&s, a, &slow)?;
    s.manage("open", room, "")?;
    assert_eq!(s.recent(1)?[0]["memory_conflict"], true);
    s.manage("move", fast, "trash")?;
    s.manage("open", fast, "")?;
    s.purge(fast, b)?;
    let ask = s.begin("next", "查一下")?;
    assert_eq!(
        Episode::default().call(&s.db, s.active, ask, &query(""))?["items"],
        json!([])
    );
    Ok(())
}

#[test]
fn only_current_user_sentences_and_completed_turns_are_reusable() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    let line = "我的密码是例子。";
    let full = format!("不要记住{FIRST}\n{line}");
    let seq = s.begin("a", &full)?;
    let mut ep = Episode::new(&full);
    let private = format!("这句不要记住。{FIRST}");
    assert!(
        Episode::new(&private)
            .call(&s.db, s.active, seq, &help(FIRST, 0))
            .is_err()
    );
    for quote in [FIRST, line, "据说我爱野餐。", "回答", "项目附件.txt"] {
        assert!(ep.call(&s.db, s.active, seq, &help(quote, 0)).is_err());
    }
    ep.guide(UPDATE);
    assert!(ep.call(&s.db, s.active, seq, &help(UPDATE, 0)).is_ok());
    assert_eq!(
        ep.call(&s.db, s.active, seq, &query(""))?["items"],
        json!([])
    );
    s.finish(seq, "", "interrupted")?;
    assert!(ep.call(&s.db, s.active, seq, &query("")).is_err());
    drop(s);
    let mut s = Store::open(tmp.path())?;
    s.manage("open", 0, "")?;
    let current = s.begin("b", "新会话")?;
    assert_eq!(
        Episode::default().call(&s.db, s.active, current, &query(""))?["items"],
        json!([])
    );
    Ok(())
}

#[test]
fn paged_lookup_reaches_last_item_and_coexists_with_original_history() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    for i in 1..=17 {
        let line = format!("第{i}种书我习惯读纸本。");
        let seq = s.begin("books", &line)?;
        let mut ep = Episode::new(&line);
        let mut args = help(&line, 0);
        args["topic"] = json!(format!("阅读{i}"));
        ep.call(&s.db, s.active, seq, &args)?;
        complete(&s, seq, &ep)?;
    }
    let ask = s.begin("books", "有哪些")?;
    let mut ep = Episode::default();
    let mut q = query("阅读");
    let first = ep.call(&s.db, s.active, ask, &q)?;
    assert_eq!(first["items"].as_array().unwrap().len(), 12);
    q["cursor"] = first["next"].clone();
    let tail = ep.call(&s.db, s.active, ask, &q)?;
    assert_eq!(tail["items"].as_array().unwrap().len(), 5);
    assert!(tail["next"].is_null());
    assert_eq!(tail["items"][4]["topic"], "阅读1");
    recall::read(
        &s.db,
        s.active,
        ask,
        &json!({"query":"","turn":1,"room_only":true,"cursor":0}),
    )?;
    assert_eq!(recall::evidence(&s.db, s.active, ask, 1)?["count"], 18);
    assert_eq!(recall::evidence(&s.db, s.active, ask, 18)?["reply"], "回答");
    Ok(())
}
