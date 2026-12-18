use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio_rustls::{
    TlsConnector,
    rustls::{self, ClientConfig, RootCertStore},
};

static HOME: OnceLock<PathBuf> = OnceLock::new();
type Sender = tokio::sync::mpsc::UnboundedSender<Value>;
static LINK: Mutex<Option<Sender>> = Mutex::new(None);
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
async fn reconnect_after(
    lifetime: Option<Duration>,
    wake: &mut tokio::sync::watch::Receiver<()>,
) {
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
        if persist("pending", &json!({"key":v["key"],"room":v["id"],"text":v["text"]})).is_err() {
            return false;
        }
    }
    tx.send(v).is_ok()
}
fn snapshot(name: &str) -> PathBuf {
    HOME.get().unwrap().join(name)
}
fn persist(name: &str, v: &Value) -> io::Result<()> {
    let mut t = tempfile::NamedTempFile::new_in(HOME.get().unwrap())?;
    serde_json::to_writer(&mut t, v)?;
    t.persist(snapshot(name))?;
    Ok(())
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
fn reconcile_local(root:&std::path::Path, old:&Value, new:&Value) {
    let (Some(before),Some(after))=(old["rooms"].as_array(),new["rooms"].as_array()) else { return; };
    let routes:std::collections::HashMap<i64,i64>=after.iter()
        .filter_map(|r|Some((r["id"].as_i64()?,r["project"].as_i64()?))).collect();
    if after.len()!=routes.len(){return;}
    for row in before {
        let (Some(room),Some(scope))=(row["id"].as_i64().filter(|r|*r>0),row["project"].as_i64())else{continue;};
        let file=root.join(format!("draft-{scope}-{room}"));
        match routes.get(&room) {
            Some(to) if *to!=scope=>{
                let dest=root.join(format!("draft-{to}-{room}"));
                if !dest.exists(){let _=std::fs::rename(&file,dest);}
            }
            None=>{
                let _=std::fs::remove_file(&file);
                let _=std::fs::remove_file(file.with_extension("tmp"));
                for (name,field) in [("pending","room"),("position","id"),("recent","active")] {
                    let path=root.join(name);
                    if let Ok(b)=std::fs::read(&path) && let Ok(v)=serde_json::from_slice::<Value>(&b)
                        && v[field]==room {let _=std::fs::remove_file(path);}
                }
            }
            _=>()
        }
    }
}
fn offline_file(ui: &Chat) -> PathBuf {
    snapshot(&format!("draft-{}-{}", ui.get_project(), ui.get_active()))
}
fn save_offline(ui: &Chat, text: &str) {
    let path = offline_file(ui);
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, text)
        .and_then(|_| std::fs::rename(tmp, path))
        .is_err()
    {
        ui.set_status("本机草稿保存失败".into());
    }
}
use pairing::{input as pairing_input, invitation};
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
    if HOME.get().is_none() && let Some(base)=Native::data_dir() {
        let _=HOME.set(base);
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
    ui.set_storage_error("".into());
    diagnostics::init(root);
    attention::install(ui);
    settings::load(ui);
    let profile = cached("connection");
    ui.set_pairing(profile.is_none());
    ui.set_opening_reply(profile.is_some() && attention::pending().is_some());
    let (tx, rx) = mpsc::channel();
    if profile.is_none() {Native::invitations(ui);}
    ui.on_pair(move |s| {
        let _ = tx.send(s.to_string());
    });
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let mut profile = profile;
        if profile.is_some() && let Some(mut h) = cached("recent") {
            h["reattach"] = json!(true);
            if let Some(pos) = cached("position")
                && pos["id"] == h["active"]
            {
                for field in ["bookmark", "anchor", "ratio"] {
                    h[field] = pos[field].clone();
                }
            }
            let current = h["active"].clone();
            let _ = events.send(h);
            if let Some(index) = cached("recent-index")
                && index["active"] == current
            {
                let mut fresh=index;fresh["passive"]=Value::Null;
                let _ = events.send(fresh);
            }
            let _ = events.send(json!({"event":"mobile_offline"}));
        }
        loop {
            if profile.is_some(){Native::wait_before_connect(&rt);}
            let first = profile.is_none();
            let info = if let Some(p) = profile.take() {
                p
            } else {
                let Ok(s) = rx.recv() else { return };
                match pairing_input(&s) {
                    Ok(p) => p,
                    Err(err) => {
                        let _ = events.send(json!({"event":"pair_error","text":err.to_string()}));
                        continue;
                    }
                }
            };
            let started = std::time::Instant::now();
            let mut info=info;
            let using_code=info.get("short").is_some();
            let mut wake = ROUTE.subscribe();
            let mut lifetime = None;
            match rt.block_on(connect_pair(&mut info)) {
                Ok(socket) => {
                    diagnostics::record(
                        if first { "paired" } else { "connected" },
                        None,
                        None,
                        Some(started.elapsed().as_millis() as u64),
                        None,
                    );
                    let mut saved = info;
                    saved.as_object_mut().unwrap().remove("invite");
                    if first && persist("connection", &saved).is_err() {
                        let _ =
                            events.send(json!({"event":"pair_error","text":"本机无法保存配对"}));
                        continue;
                    }
                    profile = Some(saved);
                    if first {
                        let _ = events.send(json!({"event":"paired"}));
                    }
                    let mut view = paused_view::PausedView::default();
                    let online = std::time::Instant::now();
                    let revoked = matches!(rt.block_on(exchange(socket, &events, &mut view, wake.clone())), Ok(true));
                    lifetime = Some(online.elapsed());
                    *LINK.lock().unwrap() = None;
                    *LAST_FRAME.lock().unwrap() = None;
                    if !revoked && view.flush(&events).is_err() { break; }
                    if revoked {
                        std::thread::sleep(Duration::from_secs(5));
                        continue;
                    }
                }
                Err(err) if first => {
                    let text=err.downcast_ref::<PairFailure>().map(|failure| match failure {
                        PairFailure::Denied if using_code => "连接码不正确或已失效，请核对或重新生成。".to_string(),
                        _ => failure.to_string(),
                    })
                        .unwrap_or_else(||"未连上服务端，请检查地址和网络后重试。".to_owned());
                    let _=events.send(json!({"event":"pair_error","text":text}));
                    continue;
                }
                Err(err) => {
                    profile = Some(info);
                    if let Some(failure)=err.downcast_ref::<PairFailure>() {
                        let text=match failure {
                            PairFailure::Changed => "服务端证书变了，未发送凭据。请先核实服务端身份。",
                            PairFailure::Denied => "原配对已失效，请在服务端检查设备授权。",
                        };
                        if events.send(json!({"event":"mobile_offline","reason":text})).is_err(){break;}
                        std::thread::sleep(Duration::from_secs(5));
                        continue;
                    }
                }
            }
            diagnostics::record("offline", None, None, None, None);
            if events.send(json!({"event":"mobile_offline"})).is_err() {
                break;
            }
            rt.block_on(reconnect_after(lifetime, &mut wake));
        }
    });
}
#[derive(Debug)]
enum PairFailure {
    Changed,
    Denied,
}
impl std::fmt::Display for PairFailure {
    fn fmt(&self, out:&mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(match self {
            Self::Changed=>"服务端身份与邀请不符。已停止连接，请核对地址和邀请。",
            Self::Denied=>"邀请无效、已使用或已过期。请换一份新邀请。",
        })
    }
}
impl std::error::Error for PairFailure {}
type Secure = tokio_rustls::client::TlsStream<tokio::net::TcpStream>;
async fn open(info: &mut Value) -> Result<Secure> {
    let mut socket =
        tokio::net::TcpStream::connect(info["address"].as_str().context("address")?).await?;
    socket.set_nodelay(true)?;
    let size = socket.read_u32().await?;
    ensure!(size <= 65536, "certificate");
    let mut cert = vec![0; size as usize];
    socket.read_exact(&mut cert).await?;
    let pin: String = Sha256::digest(&cert)
        .iter()
        .map(|v| format!("{v:02x}"))
        .collect();
    let short=info["short"].as_str().map(str::to_owned);
    if short.is_none(){ensure!(info["pin"] == pin, PairFailure::Changed);}
    let mut roots = RootCertStore::empty();
    roots.add(cert.into())?;
    #[allow(deprecated)]
    let cfg =
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_root_certificates(roots)
            .with_no_client_auth();
    let mut tls = TlsConnector::from(Arc::new(cfg))
        .connect("personal-agent.local".try_into()?, socket)
        .await?;
    if let Some(code)=short {
        use spake2::{Ed25519Group,Identity,Password,Spake2};
        use ring::hmac;
        let auth=serde_json::to_vec(&json!({"lookup":&code[..3]}))?;
        let (state,msg)=Spake2::<Ed25519Group>::start_a(&Password::new(code.as_bytes()),&Identity::new(b"pa-client-v1"),&Identity::new(pin.as_bytes()));
        tls.write_u16(auth.len().try_into()?).await?;
        tls.write_all(&auth).await?;tls.write_all(&msg).await?;tls.flush().await?;
        let mut hello=[0;33];let mut tag=[0;32];
        tls.read_exact(&mut hello).await.map_err(|_|PairFailure::Denied)?;
        tls.read_exact(&mut tag).await?;
        let shared=state.finish(&hello).map_err(|_|PairFailure::Denied)?;
        let proof=hmac::Key::new(hmac::HMAC_SHA256,&shared);
        hmac::verify(&proof,b"server",&tag).map_err(|_|PairFailure::Denied)?;
        let token=info["token"].as_str().context("token")?.as_bytes();
        tls.write_all(token).await?;tls.write_all(hmac::sign(&proof,token).as_ref()).await?;
        info.as_object_mut().unwrap().remove("short");
        info["pin"]=json!(pin);
    } else {
    let auth = serde_json::to_vec(&json!({"token":info["token"],"invite":info["invite"]}))?;
    tls.write_u16(auth.len().try_into()?).await?;
    tls.write_all(&auth).await?;
    }
    tls.flush().await?;
    ensure!(tls.read_u8().await? == 1, PairFailure::Denied);
    Ok(tls)
}
async fn connect_pair(info: &mut Value) -> Result<Secure> {
    tokio::time::timeout(Duration::from_secs(12), open(info)).await?
}
async fn exchange(
    socket: Secure,
    events: &mpsc::SyncSender<Value>,
    view: &mut paused_view::PausedView,
    mut wake: tokio::sync::watch::Receiver<()>,
) -> Result<bool> {
    let (read, mut out) = tokio::io::split(socket);
    let mut lines = BufReader::new(read).lines();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let prior = cached("recent").unwrap_or_default();
    let mut known_routes=cached("recent-index").unwrap_or_default();
    let pending = cached("pending").unwrap_or_default();
    tx.send(json!({"op":"attach","activation":attention::pending(),"foreground":attention::front(),"background":attention::enabled(),"platform":platform::OS,"client":platform::DEVICE,"id":prior["active"],"project":prior["project"],"pending":pending["key"]}))?;
    *LINK.lock().unwrap() = Some(tx.clone());
    // Focus may have changed during the TLS connection.
    tx.send(json!({"op":"presence","foreground":attention::front(),"background":attention::enabled()}))?;
    let mut initial = true;
    let mut last = tokio::time::Instant::now();
    let mut check = tokio::time::interval(Duration::from_secs(5));
    loop {
        tokio::select! {
            // The retry loop owns a separate receiver, so this event also skips its wait.
            _=wake.changed()=>break,
            _=check.tick()=>ensure!(last.elapsed()<paused_view::LINK_TIMEOUT,"offline"),
            Some(v)=rx.recv()=>{
                if v["op"] == "presence" && v["foreground"] == true {
                    view.flush(events)?;
                }
                tokio::time::timeout(Duration::from_secs(20),async{
                    out.write_all(format!("{v}\n").as_bytes()).await?;out.flush().await
                }).await??;
            }
            line=lines.next_line()=>{
                let Some(line)=line? else {break};
                last=tokio::time::Instant::now();
                let mut v:Value=serde_json::from_str(&line)?;
                if Native::DELIVERY == Delivery::System {
                    *LAST_FRAME.lock().unwrap() = Some(std::time::Instant::now());
                }
                match v["event"].as_str(){
                    Some("ping")=>{tx.send(json!({"op":"pong"}))?;continue}
                    Some("attention") if Native::DELIVERY==Delivery::System && !attention::front()=>{
                        Native::background_message(&v);continue;
                    }
                    Some("revoked")=>{
                        Native::revoke_notifications();
                        for name in ["recent","recent-index","position"]{let _=std::fs::remove_file(snapshot(name));}
                        events.send(v)?;
                        return Ok(true)
                    }
                    Some("accepted")=>{
                        diagnostics::record("accepted",v["key"].as_str(),None,None,None);
                        if let Some(p)=cached("pending") && p["key"]==v["key"]{
                            v["submitted"]=p["text"].clone();
                            let _=std::fs::remove_file(snapshot("pending"));
                        }else{v["preserve"]=json!(true)}
                    }
                    Some("history")=>{
                        v["reattach"]=json!(initial);
                        // The history precedes the index on reconnect. Make its original
                        // unsent draft available before the UI handles the new location.
                        if v["active"].as_i64().is_some_and(|id|id>0)
                            && let Some(previous)=known_routes["rooms"].as_array()
                                .and_then(|rs|rs.iter().find(|r|r["id"]==v["active"]))
                            && previous["project"]!=v["project"] {
                            reconcile_local(HOME.get().unwrap(),&json!({"rooms":[previous]}),
                                  &json!({"rooms":[{"id":v["active"],"project":v["project"]}]}));
                        }
                        let mut cached_history=v.clone();
                        if let Some(history)=cached_history.as_object_mut(){history.remove("jump");history.remove("activation");}
                        store_snapshot("recent",&cached_history);
                        if initial{let _=std::fs::remove_file(snapshot("position"));}
                    }
                    Some("index")=>{
                        Native::reconcile_notifications(&v);
                        reconcile_local(HOME.get().unwrap(),&known_routes,&v);
                        known_routes=v.clone();
                        store_snapshot("recent-index",&v);
                    }
                    Some("push_registration")=>{
                        diagnostics::record(if v["ok"]==true {"push_synced"} else {"push_registration_failed"}, None,None,None,None);
                        continue;
                    }
                    Some("ready")=>{v["initial"]=json!(initial);initial=false;v["uncertain"]=json!(cached("pending").is_some());}
                    _=>{}
                }
                view.deliver(events, cfg!(pa_mobile) && !attention::front(), v)?;
            }
        }
    }
    Ok(false)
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
        let root=tempfile::tempdir()?;
        let folder=root.path();
        let old=json!({"rooms":[{"id":42,"project":6},{"id":31,"project":5}]});
        let now=json!({"rooms":[{"id":42,"project":7}]});
        for name in ["draft-6-42","draft-5-31","draft-5-0"]{std::fs::write(folder.join(name),"没发完")?;}
        std::fs::write(folder.join("pending"),br#"{"room":31}"#)?;
        std::fs::write(folder.join("recent"),br#"{"active":42}"#)?;
        reconcile_local(folder,&old,&json!({"items":[]}));
        assert!(folder.join("draft-5-31").exists());
        reconcile_local(folder,&old,&now);
        assert_eq!(std::fs::read_to_string(folder.join("draft-7-42"))?,"没发完");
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
        let line = format!("pa1 example.test:3210 {} {}", "1".repeat(64), "b".repeat(32));
        let qr = qrcode::QrCode::new(&line).unwrap();
        let side = (qr.width()+8)*5;
        let mut image = rqrr::PreparedImage::prepare_from_greyscale(side,side,|x,y|{
            let (x,y)=(x/5,y/5);
            if x>=4 && y>=4 && x<qr.width()+4 && y<qr.width()+4 && qr[(x-4,y-4)]==qrcode::Color::Dark {0} else {255}
        });
        let (_,decoded)=image.detect_grids()[0].decode().unwrap();
        assert_eq!(decoded,line);
        assert!(invitation(&decoded).is_ok());
        assert!(invitation("https://example.test").is_err());
        assert!(pairing_input("short:localhost:0|12345678901").is_err());
    }

    #[test]
    #[ignore = "Requires PA_PAIR_TEST_FILE from a disposable loopback service"]
    fn invite_modes_share_one_grant() -> Result<()> {
        let line=std::fs::read_to_string(std::env::var("PA_PAIR_TEST_FILE")?)?;
        let mut owner=invitation(&line)?;
        let address=owner["address"].as_str().unwrap().to_string();
        ensure!(address.starts_with("127.0.0.1:"),"test server only");
        tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(async {
            let mut socket=connect_pair(&mut owner).await?;
            let commands = [
                json!({"op":"attach","client":"desktop","platform":"windows"}),
                json!({"op":"peers","action":"watch"}),
                json!({"op":"peers","action":"invite","value":address})
            ];
            for cmd in commands { socket.write_all(format!("{cmd}\n").as_bytes()).await?; }
            socket.flush().await?;
            let mut lines=BufReader::new(socket).lines();
            let issued=tokio::time::timeout(Duration::from_secs(8),async{
                while let Some(line)=lines.next_line().await?{
                    let event:Value=serde_json::from_str(&line)?;
                    if event["event"]=="ticket"{return Ok(event)}
                }
                anyhow::bail!("missing ticket")
            }).await??;
            let digits=issued["short"].as_str().context("code")?;
            let mut wrong=digits.to_owned();
            wrong.replace_range(10..,if digits.ends_with('1'){"2"}else{"1"});
            let mut invalid=pairing_input(&format!("short:{address}|{wrong}"))?;
            assert!(connect_pair(&mut invalid).await.is_err());
            let mut input=pairing_input(&format!("short:{address}|{digits}"))?;
            let mut replay=pairing_input(&format!("short:{address}|{digits}"))?;
            let mut qr=invitation(issued["value"].as_str().unwrap())?;
            drop(connect_pair(&mut input).await?);
            assert!(input["short"].is_null());
            assert!(input["pin"]==qr["pin"]);
            drop(connect_pair(&mut input).await?);
            assert!(connect_pair(&mut replay).await.is_err());
            assert!(connect_pair(&mut qr).await.is_err());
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
                assert!(tokio::time::timeout(Duration::from_millis(10), reconnect_after(None, &mut retry))
                    .await.is_err());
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
