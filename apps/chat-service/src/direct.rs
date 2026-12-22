//! TLS endpoint in the same process as the chat owner. Never expose its control protocol.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::Path,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{self, ServerConfig, pki_types::PrivatePkcs8KeyDer},
};
use uuid::Uuid;

fn hash(b: &[u8]) -> String {
    Sha256::digest(b)
        .iter()
        .map(|v| format!("{v:02x}"))
        .collect()
}
fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}
fn private(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut f = tempfile::NamedTempFile::new_in(path.parent().context("profile")?)?;
    f.write_all(bytes)?;
    f.as_file().sync_all()?;
    f.persist_noclobber(path)?;
    Ok(())
}
pub fn invitation_addresses(first: &str, configured: &[String]) -> Vec<String> {
    // A manually forwarded address may be intended for just this invitation.
    // Never append private addresses to an unrelated custom invite.
    let mut result = vec![first.to_string()];
    if configured.iter().any(|v| v == first) {
        result.extend(configured.iter().filter(|s| s.as_str() != first).cloned());
    }
    result
}

pub fn invite(dir: &Path, address: &str) -> Result<()> {
    println!("{}", issue(dir, address)?);
    Ok(())
}
pub fn issue(dir: &Path, address: &str) -> Result<String> {
    issue_role(dir, address, false)
}
pub fn issue_role(dir: &Path, address: &str, executor: bool) -> Result<String> {
    let address = crate::pairing::address::list(address)
        .map_err(anyhow::Error::msg)?
        .join(",");
    let pin = hash(&fs::read(dir.join("server.der"))?);
    let secret = Uuid::new_v4().simple().to_string();
    let expires = now()? + 600;
    let prefix = if executor {
        "executor-invite"
    } else {
        "invite"
    };
    let scheme = if executor { "px1" } else { "pa1" };
    private(
        &dir.join(format!("{prefix}-{}", hash(secret.as_bytes()))),
        expires.to_string().as_bytes(),
    )?;
    Ok(format!("{scheme} {address} {pin} {secret}"))
}
struct Offer {
    password: String,
    secret: String,
    expires: std::time::Instant,
    tries: u8,
}
static OFFERS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, Offer>>> =
    std::sync::LazyLock::new(Default::default);
