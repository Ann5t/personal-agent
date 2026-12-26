use super::*;

fn read(lines: &Receiver<String>, until: &str) -> Result<Vec<Value>> {
    let mut events = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let line = lines
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .with_context(|| format!("timed out waiting for {until}"))?;
        let v: Value = serde_json::from_str(&line)?;
        let found = v["event"] == until;
        events.push(v);
        if found {
            return Ok(events);
        }
    }
}

fn attach(tx: &mpsc::Sender<Event>, id: usize, device: &str) -> Result<Receiver<String>> {
    let (out, lines) = mpsc::sync_channel(12);
    tx.send(Event::Join(id, out))?;
    tx.send(Event::Ui(id, json!({"op":"attach","device":device})))?;
    read(&lines, "ready")?;
    Ok(lines)
}

fn contents(events: &[Value]) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    for v in events {
        ensure!(
            v["event"] != "upload_failed" && v["failed"] != true,
            "download failed"
        );
        if v["event"] == "part" {
            body.extend(STANDARD.decode(v["data"].as_str().context("chunk")?)?);
        }
    }
    Ok(body)
}

#[test]
fn stalled_download_allows_another_device_and_owner_to_finish_first() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (tx, rx) = mpsc::channel();
    let db = Store::open(dir.path())?;
    let source: Vec<_> = (0..76).flat_map(|i| vec![i; 4097]).collect();
    db.db.execute(
        "INSERT INTO assets(id,project,name,kind,bytes) VALUES(1,0,'test','file',?)",
        [source.len() as i64],
    )?;
    for part in source.chunks(4097) {
        db.db
            .execute("INSERT INTO parts(asset,data) VALUES(1,?)", [part])?;
    }
    let work = dir.path().to_owned();
    let owner = thread::spawn(move || Session::new(db, rx).serve(&work));
    let slow = attach(&tx, 1, "phone")?;
    let fast = attach(&tx, 2, "desktop")?;
    let download = json!({"op":"download","id":1});
    tx.send(Event::Ui(1, download.clone()))?;
    let mut first = read(&slow, "part")?;
    // Stop reading without closing the connection. The file exceeds the queue.
    let (out, status) = mpsc::sync_channel(1);
    tx.send(Event::Join(3, out))?;
    tx.send(Event::Ui(3, json!({"op":"--status"})))?;
    tx.send(Event::Ui(2, json!({"op":"search","text":"absent"})))?;
    read(&status, "service_state")?;
    read(&fast, "matches")?;
    tx.send(Event::Ui(2, download))?;
    assert_eq!(contents(&read(&fast, "transferred")?)?, source);
    first.extend(read(&slow, "transferred")?);
    assert_eq!(contents(&first)?, source);
    for (id, lines) in [(1, &slow), (2, &fast)] {
        tx.send(Event::Ui(id, json!({"op":"search","text":"done"})))?;
        let tail = read(lines, "matches")?;
        assert!(
            !tail
                .iter()
                .any(|v| v["event"] == "part" || v["event"] == "transferred")
        );
        tx.send(Event::Leave(id))?;
    }
    drop(tx);
    owner.join().unwrap()
}

fn stream(capacity: usize) -> Result<(tempfile::TempDir, Session, Receiver<String>)> {
    let dir = tempfile::tempdir()?;
    let mut s = Session::new(Store::open(dir.path())?, mpsc::channel().1);
    s.db.db.execute_batch(
        "INSERT INTO devices VALUES('phone','android',0,0),('desk','desktop',0,0);
         INSERT INTO assets(id,project,room,name,kind,bytes) VALUES(1,0,0,'test','file',196608);
         INSERT INTO drafts_owner VALUES(1,'phone');",
    )?;
    s.db.db.execute(
        "INSERT INTO parts(asset,data) VALUES(1,?)",
        [vec![1u8; 192 * 1024]],
    )?;
    let (out, lines) = mpsc::sync_channel(capacity);
    s.views.insert(
        1,
        View {
            out: Some(out),
            device: "phone".into(),
            ..Default::default()
        },
    );
    s.select(1);
    Ok((dir, s, lines))
}

