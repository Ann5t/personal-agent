//! Desktop-only bridge. The service owns setup state, network decisions and
//! runtime selection. Only the first-use window consumes an invitation.
use crate::{Chat, HostSetup};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use slint::{ComponentHandle, VecModel};
use std::{
    cell::RefCell,
    env, fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    rc::Rc,
    sync::mpsc,
    thread,
    time::Duration,
};
const VERSION: &str = env!("CARGO_PKG_VERSION");
#[cfg(windows)]
#[path = "../../chat-service/src/setup/active.rs"]
mod active;
fn bundled() -> Option<PathBuf> {
    let app = env::current_exe().ok()?;
    if let Some(bin) = companion(&app.parent()?.join("host")) {
        return Some(bin);
    }
    // The terminal may already have installed a same-version host. A
    // desktop-only install can manage it without copying the host again.
    #[cfg(target_os = "linux")]
    {
        let base = directory()?;
        if !base.is_absolute() || base.is_symlink() {
            return None;
        }
        let bin = base.join("bin");
        let marker = fs::read_to_string(bin.join("instance")).ok()?;
        let config: Value = serde_json::from_slice(&fs::read(base.join("host.json")).ok()?).ok()?;
        if marker.starts_with(&format!("{VERSION}:")) && config["owner"] == marker {
            return companion(&bin);
        }
    }
    None
}
fn companion(dir: &Path) -> Option<PathBuf> {
    let binary = dir.join(if cfg!(windows) {
        "agent-chat-service.exe"
    } else {
        "agent-chat-service"
    });
    (!dir.is_symlink()
        && binary.is_file()
        && !binary.is_symlink()
        && fs::read_to_string(dir.join("preview-version")).ok()?.trim() == VERSION)
        .then_some(binary)
}
fn directory() -> Option<PathBuf> {
    let root = env::var_os("PA_SERVER_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            #[cfg(windows)]
            let dir = PathBuf::from(env::var_os("LOCALAPPDATA")?).join("PersonalAgent/host");
            #[cfg(not(windows))]
            let dir = PathBuf::from(env::var_os("HOME")?).join(".local/share/personal-agent");
            Some(dir.join(VERSION))
        })?;
    #[cfg(windows)]
    let root = active::selected(&root).ok()?;
    Some(root)
}
pub fn refresh(ui: &Chat, profile: Option<&Value>) {
    let setup = ui.global::<HostSetup>();
    if !setup.get_available() {
        return;
    }
    let base = directory();
    let cfg = base
        .as_ref()
        .and_then(|p| fs::read(p.join("host.json")).ok())
        .and_then(|v| serde_json::from_slice::<Value>(&v).ok());
    setup.set_configured(
        cfg.is_some()
            && base
                .as_ref()
                .is_some_and(|dir| dir.join("data/server.der").is_file()),
    );
    let local = cfg.is_some()
        && base
            .as_ref()
            .zip(profile)
            .is_some_and(|(dir, p)| same_host(dir, p));
    setup.set_local(local);
    if !local || ui.get_connected() {
        setup.set_startup_error(false);
    }
    setup.set_paused(local && cfg.as_ref().is_some_and(|v| v["automatic"] == false));
    setup.set_local_only(
        local
            && cfg.as_ref().is_some_and(|v| {
                v["access"]["listen"][0]
                    .as_str()
                    .and_then(|addr| addr.parse::<std::net::SocketAddr>().ok())
                    .is_some_and(|a| a.ip().is_loopback())
            }),
    );
}
/// A local desktop keeps its original grant when the user changes the
/// listening port. Do not treat a similarly named remote profile as local.
pub(super) fn loopback_address(profile: &Value) -> Option<String> {
    if !crate::pairing::local_endpoint(profile["address"].as_str()?) {
        return None;
    }
    let dir = directory()?;
    if !same_host(&dir, profile) {
        return None;
    }
    let conf: Value = serde_json::from_slice(&fs::read(dir.join("host.json")).ok()?).ok()?;
    let addr = conf["access"]["listen"][0]
        .as_str()?
        .parse::<std::net::SocketAddr>()
        .ok()?;
    Some(format!("127.0.0.1:{}", addr.port()))
}
fn same_host(dir: &Path, profile: &Value) -> bool {
    let Some(pin) = profile["pin"].as_str() else {
        return false;
    };
    let Ok(der) = fs::read(dir.join("data/server.der")) else {
        return false;
    };
    let fingerprint = Sha256::digest(der)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect::<String>();
    pin == fingerprint
}
fn command(path: &Path) -> Command {
    let mut cmd = Command::new(path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.stderr(Stdio::null())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    cmd
}
fn resume(program: &Path, pin: &str) -> Result<()> {
    // A stale pairing may never create a new workspace or gain a new ticket.
    let mut child = command(program)
        .args(["--setup", "resume"])
        .stdout(Stdio::null())
        .spawn()?;
    writeln!(child.stdin.take().context("setup pipe")?, "{pin}")?;
    ensure!(child.wait()?.success(), "本机主服务未启动。");
    Ok(())
}
fn render(ui: &Chat, msg: &Value) {
    let setup = ui.global::<HostSetup>();
    let kind = msg["kind"].as_str().unwrap_or("error");
    let body = msg["body"].as_str().unwrap_or_default();
    let choices = msg["choices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(Into::into)
        .collect::<Vec<_>>();
    setup.set_options(Rc::new(VecModel::from(choices)).into());
    setup.set_entry("".into());
    setup.set_interruptible(msg["cancel"] == true);
    if matches!(kind, "done" | "error") {
        refresh(ui, crate::cached("connection").as_ref());
    }
    if kind == "done" {
        setup.set_kind("".into());
        return;
    }
    if kind == "connect" {
        if ui.get_pairing()
            && !ui.get_connecting()
            && let Some(s) = msg["ticket"].as_str()
        {
            ui.set_connecting(true);
            ui.set_pair_error("".into());
            ui.invoke_pair(s.into());
        }
        return;
    }
    setup.set_kind(if kind == "login" { "progress" } else { kind }.into());
    setup.set_body(body.into());
    if let Some(s) = msg["title"].as_str() {
        setup.set_title(s.into())
    } else if kind == "error" {
        setup.set_title("暂时无法继续".into())
    } else {
        setup.set_title("准备主服务".into())
    }
}

fn wizard(
    program: &Path,
    role: &str,
    weak: &slint::Weak<Chat>,
    answers: mpsc::Receiver<String>,
) -> Result<()> {
    ensure!(
        matches!(
            role,
            "desktop" | "settings" | "activate" | "share" | "signin" | "restore"
        ),
        "未知的本机操作"
    );
    let check = command(program).arg("--version").output()?;
    ensure!(
        check.status.success() && String::from_utf8_lossy(&check.stdout).trim() == VERSION,
        "主服务组件与桌面版本不同。"
    );
    let mut child = command(program).args(["--setup", role]).spawn()?;
    let mut input = child.stdin.take().context("主服务连接失败")?;
    let output = child.stdout.take().context("主服务连接失败")?;
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let outcome = (|| {
        let mut interruptible = false;
        let mut login = false;
        loop {
            if login && answers.try_recv().is_ok() {
                writeln!(input, "0")?;
                input.flush()?;
                login = false;
            } else if interruptible && answers.try_recv().is_ok() {
                let _ = child.kill();
                weak.upgrade_in_event_loop(|ui| render(&ui, &json!({"kind":"done"})))?;
                return Ok(());
            }
            let line = match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(line) => line,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(_) => bail!("主服务安装过程已结束。"),
            };
            let v: Value = serde_json::from_str(&line)?;
            let kind = v["kind"].as_str().context("缺少操作")?;
            #[cfg(windows)]
            if kind == "folder" {
                let selected = rfd::FileDialog::new()
                    .set_title(v["title"].as_str().unwrap_or("选择文件夹"))
                    .pick_folder();
                let path = match selected.as_deref() {
                    Some(p) => p.to_str().context("请选择其他文件夹。")?,
                    None => "",
                };
                ensure!(
                    !path.contains(['\r', '\n']) && path.len() < 4096,
                    "请检查文件夹路径。"
                );
                writeln!(input, "{path}")?;
                input.flush()?;
                continue;
            }
            let done = matches!(kind, "done" | "error");
            let wait = matches!(kind, "choose" | "input");
            login = kind == "login";
            if login && let Some(target) = v["open"].as_str() {
                let url = url::Url::parse(target)?;
                ensure!(
                    url.scheme() == "https"
                        && url.username().is_empty()
                        && url.password().is_none()
                        && url.port().is_none()
                        && matches!(url.host_str(), Some("auth.openai.com" | "chatgpt.com")),
                    "请使用官方登录地址。"
                );
                thread::spawn(move || {
                    let _ = webbrowser::open(url.as_str());
                });
            }
            interruptible = !login && v["cancel"] == true;
            weak.upgrade_in_event_loop(move |ui| render(&ui, &v))?;
            if done {
                return Ok(());
            }
            if wait {
                let value = answers.recv()?;
                ensure!(
                    !value.contains(['\r', '\n']) && value.len() < 256,
                    "请检查输入内容。"
                );
                writeln!(input, "{value}")?;
                input.flush()?;
            }
        }
    })();
    drop(input);
    if outcome.is_err() {
        let _ = child.kill();
    }
    let _ = child.wait();
    outcome
}

pub fn install(ui: &Chat, profile: Option<&Value>) {
    let setup = ui.global::<HostSetup>();
    let Some(program) = bundled() else { return };
    setup.set_available(true);
    setup.set_restore_available(cfg!(windows));
    refresh(ui, profile);
    if let Some(record) = profile
        && setup.get_local()
        && !setup.get_paused()
        && let Some(pin) = record["pin"].as_str()
    {
        let app = program.clone();
        let pin = pin.to_owned();
        let weak = ui.as_weak();
        thread::spawn(move || {
            if resume(&app, &pin).is_err() {
                let _ = weak.upgrade_in_event_loop(|ui| {
                    let setup = ui.global::<HostSetup>();
                    if setup.get_local() && !ui.get_connected() {
                        setup.set_startup_error(true);
                    }
                });
            }
        });
    }
    let sender = Rc::new(RefCell::new(None::<mpsc::Sender<String>>));
    let current = sender.clone();
    setup.on_submit(move |answer| {
        if let Some(tx) = &*current.borrow() {
            let _ = tx.send(answer.to_string());
        }
    });
    let weak = ui.as_weak();
    setup.on_launch(move |action|{
        let app=program.clone();
        let weak=weak.clone();
        let action=action.to_string();
        let (tx,rx)=mpsc::channel();
        *sender.borrow_mut()=Some(tx);
        thread::spawn(move ||{
            if wizard(&app,&action,&weak,rx).is_err(){
                let _=weak.upgrade_in_event_loop(|ui|render(&ui,&json!({"kind":"error","body":"无法完成本机设置。请检查安装文件是否齐全，再重试。"})));
            }
        });
    });
}

#[cfg(all(test, windows))]
mod backup_tests;
