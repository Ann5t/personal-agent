#[cfg(test)]
use anyhow::Context;
use anyhow::{Result, ensure};
use std::{
    path::PathBuf,
    sync::{Mutex, OnceLock},
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
static HOME: OnceLock<PathBuf> = OnceLock::new();
type Sender = tokio::sync::mpsc::UnboundedSender<Value>;
static LINK: Mutex<Option<Sender>> = Mutex::new(None);
static READER: std::sync::LazyLock<Mutex<resume::Reader>> =
    std::sync::LazyLock::new(Default::default);
// A sender can outlive a server disconnect while the UI is paused.
// The notification fallback must check recent input from the transport.
static LAST_FRAME: Mutex<Option<std::time::Instant>> = Mutex::new(None);
// A wake belongs to the connection that saw the old network. A stored
// Notify permit could tear down the *next*, already healthy, connection.
static ROUTE: std::sync::LazyLock<tokio::sync::watch::Sender<()>> =
    std::sync::LazyLock::new(|| tokio::sync::watch::channel(()).0);
const RETRY: Duration = Duration::from_secs(2);

fn stale_link() -> bool {
    !paused_view::recent(*LAST_FRAME.lock().unwrap(), std::time::Instant::now())
}

fn resume_connection() {
    if Native::DELIVERY == Delivery::System && stale_link() {
        ROUTE.send_replace(());
    }
}

// Established links get an immediate retry. Failed handshakes or a
// server which accepts and immediately drops us still have a backoff.
async fn reconnect_after(lifetime: Option<Duration>, wake: &mut tokio::sync::watch::Receiver<()>) {
    if lifetime.is_some_and(|d| d >= RETRY) {
        return;
    }
    let _ = tokio::time::timeout(RETRY, wake.changed()).await;
}

fn direct_mode() -> bool {
    !Native::stdio()
}
fn write(mut v: Value) -> bool {
    if !direct_mode() {
        let mut w = io::stdout().lock();
        return writeln!(w, "{v}").and_then(|_| w.flush()).is_ok();
    }
    if v["op"] == "draft" {
        return true;
    }
    let guard = LINK.lock().unwrap();
    let Some(tx) = guard.as_ref() else {
        return false;
    };
    if matches!(v["op"].as_str(), Some("send" | "queue" | "steer")) {
        v["key"] = json!(uuid::Uuid::new_v4().simple().to_string());
        let pending = json!({"key":v["key"],"room":v["id"],"project":v["project"],"text":v["text"],"executor":v["executor"],"local_context":v["local_context"]});
        // Mark this exact edition before sending. Any edit, including an
        // identical retype, replaces it with a fresh, unsubmitted draft.
        let name = format!("draft-{}-{}", v["project"], v["id"]);
        let draft = json!([v["text"], v["executor"], v["local_context"], v["key"]]);
        if persist(&name, &draft)
            .and_then(|_| persist("pending", &pending))
            .is_err()
        {
            return false;
        }
    }
    tx.send(v).is_ok()
}
fn remember_position(bookmark: Value, connected: bool, save: impl FnOnce(&Value)) {
    let position = json!({"id":bookmark["id"],"bookmark":bookmark["offset"],
        "anchor":bookmark["anchor"],"ratio":bookmark["ratio"]});
    // Match accepted: LINK before READER. Keep the reader locked through
    // persistence so a concurrent receipt cannot save an older snapshot last.
    let link = LINK.lock().unwrap();
    let mut reader = READER.lock().unwrap();
    let sent = connected && link.as_ref().is_some_and(|tx| tx.send(bookmark).is_ok());
    drop(link);
    save(reader.moved(position, sent));
}

#[test]
fn scrolling_and_matching_receipts_do_not_block_reconnect() {
    use std::sync::{Arc, Barrier};
    let room = json!(7);
    READER
        .lock()
        .unwrap()
        .received(&json!({"active":room,"bookmark":0}));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    *LINK.lock().unwrap() = Some(tx);
    let (done, wait) = mpsc::channel();
    let gate = Arc::new(Barrier::new(2));
    const COUNT: i64 = 1024;
    let scroll = {
        let gate = gate.clone();
        let done = done.clone();
        std::thread::spawn(move || {
            for offset in 1..=COUNT {
                let bookmark =
                    json!({"op":"bookmark","id":7,"offset":offset,"anchor":"2/1","ratio":0.4});
                gate.wait();
                remember_position(bookmark, true, |pos| assert_eq!(pos["bookmark"], offset));
                gate.wait();
            }
            done.send(()).unwrap();
        })
    };
    let receipts = std::thread::spawn(move || {
        for _ in 1..=COUNT {
            let guard = LINK.lock().unwrap();
            gate.wait();
            std::thread::yield_now();
            assert_eq!(
                READER.lock().unwrap().accepted(&json!(7)).unwrap()["bookmark"],
                -1
            );
            drop(guard);
            gate.wait();
        }
        done.send(()).unwrap();
    });
    for _ in 0..2 {
        wait.recv_timeout(Duration::from_secs(5))
            .expect("bookmark and accepted deadlocked");
    }
    scroll.join().unwrap();
    receipts.join().unwrap();
    *LINK.lock().unwrap() = None;
    for offset in 1..=COUNT {
        assert_eq!(rx.try_recv().unwrap()["offset"], offset);
    }
    assert!(rx.try_recv().is_err());
    remember_position(json!({"op":"bookmark","id":7,"offset":123}), true, |pos| {
        assert_eq!(pos["base"]["bookmark"], COUNT);
    });
    let mut reader = READER.lock().unwrap();
    assert_eq!(reader.hint(&room).unwrap()["bookmark"], 123);
    *reader = resume::Reader::default();
}

fn snapshot(name: &str) -> PathBuf {
    if matches!(name, "appearance" | "notifications") {
        HOME.get().unwrap().join(name)
    } else {
        profiles::home().join(name)
    }
}
fn persist(name: &str, v: &Value) -> io::Result<()> {
    let path = snapshot(name);
    profiles::save(path.parent().unwrap(), name, v)
}
fn store_snapshot(name: &str, v: &Value) {
    if persist(name, v).is_err() {
        eprintln!("local snapshot unavailable")
    }
}
fn cached(name: &str) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(snapshot(name)).ok()?).ok()
}
// Only compare complete, server-supplied room lists. A filtered search response
// must never be interpreted as deleted data. Do not remove a new-chat draft (id=0).
fn reconcile_local(root: &std::path::Path, old: &Value, new: &Value) {
    let (Some(before), Some(after)) = (old["rooms"].as_array(), new["rooms"].as_array()) else {
        return;
    };
    let routes: std::collections::HashMap<i64, i64> = after
        .iter()
        .filter_map(|r| Some((r["id"].as_i64()?, r["project"].as_i64()?)))
        .collect();
    if after.len() != routes.len() {
        return;
    }
    for row in before {
        let (Some(room), Some(scope)) = (
            row["id"].as_i64().filter(|r| *r > 0),
            row["project"].as_i64(),
        ) else {
            continue;
        };
        let file = root.join(format!("draft-{scope}-{room}"));
        match routes.get(&room) {
            Some(to) if *to != scope => {
                let dest = root.join(format!("draft-{to}-{room}"));
                if !dest.exists() && std::fs::rename(&file, &dest).is_ok() {
                    caret::moved(&file, &dest);
                }
            }
            None => {
                let _ = std::fs::remove_file(&file);
                let _ = std::fs::remove_file(file.with_extension("tmp"));
                caret::clear(&file);
                margin::purge(root, room);
                receipts::clear(root, &json!({"room":room}));
                for (name, field) in [
                    ("pending", "room"),
                    ("position", "id"),
                    ("recent", "active"),
                ] {
                    let path = root.join(name);
                    if let Ok(b) = std::fs::read(&path)
                        && let Ok(v) = serde_json::from_slice::<Value>(&b)
                        && v[field] == room
                    {
                        let _ = std::fs::remove_file(path);
                    }
                }
            }
            _ => (),
        }
    }
}
fn offline_file(ui: &Chat) -> PathBuf {
    snapshot(&format!("draft-{}-{}", ui.get_project(), ui.get_active()))
}
// One atomic record keeps the exact text, executor and scope together.
fn encode_draft(text: &str, target: &str, only_here: bool) -> String {
    json!([text, target, only_here, null]).to_string()
}
type LocalDraft = (String, String, bool, Option<String>);
fn read_draft(file: &std::path::Path) -> io::Result<(String, String, bool)> {
    let (text, target, only_here, _): LocalDraft = serde_json::from_slice(&std::fs::read(file)?)?;
    Ok((text, target, only_here))
}