pub fn offer(ticket: &str) -> Result<String> {
    let secret = ticket.split_whitespace().nth(3).context("ticket")?;
    let mut all = OFFERS.lock().unwrap();
    all.retain(|_, o| o.expires > std::time::Instant::now());
    ensure!(all.len() < 1000, "pending invitations");
    loop {
        let random = Uuid::new_v4();
        let n = u64::from_le_bytes(random.as_bytes()[..8].try_into().unwrap());
        let code = format!("{:011}", n % 100_000_000_000);
        let key = &code[..3];
        if all.contains_key(key) {
            continue;
        }
        all.insert(
            key.to_string(),
            Offer {
                password: code.clone(),
                secret: secret.to_string(),
                expires: std::time::Instant::now() + Duration::from_secs(600),
                tries: 5,
            },
        );
        return Ok(code);
    }
}
async fn redeem<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    remote: &mut T,
    auth: &Value,
    pin: &str,
) -> Result<Value> {
    use ring::hmac;
    use spake2::{Ed25519Group, Identity, Password, Spake2};
    let key = auth["lookup"].as_str().context("lookup")?;
    let (code, secret) = {
        let mut all = OFFERS.lock().unwrap();
        let entry = all.get_mut(key).context("expired")?;
        ensure!(
            entry.expires > std::time::Instant::now() && entry.tries > 0,
            "expired"
        );
        entry.tries -= 1;
        (entry.password.clone(), entry.secret.clone())
    };
    let (state, msg) = Spake2::<Ed25519Group>::start_b(
        &Password::new(code.as_bytes()),
        &Identity::new(b"pa-client-v1"),
        &Identity::new(pin.as_bytes()),
    );
    let mut hello = [0; 33];
    remote.read_exact(&mut hello).await?;
    let shared = state
        .finish(&hello)
        .map_err(|_| anyhow::anyhow!("invalid handshake"))?;
    let proof = hmac::Key::new(hmac::HMAC_SHA256, &shared);
    remote.write_all(&msg).await?;
    remote
        .write_all(hmac::sign(&proof, b"server").as_ref())
        .await?;
    remote.flush().await?;
    let mut token = [0; 64];
    let mut tag = [0; 32];
    remote.read_exact(&mut token).await?;
    remote.read_exact(&mut tag).await?;
    hmac::verify(&proof, &token, &tag).map_err(|_| anyhow::anyhow!("denied"))?;
    Ok(
        json!({"invite":secret,"token":std::str::from_utf8(&token)?,"executor":auth["executor"]==true}),
    )
}
fn authenticate(dir: &Path, auth: &Value) -> Result<String> {
    let token = auth["token"].as_str().context("missing token")?;
    ensure!(
        token.len() == 64 && token.bytes().all(|c| c.is_ascii_hexdigit()),
        "invalid device"
    );
    let verifier = hash(token.as_bytes());
    let (trusted, invitation) = if auth["executor"] == true {
        ("executor-trusted", "executor-invite")
    } else {
        ("trusted", "invite")
    };
    let file = dir.join(format!("{trusted}-{verifier}"));
    if !file.is_file() {
        let code = auth["invite"].as_str().context("not enrolled")?;
        let ticket = dir.join(format!("{invitation}-{}", hash(code.as_bytes())));
        let until = fs::read_to_string(&ticket)?.parse::<u64>()?;
        fs::remove_file(ticket)?; // atomic consumption, even on simultaneous attempts
        ensure!(now()? < until, "expired");
        private(&file, Uuid::new_v4().simple().to_string().as_bytes())?;
    }
    Ok(fs::read_to_string(file)?)
}
pub fn start(
    dir: &Path,
    socket: std::net::TcpListener,
    workers: crate::execution::remote::Registry,
    endpoints: &[String],
) -> Result<std::net::SocketAddr> {
    let paths = Arc::new(endpoints.join(","));
    ensure!(
        paths.len() <= crate::pairing::address::WIRE_LIMIT,
        "too many addresses"
    );
    let path = dir.join("server.der");
    let key = dir.join("server.key");
    if !path.exists() && !key.exists() {
        let id = rcgen::generate_simple_self_signed(vec!["personal-agent.local".to_owned()])?;
        private(&key, &id.signing_key.serialize_der())?;
        private(&path, id.cert.der())?;
    }
    let cert = fs::read(path)?;
    #[allow(deprecated)]
    let mut cfg =
        ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_no_client_auth()
            .with_single_cert(
                vec![cert.clone().into()],
                PrivatePkcs8KeyDer::from(fs::read(key)?).into(),
            )?;
    cfg.alpn_protocols = vec![crate::pairing::PROTOCOL.to_vec()];
    let tls = TlsAcceptor::from(Arc::new(cfg));
    let bound = socket.local_addr()?;
    socket.set_nonblocking(true)?;
    super::diagnostics::record("listening", None, None, None, None);
    let dir = dir.to_owned();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    std::thread::spawn(move || {
        runtime.block_on(async move {
            let listener = TcpListener::from_std(socket).expect("listener");
            while let Ok((mut stream, _)) = listener.accept().await {
                let (tls, dir, cert) = (tls.clone(), dir.clone(), cert.clone());
                let workers = workers.clone();
                let paths = paths.clone();
                tokio::spawn(async move {
                    let init = async {
                        stream.set_nodelay(true)?;
                        stream.write_u32(cert.len() as u32).await?;
                        stream.write_all(&cert).await?;
                        let mut remote = tls.accept(stream).await?;
                        ensure!(
                            remote.get_ref().1.alpn_protocol() == Some(crate::pairing::PROTOCOL),
                            crate::pairing::DIFFERENT_PREVIEW
                        );
                        let size = remote.read_u16().await?;
                        let mut bytes = vec![0; size as usize];
                        remote.read_exact(&mut bytes).await?;
                        let auth: Value = serde_json::from_slice(&bytes)?;
                        let auth = if auth["lookup"].is_string() {
                            redeem(&mut remote, &auth, &hash(&cert)).await?
                        } else {
                            auth
                        };
                        let Ok(device) = authenticate(&dir, &auth) else {
                            remote.write_u8(0).await?;
                            remote.flush().await?;
                            anyhow::bail!("denied")
                        };
                        remote.write_u8(1).await?;
                        remote.write_u16(paths.len() as u16).await?;
                        remote.write_all(paths.as_bytes()).await?;
                        remote.flush().await?;
                        Ok::<_, anyhow::Error>((remote, device, auth["executor"] == true))
                    };
                    if let Ok(Ok((remote, device, executor))) =
                        tokio::time::timeout(Duration::from_secs(12), init).await
                    {
                        if executor {
                            // A compute credential never reaches the chat control socket.
                            let runtime = tokio::runtime::Handle::current();
                            tokio::task::spawn_blocking(move || {
                                let _ = runtime.block_on(workers.serve(&dir, device, remote));
                            });
                            return;
                        }
                        let Ok(Ok(local)) =
                            tokio::task::spawn_blocking(move || super::transport::dial(&dir)).await
                        else {
                            return;
                        };
                        if local.set_nonblocking(true).is_err() {
                            return;
                        }
                        let Ok(local) = TcpStream::from_std(local) else {
                            return;
                        };
                        let _ = forward(remote, local, device).await;
                    }
                });
            }
        })
    });
    Ok(bound)
}
async fn forward(
    remote: tokio_rustls::server::TlsStream<TcpStream>,
    local: TcpStream,
    device: String,
) -> Result<()> {
    let (read, mut out) = tokio::io::split(remote);
    let (input, mut writer) = local.into_split();
    let mut requests = BufReader::new(read).lines();
    let mut responses = BufReader::new(input).lines();
    let mut first = true;
    let mut beat = tokio::time::interval(Duration::from_secs(6));
    let timeout = Duration::from_secs(24);
    let mut last = tokio::time::Instant::now();
    loop {
        let line = tokio::select! {
            next=requests.next_line()=>{
                let Some(line)=next? else {break};
                last=tokio::time::Instant::now();
                let mut v:Value=serde_json::from_str(&line)?;
                let op=v["op"].as_str().context("operation")?;
                if first {
                    ensure!(op=="attach","attach first");
                    v["device"]=json!(device);
                    v["paired"]=json!(true);
                    first=false;
                } else if op=="pong"{continue}
                else {ensure!(op!="attach" && !op.starts_with("--"),"invalid operation");}
                tokio::time::timeout(timeout,writer.write_all(format!("{v}\n").as_bytes())).await??;
                continue
            }
            next=responses.next_line()=>{let Some(line)=next? else {break};line}
            _=beat.tick()=>{ensure!(last.elapsed()<timeout,"idle");json!({"event":"ping"}).to_string()}
        };
        tokio::time::timeout(timeout, async {
            out.write_all(line.as_bytes()).await?;
            out.write_all(b"\n").await?;
            out.flush().await
        })
        .await??;
    }
    Ok(())
}

