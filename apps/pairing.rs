//! Shared certificate pinning and one-time pairing for direct clients and
//! dedicated compute connections. The server enforces different credentials.
#[path = "pair_endpoint.rs"]
pub(crate) mod address;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{sync::Arc, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_rustls::{
    TlsConnector,
    rustls::{self, ClientConfig, RootCertStore},
};
// Only one release is offered. Never send even an invite lookup until
// both ends have agreed to exactly this application protocol.
pub const PROTOCOL: &[u8] = concat!("personal-agent/", env!("CARGO_PKG_VERSION")).as_bytes();
pub const DIFFERENT_PREVIEW: &str = concat!(
    "两端版本不同。请将各端都安装为 ",
    env!("CARGO_PKG_VERSION"),
    "，再重新配对。"
);
#[derive(Debug)]
pub enum PairFailure {
    Version,
    Changed,
    Denied,
}
impl std::fmt::Display for PairFailure {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(match self {
            Self::Version => DIFFERENT_PREVIEW,
            Self::Changed => "服务端身份与邀请不符。已停止连接，请核对地址和邀请。",
            Self::Denied => "邀请无效、已使用或已过期。请换一份新邀请。",
        })
    }
}
impl std::error::Error for PairFailure {}
pub type Secure = tokio_rustls::client::TlsStream<tokio::net::TcpStream>;
// Dial candidates with a head start for the private network. Only the
// winning TLS connection receives a proof, invitation or device token.
async fn dial(addr: String, expected: Option<String>) -> Result<(Secure, String, String)> {
    let mut socket = tokio::net::TcpStream::connect(&addr).await?;
    socket.set_nodelay(true)?;
    let size = socket.read_u32().await?;
    ensure!(size <= 65536, "certificate");
    let mut cert = vec![0; size as usize];
    socket.read_exact(&mut cert).await?;
    let pin: String = Sha256::digest(&cert)
        .iter()
        .map(|v| format!("{v:02x}"))
        .collect();
    if let Some(expected) = expected {
        ensure!(expected == pin, PairFailure::Changed);
    }
    let mut roots = RootCertStore::empty();
    roots.add(cert.into())?;
    #[allow(deprecated)]
    let mut cfg =
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_root_certificates(roots)
            .with_no_client_auth();
    cfg.alpn_protocols = vec![PROTOCOL.to_vec()];
    let tls = TlsConnector::from(Arc::new(cfg))
        .connect("personal-agent.local".try_into()?, socket)
        .await
        .map_err(|err| {
            if matches!(
                err.get_ref()
                    .and_then(|source| source.downcast_ref::<rustls::Error>()),
                Some(rustls::Error::AlertReceived(
                    rustls::AlertDescription::NoApplicationProtocol
                ))
            ) {
                anyhow::Error::from(PairFailure::Version)
            } else {
                err.into()
            }
        })?;
    ensure!(
        tls.get_ref().1.alpn_protocol() == Some(PROTOCOL),
        PairFailure::Version
    );
    Ok((tls, addr, pin))
}

fn candidates(info: &Value) -> Result<Vec<String>> {
    let current = address::endpoint(info["address"].as_str().context("address")?)
        .map_err(anyhow::Error::msg)?;
    if info["short"].is_string() {
        return Ok(vec![current]);
    }
    let mut all = vec![current];
    if let Some(values) = info["addresses"].as_array() {
        ensure!(values.len() <= address::LIMIT, "too many addresses");
        for value in values {
            let item = address::endpoint(value.as_str().context("address")?)
                .map_err(anyhow::Error::msg)?;
            if !all.contains(&item)
                && address::local_endpoint(&item) == address::local_endpoint(&all[0])
            {
                all.push(item);
            }
        }
    }
    all.sort_by_key(|s| {
        !s.parse::<std::net::SocketAddr>()
            .is_ok_and(|a| address::private(a.ip()))
    });
    Ok(all)
}

