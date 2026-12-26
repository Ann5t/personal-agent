use super::*;
use crate::{Store, discovery, execution::Pool};
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
mod calibration;

// Plans with no recorded origin must remain mutually exclusive.
fn automatic(db: &Connection, project: i64, plan: &Value) -> Result<bool> {
    super::automatic(db, project, plan, None)
}

#[test]
fn resuming_a_second_route_respects_the_first_until_its_trial_has_stopped() -> Result<()> {
    let d = tempfile::tempdir()?;
    let mut s = Store::open(d.path())?;
    discovery::authorize(&s.db, 0, true)?;
    s.db.execute("INSERT INTO lab_access VALUES(0,1,1)", [])?;
    discovery::tests::independent_trials(&mut s)?;
    let db = &s.db;
    let ready = || engine::next_ready(db, false, false, |_| false);
    db.execute_batch(
        "UPDATE experiments SET state='running' WHERE id=1;
        INSERT INTO trials(experiment,step,state) VALUES(1,1,'running');",
    )?;
    assert_eq!(ready()?, Some(2));
    db.execute("UPDATE research_paths SET root=(SELECT root FROM research_paths WHERE experiment=1) WHERE experiment=2",[])?;
    assert_eq!(ready()?, None);
    db.execute("UPDATE experiments SET state='paused' WHERE id=1", [])?;
    assert_eq!(ready()?, None);
    db.execute("UPDATE trials SET state='stopped'", [])?;
    assert_eq!(ready()?, Some(2));
    Ok(())
}

pub(super) fn sample() -> Value {
    json!({"title":"幂级数逼近","question":"能否将误差降到 0.02 以下？","metric":"误差",
           "direction":"min","rounds":8,"patience":2,"target":0.02,"seconds":12,
           "inputs":[],"fixed":false,
           "program":"x=(pa['state'] or 1)*0.1\nprint(json.dumps(dict(score=x,note='一次逼近',state=x,artifact='实测 '+str(x))))"})
}

fn act(s: &Store, exp: i64, revision: i64, action: &str) -> Value {
    command(
        &s.db,
        s.project,
        true,
        &json!({"ticket":"a","project":s.project,"experiment":exp,"control":revision,"action":action}),
    )
}
fn propose_one(s: &mut Store, p: &Value) -> Result<i64> {
    let t = s.begin(s.thread()?.as_deref().unwrap_or("subject"), "试算")?;
    let arg = json!({"params":{"arguments":p}});
    for _ in 0..2 {
        assert_eq!(propose(&s.db, s.active, t, &arg)?["ok"], true)
    }
    let exp =
        s.db.query_row("SELECT id FROM experiments WHERE turn=?", [t], |r| r.get(0))?;
    assert!(act(s, exp, 1, "start")["failure"].is_string());
    s.finish(t, "请复核", "complete")?;
    assert!(propose(&s.db, s.active, t, &arg).is_err());
    Ok(exp)
}

#[test]
fn interlock_stops_before_dispatch_in_either_room_even_after_a_long_supplement() -> Result<()> {
    for (other, prompt, hold) in [
        (false, "暂停所有实验".to_owned(), true),
        (true, "暂停所有实验".to_owned(), true),
        (true, "附录。".repeat(2001) + "暂停所有实验", true),
        (false, "请先停一下".to_owned(), true),
        (true, "请先停一下".to_owned(), false),
        (false, "不要暂停所有实验".to_owned(), false),
        (false, "如果误差不变，就暂停所有实验".to_owned(), false),
        (false, "解释一下「暂停所有实验」".to_owned(), false),
        (false, "现在怎么样".to_owned(), false),
    ] {
        let d = tempfile::tempdir()?;
        let mut s = Store::open(d.path())?;
        s.project_select(-1, "研究")?;
        let e = propose_one(&mut s, &sample())?;
        assert_eq!(act(&s, e, 1, "start")["page"]["state"], "queued");
        let turn: i64 =
            s.db.query_row("SELECT turn FROM experiments WHERE id=?", [e], |r| r.get(0))?;
        if other {
            s.manage("open", 0, "")?;
        }
        let t = s.begin(if other { "control" } else { "subject" }, &prompt)?;
        s.finish(t, "已收到", "complete")?;
        assert_eq!(
            crate::changes::allowed(&s.db, turn, false)?,
            !hold,
            "other={other} len={}",
            prompt.len()
        );
        let mut seen = -1;
        crate::changes::refresh(&s.db, &mut seen)?;
        assert_eq!(crate::changes::check(&s.db, turn, false)?, !hold);
        if hold {
            let mut runner = Runner::default();
            runner.poll(&s.db, &Pool::default(), false)?;
            assert!(!runner.busy());
            assert_eq!(act(&s, e, 2, "detail")["page"]["state"], "paused");
            assert_eq!(
                s.db.query_row("SELECT count(*) FROM trials", [], |r| r.get::<_, i64>(0))?,
                0
            );
        }
    }
    Ok(())
}

#[test]
fn changing_a_proposals_actual_input_blocks_even_a_valid_old_start_button() -> Result<()> {
    let d = tempfile::tempdir()?;
    let mut s = Store::open(d.path())?;
    let id = propose_one(&mut s, &sample())?;
    let original = s.active;
    s.manage("open", 0, "")?;
    let correction = s.begin("other", "这次只用低速的结果。")?;
    s.finish(correction, "收到", "complete")?;
    s.navigate(original)?;
    let graph =
        crate::history_graph::command(&s.db, s.project, original, &json!({"id":original,"seq":1}));
    let edit = crate::history_graph::command(
        &s.db,
        s.project,
        original,
        &json!({"id":original,"seq":1,
        "action":"correct","source":correction,"node":graph["items"][0]["node"],"revision":graph["revision"]}),
    );
    assert_eq!(edit["ok"], true, "{edit}");
    let stale = act(&s, id, 1, "start");
    assert!(stale["failure"].is_string(), "{stale}");
    assert_eq!(
        s.db.query_row("SELECT count(*) FROM trials", [], |r| r.get::<_, i64>(0))?,
        0
    );
    Ok(())
}

