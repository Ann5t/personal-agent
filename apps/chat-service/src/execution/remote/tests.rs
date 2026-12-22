use super::*;
use crate::{
    Store,
    execution::{Pool, receipt, summary},
};

fn computer() -> Target {
    Target::Pinned {
        device: "desk".into(),
        label: "实验电脑".into(),
        arch: "x86_64".into(),
        stamp: String::new(),
    }
}
fn hello(label: &str, arch: &str, version: &str) -> Value {
    json!({"role":"linux-python-v1","protocol":permit::PROTOCOL,
        "arch":arch,"version":version,"python":"3.12.2","sandbox":true,
        "label":label,"capacity":{"cpus":8,"memory_mib":3072,"space_mib":4096,"load":12}})
}
fn register(db: &Connection, id: &str, label: &str, arch: &str, version: &str) -> Result<bool> {
    Ok(super::register(db, id, &hello(label, arch, version))?.is_some())
}
fn stamp(db: &Connection, id: &str) -> Result<String> {
    Ok(db.query_row(
        "SELECT stamp FROM executor_bindings WHERE device=?",
        [id],
        |r| r.get(0),
    )?)
}
fn request(tag: &str, program: &str, inputs: Vec<i64>) -> Value {
    json!({"id":tag,"params":{"callId":tag,"arguments":{"run":0,"part":1,"program":program,"inputs":inputs,"filename":"合计.csv"}}})
}
async fn finish(db: &Connection, pool: &mut Pool) -> Result<Value> {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if let Some((_, answer)) = pool.drain(db)?.into_iter().next() {
                return Ok(answer);
            }
            tokio::time::sleep(Duration::from_millis(8)).await;
        }
    })
    .await?
}
#[test]
fn registration_preserves_names_and_does_not_override_identity_or_revocation() -> Result<()> {
    let d = tempfile::tempdir()?;
    let store = Store::open(d.path())?;
    let db = &store.db;
    let hub = Registry::default();
    db.execute("INSERT INTO devices VALUES('phone','mobile',0,0)", [])?;
    assert!(!register(db, "phone", "手机", "aarch64", "1")?);
    assert!(register(db, "desk", "我的电脑", "x86_64", "1")?);
    assert!(register(db, "desk", "新标签", "x86_64", "2")?);
    assert!(!register(db, "desk", "新标签", "aarch64", "3")?);
    let all = hub.targets(db)?;
    assert_eq!(all.len(), 1);
    assert_eq!(all[0]["name"], "我的电脑");
    assert_eq!(all[0]["version"], "2");
    assert_eq!(all[0]["arch"], "x86_64");
    assert!(hub.select(db, "desk", false).is_err());
    db.execute("UPDATE devices SET revoked=1 WHERE id='desk'", [])?;
    assert!(!register(db, "desk", "之前的名字", "x86_64", "3")?);
    assert_eq!(hub.targets(db)?[0]["disabled"], true);
    Ok(())
}

#[tokio::test]
async fn a_legacy_handshake_cannot_register_a_ready_worker() -> Result<()> {
    let d = tempfile::tempdir()?;
    let store = Store::open(d.path())?;
    let hub = Registry::default();
    let mut missing = hello("旧电脑", "x86_64", env!("CARGO_PKG_VERSION"));
    missing.as_object_mut().unwrap().remove("protocol");
    for payload in [missing, hello("旧电脑", "x86_64", "another-release")] {
        let (server, mut client) = tokio::io::duplex(4096);
        send(&mut client, payload).await?;
        hub.serve(d.path(), "desk".into(), server).await?;
        assert_eq!(read(&mut client).await?["reason"], "upgrade");
        assert!(hub.targets(&store.db)?.is_empty());
    }
    Ok(())
}

