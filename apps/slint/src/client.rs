use serde_json::{Value, json};
use slint::{ComponentHandle, Model, VecModel};
use std::{
    io::{self, BufRead, Write},
    rc::Rc,
    sync::mpsc,
    time::Duration,
};

mod allowance;
mod archive;
mod attention;
mod caret;
mod changes;
mod compute;
#[path = "../../diagnostics.rs"]
mod diagnostics;
mod documents;
mod files;
mod follow;
mod lab;
mod margin;
#[path = "../../measurement.rs"]
mod measurement;
mod origins;
#[cfg(not(pa_mobile))]
mod page_clip;
mod pairing;
mod paused_view;
mod platform;
mod playback;
mod profiles;
mod progress;
mod receipts;
#[cfg(not(pa_mobile))]
mod local_setup;

fn queued_details(v: &Value) -> String {
    let n = v["attachments"].as_i64().unwrap_or(0);
    if n <= 0 {
        return String::new();
    }
    let first = v["first_file"].as_str().unwrap_or_default().replace(['\n', '\r'], " ");
    format!("{n} 个附件 · {first}")
}

#[test]
fn queue_caption_is_specific_to_the_current_message() {
    assert_eq!(queued_details(&json!({})), "");
    assert_eq!(queued_details(&json!({"attachments":1,"first_file":"讲义.txt"})), "1 个附件 · 讲义.txt");
    assert_eq!(queued_details(&json!({"attachments":2,"first_file":"课\n件","target":"书房"})), "2 个附件 · 课 件");
}
mod resume;
mod routes;
mod search;
mod settings;
#[cfg(feature = "surface-lab")]
mod surface_fixture;
mod workroom;
use platform::{Delivery, Native, Services, fonts as shared_fonts};
mod flow;
mod inline;
mod links;
mod render;
mod rich;
mod selection;
mod streaming;
mod transcript;

fn json_i32(value: &Value) -> i32 {
    value
        .as_i64()
        .and_then(|n| n.try_into().ok())
        .unwrap_or_default()
}

fn json_text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

