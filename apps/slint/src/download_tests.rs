use super::*;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};

fn digest(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn fixture(dir: &tempfile::TempDir) -> Result<(Download, Value, Value)> {
    let mut d = Download::new(
        json!({"op":"download","room":7,"project":0,"id":1}),
        (
            dir.path().join("output"),
            NamedTempFile::new_in(dir.path())?,
        ),
        3,
        0,
    );
    let id = d.attempt()["download_id"].clone();
    let stamp = "c".repeat(64);
    let part = json!({"event":"part","download_id":id,"stamp":stamp,"size":3,"offset":0,
        "cursor":[1,0],"data":STANDARD.encode(b"abc")});
    let check = json!({"event":"download_check","download_id":id,"stamp":stamp,"size":3,
        "sha256":digest(b"abc"),"failed":false});
    Ok((d, part, check))
}

fn verification(d: &mut Download) -> Result<Value> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(request) = d.verified()? {
            return Ok(request);
        }
        ensure!(Instant::now() < deadline, "verification timeout");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn publish_complete_download_only() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let target = dir.path().join("output");
    for case in [
        "short",
        "corrupt",
        "early",
        "different",
        "unconfirmed",
        "deleted",
        "other_profile",
        "valid",
        "conflict",
    ] {
        let (mut d, mut part, mut check) = fixture(&dir)?;
        if case == "short" {
            part["data"] = json!("YQ==");
        }
        d.receive(&part)?;
        if case == "corrupt" {
            std::fs::write(d.file.path(), b"xyz")?;
        }
        if case == "short" {
            assert!(d.receive(&check).is_err());
            assert!(!target.exists());
            continue;
        }
        if case != "early" {
            d.receive(&check)?;
            if case == "corrupt" {
                assert_eq!(verification(&mut d).unwrap_err().to_string(), "checksum");
                assert!(!target.exists());
                continue;
            }
            assert_eq!(verification(&mut d)?["sha256"], digest(b"abc"));
            assert_eq!(target.exists(), case == "conflict");
        }
        check["event"] = json!("transferred");
        match case {
            "different" => check["download_id"] = json!("unrelated"),
            "unconfirmed" => check["failed"] = Value::Null,
            "deleted" => check["failed"] = json!(true),
            "other_profile" => d.profile = "another-pairing".into(),
            "conflict" => std::fs::write(&target, b"keep")?,
            _ => {}
        }
        let outcome = d.publish(&check);
        assert_eq!(outcome == Publication::Saved, case == "valid", "{case}");
        assert_eq!(
            target.exists(),
            matches!(case, "valid" | "conflict"),
            "{case}"
        );
        if case == "valid" {
            assert_eq!(std::fs::read(&target)?, b"abc");
        }
    }
    assert_eq!(std::fs::read(target)?, b"keep");
    Ok(())
}

#[test]
fn ui_pause_cancel_and_old_receipts_cannot_restart_or_end_an_upload() -> Result<()> {
    let (ui, win) = documents::document_window();
    let dir = tempfile::tempdir()?;
    let slot = install(&ui);
    let tap = || {
        use slint::platform::{PointerEventButton, WindowEvent};
        let position = slint::LogicalPosition::new(321., ui.get_under_top() + 32.);
        let button = PointerEventButton::Left;
        win.dispatch_event(WindowEvent::PointerMoved { position });
        win.dispatch_event(WindowEvent::PointerPressed { position, button });
        win.dispatch_event(WindowEvent::PointerReleased { position, button });
    };
    let frame = || {
        let mut pixels = vec![slint::Rgb8Pixel::default(); 360 * 720];
        slint::platform::update_timers_and_animations();
        assert!(win.draw_if_needed(|r| {
            r.render(&mut pixels, 360);
        }));
        pixels
    };
    let (mut d, part, mut receipt) = fixture(&dir)?;
    let tmp = d.file.path().to_owned();
    d.print = documents::begin_download(&ui);
    slot.replace(Some(d));
    assert!(event(&ui, &slot, &part));
    tick(&ui, &slot);
    assert!(ui.get_download_message().contains("正在接收"));
    let receiving = frame();
    assert!(!event(&ui, &slot, &json!({"event":"mobile_offline"})));
    assert!(ui.get_download_message().contains("等待重连") && ui.get_download_running());
    assert!(tmp.exists() && !ui.get_ready());
    assert!(receiving[..360 * 160] != frame()[..360 * 160]);
    tap();
    assert!(slot.borrow().is_none() && !tmp.exists());
    assert!(ui.get_download_message().contains("取消") && !ui.get_download_running());
    assert_eq!(ui.global::<Manuscript>().get_save_request(), 0);
    frame();
    tap();
    assert!(ui.get_download_message().is_empty());
    receipt["event"] = json!("transferred");
    assert!(event(&ui, &slot, &receipt));
    assert!(!event(&ui, &slot, &json!({"event":"transferred"})));
    assert!(!dir.path().join("output").exists());
    for change in [
        json!({"event":"client_profile_changed"}),
        json!({"event":"revoked"}),
        json!({"event":"mobile_offline","reason":"version"}),
    ] {
        let (d, part, _) = fixture(&dir)?;
        let tmp = d.file.path().to_owned();
        slot.replace(Some(d));
        event(&ui, &slot, &part);
        event(&ui, &slot, &json!({"event":"offline"}));
        event(&ui, &slot, &change);
        assert!(!tmp.exists() && !ui.get_download_running());
    }
    Ok(())
}