#[test]
fn executor_credentials_do_not_grant_chat_access_and_vice_versa() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    for (role, prefix, token) in [
        (true, "executor-invite", "a".repeat(64)),
        (false, "invite", "b".repeat(64)),
    ] {
        let path = dir.join(format!("{prefix}-{}", hash(b"one-use")));
        fs::write(&path, (now()? + 60).to_string())?;
        assert!(
            authenticate(
                dir,
                &json!({"invite":"one-use","executor":!role,"token":token})
            )
            .is_err()
        );
        let id = authenticate(
            dir,
            &json!({"invite":"one-use","executor":role,"token":token}),
        )?;
        assert_eq!(
            id,
            authenticate(dir, &json!({"executor":role,"token":token}))?
        );
        assert!(authenticate(dir, &json!({"executor":!role,"token":token})).is_err());
        assert!(!path.exists());
    }
    Ok(())
}

#[test]
fn invitations_are_single_use_and_retries_keep_identity() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let ticket = dir.join(format!("invite-{}", hash(b"first")));
    fs::write(&ticket, (now().unwrap() + 60).to_string()).unwrap();
    let v = json!({"invite":"first","token":"a".repeat(64)});
    let id = authenticate(dir, &v).unwrap();
    assert_eq!(
        authenticate(dir, &json!({"token":"a".repeat(64)})).unwrap(),
        id
    );
    assert!(authenticate(dir, &json!({"invite":"first","token":"b".repeat(64)})).is_err());
    fs::write(ticket, "0").unwrap();
    assert!(authenticate(dir, &json!({"invite":"first","token":"b".repeat(64)})).is_err());
}

