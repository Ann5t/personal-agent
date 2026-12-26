//! The stdio process is disposable. Only the owner opens the store and the model.
use super::*;
use std::{
    fs,
    net::{Shutdown, TcpListener, TcpStream},
    path::PathBuf,
};
use uuid::Uuid;

// A timeout on an old local port is different from a slow handshake or reply.
#[derive(Debug)]
pub(super) struct ConnectingOwner;

impl std::fmt::Display for ConnectingOwner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("未能连接本机主服务。")
    }
}

pub(super) fn dial(dir: &Path) -> Result<TcpStream> {
    let value = fs::read_to_string(dir.join("owner.addr"))?;
    let mut endpoint = value.split(' ');
    let port = endpoint.next().context("endpoint")?;
    ensure!(
        endpoint.next() == Some(env!("CARGO_PKG_VERSION")),
        crate::pairing::DIFFERENT_PREVIEW
    );
    let secret = endpoint.next().context("endpoint")?;
    ensure!(secret.len() == 32 && endpoint.next().is_none(), "endpoint");
    let mut stream = TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], port.parse::<u16>()?)),
        Duration::from_millis(450),
    )
    .context(ConnectingOwner)?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.write_all(secret.as_bytes())?;
    let mut ack = [0];
    stream.read_exact(&mut ack)?;
    ensure!(ack == [1], "connection refused");
    stream.set_read_timeout(None)?;
    Ok(stream)
}
pub fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let mode = args.next().context("--stdio or --serve")?;
    if mode == "--memory-export" {
        ensure!(
            args.next().is_none() && std::env::var_os("PA_CHECK_SCOPE").is_none(),
            "standalone export only"
        );
        return crate::memory::serve_export();
    }
    if mode == "--lookup-public" {
        ensure!(
            args.next().is_none()
                && std::env::var_os("PA_REVIEW_TICKET").is_none()
                && std::env::var_os("PA_CHECK_SCOPE").is_none(),
            "owner only"
        );
        let input: Value = serde_json::from_reader(io::stdin().lock().take(2048))?;
        return send(
            &mut io::stdout().lock(),
            crate::routes::reviewed_lookup(&input)?,
        );
    }
    let dir = match args.next() {
        Some(d) => PathBuf::from(d),
        None if mode == "--stdio" => PathBuf::from(std::env::var_os("HOME").context("HOME")?)
            .join(".local/share/pa-test")
            .join(env!("CARGO_PKG_VERSION"))
            .join("data"),
        None if mode == "--executor" => PathBuf::from(std::env::var_os("HOME").context("HOME")?)
            .join(".local/share/personal-agent")
            .join(concat!(env!("CARGO_PKG_VERSION"), "-executor")),
        None => PathBuf::from(std::env::var_os("HOME").context("HOME")?)
            .join(".local/share/personal-agent")
            .join(env!("CARGO_PKG_VERSION"))
            .join("data"),
    };
    if mode == "--status" {
        // This check must never start a service, create data or mint an invite.
        return status(&dir);
    }
    if mode == "--memory-read" {
        let project = args
            .next()
            .context("project id")?
            .to_string_lossy()
            .parse()?;
        return crate::memory::serve(&dir, project);
    }
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(&dir)?;
    let dir = dir.canonicalize()?;
    if mode == "--executor" {
        return crate::execution::remote::start(
            &dir,
            args.next().and_then(|s| s.into_string().ok()),
        );
    }
    if mode == "--check-store" {
        let store = Store::open(&dir)?;
        let status: String = store
            .db
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
        ensure!(status == "ok", "integrity check failed");
        println!("store ok");
        return Ok(());
    }
    if mode == "--invite" || mode == "--invite-executor" {
        ensure!(crate::store::current_directory(&dir)?, "请先启动本版服务。");
        let db = rusqlite::Connection::open_with_flags(
            dir.join("chat.sqlite3"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        crate::store::require_current(&db)?;
    }
    if mode == "--serve" {
        return serve(&dir, None);
    }
    if mode == "--listen" || mode == "--invite" || mode == "--invite-executor" {
        let address = args
            .next()
            .context("expected host:port")?
            .to_string_lossy()
            .to_string();
        if mode == "--invite" {
            return crate::direct::invite(&dir, &address);
        }
        if mode == "--invite-executor" {
            println!("{}", crate::direct::issue_role(&dir, &address, true)?);
            return Ok(());
        }
        return serve(&dir, Some(&address));
    }
    if mode == "--pair" {
        return terminal_invite::show(&dir, args);
    }
    // Owner-directory commands stay local. Authenticated app controls use a separate, scoped operation.
    if mode == "--devices" || mode == "--revoke" || mode == "--restore-device" {
        let id = args.next().unwrap_or_default();
        let mut stream = dial(&dir)?;
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        writeln!(
            stream,
            "{}",
            json!({"op":mode.to_string_lossy(),"device":id.to_string_lossy()})
        )?;
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line)?;
        let reply: Value = serde_json::from_str(&line)?;
        ensure!(reply["event"] == "devices", "management failed");
        println!("{}", serde_json::to_string_pretty(&reply["items"])?);
        return Ok(());
    }
    ensure!(mode == "--stdio", "need --stdio");
    // Only the owner initializes or recovers a store, under the writer lock.
    crate::store::current_directory(&dir)?;
    let mut stream = match dial(&dir) {
        Ok(s) => s,
        Err(_) => {
            let mut cmd = Command::new(std::env::current_exe()?);
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                cmd.process_group(0);
            }
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x08000200);
            }
            let mut owner = cmd
                .arg("--serve")
                .arg(&dir)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?;
            let start = Instant::now();
            loop {
                thread::sleep(Duration::from_millis(80));
                if let Ok(s) = dial(&dir) {
                    break s;
                }
                if start.elapsed() > Duration::from_secs(10) {
                    bail!("service unavailable: {:?}", owner.try_wait()?)
                }
            }
        }
    };
    // A previous --version probe may have reached a different process.
    send(
        &mut io::stdout().lock(),
        json!({"event":"preview","version":env!("CARGO_PKG_VERSION")}),
    )?;
    let mut outgoing = stream.try_clone()?;
    thread::spawn(move || {
        let _ = io::copy(&mut io::stdin().lock(), &mut outgoing);
        let _ = outgoing.shutdown(Shutdown::Write);
    });
    let mut buf = BufReader::new(&mut stream);
    let mut line = Vec::new();
    let mut stdout = io::stdout().lock();
    while buf.read_until(b'\n', &mut line)? > 0 {
        stdout.write_all(&line)?;
        stdout.flush()?;
        line.clear();
    }
    Ok(())
}
pub(super) fn inspect(dir: &Path) -> Result<Value> {
    ensure!(
        dir.is_dir() && crate::store::current_directory(dir)?,
        "本版主服务还未启动。请运行 pa start，或用 pa enable 启用后台服务。"
    );
    let mut socket = dial(dir)
        .context("未连上本版主服务。启动中请稍后再试，未启动请运行 pa start 或 pa enable。")?;
    socket.set_read_timeout(Some(Duration::from_secs(5)))?;
    writeln!(socket, "{}", json!({"op":"--status"}))?;
    let mut line = String::new();
    BufReader::new(socket.take(2048))
        .read_line(&mut line)
        .context("主服务还没有响应，请稍后重试 pa status。")?;
    let answer: Value = serde_json::from_str(&line)?;
    let version = env!("CARGO_PKG_VERSION");
    ensure!(
        answer["event"] == "service_state" && answer["version"] == version,
        "无法确认主服务版本。"
    );
    Ok(answer)
}

