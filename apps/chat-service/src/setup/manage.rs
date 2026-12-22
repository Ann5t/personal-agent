use super::*;
use network::Network;
use std::net::{Ipv4Addr, SocketAddr};

fn local_ips() -> Vec<(Ipv4Addr, String)> {
    let mut candidates: Vec<_> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| {
            let if_addrs::IfAddr::V4(v) = i.addr else {
                return None;
            };
            if !v.ip.is_private() || matches!(i.name.as_str(), "lo" | "lo0") {
                return None;
            }
            let name: String = i
                .name
                .chars()
                .filter(|c| !c.is_control())
                .take(32)
                .collect();
            let lower = name.to_lowercase();
            let virtual_link = i.is_p2p
                || v.prefixlen == 32
                || [
                    "vethernet",
                    "vbox",
                    "vmware",
                    "docker",
                    "br-",
                    "virbr",
                    "tun",
                    "tap",
                    "tailscale",
                    "wsl",
                ]
                .iter()
                .any(|tag| lower.starts_with(tag));
            Some((virtual_link, v.ip, name))
        })
        .collect();
    candidates.sort_unstable();
    let mut seen = std::collections::HashSet::new();
    candidates
        .into_iter()
        .filter_map(|(_, ip, name)| seen.insert(ip).then_some((ip, name)))
        .collect()
}
pub fn choose_address(ui: &mut Ui, port: u16) -> Result<Option<SocketAddr>> {
    let ips = local_ips();
    let entries: Vec<_> = ips
        .iter()
        .take(4)
        .map(|(ip, name)| format!("局域网 · {ip}（{name}）"))
        .collect();
    let mut labels: Vec<_> = entries.iter().map(String::as_str).collect();
    labels.extend(["仅这台电脑", "指定本机地址和端口"]);
    let n = ui.choose(
        "哪些设备可以连接",
        "手机和电脑在同一网络时，选择这台电脑的局域网地址。新设备仍需配对。不会改防火墙或路由器。",
        &labels,
    )?;
    if n == 0 {
        return Ok(None);
    }
    let a = if n <= entries.len() {
        SocketAddr::new(ips[n - 1].0.into(), port)
    } else if n == entries.len() + 1 {
        SocketAddr::from(([127, 0, 0, 1], port))
    } else {
        let val = ui.input(
            "这台电脑的地址",
            "填写本机 IP 和端口，例如 192.168.1.20:38126。请优先用专用网络。",
        )?;
        if val.is_empty() {
            return Ok(None);
        }
        let addr: SocketAddr = val.parse().context("请输入有效的本机地址和端口。")?;
        ensure!(
            !addr.ip().is_unspecified() && !addr.ip().is_multicast() && addr.port() != 0,
            "只选择一个具体地址和端口。"
        );
        if !addr.ip().is_loopback()
            && ui.choose(
                "允许从这个地址连接？",
                &format!("将监听 {addr}。请先确认网络可信，避免暴露到公网。"),
                &["确认监听"],
            )? != 1
        {
            return Ok(None);
        }
        addr
    };
    Ok(Some(a))
}
fn apply(home: &Home, ui: &mut Ui, previous: Config, mut c: Config) -> Result<bool> {
    let live = home.running().is_some();
    if live {
        if ui.choose(
            "重启主服务？",
            "已连接的设备会短暂断线。还有工作在运行时会保留现状。",
            &["保存并重启"],
        )? != 1
        {
            return Ok(false);
        }
        home.stop()?;
    }
    c.automatic = previous.automatic;
    let changed = home.save(&c).and_then(|_| {
        if live {
            home.start(&c).map(drop)
        } else {
            Ok(())
        }
    });
    if let Err(e) = changed {
        home.save(&previous)?;
        if live {
            home.start(&previous)
                .context("已恢复原设置，请尝试重新启动。")?;
        }
        return Err(e);
    }
    Ok(true)
}
fn config(home: &Home) -> Result<Config> {
    home.read()?.context("请先设置这台主机。")
}
fn test(ui: &mut Ui, net: &Network) -> Result<()> {
    ui.note("仅检查 GitHub 与登录站点是否可达，不发送项目或账号内容。")?;
    let report = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let client = net.client()?;
            let mut result = Vec::new();
            for (url, label) in [
                ("https://github.com/", "GitHub"),
                ("https://auth.openai.com/", "ChatGPT 登录站点"),
            ] {
                let r = client
                    .head(url)
                    .timeout(Duration::from_secs(10))
                    .send()
                    .await;
                let state = match r {
                    Ok(v) if v.status().is_success() => "已连接".to_owned(),
                    Ok(v) => format!("收到响应，HTTP {}", v.status().as_u16()),
                    Err(_) => "无法连接".to_owned(),
                };
                result.push(format!("{label}　{state}"));
            }
            Ok::<String, anyhow::Error>(result.join("\n"))
        })?;
    ui.choose(
        "网络检测",
        &format!("{}\n{report}\n登录和模型回复需要另行确认。", net.label()),
        &["知道了"],
    )?;
    Ok(())
}
pub fn network(home: &Home, ui: &mut Ui) -> Result<()> {
    let mut current = config(home)?;
    match ui.choose(
        "联网方式",
        &current.network.label(),
        &["选择代理或直连", "检查网络"],
    )? {
        1 => {
            if let Some(next) = ui.network(true)?
                && next != current.network
            {
                current.network = next;
                apply(home, ui, config(home)?, current)?;
            }
        }
        2 => test(ui, &current.network)?,
        _ => (),
    }
    Ok(())
}
pub fn sharing(home: &Home, ui: &mut Ui) -> Result<()> {
    let mut c = config(home)?;
    let Some(addr) = choose_address(ui, c.addr.port())? else {
        return Ok(());
    };
    if addr != c.addr {
        if addr.port() != c.addr.port()
            && ui.choose(
                "更改端口？",
                "现有客户端保存的是原来的端口。更改后可能需要重新配对。",
                &["继续更改"],
            )? != 1
        {
            return Ok(());
        }
        c.addr = addr;
        if !apply(home, ui, config(home)?, c)? {
            return Ok(());
        }
    }
    if let Some(state) = home.running() {
        if !host::address(&state)?.ip().is_loopback() {
            if ui.graphical {
                ui.choose(
                    "允许其他设备加入",
                    "回到设置中的「连接聊天设备」，用手机扫描二维码。",
                    &["知道了"],
                )?;
            } else {
                crate::terminal_invite::show(&home.data(), std::iter::empty())?;
            }
        } else {
            ui.note("现在只有本机可以连接。")?;
        }
    }
    Ok(())
}
pub fn toggle(home: &Home, ui: &mut Ui, live: bool) -> Result<()> {
    let mut c = config(home)?;
    if live {
        if ui.choose(
            "暂停主服务？",
            "所有设备会断线。暂停后需在主服务管理中重新启动。",
            &["暂停"],
        )? != 1
        {
            return Ok(());
        }
        home.stop()?;
    } else {
        ui.note("正在启动主服务…")?;
        home.start(&c)?;
    }
    c.automatic = !live;
    home.save(&c)
}
pub fn shortcut(home: &Home) -> Result<()> {
    #[cfg(unix)]
    {
        let Some(dir) = env::var_os("HOME").map(PathBuf::from) else {
            return Ok(());
        };
        let target = home.base.join("bin/pa");
        for label in ["pa".to_string(), format!("pa-{VERSION}")] {
            let link = dir.join(&label);
            if fs::read_link(&link).ok().as_deref() == Some(&target)
                || std::os::unix::fs::symlink(&target, &link).is_ok()
            {
                println!("下次运行 ~/{label} 打开管理菜单。");
                return Ok(());
            }
        }
        println!("运行 {} 打开管理菜单。", target.display());
    }
    #[cfg(not(unix))]
    let _ = home;
    Ok(())
}

