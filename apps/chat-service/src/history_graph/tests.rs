use super::*;
use crate::store::Store;
use std::collections::BTreeSet;

fn chat(s: &mut Store, remote: &str, user: &str, ai: &str) -> Result<i64> {
    s.manage("open", 0, "")?;
    let seq = s.begin(remote, user)?;
    s.finish(seq, ai, "complete")?;
    Ok(seq)
}

fn view(s: &Store, request: Value) -> Value {
    let mut v = request;
    v["id"] = json!(s.active);
    let answer = command(&s.db, s.project, s.active, &v);
    assert_eq!(answer["ok"], true, "{answer}");
    answer
}

fn item<'a>(v: &'a Value, seq: i64, kind: &str) -> &'a Value {
    v["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["kind"] == kind && r["seq"] == seq)
        .unwrap_or_else(|| panic!("missing {kind} of {seq} in {v}"))
}

#[test]
fn recalled_old_answer_names_the_current_correction_and_rechecks_access() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    let a = chat(&mut s, "design", "脉图采样方案", "先按两次试验")?;
    let original = s.active;
    let b = chat(&mut s, "changed", "以三次采样为准。", "记录条件")?;
    let changed = s.active;
    s.navigate(original)?;
    let old = view(&s, json!({"seq":a}));
    let node = item(&old, a, "assistant")["node"].clone();
    view(
        &s,
        json!({"action":"correct","seq":a,"source":b,"node":node,"revision":old["revision"]}),
    );

    drop(s);
    let mut s = Store::open(tmp.path())?;
    s.manage("open", 0, "")?;
    let current = s.begin("continue", "沿之前的办法继续")?;
    let reader = s.active;
    let read = |s: &Store| {
        crate::recall::read(
            &s.db,
            reader,
            current,
            &json!({"turn":a,"query":"","room_only":false,"cursor":0}),
        )
    };
    let page = read(&s)?[0]["text"].as_str().unwrap().to_owned();
    assert!(page.contains("以三次采样为准。"), "{page}");
    assert!(page.contains("先按两次试验"));
    assert!(s.db.query_row(
        "SELECT EXISTS(SELECT 1 FROM prior_reads WHERE turn=? AND source=?)",
        [current, b],
        |r| r.get::<_, bool>(0)
    )?);
    s.navigate(changed)?;
    let stage = view(&s, json!({"seq":b}));
    let source = &item(&stage, b, "user")["node"];
    let split = view(
        &s,
        json!({"seq":b,"node":source,"action":"split","revision":stage["revision"]}),
    );
    assert!(!json!(read(&s)?).to_string().contains("三次"));
    view(
        &s,
        json!({"seq":b,"node":source,"action":"restore","revision":split["revision"]}),
    );
    assert!(json!(read(&s)?).to_string().contains("三次"));
    s.navigate(reader)?;
    s.manage("move", changed, "trash")?;
    assert!(!json!(read(&s)?).to_string().contains("三次"));
    Ok(())
}

#[test]
fn correction_lookup_does_not_scan_unrelated_archived_history() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    let a = chat(&mut s, "initial", "取样", "两次")?;
    let room = s.active;
    let b = chat(&mut s, "change", "三次", "好")?;
    let changed = s.active;
    let source = item(&view(&s, json!({"seq":b})), b, "user")["node"].clone();
    chat(&mut s, "archive", "别的事情", "已结束")?;
    let archive = s.active;
    s.navigate(room)?;
    s.manage("move", archive, "archive")?;
    let stage = view(&s, json!({"seq":a}));
    let node = &item(&stage, a, "assistant")["node"];
    view(
        &s,
        json!({"seq":a,"action":"correct","source":b,"node":node,"revision":stage["revision"]}),
    );
    let lookup = |s: &Store| -> Result<(i64, i32)> {
        let mut q =
            s.db.prepare("SELECT correction FROM history_current WHERE seq=? AND correction!=0")?;
        let correction = q.query_row([a], |r| r.get(0))?;
        Ok((correction, q.get_status(rusqlite::StatementStatus::VmStep)))
    };
    let (before, small) = lookup(&s)?;
    assert_eq!(source, before);
    s.db.execute(
        "WITH RECURSIVE extra(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM extra WHERE i<5000)
         INSERT INTO turns(room,prompt,reply,state) SELECT ?1,'甲','乙','complete' FROM extra",
        [archive],
    )?;
    let (after, large) = lookup(&s)?;
    assert_eq!(source, after);
    assert!(
        large < small * 2,
        "SQLite VM steps grew from {small} to {large}"
    );
    s.manage("move", changed, "trash")?;
    assert_eq!(lookup(&s)?.0, -1);
    Ok(())
}

