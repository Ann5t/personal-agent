//! One first-use flow for the desktop and the interactive host terminal.
//! Desktop prompts use inherited pipes. Credentials and tickets never go on
//! the command line or through an installed file association.
mod access;
#[cfg(windows)]
mod active;
use access::Access;
pub(crate) use access::configured;
mod auth;
mod cloud;
mod host;
mod manage;
mod network;
mod runtime;
mod sharing;
pub(crate) use runtime::model_args;
mod ui;

use anyhow::{Context, Result, bail, ensure};
use host::{Config, Home};
use runtime::{CODEX, PYTHON};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{self, BufRead, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use ui::Ui;
const VERSION: &str = env!("CARGO_PKG_VERSION");

fn hidden(app: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut c = Command::new(app);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x08000000);
    }
    c.stdin(Stdio::null());
    c
}
fn login(home: &Home, ui: &mut Ui, c: &Config, force: bool) -> Result<bool> {
    if !force && auth::signed_in(home, c) {
        return Ok(true);
    }
    let live = home.probe()?.is_some();
    let web = ["打开浏览器登录", "用手机或另一台电脑登录", "稍后登录"];
    let ssh = ["用手机或另一台电脑登录", "在本机浏览器登录", "稍后登录"];
    let all: &[&str] = if ui.graphical { &web } else { &ssh };
    let choices = if force { &all[..all.len() - 1] } else { all };
    loop {
        let answer = ui.choose(
            "登录 ChatGPT",
            if live {
                "本版单独保存登录。登录成功后会重启空闲的主服务，已连接的设备会短暂断线。"
            } else {
                "本版单独保存登录。也可以先逛工作区，发消息前再登录。"
            },
            choices,
        )?;
        if answer == 0 || (!force && answer == choices.len()) {
            return Ok(answer != 0);
        }
        let device = if ui.graphical {
            answer == 2
        } else {
            answer == 1
        };
        let Some(success) = auth::sign_in(home, ui, c, device).unwrap_or(Some(false)) else {
            continue;
        };
        if success {
            if live && home.probe()?.is_some() {
                ui.note("已登录，正在重新连接…")?;
                home.stop()
                    .context("登录已保存，主服务仍在工作。结束后请在管理中暂停，再启动。")?;
                let state = home.start(c)?;
                if state["model"] != "online" {
                    ui.choose("还没有连上模型", &host::brief(&state), &["返回"])?;
                }
            } else {
                ui.note("已完成登录。")?;
            }
            return Ok(true);
        }
        let pick = ui.choose(
            "没有完成登录",
            "请检查联网方式，或换一种登录方式。使用手机登录时，请确认账号允许设备码登录。已安装的组件会保留。",
            &["重新登录", "稍后再说"],
        )?;
        if pick != 1 {
            return Ok(pick != 0);
        }
    }
}