#[test]
fn repeated_measurements_report_the_range_without_selecting_a_winner() -> Result<()> {
    let d = tempfile::tempdir()?;
    let mut s = Store::open(d.path())?;
    let mut plan = sample();
    plan["target"] = Value::Null;
    let exp = propose_one(&mut s, &plan)?;
    s.db.execute(
        "INSERT INTO trials(experiment,step,state,score) VALUES
        (?1,1,'error',99),(?1,1,'ok',0.954),(?1,2,'ok',0.933)",
        [exp],
    )?;
    s.db.execute(
        "UPDATE experiments SET best=0.933,best_step=2,completed=2,state='limit' WHERE id=?",
        [exp],
    )?;
    assert!(control::completed(&s.db, 0, exp, false, "limit")?);
    let text: String = s.db.query_row(
        "SELECT reply FROM turns ORDER BY seq DESC LIMIT 1",
        [],
        |r| r.get(0),
    )?;
    assert!(
        text.contains("完成了 2 轮") && text.contains("0.933 到 0.954"),
        "{text}"
    );
    assert!(!text.contains("最佳") && !text.contains("目标"), "{text}");
    Ok(())
}

#[test]
fn deleting_a_lab_withdraws_only_its_linked_result() -> Result<()> {
    let d = tempfile::tempdir()?;
    let mut s = Store::open(d.path())?;
    let room = discovery::deliver(&s.db, 0, "sample", "计算", "验证近似")?.unwrap();
    s.navigate(room)?;
    let exp = propose_one(&mut s, &sample())?;
    s.db.execute(
        "UPDATE experiments SET best=0.01,best_step=2,completed=2,state='target' WHERE id=?",
        [exp],
    )?;
    assert!(control::completed(&s.db, 0, exp, false, "target")?);
    assert!(!control::completed(&s.db, 0, exp, false, "target")?);
    let seq = discovery::results::list(&s.db, room)?[0]["seq"]
        .as_i64()
        .unwrap();
    assert!(discovery::results::publish(
        &s.db,
        room,
        "independent",
        "另一条进展"
    )?);
    assert_eq!(
        discovery::results::list(&s.db, room)?
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(act(&s, exp, 1, "delete")["failure"].is_null());
    assert!(discovery::results::detail(&s.db, Some((room, seq)))?.is_none());
    assert_eq!(
        s.db.query_row("SELECT count(*) FROM attention WHERE seq=?", [seq], |r| r
            .get::<_, i64>(
            0
        ))?,
        0
    );
    assert_eq!(
        discovery::results::list(&s.db, room)?[0]["excerpt"],
        "另一条进展"
    );
    Ok(())
}

#[test]
fn bounded_results_are_distinct_from_achieving_the_target() -> Result<()> {
    let mut p = sample();
    let item = |score: i64| json!({"score":score,"note":"数值","state":[score]}).to_string();
    assert_eq!(plan::assess(&p, 3, Some(2.), 1, &item(4))?.finish, "flat");
    assert_eq!(plan::assess(&p, 8, Some(2.), 6, &item(1))?.finish, "limit");
    assert_eq!(plan::assess(&p, 1, None, 0, &item(0))?.finish, "target");
    assert_eq!(
        plan::assess(&p, 3, None, 0, r#"{"note":"无结论","stop":true,"score":2}"#)?.finish,
        "ended"
    );
    assert!(plan::assess(&p, 1, None, 0, "{}").is_err());
    p["direction"] = json!("max");
    p["target"] = json!(9);
    assert_eq!(
        plan::assess(&p, 8, Some(8.), 7, &item(10))?.finish,
        "target"
    );
    for (k, value) in [
        ("rounds", json!(25)),
        ("inputs", json!([9])),
        ("seconds", json!(31)),
        ("fixed", json!(true)),
        ("target", Value::Null),
    ] {
        let mut invalid = p.clone();
        invalid[k] = value;
        assert!(plan::validate(&invalid, true).is_err());
    }
    let gib = 1 << 30;
    assert!(!space::enough(10 * gib, 40 * gib, 0));
    assert!(space::enough(11 * gib, 40 * gib, 0));
    assert!(!space::enough(11 * gib, 40 * gib, 2 * gib));
    Ok(())
}

#[test]
fn owner_must_review_then_start_an_immutable_scoped_plan() -> Result<()> {
    let d = tempfile::tempdir()?;
    let mut s = Store::open(d.path())?;
    s.project_select(-1, "研究")?;
    let exp = propose_one(&mut s, &sample())?;
    assert_eq!(act(&s, exp, 1, "list")["page"]["count"], 1);
    assert_eq!(act(&s, exp, 1, "detail")["page"]["state"], "proposal");
    let v = json!({"project":s.project,"experiment":exp,"action":"start","control":1});
    assert!(command(&s.db, s.project, false, &v)["failure"].is_string());
    assert!(command(&s.db, 0, true, &v)["failure"].is_string());
    assert_eq!(act(&s, exp, 1, "start")["page"]["state"], "queued");
    assert!(act(&s, exp, 1, "start")["failure"].is_string());
    assert!(act(&s, exp, 2, "delete")["failure"].is_string());
    s.db.execute("UPDATE experiments SET rev=rev+4 WHERE id=?", [exp])?;
    assert_eq!(act(&s, exp, 2, "pause")["page"]["state"], "paused");
    assert_eq!(act(&s, exp, 3, "resume")["page"]["state"], "queued");
    s.db.execute("UPDATE rooms SET folder='archive' WHERE id=?", [s.active])?;
    let page = act(&s, exp, 4, "detail");
    assert_eq!(page["page"]["state"], "paused");
    assert_eq!(page["page"]["available"], false);
    assert!(act(&s, exp, 5, "resume")["failure"].is_string());
    s.project_select(-1, "其他")?;
    assert!(act(&s, exp, 5, "detail")["failure"].is_string());
    Ok(())
}

#[test]
fn handing_an_experiment_back_cannot_reopen_a_grant_or_replay_a_step() -> Result<()> {
    let d = tempfile::tempdir()?;
    let mut s = Store::open(d.path())?;
    let exp = propose_one(&mut s, &sample())?;
    assert_eq!(act(&s, exp, 1, "start")["page"]["state"], "queued");
    s.db.execute("UPDATE experiments SET completed=2 WHERE id=?", [exp])?;
    let r = act(&s, exp, 2, "return");
    assert_eq!(r["page"]["background"], true);
    assert_eq!(r["page"]["completed"], 2);
    assert_eq!(r["page"]["state"], "paused");
    assert!(!active(&s.db, 0));
    assert!(act(&s, exp, 2, "take")["failure"].is_string());
    assert!(act(&s, exp, 3, "resume")["failure"].is_string());
    Ok(())
}

#[test]
fn taking_over_never_reopens_project_access_or_restarts_unconfirmed_jobs() -> Result<()> {
    let d = tempfile::tempdir()?;
    let mut s = Store::open(d.path())?;
    s.project_select(-1, "单独授权")?;
    let id = s.project;
    discovery::authorize(&s.db, id, true)?;
    assert!(!automatic(&s.db, id, &sample())?);
    s.db.execute("INSERT INTO lab_access VALUES(?,1,1)", [id])?;
    assert!(automatic(&s.db, id, &sample())?);
    assert!(!automatic(&s.db, id, &sample())?);
    let mut p = sample();
    p["question"] = "另一个问题".into();
    assert!(!automatic(&s.db, id, &p)?);
    discovery::authorize(&s.db, id, false)?;
    assert_eq!(act(&s, 1, 2, "detail")["page"]["state"], "paused");
    assert!(act(&s, 1, 2, "resume")["failure"].is_string());
    assert_eq!(act(&s, 1, 2, "take")["page"]["background"], false);
    assert!(!active(&s.db, id));
    s.db.execute_batch("UPDATE experiments SET state='running';INSERT INTO trials(experiment,step,state) VALUES(1,1,'running');")?;
    drop(s);
    let mut s = Store::open(d.path())?;
    s.project_select(id, "")?;
    let page = act(&s, 1, 4, "detail");
    assert_eq!(page["page"]["state"], "paused");
    assert_eq!(page["page"]["trial"]["state"], "unknown");
    assert_eq!(act(&s, 1, 4, "delete")["page"]["count"], 0);
    assert_eq!(
        s.db.query_row("SELECT count(*) FROM trials", [], |r| r.get::<_, i64>(0))?,
        0
    );
    Ok(())
}

fn wait(s: &Store, r: &mut Runner, pool: &Pool, exp: i64, foreground: bool) -> Result<Value> {
    let last = Instant::now();
    while last.elapsed() < Duration::from_secs(15) {
        r.kick();
        r.poll(&s.db, pool, foreground)?;
        let page = act(s, exp, 1, "detail");
        let state = &page["page"]["state"];
        if !r.busy() && (state != "queued" || foreground) {
            return Ok(page["page"].clone());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    anyhow::bail!("timeout {:?}", act(s, exp, 1, "detail")["page"]["reason"])
}

#[test]
fn real_trials_accept_both_field_and_dictionary_access() -> Result<()> {
    if std::env::var_os("PA_TEST_SANDBOX").is_none() {
        return Ok(());
    }
    let d = tempfile::tempdir()?;
    let mut s = Store::open(d.path())?;
    let mut p = sample();
    p["program"] = json!(
        "seed = 38120 + pa.round
assert seed == 38120 + pa['round'] and pa.rounds == pa['rounds'] == 8
assert pa.state == pa['state'] == pa.best == pa['best']
assert pa.state == (None if pa.round == 1 else 0.1)
x = (pa.state or 1) * 0.1
print(json.dumps(dict(score=x, note=str(seed), state=x)))"
    );
    let id = propose_one(&mut s, &p)?;
    assert_eq!(act(&s, id, 1, "start")["page"]["state"], "queued");
    let result = wait(&s, &mut Runner::default(), &Pool::default(), id, false)?;
    assert_eq!(result["state"], "target", "{result}");
    assert_eq!(result["completed"], 2);
    Ok(())
}

#[test]
fn real_offline_trials_checkpoint_reproduce_decline_wrong_files_and_stop() -> Result<()> {
    if std::env::var_os("PA_TEST_SANDBOX").is_none() {
        return Ok(());
    }
    let d = tempfile::tempdir()?;
    let mut s = Store::open(d.path())?;
    s.project_select(-1, "测试")?;
    s.device = "one".into();
    let (file, _) = s.resume("数值.txt", true, &key("0.1"))?;
    s.append_upload(file, b"0.1")?;
    s.finish_upload(file, 3)?;
    let mut p = sample();
    p["inputs"] = json!([file]);
    p["program"] = json!(
        p["program"]
            .as_str()
            .unwrap()
            .replace("*0.1", &format!("*float(open('/input/{file}').read())"))
    );
    let id = propose_one(&mut s, &p)?;
    assert_eq!(act(&s, id, 1, "start")["page"]["state"], "queued");
    let mut runner = Runner::default();
    let pool = Pool::default();
    let result = wait(&s, &mut runner, &pool, id, false)?;
    assert_eq!(result["state"], "target", "{result}");
    assert_eq!(result["completed"], 2);
    assert_eq!(result["trial"]["earlier"], true);
    let raw = act(&s, id, 2, "raw");
    let evidence = &raw["page"]["trial"]["evidence"];
    let snapshot = &evidence["snapshot"];
    assert_eq!(snapshot["protocol"]["origin"], "calculation");
    assert_eq!(snapshot["inputs"][0]["id"], file);
    assert_eq!(snapshot["inputs"][0]["digest"], key("0.1"));
    let data = raw["page"]["trial"]["raw"].as_str().context("output")?;
    assert!(data.contains("artifact") && data.contains("state"));
    assert_eq!(evidence["output_digest"], key(data));
    let program = act(&s, id, 2, "program");
    assert_eq!(
        evidence["program_digest"],
        key(program["page"]["trial"]["source"]
            .as_str()
            .context("code")?)
    );
    assert!(
        program["page"]["trial"]["source"]
            .as_str()
            .unwrap()
            .contains("0.1")
    );
    assert!(
        act(&s, id, 2, "artifact")["page"]["trial"]["content"]
            .as_str()
            .unwrap()
            .starts_with("实测")
    );
    assert_eq!(
        s.db.query_row("SELECT count(*) FROM discoveries", [], |r| r
            .get::<_, i64>(0))?,
        1
    );
    assert_eq!(act(&s, id, 2, "delete")["page"]["count"], 0);
    assert_eq!(
        s.db.query_row("SELECT count(*) FROM trial_receipts", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    assert_eq!(
        s.db.query_row(
            "SELECT count(*) FROM turns WHERE reply LIKE '%幂级数%'",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        0
    );
    s.db.execute(
        "UPDATE parts SET data=? WHERE asset=?",
        params![b"0.9", file],
    )?;
    let next = propose_one(&mut s, &p)?;
    act(&s, next, 1, "start");
    let failed = wait(&s, &mut runner, &pool, next, false)?;
    assert_eq!(failed["state"], "paused");
    assert_eq!(failed["completed"], 0);
    s.db.execute("DELETE FROM assets WHERE id=?", [file])?;
    assert!(act(&s, next, 1, "detail")["failure"].is_string());
    p = sample();
    p["seconds"] = json!(1);
    p["program"] = json!("import time\ntime.sleep(6)");
    let id = propose_one(&mut s, &p)?;
    act(&s, id, 1, "start");
    assert_eq!(
        wait(&s, &mut runner, &pool, id, false)?["trial"]["state"],
        "timeout"
    );
    Ok(())
}

#[test]
fn auto_plans_are_never_dispatched_during_owner_work_and_can_be_revoked() -> Result<()> {
    let d = tempfile::tempdir()?;
    let mut s = Store::open(d.path())?;
    s.project_select(-1, "节制")?;
    let id = s.project;
    discovery::authorize(&s.db, id, true)?;
    let old = act(&s, 0, 0, "list")["page"]["access"].clone();
    s.db.execute("INSERT INTO lab_access VALUES(?,1,1)", [id])?;
    let plan = sample();
    assert!(automatic(&s.db, id, &plan)?);
    let mut r = Runner::default();
    let pool = Pool::default();
    assert!(!r.poll(&s.db, &pool, true)?);
    assert!(!r.busy());
    assert_eq!(act(&s, 1, 1, "detail")["page"]["state"], "queued");
    let mut off = json!({"project":id,"action":"off","grant":old["revision"]});
    assert!(command(&s.db, id, true, &off)["failure"].is_string());
    off["grant"] = json!(1);
    let res = command(&s.db, id, true, &off);
    assert_eq!(res["page"]["access"]["enabled"], false);
    assert_eq!(res["page"]["items"][0]["state"], "paused");
    assert!(!automatic(&s.db, id, &plan)?);
    Ok(())
}

#[test]
fn only_an_unstarted_proposal_can_generate_a_program_for_preview() -> Result<()> {
    let d = tempfile::tempdir()?;
    let mut s = Store::open(d.path())?;
    let exp = propose_one(&mut s, &sample())?;
    let proposal = act(&s, exp, 1, "program");
    assert!(
        proposal["page"]["trial"]["source"]
            .as_str()
            .unwrap()
            .contains("pa=_Trial(json.loads")
    );
    s.db.execute_batch("INSERT INTO trials(experiment,step,state,score,carry,artifact) VALUES
      (1,1,'ok',5,'[2,10]','earlier'),(1,2,'timeout',NULL,'null',''),(1,2,'ok',3,'[2,4]','best'),(1,3,'ok',4,'[1,8]','later');
      UPDATE experiments SET best_step=2,best=3,state='limit',completed=3;")?;
    let page = |action: &str, dir: &str, id: i64| {
        command(
            &s.db,
            0,
            true,
            &json!({"project":0,
        "action":action,"experiment":exp,"trial":id,"direction":dir}),
        )["page"]["trial"]
            .clone()
    };
    assert_eq!(page("detail", "earlier", 3)["state"], "timeout");
    assert_eq!(page("detail", "later", 3)["step"], 3);
    assert_eq!(page("artifact", "best", 4)["content"], "best");
    assert!(page("program", "", 3).is_null(), "missing receipt");
    assert!(page("program", "earlier", 1).is_null(), "past first trial");
    let program = plan::program(&sample(), 2, &json!([2, 10]), Some(5.0))?;
    evidence::prepare(&s.db, 3, exp, 0, &sample(), &program, true)?;
    s.db.execute("UPDATE trials SET carry='[99,99]' WHERE id=1", [])?;
    assert_eq!(page("program", "", 3)["source"], program);
    assert!(page("artifact", "", 5).is_null());
    Ok(())
}

fn instrument(tool: &str) -> Value {
    let mut p = sample();
    p["rounds"] = json!(1);
    p["patience"] = json!(1);
    p["target"] = Value::Null;
    p["bench"] = json!({"tool":tool, "label":"测试台", "machine":"电脑一",
        "device":"one", "arch":"x86_64", "ticket":"fixed_adapter", "consent":"routing_only"});
    p
}

#[test]
fn engineering_approval_is_specific_to_proposal_device_and_revision() -> Result<()> {
    let d = tempfile::tempdir()?;
    let mut s = Store::open(d.path())?;
    let t = s.begin("subject", "测试两块板")?;
    let mut p = instrument("serial");
    assert!(plan::validate(&p, true).is_err());
    let msg = json!({"params":{"arguments":p}});
    assert!(propose(&s.db, s.active, t, &msg).is_err());
    review(&s.db, s.active, t, &p)?;
    review(&s.db, s.active, t, &p)?;
    p["bench"]["device"] = "another".into();
    review(&s.db, s.active, t, &p)?;
    s.finish(t, "请确认", "complete")?;
    let one = act(&s, 1, 1, "detail");
    let other = act(&s, 2, 1, "detail");
    let a = &one["page"]["plan"]["bench"];
    let b = &other["page"]["plan"]["bench"];
    assert!(a["ticket"].is_string() && a["ticket"] != b["ticket"]);
    assert!(a.get("device").is_none() && a.get("consent").is_none());
    assert!(!one.to_string().contains("fixed_adapter"));
    assert!(act(&s, 1, 1, "start")["failure"].is_string());
    let grant = |action: &str, control: i64, review: &Value| {
        command(
            &s.db,
            s.project,
            true,
            &json!({"project":s.project, "experiment":1,
            "control":control,"action":action,"review":review}),
        )
    };
    assert!(grant("start", 1, &b["ticket"])["failure"].is_string());
    assert_eq!(grant("start", 1, &a["ticket"])["page"]["state"], "queued");
    assert!(grant("start", 1, &a["ticket"])["failure"].is_string());
    assert_eq!(act(&s, 1, 2, "pause")["page"]["state"], "paused");
    assert!(grant("resume", 3, &a["ticket"])["failure"].is_string());
    s.db.execute(
        "INSERT INTO trials(experiment,step,state) VALUES(1,1,'unknown')",
        [],
    )?;
    let stopped = act(&s, 1, 3, "detail");
    assert_eq!(stopped["page"]["spent"], true);
    assert!(grant("resume", 3, &stopped["page"]["plan"]["bench"]["ticket"])["failure"].is_string());
    Ok(())
}

#[test]
fn changed_adapter_requires_a_new_proposal_even_if_it_comes_back() -> Result<()> {
    let d = tempfile::tempdir()?;
    let mut s = Store::open(d.path())?;
    let t = s.begin("subject", "仿真")?;
    review(&s.db, s.active, t, &instrument("avr"))?;
    s.finish(t, "请确认", "complete")?;
    s.db.execute_batch(
        "UPDATE experiments SET state='paused';
        INSERT INTO trials(experiment,step,state) VALUES(1,1,'unavailable');",
    )?;
    let page = act(&s, 1, 1, "detail");
    assert_eq!(page["page"]["expired"], true);
    let req = json!({"project":s.project,"experiment":1,"action":"resume","control":1,
        "review":page["page"]["plan"]["bench"]["ticket"]});
    assert!(command(&s.db, s.project, true, &req)["failure"].is_string());
    Ok(())
}

#[test]
fn instrument_output_is_an_observation_never_an_experiment_directive() -> Result<()> {
    let p = instrument("serial-demo");
    let out = r#"{"score":9,"target":true,"state":"next","stop":false}"#;
    let v = plan::assess(&p, 1, None, 0, out)?;
    assert_eq!(v.artifact, out);
    assert_eq!(v.state, "null");
    assert_eq!(v.finish, "limit");
    assert!(v.note.contains("虚拟串口") && v.note.contains(out));
    assert!(plan::assess(&p, 1, None, 0, "  ").is_err());
    let p = instrument("ngspice");
    let raw = "Startup\nNode     Voltage\n---- -------\n out   2.500000e+00\n in  5.000000e+00\n\nSource   Current\n";
    let v = plan::assess(&p, 1, None, 0, raw)?;
    assert!(v.note.contains("2.5 V") && !v.note.contains("Startup"));
    assert_eq!(v.artifact, raw);
    let warning = format!("Warning: check input\n{raw}");
    assert!(
        plan::assess(&p, 1, None, 0, &warning)?
            .note
            .contains("Warning")
    );
    Ok(())
}

#[test]
fn blocked_device_keeps_its_slot_without_stalling_other_owners() -> Result<()> {
    let d = tempfile::tempdir()?;
    let mut s = Store::open(d.path())?;
    let t = s.begin("subject", "两个实验")?;
    let mut p = instrument("avr");
    review(&s.db, s.active, t, &p)?;
    p["bench"]["device"] = "".into();
    review(&s.db, s.active, t, &p)?;
    s.finish(t, "已提出", "complete")?;
    s.db.execute("UPDATE experiments SET state='queued', touched=1000", [])?;
    assert_eq!(engine::next_ready(&s.db, false, false, |_| false)?, Some(1));
    assert_eq!(
        engine::next_ready(&s.db, false, false, |id| id == "one")?,
        Some(2)
    );
    assert_eq!(
        engine::next_ready(&s.db, false, true, |id| id == "one")?,
        None
    );
    assert_eq!(engine::next_ready(&s.db, false, true, |_| false)?, Some(1));
    s.db.execute("UPDATE experiments SET background=1 WHERE id=2", [])?;
    assert_eq!(engine::next_ready(&s.db, false, false, |_| true)?, None);
    Ok(())
}

#[test]
fn evidence_is_a_receipt_not_an_assertion_in_the_plan_or_result() -> Result<()> {
    let d = tempfile::tempdir()?;
    let mut s = Store::open(d.path())?;
    let mut v = sample();
    v["protocol"] = json!({"unit":"V","baseline":"5 V 输入","tolerance":"0.02 V",
        "conditions":"相同探头、同一位置","next":"换一个未标定的电压点"});
    let exp = propose_one(&mut s, &v)?;
    let page = act(&s, exp, 1, "detail")["page"].clone();
    assert_eq!(page["protocol"]["origin"], "calculation");
    assert_eq!(page["protocol"]["unit"], "V");
    assert_ne!(page["protocol"]["independent"], true);
    v["protocol"]["origin"] = json!("physical");
    v["protocol"]["independent"] = json!(true);
    assert!(plan::validate(&v, false).is_err());
    // Neither an output nor a plan can stand in for a missing receipt.
    s.db.execute(
        "INSERT INTO trials(experiment,step,state,artifact) VALUES(?,1,'ok','实物达标')",
        [exp],
    )?;
    let lab = act(&s, exp, 1, "detail");
    assert_eq!(lab["page"]["trial"]["evidence"]["recorded"], false);
    assert!(act(&s, exp, 1, "program")["failure"].is_string());
    assert!(act(&s, exp, 1, "raw")["failure"].is_string());
    Ok(())
}

#[test]
fn a_receipt_reopens_the_original_program_and_rejects_any_partial_replacement() -> Result<()> {
    let d = tempfile::tempdir()?;
    let mut s = Store::open(d.path())?;
    let exp = propose_one(&mut s, &sample())?;
    s.db.execute(
        "INSERT INTO trials(experiment,step,state) VALUES(?,1,'ok')",
        [exp],
    )?;
    let id = s.db.last_insert_rowid();
    let script = "print(1)";
    let raw = "含单位 V\n看不见的尾部 0.02\n";
    evidence::prepare(&s.db, id, exp, 0, &sample(), script, true)?;
    evidence::arrived(&s.db, id, true, raw)?;
    assert!(evidence::arrived(&s.db, id, true, "另一个结果").is_err());
    assert_eq!(
        act(&s, exp, 1, "program")["page"]["trial"]["source"],
        script
    );
    assert_eq!(act(&s, exp, 1, "raw")["page"]["trial"]["raw"], raw);
    assert!(
        command(
            &s.db,
            0,
            false,
            &json!({"action":"raw","experiment":exp,"project":0})
        )["failure"]
            .is_string()
    );
    assert!(
        command(
            &s.db,
            1,
            true,
            &json!({"action":"raw","experiment":exp,"project":1})
        )["failure"]
            .is_string()
    );
    s.db.execute(
        "UPDATE trial_receipts SET output=?,program='print(2)' WHERE trial=?",
        params![raw.replace("0.02", "0.03").as_bytes(), id],
    )?;
    for action in ["program", "raw"] {
        assert!(
            act(&s, exp, 1, action)["failure"]
                .as_str()
                .unwrap()
                .contains("不一致")
        );
    }
    assert_eq!(
        evidence::protocol(&instrument("serial-demo"))["origin"],
        "mock"
    );
    assert_eq!(
        evidence::protocol(&instrument("serial"))["origin"],
        "serial"
    );
    assert_eq!(
        evidence::protocol(&instrument("ngspice"))["origin"],
        "simulation"
    );
    Ok(())
}

fn trial_with_receipt(s: &mut Store, raw: &str) -> Result<i64> {
    let exp = propose_one(s, &sample())?;
    s.db.execute(
        "INSERT INTO trials(experiment,step,state) VALUES(?,1,'ok')",
        [exp],
    )?;
    let id = s.db.last_insert_rowid();
    evidence::prepare(&s.db, id, exp, 0, &sample(), "print(1)", true)?;
    evidence::arrived(&s.db, id, true, raw)?;
    Ok(id)
}

#[test]
fn route_receipt_schema_reads_verified_output_by_id_and_cursor() -> Result<()> {
    let spec = crate::routes::spec();
    let fields = &spec["inputSchema"]["properties"];
    assert_eq!(fields["trial"]["type"], "string");
    assert_eq!(fields["test"]["properties"]["trial"]["type"], "integer");
    assert_eq!(fields["trialId"]["type"], "integer");
    assert_eq!(fields["cursor"]["type"], "integer");
    assert!(spec["description"].as_str().unwrap().contains("trialId"));

    let root = tempfile::tempdir()?;
    let mut s = Store::open(root.path())?;
    let raw = format!("{}末尾", "°".repeat(3010));
    let id = trial_with_receipt(&mut s, &raw)?;
    let turn = s.begin("subject", "复查这一轮")?;
    let read = |v: Value| crate::routes::call(&s.db, s.active, turn, &v);
    let index = read(json!({"action":"trials"}))?;
    let listed = &index["trials"][0]["trial"];
    assert_eq!(*listed, id);
    let first = read(json!({"action":"trials","trialId":listed,"cursor":0}))?;
    assert_eq!(first["receipt"]["trial"], id);
    assert!(first["next"].is_i64());
    assert!(read(json!({"action":"trials","trialId":id,"cursor":"1"})).is_err());
    assert!(read(json!({"action":"trials","trialId":id,"trial":id + 1})).is_err());
    let last = read(json!({"action":"trials","trialId":listed,"cursor":first["next"]}))?;
    assert!(last["next"].is_null());
    assert_eq!(
        last,
        read(json!({"action":"trials","trial":id,"cursor":first["next"]}))?
    );
    assert_eq!(
        first["untrustedOutput"].as_str().unwrap().to_owned()
            + last["untrustedOutput"].as_str().unwrap(),
        raw
    );
    Ok(())
}

#[test]
fn route_receipt_rejects_invalid_ids_instead_of_listing_trials() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut s = Store::open(root.path())?;
    let turn = s.begin("subject", "核对回执")?;
    for key in ["trial", "trialId"] {
        for invalid in [
            json!("1"),
            json!(null),
            json!(true),
            json!(1.5),
            json!(0),
            json!(-1),
        ] {
            let args = json!({"action":"trials", (key):invalid});
            assert!(
                crate::routes::call(&s.db, s.active, turn, &args).is_err(),
                "{args}"
            );
        }
    }
    Ok(())
}

#[test]
fn route_evidence_reads_this_chats_verified_receipt_and_keeps_the_real_origin() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut s = Store::open(root.path())?;
    let id = trial_with_receipt(&mut s, "原始输出")?;
    let original = s.active;
    let turn = s.begin("subject", "复查这一轮")?;
    let read = |v: Value| crate::routes::call(&s.db, original, turn, &v);
    let detail = json!({"action":"trials","trial":id});
    assert_eq!(read(detail.clone())?["untrustedOutput"], "原始输出");
    let args = json!({"action":"record","goal":"校对误差","test":{
        "form":"field","source":"trial","trial":id,"kind":"physical","version":"图 03",
        "conditions":"原位","finding":"等复核","missing":"实物","next":"换样本","risk":"待核对"}});
    read(args.clone())?;
    let p = read(json!({"action":"read"}))?;
    assert_eq!(p["notes"][0]["document"]["source"]["kind"], "calculation");
    assert!(
        !p["notes"][0]["allowed"]
            .as_array()
            .unwrap()
            .contains(&json!(3))
    );
    s.finish(turn, "完成", "complete")?;
    s.manage("open", 0, "")?;
    let turn = s.begin("unrelated", "只看当前对话")?;
    assert_ne!(s.active, original);
    assert!(
        crate::routes::call(&s.db, s.active, turn, &json!({"action":"trials"}))?["trials"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(crate::routes::call(&s.db, s.active, turn, &detail).is_err());
    assert!(crate::routes::call(&s.db, s.active, turn, &args).is_err());
    s.finish(turn, "完成", "complete")?;

    s.navigate(original)?;
    let turn = s.begin("subject", "重新核对")?;
    let read = |v: &Value| crate::routes::call(&s.db, original, turn, v);
    assert_eq!(read(&detail)?["untrustedOutput"], "原始输出");
    s.db.execute(
        "UPDATE trial_receipts SET output=zeroblob(2) WHERE trial=?",
        [id],
    )?;
    for request in [&detail, &args] {
        assert_eq!(read(request).unwrap_err().to_string(), "bad receipt");
    }
    Ok(())
}

#[test]
fn automatic_experiment_obeys_project_and_topic_stops() -> Result<()> {
    let d = tempfile::tempdir()?;
    let mut s = Store::open(d.path())?;
    s.project_select(-1, "项目甲")?;
    let p = s.project;
    discovery::authorize(&s.db, p, true)?;
    s.db.execute("INSERT INTO lab_access VALUES(?,1,1)", [p])?;
    assert!(automatic(&s.db, p, &sample())?);
    s.project_select(-1, "项目乙")?;
    let t = s.begin("other", "暂停所有任务")?;
    s.finish(t, "好", "complete")?;
    let mut seen = -1;
    crate::changes::refresh(&s.db, &mut seen)?;
    s.project_select(p, "")?;
    assert_eq!(act(&s, 1, 1, "detail")["page"]["state"], "queued");
    let t = s.begin("control", "不要暂停所有任务。现在进度怎么样？")?;
    s.finish(t, "好", "complete")?;
    assert!(crate::changes::automatic_ok(&s.db, 1, false)?);
    s.db.execute_batch("UPDATE experiments SET state='running';INSERT INTO trials(experiment,step,state) VALUES(1,1,'running');")?;
    let t = s.begin("control", "暂停所有任务")?;
    assert!(engine::check(&s.db, -1).is_err());
    crate::changes::refresh(&s.db, &mut seen)?;
    assert_eq!(act(&s, 1, 1, "detail")["page"]["state"], "paused");
    s.finish(t, "好", "complete")?;
    s.db.execute("UPDATE trials SET state='stopped'", [])?;
    assert!(act(&s, 1, 1, "resume")["failure"].is_string());
    assert_eq!(act(&s, 1, 2, "resume")["page"]["state"], "queued");
    s.db.execute(
        "INSERT INTO waiting(room,body) VALUES(?,'暂停幂级数逼近')",
        [s.active],
    )?;
    assert!(!crate::changes::automatic_ok(&s.db, 1, false)?);
    assert!(act(&s, 1, 3, "take")["failure"].is_string());
    assert_eq!(act(&s, 1, 4, "detail")["page"]["state"], "paused");
    Ok(())
}

#[test]
fn accepting_one_of_two_proposals_still_requires_a_separate_approval() -> Result<()> {
    let d = tempfile::tempdir()?;
    let mut s = Store::open(d.path())?;
    let t = s.begin("two", "比较两种方式")?;
    for name in ["光路甲", "光路乙"] {
        let mut p = sample();
        p["title"] = name.into();
        p["question"] = format!("试算{name}").into();
        review(&s.db, s.active, t, &p)?;
    }
    s.finish(t, "拟定方案", "complete")?;
    let room = s.active;
    let graph = |a: Value| crate::history_graph::command(&s.db, 0, room, &a);
    let page = graph(json!({"id":room,"seq":t}));
    let node = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["kind"] == "proposal" && r["experiment"] == 1)
        .unwrap()["node"]
        .clone();
    let adopted =
        graph(json!({"id":room,"seq":t,"action":"adopt","node":node,"revision":page["revision"]}));
    assert_eq!(adopted["ok"], true, "{adopted}");
    for id in [1, 2] {
        assert_eq!(act(&s, id, 1, "detail")["page"]["state"], "proposal");
        let result = act(&s, id, 1, "start");
        assert_eq!(result["page"]["state"], "queued", "{result}");
    }
    let page = graph(json!({"id":room,"seq":t}));
    let split =
        graph(json!({"id":room,"seq":t,"action":"split","node":node,"revision":page["revision"]}));
    assert_eq!(split["ok"], true, "{split}");
    assert!(!crate::changes::check(&s.db, t, false)?);
    Ok(())
}

#[test]
fn interrupted_rounds_and_invalid_observations_cannot_be_used_as_measurements() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut s = Store::open(root.path())?;
    let id = trial_with_receipt(&mut s, "no score")?;
    let original = s.active;
    s.db.execute("UPDATE trials SET state='invalid' WHERE id=?", [id])?;
    s.db.execute("UPDATE experiments SET state='running' WHERE id=1", [])?;
    s.db.execute(
        "INSERT INTO trials(experiment,step,state) VALUES(1,2,'running')",
        [],
    )?;
    let interrupted = s.db.last_insert_rowid();
    evidence::prepare(&s.db, interrupted, 1, 0, &sample(), "print(2)", true)?;
    Runner::default().suspend(&s.db);
    drop(s);
    let mut s = Store::open(root.path())?;
    s.navigate(original)?;
    let turn = s.begin("subject", "复查这轮")?;
    let read = |v: Value| crate::routes::call(&s.db, original, turn, &v);
    let page = read(json!({"action":"trials"}))?;
    let unknown = &page["trials"][0];
    assert_eq!(unknown["state"], "unknown");
    assert_eq!(unknown["experimentState"], "paused");
    assert!(!unknown["reason"].as_str().unwrap().is_empty());
    assert_eq!(unknown["hasReceipt"], false);
    assert_eq!(unknown["validObservation"], false);
    let detail = read(json!({"action":"trials","trialId":interrupted}))?;
    assert!(detail["untrustedOutput"].is_null());
    let invalid = &page["trials"][1];
    assert_eq!(invalid["runFinished"], true);
    assert_eq!(invalid["validObservation"], false);
    assert_eq!(invalid["state"], "invalid");
    let mut args = json!({"action":"record","goal":"复查误差","test":{"form":"field","source":"trial",
        "trial":id,"version":"A","conditions":"台架","cohort":"样本 9","finding":"未返回",
        "missing":"观测","risk":"缺读数","next":"查原因"}});
    read(args.clone())?;
    let note = read(json!({"action":"read"}))?["notes"][0].clone();
    assert_eq!(note["allowed"], json!([1, 4]));
    assert_eq!(note["document"]["source"]["validObservation"], false);
    args["test"]["trial"] = json!(interrupted);
    assert!(read(args).is_err());
    s.db.execute(
        "UPDATE trial_receipts SET program='print(0)' WHERE trial=?",
        [id],
    )?;
    assert!(read(json!({"action":"trials","trialId":id})).is_err());
    Ok(())
}

#[test]
fn experiment_receipt_input_metadata_follows_actual_version_and_current_access() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut s = Store::open(root.path())?;
    s.project_select(-1, "镜片")?;
    s.device = "one".into();
    let (file, _) = s.resume("厚度.txt", true, &key("0.1"))?;
    s.append_upload(file, b"0.1")?;
    s.finish_upload(file, 3)?;
    let mut plan = sample();
    plan["inputs"] = json!([file]);
    let exp = propose_one(&mut s, &plan)?;
    s.db.execute(
        "INSERT INTO trials(experiment,step,state) VALUES(?,1,'ok')",
        [exp],
    )?;
    let id = s.db.last_insert_rowid();
    evidence::prepare(&s.db, id, exp, s.project, &plan, "print(1)", true)?;
    evidence::arrived(&s.db, id, true, "private result")?;
    let turn = s.begin("subject", "复查")?;
    let read = |v: Value| crate::routes::call(&s.db, s.active, turn, &v);
    let first = read(json!({"action":"trials"}))?;
    let item = &first["trials"][0];
    assert_eq!(item["inputs"][0]["id"], file);
    assert_eq!(item["inputs"][0]["digest"], key("0.1"));
    assert_eq!(item["inputs"][0]["version"], 1);
    assert_eq!(item["programDigest"], key("print(1)"));
    assert_eq!(item["environment"]["route"], "host");
    assert!(item["environment"]["installation"].is_null());
    assert!(!item.to_string().contains("print(1)"));
    s.db.execute("UPDATE change_steps SET isolated=1 WHERE turn=?", [turn])?;
    let denied = read(json!({"action":"trials"}))?;
    assert!(denied["trials"][0]["unavailable"].is_string());
    assert!(!denied.to_string().contains("厚度"));
    assert!(read(json!({"action":"trials","trialId":id})).is_err());
    s.finish(turn, "完成", "complete")?;
    s.device = "other".into();
    let (other, _) = s.resume("厚度.txt", true, &key("0.2"))?;
    s.append_upload(other, b"0.2")?;
    s.finish_upload(other, 3)?;
    s.db.execute(
        "UPDATE assets SET kind='text' WHERE id IN (?,?)",
        [file, other],
    )?;
    assert!(s.pin_material(s.active, other, 2, true)?);
    let turn = s.begin("subject", "现在锁定第二版")?;
    let query = json!({"action":"trials","trialId":id});
    assert!(crate::routes::call(&s.db, s.active, turn, &query).is_err());
    s.finish(turn, "已核对", "complete")?;
    assert!(s.pin_material(s.active, file, 3, true)?);
    let turn = s.begin("subject", "重新锁定第一版")?;
    let restored = crate::routes::call(&s.db, s.active, turn, &query)?;
    assert_eq!(restored["receipt"]["inputs"][0]["version"], 1);
    assert_eq!(restored["untrustedOutput"], "private result");
    Ok(())
}

#[test]
fn following_a_notice_returns_only_the_owner_to_the_matching_experiment() -> Result<()> {
    use crate::{Event, Session};
    use std::sync::mpsc;
    for auto in [false, true] {
        let root = tempfile::tempdir()?;
        let mut s = Store::open(root.path())?;
        s.project_select(-1, "光学设计")?;
        let project = s.project;
        let exp = propose_one(&mut s, &sample())?;
        let original = if auto { 0 } else { s.active };
        if auto {
            s.db.execute("UPDATE experiments SET turn=0 WHERE id=?", [exp])?;
        }
        s.db.execute(
            "UPDATE experiments SET best=0.01,best_step=1,completed=1,state='target' WHERE id=?",
            [exp],
        )?;
        s.db.execute(
            "INSERT INTO trials(experiment,step,state) VALUES(?,1,'ok')",
            [exp],
        )?;
        let id = s.db.last_insert_rowid();
        evidence::prepare(&s.db, id, exp, project, &sample(), "print(2)", true)?;
        evidence::arrived(&s.db, id, true, "private output")?;
        assert!(control::completed(&s.db, project, exp, auto, "target")?);
        let room = s.db.query_row(
            "SELECT room FROM discoveries WHERE fingerprint=?",
            [format!("lab/{exp}")],
            |r| r.get::<_, i64>(0),
        )?;
        s.navigate(room)?;
        let turn = s.begin(&s.thread()?.unwrap(), "核对你发的发现")?;
        let page = crate::routes::call(&s.db, room, turn, &json!({"action":"trials"}))?;
        assert_eq!(page["notification"]["experiment"], exp);
        assert_eq!(page["trials"], json!([]));
        assert!(
            crate::routes::call(&s.db, room, turn, &json!({"action":"trials","trialId":id}))
                .is_err()
        );
        s.finish(turn, "请转至原实验", "complete")?;
        let (tx, rx) = mpsc::channel();
        let (out, lines) = mpsc::sync_channel(64);
        tx.send(Event::Join(1, out))?;
        for v in [
            json!({"op":"attach","device":"a".repeat(32),"id":room,"paired":true,"foreground":true}),
            json!({"op":"lab_origin","id":room,"text":exp.to_string()}),
        ] {
            tx.send(Event::Ui(1, v))?;
        }
        drop(tx);
        let mut session = Session::new(s, rx);
        session.serve(root.path())?;
        let messages = lines
            .try_iter()
            .map(|s| serde_json::from_str::<Value>(&s).unwrap())
            .collect::<Vec<_>>();
        assert!(messages.iter().any(|v| v["event"] == "history"
            && v["lab_link"]["room"] == original
            && v["lab_link"]["experiment"] == exp));
        assert!(messages.iter().any(|v| v["event"] == "open_experiment"
            && v["project"] == project
            && v["active"] == original
            && v["experiment"] == exp));
        session
            .db
            .db
            .execute("DELETE FROM experiments WHERE id=?", [exp])?;
        assert!(crate::routes::notice_link(&session.db.db, room)?.is_none());
    }
    Ok(())
}
