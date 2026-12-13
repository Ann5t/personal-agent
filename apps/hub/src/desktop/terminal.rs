//! A small terminal client for the same loopback device controls as the UI.
//! Never put a code in argv, service logs or an environment variable.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{self, IsTerminal, Write},
    net::{Ipv4Addr, SocketAddrV4},
    os::unix::fs::MetadataExt,
    path::PathBuf,
    time::Duration,
};

mod proxy;
mod transfer;
mod update;
pub(super) const HELP: &str = "已安装的 Linux 版
  --menu              打开交互管理菜单（也可直接运行 ~/personal-agent）
  --update 文件.run   验证并安装更新，保留数据
  --update            从 GitHub 发布页检查并安装新版
  --uninstall         卸载，默认保留数据
后台服务（安装时选主服务或加入已有网络）
  --backup            备份到加密文件
  --restore           从备份恢复
  --setup-server      设置主服务网卡、地址和端口
  --change-address    先验证新地址，成功后才替换原连接
  --proxy             设置本机 Clash 等代理，检测主服务网络
  --connection-code   为自己的另一台设备生成一次性连接码
  --client-access     在主服务设置已连接设备的权限
  --list-devices      查看设备名称、平台和编号
  --remove-device ID  移除一台设备
  --stop-sharing      停止接收设备连接，保留记录和授权
  --join              粘贴主服务连接码，加入已有网络
  --enable-python     检查并开启本机隔离计算
  --disable-python    停用本机隔离计算";

const START: &str = "无法联系后台服务。请用 systemctl --user status personal-agent 查看状态。";
const REJECTED: &str = "主服务未接受本次操作。";

pub(super) fn manage() -> Result<bool> {
    use std::{os::unix::process::CommandExt, process::Command};
    let mut args = env::args_os().skip(1);
    let action = args.next();
    let interactive = io::stdout().is_terminal() && io::stdin().is_terminal();
    if !(matches!(
        action.as_deref().and_then(|a| a.to_str()),
        Some("--menu" | "--uninstall" | "--update" | "--proxy" | "--offer-proxy")
    ) || action.is_none() && interactive)
    {
        return Ok(false);
    }
    let app = env::current_exe()?;
    if !app.with_file_name(".owned").is_file() || !app.with_file_name("install.sh").is_file() {
        if action.is_none() {
            return Ok(false);
        }
        bail!("请运行已安装的 ~/.local/bin/personal-agent 管理本机。")
    }
    ensure!(interactive, "请在交互终端中管理个人助手。");
    let mode = action.unwrap_or_else(|| "--menu".into());
    if mode == "--update" {
        let file = args.next();
        ensure!(args.next().is_none(), "仅能提供一个安装包。");
        if let Some(file) = file {
            update::install(&file)?;
        } else {
            update::online()?;
        }
        return Ok(true);
    }
    ensure!(args.next().is_none(), "菜单不接受其他参数。");
    if mode == "--proxy" || mode == "--offer-proxy" {
        proxy::configure(&app, mode == "--offer-proxy")?;
        return Ok(true);
    }
    let error = Command::new("/bin/sh")
        .args(["-c", include_str!("../../../../tools/linux/manager.sh")])
        .arg(app)
        .arg(mode)
        .env("PA_VERSION", agent_protocol::VERSION)
        .exec();
    Err(error.into())
}

fn session_file() -> Result<PathBuf> {
    Ok(
        PathBuf::from(
            env::var_os("XDG_RUNTIME_DIR").context("请以安装该服务的用户重新登录终端。")?,
        )
        .join("io.github.ann5t.personalagent/session"),
    )
}

pub(super) fn handle() -> Result<bool> {
    let mut args = env::args().skip(1);
    let Some(op) = args.next() else {
        return Ok(false);
    };
    if !matches!(
        op.as_str(),
        "--setup-server"
            | "--change-address"
            | "--backup"
            | "--restore"
            | "--connection-code"
            | "--client-access"
            | "--list-devices"
            | "--remove-device"
            | "--stop-sharing"
            | "--join"
            | "--enable-python"
            | "--disable-python"
    ) {
        return Ok(false);
    }
    let id = if op == "--remove-device" {
        Some(
            args.next()
                .context("请提供 --list-devices 显示的设备编号。")?,
        )
    } else {
        None
    };
    let file = match args.next().as_deref() {
        Some("--ready-file") => PathBuf::from(args.next().context("请填写启动文件路径。")?),
        None => session_file()?,
        _ => bail!("请用 --help 查看用法。"),
    };
    ensure!(
        args.next().is_none(),
        "命令行不接受连接码，请按终端提示粘贴。"
    );
    if !matches!(op.as_str(), "--list-devices" | "--disable-python") {
        ensure!(
            io::stdout().is_terminal() && io::stdin().is_terminal(),
            "请在自己的交互终端中操作。"
        );
    }
    super::runtime()?.block_on(async {
        let client = Local::open(file).await?;
        client.run(&op, id).await
    })?;
    Ok(true)
}

