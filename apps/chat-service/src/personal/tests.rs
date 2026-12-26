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
fn revoking_a_source_invalidates_resumed_and_rebuilt_context() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    let (room, source) = save(&mut s, "seed")?;
    s.manage("open", 0, "")?;
    let consumer = s.begin("consumer", "按我习惯回答")?;
    let target = s.active;
    Episode::default().call(&s.db, target, consumer, &query(""))?;
    s.finish(consumer, "先原理", "complete")?;
    let mut parent = consumer;
    for step in 0..3 {
        let next = s.begin("consumer", "接着说")?;
        s.db.execute("INSERT INTO context_links VALUES(?,?)", [next, parent])?;
        s.finish(next, &format!("继续{step}"), "complete")?;
        parent = next;
    }
    recall::bind(&s.db, target, "consumer")?;
    assert_eq!(recall::bridge(&s.db, target)?.unwrap().0, parent);
    assert_eq!(s.recent(1)?[0]["recalled"], false);
    s.manage("move", room, "archive")?;
    assert!(recall::valid(&s.db, target, "consumer")?);
    s.manage("move", room, "trash")?;
    assert!(!recall::valid(&s.db, target, "consumer")?);
    assert!(recall::bridge(&s.db, target)?.is_none());
    s.manage("open", room, "")?;
    s.purge(room, source)?;
    s.manage("open", target, "")?;
    let clean = s.begin("consumer", "一个新问题")?;
    s.finish(clean, "新的回答", "complete")?;
    assert_eq!(recall::bridge(&s.db, target)?.unwrap().0, clean);
    Ok(())
}

#[test]
fn withdrawal_immediately_invalidates_recorded_history_edges() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    let original = s.begin("old", "原话")?;
    s.finish(original, "说明", "complete")?;
    s.manage("open", 0, "")?;
    let downstream = s.begin("other", "读原话")?;
    let room = s.active;
    recall::bind(&s.db, room, "other")?;
    recall::read(
        &s.db,
        room,
        downstream,
        &json!({"query":"","cursor":0,"room_only":false,"turn":original}),
    )?;
    s.finish(downstream, "过时的转述", "complete")?;

    s.db.execute("INSERT INTO stale_personal VALUES(?)", [original])?;
    assert!(!recall::valid(&s.db, room, "other")?);
    drop(s);
    let s = Store::open(tmp.path())?;
    assert!(!recall::valid(&s.db, room, "other")?);
    assert!(recall::bridge(&s.db, room)?.is_none());
    Ok(())
}

