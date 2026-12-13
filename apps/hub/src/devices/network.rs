//! Device traffic always goes to one host. Its local interface and the
//! address reachable by clients can differ (for example, an elastic IP).
use agent_domain::Invalid;
use anyhow::{Result, bail};
use std::net::{Ipv4Addr, SocketAddrV4};

pub(super) const DEFAULT_PORT: u16 = 18443;

fn lan(ip: Ipv4Addr) -> bool {
    ip.is_private() || matches!(ip.octets(), [100, 64..=127, _, _])
}

// is_global is still unstable on the pinned Rust toolchain. Exclude special
// use ranges, including metadata, documentation and benchmarking networks.
pub(super) fn public(ip: Ipv4Addr) -> bool {
    !lan(ip)
        && !ip.is_loopback()
        && !ip.is_link_local()
        && !ip.is_documentation()
        && !matches!(
            ip.octets(),
            [0 | 224..=255, ..] | [192, 0, 0, _] | [192, 88, 99, _] | [198, 18..=19, ..]
        )
}

pub(super) fn valid(address: SocketAddrV4) -> bool {
    let ip = *address.ip();
    address.port() >= 1024
        && (lan(ip) || ip == Ipv4Addr::LOCALHOST || public(ip))
        && ip.octets() != [100, 100, 100, 200]
}

#[derive(Default)]
pub(super) struct Interfaces {
    pub(super) local: Vec<Ipv4Addr>,
    pub(super) public: Vec<Ipv4Addr>,
}

pub(super) fn interfaces() -> Interfaces {
    #[cfg(not(target_os = "android"))]
    {
        let mut ips = if_addrs::get_if_addrs()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|i| match i.ip() {
                std::net::IpAddr::V4(ip)
                    if !ip.is_loopback() && valid(SocketAddrV4::new(ip, DEFAULT_PORT)) =>
                {
                    Some(ip)
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        ips.sort();
        ips.dedup();
        let (mut local, public) = ips.into_iter().partition::<Vec<_>, _>(|ip| lan(*ip));
        local.push(Ipv4Addr::LOCALHOST);
        Interfaces { local, public }
    }
    #[cfg(target_os = "android")]
    Interfaces::default()
}

// Validate again on startup. An address in an invitation never authorizes
// listening on another interface, even if the selected interface disappears.
pub(super) fn check(
    available: &Interfaces,
    ip: Ipv4Addr,
    port: u16,
    endpoint: Option<SocketAddrV4>,
) -> Result<()> {
    if !available.local.contains(&ip) && !(endpoint.is_some() && available.public.contains(&ip)) {
        bail!(Invalid("请选择本机当前可用的网络地址。"))
    }
    if let Some(addr) = endpoint {
        if !valid(addr) || addr.port() != port {
            bail!(Invalid(
                "请填写可用的 IPv4 地址，端口范围为 1024 到 65535。"
            ))
        }
        if ip.is_loopback() != addr.ip().is_loopback() {
            bail!(Invalid("“仅本机测试”不能用于其他设备。请选择实际网卡。"))
        }
        if public(ip) && !public(*addr.ip()) {
            bail!(Invalid("公网网卡需要明确填写公网连接地址。"))
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(value: &str) -> Ipv4Addr {
        value.parse().unwrap()
    }
    fn address(value: &str) -> SocketAddrV4 {
        SocketAddrV4::new(ip(value), DEFAULT_PORT)
    }
    #[test]
    fn rejects_special_use_addresses_and_privileged_ports() {
        for name in [
            "0.0.0.0",
            "0.1.2.3",
            "127.0.0.2",
            "169.254.169.254",
            "100.100.100.200",
            "192.0.0.1",
            "192.0.2.10",
            "198.18.0.1",
            "198.51.100.2",
            "203.0.113.1",
            "192.88.99.1",
            "239.0.0.1",
            "255.255.255.255",
        ] {
            assert!(!valid(address(name)), "{name}");
        }
        for name in [
            "127.0.0.1",
            "100.64.1.1",
            "192.168.10.5",
            "10.2.0.1",
            "172.16.0.9",
        ] {
            assert!(valid(address(name)));
            assert!(!public(ip(name)));
        }
        assert!(public(ip("11.20.30.40")));
        assert!(!valid(SocketAddrV4::new(ip("11.20.30.40"), 443)));
    }

    #[test]
    fn only_an_explicit_endpoint_allows_a_public_interface() {
        let interface = ip("10.0.0.22");
        let mapped = ip("11.20.30.40");
        let eip = Some(address("11.20.30.40"));
        let available = Interfaces {
            local: vec![interface, Ipv4Addr::LOCALHOST],
            public: vec![mapped],
        };
        assert!(check(&available, interface, 0, None).is_ok());
        assert!(check(&available, interface, DEFAULT_PORT, eip).is_ok());
        assert!(check(&available, mapped, DEFAULT_PORT, eip).is_ok());
        assert!(check(&available, mapped, DEFAULT_PORT, None).is_err());
        assert!(check(&available, Ipv4Addr::UNSPECIFIED, DEFAULT_PORT, eip).is_err());
        assert!(check(&available, interface, 5555, eip).is_err());
        assert!(check(&available, Ipv4Addr::LOCALHOST, DEFAULT_PORT, eip).is_err());
        assert!(
            check(
                &available,
                interface,
                DEFAULT_PORT,
                Some(address("127.0.0.1"))
            )
            .is_err()
        );
    }
}
