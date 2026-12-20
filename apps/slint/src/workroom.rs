//! A live frame is never a local file, a message, or an offline replay.
//! Navigation and pairing changes destroy the input authority immediately.
use crate::{Chat, WindowDesk, write};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer};
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

#[derive(Default)]
pub struct State {
    room: i32,
    session: String,
    request: String,
    op: String,
    since: Option<Instant>,
    poll: Option<Instant>,
    extract: String,
    sent: Option<String>,
}
pub type Panel = Rc<RefCell<State>>;

fn image(data: &str, w: u64, h: u64) -> Option<Image> {
    if !(1..=1100).contains(&w) || !(1..=700).contains(&h) || data.len() > 2400000 {
        return None;
    }
    let bytes = STANDARD.decode(data).ok()?;
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    if !matches!(
        reader.format()?,
        image::ImageFormat::Jpeg | image::ImageFormat::Png
    ) {
        return None;
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(w as u32);
    limits.max_image_height = Some(h as u32);
    limits.max_alloc = Some(24 * 1024 * 1024);
    reader.limits(limits);
    let decoded = reader.decode().ok()?.into_rgba8();
    if (decoded.width() as u64, decoded.height() as u64) != (w, h) {
        return None;
    }
    Some(Image::from_rgba8(
        SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(decoded.as_raw(), w as u32, h as u32),
    ))
}

fn clear(ui: &Chat, state: &mut State) {
    let a = ui.global::<WindowDesk>();
    a.set_tab(-1);
    a.set_active(false);
    a.set_handoff("".into());
    a.set_frame("".into());
    a.set_picture(Image::default());
    a.set_kind("".into());
    a.set_mode("".into());
    a.set_site("".into());
    a.set_url("".into());
    a.set_html("".into());
    a.set_input("".into());
    a.set_waiting(false);
    a.set_loading(false);
    a.set_notice("".into());
    a.set_busy(false);
    a.set_installed(false);
    a.set_selected(0);
    *state = State::default();
}

pub fn reset(ui: &Chat, panel: &Panel) {
    clear(ui, &mut panel.borrow_mut())
}

fn hide(ui: &Chat, s: &mut State, handed: bool) {
    let a = ui.global::<WindowDesk>();
    if a.get_mode() == "me" && !handed && ui.get_connected() && ui.get_active() == s.room {
        write(json!({"op":"workroom","action":"release","room":s.room,"session":s.session}));
    }
    let active = !s.session.is_empty();
    clear(ui, s);
    if active {
        s.room = ui.get_active();
        a.set_active(true);
    }
}

fn ask(ui: &Chat, s: &mut State, what: &str, x: i32, y: i32) {
    let a = ui.global::<WindowDesk>();
    if !ui.get_connected() || s.room <= 0 || s.room != ui.get_active() {
        return;
    }
    let request = uuid::Uuid::new_v4().simple().to_string();
    let mut cmd = json!({"op":"workroom","room":s.room,"action":what,"session":s.session,
        "frame":a.get_frame().as_str(),"request":request});
    match what {
        "start" => {
            let kind = match a.get_selected() {
                0 => "web",
                1 => "html",
                2 => "pad",
                _ => "calc",
            };
            cmd["kind"] = json!(kind);
            cmd["wide"] = json!(!ui.get_touch_mode());
            if kind == "web" {
                cmd["url"] = json!(a.get_url().as_str().trim());
            }
            if kind == "html" {
                if a.get_html().len() > 1_048_576 {
                    a.set_notice("单页 HTML 最多 1 MiB。".into());
                    return;
                }
                cmd["body"] = json!(a.get_html().as_str());
            }
        }
        "tap" => {
            cmd["x"] = json!(x);
            cmd["y"] = json!(y);
        }
        "up" | "down" => {
            cmd["action"] = json!("scroll");
            let size = a.get_picture().size();
            cmd["x"] = json!(size.width / 2);
            cmd["y"] = json!(size.height / 2);
            cmd["dy"] = json!(if what == "up" { -340 } else { 340 });
        }
        "size" => cmd["wide"] = json!(a.get_mobile()),
        "Backspace" | "Enter" => {
            cmd["action"] = json!("key");
            cmd["key"] = json!(what);
        }
        "text" => cmd["value"] = json!(a.get_input().as_str()),
        _ => {}
    }
    if !write(cmd) {
        a.set_notice("未发送，请检查连接。".into());
        return;
    }
    if what != "watch" {
        a.set_notice("".into());
        a.set_waiting(true);
    }
    s.since = Some(Instant::now());
    s.poll = None;
    s.request = request;
    s.op = what.to_owned();
}

pub fn install(ui: &Chat) -> Panel {
    let panel = Panel::default();
    let weak = ui.as_weak();
    let inside = panel.clone();
    ui.global::<WindowDesk>().on_action(move |op, x, y| {
        let Some(ui) = weak.upgrade() else { return };
        let a = ui.global::<WindowDesk>();
        let mut s = inside.borrow_mut();
        match op.as_str() {
            "open" => {
                clear(&ui, &mut s);
                a.set_tab(0);
                s.room = ui.get_active();
                if s.room > 0 && ui.get_connected() {
                    a.set_loading(true);
                    ask(&ui, &mut s, "watch", 0, 0);
                }
            }
            "close" => hide(&ui, &mut s, false),
            "reset" => clear(&ui, &mut s),
            _ if a.get_opened() && !a.get_waiting() => ask(&ui, &mut s, op.as_str(), x, y),
            _ => {}
        }
    });
    panel
}
pub fn tick(ui: &Chat, panel: &Panel) {
    let a = ui.global::<WindowDesk>();
    if !a.get_opened() && !a.get_active() {
        return;
    }
    let mut s = panel.borrow_mut();
    if ui.get_active() != s.room || ui.get_pairing() || !ui.get_connected() {
        return clear(ui, &mut s);
    }
    if !a.get_opened() {
        return;
    }
    if s.since
        .is_some_and(|t| t.elapsed() > Duration::from_secs(12))
    {
        a.set_loading(false);
        a.set_waiting(false);
        a.set_notice("未收到确认，请先核对画面。刚才的操作不会重发。".into());
        s.request.clear();
        s.since = None;
        s.poll = Some(Instant::now());
    }
    if s.poll.is_some_and(|time| time <= Instant::now()) && s.since.is_none() {
        ask(ui, &mut s, "watch", 0, 0);
    }
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}
pub fn receive(ui: &Chat, v: &Value, panel: &Panel) {
    let a = ui.global::<WindowDesk>();
    let mut s = panel.borrow_mut();
    if v["room"] != s.room || ui.get_active() != s.room {
        return;
    }
    if v["ended"].is_string() {
        if !s.session.is_empty() && v["ended"] != s.session {
            return;
        }
        let opened = a.get_opened();
        let reason = text(&v["failure"]);
        let kind = a.get_selected();
        let url = a.get_url();
        let html = a.get_html();
        clear(ui, &mut s);
        if opened && !reason.is_empty() {
            a.set_tab(0);
            s.room = ui.get_active();
            a.set_installed(true);
            a.set_selected(kind);
            a.set_url(url);
            a.set_html(html);
            a.set_notice(reason.into());
        }
        return;
    }
    if !a.get_opened() {
        return;
    }
    if v["cancelled"] == true && v["session"] == s.session {
        s.sent = None;
        s.extract.clear();
        a.set_busy(false);
        a.set_notice(text(&v["failure"]).into());
        return;
    }
    if v["session"] == s.session
        && !s.extract.is_empty()
        && v["request"] == s.extract
        && v.get("extracted").is_some()
    {
        s.extract.clear();
        let note = text(&v["extracted"]);
        if note.is_empty() {
            a.set_notice("临时文稿还是空的。".into());
            return;
        }
        if !ui.get_writable() || !ui.get_pending().is_empty() || ui.get_busy() || !ui.get_ready() {
            a.set_notice("暂时无法写入草稿，文稿仍在独立窗口。".into());
            return;
        }
        hide(ui, &mut s, false);
        drop(s);
        ui.invoke_append_to_draft(note.into(), false);
        return;
    }
    if s.request.is_empty() || v["request"] != s.request {
        return;
    }
    let op = std::mem::take(&mut s.op);
    s.since = None;
    a.set_waiting(false);
    a.set_loading(false);
    a.set_installed(v["installed"] == true);
    let failed = v["failure"].is_string();
    if failed {
        a.set_notice(text(&v["failure"]).into());
    }
    let w = &v["window"];
    if !w.is_object() {
        s.session.clear();
        a.set_active(false);
        a.set_tab(0);
        a.set_picture(Image::default());
        a.set_frame("".into());
        return;
    }
    if !s.session.is_empty() && w["session"] != s.session {
        a.set_input("".into());
        a.set_notice("已换到新窗口，请重新核对。".into());
        a.set_picture(Image::default());
        s.extract.clear();
        s.sent = None;
    }
    s.session = text(&w["session"]).to_string();
    a.set_active(true);
    a.set_kind(text(&w["kind"]).into());
    a.set_mode(text(&w["mode"]).into());
    a.set_mobile(w["width"] == 360);
    a.set_site(text(&w["url"]).into());
    if let Some(data) = w["image"].as_str() {
        let Some(pic) = image(
            data,
            w["width"].as_u64().unwrap_or_default(),
            w["height"].as_u64().unwrap_or_default(),
        ) else {
            a.set_notice("画面不完整，请收起后重新打开。".into());
            a.set_picture(Image::default());
            a.set_frame("".into());
            a.set_busy(true);
            a.set_tab(1);
            return;
        };
        a.set_picture(pic);
    }
    a.set_frame(text(&w["frame"]).into());
    if !failed && w["note"].as_str().is_some_and(|t| !t.is_empty()) {
        a.set_notice(text(&w["note"]).into());
    }
    let busy = w["busy"] == true;
    a.set_busy(busy);
    if a.get_tab() == 0 || (a.get_tab() == 2 && a.get_mode() != "me") {
        a.set_tab(1);
    }
    if !failed {
        if op == "give" {
            let ready = a.get_mode() == "ready";
            hide(ui, &mut s, true);
            a.set_handoff(
                if ready {
                    "已交给助手。发一条消息说明要做什么。"
                } else {
                    "已交给助手，仅限本轮。"
                }
                .into(),
            );
            return;
        }
        if op == "extract" {
            s.extract = s.request.clone();
        }
        if op == "text" {
            s.sent = Some(a.get_input().to_string());
        }
    }
    if !busy && s.sent.take().is_some_and(|x| x == a.get_input().as_str()) {
        a.set_input("".into());
    }
    s.poll = Some(Instant::now() + Duration::from_millis(if busy { 135 } else { 840 }));
}