#[test]
fn reconnect_requests_only_the_missing_suffix() -> Result<()> {
    let (_dir, mut s, lines) = stream(8)?;
    let digest = store::sha256_hex(&vec![1; 192 * 1024]);
    s.db.db
        .execute("INSERT INTO uploads VALUES(1,'phone',?)", [&digest])?;
    let mut request = json!({"op":"download","id":1,"download_id":"test","room":0,"project":0});
    s.start_download(&request)?;
    s.pump_downloads();
    let prefix = read(&lines, "part")?;
    let kept = contents(&prefix)?.len();
    assert_eq!(kept, 48 * 1024);
    // The receiving socket disappears before the second slice.
    drop(lines);
    s.pump_downloads();
    let (out, resumed) = mpsc::sync_channel(8);
    s.views.get_mut(&1).unwrap().out = Some(out);
    request["offset"] = json!(kept);
    request["stamp"] = prefix[0]["stamp"].clone();
    request["cursor"] = prefix[0]["cursor"].clone();
    s.start_download(&request)?;
    for _ in 0..8 {
        s.pump_downloads();
    }
    let tail = read(&resumed, "download_check")?;
    assert_eq!(contents(&tail)?.len(), 192 * 1024 - kept);
    assert_eq!(tail[0]["offset"], kept);
    assert_eq!(tail.last().unwrap()["sha256"], digest);
    assert!(s.pump_downloads().is_none() && resumed.try_recv().is_err());
    request["op"] = json!("download_verified");
    request["sha256"] = json!(digest);
    s.finish_download(&request)?;
    assert_eq!(read(&resumed, "transferred")?[0]["failed"], false);
    Ok(())
}

#[test]
fn queued_slice_is_rechecked_after_deletion_and_cannot_leak_to_another_device() -> Result<()> {
    let (_dir, mut s, lines) = stream(1)?;
    let request = json!({"op":"download","id":1});
    s.views.get_mut(&1).unwrap().device = "desk".into();
    s.select(1);
    s.start_download(&request)?;
    s.pump_downloads();
    assert_eq!(read(&lines, "upload_failed")?.len(), 1);
    s.pump_downloads();
    assert_eq!(read(&lines, "transferred")?[0]["failed"], true);
    s.views.get_mut(&1).unwrap().device = "phone".into();
    s.select(1);
    s.start_download(&request)?;
    assert!(s.start_download(&request).is_err());
    s.pump_downloads();
    s.pump_downloads(); // full queue, next slice pending
    s.db.discard(1)?;
    let first = read(&lines, "part")?;
    assert_eq!(contents(&first)?.len(), 48 * 1024);
    s.pump_downloads();
    assert_eq!(read(&lines, "upload_failed")?.len(), 1);
    s.pump_downloads();
    let end = read(&lines, "transferred")?;
    assert_eq!(end.len(), 1);
    assert_eq!(end[0]["failed"], true);
    assert!(s.pump_downloads().is_none() && lines.try_recv().is_err());
    Ok(())
}

#[test]
fn last_byte_is_not_a_receipt_and_cannot_outlive_the_original() -> Result<()> {
    for change in ["delete", "cancel", "digest", "disabled", "none"] {
        let (_dir, mut s, lines) = stream(8)?;
        let request = json!({"op":"download","id":1,"download_id":"first","room":0,"project":0});
        s.start_download(&request)?;
        for _ in 0..6 {
            s.pump_downloads();
        }
        let frames = read(&lines, "download_check")?;
        let mut check = frames.last().unwrap().clone();
        assert_eq!(check["sha256"], store::sha256_hex(&contents(&frames)?));
        assert!(s.pump_downloads().is_none() && lines.try_recv().is_err());
        check["op"] = json!("download_verified");
        match change {
            "delete" => s.db.discard(1)?,
            "cancel" => {
                s.finish_download(&json!({"op":"cancel_download","download_id":"first"}))?
            }
            "digest" => check["sha256"] = json!("0".repeat(64)),
            "disabled" => {
                s.db.db
                    .execute("DELETE FROM devices WHERE id='phone'", [])?;
            }
            _ => {}
        }
        if change == "cancel" {
            assert!(s.finish_download(&check).is_err() && lines.try_recv().is_err());
            continue;
        }
        s.finish_download(&check)?;
        assert_eq!(
            read(&lines, "transferred")?[0]["failed"],
            change != "none",
            "{change}"
        );
        assert!(s.finish_download(&check).is_err());
        assert!(s.views[&1].download.is_none() && lines.try_recv().is_err());
    }
    Ok(())
}

