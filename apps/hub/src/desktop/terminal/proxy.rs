//! Linux host preferences. Only the installed user service reads this file.
//! Never source shell profiles, edit global proxy settings or copy credentials.
use super::{Local, ask, confirm, session_file};
use anyhow::{Context, Result, bail, ensure};
use serde_json::json;
use std::{
    env, fs,
    io::{ErrorKind, Write},
    net::{SocketAddr, TcpStream},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    process::Command,
    time::Duration,
};

const UNIT: &str = "personal-agent.service";
const HEADER: &str = "# io.github.ann5t.personalagent https proxy\n";
const BYPASS: &str = "localhost,127.0.0.0/8,::1,10.0.0.0/8,172.16.0.0/12,192.168.0.0/16,169.254.0.0/16,fc00::/7,fe80::/10";

// Accept only an explicit local HTTP or mixed listener. A subscription URL,
// controller secret, SOCKS-only port or authenticated URL is not transferable.
fn address(input: &str) -> Option<SocketAddr> {
    let raw = input.strip_prefix("http://").unwrap_or(input);
    let raw = raw.strip_suffix('/').unwrap_or(raw);
    let addr = if let Some(port) = raw.strip_prefix("localhost:") {
        SocketAddr::from(([127, 0, 0, 1], port.parse().ok()?))
    } else {
        raw.parse::<SocketAddr>().ok()?
    };
    (addr.ip().is_loopback() && addr.port() != 0).then_some(addr)
}

fn detected() -> Option<SocketAddr> {
    [
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
        "HTTP_PROXY",
        "http_proxy",
    ]
    .iter()
    .filter_map(|name| env::var(name).ok())
    .find_map(|s| address(&s))
}

fn clash_ports() -> Vec<u16> {
    let Ok(out) = Command::new("ss").args(["-H", "-lntp"]).output() else {
        return vec![];
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|row| {
            let (sockets, processes) = row.split_once("users:")?;
            let name = processes.to_ascii_lowercase();
            if !(name.contains("(\"mihomo") || name.contains("(\"clash")) {
                return None;
            }
            sockets
                .split_whitespace()
                .nth(3)?
                .rsplit_once(':')?
                .1
                .parse()
                .ok()
        })
        .collect()
}

fn label(addr: SocketAddr, ports: &[u16]) -> String {
    let kind = if ports.contains(&addr.port()) {
        "Clash / Mihomo"
    } else {
        "本机 HTTP 代理"
    };
    format!("{kind}（{addr}）")
}

fn port_prompt() -> Result<Option<SocketAddr>> {
    let port = ask("本机 HTTP 或混合端口，回车取消", "")?;
    if port.is_empty() {
        return Ok(None);
    }
    Ok(Some(
        address(&format!("127.0.0.1:{port}")).context("请填写 1 到 65535 的端口号。")?,
    ))
}

fn render(addr: Option<SocketAddr>, exclusions: &str) -> Result<String> {
    let Some(addr) = addr else {
        return Ok(HEADER.into());
    };
    let mut skip = BYPASS.to_owned();
    ensure!(exclusions.len() <= 4096, "NO_PROXY 太长，保留原设置。");
    for entry in exclusions
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        ensure!(
            entry
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".-_:/*[]".contains(&c)),
            "NO_PROXY 中有无法安全保存的条目，保留原设置。"
        );
        if !skip.split(',').any(|item| item == entry) {
            skip.push(',');
            skip.push_str(entry);
        }
    }
    Ok(format!(
        "{HEADER}HTTPS_PROXY=http://{addr}\nNO_PROXY={skip}\n"
    ))
}

fn saved(path: &Path) -> Result<Option<String>> {
    let meta = match path.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    const BUSY: &str = "代理配置文件由其他程序管理，未修改。";
    ensure!(
        meta.is_file()
            && meta.uid() == fs::metadata("/proc/self")?.uid()
            && meta.mode() & 0o077 == 0
            && meta.len() < 8192,
        BUSY
    );
    let s = fs::read_to_string(path)?;
    ensure!(s.starts_with(HEADER), BUSY);
    Ok(Some(s))
}

