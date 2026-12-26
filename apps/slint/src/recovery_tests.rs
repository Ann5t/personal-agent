use super::*;

// The transport owns process globals. Give each scenario its own profile and
// isolated desktop host path, including when the suite runs in parallel.
fn isolated(test: &str) -> Result<Option<tempfile::TempDir>> {
    if std::env::var("PA_TEST_TRANSPORT").as_deref() == Ok(test) {
        HOME.set(std::env::current_dir()?).unwrap();
        profiles::activate("isolated");
        std::fs::create_dir(profiles::home())?;
        return Ok(None);
    }
    let dir = tempfile::tempdir()?;
    let result = std::process::Command::new(std::env::current_exe()?)
        .arg("--exact")
        .arg(format!("recovery_tests::{test}"))
        .current_dir(dir.path())
        .env("PA_SERVER_HOME", dir.path())
        .env("PA_TEST_TRANSPORT", test)
        .output()?;
    ensure!(
        result.status.success() && profiles::directory(dir.path(), "isolated").is_dir(),
        "{} {}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    Ok(Some(dir))
}

// Exercise the normal send, attach and receive loop without consuming any UI events.
// A separate process owns the client globals and exits without running destructors.
#[test]
fn exit_after_receipt_before_ui() -> Result<()> {
    let Some(dir) = isolated("exit_after_receipt_before_ui")? else {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(5), receive_without_ui()).await?
            })?;
        std::process::exit(0);
    };
    let home = profiles::directory(dir.path(), "isolated");
    assert!(home.is_dir());
    assert!(!home.join("pending").exists());
    assert!(
        !home.join("draft-2-7").exists(),
        "sent text reopened as a new draft"
    );
    assert_eq!(read_draft(&home.join("draft-2-8"))?.0, "继续");
    assert_eq!(read_draft(&home.join("draft-2-9"))?.0, "补充");
    assert_eq!(read_draft(&home.join("draft-3-0"))?.0, "继续");
    assert!(!home.join("draft-2-10").exists());
    Ok(())
}

#[test]
fn route_change_interrupts_an_unresponsive_address() -> Result<()> {
    if isolated("route_change_interrupts_an_unresponsive_address")?.is_some() {
        return Ok(());
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let stalled = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
            let profile = json!({"address":stalled.local_addr()?.to_string(),"pin":"test"});
            let (events, _ui) = mpsc::sync_channel(4);
            let network = async {
                let _old = stalled.accept().await?;
                ROUTE.send_replace(());
                let _new = stalled.accept().await?;
                // A single change cannot leave a permit for the next connection.
                assert!(
                    tokio::time::timeout(Duration::from_millis(50), stalled.accept())
                        .await
                        .is_err()
                );
                Ok::<_, anyhow::Error>(())
            };
            tokio::select! {
                _ = run_connection(profile, None, &events) => anyhow::bail!("stopped reconnecting"),
                result = tokio::time::timeout(Duration::from_secs(2), network) => result?,
            }
        })
}

#[test]
fn partial_write_is_abandoned_and_only_the_receipt_is_queried() -> Result<()> {
    if isolated("partial_write_is_abandoned_and_only_the_receipt_is_queried")?.is_some() {
        return Ok(());
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async { tokio::time::timeout(Duration::from_secs(3), interrupted_send()).await? })
}

async fn interrupted_send() -> Result<()> {
    use tokio::io::AsyncReadExt;
    let (events, _ui) = mpsc::sync_channel(8);
    for first in [true, false] {
        let (client, server) = tokio::io::duplex(128);
        let mut view = paused_view::PausedView::default();
        let peer = async {
            let (reader, mut writer) = tokio::io::split(server);
            let mut lines = BufReader::new(reader).lines();
            let attach = next(&mut lines).await?;
            assert_eq!(attach["op"], "attach");
            assert_eq!(next(&mut lines).await?["op"], "presence");
            if first {
                assert!(write(
                    json!({"op":"send","id":11,"project":2,"text":"继续".repeat(512),"executor":"","local_context":false})
                ));
                let mut socket = lines.into_inner();
                socket.read_u8().await?;
                ROUTE.send_replace(());
                // Do not drain the buffer or close the peer to unblock the writer.
                assert!(writer.write_all(&[0; 512]).await.is_err());
            } else {
                let pending = cached("pending").context("missing pending")?;
                assert_eq!(attach["pending"], pending["key"]);
                writer
                    .write_all(b"{\"event\":\"ready\"}\n{\"event\":\"ping\"}\n")
                    .await?;
                assert_eq!(next(&mut lines).await?["op"], "pong");
            }
            Ok::<_, anyhow::Error>(())
        };
        tokio::try_join!(
            exchange(client, &events, &mut view, ROUTE.subscribe()),
            peer
        )?;
        clear_link();
    }
    assert!(snapshot("review-room-11").exists());
    assert_eq!(read_draft(&snapshot("draft-2-11"))?.0, "继续".repeat(512));
    Ok(())
}