#[test]
fn stale_settings_cannot_grant_automatic_work_to_a_changed_executor() -> Result<()> {
    use crate::{Event, Session};
    use std::sync::mpsc;

    let dir = tempfile::tempdir()?;
    let (tx, rx) = mpsc::channel();
    let mut s = Session::new(Store::open(dir.path())?, rx);
    let mut greeting = hello("实验电脑", "x86_64", "1");
    let original = super::register(&s.db.db, "desk", &greeting)?.unwrap();
    let (out, lines) = mpsc::sync_channel(80);
    tx.send(Event::Join(1, out))?;
    tx.send(Event::Ui(
        1,
        json!({"op":"attach","device":"1".repeat(32),"paired":true,"platform":"android"}),
    ))?;
    tx.send(Event::Ui(1, json!({"op":"peers","action":"watch"})))?;
    drop(tx);
    s.serve(dir.path())?;
    s.select(1);
    let listed = s.peer_list(1)?;
    let desk = &listed["items"][1];
    assert_eq!(desk["id"], "desk");
    assert_eq!(desk["stamp"], original);
    assert!(!desk["automatic"].is_boolean());
    greeting["python"] = json!("3.12.3");
    let current = super::register(&s.db.db, "desk", &greeting)?.unwrap();
    assert_ne!(current, original);
    let mut allow = json!({"op":"peers","action":"allow_auto","peer":"desk","stamp":desk["stamp"]});
    s.peer_change(&allow)?;
    assert!(
        Target::automatic(&s.db.db)?.is_none(),
        "旧设置页批准了新环境"
    );
    let replies = lines
        .try_iter()
        .map(|line| serde_json::from_str::<Value>(&line))
        .collect::<serde_json::Result<Vec<_>>>()?;
    let refreshed = &replies[replies.len() - 2];
    assert_eq!(refreshed["event"], "peers");
    assert_eq!(refreshed["items"][1]["stamp"], current);
    assert_eq!(replies.last().unwrap()["reason"], "executor_changed");

    let legacy = json!({"op":"peers","action":"allow_auto","peer":"desk"});
    s.peer_change(&legacy)?;
    assert!(Target::automatic(&s.db.db)?.is_none());
    allow["stamp"] = refreshed["items"][1]["stamp"].clone();
    s.peer_change(&allow)?;
    assert!(Target::automatic(&s.db.db)?.is_some());
    assert_eq!(s.peer_list(1)?["items"][1]["automatic"], true);
    s.peer_change(&legacy)?;
    assert!(Target::automatic(&s.db.db)?.is_some());
    s.peer_change(&json!({"op":"peers","action":"stop_auto","peer":"desk"}))?;
    assert!(Target::automatic(&s.db.db)?.is_none());

    greeting["capacity"]["tools"] =
        json!({"ngspice":{"label":"ngspice 43","ticket":"a".repeat(32)}});
    let changed = super::register(&s.db.db, "desk", &greeting)?.unwrap();
    assert_ne!(changed, current);
    s.peer_change(&allow)?;
    assert!(Target::automatic(&s.db.db)?.is_none());
    Ok(())
}

