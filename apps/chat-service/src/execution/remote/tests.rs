use super::*;
use crate::{
    Store,
    execution::{Pool, receipt, summary},
};

fn computer() -> Target {
    Target {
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
    assert_eq!(Target::for_turn(&s.db, seq)?.unwrap().label, "实验电脑");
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
async fn exchange(mismatch: bool) -> Result<()> {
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
            "version":"1.0","label":"写字台"}),
        )
        .await?;
        ensure!(read(&mut client).await?["event"] == "ready", "ready");
        let selected = hub.select(&s.db, "desk", false)?;
        let seq = s.begin_queued("t", "算里程", None, Some(&selected))?;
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
            assert!(
                pool.submit(
                    &s.db,
                    s.active,
                    seq,
                    &request("retry", &program, vec![data])
                )
                .is_err()
            );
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
    exchange(true).await
}
#[tokio::test]
async fn paired_sandbox_reads_exact_input_and_returns_one_result() -> Result<()> {
    if std::env::var_os("PA_TEST_SANDBOX").is_some() {
        assert!(sandbox::available());
        exchange(false).await?;
    }
    Ok(())
}
