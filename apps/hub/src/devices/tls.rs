//! The one-time invitation carries an explicit trust anchor. No OS root, HTTP
//! fallback, redirects, proxy, or DNS lookup is involved in peer traffic.
use super::network;
use agent_domain::Invalid;
use anyhow::{Context, Result, bail};
use axum::Router;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as BASE64};
use hyper::server::conn::http1;
use hyper_util::{
    rt::{TokioIo, TokioTimer},
    service::TowerToHyperService,
};
use reqwest::{Client, RequestBuilder};
use serde::{Deserialize, Serialize};
use std::{
    net::{Ipv4Addr, SocketAddr, SocketAddrV4},
    sync::Arc,
    time::Duration,
};
use tokio::{
    net::TcpListener,
    task::{JoinHandle, JoinSet},
    time::timeout,
};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{
        self, ServerConfig,
        pki_types::{CertificateDer, PrivatePkcs8KeyDer},
    },
};

const NAME: &str = "peer.personal-agent.invalid";
const BAD_INVITE: Invalid = Invalid("邀请不完整。请重新扫码，或完整粘贴电脑上的邀请。");
pub(super) const UNAVAILABLE: Invalid =
    Invalid("连不上主设备。请检查主设备是否运行，设备能否访问它的地址和端口。");
pub(super) const REVOKED: Invalid =
    Invalid("此设备已被移除或授权失效。忘记这条连接后，可用新的连接码加入。");

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Identity {
    certificate: String,
    key: String,
}
impl Identity {
    pub fn create() -> Result<Self> {
        let keys = rcgen::generate_simple_self_signed(vec![NAME.to_string()])?;
        Ok(Self {
            certificate: BASE64.encode(keys.cert.der()),
            key: BASE64.encode(keys.signing_key.serialize_der()),
        })
    }
    pub fn contact(&self, address: SocketAddrV4) -> Contact {
        Contact {
            address,
            certificate: self.certificate.clone(),
        }
    }
    pub fn same_host(&self, contact: &Contact) -> bool {
        self.certificate == contact.certificate
    }
    pub async fn listen(
        &self,
        ip: Ipv4Addr,
        port: u16,
        endpoint: Option<SocketAddrV4>,
    ) -> Result<Listener> {
        network::check(&network::interfaces(), ip, port, endpoint)?;
        // Keep a single provider across the six native builds. This pairing protocol
        // uses conventional TLS 1.3 and does not claim hybrid post-quantum exchange.
        #[expect(
            deprecated,
            reason = "0.23.49 marks ring for lack of hybrid key exchange"
        )]
        let provider = rustls::crypto::ring::default_provider();
        let server = ServerConfig::builder_with_provider(Arc::new(provider))
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(BASE64.decode(&self.certificate)?)],
                PrivatePkcs8KeyDer::from(BASE64.decode(&self.key)?).into(),
            )?;
        let listener = TcpListener::bind(SocketAddrV4::new(ip, port))
            .await
            .map_err(|_| Invalid("无法在这个地址开放连接。请确认网卡可用，设备端口未被占用。"))?;
        let port = listener.local_addr()?.port();
        Ok(Listener {
            socket: listener,
            address: SocketAddrV4::new(ip, port),
            acceptor: TlsAcceptor::from(Arc::new(server)),
        })
    }
}
pub(super) struct Listener {
    socket: TcpListener,
    pub address: SocketAddrV4,
    acceptor: TlsAcceptor,
}
impl Listener {
    pub fn serve(self, app: Router) -> Server {
        let handle = tokio::spawn(async move {
            let mut connections = JoinSet::new();
            loop {
                tokio::select! {
                    result=self.socket.accept(), if connections.len()<32=>{
                        let Ok((stream,_))=result else{
                            tokio::time::sleep(Duration::from_millis(200)).await;
                            continue;
                        };
                        let acceptor=self.acceptor.clone();
                        let service=TowerToHyperService::new(app.clone());
                        connections.spawn(async move{
                            let Ok(Ok(io))=timeout(Duration::from_secs(5),acceptor.accept(stream)).await else{return};
                            let mut io=tokio_io_timeout::TimeoutStream::new(io);
                            io.set_read_timeout(Some(Duration::from_secs(95)));
                            io.set_write_timeout(Some(Duration::from_secs(95)));
                            let run=http1::Builder::new()
                                .timer(TokioTimer::new())
                                .header_read_timeout(Duration::from_secs(6))
                                .max_buf_size(32*1024)
                                .serve_connection(TokioIo::new(Box::pin(io)),service);
                            let _=run.await;
                        });
                    },
                    _=connections.join_next(), if !connections.is_empty()=>{}
                }
            }
        });
        Server(handle)
    }
}
pub(super) struct Server(JoinHandle<()>);
impl Drop for Server {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Contact {
    pub address: SocketAddrV4,
    certificate: String,
}
impl Contact {
    pub fn code(&self, secret: &str) -> String {
        format!("PA1|{}|{}|{secret}", self.address, self.certificate)
    }
    pub fn parse(value: &str) -> Result<(Self, String)> {
        if value.len() > 2048 {
            bail!(BAD_INVITE)
        }
        let mut fields = value.trim().split('|');
        if fields.next() != Some("PA1") {
            bail!(BAD_INVITE)
        }
        let address = fields
            .next()
            .and_then(|s| s.parse::<SocketAddrV4>().ok())
            .filter(|addr| network::valid(*addr))
            .ok_or(BAD_INVITE)?;
        let certificate = fields
            .next()
            .filter(|s| (120..=1600).contains(&s.len()))
            .ok_or(BAD_INVITE)?
            .to_owned();
        let token = fields
            .next()
            .filter(|s| s.len() == 43 && BASE64.decode(s).is_ok())
            .ok_or(BAD_INVITE)?
            .to_owned();
        if fields.next().is_some() {
            bail!(BAD_INVITE)
        }
        Ok((
            Self {
                address,
                certificate,
            },
            token,
        ))
    }
    pub fn open(&self) -> Result<Channel> {
        if !network::valid(self.address) {
            bail!(BAD_INVITE)
        }
        let cert = reqwest::Certificate::from_der(
            &BASE64.decode(&self.certificate).map_err(|_| BAD_INVITE)?,
        )
        .map_err(|_| BAD_INVITE)?;
        let client = Client::builder()
            .no_proxy()
            .https_only(true)
            .http1_only()
            .min_tls_version(reqwest::tls::Version::TLS_1_3)
            .tls_built_in_root_certs(false)
            .add_root_certificate(cert)
            .resolve(NAME, SocketAddr::V4(self.address))
            .connect_timeout(Duration::from_secs(5))
            .read_timeout(Duration::from_secs(120))
            .pool_idle_timeout(Duration::from_secs(30))
            .pool_max_idle_per_host(4)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| BAD_INVITE)?;
        Ok(Channel {
            client,
            base: format!("https://{NAME}:{}", self.address.port()),
        })
    }
}