#[test]
fn a_pinned_queue_survives_reconnect_but_never_an_upgrade_or_regrant() -> Result<()> {
    use crate::execution::Destination;
    let d = tempfile::tempdir()?;
    let s = Store::open(d.path())?;
    let hub = Registry::default();
    let mut greeting = hello("实验电脑", "x86_64", "1");
    greeting["capacity"]["tools"] =
        json!({"ngspice":{"label":"ngspice 42","ticket":"a".repeat(32)}});
    let _first = attach_worker(&hub, &s.db, "one", &greeting)?;
    let card = hub.targets(&s.db)?.remove(0);
    assert_eq!(card["sandbox"], true);
    assert_eq!(card["python"], "3.12.2");
    assert_eq!(card["slots"], 1);
    assert!(card["last_seen"].as_i64().unwrap() > 0);
    let selection = card["selection"].as_str().unwrap();
    assert!(hub.select(&s.db, "one", false).is_err());
    let target = hub.select(&s.db, selection, false)?;
    assert!(routing::allow_automatic(
        &s.db,
        "one",
        &stamp(&s.db, "one")?
    )?);
    let automatic = Target::automatic(&s.db)?.unwrap();
    s.db.execute("INSERT INTO waiting(room,body) VALUES(1,'计算')", [])?;
    let message = s.db.last_insert_rowid();
    target.queue(&s.db, message)?;
    hub.remove("one");
    drop(s);
    let mut s = Store::open(d.path())?;
    greeting["capacity"]["tools"]["ngspice"]["ticket"] = json!("b".repeat(32));
    let _reconnect = attach_worker(&hub, &s.db, "one", &greeting)?;
    assert!(hub.select(&s.db, selection, false).is_ok());
    assert_eq!(hub.targets(&s.db)?[0]["automatic"], true);
    let queued = Target::queued(&s.db, message)?.unwrap();
    let t = s.begin_queued("t", "计算", Some(message), Some(&queued))?;
    let db = &s.db;
    let saved = Target::for_turn(db, t)?.unwrap();
    let run = |key: &str| -> Result<i64> {
        db.execute(
            "INSERT INTO calculations(turn,request,program,file_name,state)
                    VALUES(?,?,'print(1)','','running')",
            params![t, key],
        )?;
        Ok(db.last_insert_rowid())
    };
    let first = run("first")?;
    let seat = hub.schedule(db, first, Some(&saved), 0, false)?;
    assert!(matches!(seat, Destination::Selected(_)));
    let live = || {
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM active_remote_runs WHERE run=?)",
            [first],
            |r| r.get::<_, bool>(0),
        )
    };
    assert!(live()?);
    drop(seat);
    hub.remove("one");
    greeting["version"] = json!("2");
    let mut upgraded = attach_worker(&hub, db, "one", &greeting)?;
    let mut other = attach_worker(&hub, db, "two", &greeting)?;
    assert!(!live()?);
    assert!(hub.select(db, selection, false).is_err());
    assert!(matches!(
        hub.schedule(db, run("new")?, Some(&saved), 0, false)?,
        Destination::Unavailable
    ));
    assert!(hub.choose_tool(db, Some(&saved), "ngspice")?.is_none());
    assert!(Target::automatic(db)?.is_none());
    let Target::Auto(tickets) = automatic else {
        panic!()
    };
    let second = stamp(db, "one")?;
    assert!(routing::allow_automatic(db, "one", &second)?);
    assert!(hub.candidates(db, &tickets, 0)?.is_empty());
    greeting["python"] = json!("3.12.3");
    let third = super::register(db, "one", &greeting)?.unwrap();
    assert_ne!(second, third);
    greeting["capacity"]["tools"]["ngspice"]["label"] = json!("ngspice 43");
    let fourth = super::register(db, "one", &greeting)?.unwrap();
    assert_ne!(third, fourth);
    db.execute("UPDATE devices SET revoked=1 WHERE id='one'", [])?;
    db.execute("UPDATE devices SET revoked=0 WHERE id='one'", [])?;
    let fifth = super::register(db, "one", &greeting)?.unwrap();
    assert_ne!(fourth, fifth);
    assert!(!live()?);
    assert!(upgraded.try_recv().is_err() && other.try_recv().is_err());
    Ok(())
}

#[tokio::test]
async fn queued_selection_is_frozen_and_offline_does_not_use_local_python() -> Result<()> {
    let d = tempfile::tempdir()?;
    let mut s = Store::open(d.path())?;
    let prev = s.begin("t", "开始")?;
    s.finish(prev, "好", "complete")?;
    let room = s.active;
    let target = computer();
    register(&s.db, "desk", "实验电脑", "x86_64", "1")?;
    s.db.execute("INSERT INTO waiting(room,body) VALUES(?,'算一下')", [room])?;
    let message = s.db.last_insert_rowid();
    target.queue(&s.db, message)?;
    s.db.execute("UPDATE enrolled SET label='后来改名' WHERE id='desk'", [])?;
    let old = Target::queued(&s.db, message)?.unwrap();
    let seq = s.begin_queued("t", "算一下", Some(message), Some(&old))?;
    assert!(Target::queued(&s.db, message)?.is_none());
    assert_eq!(
        Target::for_turn(&s.db, seq)?.unwrap().caption(),
        "实验电脑 · Linux x86_64"
    );
    let mut p = Pool::default();
    let msg = request("offline", "print('must not run')", vec![]);
    assert!(p.submit(&s.db, room, seq, &msg)?.is_none());
    assert_eq!(finish(&s.db, &mut p).await?["result"]["success"], false);
    let status = receipt(&s.db, room, seq, 1)?;
    let caption = status["text"].as_str().unwrap();
    assert!(caption.contains("实验电脑") && caption.contains("未改派"));
    assert!(status["output"].as_str().unwrap_or("").is_empty());
    s.db.execute("DELETE FROM turns WHERE seq=?", [seq])?;
    assert!(Target::for_turn(&s.db, seq)?.is_none());
    Ok(())
}