fn status(dir: &Path) -> Result<()> {
    let answer = inspect(dir)?;
    let version = env!("CARGO_PKG_VERSION");
    let Some(addr) = answer["address"].as_str() else {
        anyhow::bail!("当前是本机调试进程，没有对外连接入口。请先关闭调试进程，再运行 pa start。");
    };
    let listener: std::net::SocketAddr = addr.parse()?;
    println!("主服务 {version} 正在运行，监听 {listener}。");
    for v in answer["addresses"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        println!("配对地址  {v}");
    }
    for v in answer["missing"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        println!("网卡上暂时没有 {v}，请在管理菜单重新选择。");
    }
    if listener.ip().is_unspecified() {
        println!(
            "连接手机请用实际可达的地址运行 pa pair 手机可达的地址:{}。",
            listener.port()
        );
    } else if listener.ip().is_loopback() {
        println!(
            "仅本机可直接连接。Linux 可用 pa invite-file 生成本机邀请。手机访问请在主服务管理中选择「连接手机与访问范围」。"
        );
    } else {
        println!(
            "连接新设备请运行 pa pair。内网或公网是否能连通，要在对应网络实际连接后才能确认。"
        );
    }
    match answer["model"].as_str() {
        Some("online") => println!("上次检查时模型已连接。"),
        Some("login") => println!("尚未确认登录。用 pa login 登录，回到对话重发时会重新检查。"),
        Some("isolation") => println!("模型工具隔离未就绪。请更新 Codex 运行组件并重启主服务。"),
        _ => println!("模型进程未连接。请检查 Codex 运行组件后重启主服务。"),
    }
    Ok(())
}

