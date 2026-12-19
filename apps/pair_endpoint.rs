//! Shared checks for the address a new device will actually dial.
pub(super) const INVALID_ADDRESS: &str = "请填写服务端地址和端口。";
pub(super) const INVALID_PORT: &str = "端口需要是 1 到 65535 之间的整数。";

pub(super) fn normalize(c: char) -> char {
    match c {
        '：' => ':',
        '。' | '．' => '.',
        '０'..='９' => char::from(b'0' + (c as u32 - '０' as u32) as u8),
        _ => c,
    }
}

pub(super) fn endpoint(raw: &str) -> Result<String, &'static str> {
    let address: String = raw.trim().chars().map(normalize).collect();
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
    Ok(address)
}

pub(super) fn local_endpoint(address: &str) -> bool {
    let Some((host, _)) = address.rsplit_once(':') else {
        return false;
    };
    let host = host.trim_matches(['[', ']']).trim_end_matches('.');
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.to_canonical().is_loopback() || ip.to_canonical().is_unspecified())
}
