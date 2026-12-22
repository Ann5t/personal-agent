//! A scripted model controls only the suggested plan, not the receipt.
use super::*;
use crate::execution::{Pool, lab::Runner};

fn trial(n: i64) -> Value {
    let question = if n == 1 {
        "误差能否由偏心解释"
    } else {
        "固定偏心后改变倾角是否更好"
    };
    json!({"quote":if n==1 {"初始材料中的条件"}else{"角度和偏心都可能"},
    "difference":question,
    "experiment":{"title":question,"question":question,"metric":"误差",
    "direction":"min","rounds":1,"patience":1,"target":0.1,"seconds":6,
    "inputs":[],"fixed":false,"program":if n==1 {
        "x=abs(10-9)\nprint(json.dumps(dict(score=x,note='角度和偏心都可能',state=x)))"
    }else{
        "x=abs(10-9-1)\nprint(json.dumps(dict(score=x,note='固定偏心再校正角度',state=x)))"
    }}})
}

fn answer(s: &mut Session, v: &Value) -> Result<String> {
    let db = &s.db.db;
    schedule(db)?;
    let (c, input) =
        candidate(db, true, &mut 0, |_, _| Ok(true))?.context("expected a new check")?;
    assert!(c.spare);
    db.execute(
        "UPDATE work_steps SET issued=unixepoch(),attempt=1,state='running' WHERE id=?",
        [c.id],
    )?;
    c.finish(s, "complete", &v.to_string())?;
    Ok(input)
}
fn run(s: &Session, id: i64) -> Result<()> {
    let db = &s.db.db;
    let mut r = Runner::default();
    let pool = Pool::default();
    let state = || {
        db.query_row("SELECT state FROM experiments WHERE id=?", [id], |r| {
            r.get::<_, String>(0)
        })
    };
    assert_eq!(state()?, "queued");
    assert!(!r.poll(db, &pool, true)?);
    assert!(!r.busy() && state()? == "queued");
    if std::env::var_os("PA_TEST_SANDBOX").is_some() {
        // The rest of the suite can saturate /proc/loadavg. Check the two
        // admission decisions independently, keeping the real sandbox, disk
        // checks, database and deadlines on both paths.
        r.kick();
        r.poll_with_capacity(db, &pool, false, || false)?;
        assert!(!r.busy() && state()? == "queued");
        let start = Instant::now();
        loop {
            r.kick();
            r.poll_with_capacity(db, &pool, false, || true)?;
            if !r.busy() && state()? != "queued" {
                break;
            }
            ensure!(start.elapsed() < Duration::from_secs(16), "sandbox timeout");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(state()?, if id == 1 { "limit" } else { "target" });
    } else {
        let (note, score, state) = if id == 1 {
            ("角度和偏心都可能", 1.0, "limit")
        } else {
            ("固定偏心再校正角度", 0.0, "target")
        };
        db.execute(
            "INSERT INTO trials(experiment,step,state,score,note) VALUES(?,1,'ok',?,?)",
            params![id, score, note],
        )?;
        db.execute(
            "UPDATE experiments SET state=?,completed=1,best=?,best_step=1 WHERE id=?",
            params![state, score, id],
        )?;
    }
    Ok(())
}
#[test]
fn a_watched_lab_can_learn_twice_without_another_message() -> Result<()> {
    let (tmp, store, room, project) = watch(true)?;
    store
        .db
        .execute("INSERT INTO lab_access VALUES(?,1,1)", [project])?;
    let mut s = Session::new(store, mpsc::channel().1);
    let input = answer(&mut s, &trial(1))?;
    assert!(input.contains("初始材料中的条件"));
    assert_eq!(status(&s.db.db, room)?["has_result"], false);
    assert!(
        status(&s.db.db, room)?["label"]
            .as_str()
            .unwrap()
            .contains("离线")
    );
    let detail = execution::lab::command(
        &s.db.db,
        project,
        true,
        &json!({"ticket":"view","project":project,"action":"detail","experiment":1}),
    );
    assert_eq!(detail["page"]["available"], true, "{detail}");
    run(&s, 1)?;
    drop(s);
    let mut s = Session::new(Store::open(tmp.path())?, mpsc::channel().1);
    let input = answer(&mut s, &trial(2))?;
    assert!(input.contains("角度和偏心都可能"), "{input}");
    run(&s, 2)?;
    let input = answer(
        &mut s,
        &json!({"quote":"固定偏心再校正角度","result":"对照中误差已降至零，仍需检验实物"}),
    )?;
    assert!(
        input.contains("固定偏心再校正角度") && input.contains("角度和偏心都可能"),
        "{input}"
    );
    assert_eq!(status(&s.db.db, room)?["has_result"], true);
    let history = crate::history_graph::command(&s.db.db, 0, room, &json!({"id":room,"seq":1}));
    assert!(
        history.to_string().contains("固定偏心再校正角度"),
        "{history}"
    );
    let db = &s.db.db;
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM discovery_results WHERE room=?",
            [room],
            |r| r.get::<_, i64>(0)
        )?,
        1
    );
    for _ in 0..60 {
        db.execute("UPDATE work_items SET touched=touched-86400", [])?;
        schedule(db)?;
        assert!(pending(db)?.is_empty());
    }
    assert_eq!(
        db.query_row("SELECT count(*) FROM experiments", [], |r| r
            .get::<_, i64>(0))?,
        2
    );
    Ok(())
}
#[test]
fn changing_permission_during_the_model_turn_cannot_resurrect_a_probe() -> Result<()> {
    let (_tmp, store, _, project) = watch(true)?;
    store
        .db
        .execute("INSERT INTO lab_access VALUES(?,1,1)", [project])?;
    let mut s = Session::new(store, mpsc::channel().1);
    let db = &s.db.db;
    schedule(db)?;
    let (check, _) = candidate(db, true, &mut 0, |_, _| Ok(true))?.unwrap();
    db.execute(
        "UPDATE work_steps SET state='running',issued=unixepoch(),attempt=1",
        [],
    )?;
    db.execute_batch(
        "UPDATE lab_access SET allowed=0,revision=2;UPDATE lab_access SET allowed=1,revision=3;",
    )?;
    check.finish(&mut s, "complete", &trial(1).to_string())?;
    assert_eq!(
        s.db.db
            .query_row("SELECT count(*) FROM experiments", [], |r| r
                .get::<_, i64>(0))?,
        0
    );
    Ok(())
}