// Under LINK, retire the submitted edition before forgetting its receipt.
// If cleanup fails, keep pending so a later attach can query the same key.
fn retire_draft(root: &std::path::Path, submitted: &Value) -> io::Result<()> {
    let file = root.join(format!(
        "draft-{}-{}",
        submitted["project"], submitted["room"]
    ));
    let bytes = match std::fs::read(&file) {
        Ok(data) => data,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let (_, _, _, key): LocalDraft = serde_json::from_slice(&bytes)?;
    if key.is_some() && key.as_deref() == submitted["key"].as_str() {
        std::fs::remove_file(&file)?;
        caret::clear(&file);
    }
    Ok(())
}
// A receipt belongs to the editor that submitted the message. A later draft
// can differ from the file on disk if the device ran out of space.
fn acknowledge_draft(
    root: &std::path::Path,
    submitted: &Value,
    project: i32,
    room: i32,
    draft: &str,
    target: &str,
    only_here: bool,
) -> bool {
    let (Some(source), Some(sent)) = (submitted["room"].as_i64(), submitted["text"].as_str())
    else {
        return false;
    };
    let Some(scope) = submitted["project"].as_i64() else {
        return false;
    };
    let current = source == i64::from(room) && (source != 0 || scope == i64::from(project));
    let file = root.join(format!("draft-{scope}-{source}"));
    let original = submitted["executor"].as_str().unwrap_or("");
    let scoped = submitted["local_context"] == true;
    // The UI may have saved a new edition after the transport queued this event.
    current
        && draft == sent
        && original == target
        && scoped == only_here
        && matches!(file.try_exists(), Ok(false))
}
fn save_offline(ui: &Chat, text: &str) {
    let _guard = LINK.lock().unwrap();
    let path = offline_file(ui);
    let tmp = path.with_extension("tmp");
    let failed = std::fs::write(
        &tmp,
        encode_draft(text, &ui.get_compute_target(), ui.get_only_here()),
    )
    .and_then(|_| std::fs::rename(tmp, path))
    .is_err();
    if !failed && text.is_empty() {
        caret::clear(&offline_file(ui));
    }
    ui.set_draft_unsaved(failed);
}
use pairing::input as pairing_input;
#[cfg(any(test, not(target_env = "ohos")))]
use pairing::invitation;
fn prepare_profile(root: &std::path::Path) -> io::Result<()> {
    let mut dir = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        dir.mode(0o700);
    }
    dir.recursive(true).create(root)?;
    // Pairing consumes a one-time invitation. Test the same directory used by
    // persist() before contacting the server, including a read-only mount.
    tempfile::NamedTempFile::new_in(root)?.close()
}