fn components(
    home: &Home,
    ui: &mut Ui,
    old: Option<&Config>,
    net: &mut network::Network,
) -> Result<Option<(PathBuf, PathBuf)>> {
    'check: loop {
        ui.note("正在检查 Codex 和 Python…")?;
        let mut programs = vec![];
        let mut need = vec![];
        let mut cost = 0;
        for (pkg, previous) in [
            (&CODEX, old.and_then(|v| v.codex.to_str())),
            (&PYTHON, old.and_then(|v| v.python.to_str())),
        ] {
            let found = runtime::locate(pkg, &home.cache, previous);
            let local = runtime::local(pkg, &home.cache, &home.bundle);
            if found.is_none() {
                let suffix = if local.is_some() {
                    "本地文件".to_string()
                } else {
                    cost += pkg.size;
                    format!("{:.1} MB", pkg.size as f64 / 1e6)
                };
                need.push(format!("{}　{}", pkg.label, suffix));
            }
            programs.push((pkg, found, local));
        }
        if !need.is_empty() {
            let detail = format!(
                "{}\n\n{}只放在当前用户的个人助手目录，已有的程序不变。",
                need.join("\n"),
                if programs[0].1.is_none() {
                    "Codex 只安装连接模型用的 App Server。\n"
                } else {
                    ""
                }
            );
            let text = if cost > 0 {
                format!("下载并安装 · {:.1} MB", cost as f64 / 1e6)
            } else {
                "安装本地组件".to_owned()
            };
            let mut approve = false;
            while !approve {
                match ui.choose(
                    "准备主服务组件",
                    &detail,
                    &[&text, "更改联网方式", "离线安装说明"],
                )? {
                    1 => approve = true,
                    2 => {
                        if let Some(choice) = ui.network(true)? {
                            *net = choice;
                        }
                    }
                    3 => {
                        let mut extra = format!("把以下原始压缩包放到\n{}\n", home.cache.display());
                        for (pkg, path, _) in &programs {
                            if path.is_none() {
                                extra.push_str(&runtime::file_name(pkg));
                                extra.push('\n');
                                if !ui.graphical {
                                    extra.push_str(pkg.url);
                                    extra.push('\n');
                                }
                            }
                        }
                        if ui.choose("离线准备", &extra, &["重新检查组件"])? == 1 {
                            continue 'check;
                        }
                        return Ok(None);
                    }
                    _ => return Ok(None),
                }
            }
        } else {
            ui.note("已有可用的 Codex 和 Python，不用下载。")?;
        }
        let mut paths = vec![];
        for (pkg, path, mut local) in programs {
            if let Some(program) = path {
                paths.push(program);
                continue;
            }
            loop {
                match runtime::prepare(pkg, &home.cache, local.as_deref(), net, ui) {
                    Ok(p) => {
                        paths.push(p);
                        break;
                    }
                    Err(e) => {
                        let mut detail = format!("{e}");
                        let download = format!("改为在线下载 · {:.1} MB", pkg.size as f64 / 1e6);
                        let mut choices = vec!["重新检查组件", "更改联网方式"];
                        if let Some(file) = &local {
                            detail += &format!(
                                "\n\n离线文件  {}\n可以换一份完整文件，或改为在线下载。原文件会保留。",
                                file.display()
                            );
                            choices.push(&download);
                        }
                        match ui.choose("组件暂未就绪", &detail, &choices)? {
                            1 => continue 'check,
                            2 => {
                                if let Some(choice) = ui.network(true)? {
                                    *net = choice;
                                }
                            }
                            3 => local = None,
                            _ => return Ok(None),
                        }
                    }
                }
            }
        }
        let mut it = paths.into_iter();
        return Ok(it.next().zip(it.next()));
    }
}

fn initial(home: &Home, ui: &mut Ui, share: bool) -> Result<Option<Config>> {
    let old = home.read()?;
    let mut net = if let Some(c) = &old {
        c.network.clone()
    } else if let Some(net) = ui.network(false)? {
        net
    } else {
        return Ok(None);
    };
    let Some((codex, python)) = components(home, ui, old.as_ref(), &mut net)? else {
        return Ok(None);
    };
    let access = if let Some(c) = &old {
        c.access.clone()
    } else if let Some(state) = home.probe()? {
        Access::single(host::address(&state)?)?
    } else if share {
        let Some(access) = sharing::choose(ui, None, 38126)? else {
            return Ok(None);
        };
        access
    } else {
        let probe = std::net::TcpListener::bind(("127.0.0.1", 38126))
            .or_else(|_| std::net::TcpListener::bind(("127.0.0.1", 0)))?;
        Access::single(probe.local_addr()?)?
    };
    ui.note("正在准备独立的主服务目录…")?;
    home.install(&python)?;
    let cfg = Config {
        network: net,
        codex,
        python,
        access,
        automatic: old.as_ref().is_some_and(|c| c.automatic),
    };
    home.save(&cfg)?;
    Ok(Some(cfg))
}