#[test]
fn resume_without_stored_digest_rehashes_prefix_and_checks_context() -> Result<()> {
    let (_dir, mut s, lines) = stream(8)?;
    let mut request = json!({"op":"download","id":1,"download_id":"first","room":0,"project":0});
    s.start_download(&request)?;
    s.pump_downloads();
    let first = read(&lines, "part")?.remove(0);
    let cancel = json!({"op":"cancel_download","download_id":"first"});
    s.finish_download(&cancel)?;
    assert!(s.pump_downloads().is_none() && lines.try_recv().is_err());
    request["offset"] = json!(48 * 1024);
    request["stamp"] = first["stamp"].clone();
    request["download_id"] = json!("second");
    s.start_download(&request)?;
    s.finish_download(&cancel)?; // stale cancellation
    for _ in 0..6 {
        s.pump_downloads();
    }
    let frames = read(&lines, "download_check")?;
    assert_eq!(contents(&frames)?.len(), 144 * 1024);
    assert_eq!(
        frames.last().unwrap()["sha256"],
        store::sha256_hex(&vec![1; 192 * 1024])
    );
    s.finish_download(&json!({"op":"cancel_download","download_id":"second"}))?;
    s.db.db
        .execute("DELETE FROM drafts_owner WHERE asset=1", [])?;
    for change in ["device", "version", "project", "room", "length"] {
        let mut wrong = request.clone();
        match change {
            "device" => s.views.get_mut(&1).unwrap().device = "desk".into(),
            "version" => wrong["stamp"] = json!("f".repeat(64)),
            "project" => wrong["project"] = json!(2),
            "room" => wrong["room"] = json!(7),
            _ => wrong["offset"] = json!(999999),
        }
        s.select(1);
        s.start_download(&wrong)?;
        s.pump_downloads();
        s.pump_downloads();
        let rejected = read(&lines, "transferred")?;
        assert_eq!(rejected[0]["event"], "upload_failed", "{change}");
        assert_eq!(rejected[1]["failed"], true);
        s.views.get_mut(&1).unwrap().device = "phone".into();
    }
    Ok(())
}

#[test]
fn schedule_never_reads_staging_bytes_or_crosses_project_or_room() -> Result<()> {
    let (_dir, mut s, lines) = stream(2)?;
    for change in ["project=1", "project=0,room=7", "room=0,kind='loading'"] {
        s.db.db
            .execute(&format!("UPDATE assets SET {change} WHERE id=1"), [])?;
        s.start_download(&json!({"op":"download","id":1}))?;
        s.pump_downloads();
        assert!(s.pump_downloads().is_none());
        let events = read(&lines, "transferred")?;
        assert_eq!(events.len(), 2);
        assert_eq!(events[0]["event"], "upload_failed");
        assert_eq!(events[1]["failed"], true);
    }
    Ok(())
}

fn resume_edition(
    s: &mut Session,
    lines: &Receiver<String>,
    mut request: Value,
    expected: &[u8],
) -> Result<()> {
    request["room"] = json!(s.db.active);
    request["project"] = json!(s.db.project);
    request["download_id"] = json!("before");
    s.start_download(&request)?;
    s.pump_downloads();
    let first = read(lines, "part")?;
    let mut body = contents(&first)?;
    s.finish_download(&json!({"op":"cancel_download","download_id":"before"}))?;
    request["download_id"] = json!("after");
    request["offset"] = json!(body.len());
    request["cursor"] = first[0]["cursor"].clone();
    request["stamp"] = first[0]["stamp"].clone();
    s.start_download(&request)?;
    for _ in 0..=expected.len() / (48 * 1024) + 1 {
        s.pump_downloads();
        let v: Value = serde_json::from_str(&lines.recv_timeout(Duration::from_secs(1))?)?;
        if v["event"] == "download_check" {
            ensure!(body == expected && v["sha256"] == store::sha256_hex(expected));
            request["op"] = json!("download_verified");
            request["sha256"] = v["sha256"].clone();
            s.finish_download(&request)?;
            ensure!(read(lines, "transferred")?[0]["failed"] == false);
            return Ok(());
        }
        ensure!(v["event"] == "part" && v["offset"] == body.len());
        body.extend(contents(&[v])?);
    }
    bail!("missing receipt")
}

#[test]
fn archive_download_uses_current_revision_and_cancels_on_removal() -> Result<()> {
    let (_dir, mut s, lines) = stream(4)?;
    let data = vec![9u8; 60000];
    let digest = store::sha256_hex(&data);
    s.db.db.execute_batch(
        "INSERT INTO old_packs(id,device,sha,phase) VALUES(1,'phone','pack','ready');
         INSERT INTO old_heads VALUES(1,1);",
    )?;
    s.db.db.execute(
        "INSERT INTO old_data VALUES
        (1,1,'s','file','f','r','','',0,1,'test','','','','','','','',?,60000,0)",
        [&digest],
    )?;
    s.db.db
        .execute("INSERT INTO old_bytes VALUES(?,0,?)", params![digest, data])?;
    let request = json!({"op":"archive_save","id":1});
    s.start_download(&request)?;
    for _ in 0..3 {
        s.pump_downloads();
    }
    assert_eq!(contents(&read(&lines, "transferred")?)?, data);
    resume_edition(&mut s, &lines, request.clone(), &data)?;
    s.start_download(&request)?;
    s.pump_downloads();
    s.db.db.execute("DELETE FROM old_heads WHERE id=1", [])?;
    for _ in 0..2 {
        s.pump_downloads();
    }
    let events = read(&lines, "transferred")?;
    assert_eq!(events.len(), 3);
    assert_eq!(events[1]["event"], "upload_failed");
    assert_eq!(events[2]["failed"], true);
    Ok(())
}

