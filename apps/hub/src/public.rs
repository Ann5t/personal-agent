//! Read-only public HTTPS. No cookies, credentials, cross-site redirects or
//! tool-supplied headers. Verify all addresses, then connect to one of those
//! addresses, even when using the locally configured HTTP proxy.
#[cfg(not(target_os = "android"))]
pub(crate) mod browser;
use agent_protocol::inbox::PublicDns;
use axum::body::Bytes;
use http_body_util::Empty;
use hyper::{Request, client::conn::http1, header};
use hyper_util::rt::TokioIo;
use reqwest::{Client, Response, redirect};
use std::{
    net::{IpAddr, SocketAddr},
    time::Duration,
};
use tokio::{
    net::{TcpStream, lookup_host},
    time::timeout,
};
use tokio_rustls::{
    TlsConnector,
    rustls::{ClientConfig, RootCertStore, pki_types::ServerName},
};
use url::Url;

pub(crate) const NETWORK: &str = "未能读取公开网页。请检查主设备的网络、代理和网站证书。";
const DNS: &str = "无法解析公开地址。使用虚拟地址的代理时，可在设置的搜索页更改公开网页解析。";
const BLOCKED: &str = "此链接不符合公开网页的读取条件，请通过原文核对。";
const ACCEPT: &str = "text/html, application/pdf, */*;q=0.8";
type Result<T> = std::result::Result<T, &'static str>;

pub(super) fn global(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let [a, b, c, d] = v.octets();
            !v.is_private()
                && !v.is_loopback()
                && !v.is_link_local()
                && !v.is_documentation()
                && a != 0
                && a < 224
                && !matches!(
                    (a, b, c, d),
                    (100, 64..=127, _, _)
                        | (192, 0, 0, _)
                        | (192, 88, 99, _)
                        | (198, 18..=19, _, _)
                        | (168, 63, 129, 16)
                )
        }
        IpAddr::V6(v) => {
            let [a, b, ..] = v.segments();
            (0x2000..=0x3fff).contains(&a)
                && !matches!(
                    (a, b),
                    (0x2001, 0..=0x01ff | 0x0db8) | (0x2002, _) | (0x3fff, 0..=0x0fff)
                )
        }
    }
}

fn local_http(raw: &str) -> Option<SocketAddr> {
    let raw = raw.strip_prefix("http://")?;
    let raw = raw.strip_suffix('/').unwrap_or(raw);
    let socket = if let Some(port) = raw.strip_prefix("localhost:") {
        SocketAddr::from(([127, 0, 0, 1], port.parse().ok()?))
    } else {
        raw.parse::<SocketAddr>().ok()?
    };
    (socket.ip().is_loopback() && socket.port() != 0).then_some(socket)
}

fn proxy() -> Result<Option<SocketAddr>> {
    for key in ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"] {
        if let Ok(value) = std::env::var(key)
            && !value.is_empty()
        {
            return local_http(value.trim())
                .map(Some)
                .ok_or("请在主设备配置本机 HTTP 代理。读取公开网页不使用带凭据的代理。");
        }
    }
    Ok(None)
}

