//! Look up only this host's network addresses, with the provider's local
//! metadata protocol. Never ask an internet echo service (which could see
//! the proxy), scan a subnet, or query a user-supplied host.
use super::*;
use reqwest::header::HeaderValue;
use std::net::Ipv4Addr;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum Provider {
    Ecs,
    Ec2,
    Gce,
}
pub(super) struct Mapping {
    pub inside: Ipv4Addr,
    pub outside: Ipv4Addr,
}

fn identify(product: &str, vendor: &str) -> Option<Provider> {
    let product = product.trim().to_ascii_lowercase();
    if product == "alibaba cloud ecs" || product == "alibaba cloud simple application server" {
        Some(Provider::Ecs)
    } else if vendor.trim().eq_ignore_ascii_case("Amazon EC2") {
        Some(Provider::Ec2)
    } else if product == "google compute engine" {
        Some(Provider::Gce)
    } else {
        None
    }
}
#[cfg(target_os = "linux")]
pub(super) fn detect() -> Option<Provider> {
    let read = |field: &str| {
        fs::read_to_string(Path::new("/sys/class/dmi/id").join(field)).unwrap_or_default()
    };
    identify(&read("product_name"), &read("sys_vendor"))
}
#[cfg(windows)]
pub(super) fn detect() -> Option<Provider> {
    let reg = PathBuf::from(env::var_os("SystemRoot")?).join("System32/reg.exe");
    let read = |field: &str| {
        let out = hidden(&reg)
            .args([
                "query",
                r"HKLM\HARDWARE\DESCRIPTION\System\BIOS",
                "/v",
                field,
            ])
            .output()
            .ok()?;
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .find_map(|s| s.split_once("REG_SZ").map(|(_, v)| v.trim().to_owned()))
    };
    identify(
        &read("SystemProductName").unwrap_or_default(),
        &read("SystemManufacturer").unwrap_or_default(),
    )
}
#[cfg(not(any(windows, target_os = "linux")))]
pub(super) fn detect() -> Option<Provider> {
    None
}

async fn limited(req: reqwest::RequestBuilder, max: usize) -> Option<String> {
    let mut resp = req.send().await.ok()?;
    if resp.status() != reqwest::StatusCode::OK
        || resp.content_length().is_some_and(|n| n > max as u64)
    {
        return None;
    }
    let mut data = Vec::new();
    while let Some(chunk) = resp.chunk().await.ok()? {
        if chunk.len() > max - data.len() {
            return None;
        }
        data.extend_from_slice(&chunk);
    }
    String::from_utf8(data).ok()
}

