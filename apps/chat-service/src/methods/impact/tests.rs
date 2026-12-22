use super::*;

use crate::Store;

const RULE: &str = "快速档取比例 1/8=0.8";
pub(crate) fn samples() -> Result<(tempfile::TempDir, Store, i64)> {
    let dir = tempfile::tempdir()?;
    let mut s = Store::open(dir.path())?;
    s.db.execute("INSERT INTO devices VALUES('desk','desktop',0,0)", [])?;
    s.device = "desk".into();
    s.project_select(-1, "试验台")?;
    crate::discovery::authorize(&s.db, 1, true)?;
    let t = s.begin("recipe", "两档换算按手册走")?;
    let note=call(&s.db,1,t,&json!({"action":"offer","name":"两档换算","when":"估算长度时",
        "signals":["长度","换算"],"principle":RULE,"steps":["读原值","按档位换算"],
        "tools":"纸笔","verify":"和标准尺对照","counterexample":"长焦另算","exception":"长焦时",
        "recover":"复测","alternative":"按原尺寸","environment":"测试台","source":"report","excerpt":"两档换算按手册走"}))?["id"].as_i64().unwrap();
    s.finish(t, "写下换算方法", "complete")?;
    owner(
        &s.db,
        1,
        1,
        "desk",
        &json!({"id":note,"cmd":"trial","revision":0}),
    )?;
    for (i, (ask, answer)) in [
        ("甲用常规档，长度 15 mm", "常规档是 1 倍，所以仍为 15 mm。"),
        ("乙快速档，原值 80 mm", "按快速档，80×0.8=64 mm。"),
        ("丙快速档，原值 40 mm", "按快速档，40×0.8=32 mm。"),
        ("丁只查方法，长度 80 mm", "只查阅，按原设计做。"),
    ]
    .iter()
    .enumerate()
    {
        s.active = 0;
        let turn = s.begin(&format!("room{i}"), ask)?;
        // These fixtures represent approved project uses in different rooms.
        s.db.execute(
            "INSERT INTO method_turns(turn,note,revision,opened) VALUES(?,?,1,unixepoch())",
            [turn, note],
        )?;
        if i != 3 {
            s.db.execute(
                "UPDATE method_turns SET decision='按档位换算',applied=unixepoch() WHERE turn=?",
                [turn],
            )?;
        }
        s.finish(turn, answer, "complete")?;
    }
    s.db.execute("UPDATE rooms SET folder='archive' WHERE id=3", [])?;
    s.active = 0;
    let downstream = s.begin("choose", "根据丙的计算决定支架类型")?;
    s.db.execute("INSERT INTO prior_reads VALUES(?,4)", [downstream])?;
    s.finish(downstream, "因此采用 32 mm 规格的滑块。", "complete")?;
    Ok((dir, s, note))
}
fn decision(p: &Packet) -> Value {
    json!({"checked":p.stamp,"decision":{"fault":{"rule":RULE,"equation":"1/8=0.8"},"cases":[
        {"turn":2,"input":"甲用常规档","conclusion":"常规档是 1 倍","kind":"unchanged","why":"只影响快速档"},
        {"turn":3,"input":"80 mm","conclusion":"80×0.8=64 mm","equation":"80×0.8=64"},
        {"turn":4,"input":"40 mm","conclusion":"40×0.8=32 mm","equation":"40×0.8=32","premise":"32 mm","next":6,"quote":"因此采用 32 mm 规格"},
        {"turn":5,"input":"80 mm","conclusion":"只查阅","kind":"number"}
    ]}})
}
fn stamp(s: &Store) -> Result<String> {
    Ok(s.db.query_row(
        "SELECT CAST(revision AS TEXT) FROM follows WHERE project=1",
        [],
        |r| r.get(0),
    )?)
}
fn next(s: &Store) -> Result<Packet> {
    Packet::next(&s.db, 1)?.context("missing audit")
}

