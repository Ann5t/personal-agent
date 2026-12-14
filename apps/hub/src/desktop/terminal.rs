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
后台服务（安装时选主设备或加入已有网络）
  --backup            备份到加密文件
  --restore           从备份恢复
  --setup-server      设置主设备网卡、地址和端口
  --change-address    先验证新地址，成功后才替换原连接
  --proxy             设置本机 Clash 等代理，检测主设备网络
  --connection-code   为自己的另一台设备生成一次性连接码
  --client-access     在主设备设置已连接设备的权限
  --list-devices      查看本机和其他设备的名称、平台、角色和编号
  --rename-device [ID]  修改设备名称，可从列表选择
  --remove-device [ID]  从列表选择一台设备移除
  --stop-sharing      停止接收设备连接，保留记录和授权
  --join              粘贴主设备连接码，加入已有网络
  --enable-python     开启本机执行端（隔离计算和已登记工具）
  --disable-python    停用本机计算和工具
  --tools             管理本机工具，逐次授权
  --windows           管理独立浏览器、虚拟桌面和网页预览
  --python-packages   准备或移除常用的隔离计算依赖
  --node-runtime      准备或移除隔离运行的 Node.js
  --allow-checks      允许助手在主设备的只读副本上自动验证代码
  --deny-checks       停止自动验证，保留逐次确认";