#[tokio::test]
async fn a_slow_or_wrong_first_address_never_gets_credentials() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let advertised = vec![
        "192.168.5.25:38126".to_string(),
        "host.example:41234".to_string(),
    ];
    let addr = start(
        dir,
        std::net::TcpListener::bind("127.0.0.1:0")?,
        Default::default(),
        &advertised,
    )?;
    let wrong = TcpListener::bind(("127.0.0.1", 0)).await?;
    let ticket = issue(dir, &addr.to_string())?;
    let mut info = json!({"address":wrong.local_addr()?.to_string(),"addresses":[addr],
        "pin":hash(&fs::read(dir.join("server.der"))?),
        "invite":ticket.split_whitespace().last(),"token":"b".repeat(64)});
    for slow in [false, true] {
        info["address"] = json!(wrong.local_addr()?);
        info["addresses"] = json!([addr]);
        let server = async {
            let (mut s, _) = wrong.accept().await?;
            if !slow {
                s.write_u32(4).await?;
                s.write_all(b"fail").await?;
                s.flush().await?;
            }
            ensure!(s.read_u8().await.is_err(), "data sent to different host");
            Ok::<_, anyhow::Error>(())
        };
        let (client, server) = tokio::join!(crate::pairing::connect(&mut info, false), server);
        server?;
        drop(client?);
        assert_eq!(info["address"], addr.to_string());
        assert_eq!(info["addresses"], json!(advertised));
        info.as_object_mut().unwrap().remove("invite");
    }
    let credentials = fs::read_dir(dir)?
        .flatten()
        .filter(|f| f.file_name().to_string_lossy().starts_with("trusted-"))
        .count();
    assert_eq!(credentials, 1);
    Ok(())
}

#[tokio::test]
async fn client_verifies_the_release_before_sending_invitation_or_device_data() -> Result<()> {
    use crate::pairing::{PROTOCOL, PairFailure};
    let id = rcgen::generate_simple_self_signed(vec!["personal-agent.local".to_owned()])?;
    let cert = id.cert.der();
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let mut info = json!({"address":listener.local_addr()?.to_string(), "pin":hash(cert),
        "invite":"unused", "token":"a".repeat(64)});
    for protocol in [
        None,
        Some(b"personal-agent/other".as_slice()),
        Some(PROTOCOL),
    ] {
        #[allow(deprecated)]
        let mut config =
            ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_protocol_versions(&[&rustls::version::TLS13])?
                .with_no_client_auth()
                .with_single_cert(
                    vec![cert.clone()],
                    PrivatePkcs8KeyDer::from(id.signing_key.serialize_der()).into(),
                )?;
        config.alpn_protocols = protocol.into_iter().map(<[u8]>::to_vec).collect();
        let service = async {
            let (mut socket, _) = listener.accept().await?;
            socket.write_u32(cert.len() as u32).await?;
            socket.write_all(cert).await?;
            let connection = TlsAcceptor::from(Arc::new(config)).accept(socket).await;
            if protocol.is_some_and(|p| p != PROTOCOL) {
                ensure!(connection.is_err(), "foreign protocol accepted");
            } else {
                let mut stream = connection?;
                if protocol.is_none() {
                    ensure!(
                        stream.read_u8().await.is_err(),
                        "unexpected registration byte"
                    );
                } else {
                    let mut data = vec![0u8; stream.read_u16().await? as usize];
                    stream.read_exact(&mut data).await?;
                    ensure!(
                        serde_json::from_slice::<Value>(&data)?["invite"] == "unused",
                        "missing invitation"
                    );
                    stream.write_u8(1).await?;
                    stream.write_u16(0).await?;
                    stream.flush().await?;
                }
            }
            Ok::<_, anyhow::Error>(())
        };
        let (client, server) = tokio::join!(crate::pairing::connect(&mut info, false), service);
        server?;
        if protocol == Some(PROTOCOL) {
            drop(client?);
        } else {
            let error = client.err().context("unexpected pairing")?;
            assert!(
                matches!(
                    error.downcast_ref::<PairFailure>(),
                    Some(PairFailure::Version)
                ),
                "{error}"
            );
            assert_eq!(info["invite"], "unused");
        }
    }
    Ok(())
}
