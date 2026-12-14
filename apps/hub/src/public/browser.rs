//! Per-browser network gate. The browser has no direct DNS mapping, and
//! authenticates each CONNECT with a random value delivered by private pipe.
//! TLS remains between Chromium and the public origin. The gate never reads TLS.
use super::{Duration, PublicDns, SocketAddr, TcpStream, addresses, proxy, timeout};
use agent_domain::inbox::documents::public_page;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional},
    net::TcpListener,
    task::{JoinHandle, JoinSet},
};

pub(crate) struct Gate {
    pub port: u16,
    pub password: String,
    guard: JoinHandle<()>,
}
impl Drop for Gate {
    fn drop(&mut self) {
        self.guard.abort();
    }
}

impl Gate {
    pub async fn open(resolver: PublicDns) -> Result<Self> {
        let via = proxy().map_err(anyhow::Error::msg)?;
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let password = agent_protocol::new_id();
        let token = format!("Basic {}", STANDARD.encode(format!("window:{password}")));
        let guard = tokio::spawn(async move {
            let mut tasks = JoinSet::new();
            loop {
                tokio::select! {
                    connection=listener.accept()=>{
                        let Ok((sock,peer))=connection else{break;};
                        if !peer.ip().is_loopback() || tasks.len()>=128 {continue;}
                        let pass=token.clone();
                        tasks.spawn(async move{
                            let mut browser=sock;
                            let Ok(Ok(mut outside))=timeout(Duration::from_secs(18),allow(&mut browser,&pass,resolver,via)).await else{return};
                            let _=copy_bidirectional(&mut browser,&mut outside).await;
                        });
                    }
                    _=tasks.join_next(),if !tasks.is_empty()=>{}
                }
            }
        });
        Ok(Self {
            port,
            password,
            guard,
        })
    }
}
async fn headers(stream: &mut TcpStream) -> Result<String> {
    let mut buf = [0; 8192];
    let mut used = 0;
    loop {
        let count = stream.read(&mut buf[used..]).await?;
        ensure!(count > 0, "incomplete");
        used += count;
        if buf[..used].windows(4).any(|v| v == b"\r\n\r\n") {
            ensure!(buf[..used].ends_with(b"\r\n\r\n"), "unexpected data");
            return Ok(std::str::from_utf8(&buf[..used])?.to_owned());
        }
    }
}

fn target(line: &str) -> Option<&str> {
    let host = line
        .strip_prefix("CONNECT ")?
        .strip_suffix(":443 HTTP/1.1")?;
    let url = public_page(&format!("https://{host}/"))?;
    (url.domain()? == host).then_some(host)
}
async fn allow(
    browser: &mut TcpStream,
    auth: &str,
    resolver: PublicDns,
    via: Option<SocketAddr>,
) -> Result<TcpStream> {
    let block = headers(browser).await?;
    let mut lines = block.split("\r\n");
    let host = target(lines.next().unwrap_or_default()).context("public HTTPS only")?;
    if !lines
        .filter_map(|l| l.split_once(':'))
        .any(|(k, v)| k.eq_ignore_ascii_case("proxy-authorization") && v.trim() == auth)
    {
        browser.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"personal-window\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await?;
        anyhow::bail!("local session required")
    }
    let allowed = addresses(host, resolver, via)
        .await
        .map_err(anyhow::Error::msg)?;
    for ip in allowed.iter().take(4) {
        let Ok(Ok(out)) = timeout(Duration::from_secs(5), connect(*ip, via)).await else {
            continue;
        };
        browser
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await?;
        return Ok(out);
    }
    anyhow::bail!("site not available")
}
async fn connect(ip: SocketAddr, via: Option<SocketAddr>) -> Result<TcpStream> {
    ensure!(
        ip.port() == 443 && super::global(ip.ip()),
        "public site required"
    );
    if let Some(local) = via {
        let mut proxy = TcpStream::connect(local).await?;
        proxy
            .write_all(format!("CONNECT {ip} HTTP/1.1\r\nHost: {ip}\r\n\r\n").as_bytes())
            .await?;
        let reply = headers(&mut proxy).await?;
        ensure!(
            reply.starts_with("HTTP/1.1 200 ") || reply.starts_with("HTTP/1.0 200 "),
            "route unavailable"
        );
        Ok(proxy)
    } else {
        Ok(TcpStream::connect(ip).await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn blocks_unpaired_requests_and_private_targets() -> Result<()> {
        let gate = Gate::open(PublicDns::System).await?;
        let mut sock = TcpStream::connect(("127.0.0.1", gate.port)).await?;
        sock.write_all(b"CONNECT example.org:443 HTTP/1.1\r\nHost: example.org\r\n\r\n")
            .await?;
        assert!(headers(&mut sock).await?.starts_with("HTTP/1.1 407 "));
        for value in [
            "localhost",
            "192.168.0.5",
            "[::1]",
            "127.1",
            "example.org/path",
            "n@a.com",
            "site.local",
            "www.example.org?x",
            "0x7f000001",
        ] {
            assert!(
                target(&format!("CONNECT {value}:443 HTTP/1.1")).is_none(),
                "{value}"
            );
        }
        assert!(target("CONNECT example.org:443 HTTP/1.1").is_some());
        assert!(target("CONNECT example.org:80 HTTP/1.1").is_none());
        assert!(connect("127.0.0.1:443".parse()?, None).await.is_err());
        Ok(())
    }
}