type ReaderWindow = Chat;
fn parse(text: &str) -> Vec<Message> {
    links::answer(text)
}
fn response(block: Message) -> Turn {
    Turn {
        first: block,
        ..Default::default()
    }
}
fn user_turn(text: &str, anchor: slint::SharedString) -> Turn {
    let mut blocks = transcript::styled_blocks(text, false);
    // User text must not become an actionable assistant citation or drop the label.
    if blocks.iter().any(|m| m.asset > 0) {
        blocks.clear();
    }
    let mut parts = blocks.into_iter();
    let mut first = parts.next().unwrap_or_else(|| {
        let mut fallback = message(true, text);
        fallback.marked = fallback.body.clone();
        fallback.rich = slint::StyledText::from_plain_text(text);
        fallback
    });
    first.anchor = anchor;
    first.mine = true;
    transcript::turn(first, parts.collect())
}
slint::slint! { #[edition = "1.19"] import {Manuscript,DocRow,DocIdea,DocPage,DocLink,OriginEntry,OriginPage,Chat, ScreenEdge, Peer, Message, Room,FindingWork, Asset, Note, Cue, Turn, Equation, Run, CodeBand, LayoutResult, Pick, Ink, Notebook, MarginCard, Reply, Change, ArchiveDesk, ArchiveRow, LabDesk, LabRow, WindowDesk, PageClip, HostSetup} from "src/chat.slint"; export {Manuscript,DocRow,DocIdea,DocPage,DocLink,OriginEntry,OriginPage,Chat,ScreenEdge,Peer,Message,Room,FindingWork,Asset,Note,Cue,Turn,Equation,Run,CodeBand, LayoutResult,Pick,Ink, Notebook, MarginCard, Reply, Change, ArchiveDesk, ArchiveRow, LabDesk, LabRow, WindowDesk, PageClip, HostSetup} }
include!("direct.rs");
fn hit_anchor(
    turns: &[Turn],
    seq: i64,
    kind: i64,
    phrase: &str,
) -> Option<(slint::SharedString, f32)> {
    let prefix = format!("{seq}/");
    let mut best = None;
    let mut most = 0;
    for item in turns
        .iter()
        .filter(|item| item.first.anchor.starts_with(&prefix))
    {
        let msg = &item.first;
        if matches!(
            msg.kind.as_str(),
            "origin" | "trace" | "calculation" | "export" | "progress"
        ) || kind == 2 && msg.mine
            || kind == 1 && !msg.mine
        {
            continue;
        }
        let text = std::iter::once(msg.body.to_string())
            .chain(item.rest.iter().map(|r| r.body.to_string()))
            .collect::<Vec<_>>()
            .join("\n")
            .to_lowercase();
        let positions = phrase
            .split_whitespace()
            .filter_map(|term| text.find(&term.to_lowercase()))
            .collect::<Vec<_>>();
        if best.is_none() || positions.len() > most {
            let at = positions.iter().copied().min().unwrap_or_default();
            let ratio = (text[..at].chars().count().saturating_sub(48) as f32
                / text.chars().count().max(1) as f32)
                .min(0.95);
            most = positions.len();
            best = Some((msg.anchor.clone(), ratio));
        }
    }
    best
}

fn message(mine: bool, body: &str) -> Message {
    Message {
        mine,
        body: body.into(),
        ..Default::default()
    }
}
fn failed(ui: &Chat, text: &str) {
    ui.set_ready(false);
    ui.set_busy(false);
    ui.set_stoppable(false);
    ui.set_status(text.into());
}
fn key(room: i32, project: i32) -> i32 {
    if room == 0 { -project } else { room }
}
fn install_chat(ui: &Chat) -> slint::Timer {
    links::install(ui);
    settings::install(ui);
    let weak = ui.as_weak();
    ui.on_name_taken(move |name, except| {
        let normalize = |s: &str| {
            s.split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase()
        };
        let key = normalize(&name);
        !key.is_empty()
            && weak.upgrade().is_some_and(|ui| {
                ui.get_rooms()
                    .iter()
                    .any(|r| r.kind == 3 && r.project != except && normalize(&r.title) == key)
            })
    });
    let expanded = Rc::new(std::cell::RefCell::new(std::collections::HashSet::new()));
    let opened_projects = expanded.clone();
    let set = expanded.clone();
    ui.on_is_open(move |id, _revision| set.borrow().contains(&id));
    let weak = ui.as_weak();
    ui.on_expand(move |id, toggle| {
        if id <= 0 {
            return;
        }
        {
            let mut projects = expanded.borrow_mut();
            if !projects.insert(id) {
                if !toggle {
                    return;
                }
                projects.remove(&id);
            }
        }
        if let Some(ui) = weak.upgrade() {
            ui.set_revision(ui.get_revision().wrapping_add(1));
        }
    });
    ui.set_audio_player(!direct_mode() || platform::AUDIO);
    selection::install(ui);
    let margin_mode = margin::install(ui);
    ui.global::<Pick>()
        .on_search_block(|value, phrase| search::highlighted(&value, &phrase));
    ui.global::<Pick>().on_plain_block(|text, strong| {
        let plain = text.replace(&rich::TOKENS[..], "");
        let mut row = message(false, &plain);
        row.marked = if strong {
            format!("{}{plain}{}", rich::TOKENS[0], rich::TOKENS[1])
        } else {
            plain
        }
        .into();
        row
    });
    flow::install(ui);
    follow::install(ui);
    allowance::install(ui);
    origins::install(ui);
    documents::install(ui);
    changes::install(ui);
    routes::install(ui);
    if cfg!(feature = "surface-lab") {
        #[cfg(feature = "surface-lab")]
        surface_fixture::load(ui);
        return slint::Timer::default();
    }
    let sending = files::Upload::default();
    let drops = files::Drops::install(ui, sending.clone());
    let transfer = files::install(ui, sending.clone());
    let window_state = workroom::install(ui, sending.clone());
    #[cfg(not(pa_mobile))]
    page_clip::install(ui, sending.clone());
    let lab_state = lab::install(ui);
    let archive_state = archive::install(ui, sending.clone());
    let mut transfer_failed = false;
    let mut upload_interrupted = false;
    let rows = Rc::new(VecModel::default());
    ui.set_messages(rows.clone().into());
    let weak = ui.as_weak();
    let positions = Rc::new(std::cell::RefCell::new(std::collections::HashMap::new()));
    let saved = positions.clone();
    let pending_search = Rc::new(std::cell::RefCell::new(String::new()));
    let needle = pending_search.clone();
    let queue = ui.as_weak();
    ui.on_inspect_queue(move |op, pos, id, stamp, text| {
        let Some(ui) = queue.upgrade() else {
            return;
        };
        if !ui.get_ready() || !ui.get_connected() || ui.get_active() <= 0 {
            return;
        }
        if !write(
            json!({"op":op.as_str(),"id":ui.get_active(),"position":pos,"message":id,
            "stamp":stamp.as_str(),"text":text.as_str()}),
        ) {
            ui.set_status("未连接，队列未修改。".into());
        }
    });
    ui.on_manage(move |op, id, text| {
        let Some(ui) = weak.upgrade() else { return };
        let original = op == "original";
        let (op, text) = if original {
            ("locate".into(), text)
        } else if op == "jump" {
            let n = text.trim().parse::<i64>().ok().filter(|n| *n > 0);
            if n.is_none()
                || (ui.get_paged() && n.unwrap_or_default() > i64::from(ui.get_last_part()))
            {
                let msg = if ui.get_paged() {
                    format!("请输入 1 到 {} 的页码。", ui.get_last_part())
                } else {
                    "行号从 1 开始，请输入整数。".to_owned()
                };
                ui.set_jump_error(msg.into());
                return;
            }
            ("preview".into(), text.trim().into())
        } else {
            (op, text)
        };
        if direct_mode()
            && matches!(
                op.as_str(),
                "listen"
                    | "stop_audio"
                    | "preview"
                    | "trace"
                    | "calculation"
                    | "project"
                    | "navigate"
                    | "lab_origin"
                    | "open"
                    | "activate"
                    | "move"
                    | "locate"
                    | "relocate"
                    | "purge"
            )
        {
            let request = playback::stop(&ui);
            if op == "stop_audio" {
                return;
            }
            if op == "listen" {
                let sent =
                    write(json!({"op":"listen","id":id,"text":text.as_str(),"request":request}));
                ui.set_playing(if sent { "加载原音…" } else { "已断开" }.into());
                return;
            }
        }
        if matches!(
            op.as_str(),
            "open" | "activate" | "project" | "navigate" | "lab_origin" | "locate" | "close_result"
        ) {
            attention::cancel_request(&ui);
        }
        if matches!(op.as_str(), "read_result" | "close_result" | "result_page") {
            if !write(json!({"op":op.as_str(),"id":id,"text":text.as_str()})) {
                ui.set_status("连接已断开，请重连后再查看。".into());
            } else if op == "read_result" {
                ui.set_requested_result_room(id);
                ui.set_requested_result_id(text);
            }
            return;
        }
        if op == "listen" || op == "stop_audio" {
            ui.set_playing(
                if op == "listen" {
                    "加载原音…"
                } else {
                    ""
                }
                .into(),
            );
            if !write(json!({"op":op.as_str(),"id":id,"text":text.as_str()})) {
                ui.set_playing("已断开".into());
            }
            return;
        }
        if !ui.get_ready()
            || (ui.get_busy() && (op == "move" || op == "rename"))
            || ((op == "rename" || (op == "project" && id < 0)) && text.trim().is_empty())
        {
            return;
        }
        if matches!(
            op.as_str(),
            "preview" | "trace" | "calculation" | "compare_versions" | "compare_offer"
        ) {
            ui.set_ready(false);
            if op == "compare_versions" || op == "compare_offer" {
                ui.set_duplicate("正在比较原文…".into());
            }
        } else if op != "search" && op != "reorder" && op != "continue_queue" {
            saved.borrow_mut().insert(
                key(ui.get_active(), ui.get_project()),
                (
                    ui.invoke_reading(),
                    if op == "more" {
                        ui.invoke_content_size()
                    } else {
                        0.
                    },
                ),
            );
            ui.set_ready(false);
        }
        let mut request = json!({"op":op.as_str(),"id":id,"text":text.as_str()});
        if op == "activate" {
            request["sequence"] = json!(text.parse::<i64>().unwrap_or_default());
        }
        if op == "search" && text.trim().is_empty() {
            request["text"] = json!("");
            ui.set_finding(false);
        }
        if op == "search" || op == "locate" {
            request["trash"] = json!(!original && ui.get_search_trash());
            if op == "search" {
                request["related"] = json!(ui.get_related());
            }
            if op == "locate" {
                let seq = text
                    .split_once(':')
                    .and_then(|(n, _)| n.parse::<i32>().ok());
                *needle.borrow_mut() = if original || text.ends_with(":0") {
                    String::new()
                } else {
                    ui.get_matches()
                        .iter()
                        .find(|hit| hit.id == id && Some(hit.rank) == seq && !hit.needle.is_empty())
                        .map_or_else(
                            || ui.get_looking_for().to_string(),
                            |hit| hit.needle.to_string(),
                        )
                };
            }
        }
        if op == "source_link" {
            let url = text.trim();
            request["text"] = json!(if url.contains("://") {
                url.to_owned()
            } else {
                format!("https://{url}")
            });
        }
        if op == "discard" {
            request["copies"] = json!(text.parse::<i64>().unwrap_or(1));
        }
        if !write(request) {
            failed(&ui, "连接已断开");
        }
    });
    let weak = ui.as_weak();
    compute::install(ui);
    progress::install(ui);
    receipts::install(ui);
    let caret_ui = ui.as_weak();
    ui.on_save_caret(move |at| {
        if direct_mode()
            && let Some(ui) = caret_ui.upgrade()
            && !ui.get_draft_unsaved()
        {
            caret::remember(&offline_file(&ui), &ui.get_draft(), at);
        }
    });
    let draft_ui = ui.as_weak();
    ui.on_byte_count(|text| text.len() as i32);
    ui.on_save_draft(move |text| {
        if direct_mode()
            && let Some(ui) = draft_ui.upgrade()
        {
            // A route can disappear before we receive the disconnect event.
            save_offline(&ui, &text);
        }
        write(json!({"op":"draft","text":text.as_str()}));
    });
    let reading_ui = ui.as_weak();
    ui.on_remember(move |id, y, anchor, ratio| {
        if id > 0 {
            let bookmark =
                json!({"op":"bookmark","id":id,"offset":y,"anchor":anchor.as_str(),"ratio":ratio});
            if direct_mode() {
                let connected = reading_ui.upgrade().is_some_and(|ui| ui.get_connected());
                remember_position(bookmark, connected, |pos| store_snapshot("position", pos));
            } else {
                write(bookmark);
            }
        }
    });
    ui.on_send(move |op| {
        let Some(ui)=weak.upgrade() else{return};
        let draft=ui.get_draft();
        if ui.get_pairing() || !ui.get_connected() || !ui.get_ready() || !ui.get_writable() || draft.trim().is_empty(){return}
        let target=ui.get_compute_target();
        if op=="steer" && (!target.is_empty() || !ui.get_pending().is_empty()) {return}
        if ui.get_only_here() && !ui.get_can_changes(){ui.set_status("主服务暂不支持只用本对话，请更新后重试。".into());return}
        if !write(json!({"op":op.as_str(),"id":ui.get_active(),"project":ui.get_project(),"local_context":ui.get_only_here(),"generation":ui.get_generation(),"text":draft.as_str(),"executor":target.as_str(),"automatic":ui.get_auto_compute() && target.is_empty() && op!="steer"})){
            failed(&ui,"连接已断开");return;
        }
        ui.set_ready(false);
        if direct_mode() {ui.set_draft_unsaved(false);}
        ui.set_status("正在等待送达确认…".into());
    });
    let weak = ui.as_weak();
    ui.on_stop(move || {
        if let Some(ui) = weak.upgrade()
            && ui.get_stoppable()
        {
            ui.set_stoppable(false);
            if write(json!({"op":"stop","id":ui.get_active(),"generation":ui.get_generation()})) {
                ui.set_status("正在停止…".into())
            } else {
                failed(&ui, "连接已断开")
            }
        }
    });
    let (tx, rx) = mpsc::sync_channel::<Value>(128);
    let next_session = tx.clone();
    if direct_mode() {
        let retry_ui = ui.as_weak();
        let retry_tx = tx.clone();
        ui.on_retry_storage(move || {
            if let Some(ui) = retry_ui.upgrade()
                && !ui.get_storage_error().is_empty()
            {
                start_direct(&ui, retry_tx.clone());
            }
        });
        start_direct(ui, tx);
    } else {
        std::thread::spawn(move || {
            for line in io::stdin().lock().lines().map_while(Result::ok) {
                let Ok(v) = serde_json::from_str(&line) else {
                    break;
                };
                if tx.send(v).is_err() {
                    break;
                }
            }
            let _ = tx.send(json!({"event":"closed"}));
        });
    }
    let weak = ui.as_weak();
    let timer = slint::Timer::default();
    let mut inbox = attention::Inbox::default();
    let mut answer = String::new();
    let mut active_status = String::new();
    let mut live = None;
    let mut dirty = false;
    let mut complete = false;
    let mut last_draw = std::time::Instant::now();
    let mut error = false;
    let mut initial = true;
    let mut first_receipt = None;
    let mut restore: Option<(f32, f32)> = None;
    let mut hits = Vec::<Room>::new();
    let mut seek: Option<(slint::SharedString, f32)> = None;
    let mut preview: Option<files::Preview> = None;
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(32),
        move || {
            let Some(ui) = weak.upgrade() else { return };
            Native::audio_tick(&ui);
            lab::tick(&ui,&lab_state);
            workroom::tick(&ui,&window_state);
            ui.invoke_flush_scroll();
            if let Some((mut y, old_size)) = restore.take() {
                if old_size > 0. && y >= 0. {
                    y += ui.invoke_content_size() - old_size;
                }
                ui.invoke_restore(y);
                if let Some((tag, ratio)) = seek.take() {
                    ui.invoke_seek_to(tag, ratio);
                }
            }
            for v in rx.try_iter().take(128) {
                let text = v["text"].as_str().unwrap_or_default();
                let room = v["room"].as_i64().unwrap_or_default() as i32;
                let event = v["event"].as_str();
                if room != 0 && room != ui.get_active() && !matches!(event,Some("reorganized"|"work_ack"|"result_detail")) {
                    continue;
                }
                if ui.get_previewing() && preview.as_ref().is_some_and(|p|p.obsolete(&v)) {
                    files::preview(&ui,&json!({"position":"内容已变化","text":"此前的资料或提醒已更新或移除。请返回查看最新内容。"}));
                    preview=None;
                }
                match event {
                    Some("workroom")=>workroom::receive(&ui,&v,&window_state),
                    Some("lab"|"lab_changed")=>lab::receive(&ui,&v,&lab_state),
                    Some("open_experiment") if v["active"]==ui.get_active() && v["project"]==ui.get_project()
                        && ui.get_connected() && v["experiment"].as_i64().is_some_and(|n|n>0 && i32::try_from(n).is_ok())=>{
                        ui.global::<LabDesk>().invoke_action("from-source".into(),json_i32(&v["experiment"]));
                    }
                    Some("archive"|"archive_done"|"archive_removed")=>archive::receive(&ui,&v,&archive_state),
                    Some("margin")=>margin::receive(&ui,&v,&margin_mode.borrow()),
                    Some("margins")=>margin::update(&ui,&v["items"],v["changed"].as_i64().unwrap_or_default() as i32),
                    Some("peers"|"peer_error"|"ticket")=>settings::receive(&ui,&v),
                    Some("paired"|"connection_updated") => {
                        settings::load(&ui);
                        if let Some(p) = cached("connection") {
                            #[cfg(not(pa_mobile))]
                            local_setup::refresh(&ui,Some(&p));
                            ui.set_current_server(profiles::label(&p).into());
                        }
                        if event==Some("paired") {
                            ui.invoke_finish_pairing();
                        } else if v["saved"]==false {
                            ui.set_peer_feedback("这次已连接，暂未能在本机保存新地址。".into());
                        }
                    }
                    Some("pair_error") => {
                        ui.invoke_pair_failed(text.into(), v["replace_invite"] == true);
                    }
                    Some("clip") if direct_mode() => playback::receive(&ui,&v),
                    Some("playing") => {
                        ui.set_playing(v["text"].as_str().unwrap_or_default().into())
                    }
                    Some("feedback_changed") => ui.set_feedback_notice("反馈或跟进范围已变化。请核对后再选。".into()),
                    Some("work_ack")=>follow::receive(&ui,&v),
                    Some("document"|"document_changed")=>documents::receive(&ui,&v),
                    Some("history_graph")=>origins::receive(&ui,&v),
                    Some("changes")=>changes::receive(&ui,&v),
                    Some("routes")=>routes::receive(&ui,&v),
                    Some("routes_changed")=>routes::changed(&ui,&v),
                    Some("graph_changed")=>origins::expired(&ui,"另一台设备更新了记录，请查看最新依据。"),
                    Some("budget")=>allowance::update(&ui,&v["budget"]),
                    Some("memory_result")=>ui.set_file_notice(text.into()),
                    Some("personal_changed") if v["room"]==ui.get_active() && ui.get_previewing() && ui.get_evidence() => {
                        ui.invoke_close_reference();
                        ui.set_exchange(Default::default());
                        ui.set_preview_text("".into());
                        ui.set_personal_evidence(false);
                    }
                    Some("queue_item") if v["room"]==ui.get_active() => {
                        let count=v["count"].as_i64().unwrap_or_default() as i32;
                        let ack=match v["action"].as_str() {
                            Some("queue_edit")=>"修改已保存，队列仍暂停。",
                            Some("queue_cancel") if v["returned"].as_u64().unwrap_or(0)>0=>{
                                ui.set_file_notice("已撤销。恢复的附件已退回本机草稿，发送前请核对。".into());
                                "已撤销，附件已退回本机草稿。"
                            }
                            Some("queue_cancel") if v["released"].as_i64().unwrap_or(0)>0=>{
                                ui.set_file_notice("已撤销，附件已退回发送设备的草稿。".into());
                                "附件已退回发送设备的草稿。"
                            }
                            Some("queue_cancel")=>"已撤销一条指令，队列仍暂停。",
                            _=>"",
                        };
                        let stamp=slint::SharedString::from(v["stamp"].as_str().unwrap_or_default());
                        ui.set_queue_stamp(stamp.clone());
                        ui.invoke_show_queued(v["message"].as_i64().unwrap_or_default() as i32,
                            v["position"].as_i64().unwrap_or_default() as i32,count,stamp,
                            v["text"].as_str().unwrap_or_default().into(),
                            v["target"].as_str().unwrap_or_default().into(),queued_details(&v).into(),ack.into());
                    }
                    Some("project_changed") => {
                        let project=v["project"].as_i64().unwrap_or_default() as i32;
                        if v["reset"]==true {
                            playback::stop(&ui);
                            ui.set_exchange(Default::default());
                            ui.set_preview_text("".into());
                            ui.set_photo(Default::default());
                        }
                        if v["folder"]=="purge" {
                            positions.borrow_mut().remove(&-project);
                            opened_projects.borrow_mut().remove(&project);
                        }
                        hits.clear();
                        ui.set_matches(Default::default());
                        ui.invoke_project_changed(v["reset"]==true,v["own"]==true,v["folder"].as_str().unwrap_or_default().into());
                    }
                    Some("reorganized") => {
                        let id=v["room"].as_i64().unwrap_or_default() as i32;
                        if ui.get_active()==id || ui.get_previewing() {
                            playback::stop(&ui);
                            ui.invoke_changed_scope();
                            ui.set_exchange(Default::default());
                            ui.set_preview_text("".into());
                            ui.set_photo(Default::default());
                        }
                        if v["to"].as_i64().is_some_and(|p|p>=0) && v["reveal"]==true{
                            ui.invoke_show_moved(v["to"].as_i64().unwrap() as i32);
                        }
                        if v["removed"]==true{positions.borrow_mut().remove(&id);}
                        hits.retain(|row:&Room|row.id!=id);
                        ui.set_matches(Rc::new(VecModel::from(hits.clone())).into());
                    }
                    Some("preview") if (v["version_project"].is_i64() && (v["version_project"]!=ui.get_project() || !ui.get_viewing_project_files()))
                     || (v["offer_room"].is_i64() && (v["offer_room"]!=ui.get_active() || !ui.get_library()
                         || v["offer_key"]!=ui.get_material_hint().token.as_str())) => {
                        ui.set_duplicate("".into());
                        ui.set_ready(true);
                    }
                    Some("preview") if ui.get_previewing() && v["invalid"]==ui.get_preview_id() => {
                        ui.set_jump_error(text.into());
                        ui.set_ready(true);
                    }
                    Some("preview") => {
                        preview=files::Preview::watch(&v,ui.get_active(),ui.get_project());
                        if v["version_project"].is_i64() || v["offer_room"].is_i64() {ui.set_duplicate("".into());}
                        ui.set_playing("".into());
                        ui.set_evidence(v["trace"]==true);
                        ui.set_personal_evidence(v["personal"]==true);
                        ui.set_statement_entry(v["entry"].as_i64().unwrap_or(0) as i32);
                        ui.set_calculation(v["calculation"]==true);
                        let mut exchange=vec![];
                        if ui.get_calculation() {
                            // Keep program and stdout literal, never parse executable output as links.
                            for (caption,body) in [("",Some(text)),("Python",v["program"].as_str()),("运行输出",v["output"].as_str())] {
                                if let Some(s)=body.filter(|s|!s.is_empty()) {
                                    let mut item=message(false,s);
                                    item.marked=s.into();
                                    item.rich=slint::StyledText::from_plain_text(s);
                                    if !caption.is_empty() {
                                        item.kind="code".into();
                                        item.label=caption.into();
                                    }
                                    exchange.push(response(item));
                                }
                            }
                        } else if ui.get_evidence(){
                            let header=slint::SharedString::from(format!("prior-{}-{}",v["asset"],v["part"]));
                            if !text.is_empty(){exchange.push(user_turn(text,header.clone()));}
                            for (index,mut block) in transcript::styled_blocks(v["reply"].as_str().unwrap_or(""),false).into_iter().enumerate() {
                                block.anchor=format!("{header}/{index}").into();
                                exchange.push(response(block));
                            }
                        }
                        ui.set_exchange(Rc::new(VecModel::from(exchange)).into());
                        files::preview(&ui, &v);
                        ui.set_status("".into());
                        ui.set_ready(true);
                    }
                    Some("library") => files::library(&ui, &v),
                    Some("attention")=>inbox.offer(&ui,&v),
                    Some("result_detail")=>inbox.receive_result(&ui,&v),
                    Some("revoked" | "client_profile_changed") => {
                        margin::reset(&ui);
                        workroom::reset(&ui,&window_state);
                        lab::close(&ui,&lab_state);
                        archive::close(&ui,&archive_state);
                        let changed = event == Some("client_profile_changed");
                        first_receipt = None;
                        ui.set_unconfirmed(false);
                        ui.set_receipt_note("".into());
                        ui.set_reconnecting(false);
                        ui.set_draft_unsaved(false);
                        inbox.clear(&ui);
                        Native::cancel_picker();
                        playback::stop(&ui);
                        ui.set_connected(false);
                        ui.set_ready(false);
                        ui.set_writable(false);
                        ui.set_busy(false);
                        ui.set_stoppable(false);
                        ui.set_library(false);
                        ui.set_active_project(Default::default());
                        ui.set_project(0);
                        ui.set_shared_files(Default::default());
                        ui.set_local_files(Default::default());
                        ui.set_assets(Default::default());
                        ui.set_exchange(Default::default());
                        ui.set_pending("".into());
                        ui.set_cues(Default::default());
                        ui.set_photo(Default::default());
                        ui.set_news_title("".into());
                        ui.set_watched_items(Default::default());
                        ui.set_current_work(Default::default());
                        ui.set_work_sheet(Default::default());
                        ui.set_news_id(0);
                        ui.set_previewing(false);
                        ui.set_preview_text("".into());
                        ui.global::<Pick>().invoke_clear_range();
                        ui.set_draft("".into());
                        ui.set_compute_target("".into());
                        compute::refresh(&ui,&Value::Null);
                        hits.clear();
                        ui.set_matches(Default::default());
                        ui.set_rooms(Default::default());
                        ui.set_inbox(Default::default());
                        ui.set_result_room(0);
                        ui.set_result_body("".into());
                        ui.set_scopes(Default::default());
                        allowance::update(&ui,&Value::Null);
                        ui.set_can_origins(false);
                        ui.set_can_changes(false);
                        routes::clear(&ui);
                        documents::clear(&ui);
                        ui.set_change_count(0);
                        ui.set_only_here(false);
                        ui.set_can_budget(false);
                        ui.set_origin_page(Default::default());
                        ui.set_disabled_device(!changed);
                        ui.set_pair_issue(false);
                        ui.invoke_clear_settings();
                        ui.set_peers(Default::default());
                        ui.set_title_text("设备已停用".into());
                        ui.set_status("此设备已停用，请在其他已配对设备的设置里恢复".into());
                        rows.set_vec(Vec::new());
                        answer.clear();
                        dirty = false;
                        live = None;
                        initial = true;
                        restore = None;
                        seek = None;
                        // No delayed result, search or selection from this connection
                        // may be applied to the next one, even for an identical room id.
                        drops.clear();
                        sending.borrow_mut().take();
                        transfer.borrow_mut().take();
                        upload_interrupted = false;
                        transfer_failed = false;
                        preview = None;
                        complete = false;
                        error = false;
                        active_status.clear();
                        pending_search.borrow_mut().clear();
                        positions.borrow_mut().clear();
                        opened_projects.borrow_mut().clear();
                        inbox = attention::Inbox::default();
                        attention::clear_pending();
                        ui.set_requested_result_room(0);
                        ui.set_result_room(0);
                        ui.set_result_body("".into());
                        ui.set_result_title("".into());
                        ui.set_linked_experiment(0);
                        ui.set_active(0);
                        ui.set_generation(0);
                        ui.set_queued(0);
                        ui.set_archive_count(0);
                        ui.set_trash_count(0);
                        ui.set_more(false);
                        ui.set_newer(false);
                        ui.set_configured(false);
                        ui.set_retry_hint(Default::default());
                        ui.set_unread_elsewhere(false);
                        ui.set_subscribed(false);
                        ui.set_recall_setting(0);
                        ui.set_recall_elsewhere(false);
                        ui.set_long_answer(false);
                        ui.set_calculation(false);
                        ui.set_evidence(false);
                        ui.set_personal_evidence(false);
                        ui.set_highlight("".into());
                        ui.set_revealed("".into());
                        ui.set_version("".into());
                        ui.set_last_prompt("".into());
                        ui.set_opening_reply(false);
                        ui.invoke_reset_server_view();
                        if changed {
                            *READER.lock().unwrap() = resume::Reader::default();
                            ui.invoke_finish_pairing();
                            ui.set_title_text("正在连接".into());
                            ui.set_status("正在连接…".into());
                            start_direct(&ui, next_session.clone());
                        }
                    }
                    Some("mobile_offline") => {
                        inbox.disconnected();
                        playback::stop(&ui);
                        ui.set_connected(false);
                        ui.set_pair_issue(v["reason"].is_string());
                        ui.set_reconnecting(v["reason"].as_str().is_none());
                        ui.set_ready(false);
                        ui.set_stoppable(false);
                        ui.set_status(
                            if let Some(reason)=v["reason"].as_str(){
                                reason
                            } else if ui.get_writable() {
                                "重连中，可写草稿"
                            } else {
                                "未连接 · 正在重试"
                            }
                            .into(),
                        );
                    }
                    Some("offline") => {
                        margin::offline(&ui);
                        workroom::reset(&ui,&window_state);
                        lab::offline(&ui,&lab_state);
                        documents::offline(&ui);
                        archive::offline(&ui);
                        ui.set_connected(false);
                        ui.set_ready(true);
                        ui.set_stoppable(false);
                        drops.clear();
                        upload_interrupted |= sending.borrow_mut().take().is_some();
                        transfer.borrow_mut().take();
                        transfer_failed = false;
                        ui.set_status(
                            "离线 · 正在重连，草稿保存在本机，未确认的操作不会自动重发".into(),
                        );
                    }
                    Some("upload_offset") => {
                        if let Some(tx) = sending.borrow().as_ref()
                            && let Some(offset) = v["offset"].as_u64()
                        {
                            let a=ui.global::<ArchiveDesk>();
                            if !a.get_transfer().is_empty() {a.set_transfer(format!("已上传 {:.1} MiB · 关闭后可在待处理里查看",offset as f64/1048576.).into());}
                            let _ = tx.send(offset);
                        }
                    }
                    Some("notice") => {
                        if v["op"] == "document_save"
                            && let Some(d) = transfer.borrow_mut().take_if(|d| d.print_request != 0)
                        {
                            transfer_failed = false;
                            documents::downloaded(&ui, d.print_request, platform::Publication::Failed);
                        }
                        let a=ui.global::<ArchiveDesk>();
                        if a.get_opened() && (a.get_waiting() || !a.get_transfer().is_empty()){
                            a.set_transfer("".into());a.set_ticket("".into());
                            a.set_notice("未完成。请检查所选文件和连接，核对主服务与客户端版本。".into());
                        }
                        if direct_mode() { receipts::refresh(&ui); }
                        drops.clear();
                        sending.borrow_mut().take();
                        ui.set_status(text.into());
                        ui.set_ready(true);
                    }
                    Some("accepted") if v["cleanup_failed"] == true => {
                        ui.set_receipt_note("消息已送达，本机草稿清理失败。请勿重复发送。".into());
                    }
                    Some("accepted") if v["preserve"] != true => {
                        if direct_mode() {
                            first_receipt = receipts::new_destination(&v);
                            receipts::refresh(&ui);
                        }
                        if direct_mode() && (ui.get_draft_unsaved() || !acknowledge_draft(
                            &profiles::home(), &v["submitted"], ui.get_project(), ui.get_active(),
                            ui.get_draft().as_str(),ui.get_compute_target().as_str(),ui.get_only_here(),
                        )) {
                            continue;
                        }
                        ui.set_draft("".into());
                        ui.set_compute_target("".into());
                        compute::describe(&ui);
                        ui.set_draft_unsaved(false);
                    }
                    Some("part") => {
                        if transfer
                            .borrow_mut()
                            .as_mut()
                            .and_then(|d| d.chunk(v["data"].as_str()?))
                            .is_none()
                        {
                            transfer_failed = true;
                        }
                    }
                    Some("upload_failed") => transfer_failed = true,
                    Some("duplicate") => ui.set_duplicate(format!("已存在 · {}",v["text"].as_str().unwrap_or_default()).into()),
                    Some("version_result") => ui.set_duplicate(v["text"].as_str().unwrap_or_default().into()),
                    Some("transferred") => {
                        let a=ui.global::<ArchiveDesk>();
                        if a.get_opened() && !a.get_transfer().is_empty(){a.set_transfer("".into());}
                        sending.borrow_mut().take();
                        if let Some(d) = transfer.borrow_mut().take() {
                            let request = d.print_request;
                            let outcome = if transfer_failed { platform::Publication::Failed } else { d.complete() };
                            transfer_failed = outcome == platform::Publication::Failed;
                            documents::downloaded(&ui, request, outcome);
                        }
                        ui.set_status(
                            if transfer_failed {
                                "文件传输不完整，请重试。"
                            } else {
                                ""
                            }
                            .into(),
                        );
                        ui.set_ready(true);
                        if transfer_failed && a.get_opened(){a.set_notice("文件传输未完成，请重试。".into());}
                        if transfer_failed { drops.clear(); } else { drops.next(&ui, &sending); }
                        transfer_failed = false;
                    }
                    Some("matches")=>{
                        if ui.get_looking_for()!=text || ui.get_search_trash()!=(v["trash"]==true){continue;}
                        let before=v["before"].as_i64().unwrap_or_default();
                        let related=v["related"]==true;
                        if ui.get_related()!=related {continue;}
                        if before==0 && !related {hits.clear();}else if before!=ui.get_find_next() as i64 {continue;}
                        for row in v["items"].as_array().into_iter().flatten(){
                            hits.push(Room{
                                id:row["id"].as_i64().unwrap_or_default() as i32,
                                kind:row["kind"].as_i64().unwrap_or_default() as i32,
                                project:row["project"].as_i64().unwrap_or_default() as i32,
                                rank:row["seq"].as_i64().unwrap_or_default() as i32,
                                title:row["title"].as_str().unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ").into(),
                                origin:row["origin"].as_str().unwrap_or_default().into(),
                                folder:row["folder"].as_str().unwrap_or_default().into(),
                                excerpt:search::excerpt(row["preview"].as_str().unwrap_or_default(),
                                    row["anchor"].as_str().filter(|a|!a.is_empty()).unwrap_or(text),row["kind"]==2).into(),
                                needle:row["anchor"].as_str().unwrap_or_default().into(),
                                ..Default::default()
                            });
                        }
                        ui.set_matches(Rc::new(VecModel::from(hits.clone())).into());
                        ui.set_finding(false);
                        ui.set_search_failed(v["failed"]==true);
                        ui.set_find_next(if v["failed"]==true {before as i32}else{v["next"].as_i64().unwrap_or_default() as i32});
                        ui.set_can_broaden(v["canBroaden"]==true);
                        if hits.is_empty() && ui.get_can_broaden() {ui.invoke_broaden();}
                    }
                    Some("progress")=>progress::receive(&ui,&v),
                    Some("executors")=>compute::refresh(&ui,&v),
                    Some("index") => {
                        ui.set_can_origins(v["capabilities"]["history_graph"]==1);
                        changes::update(&ui,&v);
                        routes::update(&ui,&v);
                        ui.set_can_budget(v["capabilities"]["budget"]==1);
                        let origin=ui.get_origin_page();
                        if origin.opened && (v["active"]!=origin.room||!ui.get_can_origins()){
                            ui.set_origin_page(Default::default());
                        }else if origin.opened && origin.ticket.is_empty() && v["history_changes"]!=origin.invalidations{
                            origins::expired(&ui,"可用来源已变化，请重新查看。");
                        }
                        compute::refresh(&ui,&v);
                        ui.set_can_result_pages(v["capabilities"]["result_pages"]==1);
                        inbox.index(&ui,&v);
                        ui.set_unread_elsewhere(v["rooms"].as_array().is_some_and(|rows|rows.iter().any(|r|
                            r["id"]!=v["active"] && r["new"]==true && r["folder"]=="inbox" && r["running"]!=true
                        )));
                        ui.set_news_id(v["news"]["id"].as_i64().unwrap_or_default() as i32);
                        ui.set_news_title(v["news"]["title"].as_str().unwrap_or_default().into());
                        let active = v["active"].as_i64().unwrap_or_default() as i32;
                        ui.set_active(active);
                        let mut groups = std::collections::HashMap::<i32, Vec<Room>>::new();
                        let mut assistant = Vec::new();
                        let awaiting=follow::pending();
                        let selected=ui.get_work_sheet().item;
                        let mut panel=FindingWork::default();
                        let mut current_work=FindingWork::default();
                        ui.set_configured(v["can_follow"]==true);
                        ui.set_recall_setting(json_i32(&v["recall_scope"]["revision"]));
                        ui.set_recall_elsewhere(v["recall_scope"]["enabled"]==true);
                        ui.set_subscribed(v["follows"].as_array().is_some_and(|items|!items.is_empty()));
                        let (mut paused,mut delayed)=(false,false);
                        let mut scope = |id:i32,title:&str| {
                            let mut row=Room {
                                id, title:title.into(),
                                followed:v["follows"].as_array().is_some_and(|items|items.iter().any(|x|x==id)),
                                ..Default::default()
                            };
                            if row.followed && v["can_follow"]==true {
                                if let Some(delay)=v["background_retries"].as_array().and_then(|items|items.iter().find(|x|x["project"]==id)){
                                    row.retry_ticket=delay["ticket"].as_str().unwrap_or_default().into();
                                    paused |= delay["paused"]==true;
                                    delayed |= delay["paused"]!=true;
                                    row.excerpt=if delay["paused"]==true {
                                        "重复阅读，已暂停".into()
                                    } else if row.retry_ticket.is_empty() {
                                        "已安排重试".into()
                                    } else {
                                        format!("检查失败 {} 次",delay["attempts"].as_u64().unwrap_or(1)).into()
                                    };
                                }else if v["background_errors"].as_array().is_some_and(|items|items.iter().any(|x|x==id)){
                                    delayed=true;
                                    row.excerpt="检查失败，将自动重试".into();
                                }
                            }
                            row
                        };
                        let mut scopes=vec![scope(0,"独立对话")];
                        let mut rooms = Vec::new();
                        for r in v["rooms"].as_array().into_iter().flatten() {
                            let room = Room {
                                work:follow::from_row(r,&awaiting),
                                unread:r["result_unread"].as_i64().map(|v|v as i32).unwrap_or_else(||r["results"].as_array().into_iter().flatten().filter(|x|x["unread"]==true).count() as i32),
                                result_count:r["result_count"].as_i64().map(|v|v as i32).unwrap_or_else(||r["results"].as_array().map_or(0,|a|a.len() as i32)),
                                latest_result:r["result_latest"].as_i64().or_else(||r["results"][0]["seq"].as_i64()).map(|n|n.to_string()).unwrap_or_default().into(),
                                older_results:r["result_next"].as_i64().map(|n|n.to_string()).unwrap_or_default().into(),
                                earlier_page:r["result_before"].as_i64().is_some_and(|n|n>0),
                                results:Rc::new(VecModel::from(r["results"].as_array().into_iter().flatten().map(|x|Note{
                                    location:x["seq"].to_string().into(),
                                    text:format!("{}{}  {}",if x["unread"]==true{"●  "}else{""},x["date"].as_str().unwrap_or_default(),x["excerpt"].as_str().unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ")).into(),
                                }).collect::<Vec<_>>())).into(),
                                project: r["project"].as_i64().or(v["project"].as_i64()).unwrap_or_default() as i32,
                                continued: r["continued"] == true,
                                needle:Default::default(),
                                retry_ticket:Default::default(),
                                rank: r["initial"].as_i64().unwrap_or_default() as i32,
                                followed:r["discovery_project"].is_i64() && v["follows"].as_array()
                                    .is_some_and(|items|items.contains(&r["discovery_project"])),
                                feedback:r["feedback"].as_str().unwrap_or_default().into(),
                                feedback_revision:r["feedback_revision"].as_i64().unwrap_or_default() as i32,
                                date:r["date"].as_str().unwrap_or_default().into(),
                                origin:r["origin"].as_str().unwrap_or_default().into(),
                                excerpt: r["excerpt"].as_str().unwrap_or_default().lines()
                                    .filter(|line|!line.trim().starts_with("https://") && !line.contains("](pa:") && !line.trim().is_empty())
                                    .collect::<Vec<_>>().join("\n").into(),
                                kind: if r["assistant"] == true { 1 } else { 0 },
                                mark: if r["running"] == true {
                                    "进行中"
                                } else if r["new"] == true {
                                    "未读"
                                } else {
                                    ""
                                }
                                .into(),
                                id: r["id"].as_i64().unwrap_or_default() as i32,
                                title: r["title"]
                                    .as_str()
                                    .unwrap_or_default()
                                    .split_whitespace()
                                    .collect::<Vec<_>>()
                                    .join(" ")
                                    .into(),
                                folder: r["folder"].as_str().unwrap_or_default().into(),
                                ..Default::default()
                            };
                            if room.id == active {
                                current_work=room.work.clone();
                                ui.set_version(r["seq"].to_string().into());
                                ui.set_private_manuscript(json_text(&r["private_manuscript"]).into());
                                ui.set_private_title(json_text(&r["private_title"]).into());
                                ui.set_title_text(room.title.clone())
                            }
                            if selected>0 && selected==room.work.item && ui.get_work_sheet().room==room.id {panel=room.work.clone();}
                            if room.kind == 1 {
                                // The feed keeps the original. A reply also makes the thread
                                // a regular conversation, with only one entry in search/history.
                                if room.folder == "inbox" && r["retired"] != true {
                                    let mut item=room.clone();
                                    item.title=item.title.trim_start_matches("助手 · ").into();
                                    if r["opened"]==true && item.unread==0{item.mark="".into();}
                                    assistant.push(item);
                                }
                                if r["continued"] == true {
                                    let mut thread = room;
                                    thread.kind = 0;
                                    groups.entry(thread.project).or_default().push(thread);
                                } else {
                                    rooms.push(room);
                                }
                            } else {
                                groups.entry(room.project).or_default().push(room);
                            }
                        }
                        if active == 0 {
                            ui.set_title_text("新对话".into())
                        }
                        assistant.sort_by_key(|item|std::cmp::Reverse(item.rank));
                        ui.set_current_work(current_work);
                        if selected>0 {
                            if ui.get_assigning() && ui.get_work_sheet().revision!=panel.revision {
                                ui.set_work_notice("另一台设备已更改安排，请按最新状态重新选择。".into());
                                ui.set_assigning(false);
                            }
                            if !panel.can_assign || panel.item==0 {ui.set_assigning(false);}
                            ui.set_work_sheet(panel);
                        }
                        ui.set_watched_items(Rc::new(VecModel::from(assistant.iter().filter(|i|i.work.watching).cloned().collect::<Vec<_>>())).into());
                        ui.set_inbox(Rc::new(VecModel::from(assistant)).into());
                        for project in v["projects"].as_array().into_iter().flatten() {
                            let id = project["id"].as_i64().unwrap_or_default() as i32;
                            let folder=project["folder"].as_str().unwrap_or("inbox");
                            if folder=="inbox" {scopes.push(scope(id,project["title"].as_str().unwrap_or_default()));}
                            let mut children = groups.remove(&id).unwrap_or_default();
                            for row in &mut children {
                                if row.folder!="inbox" {row.origin=project["title"].as_str().unwrap_or_default().into();}
                            }
                            rooms.push(Room {
                                kind: 3, project: id, id: -id,followed:scopes.last().is_some_and(|s|s.id==id && s.followed),
                                stamp:project["revision"].as_i64().unwrap_or_default() as i32,
                                folder:folder.into(),
                                chat_count:project["chats"].as_i64().unwrap_or_default() as i32,
                                file_count:project["materials"].as_i64().unwrap_or_default() as i32,
                                title: project["title"].as_str().unwrap_or_default().into(),
                                mark: if children.iter().any(|r|r.folder=="inbox" && !r.mark.is_empty()) {"●"} else {""}.into(),
                                ..Default::default()
                            });
                            if folder=="inbox" {rooms.extend(children);}
                        }
                        ui.set_retry_hint(match (paused,delayed) {
                            (true,true) => "失败的检查会自动重试。暂停的检查会等到有新内容，你也可以立即重试。",
                            (true,false) => "助手反复读到了相同内容。有新内容时会继续，你也可以立即重试。",
                            (false,true) => "检查失败后，助手会在空闲时自动重试。",
                            _ => "",
                        }.into());
                        ui.set_scopes(Rc::new(VecModel::from(scopes)).into());
                        if ui.get_can_budget(){allowance::update(&ui,&v["budget"]);}
                        rooms.push(Room { kind: 4, ..Default::default() });
                        rooms.extend(groups.remove(&0).unwrap_or_default());
                        let mut ranks = std::collections::HashMap::new();
                        for room in &mut rooms {
                            if (room.kind == 3 || room.kind == 0) && room.folder=="inbox" {
                                let key = if room.kind == 3 { -1 } else { room.project };
                                let rank = ranks.entry(key).or_insert(0);
                                room.rank = *rank;
                                *rank += 1;
                            }
                        }
                        ui.set_active_project(rooms.iter().find(|r|r.kind==3 && v["project"]==r.project).cloned().unwrap_or_default());
                        ui.set_archive_count(rooms.iter().filter(|r|r.folder=="archive").count() as i32);
                        ui.set_trash_count(rooms.iter().filter(|r|r.folder=="trash").count() as i32);
                        ui.set_rooms(Rc::new(VecModel::from(rooms)).into());
                    }
                    Some("history") => {
                        active_status=v["turns"].as_array().and_then(|rows|rows.last())
                            .filter(|r|r["computing"]==true && r["seq"]==v["generation"])
                            .map(compute::progress).unwrap_or_else(||if v["stage"].is_object(){progress::status(&v["stage"])}else{"正在回复…".into()});
                        ui.set_has_progress(v["stage"].is_object());
                        inbox.loaded(&v);
                        if v["result_detail"].is_object() && v["activation"].is_object() {
                            inbox.show_result(&ui,&v["result_detail"]);
                        }
                        if v["activation"].is_object() && !v["result_detail"].is_object() && v["jump"][1]==3 {
                            playback::stop(&ui);
                            ui.invoke_show_alert_page();
                        }
                        if v["reattach"]==true && ui.get_prefs_open(){ui.invoke_device_action("watch".into(),"".into(),"".into());}
                        let active = v["active"].as_i64().unwrap_or_default() as i32;
                        let current = key(ui.get_active(), ui.get_project());
                        let destination =
                            key(active, v["project"].as_i64().unwrap_or_default() as i32);
                        let y = restore.map_or_else(|| ui.invoke_reading(), |p| p.0);
                        let switched = current != destination;
                        let entering = switched || initial;
                        if entering {
                            ui.set_receipt_note("".into());
                            ui.set_unconfirmed(false);
                        }
                        if entering {margin::reset(&ui);}
                        documents::history(&ui,&v,entering);
                        let continuing = receipts::continue_editing(&ui, first_receipt.take(), &v);
                        initial = false;
                        ui.set_active(active);
                        ui.set_linked_experiment(json_i32(&v["lab_link"]["experiment"]));
                        ui.set_lab_has_room(v["lab_link"]["room"].as_i64().is_some_and(|id|id>0));
                        ui.set_project(v["project"].as_i64().unwrap_or_default() as i32);
                        // A second snapshot of the same page must not reset the
                        // editor, its selection, or an edit which failed to persist.
                        if !continuing && (entering || (!direct_mode() && v["reattach"] == true)) {
                            ui.set_draft_unsaved(false);
                            let local = direct_mode().then(|| read_draft(&offline_file(&ui)).ok()).flatten();
                            if active==0 {ui.set_only_here(local.as_ref().is_some_and(|v|v.2));}
                            ui.set_compute_target(local.as_ref().map_or("", |(_,id,_)|id.as_str()).into());
                            compute::describe(&ui);
                            ui.set_draft(local.as_ref().map(|(text,_,_)|text.as_str()).or_else(|| v["draft"].as_str()).unwrap_or_default().into());
                            let text=ui.get_draft();
                            let at=if local.is_some() && !text.is_empty() {
                                caret::restore(&offline_file(&ui),&text)
                            } else { text.len() as i32 };
                            let focus=local.is_some() && !ui.get_ready() && v["jump"].is_null()
                                && !v["activation"].is_object();
                            ui.invoke_resume_draft(at,focus);
                        }
                        ui.set_queue_stamp(v["queue_stamp"].as_str().unwrap_or_default().into());
                        ui.set_queue_paused(v["queue_paused"]==true);
                        ui.set_queued(v["queued"].as_i64().unwrap_or_default() as i32);
                        ui.set_generation(v["generation"].as_i64().unwrap_or_default() as i32);
                        let folder=v["folder"].as_str().unwrap_or(if v["writable"]==true {"inbox"} else {"archive"});
                        ui.invoke_display_folder(folder.into(),entering || v["reattach"]==true);
                        if switched || folder=="trash" {ui.set_viewing_task(0);ui.set_origin_page(Default::default());} else {progress::refresh(&ui);}
                        ui.set_writable(v["writable"] == true);
                        margin::update(&ui,&v["margins"],0);
                        ui.set_more(v["more"] == true);
                        ui.set_newer(v["newer"]==true);
                        ui.set_busy(false);
                        ui.set_stoppable(false);
                        answer.clear();
                        live = None;
                        complete = false;
                        dirty = false;
                        ui.set_long_answer(false);
                        ui.set_follow(false);
                        let mut history = Vec::new();
                        let mut answer_end=slint::SharedString::default();
                        for row in v["turns"].as_array().into_iter().flatten() {
                            let seq = row["seq"].as_i64().unwrap_or_default();
                            let anchor = slint::SharedString::from(format!("{seq}/prompt"));
                            ui.set_last_prompt(anchor.clone());
                            if let Some(prompt) = row["prompt"].as_str().filter(|p| !p.is_empty()) {
                                let mut question=user_turn(prompt, anchor);
                                if folder!="trash" && row["state"]=="complete" && row["trace"].is_string() && !row["progress"].is_object() {
                                    question.short_task=seq as i32;
                                }
                                history.push(question);
                            }
                            if folder!="trash" {documents::entries(&mut history,row,seq);}
                            let mut body = row["reply"].as_str().unwrap_or_default().to_owned();
                            if let Some(q)=row["method_question"].as_str().filter(|_|folder!="trash") {
                                if !body.is_empty(){body.push_str("\n\n");}
                                body.push_str(q);
                            }
                            if row["state"] == "running" {
                                ui.set_busy(true);
                                ui.set_stoppable(v["stopping"] != true);
                                answer = body;
                                live = Some((seq, history.len()));
                                history.push(response(message(false, "")));
                                dirty = true;
                                continue;
                            }
                            if row["state"] != "complete" && (folder=="trash" || !row["progress"].is_object()) {
                                body.push_str(if row["state"] == "interrupted" {
                                    "（已中断）"
                                } else {
                                    "（未完成）"
                                })
                            }
                            if folder!="trash" && row["progress"].is_object() {
                                let mut activity=message(false,&progress::record(&row["progress"]));
                                activity.kind="progress".into();
                                activity.asset=seq as i32;
                                if let Some(prompt)=progress::editable(row) {
                                    activity.location=prompt.into();
                                }
                                activity.anchor=format!("{seq}/progress").into();
                                history.push(response(activity));
                            }
                            if folder!="trash" && !row["progress"].is_object() && row["state"]=="complete"
                                && (row["prompt"]==""||!row["trace"].is_string()) && v["history_graph"]==1 {
                                let mut entry=message(false,"这次依据");
                                entry.kind="origin".into();
                                entry.asset=seq as i32;
                                entry.anchor=format!("{seq}/origin").into();
                                history.push(response(entry));
                            }
                            if row["memory_conflict"]==true {
                                history.push(response(message(false,"记忆已有更新，这次没有覆盖。如需再改，请说明现在以哪条为准。")));
                            }
                            if row["recalled"]==true || row["memory"].is_string() {
                                let label=match (row["memory"].as_str(),row["recalled"]==true) {
                                    (Some("saved"),false) if row["memory_corrected"]==true=>"已更正记忆 · 查看原话",
                                    (Some("saved"),false)=>"已记住 · 查看原话",
                                    (Some("read"),false)=>"参考了个人记忆",
                                    (Some(_),true)=>"查看记忆和相关对话",
                                    _=>"查看相关对话",
                                };
                                let mut trace=message(false,label);
                                trace.kind="trace".into();
                                trace.asset=seq as i32;
                                trace.anchor=format!("{seq}/trace").into();
                                history.push(response(trace));
                            }
                            if let Some(n)=row["calculations"].as_i64() {
                                let mut record=message(false,&compute::record(row,n));
                                record.asset=seq as i32;
                                record.kind="calculation".into();
                                record.anchor=format!("{seq}/compute").into();
                                history.push(response(record));
                            }
                            let blocks = parse(&body);
                            ui.set_long_answer(blocks.len() > 10 || body.chars().count() > 650);
                            for (index, mut block) in blocks.into_iter().enumerate() {
                                if block.asset > 0 {
                                    block.location =
                                        format!("@{seq}:{}|{}", block.location, block.body).into();
                                }
                                block.anchor = format!("{seq}/{index}").into();
                                history.push(response(block))
                            }
                            if folder!="trash" {
                                for link in row["method_links"].as_array().into_iter().flatten() {
                                    if let (Some(room),Some(target),Some(label))=(link["room"].as_i64(),link["seq"].as_i64(),link["label"].as_str()){
                                        let mut notice=message(false,label);
                                        notice.kind="recheck".into();
                                        notice.asset=room as i32;
                                        notice.location=format!("{target}:2").into();
                                        notice.anchor=format!("{seq}/recheck/{target}").into();
                                        history.push(response(notice));
                                    }
                                }
                            }
                            for file in row["exports"].as_array().into_iter().flatten() {
                                if let (Some(asset),Some(name))=(file["asset"].as_i64(),file["name"].as_str()) {
                                    let mut item=message(false,name);
                                    item.asset=asset as i32;
                                    item.kind="export".into();
                                    item.anchor=format!("{seq}/file/{asset}").into();
                                    history.push(response(item));
                                }
                            }
                            if row["seq"]==v["answer_seq"] && let Some(last)=history.last(){
                                answer_end=last.first.anchor.clone();
                            }
                        }
                        if v["answer_at_edge"]!=true && history.last().is_some_and(|last|last.first.anchor==answer_end){answer_end=Default::default();}
                        ui.set_answer_anchor(answer_end);
                        ui.global::<Pick>().invoke_clear_range();
                        if v["newer"]==true && v["generation"].is_i64(){
                            ui.set_busy(true);
                            ui.set_stoppable(v["stopping"]!=true);
                        }
                        let next_match=v["jump"].as_array().and_then(|a|{
                            hit_anchor(&history, a.first()?.as_i64()?,a.get(1)?.as_i64()?,&pending_search.borrow())
                        });
                        if switched || next_match.is_some(){
                            ui.set_revealed("".into());ui.set_highlight("".into());
                        }
                        rows.set_vec(history);
                        let saved = positions.borrow_mut().remove(&destination);
                        let target = if v["jump"][1]==3 {
                            ui.set_highlight("".into());
                            ui.set_revealed("".into());
                            seek=None;
                            (-1.,0.)
                        }else if let Some((anchor,fraction))=next_match {
                            pending_search.borrow_mut().clear();
                            ui.set_highlight(anchor.clone());
                            ui.set_highlight_ratio(fraction);
                            ui.set_revealed(anchor.clone());
                            seek=Some((anchor,fraction));
                            (0.,0.)
                        }else if switched || v["reattach"] == true {
                            let offset = v["bookmark"].as_f64().unwrap_or(-1.) as f32;
                            seek = v["anchor"]
                                .as_str()
                                .filter(|t| !t.is_empty() && offset >= 0.)
                                .map(|tag| {
                                    (tag.into(), v["ratio"].as_f64().unwrap_or_default() as f32)
                                });
                            (offset, 0.)
                        } else {
                            saved.unwrap_or((y, 0.))
                        };
                        restore = Some(target);
                        if v["refresh"] == true && ui.get_ready() && ui.get_connected() {
                            ui.set_status(if ui.get_busy() { active_status.as_str() } else { "" }.into());
                        }
                    }
                    Some("ready") => {
                        if v["online"].is_boolean(){
                            ui.global::<HostSetup>().set_needs_login(v["online"]==false && v["modelClosed"]!=true && v["isolationFailed"]!=true);
                        }
                        ui.set_pair_issue(false);
                        ui.set_disabled_device(false);
                        ui.set_reconnecting(false);
                        ui.global::<HostSetup>().set_startup_error(false);
                        if !ui.get_connected() {
                            ui.set_connected(true);
                            progress::refresh(&ui);
                            let n=ui.global::<Notebook>();
                            if n.get_tab()>0 && !n.get_waiting() {n.invoke_action("refresh".into(),0);}
                        }
                        ui.set_ready(true);
                        if direct_mode() { receipts::refresh(&ui); }
                        if direct_mode() && v["initial"] == true && !cfg!(feature = "surface-lab") {
                            Native::connected(v["push"] == true);
                        }
                        ui.set_status(
                            if std::mem::take(&mut upload_interrupted) {
                                "上传连接中断。若资料未出现，请在原位置重选同一文件续传。"
                            } else if v["isolationFailed"]==true {
                                "无法隔离工具。请更新主服务的 Codex CLI 并重启主服务，仍可查看历史。"
                            } else if v["modelClosed"]==true {
                                "请检查主服务上的 Codex 并重启主服务。仍可查看历史。"
                            } else if v["online"] == false && !ui.global::<HostSetup>().get_local() {
                                "请在主服务检查 ChatGPT 登录。仍可查看历史。"
                            } else if ui.get_busy() {
                                active_status.as_str()
                            } else {
                                ""
                            }
                            .into(),
                        );
                    }
                    Some("stop_failed") => {
                        ui.set_stoppable(true);
                        ui.set_status("未能停止，请重试".into());
                    }
                    Some("final") => {
                        answer = text.to_owned();
                        complete = true;
                        dirty = true;
                    }
                    Some("work") if ui.get_busy() && v["room"]==ui.get_active() && v["seq"]==ui.get_generation() && ui.get_stoppable() =>{
                        active_status=progress::status(&v);
                        if ui.get_viewing_task()==ui.get_generation() && ui.get_task_cursor()==0 {progress::refresh(&ui);}
                        ui.set_status(active_status.as_str().into());
                    }
                    Some("delta") => {
                        if ui.get_stoppable() {ui.set_status("正在回复…".into());}
                        answer.push_str(text);
                        dirty = true;
                    }
                    Some("error") => {
                        error = true;
                        failed(&ui, text)
                    }
                    Some("closed") if !error => failed(&ui, "服务已断开，请重新打开。"),
                    _ => {}
                }
            }
            if dirty
                && last_draw.elapsed() >= Duration::from_millis(180)
                && let Some((seq, start)) = live
            {
                let blocks = if complete {
                    parse(&answer)
                } else {
                    streaming::preview(&answer)
                };
                let end = start + blocks.len();
                for (i, mut block) in blocks.into_iter().enumerate() {
                    block.anchor = format!("{seq}/{i}").into();
                    if block.asset > 0 {
                        block.location = format!("@{seq}:{}|{}", block.location, block.body).into();
                    }
                    let slot = start + i;
                    if let Some(old) = rows.row_data(slot) {
                        let old = old.first;
                        if old.body != block.body
                            || old.marked != block.marked || old.location != block.location || old.label != block.label
                            || block.equations.row_count() != 0
                            || old.kind != block.kind
                            || old.level != block.level
                            || old.asset != block.asset
                            || old.location != block.location
                            || block.cells.row_count() != 0
                        {
                            rows.set_row_data(slot, response(block));
                        }
                    } else {
                        rows.push(response(block));
                    }
                }
                while rows.row_count() > end {
                    rows.remove(rows.row_count() - 1);
                }
                dirty = false;
                last_draw = std::time::Instant::now();
            }
            inbox.tick(&ui,restore.is_none() && !dirty);
            if Native::DELIVERY == Delivery::System {
                // Offline the pending tap gets a non-blocking hint above the editor.
                ui.set_opening_reply(attention::pending().is_some());
            }
        },
    );
    timer
}

#[cfg(test)]
mod transcript_tests {
    use super::*;
    #[test]
    fn user_blocks_fold_together_without_promoting_links() {
        let turn = user_turn(
            "用 $P$ 表示光焦度。\n\n$$\nP=1/f\n$$\n\n~~~python\nprint(1)\n~~~\n\n最后一段",
            "9/prompt".into(),
        );
        assert!(turn.force);
        assert_eq!(turn.first.anchor, "9/prompt");
        assert!(turn.rest.iter().any(|m| m.kind == "code"));
        assert!(turn.rest.iter().any(|m| m.kind == "math"));
        assert_eq!(turn.rest.iter().last().unwrap().body, "最后一段");
        let text = "保留 [页码](pa:1:7)";
        let link = user_turn(text, "10/prompt".into());
        assert_eq!(link.first.body, text);
        assert_eq!(link.first.asset, 0);
    }
    #[test]
    fn response_headers_never_change_speaker() {
        let rows = parse("# 你\n\n**结论** $P$ [教材](pa:2:3)");
        assert!(rows.iter().all(|m| !m.mine));
        assert!(rows.iter().any(|m| m.asset == 2 && m.location == "3"));
    }
}