fn entry(home: &Home, ui: &mut Ui, role: &str) -> Result<()> {
    let _lock = home.lock()?;
    #[cfg(windows)]
    ensure!(
        home.base == Home::open()?.base,
        "主工作区已切换，请重新打开管理菜单。"
    );
    let existing = home.read()?;
    #[cfg(windows)]
    if role == "restore" {
        if existing.is_none() && initial(home, ui, false)?.is_none() {
            return Ok(());
        }
        return manage::restore(home, ui);
    }
    if role == "menu" && existing.is_some() {
        if !ui.graphical && home.bundle != home.base.join("bin") {
            manage::shortcut(home)?;
        }
        return manage::menu(home, ui);
    }
    if role == "network" && existing.is_some() {
        return manage::network(home, ui);
    }
    if role == "activate" && existing.is_some() {
        return manage::toggle(home, ui, false);
    }
    if role == "share" && existing.is_some() {
        return manage::sharing(home, ui);
    }
    if matches!(role, "login" | "signin")
        && let Some(c) = existing.as_ref()
    {
        login(home, ui, c, true)?;
        return Ok(());
    }
    ensure!(
        !matches!(role, "share" | "activate" | "signin"),
        "找不到本机主服务。请先在本机完成设置。"
    );
    let config = if existing.is_some() && role == "desktop" && home.probe()?.is_some() {
        existing
    } else {
        initial(home, ui, role == "server")?
    };
    let Some(mut config) = config else {
        return Ok(());
    };
    if !home
        .probe()?
        .is_some_and(|state| state["model"] == "online")
        && !login(home, ui, &config, false)?
    {
        return Ok(());
    }
    ui.note("正在启动主服务…")?;
    let state = home.start(&config)?;
    config.automatic = true;
    home.save(&config)?;
    if role == "desktop" {
        let bound = host::address(&state)?;
        let local = format!("127.0.0.1:{}", bound.port());
        let actual = if bound.ip().is_loopback()
            || std::net::TcpStream::connect_timeout(&local.parse()?, Duration::from_millis(500))
                .is_err()
        {
            bound.to_string()
        } else {
            local
        };
        let ticket = crate::direct::issue(&home.data(), &actual)?;
        return ui.event(json!({"kind":"connect","ticket":ticket}));
    }
    ui.note(&format!("主服务已经启动。{}", host::brief(&state)))?;
    if !ui.graphical {
        manage::shortcut(home)?;
        if !host::address(&state)?.ip().is_loopback() {
            crate::terminal_invite::show(&home.data(), std::iter::empty())?;
        }
        return manage::menu(home, ui);
    }
    Ok(())
}
fn resume(home: &Home) -> Result<()> {
    let mut pin = String::new();
    io::stdin().lock().take(65).read_line(&mut pin)?;
    if !home.matches(pin.trim()) {
        return Ok(());
    }
    let Some(c) = home.read()? else { return Ok(()) };
    if !c.automatic || home.probe()?.is_some() {
        return Ok(());
    }
    let _lock = home.lock()?;
    if let Some(current) = home.read()?
        && current.automatic
    {
        home.start(&current)?;
    }
    Ok(())
}
pub fn run() -> Result<()> {
    // Windows processes launched from a piped installer can inherit the
    // original output pipe even if their own stdout is redirected to NUL.
    // A long-lived server must not keep its parent wizard's pipes open.
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
        for handle in [
            io::stdin().as_raw_handle(),
            io::stdout().as_raw_handle(),
            io::stderr().as_raw_handle(),
        ] {
            // SAFETY: these are borrowed process handles. Only their inherit
            // flag changes. Detached applications can have no console handle.
            unsafe {
                SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0);
            }
        }
    }
    let role = env::args().nth(2).context("请指定管理方式。")?;
    if role == "resume" {
        return resume(&Home::open()?);
    }
    if role == "address" {
        let h = Home::open()?;
        let c = h.read()?.context("尚未保存主服务地址。")?;
        println!("{}", c.access.addresses());
        return Ok(());
    }
    if role == "runtime-model" {
        let c = Home::open()?
            .read()?
            .context("请先在管理菜单中完成安装。")?;
        ensure!(
            c.codex.is_file(),
            "Codex 不可用，请从主服务管理中选择「检查与修复」。"
        );
        println!("{}", c.codex.display());
        return Ok(());
    }
    if role == "runtime-python" {
        let h = Home::open()?;
        let c = h.read()?.context("请先在管理菜单中完成安装。")?;
        ensure!(
            c.python.is_absolute() && c.python.is_file(),
            "Python 不可用，请从主服务管理中选择「检查与修复」。"
        );
        println!("{}", c.python.display());
        return Ok(());
    }
    #[cfg(unix)]
    if matches!(role.as_str(), "unit-enable" | "unit-disable") {
        return manage::change_service(&Home::open()?, role == "unit-enable");
    }
    if role == "managed" {
        return manage::managed(&Home::open()?);
    }
    let graphical = (cfg!(windows) && role == "restore")
        || matches!(
            role.as_str(),
            "desktop" | "settings" | "signin" | "activate" | "share"
        );
    ensure!(
        graphical
            || matches!(
                role.as_str(),
                "menu" | "server" | "network" | "login" | "first"
            ),
        "未知安装方式。"
    );
    let mut ui = Ui::new(graphical)?;
    let outcome = Home::open()
        .and_then(|h| entry(&h, &mut ui, if role == "settings" { "menu" } else { &role }));
    if !graphical {
        return outcome;
    }
    match outcome {
        Err(e) => ui.event(json!({"kind":"error","body":e.to_string()})),
        Ok(()) => ui.event(json!({"kind":"done"})),
    }
}