#[test]
fn printable_edition_keeps_its_hash_and_access_until_the_terminal() -> Result<()> {
    let (_dir, mut s, lines) = stream(4)?;
    s.db.db.execute_batch(
        "INSERT INTO rooms(id,remote,title) VALUES(1,'room','讲义');
         INSERT INTO turns(seq,room,prompt,state) VALUES(1,1,'整理考场资料，方便我接着修改','running');"
    )?;
    documents::call(
        &s.db.db,
        1,
        1,
        &json!({"action":"create","title":"成像",
        "quote":"整理考场资料","max_pages":2,"edits":[{"kind":"text","text":"光学讲义"}]}),
    )?;
    let page = documents::call(&s.db.db, 1, 1, &json!({"action":"read","doc":1}))?;
    assert_eq!(page["version"], 1);
    let publication = documents::call(
        &s.db.db,
        1,
        1,
        &json!({"action":"publish","doc":1,"base":1}),
    )?;
    assert_eq!(publication["published"], true);
    let sha: String = s.db.db.query_row(
        "SELECT sha FROM document_prints WHERE doc=1 AND version=1",
        [],
        |r| r.get(0),
    )?;
    s.views.get_mut(&1).unwrap().active = 1;
    s.select(1);
    let request = json!({"op":"document_save","room":1,"doc":1,"version":1,"sha":sha});
    s.start_download(&request)?;
    for _ in 0..4 {
        s.pump_downloads();
    }
    let bytes = contents(&read(&lines, "transferred")?)?;
    assert_eq!(store::sha256_hex(&bytes), sha);
    resume_edition(&mut s, &lines, request.clone(), &bytes)?;
    s.start_download(&request)?;
    s.pump_downloads();
    s.db.db
        .execute("DELETE FROM document_prints WHERE doc=1", [])?;
    s.pump_downloads();
    s.pump_downloads();
    let events = read(&lines, "transferred")?;
    assert_eq!(events.last().unwrap()["failed"], true);
    Ok(())
}

#[test]
fn disabled_or_disconnected_view_releases_its_stream() -> Result<()> {
    let (_dir, mut s, lines) = stream(3)?;
    let request = json!({"op":"download","id":1});
    s.start_download(&request)?;
    s.pump_downloads();
    read(&lines, "part")?;
    s.toggle_peer("phone", true)?;
    assert!(s.pump_downloads().is_none());
    assert_eq!(read(&lines, "revoked")?.len(), 1);
    assert!(matches!(
        lines.try_recv(),
        Err(mpsc::TryRecvError::Disconnected)
    ));
    let (_dir, mut s, lines) = stream(1)?;
    s.start_download(&request)?;
    drop(lines);
    assert!(s.pump_downloads().is_none());
    assert!(s.views[&1].out.is_none() && s.views[&1].download.is_none());
    Ok(())
}

#[test]
fn one_slow_writer_does_not_use_control_slots_and_eof_is_retried_only_once() -> Result<()> {
    use std::sync::atomic::Ordering;
    let (_dir, mut s, lines) = stream(2)?;
    let window = download::Window::default();
    s.views.get_mut(&1).unwrap().window = Some(window.clone());
    s.start_download(&json!({"op":"download","id":1}))?;
    for _ in 0..40 {
        s.pump_downloads();
    }
    s.emit(1, json!({"event":"control"}));
    let first = read(&lines, "control")?;
    assert_eq!(first.len(), 2);
    let mut body = contents(&first)?;
    for _ in 1..4 {
        window.store(false, Ordering::Release);
        s.pump_downloads();
        body.extend(contents(&read(&lines, "part")?)?);
    }
    assert_eq!(body, vec![1; 192 * 1024]);
    for _ in 0..2 {
        s.emit(1, json!({"event":"control"}));
    }
    window.store(false, Ordering::Release);
    s.pump_downloads();
    assert_eq!(lines.try_iter().count(), 2);
    window.store(false, Ordering::Release);
    assert!(s.pump_downloads().is_none());
    let end = read(&lines, "transferred")?;
    assert_eq!(end.len(), 1);
    assert_eq!(end[0]["failed"], false);
    assert!(s.pump_downloads().is_none() && lines.try_recv().is_err());
    Ok(())
}
