//! Live frames stay in memory. Only a confirmed crop can become an attachment.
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
    frozen: Option<(String, i32, i32)>,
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

// Bound every edge to the decoded buffer, including reverse drags and the
// right/bottom exclusive edges. Encode no surrounding pixels or metadata.
fn region(src: &Image, edges: [i32; 4]) -> Option<Image> {
    let [a, b, c, d] = edges;
    let buffer = src.to_rgba8()?;
    let width = buffer.width() as usize;
    let height = buffer.height() as usize;
    let left = usize::try_from(a.min(c)).ok()?;
    let top = usize::try_from(b.min(d)).ok()?;
    let right = usize::try_from(a.max(c)).ok()?;
    let bottom = usize::try_from(b.max(d)).ok()?;
    if right > width || bottom > height || right - left < 3 || bottom - top < 3 {
        return None;
    }
    let mut crop =
        SharedPixelBuffer::<Rgba8Pixel>::new((right - left) as u32, (bottom - top) as u32);
    let rows = crop.make_mut_slice().chunks_exact_mut(right - left);
    for (to, y) in rows.zip(top..bottom) {
        to.copy_from_slice(&buffer.as_slice()[y * width + left..y * width + right]);
    }
    Some(Image::from_rgba8(crop))
}

fn png_bytes(pic: &Image) -> Option<Vec<u8>> {
    let buf = pic.to_rgba8()?;
    let mut out = vec![];
    {
        let mut enc = png::Encoder::new(&mut out, buf.width(), buf.height());
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(png::Compression::Fast);
        let mut writer = enc.write_header().ok()?;
        writer.write_image_data(buf.as_bytes()).ok()?;
        writer.finish().ok()?;
    }
    Some(out)
}

fn unfreeze(ui: &Chat, state: &mut State) {
    state.frozen = None;
    let a = ui.global::<WindowDesk>();
    a.set_still(Image::default());
    a.set_marked(Image::default());
    a.set_crop_hint("".into());
}

fn same_window(ui: &Chat, state: &State) -> bool {
    ui.get_connected()
        && ui.get_active() == state.room
        && state.room > 0
        && state.frozen.as_ref().is_some_and(|(id, room, project)| {
            id == &state.session && *room == state.room && *project == ui.get_project()
        })
}

fn clear(ui: &Chat, state: &mut State) {
    unfreeze(ui, state);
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

pub fn install(ui: &Chat, uploads: crate::files::Upload) -> Panel {
    let panel = Panel::default();
    let weak = ui.as_weak();
    let capture = panel.clone();
    ui.global::<WindowDesk>()
        .on_crop(move |x, y, right, bottom| {
            let Some(ui) = weak.upgrade() else { return };
            let s = capture.borrow();
            let a = ui.global::<WindowDesk>();
            if !same_window(&ui, &s) || a.get_tab() != 1 {
                return;
            }
            if let Some(cropped) = region(&a.get_still(), [x, y, right, bottom]) {
                a.set_marked(cropped);
                a.set_crop_hint("".into());
            } else {
                a.set_crop_hint("请在画面里拖出稍大一些的范围。".into());
            }
        });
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
            "freeze"
                if a.get_tab() == 1
                    && !a.get_waiting()
                    && !s.session.is_empty()
                    && ui.get_connected()
                    && s.room == ui.get_active()
                    && a.get_picture().size().width > 0 =>
            {
                s.frozen = Some((s.session.clone(), s.room, ui.get_project()));
                a.set_still(a.get_picture());
                a.set_marked(Image::default());
                a.set_crop_hint("".into());
            }
            "redraw" => {
                a.set_marked(Image::default());
                a.set_crop_hint("".into());
            }
            "unfreeze" => unfreeze(&ui, &mut s),
            "attach" => {
                if !same_window(&ui, &s) || a.get_tab() != 1 {
                    unfreeze(&ui, &mut s);
                    return;
                }
                if !ui.get_ready()
                    || ui.get_busy()
                    || !ui.get_writable()
                    || uploads.borrow().is_some()
                {
                    a.set_crop_hint("请等当前任务结束后再添加。".into());
                    return;
                }
                let Some(bytes) = png_bytes(&a.get_marked()) else {
                    a.set_crop_hint("未能读取选区，请重新圈选。".into());
                    return;
                };
                hide(&ui, &mut s, false);
                drop(s);
                ui.invoke_show_alert_page();
                crate::files::attach_png(&ui, &uploads, bytes);
            }
            "close" => hide(&ui, &mut s, false),
            "reset" => clear(&ui, &mut s),
            _ if s.frozen.is_some() => {}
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
        unfreeze(ui, &mut s);
        s.session.clear();
        a.set_active(false);
        a.set_tab(0);
        a.set_picture(Image::default());
        a.set_frame("".into());
        return;
    }
    if !s.session.is_empty() && w["session"] != s.session {
        unfreeze(ui, &mut s);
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
            ui.invoke_show_alert_page();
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

#[cfg(test)]
mod crop_tests {
    use super::*;

    fn pixels() -> Image {
        let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(8, 6);
        for (i, p) in buf.make_mut_slice().iter_mut().enumerate() {
            *p = Rgba8Pixel::new(i as u8, 7, 11, 255);
        }
        Image::from_rgba8(buf)
    }

    #[test]
    fn only_the_confirmed_region_is_encoded_in_either_drag_direction() {
        let image = pixels();
        let expected = [10, 11, 12, 13, 18, 19, 20, 21, 26, 27, 28, 29];
        for rect in [[2, 1, 6, 4], [6, 4, 2, 1], [2, 4, 6, 1], [6, 1, 2, 4]] {
            let selected = region(&image, rect).unwrap();
            let file = png_bytes(&selected).unwrap();
            let decoded = image::load_from_memory(&file).unwrap().to_rgba8();
            assert_eq!(decoded.dimensions(), (4, 3));
            assert_eq!(decoded.pixels().map(|p| p[0]).collect::<Vec<_>>(), expected);
        }
    }

    #[test]
    fn bad_drags_never_resolve_to_a_full_frame() {
        let image = pixels();
        for rect in [
            [0, 0, 0, 0],
            [1, 1, 2, 3],
            [-1, 0, 8, 6],
            [0, 0, 8, 7],
            [9, 6, 0, 0],
            [i32::MIN, 1, i32::MAX, 4],
        ] {
            assert!(region(&image, rect).is_none());
        }
        let exact = region(&image, [8, 6, 5, 3]).unwrap().to_rgba8().unwrap();
        assert_eq!(exact.as_slice().last().unwrap().r, 47);
    }
}