struct Local {
    client: reqwest::Client,
    port: u16,
    secret: zeroize::Zeroizing<String>,
}

impl Local {
    async fn open(file: PathBuf) -> Result<Self> {
        for _ in 0..80 {
            if file.metadata().is_ok_and(|m| m.len() > 0) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let meta = file.symlink_metadata().context(START)?;
        ensure!(
            meta.is_file()
                && meta.uid() == fs::metadata("/proc/self")?.uid()
                && meta.mode() & 0o077 == 0
                && meta.len() < 512,
            "启动文件应仅限当前用户读写。"
        );
        let content = zeroize::Zeroizing::new(fs::read_to_string(file).context(START)?);
        let (port, key) = content
            .strip_prefix("http://127.0.0.1:")
            .and_then(|s| s.split_once("/#"))
            .context(START)?;
        ensure!(
            key.len() >= 60 && key.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'),
            START
        );
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(55))
            .build()?;
        Ok(Self {
            client,
            port: port.parse().context(START)?,
            secret: zeroize::Zeroizing::new(key.to_owned()),
        })
    }

    async fn api(&self, action: Value) -> Result<Value> {
        self.request("api/devices", "", action).await
    }

    async fn request(&self, path: &str, workspace: &str, action: Value) -> Result<Value> {
        let result = self
            .client
            .post(format!("http://127.0.0.1:{}/{path}", self.port))
            .bearer_auth(self.secret.as_str())
            .header("x-workspace", workspace)
            .json(&action)
            .send()
            .await
            .context(START)?;
        let status = result.status();
        let value: Value = result.json().await.context(REJECTED)?;
        if !status.is_success() {
            bail!("{}", value["error"].as_str().unwrap_or(REJECTED))
        }
        Ok(value)
    }

    async fn run(&self, op: &str, id: Option<String>) -> Result<()> {
        let state = self.api(json!({"op":"status"})).await?;
        let host = &state["host"];
        let remote = state["active"]["id"].as_str();
        let members = match (op, remote) {
            ("--list-devices" | "--remove-device" | "--backup" | "--connection-code", Some(id)) => {
                self.request("api", id, json!({"op":"members","action":"list"}))
                    .await?
            }
            _ => Value::Null,
        };
        let peers = if remote.is_some() {
            &members["peers"]
        } else {
            &host["peers"]
        };
        match op {
            "--setup-server" | "--change-address" => {
                self.setup(&state, op == "--change-address").await?
            }
            "--backup" => {
                ensure!(
                    remote.is_none() || members["access"]["backup"] == true,
                    "请在主服务上允许已连接设备导出加密备份。"
                );
                self.backup(&state["active"]).await?
            }
            "--restore" => self.restore().await?,
            "--client-access" => {
                ensure!(
                    remote.is_none() && host["enabled"] == true,
                    "请在已开启设备连接的主服务上修改权限。"
                );
                self.client_access(host).await?
            }
            "--remove-device" | "--connection-code"
                if remote.is_some() && members["access"]["devices"] != true =>
            {
                bail!("请在主服务上开启“管理设备”。")
            }
            "--connection-code" => self.issue(remote).await?,
            "--join" => self.join(&state).await?,
            "--list-devices" => {
                if let Some(active) = state["active"]["name"].as_str() {
                    println!("已连接到 {active}。");
                }
                if host.is_object() {
                    let endpoint = host["endpoint"]
                        .as_str()
                        .or_else(|| host["address"].as_str())
                        .unwrap_or("-");
                    let status = if host["enabled"] == true {
                        "已开启"
                    } else {
                        "已关闭"
                    };
                    println!("设备连接 {status} · {endpoint}");
                    if let Some(problem) = host["problem"].as_str() {
                        println!("{problem}")
                    }
                } else if remote.is_none() {
                    println!("当前使用本机。")
                }
                if let Some(list) = peers.as_array() {
                    for p in list {
                        let device = &p["device"];
                        println!(
                            "{}  {}  {}  {}  {}",
                            device["id"].as_str().unwrap_or("-"),
                            device["name"].as_str().unwrap_or("-"),
                            device["platform"].as_str().unwrap_or("-"),
                            if p["executor"] == true {
                                "客户端 · 执行端"
                            } else {
                                "客户端"
                            },
                            if p["online"] == true {
                                "在线"
                            } else {
                                "离线"
                            }
                        );
                    }
                }
            }
            "--remove-device" => {
                let id = id.context("请填写设备编号。")?;
                let name = peers
                    .as_array()
                    .and_then(|ps| ps.iter().find(|p| p["device"]["id"] == id))
                    .and_then(|p| p["device"]["name"].as_str())
                    .context("找不到这个设备编号。")?;
                if confirm(&format!("移除“{name}”访问这里的权限？"))? {
                    if let Some(owner) = remote {
                        self.request(
                            "api",
                            owner,
                            json!({"op":"members","action":"remove","id":id}),
                        )
                        .await?;
                    } else {
                        self.api(json!({"op":"remove","id":id})).await?;
                    }
                    println!("已移除。")
                }
            }
            "--stop-sharing" => {
                if confirm("关闭设备连接？已连接的设备将离线。")? {
                    self.api(json!({"op":"shutdown"})).await?;
                    println!("已停止。运行 ~/.local/bin/personal-agent --setup-server 可重新设置。")
                }
            }
            "--enable-python" | "--disable-python" => {
                let enabled = op == "--enable-python";
                let owner = state["active"]["id"].as_str().unwrap_or_default();
                self.api(json!({"op":"executor","enabled":enabled,"workspace":owner}))
                    .await?;
                println!(
                    "{}",
                    if enabled {
                        "隔离计算已开启。每次执行仍需本人确认。"
                    } else {
                        "本机隔离计算已停用。"
                    }
                )
            }
            _ => unreachable!(),
        }
        Ok(())
    }