fn start_direct(ui: &Chat, events: mpsc::SyncSender<Value>) {
    if HOME.get().is_none()
        && let Some(base) = Native::data_dir()
    {
        let _ = HOME.set(profiles::preview(base));
    }
    let Some(root) = HOME.get() else {
        ui.set_storage_error("这台设备没有提供应用存储位置。请检查应用权限后重试。".into());
        return;
    };
    if let Err(e) = prepare_profile(root) {
        let message = match e.kind() {
            io::ErrorKind::PermissionDenied => "无法写入本机数据目录。请检查写入权限后重试。",
            io::ErrorKind::StorageFull => "本机存储空间已满。请腾出空间后重试。",
            _ => "暂时无法保存配对和草稿。请检查本机存储位置后重试。",
        };
        ui.set_storage_error(message.into());
        return;
    }
    let (mut ids, profile) = match profiles::load(ui, root) {
        Ok(saved) => saved,
        Err(error) => {
            let message = match error.kind() {
                io::ErrorKind::InvalidData => {
                    "连接资料损坏或属于其他预览版。请换用当前版本的资料或空目录重试，原配对与草稿未覆盖。"
                }
                _ => "无法读取本机连接。请检查存储和文件权限，原配对与草稿未覆盖。",
            };
            ui.set_storage_error(message.into());
            return;
        }
    };
    ui.set_storage_error("".into());
    diagnostics::init(root);
    attention::install(ui);
    settings::load(ui);
    ui.set_pairing(profile.is_none());
    ui.set_opening_reply(profile.is_some() && attention::pending().is_some());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    Native::invitations(ui);
    #[cfg(not(pa_mobile))]
    local_setup::install(ui, profile.as_ref());
    let select = tx.clone();
    ui.on_choose_server(move |i| {
        let _ = select.send(profiles::Request::Saved(i as usize));
    });
    ui.on_pair(move |s| {
        let _ = tx.send(profiles::Request::Invite(s.to_string()));
    });
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async move {
            let (saved, first) = if let Some(p) = profile {
                replay(&events);
                (p, None)
            } else {
                loop {
                    let Some(profiles::Request::Invite(input)) = rx.recv().await else {
                        return;
                    };
                    match register(root, &ids, &input).await {
                        Ok((id, p, socket)) => {
                            profiles::activate(&id);
                            ids.push(id);
                            let _ = events.send(json!({"event":"paired"}));
                            break (p, Some(socket));
                        }
                        Err(error) => {
                            let _ = events.send(pair_error(error));
                        }
                    }
                }
            };
            // A failed invitation must not disconnect the old session. Only
            // one transport can publish events or receive user commands.
            let switched = tokio::select! {
                _ = run_connection(saved, first, &events) => false,
                changed = change_server(root, ids, &mut rx, &events) => changed,
            };
            clear_link();
            if !switched {
                return;
            }
            Native::revoke_notifications();
            // This is the last item from the old transport. The UI consumes
            // earlier receipts against the old profile before starting anew.
            let _ = events.send(json!({"event":"client_profile_changed"}));
        });
    });
}

fn replay(events: &mpsc::SyncSender<Value>) {
    if let Some(mut h) = cached("recent") {
        h["reattach"] = json!(true);
        READER.lock().unwrap().load(&mut h, cached("position"));
        let current = h["active"].clone();
        let _ = events.send(h);
        if let Some(mut index) = cached("recent-index")
            && index["active"] == current
        {
            index["passive"] = Value::Null;
            index["offline"] = json!(true);
            let _ = events.send(index);
        }
        let _ = events.send(json!({"event":"mobile_offline"}));
    }
}

// A rejected QR/file cannot be edited. Keep a mistyped code or a retryable
// connection intact so a network interruption never discards a valid invitation.
fn pair_error(error: anyhow::Error) -> Value {
    let replace = matches!(
        error.downcast_ref::<PairFailure>(),
        Some(PairFailure::Denied)
    );
    json!({"event":"pair_error","text":error.to_string(),"replace_invite":replace})
}

async fn authenticate(input: &str) -> Result<(Value, Secure)> {
    let mut info = pairing_input(input)?;
    let using_code = info.get("short").is_some();
    let started = std::time::Instant::now();
    let socket =
        connect_pair(&mut info)
            .await
            .map_err(|err| match err.downcast::<PairFailure>() {
                Ok(PairFailure::Denied) if using_code => {
                    anyhow::anyhow!("连接码不正确或已失效，请核对或重新生成。")
                }
                Ok(failure) => failure.into(),
                Err(_) => anyhow::anyhow!("未连上服务端，请检查地址和网络后重试。"),
            })?;
    diagnostics::record(
        "paired",
        None,
        None,
        Some(started.elapsed().as_millis() as u64),
        None,
    );
    info.as_object_mut().unwrap().remove("invite");
    Ok((info, socket))
}

