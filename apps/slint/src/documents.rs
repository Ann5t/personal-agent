//! A draft can be entered from several conversations. Keep unsaved text
//! separate from both the chat composer and remote history refreshes.
use super::*;
use super::{json_i32 as num, json_text as text};

fn rows(v: &Value) -> impl DoubleEndedIterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}
fn label(v: &Value) -> String {
    let version = num(&v["version"]);
    let state = if num(&v["print"]) == version {
        "可下载"
    } else {
        "文稿"
    };
    format!("第 {version} 版 · {state}")
}
pub fn entries(out: &mut Vec<Turn>, turn: &Value, seq: i64) {
    if let Some(notice) = turn["document_notice"].as_str() {
        let mut item = message(false, notice);
        item.anchor = format!("{seq}/condition").into();
        out.push(response(item));
    }
    if let Some(link) = turn["notice_link"].as_object() {
        let mut item = message(false, "回到通知原文");
        if let Some(asset) = link.get("asset") {
            item.kind = "source".into();
            item.body = "考场通知".into();
            item.asset = num(asset);
            item.location = link.get("part").map_or(1, num).to_string().into();
        } else {
            item.kind = "recheck".into();
            item.asset = link.get("room").map_or(0, num);
            item.location = format!("{}:1", link.get("turn").map_or(0, num)).into();
        }
        item.anchor = format!("{seq}/condition/source").into();
        out.push(response(item));
    }
    for doc in rows(&turn["documents"]) {
        let id = num(&doc["doc"]);
        let mut m = message(false, text(&doc["title"]));
        m.kind = "manuscript".into();
        m.asset = id;
        m.anchor = format!("{seq}/draft/{id}").into();
        m.location = num(&doc["linked"]).to_string().into();
        m.label = format!("{}  ·  {}", label(doc), text(&doc["reason"])).into();
        out.push(response(m));
    }
}
pub fn clear(ui: &Chat) {
    let n = ui.global::<Manuscript>();
    n.invoke_reset();
    n.set_links(Default::default());
}
pub fn history(ui: &Chat, v: &Value, entering: bool) {
    let n = ui.global::<Manuscript>();
    if entering && !n.get_opened() || (n.get_opened() && v["active"] != n.get_room()) {
        clear(ui);
    }
    let mut ids = std::collections::HashSet::new();
    let mut links = vec![];
    for turn in rows(&v["turns"]).rev() {
        for doc in rows(&turn["documents"]) {
            let id = num(&doc["doc"]);
            if ids.insert(id) {
                links.push(DocLink {
                    doc: id,
                    title: text(&doc["title"]).into(),
                    summary: label(doc).into(),
                });
            }
        }
    }
    n.set_links(Rc::new(VecModel::from(links)).into());
    if n.get_opened()
        && !n.get_waiting()
        && (v["folder"] == "trash" || !ids.contains(&n.get_target()) && !n.get_editing())
    {
        n.invoke_reset();
    }
}
pub fn offline(ui: &Chat) {
    let n = ui.global::<Manuscript>();
    if n.get_opened() {
        n.set_ticket("".into());
        n.set_save_request(0);
        n.set_changed_elsewhere(true);
        n.set_notice("未收到确认，重连后请先核对版本。".into());
    }
}
// A retry of the same version needs a fresh identity even if its name and
// content are identical. Zero is reserved for exports outside this panel.
pub fn begin_download(ui: &Chat) -> i32 {
    use std::sync::atomic::{AtomicI32, Ordering};
    static NEXT: AtomicI32 = AtomicI32::new(1);
    let request = NEXT.update(Ordering::Relaxed, Ordering::Relaxed, |id| {
        id.checked_add(1).unwrap_or(1)
    });
    let n = ui.global::<Manuscript>();
    n.set_save_request(request);
    n.set_notice("正在下载打印版…".into());
    request
}
fn print_notice(ui: &Chat, request: i32, text: &str, finished: bool) {
    let n = ui.global::<Manuscript>();
    if request == 0
        || n.get_save_request() != request
        || !n.get_opened()
        || n.get_room() != ui.get_active()
        || !ui.get_connected()
    {
        return;
    }
    if finished {
        n.set_save_request(0);
    }
    n.set_notice(text.into());
}
pub fn downloaded(ui: &Chat, request: i32, outcome: platform::Publication) {
    use platform::Publication;
    match outcome {
        Publication::Failed => print_notice(ui, request, "下载未完成，请重试。", true),
        Publication::Saved => print_notice(ui, request, "已保存。打开文件即可离线打印。", true),
        #[cfg(any(target_os = "android", test))]
        Publication::Pending => print_notice(ui, request, "请在系统界面选择保存位置。", false),
    }
}
#[cfg(any(target_os = "android", test))]
pub fn print_saved(ui: &Chat, request: i32, status: i32) {
    match status {
        2 => print_notice(ui, request, "正在保存打印版…", false),
        1 => downloaded(ui, request, platform::Publication::Saved),
        0 => print_notice(ui, request, "已取消保存。", true),
        _ => print_notice(ui, request, "未能保存打印版，请重试。", true),
    }
}
#[cfg(all(test, not(pa_mobile)))]
pub(crate) fn document_window() -> (Chat, Rc<slint::platform::software_renderer::MinimalSoftwareWindow>) {
    use slint::platform::{
        Platform, WindowAdapter,
        software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
    };
    struct Headless(Rc<MinimalSoftwareWindow>);
    impl Platform for Headless {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
            Ok(self.0.clone())
        }
    }
    #[cfg(pa_linux_face)]
    crate::shared_fonts::prepare().unwrap();
    let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Headless(win.clone()))).unwrap();
    let ui = crate::platform::open().unwrap();
    ui.set_face(crate::shared_fonts::test_face(win.as_ref()).into());
    ui.set_touch_mode(true);
    ui.set_pairing(false);
    ui.set_connected(true);
    ui.set_ready(true);
    ui.set_active(7);
    ui.show().unwrap();
    win.set_size(slint::PhysicalSize::new(360, 720));
    let n = ui.global::<Manuscript>();
    n.set_target(10);
    n.set_room(7);
    (ui, win)
}