#[test]
fn interrupted_after_permission_is_not_reported_as_never_started() -> Result<()> {
    let d = tempfile::tempdir()?;
    let mut s = Store::open(d.path())?;
    let seq = s.begin_queued("t", "计算", None, Some(&computer()))?;
    let room = s.active;
    s.db.execute("INSERT INTO calculations(turn,request,program,file_name,state) VALUES(?,'test','print(1)','','running')",[seq])?;
    let run = s.db.last_insert_rowid();
    s.db.execute("INSERT INTO dispatched VALUES(?)", [run])?;
    s.db.execute(
        "INSERT INTO calculation_output VALUES(?,1,'partial')",
        [run],
    )?;
    drop(s);
    let s = Store::open(d.path())?;
    let mut row = json!({});
    summary(&s.db, seq, &mut row)?;
    assert_eq!(row["unconfirmed"], true);
    let item = receipt(&s.db, room, seq, 1)?;
    assert!(item["text"].as_str().unwrap().contains("未重试"));
    assert_ne!(item["output"], "partial");
    Ok(())
}

// Drive both sides with the real framing and the normal compute pool, keeping
// the connection in memory. A wrong receipt must also fail outside Linux CI.
#[derive(PartialEq, Eq)]
enum Outcome {
    Complete,
    Stale,
    Corrected,
    Revoked,
    Disconnected,
}

// A correctly addressed receipt can still have the wrong assumptions.
#[tokio::test]
async fn a_correction_after_dispatch_does_not_publish_or_restart_a_late_output() -> Result<()> {
    exchange(Outcome::Corrected, false).await
}

#[tokio::test]
async fn lost_or_revoked_receipts_never_restart_the_same_work() -> Result<()> {
    exchange(Outcome::Disconnected, false).await?;
    exchange(Outcome::Revoked, true).await
}