async fn register(
    base: &std::path::Path,
    ids: &[String],
    input: &str,
) -> Result<(String, Value, Secure)> {
    let (id, dir) = profiles::prepare(base)
        .map_err(|_| anyhow::anyhow!("本机无法保存配对，请检查存储后重试。"))?;
    let (mut info, socket) = authenticate(input).await?;
    profiles::save_connection(dir.path(), &mut info)
        .and_then(|()| profiles::select(base, ids, &id))
        .map_err(|_| anyhow::anyhow!("未能保存配对。请检查存储，重开应用后换一份新邀请。"))?;
    let _ = dir.keep();
    Ok((id, info, socket))
}

async fn change_server(
    base: &std::path::Path,
    ids: Vec<String>,
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<profiles::Request>,
    events: &mpsc::SyncSender<Value>,
) -> bool {
    while let Some(request) = rx.recv().await {
        let result: Result<()> = async {
            let storage =
                || anyhow::anyhow!("无法保存新连接。请检查存储或重开应用，原连接已保留。");
            match request {
                profiles::Request::Invite(input) => {
                    register(base, &ids, &input).await?;
                }
                profiles::Request::Saved(n) => {
                    let id = ids.get(n).filter(|_| n != 0).ok_or_else(storage)?;
                    profiles::select(base, &ids, id).map_err(|_| storage())?;
                }
            }
            Ok(())
        }
        .await;
        match result {
            Ok(()) => return true,
            Err(error) => {
                let _ = events.send(pair_error(error));
            }
        }
    }
    // The window was closed without selecting another profile.
    false
}

fn clear_link() {
    *LINK.lock().unwrap() = None;
    *LAST_FRAME.lock().unwrap() = None;
}

async fn run_connection(
    mut profile: Value,
    mut first: Option<Secure>,
    events: &mpsc::SyncSender<Value>,
) {
    loop {
        if first.is_none() {
            Native::wait_before_connect().await;
        }
        let mut wake = ROUTE.subscribe();
        let mut lifetime = None;
        let start = std::time::Instant::now();
        let previous=profile.clone();
        let socket = match first.take() {
            Some(socket) => Ok(socket),
            None => {
                #[cfg(not(pa_mobile))]
                if let Some(local)=local_setup::loopback_address(&profile){
                    profile["address"]=json!(local);
                }
                // A stale socket can still be waiting for the first handshake
                // byte. Only retry an existing grant, never a one-use invite.
                tokio::select! {
                    _ = wake.changed() => continue,
                    result = connect_pair(&mut profile) => result,
                }
            },
        };
        match socket {
            Ok(socket) => {
                if previous!=profile && let Some(base)=HOME.get(){
                    let saved=profiles::remember_addresses(base,&profiles::current(),&profile).is_ok();
                    let _=events.send(json!({"event":"connection_updated","saved":saved}));
                }
                diagnostics::record(
                    "connected",
                    None,
                    None,
                    Some(start.elapsed().as_millis() as u64),
                    None,
                );
                let mut view = paused_view::PausedView::default();
                let online = std::time::Instant::now();
                let revoked = matches!(
                    exchange(socket, events, &mut view, wake.clone()).await,
                    Ok(true)
                );
                lifetime = Some(online.elapsed());
                clear_link();
                if revoked {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    continue;
                }
                if view.flush(events).is_err() {
                    break;
                }
            }
            Err(err) => {
                profile=previous;
                if let Some(failure) = err.downcast_ref::<PairFailure>() {
                    let text = match failure {
                        PairFailure::Version => secure_channel::DIFFERENT_PREVIEW,
                        PairFailure::Changed => "服务端证书变了，未发送凭据。请先核实服务端身份。",
                        PairFailure::Denied => "原配对已失效，请在服务端检查设备授权。",
                    };
                    if events
                        .send(json!({"event":"mobile_offline","reason":text}))
                        .is_err()
                    {
                        break;
                    }
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    continue;
                }
            }
        }
        diagnostics::record("offline", None, None, None, None);
        if events.send(json!({"event":"mobile_offline"})).is_err() {
            break;
        }
        reconnect_after(lifetime, &mut wake).await;
    }
}