#[derive(Clone)]
pub(super) struct Channel {
    client: Client,
    base: String,
}
impl Channel {
    pub async fn backup(
        &self,
        password: zeroize::Zeroizing<Vec<u8>>,
        secret: &str,
        file: std::fs::File,
    ) -> Result<std::fs::File> {
        use tokio::io::{AsyncSeekExt, AsyncWriteExt};
        let mut response = self
            .client
            .post(format!("{}/v1/backup", self.base))
            .bearer_auth(secret)
            .body(axum::body::Bytes::from_owner(password))
            .send()
            .await
            .map_err(|_| UNAVAILABLE)?;
        let limit = match response.status() {
            reqwest::StatusCode::OK => {
                let size = response
                    .content_length()
                    .filter(|s| *s > 0)
                    .ok_or(UNAVAILABLE)?;
                let mut target = tokio::fs::File::from_std(file);
                let mut count = 0u64;
                let mut magic = Vec::with_capacity(4);
                while let Some(chunk) = response.chunk().await.map_err(|_| UNAVAILABLE)? {
                    count = count
                        .checked_add(chunk.len() as u64)
                        .filter(|c| *c <= size)
                        .ok_or(UNAVAILABLE)?;
                    if magic.len() < 4 {
                        magic.extend_from_slice(&chunk[..chunk.len().min(4 - magic.len())]);
                    }
                    target.write_all(&chunk).await?;
                }
                if count != size || magic != b"PABK" {
                    bail!(Invalid("备份文件不完整，请重新获取。"))
                }
                target.rewind().await?;
                return Ok(target.into_std().await);
            }
            reqwest::StatusCode::UNAUTHORIZED => bail!(REVOKED),
            reqwest::StatusCode::FORBIDDEN => {
                bail!(Invalid("请在主设备上允许已连接设备导出加密备份。"))
            }
            _ => 2048,
        };
        let size = response.content_length().unwrap_or_default();
        if size == 0 || size > limit as u64 {
            bail!(UNAVAILABLE)
        }
        let mut bytes = Vec::with_capacity(size as usize);
        while let Some(chunk) = response.chunk().await.map_err(|_| UNAVAILABLE)? {
            if bytes.len() + chunk.len() > size as usize {
                bail!(UNAVAILABLE)
            }
            bytes.extend_from_slice(&chunk);
        }
        if let Ok(json) = serde_json::from_slice::<serde_json::Value>(&bytes)
            && let Some(message) = json["error"].as_str().filter(|s| s.len() <= 900)
        {
            bail!(super::RemoteError(message.to_string()))
        }
        bail!(UNAVAILABLE)
    }
    pub async fn android_update(
        &self,
        item: &crate::mobile_update::Request,
        secret: &str,
    ) -> Result<Vec<u8>> {
        let mut response = self
            .client
            .post(format!("{}/v1/android-update", self.base))
            .json(item)
            .bearer_auth(secret)
            .send()
            .await
            .map_err(|_| UNAVAILABLE)?;
        let size = response.content_length().unwrap_or(0);
        if response.status() != reqwest::StatusCode::OK || !(1..=32 * 1024 * 1024).contains(&size) {
            bail!(UNAVAILABLE)
        }
        let mut data = Vec::with_capacity(size as usize);
        while let Some(chunk) = response.chunk().await.map_err(|_| UNAVAILABLE)? {
            if data.len() + chunk.len() > size as usize {
                bail!(UNAVAILABLE)
            }
            data.extend_from_slice(&chunk);
        }
        if data.len() != size as usize || agent_domain::digest(&data) != item.digest {
            bail!(Invalid("安装包不完整，请重新获取。"))
        }
        Ok(data)
    }