fn terminal(host: &Home, ui: &mut Ui) -> Result<()> {
    let app = host.base.join("bin/pa");
    let c = config(host)?;
    let choice = ui.choose(
        "管理这台主机",
        "登录和资料只保存在本版目录。",
        &[
            "生成连接码",
            "查看已连接设备",
            "登录系统后自动运行",
            "备份工作区",
            "检查工程工具",
            "查看安装位置",
        ],
    )?;
    let mut cmd = Command::new(&app);
    host.apply(&c, &mut cmd)?;
    match choice {
        1 => {
            return crate::terminal_invite::show(
                &host.data(),
                [std::ffi::OsString::from("--code")].into_iter(),
            );
        }
        2 => {
            cmd.arg("devices");
        }
        3 => {
            let action = ui.choose(
                "后台服务",
                "需要当前用户的 systemd。启用后会在登录系统时启动，主机需保持在线。",
                &["启用", "停用并停止主服务"],
            )?;
            if action == 0 {
                return Ok(());
            }
            ensure!(
                hidden("systemctl")
                    .args(["--user", "show-environment"])
                    .output()
                    .is_ok_and(|v| v.status.success()),
                "当前用户没有可用的 systemd。已保留当前运行方式。"
            );
            cmd.arg(if action == 1 { "enable" } else { "disable" });
        }
        4 => {
            if host.running().is_some() {
                ui.note("请先从管理菜单暂停主服务，再进行备份。")?;
                return Ok(());
            }
            let val = ui.input("备份目录", "输入要新建的备份目录。备份只供本版恢复。")?;
            if val.is_empty() {
                return Ok(());
            }
            cmd.arg("backup").arg(val);
        }
        5 => {
            cmd.arg("tools-check");
        }
        6 => {
            println!(
                "程序与数据  {}\n运行组件  {}",
                host.base.display(),
                host.cache.display()
            );
            return Ok(());
        }
        _ => return Ok(()),
    }
    if !cmd.status()?.success() {
        ui.note("未完成，请检查上面的提示。")?;
    }
    Ok(())
}
pub fn menu(home: &Home, ui: &mut Ui) -> Result<()> {
    loop {
        let c = config(home)?;
        let state = home.running();
        let info = state
            .as_ref()
            .map_or_else(|| "已暂停".to_owned(), host::brief);
        let mut opts = vec![
            if state.is_some() {
                "暂停主服务"
            } else {
                "启动主服务"
            },
            "连接手机与访问范围",
            "登录 ChatGPT",
            "代理与联网检测",
            "检查与修复",
        ];
        if cfg!(unix) && !ui.graphical {
            opts.push("更多管理选项");
        }
        let selected = ui.choose(
            "主服务管理",
            &format!("{info}\n{} · {VERSION}", c.network.label()),
            &opts,
        )?;
        let r = match selected {
            1 => toggle(home, ui, state.is_some()),
            2 => sharing(home, ui),
            3 => login(home, ui, &c, true).map(drop),
            4 => network(home, ui),
            5 => repair(home, ui),
            6 if cfg!(unix) && !ui.graphical => terminal(home, ui),
            _ => return Ok(()),
        };
        if let Err(e) = r {
            ui.choose("操作未完成", &e.to_string(), &["返回管理"])?;
        }
    }
}
fn repair(home: &Home, ui: &mut Ui) -> Result<()> {
    let previous = config(home)?;
    let mut next = previous.clone();
    let Some((cli, python)) = components(home, ui, Some(&previous), &mut next.network)? else {
        return Ok(());
    };
    next.codex = cli;
    next.python = python;
    let restart = previous.codex != next.codex
        || previous.python != next.python
        || previous.network != next.network
        || home
            .running()
            .is_some_and(|s| matches!(s["model"].as_str(), Some("closed" | "isolation")));
    if restart && !apply(home, ui, previous, next)? {
        return Ok(());
    }
    if let Some(state) = home.running()
        && matches!(state["model"].as_str(), Some("closed" | "isolation"))
    {
        ui.choose("主服务仍未连上模型", &host::brief(&state), &["返回管理"])?;
        return Ok(());
    }
    ui.choose(
        "运行组件已就绪",
        "已检查本版所需的 Codex 和 Python，工作区和登录目录没有更换。",
        &["完成"],
    )?;
    Ok(())
}
// The shell verifies ownership of the unit file before we hand a running
// server to systemd. A busy server must get the same veto as in the menu.
#[cfg(unix)]
pub fn change_service(home: &Home, enable: bool) -> Result<()> {
    let unit = env::args().nth(3).context("缺少服务名称。")?;
    ensure!(
        unit.starts_with(|c: char| c.is_ascii_alphanumeric())
            && unit
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_'),
        "服务名称无效。"
    );
    let name = format!("{unit}.service");
    let previous = config(home)?;
    let live = home.running().is_some();
    if live {
        home.stop()?;
    }
    let mut next = previous.clone();
    next.automatic = enable;
    let change = (|| -> Result<()> {
        home.save(&next)?;
        let run = |args: &[&str]| -> Result<()> {
            ensure!(
                Command::new("systemctl")
                    .arg("--user")
                    .args(args)
                    .arg(&name)
                    .status()?
                    .success(),
                "设置后台服务失败，请检查 systemd 用户服务。"
            );
            Ok(())
        };
        if enable {
            run(&["enable"])?;
            run(&["restart"])?;
        } else {
            run(&["disable", "--now"])?;
        }
        Ok(())
    })();
    if let Err(e) = change {
        home.save(&previous)?;
        if live {
            home.start(&previous)?;
        }
        return Err(e);
    }
    Ok(())
}
pub fn managed(home: &Home) -> Result<()> {
    let c = config(home)?;
    if env::var_os("PA_LOGIN_START").is_some() && !c.automatic {
        return Ok(());
    }
    let mut cmd = home.server(&c)?;
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Only the explicit service role consumes optional worker settings.
        // Setup probes and browser login must never receive this credential.
        if let Some(python) = env::var_os("PA_MEDIA_PYTHON") {
            cmd.env("PA_MEDIA_PYTHON", python);
        }
        let worker = home.base.join("bin/mineru_job.py");
        if let Some(token) = env::var_os("MINERU_TOKEN").filter(|t| !t.is_empty())
            && worker.is_file()
        {
            let local = home.base.join("mineru/bin/python");
            let python = env::var_os("PA_MINERU_PYTHON")
                .map(PathBuf::from)
                .unwrap_or_else(|| if local.is_file() { local } else { c.python });
            cmd.env("MINERU_TOKEN", token)
                .env("PA_MINERU_WORKER", worker)
                .env("PA_MINERU_PYTHON", python);
        }
        Err(cmd.exec().into())
    }
    #[cfg(not(unix))]
    {
        ensure!(cmd.status()?.success(), "主服务运行失败。");
        Ok(())
    }
}