fn store(path: &Path, body: &str) -> Result<()> {
    let tmp = path.with_file_name(format!(".proxy-{}", agent_protocol::new_id()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    let result = file
        .write_all(body.as_bytes())
        .and_then(|_| file.sync_all())
        .and_then(|_| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    Ok(result?)
}

fn systemctl(action: &str) -> Result<bool> {
    Ok(Command::new("systemctl")
        .args(["--user", "--quiet", action, UNIT])
        .status()?
        .success())
}

fn apply(
    path: &Path,
    previous: Option<&str>,
    addr: Option<SocketAddr>,
    installing: bool,
) -> Result<()> {
    let exceptions = env::var("NO_PROXY")
        .or_else(|_| env::var("no_proxy"))
        .unwrap_or_default();
    let text = render(addr, &exceptions)?;
    if Some(text.as_str()) == previous {
        println!("设置没有变化。");
        return Ok(());
    }
    if let Some(a) = addr {
        ensure!(
            TcpStream::connect_timeout(&a, Duration::from_secs(1)).is_ok(),
            "连不上本机代理 {a}。请检查 Clash 和 HTTP 或混合端口，原设置未改变。"
        );
    }
    let restart = !installing && systemctl("is-active")?;
    if !installing {
        let next = addr.map_or_else(
            || "恢复服务默认网络设置".to_string(),
            |a| format!("主服务 HTTPS 使用 {a}"),
        );
        let effect = if restart {
            "会短暂重启主服务并中断当前连接"
        } else {
            "下次启动生效"
        };
        if !confirm(&format!("{next}。{effect}，确认？"))? {
            return Ok(());
        }
    }
    ensure!(
        saved(path)?.as_deref() == previous,
        "代理设置已有变化，请重新选择。"
    );
    store(path, &text)?;
    if restart && !matches!(systemctl("try-restart"), Ok(true)) {
        if let Some(old) = previous {
            store(path, old)?
        } else {
            fs::remove_file(path)?
        }
        let _ = systemctl("start");
        bail!("重启失败，已恢复原配置。请检查主服务状态。");
    }
    if addr.is_some() {
        println!("已保存主服务的 HTTPS 代理。可用“检测主服务网络”核对两个接口。")
    } else {
        println!("使用服务默认网络设置。")
    }
    Ok(())
}

fn check() -> Result<()> {
    ensure!(systemctl("is-active")?, "请先启动后台服务。");
    crate::runtime()?.block_on(async {
        let client = Local::open(session_file()?).await?;
        ensure!(
            client.api(json!({"op":"current"})).await?["active"].is_null(),
            "此设备连接了其他主服务，请到主服务上检测。"
        );
        println!("正在从主服务测试 OpenAI，不发送账号凭据，不调用模型。");
        let data = client
            .request(
                "api",
                "",
                json!({"op":"chatgpt","input":{"action":"check"}}),
            )
            .await?;
        for (host, key) in [("auth.openai.com", "auth"), ("api.openai.com", "models")] {
            println!("{host}  {}", data[key].as_str().unwrap_or("没有结果"));
        }
        Ok(())
    })
}

pub(super) fn configure(app: &Path, installing: bool) -> Result<()> {
    let path = app.with_file_name("https-proxy.env");
    let config = dirs::config_dir()
        .context("找不到设置目录。")?
        .join("systemd/user")
        .join(UNIT);
    ensure!(
        config.symlink_metadata().is_ok_and(|m| m.is_file())
            && fs::read_to_string(config)?.starts_with("# io.github.ann5t.personalagent\n"),
        "请在安装了后台服务的设备上设置。"
    );
    let detected = detected();
    let ports = clash_ports();
    if installing {
        if saved(&path)?.is_some() || (detected.is_none() && ports.is_empty()) {
            return Ok(());
        }
        let found = detected.map_or_else(
            || "本机正在运行的 Clash / Mihomo".into(),
            |a| label(a, &ports),
        );
        let enable = confirm(&format!("发现{found}。主服务访问外部 HTTPS 时使用它？"))?;
        let selected = if !enable {
            None
        } else if detected.is_some() {
            detected
        } else {
            port_prompt()?
        };
        return apply(&path, None, selected, true);
    }
    loop {
        let before = saved(&path)?;
        let current = before
            .as_deref()
            .and_then(|s| s.lines().find_map(|l| l.strip_prefix("HTTPS_PROXY=")))
            .and_then(address)
            .map_or_else(|| "使用服务默认网络".to_owned(), |a| label(a, &ports));
        println!("\n主服务 HTTPS  ·  {current}");
        if let Some(a) = detected {
            println!("  1  使用检测到的{}", label(a, &ports));
        } else {
            println!("  1  输入本机 HTTP 或混合端口");
        }
        println!("  2  检测主服务网络\n  3  恢复服务默认网络");
        if detected.is_some() {
            println!("  4  输入其他本机端口");
        }
        println!("  0  返回");
        let choice = ask("请选择", "0")?;
        let next = match choice.as_str() {
            "1" if detected.is_some() => detected,
            "1" | "4" if detected.is_some() || choice == "1" => match port_prompt()? {
                None => continue,
                some => some,
            },
            "2" => {
                if let Err(err) = check() {
                    println!("{err}");
                }
                continue;
            }
            "3" => None,
            "0" => return Ok(()),
            _ => continue,
        };
        if let Err(err) = apply(&path, before.as_deref(), next, false) {
            println!("{err}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_http_proxies_are_transferable() {
        let local = address("http://localhost:7888/").unwrap();
        assert_eq!(local, address("127.0.0.1:7888").unwrap());
        assert!(address("http://[::1]:7888").is_some());
        for wrong in [
            "https://127.0.0.1:8080",
            "socks5://127.0.0.1:7890",
            "http://127.0.0.1:0",
            "http://me:secret@127.0.0.1:7890",
            "http://127.0.0.1:7890/subscription",
            "http://10.0.0.2:3128",
            "http://example.invalid:8080",
            "127.0.0.1:8080\nNEW=true",
        ] {
            assert!(address(wrong).is_none());
        }
        let s = render(Some(local), "localhost,internal.test, .example.org,::1").unwrap();
        assert_eq!(s.lines().count(), 3);
        assert!(s.contains("HTTPS_PROXY=http://127.0.0.1:7888\n"));
        assert!(s.ends_with(",internal.test,.example.org\n"));
        assert!(render(Some(local), "localhost\nNEW=oops").is_err());
        assert_eq!(render(None, "").unwrap(), HEADER);
    }
}