#[path = "../../pairing.rs"]
mod secure_channel;
use secure_channel::{PairFailure, Secure};
async fn connect_pair(info: &mut Value) -> Result<Secure> {
    secure_channel::connect(info, false).await
}
async fn exchange(
    socket: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    events: &mpsc::SyncSender<Value>,
    view: &mut paused_view::PausedView,
    mut wake: tokio::sync::watch::Receiver<()>,
) -> Result<bool> {
    let (read, mut out) = tokio::io::split(socket);
    let mut lines = BufReader::new(read).lines();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let prior = cached("recent").unwrap_or_default();
    let mut known_routes = cached("recent-index").unwrap_or_default();
    let pending = cached("pending").unwrap_or_default();
    let resume = READER.lock().unwrap().hint(&prior["active"]);
    tx.send(json!({"op":"attach","result_notice":attention::notice(),"activation":attention::pending(),"foreground":attention::front(),"background":attention::enabled(),"platform":platform::OS,"client":platform::DEVICE,"id":prior["active"],"project":prior["project"],"pending":pending["key"],"resume":resume}))?;
    *LINK.lock().unwrap() = Some(tx.clone());
    // Focus may have changed during the TLS connection.
    tx.send(
        json!({"op":"presence","foreground":attention::front(),"background":attention::enabled()}),
    )?;
    let mut initial = true;
    let profile = profiles::home();
    let mut choices = std::collections::HashMap::new();
    let mut deferred = std::collections::BTreeMap::<i64, Value>::new();
    let mut dispatch: Option<(String, std::time::Instant)> = None;
    let mut last = tokio::time::Instant::now();
    let mut check = tokio::time::interval(Duration::from_secs(5));
    loop {
        tokio::select! {
            // The retry loop owns a separate receiver, so this event also skips its wait.
            _=wake.changed()=>break,
            _=check.tick()=>{
                if choices.values().any(|start:&std::time::Instant|start.elapsed()>check.period()*2){break;}
                ensure!(last.elapsed()<paused_view::LINK_TIMEOUT,"offline");
                // A one-way outage may still deliver pings. Reattach with the
                // original key after one full check interval, never replay it.
                if dispatch.as_ref().is_some_and(|(_,start)| start.elapsed() >= check.period()) {
                    break;
                }
            }
            Some(v)=rx.recv()=>{
                if v["op"]=="work" && let Some(key)=v["key"].as_str(){
                    choices.insert(key.to_owned(),std::time::Instant::now());
                }
                if let Some(key)=v["key"].as_str() && matches!(v["op"].as_str(),Some("send"|"queue"|"steer")){
                    dispatch=Some((key.to_owned(),std::time::Instant::now()));
                    diagnostics::record("submit",Some(key),None,None,None);
                }
                if v["op"] == "presence" && v["foreground"] == true {
                    view.flush(events)?;
                }
                // Abandon a partial frame with the old connection. A submit
                // remains pending and the next attach only asks for its receipt.
                tokio::select! {
                    _ = wake.changed() => break,
                    result = tokio::time::timeout(Duration::from_secs(20),async{
                        out.write_all(format!("{v}\n").as_bytes()).await?;out.flush().await
                    }) => result??,
                }
            }
            line=lines.next_line()=>{
                let Some(line)=line? else {break};
                last=tokio::time::Instant::now();
                let mut v:Value=serde_json::from_str(&line)?;
                if Native::DELIVERY == Delivery::System {
                    *LAST_FRAME.lock().unwrap() = Some(std::time::Instant::now());
                }
                match v["event"].as_str(){
                    // The UI accepts these lifecycle events only from this client.
                    Some("client_profile_changed" | "paired" | "pair_error") => continue,
                    Some("ping")=>{tx.send(json!({"op":"pong"}))?;continue}
                    Some("attention") if Native::DELIVERY==Delivery::System && !attention::front()=>{
                        attention::remember_notice(&v);
                        Native::background_message(&v);continue;
                    }
                    Some("revoked")=>{
                        Native::revoke_notifications();
                        *READER.lock().unwrap() = resume::Reader::default();
                        for name in ["recent","recent-index","position"]{let _=std::fs::remove_file(snapshot(name));}
                        events.send(v)?;
                        return Ok(true)
                    }
                    Some("notice")=>{
                        if dispatch.as_ref().is_some_and(|(key,_)|
                            v["request"]==key.as_str() || v["rejected"]==key.as_str()) {
                            dispatch=None;
                        }
                        if v["rejected"].is_string() {
                            diagnostics::record("rejected",v["rejected"].as_str(),None,None,None);
                            // An explicit rejection applies to just this submit,
                            // never to the unsent text or a later pending action.
                            let _guard=LINK.lock().unwrap();
                            if cached("pending").is_some_and(|p|p["key"]==v["rejected"]) {
                                let _=std::fs::remove_file(snapshot("pending"));
                            }
                        }
                    }
                    Some("work_ack")=>{
                        if let Some(key)=v["key"].as_str(){choices.remove(key);}
                        follow::confirm(&profile,&v);
                        if let Some(room)=v["room"].as_i64() {
                            if v["retry_here"]==true {
                                if let Some(action)=cached(&format!("choice-{room}")).filter(|a|a["key"]==v["key"] && a["action"]=="stop"){
                                    deferred.insert(room,action);
                                }
                            }else if deferred.get(&room).is_some_and(|a|a["key"]==v["key"]) {
                                deferred.remove(&room);
                            }
                        }
                        v["retry_room"]=json!(deferred.keys().next().copied().unwrap_or(0));
                    }
                    Some("accepted")=>{
                        let _guard=LINK.lock().unwrap();
                        let ms=dispatch.take_if(|(key,_)|v["key"]==key.as_str())
                            .map(|(_,start)|start.elapsed().as_millis() as u64);
                        diagnostics::record("accepted",v["key"].as_str(),None,ms,None);
                        if let Some(p)=cached("pending") && p["key"]==v["key"]{
                            if let Some(pos) = READER.lock().unwrap().accepted(&p["room"]) {
                                store_snapshot("position", pos);
                            }
                            if retire_draft(&profile, &p).is_ok()
                                && std::fs::remove_file(profile.join("pending")).is_ok() {
                                receipts::clear(&profile, &p);
                                v["submitted"]=p;
                            } else {
                                v["preserve"]=json!(true);
                                v["cleanup_failed"]=json!(true);
                            }
                        }else{v["preserve"]=json!(true)}
                    }
                    Some("history")=>{
                        v["reattach"]=json!(initial);
                        if let Some(action)=v["active"].as_i64().and_then(|room|deferred.remove(&room)) {
                            tx.send(action)?;
                        }
                        if initial && let Some(seq)=v["generation"].as_i64()
                            && let Some(row)=v["turns"].as_array().and_then(|t|t.last()).filter(|last|last["seq"]==seq) {
                            diagnostics::tagged("attached_running",row["trace"].as_str(),Some(seq),None,None);
                        }
                        {
                            let mut reader = READER.lock().unwrap();
                            ensure!(!reader.changed_during_attach(&resume, &v), "reading position changed during attach");
                            reader.prepare(&mut v);
                            if let Some(pos) = reader.received(&v) {
                                store_snapshot("position", pos);
                            }
                        }
                        // The history precedes the index on reconnect. Make its original
                        // unsent draft available before the UI handles the new location.
                        if v["active"].as_i64().is_some_and(|id|id>0)
                            && let Some(previous)=known_routes["rooms"].as_array()
                                .and_then(|rs|rs.iter().find(|r|r["id"]==v["active"]))
                            && previous["project"]!=v["project"] {
                            reconcile_local(&profiles::home(),&json!({"rooms":[previous]}),
                                  &json!({"rooms":[{"id":v["active"],"project":v["project"]}]}));
                        }
                        let mut cached_history=v.clone();
                        if let Some(history)=cached_history.as_object_mut(){history.remove("jump");history.remove("activation");history.remove("result_detail");}
                        store_snapshot("recent",&cached_history);
                    }
                    Some("index")=>{
                        Native::reconcile_notifications(&v);
                        reconcile_local(&profiles::home(),&known_routes,&v);
                        known_routes=v.clone();
                        // Open pages and receipts belong to this live session only.
                        known_routes["open_result"]=Value::Null;
                        known_routes["result_notice"]=Value::Null;
                        if v["capabilities"]["result_pages"]==1 {
                            for r in known_routes["rooms"].as_array_mut().into_iter().flatten() {
                                if let Some(row)=r.as_object_mut() {
                                    row.remove("results");
                                    row.remove("result_next");
                                    row.remove("result_before");
                                }
                            }
                        }
                        store_snapshot("recent-index",&known_routes);
                    }
                    Some("push_registration")=>{
                        diagnostics::record(if v["ok"]==true {"push_synced"} else {"push_registration_failed"}, None,None,None,None);
                        continue;
                    }
                    Some("ready")=>{
                        if initial {
                            for action in follow::requests(&profile) {tx.send(action)?;}
                        }
                        // The first snapshot follows any matching acceptance.
                        if initial && pending["key"].is_string() &&
                            cached("pending").is_some_and(|p| p["key"]==pending["key"]) {
                            receipts::mark_unconfirmed(&profiles::home(), &pending);
                        }
                        v["initial"]=json!(initial);
                        initial=false;
                    }
                    _=>{}
                }
                view.deliver(events, cfg!(pa_mobile) && !attention::front(), v)?;
            }
        }
    }
    Ok(false)
}