async fn secure_dns(
    name: &str,
    resolver: PublicDns,
    proxy: Option<SocketAddr>,
) -> Result<Vec<SocketAddr>> {
    let endpoint = match resolver {
        PublicDns::Cloudflare => "https://cloudflare-dns.com/dns-query",
        PublicDns::Google => "https://dns.google/resolve",
        PublicDns::System => return Err(DNS),
    };
    // No URL path, query, search terms or credentials are included in a DNS lookup.
    let mut client = Client::builder()
        .no_proxy()
        .https_only(true)
        .redirect(redirect::Policy::none())
        .timeout(Duration::from_secs(6));
    if let Some(socket) = proxy {
        client = client.proxy(reqwest::Proxy::https(format!("http://{socket}")).map_err(|_| DNS)?);
    }
    let client = client.build().map_err(|_| DNS)?;
    let query = async |kind: &'static str, code: i64| -> Result<Vec<SocketAddr>> {
        let mut reply = client
            .get(endpoint)
            .query(&[("name", name), ("type", kind)])
            .header(header::ACCEPT, "application/dns-json")
            .send()
            .await
            .map_err(|_| DNS)?;
        if !reply.status().is_success() {
            return Err(DNS);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = reply.chunk().await.map_err(|_| DNS)? {
            if bytes.len() + chunk.len() > 65536 {
                return Err(DNS);
            }
            bytes.extend_from_slice(&chunk);
        }
        let body: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| DNS)?;
        if body["Status"].as_i64() != Some(0)
            || body["Question"][0]["type"].as_i64() != Some(code)
            || !body["Question"][0]["name"]
                .as_str()
                .is_some_and(|n| n.trim_end_matches('.').eq_ignore_ascii_case(name))
        {
            return Err(DNS);
        }
        let mut answers = Vec::new();
        if let Some(list) = body["Answer"].as_array() {
            for entry in list {
                if entry["type"].as_i64() != Some(code) {
                    continue;
                }
                let ip = entry["data"]
                    .as_str()
                    .ok_or(DNS)?
                    .parse::<IpAddr>()
                    .map_err(|_| DNS)?;
                if !global(ip) {
                    return Err(BLOCKED);
                }
                answers.push(SocketAddr::new(ip, 443))
            }
        }
        Ok(answers)
    };
    let (v4, v6) = tokio::join!(query("A", 1), query("AAAA", 28));
    if matches!(v4, Err(BLOCKED)) || matches!(v6, Err(BLOCKED)) {
        return Err(BLOCKED);
    }
    Ok(v4
        .unwrap_or_default()
        .into_iter()
        .chain(v6.unwrap_or_default())
        .collect())
}

async fn addresses(
    name: &str,
    resolver: PublicDns,
    proxy: Option<SocketAddr>,
) -> Result<Vec<SocketAddr>> {
    let list = if resolver == PublicDns::System {
        timeout(Duration::from_secs(5), lookup_host((name, 443)))
            .await
            .map_err(|_| DNS)?
            .map_err(|_| DNS)?
            .collect::<Vec<_>>()
    } else {
        secure_dns(name, resolver, proxy).await?
    };
    if list.is_empty() || list.len() > 64 || list.iter().any(|a| !global(a.ip())) {
        return Err(DNS);
    }
    Ok(list)
}

// HTTP CONNECT accepts only the already verified numeric address. TLS still
// authenticates the original hostname end-to-end inside that tunnel.
pub(crate) fn client_tls() -> anyhow::Result<ClientConfig> {
    let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    #[expect(deprecated, reason = "same ring provider as the device transport")]
    let provider = tokio_rustls::rustls::crypto::ring::default_provider();
    let cfg = ClientConfig::builder_with_provider(std::sync::Arc::new(provider))
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(cfg)
}

async fn tunnel(server: SocketAddr, target: SocketAddr, url: &Url) -> Option<Response> {
    let socket = TcpStream::connect(server).await.ok()?;
    let (mut send, con) = http1::handshake(TokioIo::new(socket)).await.ok()?;
    tokio::spawn(con.with_upgrades());
    let addr = target.to_string();
    let request = Request::connect(addr.as_str())
        .header(header::HOST, &addr)
        .body(Empty::<Bytes>::new())
        .ok()?;
    let mut reply = send.send_request(request).await.ok()?;
    if !reply.status().is_success() {
        return None;
    }
    let stream = TokioIo::new(hyper::upgrade::on(&mut reply).await.ok()?);
    let cfg = client_tls().ok()?;
    let host = url.domain()?;
    let tls = TlsConnector::from(std::sync::Arc::new(cfg))
        .connect(ServerName::try_from(host.to_owned()).ok()?, stream)
        .await
        .ok()?;
    let (mut send, conn) = http1::handshake(TokioIo::new(tls)).await.ok()?;
    tokio::spawn(conn);
    let path = &url[url::Position::BeforePath..url::Position::AfterQuery];
    let request = Request::get(path)
        .header(header::HOST, host)
        .header(header::ACCEPT, ACCEPT)
        .header(header::ACCEPT_ENCODING, "identity")
        .header(header::CONNECTION, "close")
        .body(Empty::<Bytes>::new())
        .ok()?;
    let result = send.send_request(request).await.ok()?;
    Some(Response::from(result.map(reqwest::Body::wrap)))
}