    async fn setup(&self, state: &Value, replace: bool) -> Result<()> {
        ensure!(state["active"].is_null(), "当前已连接其他主服务。");
        let host = &state["host"];
        let replacing = replace && host["enabled"] == true;
        let before = host["endpoint"]
            .as_str()
            .or_else(|| host["address"].as_str());
        if replacing {
            println!(
                "当前连接地址 {}。确认前原地址继续工作。改地址后，其他设备需要用新连接码重新接入。",
                before.context(START)?
            );
        } else if host["enabled"] == true {
            let address = host["endpoint"]
                .as_str()
                .or_else(|| host["address"].as_str())
                .unwrap_or("未设置");
            println!("安装完成，已沿用原主服务设置。设备地址 {address}");
            if let Some(problem) = host["problem"].as_str() {
                println!("连接服务需要处理  {problem}")
            }
            println!("新增设备请运行 ~/personal-agent，选择 1 → 1 生成连接码。");
            println!("更改地址请从管理菜单选择“服务与网络”。");
            return Ok(());
        }
        let mut ips = Vec::new();
        for name in ["addresses", "public_interfaces"] {
            for entry in state[name].as_array().context(START)? {
                let ip = entry.as_str().context(START)?.parse::<Ipv4Addr>()?;
                if !ip.is_loopback() {
                    ips.push(ip)
                }
            }
        }
        ensure!(
            !ips.is_empty(),
            "没有可用的 IPv4 网卡，请连接网络后用 --setup-server 重试。"
        );
        let name = ask(
            "主服务名称",
            host["device"]["name"].as_str().unwrap_or("我的服务器"),
        )?;
        let ip = if ips.len() == 1 {
            ips[0]
        } else {
            for (i, ip) in ips.iter().enumerate() {
                println!("  {}. {ip}", i + 1);
            }
            let n = ask("选择主服务所在网卡的编号", "1")?
                .parse::<usize>()
                .context("请填网卡编号。")?;
            *ips.get(n.wrapping_sub(1)).context("没有这个网卡编号。")?
        };
        println!("本机网卡 {ip}。在云服务器上填公网 IPv4，在同一局域网或专网内直接回车。");
        let previous = before.and_then(|item| item.parse::<SocketAddrV4>().ok());
        let default_ip = previous.map_or(ip, |s| *s.ip());
        let default_port = previous.map_or_else(
            || state["default_port"].to_string(),
            |s| s.port().to_string(),
        );
        let contact = ask("其他设备连接的 IP", &default_ip.to_string())?
            .parse::<Ipv4Addr>()
            .context("请填 IPv4 地址。")?;
        let port = ask("设备 TCP 端口", &default_port)?
            .parse::<u16>()
            .context("请填 1024 到 65535 之间的端口。")?;
        let endpoint = SocketAddrV4::new(contact, port);
        println!("主服务将在 {ip}:{port} 接收设备连接，其他设备使用 {endpoint}。");
        if !confirm(if replacing {
            "确认更改并生成连接码？"
        } else {
            "确认开启并生成连接码？"
        })? {
            println!("已取消，未生成连接码。");
            return Ok(());
        }
        self.api(json!({"op":"host","name":name,"ip":ip,"endpoint":endpoint,"replacing":if replacing {before}else{None}}))
            .await?;
        println!("请确保设备可以访问 TCP {port}。管理页面仅限本机，不要开放管理端口。");
        self.issue(None).await
    }

