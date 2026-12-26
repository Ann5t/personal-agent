//! A local syntax check must agree with what will be sent. Validation never
//! contacts a server, creates a device token or consumes an invitation.
use serde_json::{Value, json};

const INVALID_INVITE: &str = "邀请不完整，请重新打开邀请文件或扫码。";
const MISSING_CODE: &str = "地址填好了，再填单独显示的 11 位连接码。";
const INVALID_CODE: &str = "连接码应为 11 位数字。";
use crate::secure_channel::address;
use address::{INVALID_ADDRESS, INVALID_PORT, endpoint, normalize};

// A single edit can be one digit, a whole paste, or a hardware keyboard
// separator. Never infer the boundaries of a run of digits.
pub(super) fn segment(input: slint::SharedString, port: bool) -> crate::AddressEdit {
    let raw: String = input.trim().chars().map(normalize).collect();
    let mut edit = crate::AddressEdit::default();
    if raw.len() > 259 {
        edit.error = INVALID_ADDRESS.into();
        return edit;
    }
    if raw.contains(['.', ':'])
        || raw.starts_with('[')
        || raw.contains(|c: char| c.is_ascii_alphabetic())
    {
        let clean = if let Some((host, port)) = raw.rsplit_once(':') {
            format!("{}:{}", host.trim_end(), port.trim_start())
        } else {
            raw.clone()
        };
        let (host, suffix) = clean.rsplit_once(':').unwrap_or((&clean, ""));
        if let Ok(ip) = host.parse::<std::net::Ipv4Addr>()
            && suffix.len() <= 5
            && suffix.bytes().all(|c| c.is_ascii_digit())
        {
            let mut parts = ip
                .octets()
                .map(|n| slint::SharedString::from(n.to_string()))
                .to_vec();
            parts.push(suffix.into());
            edit.parts = slint::ModelRc::new(slint::VecModel::from(parts));
            edit.advance = endpoint(&clean).is_ok();
            return edit;
        }
        // Keep domains, IPv6 and malformed pastes intact in the text editor.
        // The exact same validation is used by the connect action.
        edit.literal = true;
        edit.advance = endpoint(&clean).is_ok();
        edit.value = clean.into();
        return edit;
    }
    if raw.is_empty() {
        return edit;
    }
    if !raw.bytes().all(|d| d.is_ascii_digit())
        || (raw.starts_with('0') && raw.len() > 1 && !port)
        || (port && (raw.len() > 5 || raw.parse::<u16>().is_err()))
        || (!port && raw.parse::<u8>().is_err())
    {
        // Keep the invalid number visible for correction. Restoring the last
        // valid prefix could silently connect to a different address or port.
        if raw.bytes().all(|d| d.is_ascii_digit()) && raw.len() <= if port { 5 } else { 3 } {
            edit.value = raw.into();
        }
        edit.error = if port {
            INVALID_PORT
        } else {
            "每格填 0 到 255 之间的数字。"
        }
        .into();
        return edit;
    }
    edit.advance = if port {
        raw.len() == 5 && raw != "00000"
    } else {
        raw == "0" || raw.len() == 3 || raw.parse::<u8>().is_ok_and(|n| n > 25)
    };
    edit.value = raw.into();
    edit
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
        if digits.is_empty() {
            return Err(MISSING_CODE);
        }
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
        address::list(host)?.join(","),
        Grant::File {
            fingerprint: pin,
            secret,
        },
    ))
}

pub(super) fn local_endpoint(raw: &str) -> bool {
    address::local_endpoint(raw)
}

/// This form is for another device. Local file imports and forwarded invites
/// are checked separately so a same-machine desktop connection still works.
pub(super) fn invite_endpoint(raw: &str) -> Result<String, &'static str> {
    let address = endpoint(raw).map_err(|why| {
        if why == INVALID_ADDRESS {
            "请用冒号分隔地址和端口，如 192.168.1.20:38126。"
        } else {
            why
        }
    })?;
    if local_endpoint(&address) {
        return Err("请填写新设备能访问的地址，本机地址不能直接用于另一台设备。");
    }
    Ok(address)
}