#[test]
fn a_late_explicit_link_has_its_own_lifetime_but_is_not_a_decision() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    let a = chat(&mut s, "a", "当时暂不考虑 B", "保留 B")?;
    let original = s.active;
    let before = view(&s, json!({"seq":a}));
    let b = chat(&mut s, "b", "后来试了 B", "尚无对照")?;
    let stage = view(&s, json!({"seq":b}));
    let options = view(&s, json!({"action":"sources","seq":b}));
    assert_eq!(item(&options, a, "user")["room"], original);
    let linked = view(
        &s,
        json!({"action":"link","seq":b,"source":a,"revision":stage["revision"]}),
    );
    assert_eq!(item(&linked, a, "assistant")["linked"], true);
    assert_eq!(item(&linked, a, "assistant")["adopted"], false);
    let linked_at = &linked["revision"];
    let current = s.active;
    s.navigate(original)?;
    assert_eq!(
        item(&view(&s, json!({"seq":a})), b, "user")["relation"],
        "从这里继续"
    );
    assert!(
        !view(&s, json!({"seq":a,"as_of":before["revision"]}))
            .to_string()
            .contains("后来试了")
    );
    s.navigate(current)?;
    let detached = view(
        &s,
        json!({"action":"unlink","seq":b,"source":a,"revision":linked_at}),
    );
    assert!(!detached.to_string().contains("保留 B"));
    assert_eq!(
        item(
            &view(&s, json!({"seq":b,"as_of":linked_at})),
            a,
            "assistant"
        )["linked"],
        true
    );
    assert_eq!(
        s.db.query_row("SELECT count(*) FROM history_reviews", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    s.relocate(current, 0, "new:其他项目")?;
    assert!(
        !view(&s, json!({"action":"sources","seq":b}))
            .to_string()
            .contains("保留 B")
    );
    Ok(())
}

#[test]
fn same_release_restart_and_a_late_trial_invalidate_only_the_affected_stage() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    let a = chat(&mut s, "old", "旧问题", "先仿真")?;
    let room = s.active;

    tick(&s.db)?;
    let initial = view(&s, json!({"seq":a}));
    assert_eq!(initial["ready"], true);
    assert!(item(&initial, a, "assistant")["created"].is_number());
    drop(s);
    let mut s = Store::open(tmp.path())?;
    assert_eq!(view(&s, json!({"seq":a}))["revision"], initial["revision"]);
    let b = chat(&mut s, "new", "另一个问题", "待验证")?;
    tick(&s.db)?;
    s.db.execute(
        "INSERT INTO experiments(project,turn,key,plan,origin,background,state)
      VALUES(0,?,'key',?,'chat',0,'proposal')",
        params![
            a,
            json!({"title":"虚拟采样","bench":{"tool":"serial-demo"}}).to_string()
        ],
    )?;
    let exp = s.db.last_insert_rowid();
    s.db.execute("UPDATE experiments SET state='queued' WHERE id=?", [exp])?;
    s.db.execute(
        "INSERT INTO trials(experiment,step,state) VALUES(?,1,'running')",
        [exp],
    )?;
    s.db.execute(
        "UPDATE trials SET state='ok',score=12 WHERE experiment=?",
        [exp],
    )?;
    assert_eq!(view(&s, json!({"seq":b}))["ready"], true);
    s.navigate(room)?;
    let late = view(&s, json!({"seq":a}));
    assert_eq!(late["ready"], false);
    assert_eq!(item(&late, a, "approval")["adopted"], false);
    assert_eq!(item(&late, a, "proposal")["experiment"], exp);
    assert!(
        item(&late, a, "trial")["excerpt"]
            .as_str()
            .unwrap()
            .contains("虚拟串口")
    );
    assert_eq!(
        view(&s, json!({"seq":a,"as_of":initial["revision"]}))["summary"],
        initial["summary"]
    );
    tick(&s.db)?;
    let ready = view(&s, json!({"seq":a}));
    assert_eq!(ready["summary"], late["summary"]);
    assert_eq!(ready["ready"], true);
    s.db.execute("DELETE FROM experiments WHERE id=?", [exp])?;
    let forgotten = view(&s, json!({"seq":a,"as_of":late["revision"]}));
    assert!(!forgotten.to_string().contains("虚拟"));
    Ok(())
}