#[cfg(all(test, not(pa_mobile)))]
#[test]
fn history_reuse_requires_review_and_keeps_the_current_protection() {
    let (ui, _win) = document_window();
    let n = ui.global::<Manuscript>();
    let open = || {
        n.set_page(decode(&json!({"doc":10, "version":1, "current":3, "can_reuse":true,
            "parts":[{"part":9,"kind":"text","text":"原文","kept":false}]})));
        n.set_request("reuse".into());
        n.set_ticket("compare".into());
        n.set_selected(9);
    };
    let mut reply = json!({"room":7,"key":"compare","ok":true,
        "data":{"doc":10,"current":4,"version":4,"writable":true,
                "compare":{"part":9,"kind":"text","text":"新文字","kept":true}}});
    open();
    receive(&ui, &reply);
    assert_eq!(n.get_page().version, 4);
    assert_eq!(n.get_selected(), 9);
    assert!(n.get_editing() && n.get_check_update() && n.get_dirty());
    assert!(n.get_keep() && n.get_was_kept());
    assert_eq!(n.get_draft(), "原文");
    assert_eq!(n.get_saved(), "新文字");
    assert_eq!(n.get_compare(), "新文字");
    n.invoke_cancel();
    assert!(!n.get_editing() && n.get_draft().is_empty());
    for (part, writable, body) in [(8, true, "其他段"), (9, false, "已只读"), (9, true, "原文")] {
        open();
        reply["data"]["compare"]["part"] = json!(part);
        reply["data"]["compare"]["text"] = json!(body);
        reply["data"]["writable"] = json!(writable);
        receive(&ui, &reply);
        assert!(!n.get_editing() && !n.get_dirty());
        assert!(!n.get_notice().is_empty());
    }
}