const START: &str = "无法联系后台服务。请用 systemctl --user status personal-agent 查看状态。";
const REJECTED: &str = "主设备未接受本次操作。";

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
    let mut args = env::args().skip(1).peekable();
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
            | "--rename-device"
            | "--remove-device"
            | "--stop-sharing"
            | "--join"
            | "--tools"
            | "--windows"
            | "--enable-python"
            | "--disable-python"
            | "--python-packages"
            | "--node-runtime"
            | "--allow-checks"
            | "--deny-checks"
    ) {
        return Ok(false);
    }
    let id = if matches!(op.as_str(), "--remove-device" | "--rename-device") {
        args.next_if(|s| !s.starts_with("--"))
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
    if !matches!(
        op.as_str(),
        "--list-devices" | "--disable-python" | "--deny-checks"
    ) {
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
            .read_timeout(Duration::from_secs(180))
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

    async fn leave(&self, me: &Value) -> Result<()> {
        if confirm("移除本机？重新加入需要新的连接码")? {
            self.api(json!({"op":"forget","pairing":me})).await?;
            println!("已移除本机。");
        }
        Ok(())
    }

    async fn run(&self, op: &str, id: Option<String>) -> Result<()> {
        let state = self.api(json!({"op":"status"})).await?;
        let host = &state["host"];
        let remote = state["active"]["id"].as_str();
        let members = match (op, remote) {
            (
                "--list-devices" | "--rename-device" | "--remove-device" | "--backup"
                | "--connection-code",
                Some(owner),
            ) => {
                match self
                    .request("api", owner, json!({"op":"members","action":"list"}))
                    .await
                {
                    Ok(list) => list,
                    Err(_) if op == "--remove-device" && id.is_none() => {
                        println!(
                            "当前无法读取设备列表。若只移除本机，稍后还需在主设备上清理记录。"
                        );
                        return self.leave(&state["local"]["id"]).await;
                    }
                    Err(e) => return Err(e),
                }
            }
            _ => Value::Null,
        };
        let peers = if remote.is_some() {
            &members["peers"]
        } else {
            &host["peers"]
        };
        let primary = if remote.is_some() {
            &members["primary"]
        } else {
            &state["primary"]
        };
        let me = &state["local"]["id"];
        let manage = remote.is_none() || members["access"]["devices"] == true;
        let edit = matches!(op, "--rename-device" | "--remove-device");
        let rows: Vec<_> = std::iter::once(primary)
            .chain(peers.as_array().into_iter().flatten())
            .filter(|p| {
                !edit
                    || (manage || p["device"]["id"] == *me)
                        && (op != "--remove-device" || p["device"]["id"] != primary["device"]["id"])
            })
            .collect();
        // Resolve the displayed number in this exact snapshot. A concurrent
        // rename, join or disconnect must not change the selected device.
        let id = if edit && id.is_none() {
            if rows.is_empty() {
                println!("没有可选的设备。");
                return Ok(());
            }
            print_devices(&rows, primary, me, true)?;
            let value = ask("选择设备序号，回车取消", "")?;
            if value.is_empty() {
                return Ok(());
            }
            let row = value
                .parse::<usize>()
                .ok()
                .and_then(|n| n.checked_sub(1))
                .and_then(|n| rows.get(n))
                .context("请填写列表中的序号。")?;
            Some(row["device"]["id"].as_str().context(REJECTED)?.to_owned())
        } else {
            id
        };
        match op {
            "--setup-server" | "--change-address" => {
                self.setup(&state, op == "--change-address").await?
            }
            "--backup" => {
                ensure!(
                    remote.is_none() || members["access"]["backup"] == true,
                    "请在主设备上允许已连接设备导出加密备份。"
                );
                self.backup(&state["active"]).await?
            }
            "--restore" => self.restore().await?,
            "--client-access" => {
                ensure!(
                    remote.is_none() && host["enabled"] == true,
                    "请在已开启设备连接的主设备上修改权限。"
                );
                self.client_access(host).await?
            }
            "--connection-code" if !manage => {
                bail!("请在主设备上开启“管理设备”。")
            }
            "--connection-code" => self.issue(remote).await?,
            "--join" => self.join(&state).await?,
            "--list-devices" => {
                if remote.is_some()
                    && let Some(active) = primary["device"]["name"].as_str()
                {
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
                print_devices(&rows, primary, me, false)?;
            }
            "--rename-device" => {
                let id = id.context("请填写设备编号。")?;
                let row = rows
                    .into_iter()
                    .find(|r| r["device"]["id"] == id)
                    .context("找不到这个设备编号。")?;
                ensure!(
                    remote.is_none() || *me == id || members["access"]["devices"] == true,
                    "请在主设备上开启“管理设备”。"
                );
                let name = ask(
                    "设备名称",
                    row["device"]["name"].as_str().context(REJECTED)?,
                )?;
                if name == row["device"]["name"] {
                    return Ok(());
                }
                if let Some(owner) = remote {
                    self.request(
                        "api",
                        owner,
                        json!({"op":"members","action":"rename","id":id,"name":name}),
                    )
                    .await?;
                } else {
                    self.api(json!({"op":"rename","id":id,"name":name})).await?;
                }
                println!("已改名为“{name}”。");
            }
            "--remove-device" => {
                let id = id.context("请填写设备编号。")?;
                if *me == id {
                    ensure!(remote.is_some(), "主设备不能移除自己。");
                    return self.leave(me).await;
                }
                ensure!(manage, "请在主设备上开启“管理设备”。");
                let name = peers
                    .as_array()
                    .and_then(|ps| ps.iter().find(|p| p["device"]["id"] == id))
                    .and_then(|p| p["label"].as_str())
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
            "--python-packages" | "--node-runtime" => {
                let node = op == "--node-runtime";
                let (action, field) = if node {
                    ("node_runtime", "node")
                } else {
                    ("python_packages", "packages")
                };
                let current = &state["executor"][field];
                let installing = current["installing"] == true;
                let installed = current["ready"] == true;
                let names = current["modules"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>();
                if node {
                    println!(
                        "隔离计算工具 · Node.js {}\n可运行 JavaScript 和部分 TypeScript。所有已绑定设备可在自动验证开启时使用，结果会提供给本轮模型。",
                        agent_runner::javascript::VERSION
                    );
                } else {
                    println!("隔离计算工具\n{}", names.join(" · "));
                }
                if let Some(issue) = current["issue"].as_str() {
                    println!("{issue}");
                }
                let question = if installed && node {
                    "移除隔离区的 Node.js？项目文件不受影响"
                } else if installed {
                    "移除本机缓存的依赖？已保存的结果不变"
                } else if installing {
                    "正在下载，取消准备？"
                } else {
                    if state["executor"]["auto_checks"] != true {
                        bail!("请先在主设备上允许隔离区自动验证。");
                    }
                    if node {
                        "从 nodejs.org 下载约 60 MB 并校验？仅供本机隔离运行，不改变系统配置"
                    } else {
                        "从 PyPI 下载约 8 MB 依赖并校验？仅供临时隔离计算使用"
                    }
                };
                if !confirm(question)? {
                    return Ok(());
                }
                let enabled = !installing && !installed;
                self.api(json!({"op":action,"enabled":enabled})).await?;
                if enabled {
                    let mut shown = None;
                    loop {
                        let state = self.api(json!({"op":"status"})).await?;
                        let p = &state["executor"][field];
                        if p["ready"] == true {
                            println!(
                                "{}",
                                if node {
                                    "Node.js 已就绪。"
                                } else {
                                    "依赖已就绪。"
                                }
                            );
                            break;
                        }
                        if p["installing"] != true {
                            bail!("{}", p["issue"].as_str().unwrap_or("已取消下载。"))
                        }
                        let percent = 100 * p["bytes"].as_u64().unwrap_or_default()
                            / p["total"].as_u64().unwrap_or(1).max(1);
                        if shown != Some(percent) {
                            println!("正在下载和校验 {percent}%");
                            shown = Some(percent);
                        }
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                } else {
                    println!(
                        "{}",
                        if node {
                            "本机未保留隔离区 Node.js。"
                        } else {
                            "本机未保留常用依赖。"
                        }
                    )
                }
            }
            "--allow-checks" | "--deny-checks" => {
                let enabled = op == "--allow-checks";
                if enabled {
                    println!(
                        "允许所有已绑定设备发起的对话在主设备隔离运行 Python 和已准备的 Node.js，每次最长 20 秒。只读选中副本，不能联网或改动原件。输出会交给本轮模型。"
                    );
                    if !confirm("开启自动验证？")? {
                        return Ok(());
                    }
                }
                self.api(json!({"op":"auto_checks","enabled":enabled}))
                    .await?;
                println!(
                    "{}",
                    if enabled {
                        "已允许自动验证。"
                    } else {
                        "自动验证已关闭。"
                    }
                );
            }
            "--tools" => self.tools().await?,
            "--windows" => self.windows().await?,
            "--enable-python" | "--disable-python" => {
                let enabled = op == "--enable-python";
                let owner = state["active"]["id"].as_str().unwrap_or_default();
                self.api(json!({"op":"executor","enabled":enabled,"workspace":owner}))
                    .await?;
                println!(
                    "{}",
                    if enabled {
                        "本机执行端已开启。每次设备请求仍需本人确认。"
                    } else {
                        "本机计算和已登记工具已停用。"
                    }
                )
            }
            _ => unreachable!(),
        }
        Ok(())
    }

    async fn windows(&self) -> Result<()> {
        loop {
            let state = self.api(json!({"op":"status"})).await?;
            let owner = state["active"]["id"].as_str().unwrap_or_default();
            let env = &state["windows"];
            println!("\n独立环境 · 只有你绑定的设备能打开现场");
            for (name, entry) in [
                ("1 独立浏览器", &env["browser"]),
                ("2 虚拟桌面", &env["desktop"]),
                ("3 离线网页预览", &state["preview"]),
            ] {
                let status = if entry["ready"] == true {
                    "就绪"
                } else if entry["enabled"] == true {
                    "已启用"
                } else if entry["saved"] == true {
                    "已关闭，保留数据"
                } else {
                    "未启用"
                };
                println!(" {name} · {status}");
                if let Some(note) = entry["problem"].as_str() {
                    println!("   {note}")
                }
            }
            if owner.is_empty() && state["preview"]["ready"] == true {
                println!(
                    " 4 自动检查离线网页 · {}",
                    if state["preview"]["checks"] == true {
                        "已启用"
                    } else {
                        "未启用"
                    }
                );
            }
            let name = match ask("选择要设置的环境，0 返回", "0")?.as_str() {
                "1" => "browser",
                "2" => "desktop",
                "4" if owner.is_empty() && state["preview"]["ready"] == true => {
                    let enabled = state["preview"]["checks"] != true;
                    if confirm(if enabled {
                        "允许已绑定设备发起的对话在本机临时浏览器检查工作副本，并将页面文字和截图发给当前模型？"
                    } else {
                        "停止后续自动检查网页？"
                    })? {
                        self.api(json!({"op":"page_checks","enabled":enabled}))
                            .await?;
                    }
                    continue;
                }
                "3" => {
                    let enabled = state["preview"]["enabled"] != true;
                    if confirm(if enabled {
                        "启用离线预览？需普通账号、Python 3 和 Chromium，不访问网络。"
                    } else {
                        "关闭离线预览？"
                    })? {
                        self.api(json!({"op":"preview","workspace":owner,"enabled":enabled}))
                            .await?;
                    }
                    continue;
                }
                "0" => return Ok(()),
                _ => continue,
            };
            let item = &env[name];
            let on = item["enabled"] == true;
            let saved = item["saved"] == true;
            let mut cmd = json!({"op":"set_window","workspace":owner,"window":name,"enabled":!on});
            if on {
                if !confirm("关闭会结束当前现场，未保存的工作可能丢失。确认关闭并保留数据？")?
                {
                    continue;
                }
            } else {
                if saved {
                    match ask("1 重新开启  2 永久清除这个独立环境的数据  0 返回", "0")?.as_str()
                    {
                        "1" => (),
                        "2" => {
                            if confirm(
                                "将永久删除专用浏览器资料或虚拟磁盘副本，无法恢复。确认清除？",
                            )? {
                                cmd["erase"] = json!(true);
                                cmd["enabled"] = json!(false);
                                self.api(cmd).await?;
                            }
                            continue;
                        }
                        _ => continue,
                    }
                }
                if name == "browser" {
                    println!(
                        "需要普通用户、Chromium 和 Python 3。专用资料与个人浏览器分开，持久登录供已绑定设备使用。仅允许公开 HTTPS 站点。"
                    );
                    println!("选择公共 DNS 时，解析服务会收到网站域名。");
                    let dns = match ask("域名解析  1 系统  2 Cloudflare  3 Google", "1")?.as_str()
                    {
                        "1" => "system",
                        "2" => "cloudflare",
                        "3" => "google",
                        _ => continue,
                    };
                    cmd["dns"] = json!(dns);
                } else {
                    println!(
                        "需要 QEMU x86_64 和 1.5 GB 可用内存。只运行专用磁盘副本，不连接网络，不共享本机文件。"
                    );
                    if !saved {
                        let path = ask(
                            "可启动的 x86 原始磁盘 .img 或 .raw 的绝对路径（留空取消）",
                            "",
                        )?;
                        if path.is_empty() {
                            continue;
                        }
                        cmd["image"] = json!(path);
                    }
                }
                if !confirm("允许已绑定设备查看和操作这个独立环境？")? {
                    continue;
                }
                println!("正在检查环境。导入磁盘时请等候。");
            }
            match self.api(cmd).await {
                Ok(_) => println!("已更新。"),
                Err(e) => println!("设置未完成。{e:#}"),
            }
        }
    }

    async fn add_mcp(&self, owner: &str) -> Result<()> {
        println!("输入 HTTPS、回环 HTTP 或本机 stdio 程序完整路径。地址中请勿放密钥。");
        let path = ask("MCP 地址或程序路径，留空取消", "")?;
        if path.is_empty()
            || !confirm("读取列表会连接服务，或以本机账号启动程序。确认信任并读取？")?
        {
            return Ok(());
        }
        let response = self
            .api(json!({"op":"inspect_mcp","workspace":owner,"path":path}))
            .await?;
        let choices = response.as_array().context("无法查看可用工具。")?;
        for (n, item) in choices.iter().enumerate() {
            println!(
                " {}  {}  {}",
                n + 1,
                item["mcp"]["name"].as_str().unwrap_or(""),
                item["description"].as_str().unwrap_or("").escape_debug()
            )
        }
        let n = ask("选择工具序号，0 返回", "0")?
            .parse::<usize>()
            .unwrap_or(0);
        let Some(item) = n.checked_sub(1).and_then(|v| choices.get(v)) else {
            return Ok(());
        };
        let action = &item["mcp"];
        println!(
            "参数说明\n{}",
            serde_json::to_string_pretty(&action["schema"])?
        );
        println!("工具名和参数说明将发给模型，执行前会在对话中请求确认。");
        let title = ask("工具名称", action["name"].as_str().unwrap_or_default())?;
        let impact = ask("调用会产生什么影响，留空取消", "")?;
        if impact.is_empty() {
            return Ok(());
        }
        let seconds = ask("最长等待秒数", "60")?
            .parse::<u32>()
            .context("请输入整数秒。")?;
        if confirm("确认登记这个工具？")? {
            self.api(json!({"op":"register_program","workspace":owner,"spec":{"path":path,"mcp":action,"title":title,"impact":impact,"seconds":seconds,"input":false}})).await?;
            println!("已登记。开启执行端后可在对话中请求。")
        }
        Ok(())
    }

    async fn tools(&self) -> Result<()> {
        loop {
            let state = self.api(json!({"op":"status"})).await?;
            let owner = state["active"]["id"].as_str().unwrap_or_default();
            let tools = state["executor"]["tools"]
                .as_array()
                .map_or(&[][..], |v| v.as_slice());
            println!(
                "\n本机工具 · {}",
                if state["executor"]["enabled"] == true {
                    "执行端已开启"
                } else {
                    "执行端未开启"
                }
            );
            for (i, t) in tools.iter().enumerate() {
                println!(
                    " {}  {} · 最长 {} 秒{}\n    {}",
                    i + 1,
                    t["title"].as_str().unwrap_or_default(),
                    t["seconds"],
                    if t["input"] == true {
                        " · 需文件"
                    } else {
                        ""
                    },
                    t["impact"].as_str().unwrap_or_default()
                );
            }
            if tools.is_empty() {
                println!("尚未登记工具。")
            }
            match ask("1 登记  2 移除  3 接入 MCP  0 返回", "0")?.as_str() {
                "3" => {
                    if let Err(e) = self.add_mcp(owner).await {
                        println!("没有完成登记。{e:#}")
                    }
                }
                "0" => return Ok(()),
                "1" => {
                    println!(
                        "只登记自己信任的程序。每次启动都要确认，程序以当前账号权限运行，可联网、写文件和操作设备。更新后须重新登记。"
                    );
                    let title = ask("工具名称（提供给模型，留空取消）", "")?;
                    if title.is_empty() {
                        continue;
                    }
                    let path = ask("本机可执行文件或 .py 的绝对路径（仅保存在本机）", "")?;
                    let impact = ask("具体影响，如启动仪器采集并写入读数", "")?;
                    let seconds = ask("最长运行秒数（1 至 86400）", "60")?
                        .parse::<u32>()
                        .context("请输入整数秒。")?;
                    let input = confirm("每次都要选择文件副本作为 input.bin？")?;
                    println!("程序从临时目录无参数启动。输出回到对话。");
                    if !confirm("确认登记？")? {
                        continue;
                    }
                    self.api(json!({"op":"register_program","workspace":owner,"spec":{"path":path,"title":title,"impact":impact,"seconds":seconds,"input":input}})).await?;
                    println!("已登记。开启执行端后可在对话中请求。")
                }
                "2" if !tools.is_empty() => {
                    let index = ask("要移除的工具编号（0 取消）", "0")?
                        .parse::<usize>()
                        .unwrap_or_default();
                    let Some(t) = index.checked_sub(1).and_then(|i| tools.get(i)) else {
                        continue;
                    };
                    if !confirm(&format!(
                        "确认移除「{}」？会尝试终止运行，已发生的操作无法撤销。",
                        t["title"].as_str().unwrap_or_default()
                    ))? {
                        continue;
                    }
                    self.api(json!({"op":"remove_program","key":t["key"],"workspace":owner}))
                        .await?;
                    println!("已移除工具，原文件仍在本机。");
                }
                _ => (),
            }
        }
    }

    async fn setup(&self, state: &Value, replace: bool) -> Result<()> {
        ensure!(state["active"].is_null(), "当前已连接其他主设备。");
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
            println!("安装完成，已沿用原主设备设置。设备地址 {address}");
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
            "主设备名称",
            host["device"]["name"].as_str().unwrap_or("我的服务器"),
        )?;
        let ip = if ips.len() == 1 {
            ips[0]
        } else {
            for (i, ip) in ips.iter().enumerate() {
                println!("  {}. {ip}", i + 1);
            }
            let n = ask("选择主设备所在网卡的编号", "1")?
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
        println!("主设备将在 {ip}:{port} 接收设备连接，其他设备使用 {endpoint}。");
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
        if !replacing && state["executor"]["enabled"] != true {
            self.offer_execution("").await?;
        }
        self.issue(None).await
    }

    async fn offer_execution(&self, workspace: &str) -> Result<()> {
        if confirm("本机也作为执行端？仅运行你逐次确认的隔离 Python 计算")? {
            match self
                .api(json!({"op":"executor","enabled":true,"workspace":workspace}))
                .await
            {
                Ok(_) => println!("本机已开启隔离计算。"),
                Err(e) => println!("已完成设备设置。执行端未开启。{e}"),
            }
        }
        Ok(())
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
            "只给自己的设备使用。加入后可读写项目、配置模型和搜索、确认执行。管理设备和导出加密备份由主设备单独设置。"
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
            "这台电脑已经是主设备，请勿连接到自己。"
        );
        if let Some(name) = state["active"]["name"].as_str() {
            println!("已经连接到“{name}”。");
            return Ok(());
        }
        let name = ask("本机名称", "Linux 设备")?;
        let code = zeroize::Zeroizing::new(ask("粘贴一整行连接码", "")?);
        let target = code
            .split('|')
            .nth(1)
            .and_then(|s| s.parse::<SocketAddrV4>().ok())
            .context("连接码不完整。")?;
        if !confirm(&format!("连接到自己的主设备 {target}？"))? {
            return Ok(());
        }
        let state = self
            .api(json!({"op":"join","name":name,"code":code.as_str(),"confirmed":target}))
            .await?;
        let waiting = &state["waiting"];
        if waiting["preapproved"] != true {
            println!(
                "请在主设备核对数字 {} 并允许连接。",
                waiting["digits"].as_str().context(REJECTED)?
            )
        }
        loop {
            let status = self.api(json!({"op":"poll"})).await?;
            if let Some(name) = status["active"]["name"].as_str() {
                println!("已连接到“{name}”。");
                self.offer_execution(status["active"]["id"].as_str().context(REJECTED)?)
                    .await?;
                return Ok(());
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
}

fn print_devices(rows: &[&Value], primary: &Value, me: &Value, pick: bool) -> Result<()> {
    for (index, p) in rows.iter().enumerate() {
        let device = &p["device"];
        let Some(id) = device["id"].as_str() else {
            continue;
        };
        let role = if device["id"] == primary["device"]["id"] {
            "主设备"
        } else {
            "客户端"
        };
        let status = if p["online"] == true {
            "在线"
        } else {
            "离线"
        };
        let worker = if p["executor"] != true {
            ""
        } else if p["online"] == true && p["ready"] != true {
            " · 执行端未就绪"
        } else {
            " · 执行端"
        };
        let here = if me == id { "（本机）" } else { "" };
        let platform = match device["platform"].as_str() {
            Some("windows") => "Windows",
            Some("linux") => "Linux",
            Some("android") => "Android",
            _ => "-",
        };
        let cpu = match device["architecture"].as_str() {
            Some("aarch64") => "ARM64",
            Some("x86_64") => "x86-64",
            _ => "-",
        };
        let label = p["label"].as_str().context(REJECTED)?;
        let version = device["version"].as_str().unwrap_or("-");
        if pick {
            println!(
                "  {}  {label}{here}  {platform} {cpu}  {role}{worker}  {status}",
                index + 1
            );
        } else {
            println!(
                "{label}{here}  {platform} {cpu}  {role}{worker}  {status}  {version}\n  {id}"
            );
        }
    }

    Ok(())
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