#[cfg(not(target_env = "ohos"))]
pub(super) fn display_host(line: &str) -> String {
    let mut entries = line
        .split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .split(',');
    let first = entries.next().unwrap_or_default();
    match entries.count() {
        0 => first.to_string(),
        n => format!("{} 个入口 · {first}", n + 1),
    }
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
        } => {
            let addresses: Vec<_> = address.split(',').collect();
            json!({"address":addresses[0], "addresses":addresses, "token":token, "pin":fingerprint, "invite":secret})
        }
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
    fn distinguish_host_only_invites_from_device_addresses() {
        assert_eq!(
            invite_endpoint(" １９２。１６８．１。２０：３８１２６ ").unwrap(),
            "192.168.1.20:38126"
        );
        assert!(
            invite_endpoint("10.0.2.2;39437")
                .unwrap_err()
                .contains("冒号")
        );
        assert_eq!(invite_endpoint("host:99999").unwrap_err(), INVALID_PORT);
        for local in [
            "127.0.0.1:3",
            "127.3.2.1:4",
            "LOCALHOST:7",
            "[::1]:8",
            "0.0.0.0:9",
            "[::]:10",
        ] {
            assert!(local_endpoint(local));
            assert!(invite_endpoint(local).is_err());
        }
        for remote in [
            "10.0.2.2:3",
            "192.168.1.2:3",
            "host.local:8",
            "[fd00::a]:9",
            "",
        ] {
            assert!(!local_endpoint(remote));
        }
    }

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
            ("short:10.0.2.2:38126|", MISSING_CODE),
            ("short:pa:1|  - ", MISSING_CODE),
            ("short:pa:65536|", INVALID_PORT),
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
    fn reopening_a_long_discussion_shows_the_latest_answer_from_its_start() {
        use crate::{Notebook, Reply, flow, transcript};
        use i_slint_core::{items::StyledTextItem, styled_text::get_raw_text, window::WindowInner};
        use std::ops::ControlFlow;
        let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Headless(win.clone()))).unwrap();
        let ui = crate::platform::open().unwrap();
        flow::install(&ui);
        ui.set_pairing(false);
        ui.set_connected(true);
        ui.set_ready(true);
        ui.set_writable(true);
        ui.set_active(5);
        let notebook = ui.global::<Notebook>();
        let long = format!("**START42**\n\n{}END42", "Read on.\n\n".repeat(40));
        let post = |id, answer: &str| Reply {
            id,
            question: format!("Question {id}").into(),
            answer: answer.into(),
            blocks: Rc::new(slint::VecModel::from(transcript::styled_blocks(
                answer, false,
            )))
            .into(),
            state: "complete".into(),
            ..Default::default()
        };
        notebook.set_posts(
            Rc::new(slint::VecModel::from(vec![
                post(1, &"Earlier.\n\n".repeat(35)),
                post(2, "One more question."),
                post(3, &long),
            ]))
            .into(),
        );
        notebook.set_quote("Selected passage".into());
        ui.show().unwrap();
        for (w, h) in [(360u32, 708u32), (1120, 690)] {
            win.set_size(slint::PhysicalSize::new(w, h));
            ui.set_touch_mode(w < 500);
            notebook.set_tab(1);
            let mut pixels = vec![slint::Rgb8Pixel::default(); (w * h) as usize];
            for _ in 0..5 {
                slint::platform::update_timers_and_animations();
                win.draw_if_needed(|r| {
                    r.render(&mut pixels, w as usize);
                });
            }
            let root = WindowInner::from_pub(ui.window()).window_item_rc().unwrap();
            let mut start = None;
            let mut end = None;
            root.visit_descendants::<()>(|node| {
                if let Some(item) = node.downcast::<StyledTextItem>() {
                    let text = item.as_pin_ref().text();
                    let y = node.map_to_window(node.geometry().origin).y;
                    if get_raw_text(&text).contains("START42") {
                        start = Some(y);
                    }
                    if get_raw_text(&text).contains("END42") {
                        end = Some(y);
                    }
                }
                ControlFlow::Continue(())
            });
            assert!(
                start.is_some_and(|y| y > 65. && y < h as f32 / 2.),
                "{w}: {start:?}"
            );
            assert!(end.is_some_and(|y| y > h as f32), "{w}: {end:?}");
            notebook.set_tab(-1);
            slint::platform::update_timers_and_animations();
        }
    }

    #[test]
    fn passive_result_opens_without_claiming_the_mobile_delivery() {
        let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Headless(win))).unwrap();
        let ui = crate::platform::open().unwrap();
        let actions = Rc::new(std::cell::RefCell::new(Vec::new()));
        let capture = actions.clone();
        ui.on_manage(move |op, room, text| {
            capture
                .borrow_mut()
                .push((op.to_string(), room, text.to_string()))
        });
        ui.set_alert_room(7);
        ui.set_alert_seq("32".into());
        ui.set_alert_passive_result(true);
        ui.invoke_accept_alert(7, "32".into());
        ui.set_alert_passive_result(false);
        ui.invoke_accept_alert(7, "32".into());
        assert_eq!(
            *actions.borrow(),
            [
                ("read_result".to_string(), 7, "32".to_string()),
                ("activate".to_string(), 7, "32".to_string())
            ]
        );
    }
    #[test]
    fn only_the_requested_result_can_overlay_an_unrelated_or_blank_room() {
        let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Headless(win))).unwrap();
        let ui = crate::platform::open().unwrap();
        let mut inbox = crate::attention::Inbox::default();
        for active in [0, 4] {
            ui.set_active(active);
            ui.set_requested_result_room(8);
            ui.set_requested_result_id("27".into());
            let reply = |s| {
                serde_json::json!({"event":"result_detail","room":8,"seq":s,
                "detail":{"room":8,"seq":s,"text":"目标回复","unread":true}})
            };
            inbox.receive_result(&ui, &reply(26));
            assert_eq!(ui.get_result_room(), 0);
            inbox.receive_result(&ui, &reply(27));
            assert_eq!(ui.get_result_room(), 8);
            assert_eq!(ui.get_active(), active);
            assert_eq!(ui.get_result_body(), "目标回复");
            inbox.disconnected();
            inbox.index(
                &ui,
                &serde_json::json!({"capabilities":{"result_pages":1},
                "open_result":{"room":8,"seq":27,"available":true,"unread":false}}),
            );
            assert_eq!(ui.get_result_room(), 8);
            assert!(ui.invoke_back());
            inbox.receive_result(&ui, &reply(27));
            assert_eq!(ui.get_result_room(), 0);
            ui.set_requested_result_room(8);
            crate::attention::cancel_request(&ui);
            inbox.receive_result(&ui, &reply(27));
            assert_eq!(ui.get_result_room(), 0);
            assert_eq!(ui.get_active(), active);
        }
    }
    #[test]
    fn an_ordinary_alert_replaces_a_result_overlay() {
        let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Headless(win))).unwrap();
        let ui = crate::platform::open().unwrap();
        ui.set_result_room(19);
        ui.set_result_body("刚刚查看的旧结果".into());
        ui.invoke_show_alert_page();
        assert_eq!(ui.get_result_room(), 0);
    }
    #[test]
    fn embedded_theme_follows_host_without_replacing_manual_choice() {
        use slint::platform::update_timers_and_animations;
        crate::platform::system_theme(true);
        let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Headless(win))).unwrap();
        let ui = crate::platform::open().unwrap();
        ui.show().unwrap();
        let ink = ui.global::<crate::Ink>();
        let check = |mode, dark| {
            update_timers_and_animations();
            assert_eq!(ink.get_mode(), mode);
            assert_eq!(ink.get_night(), dark);
        };
        check(0, true);
        crate::platform::system_theme(false);
        check(0, false);
        ink.set_mode(2);
        check(2, true);
        crate::platform::system_theme(true);
        ink.set_mode(1);
        check(1, false);
        crate::platform::system_theme(false);
        crate::platform::system_theme(true);
        check(1, false);
        ink.set_mode(0);
        check(0, true);
        crate::platform::system_theme(false);
        check(0, false);
    }

    #[test]
    fn touch_drag_belongs_to_the_frozen_window_only_inside_its_surface() {
        use slint::platform::{PointerEventButton, WindowEvent};
        let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Headless(win.clone()))).unwrap();
        let ui = crate::platform::open().unwrap();
        ui.set_touch_mode(true);
        ui.set_pairing(false);
        ui.set_connected(true);
        ui.set_ready(true);
        ui.set_active(4);
        ui.show().unwrap();
        win.set_size(slint::PhysicalSize::new(375, 740));
        let desk = ui.global::<crate::WindowDesk>();
        desk.set_tab(1);
        let image = slint::Image::from_rgba8(slint::SharedPixelBuffer::new(900, 600));
        desk.set_picture(image.clone());
        let draw = || {
            let mut buf =
                vec![slint::platform::software_renderer::Rgb565Pixel::default(); 375 * 740];
            slint::platform::update_timers_and_animations();
            win.draw_if_needed(|renderer| {
                renderer.render(&mut buf, 375);
            });
        };
        draw();
        assert!(!ui.invoke_drag_window(185., 350.));
        desk.set_still(image.clone());
        draw();
        assert!(ui.invoke_drag_window(185., 350.));
        assert!(!ui.invoke_drag_window(184., 23.));
        assert!(!ui.invoke_drag_window(184., 717.));
        let calls = Rc::new(std::cell::Cell::new(0));
        let count = calls.clone();
        desk.on_crop(move |x, y, right, bottom| {
            assert!(right > x && bottom > y);
            count.set(count.get() + 1);
        });
        for cancel in [true, false] {
            let button = PointerEventButton::Left;
            let position = slint::LogicalPosition::new(200., 381.);
            win.dispatch_event(WindowEvent::PointerPressed { button, position });
            let position = slint::LogicalPosition::new(95., 328.);
            win.dispatch_event(WindowEvent::PointerMoved { position });
            desk.set_cancelled(cancel);
            win.dispatch_event(WindowEvent::PointerReleased { button, position });
            desk.set_cancelled(false);
            assert_eq!(calls.get(), i32::from(!cancel));
        }
        let mut wide = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(900, 180);
        for (i, pixel) in wide.make_mut_slice().iter_mut().enumerate() {
            let x = i % 900;
            *pixel = if x < 45 {
                slint::Rgba8Pixel::new(255, 0, 0, 255)
            } else if x >= 855 {
                slint::Rgba8Pixel::new(0, 0, 255, 255)
            } else {
                slint::Rgba8Pixel::new(255, 255, 255, 255)
            };
        }
        desk.set_marked(slint::Image::from_rgba8(wide));
        let mut preview = vec![slint::Rgb8Pixel::default(); 375 * 740];
        slint::platform::update_timers_and_animations();
        win.draw_if_needed(|renderer| {
            renderer.render(&mut preview, 375);
        });
        assert!(!ui.invoke_drag_window(185., 350.));
        // The preview must disclose both edges of what will be uploaded.
        assert!(preview.iter().any(|p| p.r == 255 && p.b == 0 && p.g == 0));
        assert!(preview.iter().any(|p| p.b == 255 && p.r == 0 && p.g == 0));
    }

    #[test]
    fn a_window_receipt_appends_without_intercepting_the_next_tap() {
        let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Headless(win.clone()))).unwrap();
        let ui = crate::platform::open().unwrap();
        ui.set_touch_mode(true);
        ui.set_pairing(false);
        ui.set_connected(true);
        ui.set_writable(true);
        ui.set_ready(true);
        ui.set_active(4);
        ui.set_draft("原来的草稿".into());
        ui.show().unwrap();
        win.set_size(slint::PhysicalSize::new(375, 740));
        let mut buf = vec![slint::platform::software_renderer::Rgb565Pixel::default(); 375 * 740];
        slint::platform::update_timers_and_animations();
        win.draw_if_needed(|renderer| {
            renderer.render(&mut buf, 375);
        });
        ui.invoke_append_to_draft("来自临时文稿".into(), false);
        slint::platform::update_timers_and_animations();
        assert_eq!(ui.get_draft(), "原来的草稿\n\n来自临时文稿");
        assert_eq!(
            ui.invoke_keyboard_at(26., 24.),
            0,
            "navigation must not open the keyboard"
        );
        ui.invoke_append_to_draft("实验".into(), true);
        slint::platform::update_timers_and_animations();
        assert_eq!(
            ui.invoke_keyboard_at(26., 24.),
            1,
            "a direct request still focuses the editor"
        );
        assert_eq!(ui.invoke_keyboard_at(26., 24.), 0);
    }

    #[test]
    fn the_mobile_keyboard_opens_only_for_a_writable_editor() {
        let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Headless(win.clone()))).unwrap();
        let ui = crate::platform::open().unwrap();
        ui.set_touch_mode(true);
        ui.set_pairing(false);
        ui.set_active(1);
        ui.set_connected(true);
        ui.set_writable(true);
        ui.show().unwrap();
        win.set_size(slint::PhysicalSize::new(375, 740));
        let mut pixels = vec![slint::Rgb8Pixel::default(); 375 * 740];
        let mut refresh = || {
            slint::platform::update_timers_and_animations();
            win.draw_if_needed(|renderer| {
                renderer.render(&mut pixels, 375);
            });
        };
        ui.set_ready(false);
        refresh();
        assert_eq!(ui.invoke_keyboard_at(144., 707.), 0);
        ui.set_ready(true);
        refresh();
        assert_eq!(ui.invoke_keyboard_at(144., 707.), 1);
        assert!(ui.get_editing_draft());
        ui.set_ready(false);
        refresh();
        assert_eq!(ui.invoke_keyboard_at(144., 707.), 0);
        ui.set_connected(false);
        refresh();
        assert_eq!(ui.invoke_keyboard_at(144., 707.), 1);
        assert!(ui.get_editing_draft());
    }

    #[test]
    fn restored_cursor_takes_the_first_word_without_saving_candidates() {
        use crate::caret::compose;
        use slint::platform::update_timers_and_animations;
        let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Headless(win.clone()))).unwrap();
        let ui = crate::platform::open().unwrap();
        ui.set_touch_mode(true);
        ui.set_pairing(false);
        ui.set_connected(true);
        ui.set_writable(true);
        ui.set_active(4);
        ui.on_byte_count(|s| s.len() as i32);
        ui.show().unwrap();
        win.set_size(slint::PhysicalSize::new(375, 740));
        let mut pixels = vec![slint::Rgb8Pixel::default(); 375 * 740];
        let mut refresh = || {
            update_timers_and_animations();
            win.draw_if_needed(|renderer| {
                renderer.render(&mut pixels, 375);
            });
        };
        refresh();
        ui.set_draft("🌿从出发".into());
        ui.invoke_resume_draft("🌿从".len() as i32, true);
        ui.set_ready(true);
        refresh();
        assert!(ui.get_editing_draft());
        assert_eq!(ui.invoke_keyboard_at(26., 24.), 0);
        assert!(compose(&ui, "nan", false, false));
        assert!(compose(&ui, "nanmen", false, true));
        refresh();
        assert!(ui.get_draft_composing());
        assert_eq!(ui.get_draft(), "🌿从出发");
        assert!(compose(&ui, "南门", true, true));
        assert_eq!(ui.get_draft(), "🌿从南门出发");
        assert!(!ui.get_draft_composing());
        assert!(!compose(&ui, "nanmen", true, true));
        assert!(compose(&ui, "near", false, false));
        assert!(compose(&ui, "", false, true));
        assert_eq!(ui.get_draft(), "🌿从南门出发");
        assert!(!ui.get_draft_composing());
    }

    fn check_overlay_keyboard(page: bool) {
        use slint::platform::{PointerEventButton, WindowEvent, update_timers_and_animations};

        let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Headless(win.clone()))).unwrap();
        let ui = crate::platform::open().unwrap();
        ui.set_pairing(false);
        ui.set_touch_mode(true);
        ui.set_connected(true);
        ui.set_ready(true);
        ui.set_writable(true);
        ui.set_active(5);
        ui.set_draft("不应写到这里".into());
        let submitted = Rc::new(std::cell::Cell::new(false));
        let called = submitted.clone();
        ui.on_change_work(move |_, _, _| called.set(true));
        if page {
            ui.set_route_page(crate::RoutePage {
                opened: true,
                focus: 1,
                selected: crate::RouteCard {
                    order: 1,
                    exercise: true,
                    study: true,
                    enter_page: true,
                    ..Default::default()
                },
                ..Default::default()
            });
        } else {
            ui.set_work_sheet(crate::FindingWork {
                item: 1,
                manual: true,
                can_assign: true,
                title: "示例".into(),
                ..Default::default()
            });
            ui.set_assigning(true);
        }
        ui.show().unwrap();
        let render = |w: u32, h: u32| {
            win.set_size(slint::PhysicalSize::new(w, h));
            let mut pixels = vec![slint::Rgb8Pixel::default(); (w * h) as usize];
            for _ in 0..3 {
                update_timers_and_animations();
                win.draw_if_needed(|renderer| {
                    renderer.render(&mut pixels, w as usize);
                });
            }
        };
        let keyboard = if page { 4 } else { 1 };
        for (w, h) in [(680, 330), (680, 186), (360, 555)] {
            render(w, h);
            let x = w as f32 * 0.39;
            let ys = (0..h)
                .filter(|y| ui.invoke_keyboard_at(x, *y as f32) == keyboard)
                .collect::<Vec<_>>();
            assert!(
                ys.len() >= 28,
                "missing keyboard {keyboard} in {w}x{h}: {ys:?}"
            );
            for edge in [ys[ys.len() / 2], ys[ys.len() - 3]] {
                let y = edge as f32;
                let position = slint::LogicalPosition::new(x, y);
                let button = PointerEventButton::Left;
                win.dispatch_event(WindowEvent::PointerMoved { position });
                win.dispatch_event(WindowEvent::PointerPressed { position, button });
                win.dispatch_event(WindowEvent::PointerReleased { position, button });
                assert!(
                    !submitted.get(),
                    "editing the scope submitted it at {x},{y}"
                );
                assert_eq!(ui.invoke_keyboard_at(x, y), keyboard);
                assert!(!ui.get_editing_draft());
            }
            let text = if page { "8" } else { "光学" };
            win.dispatch_event(WindowEvent::KeyPressed { text: text.into() });
            win.dispatch_event(WindowEvent::KeyReleased { text: text.into() });
            assert_eq!(ui.get_draft(), "不应写到这里");
            assert_eq!(ui.invoke_keyboard_at(5., 5.), 0);
        }
    }

    #[test]
    fn mobile_scope_keyboard_is_not_the_hidden_chat_editor() {
        check_overlay_keyboard(false);
    }

    #[test]
    fn revising_a_bad_study_page_clears_only_the_page_warning() {
        let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Headless(win))).unwrap();
        let ui = crate::platform::open().unwrap();
        crate::routes::install(&ui);
        ui.set_route_page(crate::RoutePage {
            opened: true,
            focus: 4,
            notice: "已保存".into(),
            selected: crate::RouteCard {
                study: true,
                enter_page: true,
                limit: 111,
                order: 4,
                ..Default::default()
            },
            ..Default::default()
        });
        ui.invoke_route_action("study-page/999".into(), 4, 0);
        assert!(ui.get_route_page().page_error.contains("111"));
        ui.invoke_route_action("edit-page".into(), 4, 0);
        assert!(ui.get_route_page().page_error.is_empty());
        assert_eq!(ui.get_route_page().notice, "已保存");
    }
    #[test]
    fn mobile_study_keyboard_stays_numeric_in_landscape() {
        check_overlay_keyboard(true);
    }

    fn narrow_project_pixels(win: &MinimalSoftwareWindow) -> Vec<slint::Rgb8Pixel> {
        use slint::platform::update_timers_and_animations;
        let mut pixels = vec![slint::Rgb8Pixel::default(); 320 * 654];
        for _ in 0..3 {
            update_timers_and_animations();
            win.draw_if_needed(|renderer| {
                renderer.render(&mut pixels, 320);
            });
        }
        pixels
    }

    fn tap_project(win: &MinimalSoftwareWindow, x: f32, y: f32) {
        use slint::platform::{PointerEventButton, WindowEvent};
        narrow_project_pixels(win);
        let position = slint::LogicalPosition::new(x, y);
        let button = PointerEventButton::Left;
        win.dispatch_event(WindowEvent::PointerMoved { position });
        win.dispatch_event(WindowEvent::PointerPressed { position, button });
        win.dispatch_event(WindowEvent::PointerReleased { position, button });
    }

    fn open_narrow_project() -> (crate::Chat, Rc<MinimalSoftwareWindow>) {
        let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Headless(win.clone()))).unwrap();
        let ui = crate::platform::open().unwrap();
        ui.set_touch_mode(true);
        ui.set_pairing(false);
        ui.set_connected(true);
        ui.set_ready(true);
        ui.set_can_changes(true);
        let project = crate::Room {
            kind: 3,
            project: 2,
            title: "第一次光学设计".into(),
            folder: "inbox".into(),
            ..Default::default()
        };
        ui.set_rooms(slint::ModelRc::new(slint::VecModel::from(vec![
            project.clone(),
        ])));
        ui.set_active_project(project);
        ui.set_project(2);
        ui.show().unwrap();
        win.set_size(slint::PhysicalSize::new(320, 654));
        ui.invoke_project_changed(true, true, "inbox".into());
        tap_project(&win, 94., 183.);
        assert!(ui.get_viewing_project_files());
        (ui, win)
    }

    #[test]
    fn project_rows_show_unread_and_running_even_with_system_alerts_off() {
        let (ui, win) = open_narrow_project();
        let render = |mark: &str| {
            let row = crate::Room {
                id: 34,
                project: 2,
                title: "Review 1".into(),
                folder: "inbox".into(),
                mark: mark.into(),
                ..Default::default()
            };
            ui.set_rooms(slint::ModelRc::new(slint::VecModel::from(vec![
                ui.get_active_project(),
                row,
            ])));
            // Sample the conversation rows only. A dot on the drawer is not enough.
            narrow_project_pixels(&win)[211 * 320..329 * 320].to_vec()
        };
        let read = render("");
        let unread = render("未读");
        let busy = render("进行中");
        assert!(read != unread, "missing in-app unread hint");
        assert!(unread != busy, "in progress must differ from unread");
        assert!(read == render(""), "clearing unread must remove the hint");
    }

    #[test]
    fn narrow_empty_project_can_start_an_isolated_conversation() {
        let (ui, win) = open_narrow_project();
        let click = |x, y| tap_project(&win, x, y);
        ui.set_draft("只看这一份".into());
        // The switch must be reachable beside 对话 even with no rooms to render.
        click(257., 192.);
        assert!(ui.get_only_here());
        assert_eq!(ui.get_draft(), "只看这一份");
        click(257., 192.);
        assert!(!ui.get_only_here());
    }

    #[test]
    fn search_accepts_the_first_keystroke_after_the_keyboard_shrinks_a_split_view() {
        use slint::platform::{PointerEventButton, WindowEvent, update_timers_and_animations};
        let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Headless(win.clone()))).unwrap();
        let ui = crate::platform::open().unwrap();
        ui.set_touch_mode(true);
        ui.set_pairing(false);
        ui.set_connected(true);
        ui.set_ready(true);
        ui.show().unwrap();
        let resize = |w, h| {
            win.set_size(slint::PhysicalSize::new(w, h));
            let mut buf =
                vec![slint::platform::software_renderer::Rgb565Pixel::default(); (w * h) as usize];
            for _ in 0..2 {
                update_timers_and_animations();
                win.draw_if_needed(|renderer| {
                    renderer.render(&mut buf, w as usize);
                });
            }
        };
        resize(990, 645);
        let position = slint::LogicalPosition::new(60., 26.);
        let button = PointerEventButton::Left;
        win.dispatch_event(WindowEvent::PointerMoved { position });
        win.dispatch_event(WindowEvent::PointerPressed { position, button });
        win.dispatch_event(WindowEvent::PointerReleased { position, button });
        assert_eq!(ui.invoke_keyboard_at(60., 26.), 1);
        for (w, h, part, expected) in [
            (990, 324, "蓝", "蓝"),
            (375, 660, "桥", "蓝桥"),
            (990, 645, "南口", "蓝桥南口"),
        ] {
            resize(w, h);
            win.dispatch_event(WindowEvent::KeyPressed { text: part.into() });
            win.dispatch_event(WindowEvent::KeyReleased { text: part.into() });
            assert_eq!(ui.get_looking_for().as_str(), expected);
            assert!(ui.get_draft().is_empty());
        }
    }

    #[test]
    fn page_field_keeps_focus_when_the_keyboard_appears() {
        use slint::platform::{PointerEventButton, WindowEvent, update_timers_and_animations};
        let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Headless(win.clone()))).unwrap();
        let ui = crate::platform::open().unwrap();
        ui.set_touch_mode(true);
        ui.set_pairing(false);
        ui.set_connected(true);
        ui.set_ready(true);
        ui.set_library(true);
        ui.set_preview_id(11);
        ui.set_paged(true);
        ui.set_part(1);
        ui.set_last_part(100);
        ui.set_preview_text("first page".into());
        ui.set_previewing(true);
        ui.show().unwrap();
        let resize = |w, h| {
            win.set_size(slint::PhysicalSize::new(w, h));
            let mut buf =
                vec![slint::platform::software_renderer::Rgb565Pixel::default(); (w * h) as usize];
            for _ in 0..2 {
                update_timers_and_animations();
                win.draw_if_needed(|renderer| {
                    renderer.render(&mut buf, w as usize);
                });
            }
        };
        resize(355, 680);
        let (x, y) = (0..160)
            .step_by(5)
            .flat_map(|y| (0..170).step_by(5).map(move |x| (x as f32, y as f32)))
            .find(|&(x, y)| ui.invoke_keyboard_at(x, y) == 4)
            .expect("page field on narrow screen");
        let position = slint::LogicalPosition::new(x + 18., y + 18.);
        let button = PointerEventButton::Left;
        win.dispatch_event(WindowEvent::PointerMoved { position });
        win.dispatch_event(WindowEvent::PointerPressed { position, button });
        win.dispatch_event(WindowEvent::PointerReleased { position, button });
        resize(355, 265);
        for digit in ["9", "0"] {
            win.dispatch_event(WindowEvent::KeyPressed { text: digit.into() });
            win.dispatch_event(WindowEvent::KeyReleased { text: digit.into() });
        }
        assert_eq!(ui.get_jump_text().as_str(), "90");
        assert!(ui.get_draft().is_empty());
        ui.set_previewing(false);
        resize(355, 680);
        assert_ne!(ui.invoke_keyboard_at(x, y), 4);
        assert!(ui.get_jump_text().is_empty());
    }

    #[test]
    fn segmented_address_takes_digits_and_paste_without_submitting() {
        use slint::platform::{Key, WindowEvent};
        let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Headless(win.clone()))).unwrap();
        let ui = crate::platform::open().unwrap();
        ui.set_touch_mode(true);
        ui.set_pairing(true);
        ui.set_supports_scan(true);
        ui.show().unwrap();
        win.set_size(slint::PhysicalSize::new(360, 630));
        ui.invoke_enter_manual(true);
        slint::platform::update_timers_and_animations();
        let key = |text: slint::SharedString| {
            win.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
            win.dispatch_event(WindowEvent::KeyReleased { text });
            slint::platform::update_timers_and_animations();
        };
        let digits = |s: &str| {
            for c in s.chars() {
                key(c.to_string().into());
            }
        };
        assert_eq!(ui.invoke_keyboard_at(-1., -1.), 5);
        digits("1921681");
        assert_eq!(ui.get_pairing_address(), "192.168.1.:");
        key(Key::Return.into());
        digits("2");
        key(Key::Return.into());
        key(Key::Backspace.into());
        assert_eq!(ui.get_pairing_address(), "192.168.1.:");
        digits("0");
        digits("38126");
        assert_eq!(ui.get_pairing_address(), "192.168.1.0:38126");
        assert_eq!(ui.invoke_keyboard_at(-1., -1.), 2);
        assert!(!ui.get_connecting());
        key(Key::Backspace.into());
        assert_eq!(ui.invoke_keyboard_at(-1., -1.), 5);
        digits("65536");
        assert_eq!(ui.get_pairing_address(), "192.168.1.0:65536");
        assert_eq!(ui.get_pair_error(), super::INVALID_PORT);
        ui.set_invitation("12345678901".into());
        key(Key::Return.into());
        key(Key::Return.into());
        assert!(!ui.get_connecting());
        ui.set_invitation("".into());
        key(Key::Backspace.into());
        key("１２７。０。０。１： ３７９３１".into());
        assert_eq!(ui.get_pairing_address(), "127.0.0.1:37931");
        assert_eq!(ui.invoke_keyboard_at(-1., -1.), 2);
        key(Key::Backspace.into());
        key("chat.example.org:8443".into());
        assert_eq!(ui.get_pairing_address(), "chat.example.org:8443");
        assert_eq!(ui.invoke_keyboard_at(-1., -1.), 2);
        assert!(!ui.get_connecting());
        key(Key::Backspace.into());
        key("192.168.1.1:5000".into());
        ui.invoke_enter_manual(true);
        digits("1");
        key("10.0.2.2:38292".into());
        assert_eq!(ui.get_pairing_address(), "10.0.2.2:38292");
        assert_eq!(ui.invoke_keyboard_at(-1., -1.), 2);
        key(Key::Backspace.into());
        key("192.168.1.1".into());
        assert_eq!(ui.get_pairing_address(), "192.168.1.1:");
        digits("1");
        key("10.0.2.2:38292".into());
        assert_eq!(ui.get_pairing_address(), "10.0.2.2:38292");
        assert!(!ui.get_connecting());
    }

    #[test]
    fn endpoint_never_guesses_ambiguous_digits_or_accepts_an_invalid_paste() {
        for s in ["1", "19", "25"] {
            let edit = super::segment(s.into(), false);
            assert!(edit.error.is_empty() && !edit.advance);
        }
        for s in ["0", "26", "192", "255"] {
            assert!(super::segment(s.into(), false).advance);
        }
        for s in ["01", "256", "192168001001"] {
            assert!(!super::segment(s.into(), false).error.is_empty());
        }
        for s in [
            "256.2.3.4:55",
            "192.168.1.1:65536",
            "10.8.4.7:0",
            "10.0.0.2:3 8",
        ] {
            assert!(!super::segment(s.into(), false).advance);
        }
        let ipv6 = super::segment("[2001:db8::1]:443".into(), false);
        assert!(ipv6.advance && ipv6.literal);
        assert!(super::segment("65535".into(), true).advance);
        assert!(!super::segment("65536".into(), true).error.is_empty());
    }

    #[test]
    fn both_pair_fields_are_reachable_and_separated_with_or_without_the_keyboard() {
        let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Headless(win.clone()))).unwrap();
        let ui = crate::platform::open().unwrap();
        ui.set_pairing(true);
        ui.set_supports_scan(true);
        ui.set_supports_files(true);
        ui.show().unwrap();
        // The file/scan landing page must not leave invisible input targets behind.
        for touch in [true, false] {
            ui.set_touch_mode(touch);
            win.set_size(slint::PhysicalSize::new(340, 520));
            slint::platform::update_timers_and_animations();
            for y in (0..520).step_by(3) {
                assert_eq!(ui.invoke_keyboard_at(165., y as f32), 0);
            }
            ui.set_invited_host("server:38126".into());
            ui.set_invitation("pa1 test".into());
            ui.set_connecting(true);
            ui.invoke_pair_failed("暂时离线".into(), false);
            assert!(!ui.get_connecting());
            assert_eq!(ui.get_invitation(), "pa1 test");
            assert_eq!(ui.get_invited_host(), "server:38126");
            ui.invoke_pair_failed("请更换邀请".into(), true);
            assert!(ui.get_invitation().is_empty() && ui.get_invited_host().is_empty());
            assert_eq!(ui.get_pair_error(), "请更换邀请");
            ui.invoke_enter_manual(false);
            assert!(ui.invoke_back());
        }
        ui.invoke_enter_manual(false);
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
                    let id = at(x, y);
                    if matches!(id, 2 | 5) {
                        let b = &mut bounds[usize::from(id == 5)];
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
