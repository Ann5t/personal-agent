//! Explicit foreground role. This process does not open a chat database,
//! read model settings, start a listener, or retain a local task archive.
use super::{permit, read, receive, sandbox, send, send_blob};
use crate::pairing::{self, PairFailure};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};
use tokio::io::{AsyncRead, AsyncWrite};

fn enrollment(raw: &str) -> Result<Value> {
    let values = raw.split_whitespace().collect::<Vec<_>>();
    let mut info = match values.as_slice() {
        ["px1", address, pin, invite]
            if pin.len() == 64
                && invite.len() == 32
                && pin
                    .bytes()
                    .chain(invite.bytes())
                    .all(|b| b.is_ascii_hexdigit()) =>
        {
            let addresses = pairing::address::list(address).map_err(anyhow::Error::msg)?;
            json!({"address":addresses[0],"addresses":addresses,"pin":pin,"invite":invite})
        }
        [address, parts @ ..]
            if address.contains(':')
                && parts.iter().map(|p| p.len()).sum::<usize>() == 11
                && parts.iter().all(|p| p.bytes().all(|b| b.is_ascii_digit())) =>
        {
            let short = parts.concat();
            json!({"address":address,"short":short})
        }
        _ => anyhow::bail!("请使用执行端专用邀请，或输入地址与 11 位连接码"),
    };
    let token = || uuid::Uuid::new_v4().simple().to_string();
    info["token"] = json!(token() + &token());
    Ok(info)
}

pub fn start(dir: &Path, label: Option<String>) -> Result<()> {
    ensure!(
        sandbox::available(),
        "未通过隔离自检。执行端需要 Linux x86_64 或 aarch64、系统 Python 3、bubblewrap 和 prlimit。"
    );
    // The foreground role runs on Linux. Lock the directory itself so a
    // second instance cannot replace the first, even during initial pairing.
    let guard = fs::File::open(dir)?;
    guard.try_lock().context("此目录已有执行端在运行")?;
    let path = dir.join("executor.json");
    let mut info = if path.exists() {
        let profile: Value = serde_json::from_slice(&fs::read(&path)?)?;
        ensure!(
            profile["preview"] == env!("CARGO_PKG_VERSION"),
            "请使用空目录重新配对当前预览版执行端。"
        );
        profile
    } else {
        eprintln!(
            "仅在你信任的主服务上启用隔离计算。输入执行端邀请，或输入服务地址和连接码，用空格隔开。"
        );
        let mut raw = String::new();
        std::io::stdin().read_line(&mut raw)?;
        let mut info = enrollment(&raw)?;
        let label = label.unwrap_or_else(|| {
            format!(
                "Linux · {}",
                &uuid::Uuid::new_v4().simple().to_string()[..5]
            )
        });
        ensure!(
            !label.trim().is_empty() && !label.chars().any(char::is_control),
            "请输入设备名"
        );
        info["label"] = json!(label.trim());
        info["preview"] = json!(env!("CARGO_PKG_VERSION"));
        info
    };
    crate::diagnostics::init(dir);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    rt.block_on(async {
        tokio::select! {
            r=shutdown()=>r,
            result=connect(&path,&mut info)=>result
        }
    })
}

async fn shutdown() -> Result<()> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate())?;
        tokio::select! {
            _ = term.recv()=>return Ok(()),
            result = tokio::signal::ctrl_c()=>result?,
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await?;
    Ok(())
}

// Probe the exact interpreter in the same sandbox that will run the user's
// program. At each heartbeat and release, check that none of its launchers
// have been replaced since the probe.
pub(super) struct Runtime {
    pub(super) python: String,
    files: Vec<(PathBuf, u64, SystemTime)>,
}

impl Runtime {
    fn files() -> Result<Vec<(PathBuf, u64, SystemTime)>> {
        ["/usr/bin/python3", "/usr/bin/prlimit", "/usr/bin/bwrap"]
            .into_iter()
            .map(|path| {
                let path = fs::canonicalize(path)?;
                let metadata = path.metadata()?;
                Ok((path, metadata.len(), metadata.modified()?))
            })
            .collect()
    }
    pub(super) fn probe() -> Result<Self> {
        let files = Self::files()?;
        let dir = tempfile::tempdir()?;
        let mut result = sandbox::run(
            "import sys; print('.'.join(map(str, sys.version_info[:3])))",
            dir.path(),
            &AtomicBool::new(false),
        )?;
        let mut python = String::new();
        result.stream.read_to_string(&mut python)?;
        ensure!(
            result.ok && python.starts_with("3."),
            "无法确认隔离 Python 版本"
        );
        let runtime = Self {
            python: python.trim().to_owned(),
            files,
        };
        runtime.check()?;
        Ok(runtime)
    }
    pub(super) fn check(&self) -> Result<()> {
        ensure!(self.files == Self::files()?, "隔离环境已变化，请重新检查");
        Ok(())
    }
}