impl Provider {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Ecs => "阿里云 ECS",
            Self::Ec2 => "Amazon EC2",
            Self::Gce => "Google Compute Engine",
        }
    }
    pub(super) fn mapping(self) -> Option<Mapping> {
        let base = match self {
            Self::Ecs => "http://100.100.100.200",
            Self::Ec2 | Self::Gce => "http://169.254.169.254",
        };
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .ok()?
            .block_on(async {
                tokio::time::timeout(Duration::from_millis(2400), self.request(base))
                    .await
                    .ok()
                    .flatten()
            })
    }
    async fn request(self, base: &str) -> Option<Mapping> {
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_millis(500))
            .timeout(Duration::from_millis(850))
            .build()
            .ok()?;
        let (paths, header, value) = match self {
            Self::Gce => {
                let paths = [
                    "/computeMetadata/v1/instance/network-interfaces/0/ip",
                    "/computeMetadata/v1/instance/network-interfaces/0/access-configs/0/external-ip",
                ];
                (
                    paths.as_slice().to_owned(),
                    "metadata-flavor",
                    HeaderValue::from_static("Google"),
                )
            }
            Self::Ecs | Self::Ec2 => {
                let (header, ttl, paths) = if self == Self::Ecs {
                    (
                        "x-aliyun-ecs-metadata-token",
                        "x-aliyun-ecs-metadata-token-ttl-seconds",
                        vec![
                            "/latest/meta-data/private-ipv4",
                            "/latest/meta-data/eipv4",
                            "/latest/meta-data/public-ipv4",
                        ],
                    )
                } else {
                    (
                        "x-aws-ec2-metadata-token",
                        "x-aws-ec2-metadata-token-ttl-seconds",
                        vec![
                            "/latest/meta-data/local-ipv4",
                            "/latest/meta-data/public-ipv4",
                        ],
                    )
                };
                let session = zeroize::Zeroizing::new(
                    limited(
                        client
                            .put(format!("{base}/latest/api/token"))
                            .header(ttl, "30"),
                        2048,
                    )
                    .await?,
                );
                if session.trim().is_empty() {
                    return None;
                }
                let mut credential = HeaderValue::from_str(session.trim()).ok()?;
                credential.set_sensitive(true);
                (paths, header, credential)
            }
        };
        let read = |path: &str| {
            limited(
                client
                    .get(format!("{base}{path}"))
                    .header(header, value.clone()),
                64,
            )
        };
        let inside = read(paths[0]).await?.trim().parse::<Ipv4Addr>().ok()?;
        if !crate::pairing::address::private(inside.into()) {
            return None;
        }
        for path in &paths[1..] {
            if let Some(ip) = read(path)
                .await
                .and_then(|s| s.trim().parse::<Ipv4Addr>().ok())
                && super::sharing::public(ip.into())
            {
                return Some(Mapping {
                    inside,
                    outside: ip,
                });
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn provider_needs_specific_machine_evidence() {
        assert_eq!(identify("Alibaba Cloud ECS\n", ""), Some(Provider::Ecs));
        assert_eq!(identify("Google Compute Engine", ""), Some(Provider::Gce));
        assert_eq!(identify("test", "Amazon EC2"), Some(Provider::Ec2));
        for machine in ["iZ9999", "Virtual Machine", "WSL", "QEMU", "KVM", ""] {
            assert_eq!(identify(machine, ""), None);
        }
    }

    // Run the real HTTP client against a fixture bound only to loopback.
    #[tokio::test]
    async fn only_provider_ip_fields_and_no_redirects() -> Result<()> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        for (provider, redirect, invalid) in [
            (Provider::Ecs, false, false),
            (Provider::Ec2, false, false),
            (Provider::Gce, false, false),
            (Provider::Ecs, true, false),
            (Provider::Gce, false, true),
        ] {
            let server = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
            let url = format!("http://{}", server.local_addr()?);
            let fixture = async {
                let mut paths = Vec::new();
                let expected = match (provider, redirect) {
                    (_, true) => 1,
                    (Provider::Gce, _) => 2,
                    (Provider::Ec2, _) => 3,
                    (Provider::Ecs, _) => 4,
                };
                for _ in 0..expected {
                    let (mut s, _) = server.accept().await?;
                    let mut data = Vec::new();
                    while !data.ends_with(b"\r\n\r\n") {
                        data.push(s.read_u8().await?);
                    }
                    let line = String::from_utf8(data)?;
                    let req = line.to_ascii_lowercase();
                    let first = line.lines().next().unwrap();
                    let path = first.split(' ').nth(1).unwrap();
                    paths.push(path.to_string());
                    let body = if path == "/latest/api/token" {
                        assert!(
                            first.starts_with("PUT ")
                                && req.contains("metadata-token-ttl-seconds: 30")
                        );
                        "test-only"
                    } else {
                        assert!(first.starts_with("GET "));
                        if provider == Provider::Gce {
                            assert!(req.contains("metadata-flavor: google"))
                        } else {
                            assert!(req.contains("metadata-token: test-only"))
                        }
                        match path {
                            "/latest/meta-data/private-ipv4"
                            | "/latest/meta-data/local-ipv4"
                            | "/computeMetadata/v1/instance/network-interfaces/0/ip" => {
                                "172.16.20.8"
                            }
                            "/latest/meta-data/eipv4" => "",
                            "/latest/meta-data/public-ipv4"
                            | "/computeMetadata/v1/instance/network-interfaces/0/access-configs/0/external-ip" => {
                                if invalid {
                                    "10.0.0.1"
                                } else {
                                    "8.8.8.8"
                                }
                            }
                            _ => panic!("unexpected metadata request"),
                        }
                    };
                    let status = if redirect {
                        "302 Found\r\nLocation: /next"
                    } else {
                        "200 OK"
                    };
                    s.write_all(format!("HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",body.len()).as_bytes()).await?;
                }
                if redirect {
                    assert!(
                        tokio::time::timeout(Duration::from_millis(100), server.accept())
                            .await
                            .is_err()
                    );
                }
                Ok::<_, anyhow::Error>(paths)
            };
            let (result, paths) = tokio::time::timeout(Duration::from_secs(4), async {
                tokio::join!(provider.request(&url), fixture)
            })
            .await?;
            assert!(!paths?.is_empty());
            if redirect || invalid {
                assert!(result.is_none());
            } else {
                let m = result.unwrap();
                assert_eq!(m.inside.to_string(), "172.16.20.8");
                assert_eq!(m.outside.to_string(), "8.8.8.8");
            }
        }
        Ok(())
    }
}