#[test]
fn moving_a_conversation_does_not_import_another_projects_approval() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    let seq = chat(&mut s, "owner", "甲范围", "甲的提议")?;
    let initial = view(&s, json!({"seq":seq}));
    let node = &item(&initial, seq, "assistant")["node"];
    let approved = view(
        &s,
        json!({"seq":seq,"action":"adopt","node":node,"revision":initial["revision"]}),
    );
    assert_eq!(item(&approved, seq, "assistant")["adopted"], true);
    s.relocate(s.active, 0, "new:乙范围")?;
    let moved = view(&s, json!({"seq":seq}));
    assert_eq!(item(&moved, seq, "assistant")["adopted"], false);
    assert_eq!(item(&moved, seq, "assistant")["can_restore"], false);
    assert_eq!(
        s.db.query_row(
            "SELECT count(*) FROM history_current WHERE project=? AND adopted",
            [s.project],
            |r| r.get::<_, i64>(0)
        )?,
        0
    );
    Ok(())
}

#[test]
fn bounded_tick_makes_progress_without_replaying_unfinished_work() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    let seq = chat(&mut s, "dense", "校验", "对比")?;
    s.db.execute(
        "WITH RECURSIVE files(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM files WHERE i<82)
      INSERT INTO assets(id,project,room,turn,name,kind)
      SELECT i,0,?1,?2,'文件'||i,'text' FROM files",
        [s.active, seq],
    )?;
    let direct = view(&s, json!({"seq":seq}));
    tick(&s.db)?;
    let partial = view(&s, json!({"seq":seq}));
    assert_eq!(partial["ready"], false);
    assert_eq!(partial["summary"], direct["summary"]);
    tick(&s.db)?;
    let full = view(&s, json!({"seq":seq}));
    assert_eq!(full["ready"], true);
    assert_eq!(full["summary"], direct["summary"]);
    let changes = s.db.total_changes();
    tick(&s.db)?;
    assert_eq!(s.db.total_changes(), changes);
    Ok(())
}