#[cfg(test)]
mod recovery_tests;

#[test]
fn changing_draft_scope_survives_a_late_receipt() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let file = root.path().join("draft-3-0");
    let mut sent = json!({"room":0,"project":3,"text":"续写","executor":"desk","key":"old"});
    std::fs::write(&file, encode_draft("续写", "desk", true))?;
    retire_draft(root.path(), &sent)?;
    assert!(!acknowledge_draft(
        root.path(),
        &sent,
        3,
        0,
        "续写",
        "desk",
        true
    ));
    assert_eq!(read_draft(&file)?, ("续写".into(), "desk".into(), true));
    sent["local_context"] = json!(true);
    sent["key"] = json!("new");
    profiles::save(
        root.path(),
        "draft-3-0",
        &json!(["续写", "desk", true, "new"]),
    )?;
    retire_draft(root.path(), &sent)?;
    assert!(acknowledge_draft(
        root.path(),
        &sent,
        3,
        0,
        "续写",
        "desk",
        true
    ));
    assert!(!file.exists());
    Ok(())
}
#[test]
fn late_receipt_only_clears_its_own_unchanged_draft() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path();
    let sent = json!({"room":7,"project":2,"text":"第一条","key":"sent"});
    let file = home.join("draft-2-7");
    std::fs::write(&file, encode_draft("第二条", "", false))?;
    retire_draft(home, &sent)?;
    assert!(!acknowledge_draft(home, &sent, 2, 7, "第二条", "", false));
    assert_eq!(read_draft(&file)?.0, "第二条");
    profiles::save(home, "draft-2-7", &json!(["第一条", "", false, "sent"]))?;
    retire_draft(home, &sent)?;
    assert!(!acknowledge_draft(home, &sent, 2, 7, "尚未存盘", "", false));
    assert!(!file.exists());
    assert!(!acknowledge_draft(home, &sent, 2, 8, "第一条", "", false));
    assert!(acknowledge_draft(home, &sent, 2, 7, "第一条", "", false));
    assert!(!file.exists());
    std::fs::write(&file, encode_draft("第一条", "", false))?;
    assert!(!acknowledge_draft(home, &sent, 2, 7, "第一条", "", false));
    assert!(file.exists(), "identical edit between transport and UI");
    let new_chat = json!({"room":0,"project":2,"text":"第一条"});
    std::fs::write(home.join("draft-3-0"), encode_draft("第一条", "", false))?;
    assert!(!acknowledge_draft(
        home,
        &new_chat,
        3,
        0,
        "第一条",
        "",
        false
    ));
    assert!(!acknowledge_draft(
        home,
        &json!({"room":0,"text":"第一条"}),
        3,
        0,
        "第一条",
        "",
        false
    ));
    assert!(home.join("draft-3-0").exists());
    let file = home.join("draft-2-7");
    std::fs::write(&file, encode_draft("第一条", "desk", false))?;
    assert!(!acknowledge_draft(
        home,
        &sent,
        2,
        7,
        "第一条",
        "desk",
        false
    ));
    assert_eq!(read_draft(&file)?, ("第一条".into(), "desk".into(), false));
    let routed = json!({"room":7,"project":2,"text":"第一条","executor":"desk","key":"new"});
    profiles::save(home, "draft-2-7", &json!(["第一条", "desk", false, "new"]))?;
    retire_draft(home, &routed)?;
    assert!(acknowledge_draft(
        home,
        &routed,
        2,
        7,
        "第一条",
        "desk",
        false
    ));
    assert!(!file.exists());
    Ok(())
}
#[test]
fn profile_retry_never_overwrites_a_conflicting_file() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("客户端");
    std::fs::write(&root, "保留")?;
    assert!(prepare_profile(&root).is_err());
    assert_eq!(std::fs::read_to_string(&root)?, "保留");
    std::fs::remove_file(&root)?;
    prepare_profile(&root)?;
    assert!(root.read_dir()?.next().is_none());
    Ok(())
}