#[test]
fn idle_probes_are_bounded_by_permission_evidence_and_actual_program() -> Result<()> {
    for mode in ["never", "unwatch", "revoke", "duplicate", "denied"] {
        let (_tmp, store, _, project) = watch(true)?;
        if mode != "never" {
            store
                .db
                .execute("INSERT INTO lab_access VALUES(?,1,1)", [project])?;
        }
        let mut s = Session::new(store, mpsc::channel().1);
        let mut v = trial(1);
        if mode == "denied" {
            v["experiment"]["inputs"] = json!([123]);
        }
        answer(&mut s, &v)?;
        let db = &s.db.db;
        if mode == "unwatch" {
            db.execute("UPDATE work_items SET watching=0", [])?;
        } else if mode == "revoke" {
            discovery::authorize(db, project, false)?;
        } else if mode == "duplicate" {
            run(&s, 1)?;
            v["quote"] = json!("角度和偏心都可能");
            v["experiment"]["question"] = json!("换个标题再执行一次");
            v["difference"] = json!("标题换了一下，其余相同");
            answer(&mut s, &v)?;
        }
        let db = &s.db.db;
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM experiments WHERE state='queued'",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            0,
            "{mode}"
        );
        schedule(db)?;
        assert!(pending(db)?.is_empty(), "{mode}");
    }
    Ok(())
}