async fn exchange(outcome: Outcome, automatic: bool) -> Result<()> {
    let mismatch = outcome != Outcome::Complete;
    let d = tempfile::tempdir()?;
    let mut s = Store::open(d.path())?;
    s.project_select(-1, "里程")?;
    let data = s.upload("里程.csv", true)?;
    let contents = "12\n13\n".as_bytes();
    s.append(data, contents)?;
    s.finish_upload(data, contents.len() as i64)?;
    let mut pool = Pool::default();
    let hub = pool.workers.clone();
    let (server, mut client) = tokio::io::duplex(4096);
    let serve = hub.serve(d.path(), "desk".into(), server);
    let drive = async {
        let mut greeting = hello("写字台", std::env::consts::ARCH, env!("CARGO_PKG_VERSION"));
        let runtime = if mismatch {
            None
        } else {
            let probe = executor::Runtime::probe()?;
            greeting["python"] = json!(probe.python);
            Some(probe)
        };
        send(&mut client, greeting).await?;
        let ready = read(&mut client).await?;
        ensure!(ready["event"] == "ready", "ready");
        let identity = &ready["identity"];
        let card = hub.targets(&s.db)?.remove(0);
        let selection = card["selection"].as_str().unwrap();
        let selected = hub.select(&s.db, selection, false)?;
        let target = if automatic {
            assert!(routing::allow_automatic(
                &s.db,
                "desk",
                &stamp(&s.db, "desk")?
            )?);
            Target::automatic(&s.db)?.unwrap()
        } else {
            selected.clone()
        };
        let seq = s.begin_queued("t", "算里程", None, Some(&target))?;
        let program = format!("print(sum(map(int,open('/input/{data}'))))");
        let msg = request("calc", &program, vec![data]);
        assert!(pool.submit(&s.db, s.active, seq, &msg)?.is_none());
        assert!(pool.submit(&s.db, s.active, seq, &msg)?.is_none());
        assert!(hub.reserve("desk", &stamp(&s.db, "desk")?).is_none());
        assert!(hub.select(&s.db, selection, false).is_err());
        assert!(hub.select(&s.db, selection, true).is_ok());
        assert_eq!(hub.targets(&s.db)?[0]["active_turn"], seq);
        let worker = async {
            if let Some(runtime) = &runtime {
                return executor::listen(&mut client, identity, runtime).await;
            }
            let offer = read(&mut client).await?;
            let nonce = offer["nonce"].clone();
            permit::check_offer(&offer, identity)?;
            send(&mut client, json!({"accepted":nonce,"identity":identity})).await?;
            let mut f = tempfile::tempfile()?;
            let mut contents = permit::Contents::new(receive(&mut client, &mut f).await?);
            assert_eq!(read(&mut client).await?["input"], data);
            contents.input(data, receive(&mut client, &mut f).await?);
            assert_eq!(read(&mut client).await?["event"], "end");
            let contents = contents.finish();
            let prepared = permit::prepared(&offer, &contents);
            send(&mut client, prepared.clone()).await?;
            let release = read(&mut client).await?;
            assert_eq!(release, permit::release(&offer, &prepared, &contents)?);
            let mut output = json!({"event":"output","ok":true,"nonce":nonce,
                "device":identity["device"],"permit":release["permit"]});
            if outcome == Outcome::Disconnected {
                use tokio::io::AsyncWriteExt;
                client.shutdown().await?;
                return std::future::pending::<Result<()>>().await;
            }
            if matches!(outcome, Outcome::Corrected | Outcome::Revoked) {
                if outcome == Outcome::Revoked {
                    s.db.execute("UPDATE devices SET revoked=1 WHERE id='desk'", [])?;
                } else {
                    s.db.execute("INSERT INTO rooms(id,remote,title,project,reader) VALUES(88,'other','新条件',?,1)",[s.project])?;
                    s.db.execute("INSERT INTO turns(seq,room,prompt,state) VALUES(88,88,'里程计算先停','running')",[])?;
                }
                send(&mut client, output).await?;
                send_blob(&mut client, &b"25"[..], 2).await?;
                return std::future::pending::<Result<()>>().await;
            }
            if automatic {
                output["device"] = json!("someone-else");
            } else {
                output["nonce"] = json!("stale");
            }
            send(&mut client, output).await?;
            std::future::pending::<Result<()>>().await
        };
        let answer = tokio::select! {
            response=finish(&s.db,&mut pool)=>response?,
            r=worker=>anyhow::bail!("unexpected worker end {r:?}")
        };
        assert_eq!(answer["result"]["success"], !mismatch);
        assert_eq!(
            s.db.query_row("SELECT count(*) FROM dispatched", [], |r| r
                .get::<_, i64>(0))?,
            1
        );
        let mut row = json!({});
        summary(&s.db, seq, &mut row)?;
        assert_eq!(row["executor"], selected.caption());
        if mismatch {
            assert_eq!(row["unconfirmed"], true);
            let again = pool.submit(
                &s.db,
                s.active,
                seq,
                &request("retry", &program, vec![data]),
            );
            if outcome == Outcome::Corrected {
                assert_eq!(again?.unwrap()["result"]["success"], false);
                assert!(!crate::changes::allowed(&s.db, seq, false)?);
                assert_eq!(
                    s.db.query_row(
                        "SELECT count(*) FROM calculations WHERE asset IS NOT NULL",
                        [],
                        |r| r.get::<_, i64>(0)
                    )?,
                    0
                );
            } else {
                assert!(again.is_err());
            }
        } else {
            assert_eq!(row["computed"], 1);
            let hash=s.db.query_row("SELECT digest FROM uploads WHERE asset=(SELECT asset FROM calculations WHERE turn=?)",[seq],|r|r.get::<_,String>(0))?;
            assert_eq!(
                hash,
                "64aeb9975f234becd55bb4635e6e2f2da7a6b7bf0a896f0c07763bdfbfb31420"
            );
            let files = s.library()?;
            assert!(
                files["files"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|f| f["ordinal"] == 1 && f["generated_by"] == "写字台")
            );
            assert!(
                receipt(&s.db, s.active, seq, 1)?["output"]
                    .as_str()
                    .unwrap()
                    .contains("25")
            );
            assert!(pool.submit(&s.db, s.active, seq, &msg)?.is_some());
        }
        hub.remove("desk");
        Ok::<(), anyhow::Error>(())
    };
    let (service, driver) = tokio::time::timeout(Duration::from_secs(20), async {
        tokio::join!(serve, drive)
    })
    .await?;
    driver?;
    assert_eq!(service.is_err(), mismatch);
    assert_eq!(hub.state("desk"), (false, false));
    Ok(())
}

#[tokio::test]
async fn reject_stale_receipts_and_new_call_ids_for_lost_work() -> Result<()> {
    exchange(Outcome::Stale, false).await?;
    exchange(Outcome::Stale, true).await
}
#[tokio::test]
async fn paired_sandbox_reads_exact_input_and_returns_one_result() -> Result<()> {
    if std::env::var_os("PA_TEST_SANDBOX").is_some() {
        assert!(sandbox::available());
        exchange(Outcome::Complete, false).await?;
        exchange(Outcome::Complete, true).await?;
    }
    Ok(())
}