fn save(path: &Path, info: &Value, initial: bool) -> Result<()> {
    let mut f = tempfile::NamedTempFile::new_in(path.parent().context("profile")?)?;
    f.write_all(&serde_json::to_vec(info)?)?;
    f.as_file().sync_all()?;
    if initial {
        f.persist_noclobber(path)?;
    } else {
        f.persist(path)?;
    }
    Ok(())
}

async fn connect(path: &Path, info: &mut Value) -> Result<()> {
    let mut retry = false;
    loop {
        if retry {
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
        let runtime = Runtime::probe()
            .context("未能验证隔离环境。请检查系统 Python 3、bubblewrap 和 prlimit。")?;
        let capacity = super::routing::report();
        ensure!(
            capacity.is_object(),
            "未取得可用内存、磁盘或处理器信息，请检查系统资源后重启执行端。"
        );
        let previous = info.clone();
        let mut s = match pairing::connect(info, true).await {
            Ok(s) => s,
            Err(e) if e.is::<PairFailure>() || !path.exists() => return Err(e),
            Err(_) => {
                retry = true;
                continue;
            }
        };
        if !path.exists() {
            info.as_object_mut().context("profile")?.remove("invite");
            save(path, info, true)?;
        } else if *info != previous {
            save(path, info, false)?;
        }
        let label = info["label"].as_str().context("name")?;
        let hello = json!({"role":"linux-python-v1","protocol":permit::PROTOCOL,
            "arch":std::env::consts::ARCH,"device":info["device"],
            "version":env!("CARGO_PKG_VERSION"),"python":runtime.python,
            "sandbox":true,"label":label,"capacity":capacity});
        if send(&mut s, hello.clone()).await.is_err() {
            retry = true;
            continue;
        }
        let identity = match read(&mut s).await {
            Ok(msg) if msg["event"] == "ready" => msg["identity"].clone(),
            Ok(msg) if msg["event"] == "disabled" => {
                anyhow::bail!("执行端已停用或架构不符。请在已配对客户端检查设备设置。")
            }
            _ => {
                retry = true;
                continue;
            }
        };
        ensure!(
            identity["protocol"] == permit::PROTOCOL,
            "主服务与执行端协议不一致，未接受任务。请先更新主服务和执行端。"
        );
        let device = permit::token(&identity["device"])?;
        let stamp = permit::token(&identity["stamp"])?;
        ensure!(
            identity == permit::identity(device, stamp, &hello)
                && (info["device"].is_null() || info["device"] == device),
            "执行端身份或版本不一致，未接受任务。请核对配对身份。"
        );
        if info["device"].is_null() {
            info["device"] = json!(device);
            save(path, info, false)?;
        }
        let adapters = crate::execution::bench::labels(&capacity["tools"]);
        if adapters.is_empty() {
            eprintln!("已连接，可运行隔离的 Python 计算。按 Ctrl+C 退出。");
        } else {
            eprintln!(
                "已连接，可运行隔离的 Python 计算。以下工具需逐次批准。\n{adapters}\n按 Ctrl+C 退出。"
            );
        }
        let _ = listen(&mut s, &identity, &runtime).await;
        eprintln!("与主服务断开，未完成的任务不会自动重跑。正在重连。");
        retry = true;
    }
}

pub(super) async fn listen(
    s: &mut (impl AsyncRead + AsyncWrite + Unpin),
    identity: &Value,
    runtime: &Runtime,
) -> Result<()> {
    loop {
        let msg = read(s).await?;
        match msg["event"].as_str() {
            Some("ping") => {
                runtime.check()?;
                send(
                    s,
                    json!({"event":"pong","capacity":super::routing::report()}),
                )
                .await?
            }
            Some("offer") => {
                runtime.check()?;
                permit::check_offer(&msg, identity)?;
                let tag = msg["trace"]
                    .as_str()
                    .filter(|v| crate::diagnostics::valid_tag(v));
                let start = std::time::Instant::now();
                crate::diagnostics::tagged("executor_offer", tag, None, None, None);
                let result = execute(s, &msg, tag, runtime).await;
                let event = match result {
                    Ok(true) => "executor_sent",
                    Ok(false) => "executor_error",
                    Err(_) => "executor_incomplete",
                };
                crate::diagnostics::tagged(
                    event,
                    tag,
                    None,
                    Some(start.elapsed().as_millis() as u64),
                    None,
                );
                result?;
            }
            _ => anyhow::bail!("invalid control"),
        }
    }
}

struct StopOnDrop(Arc<AtomicBool>);
impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

async fn execute(
    s: &mut (impl AsyncRead + AsyncWrite + Unpin),
    offer: &Value,
    tag: Option<&str>,
    runtime: &Runtime,
) -> Result<bool> {
    let nonce = &offer["nonce"];
    let identity = &offer["identity"];
    let instrument = offer.get("instrument").cloned();
    let mut ack = json!({"accepted":nonce,"identity":identity});
    if let Some(grant) = &instrument {
        ensure!(super::super::bench::authorized(grant), "tool changed");
        ack["instrument"] = grant["ticket"].clone();
    }
    send(s, ack).await?;
    let mut source = tempfile::tempfile()?;
    let program = receive(s, &mut source).await?;
    let mut contents = permit::Contents::new(program);
    let mut code = String::new();
    source.read_to_string(&mut code)?;
    drop(source);
    let input = tempfile::tempdir()?;
    loop {
        let meta = read(s).await?;
        if meta["event"] == "end" {
            break;
        }
        ensure!(instrument.is_none(), "tools do not accept host files");
        let id = meta["input"]
            .as_i64()
            .filter(|i| *i > 0)
            .context("file id")?;
        let mut f = fs::File::create_new(input.path().join(id.to_string()))?;
        contents.input(id, receive(s, &mut f).await?);
    }
    runtime.check()?;
    let contents = contents.finish();
    let prepared = permit::prepared(offer, &contents);
    let release = permit::release(offer, &prepared, &contents)?;
    let staged = Instant::now();
    send(s, prepared).await?;
    let received = read(s).await?;
    permit::verify(staged, &release, &received)?;
    runtime.check()?;
    if let Some(grant) = &instrument {
        ensure!(super::super::bench::authorized(grant), "tool changed");
    }
    let stop = StopOnDrop(Arc::default());
    let flag = stop.0.clone();
    crate::diagnostics::tagged("executor_start", tag, None, None, None);
    let started = std::time::Instant::now();
    let mut task = tokio::task::spawn_blocking(move || {
        ensure!(permit::timely(staged), "permit expired before start");
        match instrument {
            Some(permit) => super::super::bench::run(&permit, &code, &flag),
            None => sandbox::run(&code, input.path(), &flag),
        }
    });
    let mut measured = Instant::now();
    let result = loop {
        tokio::select! {
            result=&mut task=>break result??,
            _=tokio::time::sleep(Duration::from_millis(350))=>{
                let mut status = json!({"event":"running","nonce":nonce,
                    "permit":release["permit"],"device":identity["device"]});
                if measured.elapsed() >= Duration::from_secs(4) {
                    runtime.check()?;
                    status["capacity"] = super::routing::report();
                    measured = Instant::now();
                }
                send(s,status).await?;
                let next=read(s).await?;
                ensure!(next["event"]=="continue" && next["permit"]==release["permit"],"cancelled");
            }
        }
    };
    crate::diagnostics::tagged(
        "executor_finished",
        tag,
        None,
        Some(started.elapsed().as_millis() as u64),
        None,
    );
    send(
        s,
        json!({"event":"output","nonce":nonce,"ok":result.ok,"capacity":super::routing::report(),
            "permit":release["permit"],"device":identity["device"]}),
    )
    .await?;
    let size = result.stream.metadata()?.len();
    send_blob(s, result.stream, size).await?;
    Ok(result.ok)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refuse_chat_invitations_and_unchecked_short_codes() {
        let pin = "a".repeat(64);
        let secret = "b".repeat(32);
        assert!(enrollment(&format!("pa1 localhost:1 {pin} {secret}")).is_err());
        assert!(enrollment(&format!("px1 localhost:1 {pin} {secret}")).is_ok());
        assert!(enrollment("localhost:1 0123").is_err());
        assert!(enrollment("localhost:1 12345678901").is_ok());
        assert_eq!(
            enrollment("localhost:1 012  3456 7890").unwrap()["short"],
            "01234567890"
        );
        assert!(enrollment("localhost:1 012  3456 789x").is_err());
    }
}