#[test]
fn later_branch_cannot_rewrite_the_earlier_stage_or_confer_consent() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    let a = chat(&mut s, "first", "先讨论两种近似", "提议甲")?;
    let room = s.active;
    tick(&s.db)?;
    let initial = view(&s, json!({"seq":a}));
    let node = &item(&initial, a, "assistant")["node"];
    assert_eq!(item(&initial, a, "assistant")["adopted"], false);
    let adopted = view(
        &s,
        json!({"seq":a,"node":node,"action":"adopt","revision":initial["revision"]}),
    );
    let b = chat(&mut s, "second", "只在低速下用乙", "乙待复测")?;
    s.db.execute("INSERT INTO prior_reads VALUES(?,?)", [b, a])?;
    s.manage("open", room, "")?;
    let stale = command(
        &s.db,
        s.project,
        room,
        &json!({"id":room,"seq":a,"action":"split","node":node,"revision":adopted["revision"]}),
    );
    assert_eq!(stale["ok"], false);
    let now = view(&s, json!({"seq":a}));
    assert_eq!(item(&now, b, "user")["excerpt"], "只在低速下用乙");
    assert_eq!(item(&now, b, "assistant")["adopted"], false);
    assert_eq!(item(&now, a, "assistant")["adopted"], true);
    let corrected = view(
        &s,
        json!({"seq":a,"action":"correct","node":node,"source":b,"revision":now["revision"]}),
    );
    assert_eq!(item(&corrected, a, "assistant")["corrected"], true);
    assert_eq!(item(&corrected, a, "assistant")["adopted"], false);
    let current = corrected["summary"].as_str().unwrap();
    assert!(current.contains("只在低速下用乙"), "{current}");
    assert!(!current.contains("提议甲"));
    let then = view(&s, json!({"seq":a,"as_of":adopted["revision"]}));
    assert!(then["summary"].as_str().unwrap().contains("提议甲"));
    assert_eq!(item(&then, a, "assistant")["adopted"], true);
    assert!(!then.to_string().contains("低速"));
    let before = view(&s, json!({"seq":a,"as_of":corrected["previous"]}));
    assert_eq!(item(&before, a, "assistant")["adopted"], true);
    let restored = view(
        &s,
        json!({"seq":a,"action":"restore","node":node,"revision":corrected["revision"]}),
    );
    assert_eq!(item(&restored, a, "assistant")["adopted"], true);
    let split = view(
        &s,
        json!({"seq":a,"action":"split","node":node,"revision":restored["revision"]}),
    );
    assert_eq!(item(&split, a, "assistant")["split"], true);
    let rejoined = view(
        &s,
        json!({"seq":a,"action":"restore","node":node,"revision":split["revision"]}),
    );
    assert_eq!(item(&rejoined, a, "assistant")["split"], false);
    let again = view(
        &s,
        json!({"seq":a,"action":"correct","node":node,"source":b,"revision":rejoined["revision"]}),
    );
    assert_eq!(item(&again, a, "assistant")["corrected"], true);
    let rev = again["revision"].clone();
    drop(s);
    let s = Store::open(tmp.path())?;
    assert_eq!(view(&s, json!({"seq":a}))["revision"], rev);
    assert_eq!(
        s.db.query_row("SELECT count(*) FROM work_steps", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    Ok(())
}

#[test]
fn both_directions_cycle_and_duplicate_paths_stay_paged_and_scoped() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    let focus = chat(&mut s, "focus", "对比", "汇总")?;
    let room = s.active;
    let mut expected = BTreeSet::from([focus]);
    for i in 1..=22 {
        let peer = chat(&mut s, &format!("p{i}"), "其他方案", "未采用")?;
        expected.insert(peer);
        s.db.execute(
            "INSERT INTO prior_reads VALUES(?,?),(?,?)",
            [peer, focus, focus, peer],
        )?;
        s.db.execute("INSERT INTO context_links VALUES(?,?)", [peer, focus])?;
    }
    s.project_select(-1, "另一范围")?;
    let foreign = chat(&mut s, "foreign", "不应出现在摘要", "其他项目")?;
    let secret = view(&s, json!({"seq":foreign}));
    let hidden = &item(&secret, foreign, "assistant")["node"];
    s.db.execute("INSERT INTO prior_reads VALUES(?,?)", [focus, foreign])?;
    s.navigate(room)?;
    assert_eq!(
        command(
            &s.db,
            s.project,
            room,
            &json!({"id":room,"seq":focus,"node":hidden})
        )["ok"],
        false
    );
    let mut seen = BTreeSet::new();
    let mut turns = BTreeSet::new();
    let mut after = 0;
    loop {
        let v = view(&s, json!({"seq":focus,"after":after}));
        assert!(!v.to_string().contains("其他项目"));
        assert!(!v.to_string().contains("不应出现在摘要"));
        let page = v["items"].as_array().unwrap();
        assert!(!page.is_empty());
        assert!(page.len() < expected.len());
        for row in page {
            assert!(seen.insert(row["node"].as_i64().unwrap()));
            turns.insert(row["seq"].as_i64().unwrap());
        }
        after = v["next"].as_i64().unwrap();
        if after == 0 {
            break;
        }
    }
    assert_eq!(turns, expected);
    assert_eq!(seen.len(), expected.len() * 2);
    Ok(())
}