#[cfg(all(test, not(pa_mobile)))]
#[test]
fn print_download_waits_for_the_picker() {
    let (ui, win) = document_window();
    let n = ui.global::<Manuscript>();
    n.set_page(DocPage {
        id: 10, version: 2, latest: 2, sha: "test".into(), fits: true,
        title: "打印测试".into(), detail: "两页 A4".into(), ..Default::default()
    });
    let frame = || {
        let mut pixels = vec![slint::Rgb8Pixel::default(); 360 * 720];
        slint::platform::update_timers_and_animations();
        assert!(win.draw_if_needed(|renderer| { renderer.render(&mut pixels, 360); }));
        pixels
    };
    let pending = || {
        let request = begin_download(&ui);
        downloaded(&ui, request, platform::Publication::Pending);
        request
    };
    let first = pending();
    assert!(!n.get_notice().contains("已保存"), "{}", n.get_notice());
    assert!(n.get_notice().contains("选择保存位置"));
    let choosing = frame();
    print_saved(&ui, first, 0);
    assert!(n.get_notice().contains("取消"));
    assert!(choosing[..360 * 160] != frame()[..360 * 160]);
    let second = pending();
    print_saved(&ui, first, 1);
    assert!(n.get_notice().contains("选择保存位置"));
    print_saved(&ui, second, 2);
    assert!(n.get_notice().contains("正在保存"));
    print_saved(&ui, second, -1);
    assert!(n.get_notice().contains("未能保存"));
    let third = pending();
    n.invoke_reset();
    n.set_target(11);
    n.set_room(7);
    let fourth = pending();
    print_saved(&ui, third, 1);
    downloaded(&ui, 0, platform::Publication::Saved);
    assert_eq!(n.get_save_request(), fourth);
    assert!(n.get_notice().contains("选择保存位置"));
    offline(&ui);
    print_saved(&ui, fourth, 1);
    assert!(!n.get_notice().contains("已保存"));
    let fifth = pending();
    print_saved(&ui, fourth, -1);
    print_saved(&ui, fifth, 2);
    assert!(!n.get_notice().contains("已保存"));
    print_saved(&ui, fifth, 1);
    print_saved(&ui, fifth, -1);
    assert!(n.get_notice().contains("已保存"));
    assert_eq!(n.get_save_request(), 0);
    let failed = begin_download(&ui);
    downloaded(&ui, failed, platform::Publication::Failed);
    print_saved(&ui, failed, 1);
    assert!(n.get_notice().contains("下载未完成"));
    ui.set_touch_mode(false);
    downloaded(&ui, begin_download(&ui), platform::Publication::Saved);
    assert!(n.get_notice().contains("已保存"));
}
fn decode_part(p: &Value) -> DocRow {
    DocRow {
        part: num(&p["part"]),
        kind: text(&p["kind"]).into(),
        body: text(&p["text"]).into(),
        kept: p["kept"] == true,
        manual: p["manual"] == true,
    }
}
fn decode(v: &Value) -> DocPage {
    let parts: Vec<_> = rows(&v["parts"]).map(decode_part).collect();
    let reviews: Vec<_> = rows(&v["suggestions"])
        .map(|s| DocIdea {
            id: num(&s["id"]),
            part: num(&s["part"]),
            based: num(&s["based"]),
            seen: num(&s["seen"]),
            current: text(&s["current"]).into(),
            proposed: text(&s["proposed"]).into(),
            reason: text(&s["reason"]).into(),
            outdated: s["outdated"] == true,
        })
        .collect();
    let layout = &v["layout"];
    let detail = &v["detail"];
    let follow = &v["follow"];
    let basis = rows(&follow["sources"])
        .map(|source| {
            let page = num(&source["page"]);
            let location = if page > 0 {
                format!(" · 第 {page} 页")
            } else if num(&source["line"]) > 0 {
                format!(" · 第 {} 行起", num(&source["line"]))
            } else {
                String::new()
            };
            DocBasis {
                room: num(&source["room"]),
                turn: num(&source["turn"]),
                part: num(&source["part"]),
                asset: num(&source["asset"]),
                body: format!(
                    "{}{location}\n「{}」",
                    text(&source["name"]),
                    text(&source["quote"])
                )
                .into(),
            }
        })
        .collect::<Vec<_>>();
    let pages = num(&layout["pages"]);
    let max = num(&layout["max_pages"]);
    let summary = if pages == 0 {
        text(&layout["error"]).to_owned()
    } else if max > 0 && pages > max {
        format!(
            "排出 {pages} 页，比要求多 {} 页。精简后可重新生成。",
            pages - max
        )
    } else {
        let sheets = num(&layout["sheets"]);
        let limit = if max > 0 {
            format!(" · 限 {max} 页")
        } else {
            String::new()
        };
        format!("A4 共 {pages} 页 · 双面 {sheets} 张{limit}")
    };
    DocPage {
        id: num(&v["doc"]),
        version: num(&v["version"]),
        latest: num(&v["current"]),
        at: num(&v["at"]),
        total: num(&v["count"]),
        previous: num(&detail["previous"]),
        next: num(&detail["next"]),
        last_print: num(&detail["last_print"]),
        review: num(&v["review"]),
        title: text(&v["title"]).into(),
        detail: text(&detail["description"]).into(),
        basis: Rc::new(VecModel::from(basis)).into(),
        other: num(&v["other"]["doc"]),
        other_label: text(&v["other"]["label"]).into(),
        tracking: text(&follow["status"]).into(),
        running: follow["active"] == true,
        printed: follow["printed"] == true,
        can_mark: v["can_mark"] == true,
        retry: num(&follow["retry"]),
        swap: text(&follow["replacement"]).into(),
        summary: summary.into(),
        writable: v["writable"] == true,
        can_reuse: v["can_reuse"] == true,
        fits: layout["fits"] == true,
        sha: text(&v["print"]["sha"]).into(),
        size: num(&v["print"]["bytes"]).to_string().into(),
        pending: num(&v["pending"]),
        rows: Rc::new(VecModel::from(parts)).into(),
        suggestions: Rc::new(VecModel::from(reviews)).into(),
    }
}