#[test]
fn invitations_require_fingerprint_and_secret() {
    let line = format!("pa1 host：38126 {} {}", "a".repeat(64), "b".repeat(32));
    let first = invitation(&line).unwrap();
    assert_eq!(first["address"], "host:38126");
    assert_ne!(first["token"], invitation(&line).unwrap()["token"]);
    assert!(invitation(&line[..line.len() - 1]).is_err());
    assert!(invitation(&line.replace('b', "z")).is_err());
}

#[cfg(test)]
mod route_test {
    use super::*;
    #[test]
    fn only_live_full_index_can_retire_an_old_draft() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let folder = root.path();
        let old = json!({"rooms":[{"id":42,"project":6},{"id":31,"project":5}]});
        let now = json!({"rooms":[{"id":42,"project":7}]});
        for name in ["draft-6-42", "draft-5-31", "draft-5-0"] {
            std::fs::write(folder.join(name), "没发完")?;
        }
        std::fs::write(folder.join("pending"), br#"{"room":31}"#)?;
        std::fs::write(folder.join("recent"), br#"{"active":42}"#)?;
        reconcile_local(folder, &old, &json!({"items":[]}));
        assert!(folder.join("draft-5-31").exists());
        reconcile_local(folder, &old, &now);
        assert_eq!(
            std::fs::read_to_string(folder.join("draft-7-42"))?,
            "没发完"
        );
        assert!(!folder.join("draft-5-31").exists() && !folder.join("pending").exists());
        assert!(folder.join("draft-5-0").exists() && folder.join("recent").exists());
        Ok(())
    }
}

#[cfg(test)]
mod pair_roundtrip {
    use super::*;

    #[test]
    fn qr_decodes_to_the_original_invitation() {
        let line = format!(
            "pa1 example.test:3210 {} {}",
            "1".repeat(64),
            "b".repeat(32)
        );
        let qr = qrcode::QrCode::new(&line).unwrap();
        let side = (qr.width() + 8) * 5;
        let mut image = rqrr::PreparedImage::prepare_from_greyscale(side, side, |x, y| {
            let (x, y) = (x / 5, y / 5);
            if x >= 4
                && y >= 4
                && x < qr.width() + 4
                && y < qr.width() + 4
                && qr[(x - 4, y - 4)] == qrcode::Color::Dark
            {
                0
            } else {
                255
            }
        });
        let (_, decoded) = image.detect_grids()[0].decode().unwrap();
        assert_eq!(decoded, line);
        assert!(invitation(&decoded).is_ok());
        assert!(invitation("https://example.test").is_err());
        assert!(pairing_input("short:localhost:0|12345678901").is_err());
    }

    // Decode exactly what the terminal renderer drew. The only network destination
    // allowed by this test is the loopback server started by the preview check.
    async fn first_phone(folder: &std::path::Path, address: &str) -> Result<()> {
        let pixels = std::fs::read(folder.join("terminal.gray"))?;
        let side = pixels.len().isqrt();
        ensure!(
            side > 0 && side * side == pixels.len(),
            "truncated terminal"
        );
        let mut image = rqrr::PreparedImage::prepare_from_greyscale(side * 5, side * 5, |x, y| {
            pixels[(y / 5) * side + x / 5]
        });
        let (_, line) = image
            .detect_grids()
            .first()
            .context("no QR detected")?
            .decode()?;
        let mut scan = invitation(&line)?;
        ensure!(
            scan["address"] == address.replace("127.0.0.1:", "phone.invalid:"),
            "wrong address"
        );
        scan["address"] = json!(address);
        let digits = std::fs::read_to_string(folder.join("terminal.code"))?;
        let mut code = pairing_input(&format!("short:{address}|{digits}"))?;
        let mut replay = invitation(&line)?;
        replay["address"] = json!(address);
        drop(connect_pair(&mut scan).await?);
        ensure!(connect_pair(&mut replay).await.is_err(), "QR used twice");
        drop(connect_pair(&mut code).await?);
        let mut again = pairing_input(&format!("short:{address}|{digits}"))?;
        ensure!(
            connect_pair(&mut again).await.is_err(),
            "manual code used twice"
        );
        Ok(())
    }

