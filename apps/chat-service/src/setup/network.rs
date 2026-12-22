//! Only reuse a local HTTP / mixed listener. Never read Clash configuration,
//! subscriber URLs, credentials, PAC scripts, or change the user's network.
use super::*;
use std::net::{SocketAddr, TcpStream};

const KEYS: [&str; 6] = [
    "HTTPS_PROXY",
    "https_proxy",
    "ALL_PROXY",
    "all_proxy",
    "HTTP_PROXY",
    "http_proxy",
];
const LOCAL: &str = "localhost,127.0.0.0/8,::1,10.0.0.0/8,172.16.0.0/12,192.168.0.0/16,169.254.0.0/16,fc00::/7,fe80::/10";
pub fn address(s: &str) -> Option<SocketAddr> {
    let s = s.trim().strip_prefix("http://").unwrap_or(s.trim());
    let s = s.strip_suffix('/').unwrap_or(s);
    let addr = if let Some(port) = s.strip_prefix("localhost:") {
        SocketAddr::from(([127, 0, 0, 1], port.parse().ok()?))
    } else {
        s.parse::<SocketAddr>().ok()?
    };
    (addr.ip().is_loopback() && addr.port() != 0).then_some(addr)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Network {
    pub proxy: Option<SocketAddr>,
    bypass: String,
}
impl Network {
    pub fn direct() -> Self {
        Self {
            proxy: None,
            bypass: LOCAL.to_owned(),
        }
    }
    pub fn selected(addr: SocketAddr) -> Result<Self> {
        ensure!(
            addr.ip().is_loopback() && addr.port() != 0,
            "仅支持本机 HTTP 或混合端口。"
        );
        let other = env::var("NO_PROXY")
            .or_else(|_| env::var("no_proxy"))
            .unwrap_or_default();
        Self::parse(&format!("{}\n{}", addr, other))
    }
    pub fn parse(input: &str) -> Result<Self> {
        if input.trim() == "direct" {
            return Ok(Self::direct());
        }
        let (addr, other) = input.split_once('\n').context("请重新选择联网方式。")?;
        let addr = address(addr).context("代理地址不是本机的 HTTP 端口。")?;
        let mut bypass = LOCAL.to_owned();
        for entry in other.split(',').map(str::trim).filter(|x| !x.is_empty()) {
            ensure!(
                entry
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".-_:/*[]".contains(&b)),
                "NO_PROXY 中有无法安全保留的条目。请检查系统设置。"
            );
            if !bypass.split(',').any(|item| item == entry) {
                bypass.push(',');
                bypass.push_str(entry);
            }
        }
        ensure!(bypass.len() <= 8192, "NO_PROXY 太长，请检查系统设置。");
        Ok(Self {
            proxy: Some(addr),
            bypass,
        })
    }
    pub fn encode(&self) -> String {
        self.proxy
            .map_or_else(|| "direct".to_owned(), |a| format!("{a}\n{}", self.bypass))
    }
    pub fn label(&self) -> String {
        self.proxy
            .map_or_else(|| "直接连接".to_string(), |a| format!("本机代理 {a}"))
    }
    pub fn apply(&self, cmd: &mut Command) {
        for k in KEYS {
            cmd.env_remove(k);
        }
        for key in ["NO_PROXY", "no_proxy"] {
            cmd.env(key, &self.bypass);
        }
        if let Some(addr) = self.proxy {
            for name in ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy"] {
                cmd.env(name, format!("http://{addr}"));
            }
        }
    }
    pub fn client(&self) -> Result<reqwest::Client> {
        // A desktop's inherited environment must not override the explicit choice.
        let mut builder = reqwest::Client::builder()
            .no_proxy()
            .https_only(true)
            .connect_timeout(Duration::from_secs(12))
            .read_timeout(Duration::from_secs(45))
            .user_agent(concat!("PersonalAgent-Setup/", env!("CARGO_PKG_VERSION")));
        if let Some(addr) = self.proxy {
            let proxy = reqwest::Proxy::https(format!("http://{addr}"))?
                .no_proxy(reqwest::NoProxy::from_string(&self.bypass));
            builder = builder.proxy(proxy);
        }
        Ok(builder.build()?)
    }
}