pub fn receive(ui: &Chat, v: &Value) {
    let n = ui.global::<Manuscript>();
    if !n.get_opened() || v["room"] != ui.get_active() || v["room"] != n.get_room() {
        return;
    }
    if v["event"] == "document_changed" {
        if v["doc"] != n.get_target() || n.get_waiting() {
            return;
        }
        let p = n.get_page();
        if n.get_editing() || p.version != p.latest {
            n.set_changed_elsewhere(true);
        } else if ui.get_ready() {
            n.invoke_action("parts".into(), p.at);
        } else {
            n.set_changed_elsewhere(true);
        }
        return;
    }
    if n.get_ticket().is_empty() || v["key"] != n.get_ticket().as_str() {
        return;
    }
    n.set_ticket("".into());
    if v["ok"] != true || v["data"]["doc"] != n.get_target() {
        if n.get_request() == "read" || n.get_request() == "parts" {
            n.set_page(Default::default());
        }
        n.set_notice(text(&v["note"]).into());
        n.set_changed_elsewhere(true);
        n.set_removing(false);
        return;
    }
    let data = &v["data"];
    let page = decode(data);
    n.set_changed_elsewhere(false);
    if n.get_request() == "reuse" {
        // A history comparison is just a read. Bind the draft to the
        // latest version and protection flag, never to the old page.
        let old = n.get_page();
        let current = decode_part(&data["compare"]);
        let selected = n.get_selected();
        n.invoke_cancel();
        if old.can_reuse && page.writable && page.version == page.latest
            && selected == current.part
            && let Some(row) = old.rows.iter().find(|r| r.part == selected && r.kind == current.kind)
        {
            if row.body == current.body {
                n.set_notice("这处文字和最新版相同。".into());
            } else {
                n.invoke_edit(current.clone());
                n.set_draft(row.body);
                n.set_compare(current.body);
                n.set_check_update(true);
                n.set_notice(format!("编辑框里是第 {} 版的文字。保存后只更新这一处。", old.version).into());
            }
        } else {
            n.set_notice("这处文字现在无法修改，已重新读取文稿。".into());
        }
    } else if n.get_request() == "compare" && n.get_editing() {
        if n.get_selected() > 0 {
            n.set_compare(text(&data["compare"]["text"]).into());
            n.set_check_update(true);
            n.set_keep(data["compare"]["kept"] == true);
        }
    } else {
        n.invoke_cancel();
    }
    if n.get_request() != "reuse" {
        n.set_notice(text(&data["note"]).into());
    }
    if page.pending == 0 || !page.writable {
        n.set_reviews(false);
    }
    n.set_page(page);
}