#[test]
fn immutable_inputs_and_actual_runs_disappear_when_original_is_removed() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    s.project_select(-1, "材料")?;
    let seq = chat(&mut s, "run", "量测", "回答")?;
    s.db.execute("INSERT INTO assets(id,project,name,kind) VALUES(61,?1,'原件.csv','text'),(62,?1,'原件.csv','text')",[s.project])?;
    s.db.execute(
        "INSERT INTO material_spans(turn,asset,first,last) VALUES(?1,61,1,3),(?1,61,4,5),(?1,62,2,3)",
        [seq],
    )?;
    s.db.execute("INSERT INTO calculations(turn,request,program,file_name,state) VALUES(?,'req','print(2)','','running')",[seq])?;
    let run = s.db.last_insert_rowid();
    s.db.execute("INSERT INTO calculation_inputs VALUES(?,61)", [run])?;
    s.db.execute(
        "UPDATE calculations SET state='complete',elapsed_ms=23 WHERE id=?",
        [run],
    )?;
    tick(&s.db)?;
    let v = view(&s, json!({"seq":seq}));
    assert_eq!(item(&v, seq, "run")["adopted"], false);
    let materials = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["kind"] == "material")
        .collect::<Vec<_>>();
    assert_eq!(materials.len(), 2);
    s.db.execute(
        "INSERT INTO version_history VALUES(?1,'原件.csv',1,61),(?1,'原件.csv',2,62),(?1,'原件.csv',3,61)",
        [s.project])?;
    let selected = view(&s, json!({"seq":seq}));
    assert_eq!(item(&selected, seq, "material")["selection"], 3);
    let prior = view(&s, json!({"seq":seq,"as_of":v["revision"]}));
    assert_eq!(item(&prior, seq, "material")["selection"], 0);
    for m in materials {
        assert_eq!(
            m["asset"].as_i64().unwrap() - 60,
            m["version"].as_i64().unwrap()
        );
    }
    s.db.execute("DELETE FROM assets WHERE id=61", [])?;
    let old = view(&s, json!({"seq":seq,"as_of":v["revision"]}));
    assert!(
        old["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["asset"] != 61 && r["kind"] != "run")
    );
    assert_eq!(item(&old, seq, "material")["asset"], 62);
    assert!(!old.to_string().contains("回答"));
    assert_eq!(
        s.db.query_row("SELECT reply FROM turns WHERE seq=?", [seq], |r| r
            .get::<_, String>(0))?,
        "回答"
    );
    assert_eq!(
        s.db.query_row(
            "SELECT count(*) FROM history_events WHERE kind='material' AND ref=61",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        0
    );
    Ok(())
}

#[test]
fn withdrawn_correction_never_resurrects_a_decision_or_leaks_from_old_summaries() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    let a = chat(&mut s, "initial", "猜测", "候选方案")?;
    let room = s.active;
    let b = chat(&mut s, "correct", "撤掉私有旧条件", "已记下")?;
    let other = s.active;
    s.navigate(room)?;
    let initial = view(&s, json!({"seq":a}));
    let node = &item(&initial, a, "assistant")["node"];
    let adopted = view(
        &s,
        json!({"seq":a,"action":"adopt","node":node,"revision":initial["revision"]}),
    );
    let updated = view(
        &s,
        json!({"seq":a,"action":"correct","source":b,"node":node,"revision":adopted["revision"]}),
    );
    assert!(updated.to_string().contains("私有旧条件"));
    tick(&s.db)?;
    s.manage("move", other, "trash")?;
    let hidden = view(&s, json!({"seq":a,"as_of":updated["revision"]}));
    assert!(!hidden.to_string().contains("私有旧条件"));
    assert!(!hidden["summary"].as_str().unwrap().contains("候选方案"));
    s.navigate(other)?;
    s.purge(other, b)?;
    s.navigate(room)?;
    let after = view(&s, json!({"seq":a}));
    assert!(!after.to_string().contains("私有旧条件"));
    assert_eq!(item(&after, a, "assistant")["adopted"], false);
    assert_eq!(
        s.db.query_row(
            "SELECT count(*) FROM history_events WHERE turn=?1 OR via=?1",
            [b],
            |r| r.get::<_, i64>(0)
        )?,
        0
    );
    Ok(())
}

#[test]
fn owner_source_page_starts_at_the_newest_visible_messages_without_sorting_history() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut s = Store::open(dir.path())?;
    chat(&mut s, "subject", "第一条", "收到")?;
    let room = s.active;
    let grow = |size: i64| -> Result<()> {
        s.db.execute("WITH RECURSIVE many(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM many WHERE i<?2)
            INSERT INTO turns(room,prompt,reply,state) SELECT ?1,'消息 ' || i,'回复','complete' FROM many",
            [room,size])?;
        Ok(())
    };
    let page = |n: i64| -> Result<(Vec<i64>, i32)> {
        let mut q = s.db.prepare(browse::CHOICES)?;
        let ids = q
            .query_map([room, 0, i64::MAX, 9, n], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        assert_eq!(q.get_status(rusqlite::StatementStatus::Sort), 0);
        Ok((ids, q.get_status(rusqlite::StatementStatus::VmStep)))
    };
    grow(40)?;
    let (_, small) = page(0)?;
    grow(5000)?;
    let (a, big) = page(0)?;
    let (b, _) = page(9)?;
    assert!(big < small * 2, "steps {small} -> {big}");
    assert_eq!(a.len(), 9);
    assert_eq!(b.len(), 9);
    assert_eq!(a[8], b[0] + 1);
    assert_eq!(a[0], 5041);
    s.db.execute("INSERT INTO stale_personal VALUES(?)", [a[0]])?;
    assert_eq!(page(0)?.0[0], a[1]);
    Ok(())
}