    async fn client_access(&self, host: &Value) -> Result<()> {
        let mut access = host["access"].clone();
        let status = |v: &Value| if *v == true { "已开启" } else { "已关闭" };
        println!("已连接设备的权限\n所有已连接的设备都能配置模型和搜索。以下设置对它们同时生效。");
        loop {
            println!(
                "  1  管理设备（添加和移除）  {}\n  2  导出加密备份            {}\n  0  返回",
                status(&access["devices"]),
                status(&access["backup"])
            );
            let (permission, title) = match ask("选择要更改的权限", "0")?.as_str() {
                "1" => ("devices", "管理设备"),
                "2" => ("backup", "导出加密备份"),
                "0" => return Ok(()),
                _ => continue,
            };
            let enabled = access[permission] != true;
            let verb = if enabled { "允许" } else { "禁止" };
            if confirm(&format!("确定{verb}所有已连接设备{title}？"))? {
                let updated = self
                    .api(
                        json!({"op":"set_client_access","permission":permission,"enabled":enabled}),
                    )
                    .await?;
                access = updated["host"]["access"].clone();
            }
        }
    }

    async fn issue(&self, remote: Option<&str>) -> Result<()> {
        let result = if let Some(owner) = remote {
            self.request("api", owner, json!({"op":"members","action":"issue"}))
                .await?
        } else {
            self.api(json!({"op":"issue_code"})).await?
        };
        println!(
            "只给自己的设备使用。加入后可读写项目、配置模型和搜索、确认执行。管理设备和导出加密备份由主服务单独设置。"
        );
        println!(
            "在“连接电脑或服务器”里粘贴下面一整行。5 分钟内仅可用一次，重新生成会使旧码失效。"
        );
        println!("{}", result["code"].as_str().context(REJECTED)?);
        Ok(())
    }

    async fn join(&self, state: &Value) -> Result<()> {
        ensure!(
            state["host"]["enabled"] != true,
            "这台电脑已经是主服务，请勿连接到自己。"
        );
        if let Some(name) = state["active"]["name"].as_str() {
            println!("已经连接到“{name}”。");
            return Ok(());
        }
        let name = ask("本机名称", "Linux 电脑")?;
        let code = zeroize::Zeroizing::new(ask("粘贴一整行连接码", "")?);
        let target = code
            .split('|')
            .nth(1)
            .and_then(|s| s.parse::<SocketAddrV4>().ok())
            .context("连接码不完整。")?;
        if !confirm(&format!("连接到自己的主服务 {target}？"))? {
            return Ok(());
        }
        let state = self
            .api(json!({"op":"join","name":name,"code":code.as_str(),"confirmed":target}))
            .await?;
        let waiting = &state["waiting"];
        if waiting["preapproved"] != true {
            println!(
                "请在主服务核对数字 {} 并允许连接。",
                waiting["digits"].as_str().context(REJECTED)?
            )
        }
        loop {
            let status = self.api(json!({"op":"poll"})).await?;
            if let Some(name) = status["active"]["name"].as_str() {
                println!(
                    "已连接到“{name}”。要开启隔离计算，请运行 ~/.local/bin/personal-agent --enable-python。"
                );
                return Ok(());
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
}

fn ask(label: &str, default: &str) -> Result<String> {
    if default.is_empty() {
        print!("{label} > ")
    } else {
        print!("{label} [{default}] > ")
    }
    io::stdout().flush()?;
    let mut line = String::new();
    ensure!(io::stdin().read_line(&mut line)? > 0, "操作已取消。");
    let value = line.trim();
    Ok(if value.is_empty() { default } else { value }.to_owned())
}
fn confirm(label: &str) -> Result<bool> {
    Ok(matches!(ask(label, "y/N")?.as_str(), "y" | "Y" | "是"))
}