fn serve(dir: &Path, address: Option<&str>) -> Result<()> {
    let configured = (address == Some("--configured"))
        .then(|| crate::setup::configured(dir))
        .transpose()?;
    let db = Store::open(dir)?;
    crate::diagnostics::init(dir);
    let work = tempfile::tempdir_in(dir)?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let secret = Uuid::new_v4().simple().to_string();
    let mut addr = tempfile::NamedTempFile::new_in(dir)?;
    write!(
        addr,
        "{} {} {}",
        listener.local_addr()?.port(),
        env!("CARGO_PKG_VERSION"),
        secret
    )?;
    let (tx, rx) = mpsc::sync_channel(128);
    let incoming = tx.clone();
    thread::spawn(move || {
        for (i, s) in listener.incoming().flatten().enumerate() {
            let tx = incoming.clone();
            let key = secret.clone();
            thread::spawn(move || {
                let _ = peer(s, i + 1, &key, tx);
            });
        }
    });
    let mut session = Session::new(db, rx);
    if let Some(addr) = address {
        let sockets = if let Some(group) = configured {
            session.endpoints = group.addresses;
            session.unavailable = group.missing;
            group.sockets
        } else {
            vec![TcpListener::bind(addr)?]
        };
        for socket in sockets {
            let bound = crate::direct::start(
                dir,
                socket,
                session.runs.workers.clone(),
                &session.endpoints,
            )?;
            session.listener.get_or_insert(bound);
        }
    }
    // Clients may request an invitation as soon as the local endpoint
    // appears. The certificate and the requested listener must be ready first.
    addr.persist(dir.join("owner.addr"))?;
    let program = std::env::var_os("PA_MODEL_CLI").unwrap_or_else(|| "codex".into());
    let mut model_command = Command::new(&program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        model_command.creation_flags(0x08000000);
    }
    let model = model_command
        .args(crate::setup::model_args(std::path::Path::new(&program)))
        .current_dir(work.path())
        .env_remove("MINERU_TOKEN")
        .env_remove("OPENAI_API_KEY")
        .env_remove("CODEX_API_KEY")
        .env_remove("CODEX_ACCESS_TOKEN")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let mut child = model.ok();
    session.model_closed = child.is_none();
    if address.is_some() {
        match crate::push::Channel::start(dir, &session.db.db) {
            Ok(channel) => session.push = channel,
            Err(_) => crate::diagnostics::record("push_config_unavailable", None, None, None, None),
        }
    }
    if let Some(c) = child.as_mut() {
        session.model = Box::new(c.stdin.take().context("model stdin")?);
        let input = c.stdout.take().context("model stdout")?;
        thread::spawn(move || pump(input, tx, Event::Model, Event::ModelClosed));
        session.online = session.login().is_ok();
        if session.isolation_failed {
            session.model_closed = true;
        } else {
            session.budget = crate::budget::Monitor::connected();
        }
    }
    crate::diagnostics::record(
        if session.online {
            "model_ready"
        } else {
            "model_offline"
        },
        None,
        None,
        None,
        None,
    );
    let result = session.serve(work.path());
    drop(session);
    if let Some(mut c) = child {
        let _ = c.kill();
        let _ = c.wait();
    }
    result
}
fn peer(mut socket: TcpStream, id: usize, key: &str, tx: SyncSender<Event>) -> Result<()> {
    socket.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut token = [0; 32];
    socket.read_exact(&mut token)?;
    ensure!(token == key.as_bytes(), "local connection");
    socket.set_read_timeout(None)?;
    socket.set_nodelay(true)?;
    socket.write_all(&[1])?;
    let mut out = socket.try_clone()?;
    out.set_write_timeout(Some(Duration::from_secs(10)))?;
    let (writer, rx) = mpsc::sync_channel::<String>(256);
    tx.send(Event::Join(id, writer))?;
    let window = download::Window::default();
    tx.send(Event::Writable(id, window.clone()))?;
    let wake = tx.clone();
    thread::spawn(move || {
        for line in rx {
            if writeln!(out, "{line}").is_err() {
                break;
            }
            if window.swap(false, std::sync::atomic::Ordering::AcqRel) {
                // A full inbox already wakes the session. Never block the writer.
                let _ = wake.try_send(Event::Writable(id, window.clone()));
            }
        }
        let _ = out.shutdown(Shutdown::Both);
    });
    pump(socket, tx, |v| Event::Ui(id, v), Event::Leave(id));
    Ok(())
}
fn pump(reader: impl Read, tx: SyncSender<Event>, wrap: impl Fn(Value) -> Event, closed: Event) {
    for line in BufReader::new(reader).lines().map_while(Result::ok) {
        let Ok(v) = serde_json::from_str(&line) else {
            break;
        };
        if tx.send(wrap(v)).is_err() {
            return;
        }
    }
    let _ = tx.send(closed);
}