    pub async fn send(
        &self,
        path: &'static str,
        body: &impl Serialize,
        secret: Option<&str>,
    ) -> Result<serde_json::Value> {
        let call: RequestBuilder = self.client.post(format!("{}{path}", self.base)).json(body);
        let request = if let Some(token) = secret {
            call.bearer_auth(token)
        } else {
            call
        };
        let mut response = request.send().await.map_err(|_| UNAVAILABLE)?;
        let status = response.status();
        if status == reqwest::StatusCode::UNAUTHORIZED {
            bail!(REVOKED)
        }
        if status == reqwest::StatusCode::FORBIDDEN {
            bail!(Invalid(
                "主设备拒绝了这次操作（HTTP 403）。请在“我的设备”核对主设备版本和设置。"
            ))
        }
        if status == reqwest::StatusCode::GONE {
            bail!(Invalid(
                "邀请已使用、已取消或已过期。请在电脑上重新添加设备。"
            ))
        }
        if status == reqwest::StatusCode::CONFLICT {
            bail!(Invalid("设备版本不兼容，请在两端安装新版。"))
        }
        if status == reqwest::StatusCode::PAYLOAD_TOO_LARGE {
            bail!(Invalid("资料太大，请分批发送。"))
        }
        let mut bytes = Vec::new();
        while let Some(part) = response.chunk().await.map_err(|_| UNAVAILABLE)? {
            if bytes.len() + part.len() > 48 * 1024 * 1024 {
                bail!(Invalid("回复内容过大，请单独打开资料。"))
            }
            bytes.extend_from_slice(&part);
        }
        let data: serde_json::Value = serde_json::from_slice(&bytes).context(UNAVAILABLE)?;
        if !status.is_success() {
            if let Some(message) = data
                .get("error")
                .and_then(serde_json::Value::as_str)
                .filter(|s| s.len() <= 900)
            {
                bail!(super::RemoteError(message.to_string()))
            }
            bail!(UNAVAILABLE)
        }
        Ok(data)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_explicit_device_addresses_but_not_special_use_invites() {
        let own = Identity::create().unwrap();
        assert!(network::valid(SocketAddrV4::new(
            Ipv4Addr::new(100, 64, 12, 13),
            18443
        )));
        let code = own
            .contact(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 18400))
            .code(&BASE64.encode([5; 32]));
        assert!(Contact::parse(&code).is_ok());
        assert!(Contact::parse(&code.replace("127.0.0.1", "11.20.30.40")).is_ok());
        for host in [
            "0.0.0.0",
            "198.51.100.1",
            "169.254.169.254",
            "[::]",
            "localhost",
        ] {
            assert!(Contact::parse(&code.replace("127.0.0.1", host)).is_err());
        }
        assert!(Contact::parse(&code.replace(":18400", ":23")).is_err());
    }
    #[tokio::test]
    async fn certificate_from_another_invitation_is_rejected() {
        let owner = Identity::create().unwrap();
        let server = owner.listen(Ipv4Addr::LOCALHOST, 0, None).await.unwrap();
        let wrong = Identity::create().unwrap().contact(server.address);
        let correct = owner.contact(server.address);
        let _listener =
            server.serve(Router::new().route("/ping", axum::routing::post(|| async { "true" })));
        assert!(
            wrong
                .open()
                .unwrap()
                .send("/ping", &(), None)
                .await
                .is_err()
        );
        assert_eq!(
            correct
                .open()
                .unwrap()
                .send("/ping", &(), None)
                .await
                .unwrap(),
            true
        );
    }
}