async fn select(info: &Value) -> Result<(Secure, String, String)> {
    let pin = if info["short"].is_string() {
        None
    } else {
        Some(info["pin"].as_str().context("pin")?.to_owned())
    };
    let mut choices = candidates(info)?.into_iter();
    let mut jobs = tokio::task::JoinSet::new();
    jobs.spawn(dial(choices.next().context("address")?, pin.clone()));
    let mut failure = None;
    let until = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let next = if choices.len() == 0 {
            until
        } else {
            until.min(tokio::time::Instant::now() + Duration::from_millis(350))
        };
        if let Ok(Some(result)) = tokio::time::timeout_at(next, jobs.join_next()).await {
            match result? {
                Ok(ready) => return Ok(ready),
                Err(e) if e.is::<PairFailure>() || failure.is_none() => failure = Some(e),
                Err(_) => (),
            }
        }
        if tokio::time::Instant::now() >= until {
            break;
        }
        if let Some(addr) = choices.next() {
            jobs.spawn(dial(addr, pin.clone()));
        } else if jobs.is_empty() {
            break;
        }
    }
    Err(failure.unwrap_or_else(|| anyhow::anyhow!("主服务连接超时。")))
}
async fn open(info: &mut Value, executor: bool) -> Result<Secure> {
    let (mut tls, chosen, pin) = select(info).await?;
    if let Some(code) = info["short"].as_str().map(str::to_owned) {
        use ring::hmac;
        use spake2::{Ed25519Group, Identity, Password, Spake2};
        ensure!(
            code.len() == 11 && code.bytes().all(|b| b.is_ascii_digit()),
            "invalid code"
        );
        let auth = serde_json::to_vec(&json!({"lookup":&code[..3],"executor":executor}))?;
        let (state, msg) = Spake2::<Ed25519Group>::start_a(
            &Password::new(code.as_bytes()),
            &Identity::new(b"pa-client-v1"),
            &Identity::new(pin.as_bytes()),
        );
        tls.write_u16(auth.len().try_into()?).await?;
        tls.write_all(&auth).await?;
        tls.write_all(&msg).await?;
        tls.flush().await?;
        let mut hello = [0; 33];
        let mut tag = [0; 32];
        tls.read_exact(&mut hello)
            .await
            .map_err(|_| PairFailure::Denied)?;
        tls.read_exact(&mut tag).await?;
        let shared = state.finish(&hello).map_err(|_| PairFailure::Denied)?;
        let proof = hmac::Key::new(hmac::HMAC_SHA256, &shared);
        hmac::verify(&proof, b"server", &tag).map_err(|_| PairFailure::Denied)?;
        let token = info["token"].as_str().context("token")?.as_bytes();
        tls.write_all(token).await?;
        tls.write_all(hmac::sign(&proof, token).as_ref()).await?;
    } else {
        let auth = serde_json::to_vec(
            &json!({"executor":executor,"token":info["token"],"invite":info["invite"]}),
        )?;
        tls.write_u16(auth.len().try_into()?).await?;
        tls.write_all(&auth).await?;
    }
    tls.flush().await?;
    ensure!(tls.read_u8().await? == 1, PairFailure::Denied);
    let count = tls.read_u16().await? as usize;
    ensure!(count <= address::WIRE_LIMIT, "入口列表过长");
    let mut buf = vec![0; count];
    tls.read_exact(&mut buf).await?;
    let routes = if buf.is_empty() {
        Vec::new()
    } else {
        address::list(std::str::from_utf8(&buf)?).map_err(anyhow::Error::msg)?
    };
    ensure!(
        !routes.iter().any(|v| address::local_endpoint(v)),
        "不能转向本机"
    );
    info.as_object_mut().context("profile")?.remove("short");
    info["pin"] = json!(pin);
    info["address"] = json!(chosen);
    info["addresses"] = json!(routes);
    Ok(tls)
}
pub async fn connect(info: &mut Value, executor: bool) -> Result<Secure> {
    tokio::time::timeout(Duration::from_secs(12), open(info, executor)).await?
}
