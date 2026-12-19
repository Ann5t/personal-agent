//! A local syntax check must agree with what will be sent. Validation never
//! contacts a server, creates a device token or consumes an invitation.
use serde_json::{Value, json};

const INVALID_INVITE: &str = "邀请不完整，请重新打开邀请文件或扫码。";
const INVALID_ADDRESS: &str = "请填写服务端地址和端口。";
const INVALID_PORT: &str = "端口需要是 1 到 65535 之间的整数。";
const INVALID_CODE: &str = "连接码应为 11 位数字。";

fn normalize(c: char) -> char {
    match c {
        '：' => ':',
        '。' | '．' => '.',
        '０'..='９' => char::from(b'0' + (c as u32 - '０' as u32) as u8),
        _ => c,
    }
}

fn endpoint(raw: &str) -> Result<String, &'static str> {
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

enum Grant<'a> {
    Code(String),
    File {
        fingerprint: &'a str,
        secret: &'a str,
    },
}

fn parse(raw: &str) -> Result<(String, Grant<'_>), &'static str> {
    if let Some(data) = raw.strip_prefix("short:") {
        let (host, code) = data.split_once('|').ok_or(INVALID_ADDRESS)?;
        let address = endpoint(host)?;
        let digits: String = code
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '-')
            .map(normalize)
            .collect();
        if digits.len() != 11 || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(INVALID_CODE);
        }
        return Ok((address, Grant::Code(digits)));
    }
    let mut fields = raw.trim_start_matches('\u{feff}').split_whitespace();
    let (Some("pa1"), Some(host), Some(pin), Some(secret), None) = (
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
    ) else {
        return Err(INVALID_INVITE);
    };
    if pin.len() != 64
        || secret.len() != 32
        || !pin
            .bytes()
            .chain(secret.bytes())
            .all(|b| b.is_ascii_hexdigit())
    {
        return Err(INVALID_INVITE);
    }
    Ok((
        endpoint(host)?,
        Grant::File {
            fingerprint: pin,
            secret,
        },
    ))
}

pub(super) fn problem(raw: &str) -> &'static str {
    parse(raw).err().unwrap_or_default()
}

pub(super) fn input(raw: &str) -> anyhow::Result<Value> {
    let (address, grant) = parse(raw).map_err(anyhow::Error::msg)?;
    let token = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    Ok(match grant {
        Grant::Code(code) => json!({"address":address, "token":token, "short":code}),
        Grant::File {
            fingerprint,
            secret,
        } => json!({"address":address, "token":token, "pin":fingerprint, "invite":secret}),
    })
}

#[cfg(any(test, not(target_env = "ohos")))]
pub(super) fn invitation(raw: &str) -> anyhow::Result<Value> {
    anyhow::ensure!(!raw.starts_with("short:"), INVALID_INVITE);
    input(raw)
}

// Only the issuing screen accepts a compute invitation. It must never
// produce an ordinary chat login or flow into the chat QR/file exporter.
pub(super) fn valid_issued(raw: &str, worker: bool) -> bool {
    if worker {
        raw.strip_prefix("px1 ")
            .is_some_and(|rest| parse(&format!("pa1 {rest}")).is_ok())
    } else {
        raw.starts_with("pa1 ") && parse(raw).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_codes_never_pair_as_chat() {
        let body = format!("localhost:3 {} {}", "1".repeat(64), "2".repeat(32));
        let worker = format!("px1 {body}");
        let chat = format!("pa1 {body}");
        assert!(valid_issued(&chat, false) && valid_issued(&worker, true));
        assert!(!valid_issued(&worker, false) && !valid_issued(&chat, true));
        assert!(invitation(&worker).is_err());
    }

    #[test]
    fn typing_checks_the_same_address_and_code_as_connect() {
        for (host, expected) in [
            ("127。0．0.1：３８０８０", "127.0.0.1:38080"),
            ("[::1]:99", "[::1]:99"),
            ("pa.example:40000", "pa.example:40000"),
        ] {
            let s = format!("short:{host}|０１２-３４５６ ７８９0");
            assert_eq!(problem(&s), "");
            let pair = input(&s).unwrap();
            assert_eq!(pair["address"], expected);
            assert_eq!(pair["short"], "01234567890");
            assert!(invitation(&s).is_err());
        }
    }

    #[test]
    fn incomplete_and_invalid_inputs_never_reach_the_network() {
        for (s, message) in [
            ("short:pa:1|123", INVALID_CODE),
            ("short:pa:1|1234567890X", INVALID_CODE),
            ("short:pa:65536|12345678901", INVALID_PORT),
            ("short:pa:0|12345678901", INVALID_PORT),
            ("short:http://pa:123|12345678901", INVALID_ADDRESS),
            ("short::7|12345678901", INVALID_ADDRESS),
            ("short:pa test:9|12345678901", INVALID_ADDRESS),
            ("short:pa|12345678901", INVALID_ADDRESS),
            ("short:999.1.3.5:999|12345678901", INVALID_ADDRESS),
            ("pa1 test:9 bad invite", INVALID_INVITE),
        ] {
            assert_eq!(problem(s), message);
            assert_eq!(input(s).unwrap_err().to_string(), message);
        }
    }
}

// The software renderer uses real Slint layout constraints. A parser-only
// test cannot catch one field painting on top of the other.
#[cfg(all(test, not(pa_mobile)))]
mod layout_tests {
    use slint::{
        ComponentHandle,
        platform::{
            Platform, WindowAdapter,
            software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
        },
    };
    use std::rc::Rc;
    struct Headless(Rc<MinimalSoftwareWindow>);
    impl Platform for Headless {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
            Ok(self.0.clone())
        }
    }
    #[test]
    fn both_pair_fields_are_reachable_and_separated_with_or_without_the_keyboard() {
        let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Headless(win.clone()))).unwrap();
        let ui = crate::platform::open().unwrap();
        ui.set_pairing(true);
        ui.set_supports_scan(false);
        ui.show().unwrap();
        for (w, h, touch) in [
            (964, 680, false),
            (375, 812, true),
            (375, 340, true),
            (800, 325, true),
            (800, 160, true),
            (484, 182, true),
        ] {
            ui.set_touch_mode(touch);
            win.set_size(slint::PhysicalSize::new(w, h));
            slint::platform::update_timers_and_animations();
            let mut buf =
                vec![slint::platform::software_renderer::Rgb565Pixel::default(); (w * h) as usize];
            win.draw_if_needed(|renderer| {
                renderer.render(&mut buf, w as usize);
            });
            let at = |x: u32, y: u32| ui.invoke_keyboard_at(x as f32, y as f32);
            let mut bounds = [(w, h, 0, 0); 2];
            for y in (0..h).step_by(2) {
                for x in (0..w).step_by(2) {
                    if let id @ 2..=3 = at(x, y) {
                        let b = &mut bounds[(id - 2) as usize];
                        b.0 = b.0.min(x);
                        b.1 = b.1.min(y);
                        b.2 = b.2.max(x);
                        b.3 = b.3.max(y);
                    }
                }
            }
            let [code, host] = bounds;
            assert!(
                host.3 + 6 < code.1 || host.2 + 6 < code.0,
                "{w}x{h} {bounds:?}"
            );
            for (left, top, right, bottom) in bounds {
                assert!(
                    right >= left + 100 && bottom >= top + 36,
                    "{w}x{h} {bounds:?}"
                );
                assert!(bottom + 36 < h, "no room for connect at {w}x{h} {bounds:?}");
            }
        }
    }
}
