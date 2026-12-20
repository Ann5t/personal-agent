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
    }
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
async fn exchange(mismatch: bool, automatic: bool) -> Result<()> {
    exchange_with_update(mismatch, automatic, false).await
}

// A correctly addressed receipt can still have the wrong assumptions.
#[tokio::test]
async fn a_correction_after_dispatch_does_not_publish_or_restart_a_late_output() -> Result<()> {
    exchange_with_update(true, false, true).await
}

async fn exchange_with_update(mismatch: bool, automatic: bool, changed: bool) -> Result<()> {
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
        send(
            &mut client,
            json!({"role":"linux-python-v1","arch":std::env::consts::ARCH,
            "version":"1.0","label":"写字台","capacity":{"cpus":8,"memory_mib":3072,"space_mib":4096,"load":12}}),
        )
        .await?;
        ensure!(read(&mut client).await?["event"] == "ready", "ready");
        let selected = hub.select(&s.db, "desk", false)?;
        let target = if automatic {
            routing::permission(&s.db, "desk", true)?;
            Target::automatic(&s.db)?.unwrap()
        } else {
            selected.clone()
        };
        let seq = s.begin_queued("t", "算里程", None, Some(&target))?;
        let program = format!("print(sum(map(int,open('/input/{data}'))))");
        let msg = request("calc", &program, vec![data]);
        assert!(pool.submit(&s.db, s.active, seq, &msg)?.is_none());
        assert!(pool.submit(&s.db, s.active, seq, &msg)?.is_none());
        assert!(hub.reserve("desk").is_none());
        assert!(hub.select(&s.db, "desk", false).is_err());
        assert!(hub.select(&s.db, "desk", true).is_ok());
        let worker = async {
            if !mismatch {
                return executor::listen(&mut client).await;
            }
            let offer = read(&mut client).await?;
            let nonce = offer["nonce"].clone();
            send(&mut client, json!({"accepted":nonce})).await?;
            let mut f = tempfile::tempfile()?;
            receive(&mut client, &mut f).await?;
            assert_eq!(read(&mut client).await?["input"], data);
            receive(&mut client, &mut f).await?;
            assert_eq!(read(&mut client).await?["event"], "end");
            send(&mut client, json!({"prepared":nonce})).await?;
            assert_eq!(read(&mut client).await?["run"], nonce);
            if changed {
                s.db.execute("INSERT INTO rooms(id,remote,title,project,reader) VALUES(88,'other','新条件',?,1)",[s.project])?;
                s.db.execute("INSERT INTO turns(seq,room,prompt,state) VALUES(88,88,'里程计算先停','running')",[])?;
                send(
                    &mut client,
                    json!({"event":"output","ok":true,"nonce":nonce}),
                )
                .await?;
                send_blob(&mut client, &b"25"[..], 2).await?;
                return std::future::pending::<Result<()>>().await;
            }
            send(
                &mut client,
                json!({"event":"output","ok":true,"nonce":"stale"}),
            )
            .await?;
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
            if changed {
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
    exchange(true, false).await?;
    exchange(true, true).await
}
#[tokio::test]
async fn paired_sandbox_reads_exact_input_and_returns_one_result() -> Result<()> {
    if std::env::var_os("PA_TEST_SANDBOX").is_some() {
        assert!(sandbox::available());
        exchange(false, false).await?;
        exchange(false, true).await?;
    }
    Ok(())
}

fn add_worker(
    registry: &Registry,
    db: &Connection,
    name: &str,
    load: u64,
) -> Result<tokio::sync::mpsc::Receiver<Delivery>> {
    register(db, name, name, "x86_64", "1")?;
    let (send, rx) = tokio::sync::mpsc::channel(1);
    registry.links.lock().unwrap().insert(
        name.into(),
        Link {
            send,
            revoked: Arc::default(),
            busy: Arc::default(),
            capacity: Arc::new(Mutex::new(Sample::from(
                &json!({"cpus":4,"memory_mib":512,"space_mib":2048,"load":load}),
            ))),
        },
    );
    Ok(rx)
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
    assert!(routing::permission(db, "missing", true).is_err());
    routing::permission(db, "one", true)?;
    assert!(routing::permission(db, "one", true).is_err());
    routing::permission(db, "three", true)?;
    let policy = Target::automatic(db)?.unwrap();
    db.execute("INSERT INTO waiting(room,body) VALUES(1,'a')", [])?;
    let message = db.last_insert_rowid();
    policy.queue(db, message)?;
    routing::permission(db, "two", true)?;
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
    assert!(hub.reserve("one").is_none());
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
    routing::permission(db, "one", false)?;
    assert!(!permitted()?);
    drop(seat);
    routing::permission(db, "one", true)?;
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
    routing::permission(&s.db, "one", true)?;
    let target = Target::automatic(&s.db)?.unwrap();
    let seq = s.begin_queued("t", "batch", None, Some(&target))?;
    let room = s.active;
    let record = pool.workers.reserve("one").unwrap();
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
    assert!(pool.workers.reserve("one").is_some());
    Ok(())
}