#[test]
fn a_version_leads_only_to_real_uses_and_to_traceable_dependencies() -> Result<()> {
    let (_tmp, mut s, note) = samples()?;
    let p = next(&s)?;
    let data = p.data.to_string();
    assert!(!data.contains("丁") && data.contains("滑块"), "{data}");
    let rev = stamp(&s)?;
    let answer = decision(&p);
    assert!(p.finish(&mut s.db, &rev, &answer)?);
    let rows = history(&s.db, note, 1)?;
    assert_eq!(rows.len(), 3, "{rows:?}");
    let kind = |seq| {
        rows.iter().find(|r| r["turn"] == seq).unwrap()["kind"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert_eq!(kind(2), "unchanged");
    assert_eq!(kind(3), "number");
    assert_eq!(kind(4), "route");
    let notice: String = s.db.query_row(
        "SELECT t.reply FROM discoveries d JOIN turns t ON t.seq=d.initial",
        [],
        |r| r.get(0),
    )?;
    assert!(
        notice.contains("80×0.125=10")
            && notice.contains("40×0.125=5")
            && notice.contains("滑块")
            && !notice.contains("丁"),
        "{notice}"
    );
    assert_eq!(
        s.db.query_row("SELECT reply FROM turns WHERE seq=3", [], |r| r
            .get::<_, String>(0))?,
        "按快速档，80×0.8=64 mm。"
    );
    assert_eq!(
        s.db.query_row("SELECT folder FROM rooms WHERE id=3", [], |r| r
            .get::<_, String>(0))?,
        "archive"
    );
    assert_eq!(
        s.db.query_row("SELECT count(*) FROM work_steps", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    assert_eq!(
        s.db.query_row(
            "SELECT count(*) FROM change_stream WHERE kind='method_error'",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        3
    );
    assert_eq!(exams::evidence(&s.db, note)?["unresolved"], 1);
    assert!(Packet::next(&s.db, 1)?.is_none());
    assert!(!p.finish(&mut s.db, &rev, &answer)?);
    // A repeated counterexample cannot initiate another ignored finding.
    s.db.execute(
        "UPDATE method_watch SET done=0,cursor=0,change=change+1",
        [],
    )?;
    let p = next(&s)?;
    let rev = stamp(&s)?;
    assert!(!p.finish(&mut s.db, &rev, &decision(&p))?);
    assert_eq!(
        s.db.query_row("SELECT count(*) FROM discoveries", [], |r| r
            .get::<_, i64>(0))?,
        1
    );
    s.db.execute("INSERT INTO stale_personal VALUES(3)", [])?;
    assert!(history(&s.db, note, 1)?.is_empty());
    Ok(())
}

#[test]
fn stop_revocation_isolation_and_withdrawal_prevent_publication() -> Result<()> {
    for sql in [
        "UPDATE follows SET allowed=0",
        "INSERT INTO stale_personal VALUES(3)",
        "INSERT INTO local_context VALUES(3)",
        "UPDATE devices SET revoked=1",
        "UPDATE rooms SET folder='trash' WHERE id=3",
        "INSERT INTO method_reviews(family,revision,note,feedback,device) VALUES(1,2,1,'pause','desk')",
        "DELETE FROM route_notes WHERE id=1",
    ] {
        let (_tmp, mut s, _note) = samples()?;
        let p = next(&s)?;
        let rev = stamp(&s)?;
        s.db.execute_batch(sql)?;
        assert!(!p.finish(&mut s.db, &rev, &decision(&p))?, "{sql}");
        assert_eq!(
            s.db.query_row("SELECT count(*) FROM discoveries", [], |r| r
                .get::<_, i64>(0))?,
            0
        );
    }
    Ok(())
}
#[test]
fn a_lead_or_later_change_cannot_prove_an_earlier_error() -> Result<()> {
    let (_tmp, mut s, note) = samples()?;
    let p = next(&s)?;
    let rev = stamp(&s)?;
    let mut proposal = decision(&p);
    proposal["decision"]["fault"] = json!({"rule":RULE,"old":"0.8","new":"0.125","correction":6});
    assert!(!p.finish(&mut s.db, &rev, &proposal)?);
    assert!(history(&s.db, note, 1)?.is_empty());
    assert_eq!(exams::evidence(&s.db, note)?["unresolved"], 0);
    for raw in ["1/3=0.333", "1/0=0.8", "1/8=0.125", "1/8=0.80", "1/8=0.8+2"] {
        let data = json!({"method":{"principle":raw}});
        let fault =
            json!({"rule":raw,"equation": if raw.starts_with("1/8=0.8"){"1/8=0.8"}else{raw}});
        assert!(replay::Fault::check(&data, &fault).is_none(), "{raw}");
    }
    Ok(())
}
#[test]
fn a_model_cannot_invent_numbers_or_a_downstream_route() -> Result<()> {
    let (_tmp, mut s, note) = samples()?;
    let p = next(&s)?;
    let rev = stamp(&s)?;
    let mut proposal = decision(&p);
    proposal["decision"]["cases"][1]["input"] = json!("180 mm");
    proposal["decision"]["cases"][2]["next"] = json!(5);
    assert!(p.finish(&mut s.db, &rev, &proposal)?);
    let rows = history(&s.db, note, 1)?;
    assert!(
        rows.iter()
            .any(|r| r["turn"] == 3 && r["kind"] == "unknown")
    );
    assert!(rows.iter().any(|r| r["turn"] == 4 && r["kind"] == "number"));
    Ok(())
}

#[test]
fn reports_are_visible_beside_old_answers_and_in_recalled_context_only_while_scoped() -> Result<()>
{
    let (_tmp, mut s, _) = samples()?;
    let p = next(&s)?;
    let rev = stamp(&s)?;
    assert!(p.finish(&mut s.db, &rev, &decision(&p))?);
    let output = s.db.query_row("SELECT initial FROM discoveries", [], |r| {
        r.get::<_, i64>(0)
    })?;
    let links = |room: i64, turn: i64| -> Result<Value> {
        let mut rows = [json!({"seq":turn,"state":"complete"})];
        decorate(&s.db, room, &mut rows)?;
        Ok(rows[0]["method_links"].clone())
    };
    assert_eq!(links(3, 3)?[0]["seq"], output);
    assert_eq!(links(6, 6)?[0]["seq"], output);
    assert!(links(5, 5)?.is_null());
    assert_eq!(links(7, output)?.as_array().unwrap().len(), 3);
    let snippet = crate::recall::bridge(&s.db, 3)?.unwrap().1;
    assert!(
        snippet.to_string().contains("复算后，80×0.125=10 mm"),
        "{snippet}"
    );
    assert!(!snippet.to_string().contains("滑块"));
    assert!(!crate::changes::check(&s.db, 6, false)?);
    assert!(s.db.query_row(
        "SELECT EXISTS(SELECT 1 FROM change_holds WHERE turn=6 AND level='revised')",
        [],
        |r| r.get::<_, bool>(0)
    )?);
    s.db.execute("INSERT INTO stale_personal VALUES(3)", [])?;
    assert!(links(6, 6)?.is_null());
    assert!(crate::recall::bridge(&s.db, 3)?.is_none());
    Ok(())
}

#[test]
fn using_the_original_input_does_not_make_a_later_route_depend_on_the_wrong_answer() -> Result<()> {
    let (_tmp, mut s, _) = samples()?;
    let p = next(&s)?;
    let rev = stamp(&s)?;
    let mut v = decision(&p);
    v["decision"]["cases"][2]["premise"] = json!("40 mm");
    assert!(p.finish(&mut s.db, &rev, &v)?);
    assert_eq!(
        s.db.query_row("SELECT kind FROM method_impact WHERE turn=4", [], |r| {
            r.get::<_, String>(0)
        })?,
        "number"
    );
    Ok(())
}

#[test]
fn an_untargeted_stop_in_the_same_room_halts_that_review_only() -> Result<()> {
    let (_dir, mut s, _) = samples()?;
    s.active = 2;
    let t = s.begin("room0", "停止这个探索")?;
    s.finish(t, "已停止", "complete")?;
    let review = next(&s)?;
    let uses = review.data["uses"].as_array().unwrap();
    assert!(uses.iter().all(|x| x["turn"] != 2));
    assert!(uses.iter().any(|x| x["turn"] == 3));
    Ok(())
}

#[test]
fn from_old_error_to_corrected_method_in_a_new_project() -> Result<()> {
    let (dir, mut s, old) = samples()?;
    let request = next(&s)?;
    let rev = stamp(&s)?;
    assert!(request.finish(&mut s.db, &rev, &decision(&request))?);
    assert!(!crate::changes::check(&s.db, 6, false)?);
    // The first affected example is archived. A second one with the same
    // reproducible error remains available; don't reopen the first one.
    let replay: Vec<(i64, String)> =
        s.db.prepare("SELECT revision,prompt FROM method_replay_inputs WHERE note=?")?
            .query_map([old], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
    assert_eq!(replay, vec![(2, "丙快速档，原值 40 mm".into())]);
    drop(s);
    let mut s = Store::open(dir.path())?;
    s.device = "desk".into();
    s.project = 1;
    s.active = 1;
    let t = s.begin("recipe", "用标准尺核对了快速档，八分之一是零点一二五。")?;
    let mut fix: Value = serde_json::from_str(&s.db.query_row(
        "SELECT body FROM method_defs WHERE note=?",
        [old],
        |r| r.get::<_, String>(0),
    )?)?;
    fix["action"] = json!("offer");
    fix["source"] = json!("report");
    fix["excerpt"] = json!("用标准尺核对了快速档");
    fix["principle"] = json!("快速档按原长度的八分之一换算");
    fix["replaces"] = json!(old);
    let corrected = call(&s.db, 1, t, &fix)?["id"].as_i64().unwrap();
    s.finish(t, "新方法先单独复测", "complete")?;
    assert_ne!(old, corrected);
    owner(
        &s.db,
        1,
        1,
        "desk",
        &json!({"id":corrected,"cmd":"trial","revision":2}),
    )?;
    let register = |label: &str| -> Result<i64> {
        s.db.execute("INSERT INTO method_exams(note,fingerprint,version,service,model,receipt,held,improved,errors,summary)
          SELECT note,fingerprint,version,?2,?3,?4,4,2,0,'{}' FROM method_defs WHERE note=?1",
          params![corrected,env!("CARGO_PKG_VERSION"),crate::MODEL,label])?;
        Ok(s.db.last_insert_rowid())
    };
    let offer = |e| {
        owner(
            &s.db,
            1,
            1,
            "desk",
            &json!({"id":corrected,"cmd":"suggest_other","revision":3,"turn":e}),
        )
    };
    assert!(offer(register("new inputs only")?).is_err());
    let n = register("new and replayed inputs")?;
    s.db.execute("INSERT INTO method_retests VALUES(?,?)", [n, replay[0].0])?;
    offer(n)?;
    s.active = 0;
    s.project_select(-1, "另一台仪器")?;
    let q = s.begin("remote", "这里也需要长度换算")?;
    let room = s.active;
    let ask = invite(&s.db, room, q, true)?.context("correction not offered")?;
    assert!(!ask.to_string().contains("40 mm"));
    let read = |turn| json!({"action":"read","id":turn});
    assert!(call(&s.db, room, q, &read(corrected)).is_err());
    s.finish(q, "正在核对单位。", "complete")?;
    let mut line = [json!({"seq":q,"state":"complete"})];
    crate::methods::decorate(&s.db, room, &mut line)?;
    let prompt = line[0]["method_question"]
        .as_str()
        .context("question hidden")?;
    assert!(
        prompt.contains("两档换算") && !prompt.contains("40 mm"),
        "{prompt}"
    );
    let use_it = s.begin("remote", "可以")?;
    assert!(invite(&s.db, room, use_it, true)?.is_some());
    assert!(call(&s.db, room, use_it, &read(old)).is_err());
    let view = call(&s.db, room, use_it, &read(corrected))?.to_string();
    assert!(
        view.contains("八分之一") && !view.contains("40 mm"),
        "{view}"
    );
    assert_eq!(
        s.db.query_row("SELECT folder FROM rooms WHERE id=3", [], |r| r
            .get::<_, String>(0))?,
        "archive"
    );
    assert_eq!(
        s.db.query_row("SELECT count(*) FROM work_steps", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    Ok(())
}