#[test]
fn correction_reaches_indirect_replies_without_rewriting_history() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    save(&mut s, "original")?;
    s.project_select(-1, "跨项目")?;
    let project = s.project;
    let first = s.begin("consumer", "我喜欢什么顺序？")?;
    let hit = Episode::default().call(&s.db, s.active, first, &query(""))?;
    let entry = hit["items"][0]["id"].as_i64().unwrap();
    s.finish(first, "先讲原理", "complete")?;
    let mut previous = first;
    let mut rooms = vec![];
    for remote in ["second", "third"] {
        s.manage("open", 0, "")?;
        let turn = s.begin(remote, "请复述一遍")?;
        recall::bind(&s.db, s.active, remote)?;
        recall::read(
            &s.db,
            s.active,
            turn,
            &json!({"query":"","cursor":0,"room_only":false,"turn":previous}),
        )?;
        s.finish(turn, "先讲原理 https://example.org/", "complete")?;
        assert!(recall::evidence(&s.db, s.active, turn, 1).is_ok());
        rooms.push((s.active, turn, remote));
        previous = turn;
    }
    s.manage("open", 0, "")?;
    let unrelated = s.begin("other", "与偏好无关")?;
    s.finish(unrelated, "无关", "complete")?;
    let keep = s.active;
    recall::bind(&s.db, keep, "other")?;
    crate::discovery::authorize(&s.db, project, true)?;
    let revision = || -> Result<i64> {
        Ok(s.db.query_row(
            "SELECT revision FROM follows WHERE project=?",
            [project],
            |r| r.get(0),
        )?)
    };
    let before = revision()?;
    s.project_select(0, "")?;
    let current = s.begin("correction", UPDATE)?;
    let mut ep = Episode::new(UPDATE);
    ep.call(&s.db, s.active, current, &query(""))?;
    ep.call(&s.db, s.active, current, &help(UPDATE, entry))?;
    complete(&s, current, &ep)?;
    let affected = dependents(&s.db, s.active, current)?;
    s.project_select(project, "")?;
    for &(room, turn, remote) in &rooms {
        assert!(!recall::valid(&s.db, room, remote)?);
        assert!(recall::bridge(&s.db, room)?.is_none());
        assert!(recall::evidence(&s.db, room, turn, 1).is_err());
        assert!(affected.contains(&room));
        s.manage("open", room, "")?;
        let row = &s.recent(1)?[0];
        assert_eq!(row["recalled"], false);
        assert!(row["reply"].as_str().unwrap().contains("先讲原理"));
    }
    let after: i64 = s.db.query_row(
        "SELECT revision FROM follows WHERE project=?",
        [project],
        |r| r.get(0),
    )?;
    assert!(after > before);
    let old = crate::memory::query(&s.db, project, &json!({"ids":[previous],"query":""}))?;
    assert_eq!(old, json!([]));
    let hosts = crate::memory::query(&s.db, project, &json!({"public_hosts":["example.org"]}))?;
    assert_eq!(hosts, json!([]));
    crate::discovery::authorize(&s.db, 0, true)?;
    let visible = crate::memory::query(&s.db, 0, &json!({"ids":[],"query":""}))?;
    assert_eq!(visible.as_array().unwrap().len(), 1);
    assert_eq!(visible[0]["preview"], UPDATE);
    assert!(recall::valid(&s.db, keep, "other")?);
    drop(s);
    let mut s = Store::open(tmp.path())?;
    s.project_select(project, "")?;
    s.manage("open", keep, "")?;
    let probe = s.begin("other", "核对历史")?;
    assert!(
        recall::read(
            &s.db,
            keep,
            probe,
            &json!({"query":"","cursor":0,"room_only":false,"turn":previous})
        )
        .is_err()
    );
    assert_eq!(
        Episode::default().call(&s.db, keep, probe, &query(""))?["items"][0]["statement"],
        UPDATE
    );
    Ok(())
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
fn daily_correction_survives_an_unrelated_guide() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    save(&mut s, "a")?;
    let turn = s.begin("a", UPDATE)?;
    let mut ep = Episode::new(UPDATE);
    ep.call(&s.db, s.active, turn, &query("回答顺序"))?;
    ep.call(&s.db, s.active, turn, &help(UPDATE, 1))?;
    ep.guide("再把最后一段列成三项。");
    assert!(ep.changes());
    complete(&s, turn, &ep)?;
    let mut row = json!({});
    summary(&s.db, turn, &mut row)?;
    assert_eq!(row["memory_corrected"], true);
    drop(s);
    let mut s = Store::open(tmp.path())?;
    s.project_select(-1, "另一门课")?;
    let ask = s.begin("b", "我平常要怎么回答？")?;
    let result = Episode::default().call(&s.db, s.active, ask, &query(""))?;
    assert_eq!(result["items"].as_array().unwrap().len(), 1);
    assert_eq!(result["items"][0]["statement"], UPDATE);
    Ok(())
}

#[test]
fn daily_guide_preserves_boundaries_and_orders_corrections_by_the_user() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    save(&mut s, "seed")?;
    let t = s.begin("seed", UPDATE)?;
    let mut e = Episode::new(UPDATE.trim_end_matches('。'));
    e.guide("我平常喝茶。");
    e.call(&s.db, s.active, t, &query("回答顺序"))?;
    assert!(
        e.call(&s.db, s.active, t, &help("以后请先给我结论我平常喝茶。", 1))
            .is_err()
    );
    e.call(&s.db, s.active, t, &help(UPDATE.trim_end_matches('。'), 1))?;
    let mut drink = help("我平常喝茶。", 0);
    drink["topic"] = json!("饮料");
    e.call(&s.db, s.active, t, &drink)?;
    let last = "我现在希望先看图解。";
    e.guide(last);
    e.call(&s.db, s.active, t, &help(last, 1))?;
    assert_eq!(
        e.call(&s.db, s.active, t, &help(UPDATE.trim_end_matches('。'), 1))?["staged"],
        false
    );
    complete(&s, t, &e)?;
    let mut q =
        s.db.prepare("SELECT quote FROM available_statements ORDER BY topic")?;
    let quotes = q
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    assert_eq!(quotes, vec![last, "我平常喝茶。"]);
    Ok(())
}