#[cfg(any(target_os = "linux", test))]
fn listeners(output: &str) -> Vec<SocketAddr> {
    output
        .lines()
        .filter_map(|line| {
            let (fields, process) = line.split_once("users:")?;
            let lower = process.to_ascii_lowercase();
            if !["(\"mihomo", "(\"clash", "(\"verge-mihomo"]
                .iter()
                .any(|s| lower.contains(s))
            {
                return None;
            }
            let socket = fields.split_whitespace().nth(3)?;
            let (ip, port) = socket.rsplit_once(':')?;
            match ip {
                "0.0.0.0" | "*" => address(&format!("127.0.0.1:{port}")),
                "[::]" => address(&format!("[::1]:{port}")),
                _ => address(socket),
            }
        })
        .collect()
}
#[cfg(target_os = "linux")]
fn system() -> (Option<SocketAddr>, Vec<SocketAddr>) {
    let sockets = Command::new("ss")
        .args(["-H", "-lntp"])
        .output()
        .ok()
        .map(|o| listeners(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default();
    (None, sockets)
}

#[cfg(any(windows, test))]
fn win_proxy(value: &str) -> Option<SocketAddr> {
    if !value.contains('=') {
        return address(value);
    }
    ["https", "http"].iter().find_map(|key| {
        value.split(';').find_map(|piece| {
            let (k, v) = piece.trim().split_once('=')?;
            k.eq_ignore_ascii_case(key).then(|| address(v)).flatten()
        })
    })
}
#[cfg(windows)]
fn system() -> (Option<SocketAddr>, Vec<SocketAddr>) {
    // Query just the effective local proxy and named listening processes.
    // No user strings enter this command. No changes to WinINET or WinHTTP.
    let Some(dir) = env::var_os("SystemRoot") else {
        return (Default::default(), vec![]);
    };
    let exe = PathBuf::from(dir).join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let mut cmd = hidden(&exe);
    let script = r#"$ErrorActionPreference='SilentlyContinue'
$p=Get-ItemProperty -LiteralPath 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Internet Settings' -Name ProxyEnable,ProxyServer
if ($p.ProxyEnable -eq 1) { 'proxy '+$p.ProxyServer }
$ids=@(Get-Process -Name 'clash*','mihomo*','verge-mihomo*' | ForEach-Object {$_.Id})
if ($ids.Length) { Get-NetTCPConnection -State Listen -OwningProcess $ids | ForEach-Object {
 if ($_.LocalAddress -in '127.0.0.1','0.0.0.0') {'127.0.0.1:'+$_.LocalPort}
 if ($_.LocalAddress -in '::1','::') {'[::1]:'+$_.LocalPort}
}}"#;
    let Ok(out) = cmd
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
    else {
        return (None, vec![]);
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let proxy = text
        .lines()
        .find_map(|l| l.strip_prefix("proxy ").and_then(win_proxy));
    (proxy, text.lines().filter_map(address).collect())
}
#[cfg(not(any(windows, target_os = "linux")))]
fn system() -> (Option<SocketAddr>, Vec<SocketAddr>) {
    (None, vec![])
}

// A controller and a mixed listener may share a process. Verify a tunnel
// to our own ephemeral loopback socket. No request leaves this machine.
fn http_listener(addr: SocketAddr) -> bool {
    fn check(addr: SocketAddr) -> io::Result<bool> {
        let wait = Duration::from_millis(480);
        let test = std::net::TcpListener::bind(("127.0.0.1", 0))?;
        let endpoint = test.local_addr()?;
        let mut socket = TcpStream::connect_timeout(&addr, wait)?;
        socket.set_read_timeout(Some(wait))?;
        socket.set_write_timeout(Some(wait))?;
        write!(
            socket,
            "CONNECT {endpoint} HTTP/1.1\r\nHost: {endpoint}\r\n\r\n"
        )?;
        let mut status = [0_u8; 12];
        socket.read_exact(&mut status)?;
        if !status.starts_with(b"HTTP/1.") || &status[9..] != b"200" {
            return Ok(false);
        }
        test.set_nonblocking(true)?;
        let probe = uuid::Uuid::new_v4();
        socket.write_all(probe.as_bytes())?;
        let start = Instant::now();
        while start.elapsed() < wait {
            match test.accept() {
                Ok((mut tunneled, _)) => {
                    tunneled.set_read_timeout(Some(wait))?;
                    let mut echoed = [0_u8; 16];
                    tunneled.read_exact(&mut echoed)?;
                    return Ok(&echoed == probe.as_bytes());
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10))
                }
                Err(e) => return Err(e),
            }
        }
        Ok(false)
    }
    check(addr).unwrap_or(false)
}
pub fn detect() -> Vec<(SocketAddr, &'static str)> {
    let (configured, ports) = system();
    let mut candidates = vec![];
    let explicit = KEYS
        .into_iter()
        .filter_map(|k| env::var(k).ok().and_then(|v| address(&v)))
        .chain(configured);
    for a in explicit {
        if candidates.iter().any(|(old, _)| *old == a) {
            continue;
        }
        let name = if ports.contains(&a) {
            "Clash / Mihomo"
        } else {
            "系统或终端代理"
        };
        if http_listener(a) {
            candidates.push((a, name))
        }
    }
    for a in ports.iter().copied().take(12) {
        if !candidates
            .iter()
            .any(|(old, _)| *old == a || old.port() == a.port())
            && http_listener(a)
        {
            candidates.push((a, "Clash / Mihomo"))
        }
    }
    candidates
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn requires_a_real_http_tunnel_even_for_a_named_process() {
        use std::net::TcpListener;
        for relay in [false, true] {
            let local = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let controller = local.local_addr().unwrap();
            let worker = thread::spawn(move || {
                let (mut conn, _) = local.accept().unwrap();
                conn.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                let mut reader = io::BufReader::new(conn.try_clone().unwrap());
                let mut first = String::new();
                reader.read_line(&mut first).unwrap();
                assert!(first.starts_with("CONNECT 127.0.0.1:"));
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap() == 0 || line.trim().is_empty() {
                        break;
                    }
                }
                // The control API can also return 200. The nonce must traverse
                // a CONNECT tunnel before we offer that port to the user.
                conn.write_all(b"HTTP/1.1 200 OK\r\n\r\n").unwrap();
                if relay {
                    let mut payload = [0; 16];
                    reader.read_exact(&mut payload).unwrap();
                    let endpoint = first.split_whitespace().nth(1).unwrap();
                    let mut upstream = TcpStream::connect(endpoint).unwrap();
                    upstream.write_all(&payload).unwrap();
                }
            });
            assert_eq!(http_listener(controller), relay);
            worker.join().unwrap();
        }
    }
    #[test]
    fn explicit_local_only() {
        let expected = address("localhost:7890").unwrap();
        assert_eq!(address("http://127.0.0.1:7890/"), Some(expected));
        assert_eq!(
            win_proxy("http=192.168.2.4:123;https=127.0.0.1:7890"),
            Some(expected)
        );
        for bad in [
            "127.0.0.1:0",
            "https://localhost:123",
            "http://user:secret@localhost:7890",
            "socks5://127.0.0.1:7890",
            "127.0.0.1:9000/subscription",
            "127.0.0.1:7890\nX=true",
            "example.org:1",
            "10.0.2.2:1000",
        ] {
            assert!(address(bad).is_none(), "{bad}");
        }
        let net = Network::parse("127.0.0.1:7890\nlocalhost, internal.test").unwrap();
        assert_eq!(Network::parse(&net.encode()).unwrap(), net);
        assert!(Network::parse("127.0.0.1:7890\nfoo\nX=bad").is_err());
        assert!(net.bypass.contains("internal.test") && net.bypass.contains("127.0.0.0/8"));
        assert_eq!(
            listeners(
                "LISTEN 0 1 127.0.0.1:19000 0.0.0.0:* users:((\"other\",pid=5))\nLISTEN 0 1 0.0.0.0:7890 0.0.0.0:* users:((\"mihomo\",pid=8))"
            ),
            vec![expected]
        );
    }
}
