//! Shared checks for the address a new device will actually dial.
pub(crate) const INVALID_ADDRESS: &str = "请填写服务端地址和端口。";
pub(crate) const INVALID_PORT: &str = "端口需要是 1 到 65535 之间的整数。";

pub(crate) fn normalize(c: char) -> char {
    match c {
        '：' => ':',
        '。' | '．' => '.',
        '０'..='９' => char::from(b'0' + (c as u32 - '０' as u32) as u8),
        _ => c,
    }
}

pub(crate) fn endpoint(raw: &str) -> Result<String, &'static str> {
    let address: String = raw.trim().chars().map(normalize).collect();
    if address.len() > 259 {
        return Err(INVALID_ADDRESS);
    }
    let (host, port) = address.rsplit_once(':').ok_or(INVALID_ADDRESS)?;
    if port.is_empty()
        || !port.bytes().all(|b| b.is_ascii_digit())
        || !port.parse::<u16>().is_ok_and(|n| n > 0)
    {
        return Err(INVALID_PORT);
    }
    if !host
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'[' | b']' | b':'))
        || !host.bytes().any(|b| b.is_ascii_alphanumeric() || b == b':')
        || (host.contains(['[', ']', ':']) && address.parse::<std::net::SocketAddr>().is_err())
        || (host.contains('.')
            && host.bytes().all(|b| b == b'.' || b.is_ascii_digit())
            && host.parse::<std::net::Ipv4Addr>().is_err())
    {
        return Err(INVALID_ADDRESS);
    }
    if !host.contains(':')
        && host.parse::<std::net::Ipv4Addr>().is_err()
        && (host.bytes().all(|b| b.is_ascii_digit())
            || host.trim_end_matches('.').len() > 253
            || host
                .strip_suffix('.')
                .unwrap_or(host)
                .split('.')
                .any(|part| {
                    part.is_empty()
                        || part.len() > 63
                        || part.starts_with('-')
                        || part.ends_with('-')
                }))
    {
        return Err(INVALID_ADDRESS);
    }
    if let Ok(addr) = address.parse::<std::net::SocketAddr>() {
        let ip = addr.ip().to_canonical();
        if ip.is_multicast() || matches!(ip,std::net::IpAddr::V4(v) if v.is_broadcast()) {
            return Err(INVALID_ADDRESS);
        }
    }
    Ok(address)
}

pub(crate) fn local_endpoint(address: &str) -> bool {
    let Some((host, _)) = address.rsplit_once(':') else {
        return false;
    };
    let host = host.trim_matches(['[', ']']).trim_end_matches('.');
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.to_canonical().is_loopback() || ip.to_canonical().is_unspecified())
}

pub(crate) const LIMIT: usize = 6;
pub(crate) const WIRE_LIMIT: usize = 2048;

pub(crate) fn private(ip: std::net::IpAddr) -> bool {
    match ip.to_canonical() {
        std::net::IpAddr::V4(v) => {
            v.is_private() || (v.octets()[0] == 100 && (64..128).contains(&v.octets()[1]))
        }
        std::net::IpAddr::V6(v) => v.is_unique_local(),
    }
}
pub(crate) fn list(raw: &str) -> Result<Vec<String>, &'static str> {
    if raw.len() > WIRE_LIMIT || raw.split(',').count() > LIMIT {
        return Err(INVALID_ADDRESS);
    }
    let mut addresses = Vec::new();
    for part in raw.split(',') {
        let addr = endpoint(part)?;
        if addresses.contains(&addr) {
            return Err(INVALID_ADDRESS);
        }
        addresses.push(addr);
    }
    if addresses
        .iter()
        .any(|a| local_endpoint(a) != local_endpoint(&addresses[0]))
    {
        return Err(INVALID_ADDRESS);
    }
    Ok(addresses)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn multiple_endpoints_share_one_invitation() {
        assert_eq!(
            list("192.168.10.1:38126,[fd01::10]:38126,example.org:11443")
                .unwrap()
                .len(),
            3
        );
        for invalid in [
            "",
            "127.0.0.1:9,192.168.1.4:8",
            "localhost:8,localhost:8",
            "a.b:0,a.b:5",
            "a.b:1,",
            "a:1,b:1,c:1,d:1,e:1,f:1,g:1",
            "1.2.3.4:1,http://site:2",
            "224.0.0.1:123",
            "a..b:2",
            "-.invalid:48",
        ] {
            assert!(list(invalid).is_err(), "{invalid}");
        }
    }
}