pub fn install(ui: &Chat) {
    let weak = ui.as_weak();
    ui.global::<Manuscript>().on_action(move |op, id| {
        let Some(ui) = weak.upgrade() else { return };
        let n = ui.global::<Manuscript>();
        if n.get_waiting() || !n.get_opened() || !ui.get_connected() {
            return;
        }
        let p = n.get_page();
        let room = ui.get_active();
        if room <= 0 || n.get_room() != 0 && n.get_room() != room {
            return;
        }
        if op == "continue" && p.writable {
            let mut prefix = format!("接着修改《{}》（文稿 {}）\n", p.title, p.id);
            let caret = prefix.len() as i32;
            let current = ui.get_draft();
            if !current.starts_with(&prefix) {
                prefix.push_str(&current)
            } else {
                prefix = current.to_string();
            }
            n.invoke_reset();
            ui.set_draft(prefix.into());
            ui.invoke_resume_draft(caret, true);
            return;
        }
        let key = uuid::Uuid::new_v4().simple().to_string();
        let mut v = json!({"op":"document","doc":n.get_target(),"room":room,"action":"read",
            "base":p.version,"at":p.at,"key":key,"review":p.review});
        match op.as_str() {
            "read" => {
                v["at"] = json!(0);
                v["review"] = json!(0);
                v["version"] = json!(id);
            }
            "parts" => {
                v["at"] = json!(id);
                if p.version != p.latest {
                    v["version"] = json!(p.version);
                }
            }
            "reviews" => {
                v["review"] = json!(id);
            }
            "compare" => {
                v["compare"] = json!(n.get_selected());
            }
            "reuse" if p.can_reuse && id > 0 && p.rows.iter().any(|row| row.part == id) => {
                n.set_selected(id);
                v["compare"] = json!(id);
                v["at"] = json!(0);
            }
            "save" | "delete" if p.writable => {
                let mut edit = json!({"keep":n.get_keep()});
                if n.get_selected() == 0 {
                    edit["kind"] = json!(n.get_kind().as_str());
                    v["at"] = json!(p.total / 12 * 12);
                } else {
                    edit["part"] = json!(n.get_selected());
                }
                if op == "delete" {
                    edit["delete"] = json!(true);
                    if p.total == p.at + 1 {
                        v["at"] = json!((p.at - 12).max(0));
                    }
                } else {
                    edit["text"] = json!(n.get_draft().as_str());
                }
                v["action"] = json!("edit");
                v["edits"] = json!([edit]);
            }
            "accept" | "dismiss" if p.writable => {
                let Some(entry) = p.suggestions.row_data(id as usize) else {
                    return;
                };
                v["action"] = json!(op.as_str());
                v["suggestion"] = json!(entry.id);
                v["seen"] = json!(entry.seen);
                v["rechecked"] = json!(entry.outdated);
                if p.pending == p.review + 1 {
                    v["review"] = json!((p.review - 4).max(0));
                }
            }
            "publish" if p.writable => {
                v["action"] = json!("publish");
            }
            "printed" if p.can_mark && !p.sha.is_empty() && !p.printed => {
                v["action"] = json!("printed");
            }
            "stop_follow" | "retry" if p.writable && p.running => {
                v["action"] = json!(op.as_str());
                v["task"] = json!(id);
            }
            _ => return,
        }
        n.set_save_request(0);
        n.set_request(op);
        n.set_room(room);
        n.set_ticket(key.as_str().into());
        n.set_notice("".into());
        if !write(v) {
            offline(&ui);
            return;
        }
        let weak = ui.as_weak();
        slint::Timer::single_shot(std::time::Duration::from_secs(15), move || {
            if let Some(ui) = weak.upgrade()
                && ui.global::<Manuscript>().get_ticket().as_str() == key
            {
                offline(&ui);
            }
        });
    });
}