    #[test]
    #[ignore = "Requires PA_PAIR_TEST_FILE from a disposable loopback service"]
    fn invite_modes_share_one_grant() -> Result<()> {
        let line = std::fs::read_to_string(std::env::var("PA_PAIR_TEST_FILE")?)?;
        let mut owner = invitation(&line)?;
        let address = owner["address"].as_str().unwrap().to_string();
        ensure!(address.starts_with("127.0.0.1:"), "test server only");
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(async {
                if let Some(folder) = std::env::var_os("PA_TERMINAL_TEST") {
                    first_phone(std::path::Path::new(&folder), &address).await?;
                }
                let mut socket = connect_pair(&mut owner).await?;
                let commands = [
                    json!({"op":"attach","client":"desktop","platform":"windows"}),
                    json!({"op":"peers","action":"watch"}),
                    json!({"op":"peers","action":"invite","value":address}),
                ];
                for cmd in commands {
                    socket.write_all(format!("{cmd}\n").as_bytes()).await?;
                }
                socket.flush().await?;
                let mut lines = BufReader::new(socket).lines();
                let issued = tokio::time::timeout(Duration::from_secs(8), async {
                    while let Some(line) = lines.next_line().await? {
                        let event: Value = serde_json::from_str(&line)?;
                        if event["event"] == "ticket" {
                            return Ok(event);
                        }
                    }
                    anyhow::bail!("missing ticket")
                })
                .await??;
                let digits = issued["short"].as_str().context("code")?;
                let mut wrong = digits.to_owned();
                wrong.replace_range(10.., if digits.ends_with('1') { "2" } else { "1" });
                let base = tempfile::tempdir()?;
                let home = base.path();
                owner.as_object_mut().unwrap().remove("invite");
                let (initial, dir) = profiles::prepare(home)?;
                profiles::save_connection(dir.path(), &mut owner)?;
                std::fs::write(
                    dir.path().join("draft-0-0"),
                    encode_draft("原连接", "", false),
                )?;
                profiles::select(home, &[], &initial)?;
                let original = dir.keep();
                let prior = profiles::list(home)?;
                let denial = register(home, &prior, &format!("short:{address}|{wrong}"))
                    .await
                    .err()
                    .unwrap();
                assert_eq!(pair_error(denial)["replace_invite"], false);
                assert_eq!(profiles::list(home)?, prior);
                assert_eq!(profiles::for_poll(home, &prior[0])?, owner);
                let (id, mut input, socket) =
                    register(home, &prior, &format!("short:{address}|{digits}")).await?;
                drop(socket);
                assert_eq!(profiles::for_poll(home, &id)?, input);
                assert!(!profiles::selected(home, &prior[0]));
                assert!(!profiles::directory(home, &id).join("draft-0-0").exists());
                profiles::select(home, &profiles::list(home)?, &prior[0])?;
                assert_eq!(read_draft(&original.join("draft-0-0"))?.0, "原连接");
                let mut replay = pairing_input(&format!("short:{address}|{digits}"))?;
                let mut qr = invitation(issued["value"].as_str().unwrap())?;
                assert!(input["short"].is_null() && input.get("invite").is_none());
                assert!(input["pin"] == qr["pin"]);
                drop(connect_pair(&mut input).await?);
                // An accepted TCP connection without a handshake must not
                // monopolize reconnect while another paired address works.
                let stalled = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
                let mut alternate = input.clone();
                alternate["address"] = json!(stalled.local_addr()?.to_string());
                alternate["addresses"] = json!([address]);
                let connected =
                    tokio::time::timeout(Duration::from_secs(4), connect_pair(&mut alternate))
                        .await??;
                assert_eq!(alternate["address"], address);
                assert_eq!(alternate["token"], input["token"]);
                assert_eq!(alternate["pin"], input["pin"]);
                drop(connected);
                #[cfg(not(pa_mobile))]
                crate::download::tests::loopback(&mut input).await?;
                assert!(connect_pair(&mut replay).await.is_err());
                assert!(connect_pair(&mut qr).await.is_err());
                let denial = authenticate(issued["value"].as_str().unwrap())
                    .await
                    .err()
                    .unwrap();
                assert_eq!(pair_error(denial)["replace_invite"], true);
                assert_eq!(
                    pair_error(anyhow::anyhow!("offline"))["replace_invite"],
                    false
                );
                assert_eq!(
                    pair_error(PairFailure::Changed.into())["replace_invite"],
                    false
                );
                Ok(())
            })
    }
}

#[cfg(test)]
mod reconnect_tests {
    use super::*;

    #[test]
    fn a_lost_session_retries_now_and_failed_connections_back_off_until_resume() {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async {
                let (tx, mut retry) = tokio::sync::watch::channel(());
                let fast = Duration::from_millis(100);
                tokio::time::timeout(fast, reconnect_after(Some(RETRY), &mut retry))
                    .await
                    .expect("known connection");
                assert!(
                    tokio::time::timeout(
                        Duration::from_millis(10),
                        reconnect_after(None, &mut retry)
                    )
                    .await
                    .is_err()
                );
                let mut current = retry.clone();
                tx.send_replace(());
                current.changed().await.unwrap();
                tokio::time::timeout(fast, reconnect_after(None, &mut retry))
                    .await
                    .expect("an already observed network change still wakes the retry");
                assert!(!tx.subscribe().has_changed().unwrap());
            });
    }
}