fn add_worker(
    registry: &Registry,
    db: &Connection,
    name: &str,
    load: u64,
) -> Result<tokio::sync::mpsc::Receiver<Delivery>> {
    let mut greeting = hello(name, "x86_64", "1");
    greeting["capacity"] = json!({"cpus":4,"memory_mib":512,"space_mib":2048,"load":load});
    attach_worker(registry, db, name, &greeting)
}
fn attach_worker(
    registry: &Registry,
    db: &Connection,
    name: &str,
    greeting: &Value,
) -> Result<tokio::sync::mpsc::Receiver<Delivery>> {
    let stamp = super::register(db, name, greeting)?.context("worker")?;
    let (send, rx) = tokio::sync::mpsc::channel(1);
    registry.links.lock().unwrap().insert(
        name.into(),
        Link {
            stamp,
            send,
            revoked: Arc::default(),
            busy: Arc::default(),
            capacity: Arc::new(Mutex::new(Sample::from(&greeting["capacity"]))),
        },
    );
    Ok(rx)
}
#[tokio::test]
async fn spare_trials_need_their_own_device_grant_and_run_on_separate_seats() -> Result<()> {
    use crate::{discovery, execution::lab};
    let d = tempfile::tempdir()?;
    let mut s = Store::open(d.path())?;
    let pool = Pool::default();
    let hub = &pool.workers;
    let db = &s.db;
    discovery::authorize(db, 0, true)?;
    db.execute("INSERT INTO lab_access VALUES(0,1,1)", [])?;
    let mut one = add_worker(hub, db, "one", 4)?;
    let mut two = add_worker(hub, db, "two", 5)?;
    let enable = |id: &str| routing::allow_automatic(db, id, &stamp(db, id)?);
    let access = |db: &Connection| {
        lab::command(db, 0, true, &json!({"project":0,"action":"list"}))["page"]["access"].clone()
    };
    let switch = |db: &Connection, a: &Value, action: &str| {
        lab::command(
            db,
            0,
            true,
            &json!({
            "action":action,"project":0,"grant":a["revision"],"scope_revision":a["scope_revision"],"pool_revision":a["pool_revision"]}),
        )
    };
    assert!(enable("one")?);
    let old = access(db);
    assert_eq!(old["pool"], false);
    assert!(enable("two")?);
    assert!(switch(db, &old, "pool")["page"].is_null());
    let current = access(db);
    assert_eq!(switch(db, &current, "pool")["page"]["access"]["pool"], true);
    let mut third = add_worker(hub, db, "third", 0)?;
    assert!(enable("third")?);
    discovery::tests::independent_trials(&mut s)?;
    let db = &s.db;
    // This test exercises the real dispatch path. Distinguish a failed
    // precondition on either volume from a broken permission or seat.
    ensure!(
        lab::space::ready(db.path().context("experiment database")?, 0),
        "test needs free space on both the database and temporary volumes (up to 10 GiB + 8 MiB reserved)"
    );
    let mut runner = lab::Runner::default();
    for _ in 0..2 {
        runner.kick();
        runner.poll(db, &pool, false)?;
    }
    let seats = || {
        db.query_row(
            "SELECT count(DISTINCT device) FROM dispatchable WHERE run<0",
            [],
            |r| r.get::<_, i64>(0),
        )
    };
    assert_eq!(seats()?, 2);
    let (a, b) = tokio::time::timeout(std::time::Duration::from_secs(4), async {
        (one.recv().await.unwrap(), two.recv().await.unwrap())
    })
    .await?;
    assert_ne!(a.id, b.id);
    assert!(a.id < 0 && b.id < 0 && third.try_recv().is_err());
    assert_eq!(
        switch(db, &access(db), "host")["page"]["access"]["pool"],
        false
    );
    assert_eq!(seats()?, 0);
    runner.kick();
    runner.poll(db, &pool, false)?;
    assert!(a.cancel.load(Ordering::Acquire) && b.cancel.load(Ordering::Acquire));
    assert_eq!(
        switch(db, &access(db), "pool")["page"]["access"]["pool"],
        true
    );
    assert_eq!(seats()?, 0);
    drop((a, b));
    tokio::time::timeout(std::time::Duration::from_secs(4), async {
        while runner.busy() {
            runner.kick();
            runner.poll(db, &pool, false).unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await?;
    assert_eq!(
        db.query_row("SELECT sum(completed) FROM experiments", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    Ok(())
}

#[test]
fn idle_seats_are_reserved_once_and_queued_work_cannot_gain_new_permission() -> Result<()> {
    use crate::execution::Destination;
    let d = tempfile::tempdir()?;
    let mut s = Store::open(d.path())?;
    let hub = Registry::default();
    let db = &s.db;
    let _first = add_worker(&hub, db, "one", 40)?;
    let _second = add_worker(&hub, db, "two", 1)?;
    let _third = add_worker(&hub, db, "three", 98)?;
    assert!(Target::automatic(db)?.is_none());
    let first_stamp = stamp(db, "one")?;
    assert!(!routing::allow_automatic(db, "missing", &first_stamp)?);
    assert!(!routing::allow_automatic(db, "two", &first_stamp)?);
    assert!(routing::allow_automatic(db, "one", &first_stamp)?);
    assert!(!routing::allow_automatic(db, "one", &first_stamp)?);
    assert!(routing::allow_automatic(db, "three", &stamp(db, "three")?)?);
    let policy = Target::automatic(db)?.unwrap();
    db.execute("INSERT INTO waiting(room,body) VALUES(1,'a')", [])?;
    let message = db.last_insert_rowid();
    policy.queue(db, message)?;
    assert!(routing::allow_automatic(db, "two", &stamp(db, "two")?)?);
    let queued = Target::queued(db, message)?.unwrap();
    assert_eq!(queued.caption(), "自动选择");
    let Target::Auto(ids) = &queued else { panic!() };
    let eligible = hub.candidates(db, ids, 0)?;
    assert_eq!(
        eligible.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(),
        ["one"]
    );
    assert!(hub.candidates(db, ids, 2048 * 1024 * 1024)?.is_empty());
    let Target::Auto(now) = Target::automatic(db)?.unwrap() else {
        panic!()
    };
    assert_eq!(hub.candidates(db, &now, 0)?[0].id, "two");
    let t = s.begin_queued("t", "abc", None, Some(&queued))?;
    let db = &s.db;
    let job = |k: &str| {
        db.execute("INSERT INTO calculations(turn,request,program,file_name,state) VALUES(?,?,'print(1)','','running')",params![t,k])?;
        Ok::<_, rusqlite::Error>(db.last_insert_rowid())
    };
    let first = job("one")?;
    let target = Target::for_turn(db, t)?.unwrap();
    let seat = hub.schedule(db, first, Some(&target), 0, false)?;
    assert!(matches!(seat, Destination::Selected(_)));
    assert!(hub.state("one").1);
    assert!(hub.reserve("one", &stamp(db, "one")?).is_none());
    assert!(!matches!(
        hub.schedule(db, job("busy")?, Some(&target), 0, false)?,
        Destination::Selected(_)
    ));
    let permitted = || {
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM active_remote_runs WHERE run=?)",
            [first],
            |r| r.get::<_, bool>(0),
        )
    };
    assert!(permitted()?);
    routing::stop_automatic(db, "one")?;
    assert!(!permitted()?);
    drop(seat);
    assert!(routing::allow_automatic(db, "one", &first_stamp)?);
    assert!(!permitted()?);
    assert!(hub.candidates(db, ids, 0)?.is_empty());
    db.execute("UPDATE devices SET revoked=1 WHERE id='one'", [])?;
    db.execute("UPDATE devices SET revoked=0 WHERE id='one'", [])?;
    assert_eq!(hub.targets(db)?[0]["automatic"], false);
    db.execute("DELETE FROM turns WHERE seq=?", [t])?;
    for table in ["automatic_turn", "run_routes"] {
        assert_eq!(
            db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                .get::<_, i64>(0))?,
            0
        );
    }
    Ok(())
}

#[tokio::test]
async fn waiting_holds_no_seat_can_cancel_and_drains_in_order() -> Result<()> {
    let d = tempfile::tempdir()?;
    let mut s = Store::open(d.path())?;
    let mut pool = Pool::default();
    let mut worker = add_worker(&pool.workers, &s.db, "one", 1)?;
    assert!(routing::allow_automatic(
        &s.db,
        "one",
        &stamp(&s.db, "one")?
    )?);
    let target = Target::automatic(&s.db)?.unwrap();
    let seq = s.begin_queued("t", "batch", None, Some(&target))?;
    let room = s.active;
    let record = pool.workers.reserve("one", &stamp(&s.db, "one")?).unwrap();
    // The local slot, if installed, also has active work.
    pool.pending.insert(
        -1,
        crate::execution::Pending {
            requests: vec![],
            local: true,
            turn: -1,
            cancel: Arc::default(),
        },
    );
    let msg = request("wait", "print(21)", vec![]);
    assert!(pool.submit(&s.db, room, seq, &msg)?.is_none());
    assert!(pool.submit(&s.db, room, seq, &msg)?.is_none());
    assert_eq!(pool.backlog.len(), 1);
    assert_eq!(
        routing::latest(&s.db, seq)?.as_deref(),
        Some("等待空闲设备")
    );
    assert!(pool.drain(&s.db)?.is_empty());
    assert!(worker.try_recv().is_err());
    pool.cancel(seq);
    assert_eq!(finish(&s.db, &mut pool).await?["result"]["success"], false);
    assert!(worker.try_recv().is_err());
    for key in ["b", "c"] {
        assert!(
            pool.submit(&s.db, room, seq, &request(key, key, vec![]))?
                .is_none()
        );
    }
    assert_eq!(pool.backlog.len(), 2);
    drop(record);
    for key in ["b", "c"] {
        pool.next_check = None;
        pool.drain(&s.db)?;
        let job = tokio::time::timeout(Duration::from_secs(2), worker.recv())
            .await?
            .unwrap();
        assert_eq!(job.code, key);
        assert!(worker.try_recv().is_err());
        assert_eq!(pool.started(), [seq]);
        drop(job);
        assert_eq!(finish(&s.db, &mut pool).await?["result"]["success"], false);
    }
    assert!(pool.backlog.is_empty());
    assert!(pool.workers.reserve("one", &stamp(&s.db, "one")?).is_some());
    Ok(())
}

#[test]
fn selected_host_persists_on_the_queue_and_stale_versions_never_dispatch() -> Result<()> {
    let d = tempfile::tempdir()?;
    let s = Store::open(d.path())?;
    let hub = Registry::default();
    let host = inventory::host(&s.db)?;
    let code = host["selection"].as_str().unwrap();
    assert!(code.starts_with("local."));
    assert!(!host["adapters"].to_string().contains("ticket"));
    let pinned = hub.select(&s.db, code, true)?;
    pinned.queue(&s.db, 42)?;
    let copy = Target::queued(&s.db, 42)?.unwrap();
    copy.attach(&s.db, 21)?;
    assert!(
        matches!(Target::for_turn(&s.db,21)?,Some(Target::Host(stamp)) if code==format!("local.{stamp}"))
    );
    assert!(hub.select(&s.db, "local.earlier", false).is_err());
    assert!(matches!(
        hub.schedule(&s.db, 18, Some(&Target::Host("old".to_owned())), 0, false)?,
        crate::execution::Destination::Unavailable
    ));
    Ok(())
}

#[test]
fn idle_targets_skip_finished_history_and_respect_binding_changes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let s = Store::open(dir.path())?;
    let db = &s.db;
    let hub = Registry::default();
    assert!(register(db, "desk", "实验室", "x86_64", "1")?);
    let steps = || -> Result<i32> {
        let mut q = db.prepare(Registry::TARGETS)?;
        assert!(q.query([])?.next()?.is_some());
        Ok(q.get_status(rusqlite::StatementStatus::VmStep))
    };
    let small = steps()?;
    db.execute(
        "WITH RECURSIVE many(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM many WHERE i<5000)
        INSERT INTO calculations(turn,request,program,file_name,state)
        SELECT i,'one','','','complete' FROM many",
        [],
    )?;
    let large = steps()?;
    assert!(large < small + 20, "steps {small} -> {large}");
    let plan = db
        .prepare(&format!("EXPLAIN QUERY PLAN {}", Registry::TARGETS))?
        .query_map([], |r| r.get::<_, String>(3))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    assert!(
        plan.iter().any(|l| l.contains("running_calculations")),
        "{plan:?}"
    );
    assert!(hub.targets(db)?[0]["active_turn"].is_null());
    db.execute("UPDATE calculations SET state='running' WHERE id=256", [])?;
    assert!(hub.targets(db)?[0]["active_turn"].is_null());
    db.execute(
        "INSERT INTO run_routes VALUES(256,'desk','','x86_64','','',?)",
        [stamp(db, "desk")?],
    )?;
    assert_eq!(hub.targets(db)?[0]["active_turn"], 256);
    db.execute(
        "UPDATE executor_bindings SET stamp='another' WHERE device='desk'",
        [],
    )?;
    assert!(hub.targets(db)?[0]["active_turn"].is_null());
    Ok(())
}