type Peer = Lines<BufReader<crate::Secure>>;
async fn send(lines: &mut Peer, v: Value) -> Result<()> {
    lines
        .get_mut()
        .write_all(format!("{v}\n").as_bytes())
        .await?;
    lines.get_mut().flush().await?;
    Ok(())
}
async fn next(lines: &mut Peer, expected: &[&str]) -> Result<Value> {
    tokio::time::timeout(Duration::from_secs(8), async {
        while let Some(line) = lines.next_line().await? {
            let v: Value = serde_json::from_str(&line)?;
            let kind = v["event"].as_str().unwrap_or_default();
            if expected.contains(&kind) {
                return Ok(v);
            }
            ensure!(
                !matches!(
                    kind,
                    "notice" | "part" | "upload_failed" | "transferred" | "download_check"
                ),
                "unexpected {kind} before {expected:?}"
            );
        }
        anyhow::bail!("closed before {expected:?}")
    })
    .await?
}
async fn attach(profile: &mut Value) -> Result<Peer> {
    let mut lines = BufReader::new(crate::connect_pair(profile).await?).lines();
    send(
        &mut lines,
        json!({"op":"attach","client":"desktop","platform":"windows","id":0,"project":0}),
    )
    .await?;
    next(&mut lines, &["ready"]).await?;
    Ok(lines)
}

// Invoked only by the existing disposable-loopback opt-in test. Exercise
// ordinary uploaded data, asymmetric chunks, two losses, and real publication.
pub(crate) async fn loopback(profile: &mut Value) -> Result<()> {
    let mut lines = attach(profile).await?;
    let data: Vec<_> = (0..(320 * 1024 + 19)).map(|i| (i % 251) as u8).collect();
    let size = data.len() as u64;
    let name = "resume.bin";
    send(
        &mut lines,
        json!({"op":"upload","id":0,"project":0,"text":name,"shared":false,"sha256":digest(&data)}),
    )
    .await?;
    assert_eq!(next(&mut lines, &["upload_offset"]).await?["offset"], 0);
    let mut written = 0;
    for chunk in data.chunks(192 * 1024) {
        written += chunk.len();
        send(
            &mut lines,
            json!({"op":"part","id":written,"text":STANDARD.encode(chunk)}),
        )
        .await?;
        assert_eq!(
            next(&mut lines, &["upload_offset"]).await?["offset"],
            written
        );
    }
    send(&mut lines, json!({"op":"commit","id":size})).await?;
    let files = next(&mut lines, &["library"]).await?;
    let asset = files["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["name"] == name)
        .context("uploaded file")?;
    assert_eq!(asset["bytes"], size);
    assert!(next(&mut lines, &["transferred"]).await?["download_id"].is_null());
    let dir = tempfile::tempdir()?;
    let target = dir.path().join(name);
    let mut d = Download::new(
        json!({"op":"download","id":asset["id"],"room":0,"project":0}),
        (target.clone(), NamedTempFile::new_in(dir.path())?),
        size,
        0,
    );
    let (ui, _win) = documents::document_window();
    ui.set_active(0);
    ui.set_project(0);
    let slot = install(&ui);
    let (out, commands) = mpsc::channel();
    d.send = Box::new(move |v| out.send(v).is_ok());
    d.start(&ui);
    slot.replace(Some(d));
    let offline = || {
        event(&ui, &slot, &json!({"event":"mobile_offline"}));
        assert!(ui.get_download_message().contains("等待重连"));
        assert!(!target.exists());
    };
    let online = || -> Result<(Value, Value)> {
        event(&ui, &slot, &json!({"event":"ready","initial":true}));
        let cancel = commands.try_recv()?;
        assert_eq!(cancel["op"], "cancel_download");
        let request = commands.try_recv()?;
        assert_eq!(request["op"], "download");
        assert_ne!(request["download_id"], cancel["download_id"]);
        event(&ui, &slot, &json!({"event":"ready","initial":true}));
        assert!(commands.try_recv().is_err());
        Ok((cancel, request))
    };
    let verify = || -> Result<Value> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            tick(&ui, &slot);
            if let Ok(cmd) = commands.try_recv() {
                ensure!(cmd["op"] == "download_verified");
                return Ok(cmd);
            }
            ensure!(Instant::now() < deadline, "verification timeout");
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    send(&mut lines, commands.try_recv()?).await?;
    let first = next(&mut lines, &["part"]).await?;
    assert!(event(&ui, &slot, &first));
    drop(lines);
    offline();
    let mut lines = attach(profile).await?;
    let (cancel, request) = online()?;
    assert_eq!(request["offset"], 48 * 1024);
    assert!(event(&ui, &slot, &first)); // late frame from the abandoned attempt
    send(&mut lines, cancel).await?;
    send(&mut lines, request).await?;
    let mut resent = 0;
    loop {
        let v = next(&mut lines, &["part", "download_check"]).await?;
        assert!(event(&ui, &slot, &v));
        if v["event"] == "download_check" {
            break;
        }
        resent += STANDARD.decode(v["data"].as_str().unwrap())?.len() as u64;
    }
    assert_eq!(resent, size - 48 * 1024);
    let pending = verify()?;
    assert!(!target.exists());
    // Even with the whole file verified, a missing final receipt cannot publish.
    drop(lines);
    offline();
    let mut lines = attach(profile).await?;
    let (cancel, request) = online()?;
    assert_eq!(request["offset"], size);
    assert_eq!(cancel["download_id"], pending["download_id"]);
    send(&mut lines, cancel).await?;
    send(&mut lines, request).await?;
    assert!(event(
        &ui,
        &slot,
        &next(&mut lines, &["download_check"]).await?
    ));
    send(&mut lines, verify()?).await?;
    let receipt = next(&mut lines, &["transferred"]).await?;
    assert!(!target.exists());
    assert!(event(&ui, &slot, &receipt));
    assert!(ui.get_download_message().contains("已保存") && ui.get_ready());
    assert!(slot.borrow().is_none());
    assert_eq!(std::fs::read(target)?, data);
    Ok(())
}