async fn receive_without_ui() -> Result<()> {
    let (client, server) = tokio::io::duplex(4096);
    let (events, ui) = mpsc::sync_channel(8);
    let mut view = paused_view::PausedView::default();
    let peer = async {
        let (reader, mut writer) = tokio::io::split(server);
        let mut lines = BufReader::new(reader).lines();
        assert_eq!(next(&mut lines).await?["op"], "attach");
        assert_eq!(next(&mut lines).await?["op"], "presence");
        std::fs::write(snapshot("draft-3-0"), encode_draft("继续", "", false))?;
        for (id, op, edit) in [
            (7, "send", None),
            (8, "queue", Some("继续")),
            (9, "steer", Some("补充")),
        ] {
            let path = snapshot(&format!("draft-2-{id}"));
            std::fs::write(&path, encode_draft("继续", "", false))?;
            assert!(write(
                json!({"op":op,"project":2,"id":id,"text":"继续","executor":"","local_context":false})
            ));
            let submitted = next(&mut lines).await?;
            assert_eq!(submitted["op"], op);
            if let Some(text) = edit {
                std::fs::write(&path, encode_draft("", "", false))?;
                std::fs::write(&path, encode_draft(text, "", false))?;
            }
            let receipt = json!({"event":"accepted","key":submitted["key"],"destination":id});
            writer.write_all(format!("{receipt}\n").as_bytes()).await?;
            // Process the receipt before the next submit without running the UI.
            writer.write_all(b"{\"event\":\"ping\"}\n").await?;
            assert_eq!(next(&mut lines).await?["op"], "pong");
        }
        Ok::<_, anyhow::Error>(())
    };
    tokio::try_join!(
        exchange(client, &events, &mut view, ROUTE.subscribe()),
        peer
    )?;
    for id in 7..=9 {
        let accepted = ui.try_recv()?;
        assert_eq!(accepted["submitted"]["room"], id);
    }
    reconnect_cancelled_queue().await?;
    Ok(())
}

// A short outage after enqueue. The initial receipt is lost, the user cancels
// after reconnect, then the link drops again. Only the first socket gets queue.
async fn reconnect_cancelled_queue() -> Result<()> {
    let mut key = Value::Null;
    let (events, ui) = mpsc::sync_channel(8);
    for stage in 0..3 {
        let mut view = paused_view::PausedView::default();
        let (client, server) = tokio::io::duplex(4096);
        let peer = async {
            let (reader, mut writer) = tokio::io::split(server);
            let mut lines = BufReader::new(reader).lines();
            let attach = next(&mut lines).await?;
            assert_eq!(attach["op"], "attach");
            assert_eq!(
                attach["pending"],
                if stage == 1 { key.clone() } else { Value::Null }
            );
            assert_eq!(next(&mut lines).await?["op"], "presence");
            if stage == 0 {
                assert!(write(
                    json!({"op":"queue","id":10,"project":2,"text":"取消","executor":"","local_context":false})
                ));
                let sent = next(&mut lines).await?;
                assert_eq!(sent["op"], "queue");
                key = sent["key"].clone();
                assert!(key.is_string());
            } else {
                if stage == 1 {
                    let receipt = json!({"event":"accepted","key":key,"destination":10});
                    writer.write_all(format!("{receipt}\n").as_bytes()).await?;
                }
                writer
                    .write_all(b"{\"event\":\"ready\"}\n{\"event\":\"ping\"}\n")
                    .await?;
                assert_eq!(next(&mut lines).await?["op"], "pong");
                if stage == 1 {
                    assert!(write(
                        json!({"op":"queue_cancel","id":10,"message":1,"position":0,"stamp":"s"})
                    ));
                    assert_eq!(next(&mut lines).await?["op"], "queue_cancel");
                    writer.write_all(b"{\"event\":\"queue_item\",\"room\":10,\"count\":0,\"action\":\"queue_cancel\"}\n").await?;
                }
            }
            Ok::<_, anyhow::Error>(())
        };
        tokio::try_join!(
            exchange(client, &events, &mut view, ROUTE.subscribe()),
            peer
        )?;
        clear_link();
    }
    let events: Vec<_> = ui.try_iter().collect();
    assert_eq!(
        events.iter().filter(|v| v["event"] == "accepted").count(),
        1
    );
    assert!(
        events
            .iter()
            .any(|v| v["action"] == "queue_cancel" && v["count"] == 0)
    );
    Ok(())
}

async fn next<R: tokio::io::AsyncBufRead + Unpin>(
    lines: &mut tokio::io::Lines<R>,
) -> Result<Value> {
    Ok(serde_json::from_str(
        &lines.next_line().await?.context("missing request")?,
    )?)
}