pub(crate) async fn read(url: &Url, resolver: PublicDns) -> Result<Response> {
    let target = agent_domain::inbox::documents::public_page(url.as_str()).ok_or(BLOCKED)?;
    let host = target.domain().ok_or(BLOCKED)?;
    let via = proxy()?;
    let list = addresses(host, resolver, via).await?;
    let res = if let Some(socket) = via {
        let mut found = None;
        for address in list.iter().take(3) {
            if let Ok(Some(response)) =
                timeout(Duration::from_secs(8), tunnel(socket, *address, &target)).await
            {
                found = Some(response);
                break;
            }
        }
        found.ok_or(NETWORK)?
    } else {
        let agent = Client::builder()
            .https_only(true)
            .no_proxy()
            .redirect(redirect::Policy::none())
            .retry(reqwest::retry::never())
            .referer(false)
            .resolve_to_addrs(host, &list)
            .timeout(Duration::from_secs(90))
            .connect_timeout(Duration::from_secs(7))
            .build()
            .map_err(|_| NETWORK)?;
        let response = agent
            .get(target)
            .header(header::ACCEPT, ACCEPT)
            .header(header::ACCEPT_ENCODING, "identity")
            .send()
            .await
            .map_err(|_| NETWORK)?;
        if !list.contains(&response.remote_addr().ok_or(NETWORK)?) {
            return Err(BLOCKED);
        }
        response
    };
    if res.status() != reqwest::StatusCode::OK {
        return Err(if res.status().is_redirection() {
            "网页需要跳转，请从原文打开。"
        } else {
            "网站没有返回公开内容，请从原文打开。"
        });
    }
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn local_proxy_receives_only_numeric_connect_before_tls() -> anyhow::Result<()> {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let proxy = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let socket = proxy.local_addr()?;
        let handler = tokio::spawn(async move {
            let (conn, _) = proxy.accept().await?;
            let mut reader = BufReader::new(conn);
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") && reader.read_line(&mut headers).await? > 0 {}
            reader
                .get_mut()
                .write_all(
                    b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await?;
            Ok::<_, std::io::Error>(headers)
        });
        let target = "8.8.4.4:443".parse()?;
        let sample = Url::parse("https://public.example.org/notice.pdf?private=do-not-send")?;
        assert!(
            timeout(Duration::from_secs(3), tunnel(socket, target, &sample))
                .await?
                .is_none()
        );
        let headers = handler.await??;
        assert!(headers.starts_with("CONNECT 8.8.4.4:443 HTTP/1.1\r\n"));
        assert!(
            !headers.contains("public.example")
                && !headers.contains("private")
                && !headers.contains("notice")
        );
        Ok(())
    }
    #[test]
    fn explicit_local_route() {
        for good in [
            "http://127.0.0.1:7890",
            "http://localhost:9000/",
            "http://[::1]:80",
        ] {
            assert!(local_http(good).is_some());
        }
        for bad in [
            "http://host:80",
            "http://192.168.0.9:7844",
            "https://127.0.0.1:8000",
            "http://127.0.0.1:0",
            "http://user:pass@localhost:80",
            "http://localhost:9900/path",
        ] {
            assert!(local_http(bad).is_none());
        }
    }
}