#[test]
fn daily_withdrawing_a_side_question_keeps_the_earlier_correction() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    save(&mut s, "seed")?;
    let t = s.begin("seed", UPDATE)?;
    let mut e = Episode::new(UPDATE);
    e.call(&s.db, s.active, t, &query("回答顺序"))?;
    e.call(&s.db, s.active, t, &help(UPDATE, 1))?;
    e.guide("这个能塞进一页吗？");
    e.restrict("上一句作废。");
    e.guide("上一句作废。");
    assert!(e.changes());
    complete(&s, t, &e)?;
    assert_eq!(
        s.db.query_row("SELECT quote FROM available_statements", [], |r| r
            .get::<_, String>(0))?,
        UPDATE
    );
    Ok(())
}

#[test]
fn daily_retraction_disallows_a_late_tool_call() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    let t = s.begin("seed", FIRST)?;
    for limit in ["撤回刚才的更正。", "上一句作废。", "别记这句。"] {
        let mut e = Episode::new(FIRST);
        e.call(&s.db, s.active, t, &help(FIRST, 0))?;
        e.restrict(limit);
        assert!(!e.changes());
        e.guide(limit);
        assert!(e.call(&s.db, s.active, t, &help(FIRST, 0)).is_err());
    }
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
    assert!(ep.call(&s.db, s.active, seq, &help(UPDATE, 0)).is_err());
    let mut allowed = Episode::new(FIRST);
    allowed.guide(UPDATE);
    assert!(allowed.call(&s.db, s.active, seq, &help(UPDATE, 0)).is_ok());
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

#[test]
fn scope_applies_across_sentences_and_steering() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    let seq = s.begin("one", FIRST)?;
    for limit in [
        "这条偏好仅适用于本项目。",
        "这是这门课的特殊要求，其他项目不要沿用。",
        "请只在当前会话里用。",
        "仅限这次。",
        "Only use this in this project.",
        "Please don’t save it.",
        "Just for this course.",
        "For this chat only.",
    ] {
        let mut ep = Episode::new(&format!("{FIRST}{limit}"));
        assert!(
            ep.call(&s.db, s.active, seq, &help(FIRST, 0)).is_err(),
            "{limit}"
        );
        ep.guide(UPDATE);
        assert!(
            ep.call(&s.db, s.active, seq, &help(UPDATE, 0)).is_err(),
            "{limit}"
        );
        let mut ep = Episode::new(FIRST);
        ep.call(&s.db, s.active, seq, &help(FIRST, 0))?;
        ep.restrict(limit);
        assert!(!ep.changes());
    }
    for text in [
        "我希望所有项目都先给出结论。",
        "我平时只喝茶。",
        "以后我写报告都想先看图表。",
    ] {
        assert!(
            Episode::new(text)
                .call(&s.db, s.active, seq, &help(text, 0))
                .is_ok(),
            "{text}"
        );
    }
    Ok(())
}

#[test]
fn a_local_preference_never_overrides_independent_sources_on_restart() -> Result<()> {
    for corroborated in [true, false] {
        let tmp = tempfile::tempdir()?;
        let mut s = Store::open(tmp.path())?;
        let local = format!("{FIRST}仅适用于这个项目。");
        let first = s.begin("local", &local)?;
        let mut episode = Episode::new(&local);
        assert!(
            episode
                .call(&s.db, s.active, first, &help(FIRST, 0))
                .is_err()
        );
        complete(&s, first, &episode)?;
        if corroborated {
            s.manage("open", 0, "")?;
            save(&mut s, "second")?;
        }
        s.project_select(-1, "elsewhere")?;
        let asked = s.begin("another", "用我的习惯")?;
        let room = s.active;
        Episode::default().call(&s.db, room, asked, &query(""))?;
        s.finish(asked, "answer", "complete")?;
        recall::bind(&s.db, room, "another")?;

        drop(s);
        let s = Store::open(tmp.path())?;
        assert_eq!(
            s.db.query_row("SELECT count(*) FROM available_statements", [], |r| r
                .get::<_, i64>(0))?,
            i64::from(corroborated)
        );
        assert_eq!(
            s.db.query_row(
                "SELECT count(*) FROM available_statements WHERE source=?",
                [first],
                |r| r.get::<_, i64>(0)
            )?,
            0
        );
        assert!(
            s.db.query_row("SELECT prompt FROM turns WHERE seq=?", [first], |r| r
                .get::<_, String>(0))?
                .contains(FIRST)
        );
        assert!(recall::valid(&s.db, room, "another")?);
    }
    Ok(())
}
