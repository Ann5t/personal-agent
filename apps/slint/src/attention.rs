//! Foreground receipts and private, content-free OS delivery.
use super::{Chat, direct_mode, write};
use serde_json::{Value, json};
use slint::ComponentHandle;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

static FRONT: AtomicBool = AtomicBool::new(false);
static ENABLED: AtomicBool = AtomicBool::new(false);
static OPEN: Mutex<Option<Value>> = Mutex::new(None);

#[cfg(any(pa_mobile, test))]
pub(crate) fn tap(room: i64, seq: i64) {
    *OPEN.lock().unwrap() = Some(json!({"id":room,"sequence":seq}));
}

#[cfg(any(target_env = "ohos", test))]
pub(crate) fn push_tapped(ticket: &str) -> bool {
    if ticket.len() != 32 || !ticket.bytes().all(|c| c.is_ascii_hexdigit()) {
        return false;
    }
    *OPEN.lock().unwrap() = Some(json!({"ticket":ticket}));
    true
}

pub fn clear_pending() {
    *OPEN.lock().unwrap() = None;
}

pub fn pending() -> Option<Value> {
    OPEN.lock().unwrap().clone()
}

pub fn front() -> bool {
    FRONT.load(Ordering::Relaxed)
}
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}
pub fn focus(front: bool) {
    if FRONT.swap(front, Ordering::Relaxed) != front && direct_mode() {
        if front {
            crate::resume_connection();
            Native::resume();
        }
        crate::diagnostics::record(
            if front { "foreground" } else { "background" },
            None,
            None,
            None,
            None,
        );
        let _ = write(json!({"op":"presence","foreground":front,"background":enabled()}));
    }
}
pub(crate) fn allow(yes: bool) {
    if ENABLED.swap(yes, Ordering::Relaxed) != yes && direct_mode() {
        let _ = write(json!({"op":"presence","foreground":front(),"background":yes}));
    }
}
use crate::platform::{Delivery, Native, Services};
pub fn install(ui: &Chat) {
    if Native::DELIVERY == Delivery::Taskbar {
        let active = direct_mode()
            && super::HOME.get().is_some()
            && !super::cached("notifications").is_some_and(|o| o["enabled"] == false);
        allow(active);
        let weak = ui.as_weak();
        ui.on_toggle_alerts(move || {
            if let Some(ui) = weak.upgrade()
                && direct_mode()
                && super::HOME.get().is_some()
            {
                let next = !enabled();
                if super::persist("notifications", &json!({"enabled":next})).is_ok() {
                    allow(next);
                    ui.set_alerts_enabled(next);
                } else {
                    ui.set_peer_feedback("无法保存通知设置".into());
                }
            }
        });
    }
    Native::configure_notifications(ui);
    ui.set_alerts_enabled(enabled());
}

#[derive(Default)]
pub struct Inbox {
    // A tail may have been loaded to cache while the user was on another page.
    tail: Option<(i32, i64)>,
    tail_tag: Option<String>,
    visible_since: Option<Instant>,
    sent: Option<Instant>,
    result_unread: bool,
    offered: Option<(i32, i64)>,
    hide: Option<Instant>,
    last_hint: i64,
    // Keep a tapped OS route until history is actually returned. A send
    // can succeed locally just as the sleeping transport is being closed.
    activating: Option<Value>,
}

impl Inbox {
    pub fn show_result(&mut self, ui: &Chat, v: &Value) {
        if let (Some(room), Some(seq), Some(text)) =
            (v["room"].as_i64(), v["seq"].as_i64(), v["text"].as_str())
        {
            self.clear(ui);
            self.visible_since = None;
            self.sent = None;
            self.result_unread = v["unread"] == true;
            ui.set_result_title(v["title"].as_str().unwrap_or("跟进结果").into());
            ui.set_result_body(text.into());
            ui.set_result_id(seq.to_string().into());
            ui.set_result_room(room as i32);
        }
    }
    pub fn disconnected(&mut self) {
        self.activating = None;
    }
    pub fn loaded(&mut self, v: &Value) {
        if v["activation"].is_object() {
            let mut pending = OPEN.lock().unwrap();
            if pending.as_ref() == Some(&v["activation"]) {
                *pending = None;
            }
            if self.activating.as_ref() == Some(&v["activation"]) {
                self.activating = None;
            }
        }
        self.visible_since = None;
        self.sent = None;
        self.tail_tag = v["turns"]
            .as_array()
            .and_then(|t| t.last())
            .and_then(|last| last["trace"].as_str())
            .filter(|tag| crate::diagnostics::valid_tag(tag))
            .map(str::to_string);
        self.tail = if v["newer"] == true || v["generation"].is_number() || v["folder"] != "inbox" {
            None
        } else {
            v["turns"]
                .as_array()
                .and_then(|t| t.last())
                .and_then(|last| Some((v["active"].as_i64()? as i32, last["seq"].as_i64()?)))
        };
    }
    pub fn index(&mut self, ui: &Chat, v: &Value) {
        let result = |room: i32, seq: i64, unread_only: bool| {
            v["rooms"].as_array().is_some_and(|items| {
                items.iter().any(|r| {
                    r["id"] == room
                        && r["results"].as_array().is_some_and(|rows| {
                            rows.iter()
                                .any(|x| x["seq"] == seq && (!unread_only || x["unread"] == true))
                        })
                })
            })
        };
        if ui.get_result_room() > 0
            && let Ok(seq) = ui.get_result_id().parse::<i64>()
        {
            if !result(ui.get_result_room(), seq, false) {
                ui.set_result_room(0);
                ui.set_result_body("".into());
            } else if !result(ui.get_result_room(), seq, true) {
                self.result_unread = false;
            }
        }
        let current = |room: i32, seq: i64| {
            result(room, seq, true)
                || v["rooms"].as_array().is_some_and(|items| {
                    items.iter().any(|r| {
                        r["id"] == room
                            && r["seq"] == seq
                            && r["folder"] == "inbox"
                            && r.get("answer_unread").unwrap_or(&r["new"]) == true
                    })
                })
        };
        if self.offered.is_some_and(|(r, s)| !current(r, s)) {
            self.clear(ui);
        }
        if Native::DELIVERY == Delivery::Taskbar
            && !front()
            && enabled()
            && let Some(seq) = v["passive"]["sequence"].as_i64()
            && seq != self.last_hint
            && let Some(room) = v["passive"]["target"].as_i64()
            && current(room as i32, seq)
        {
            self.last_hint = seq;
            self.offer(ui, &v["passive"]);
        }
        if self.tail.is_some_and(|(r, s)| !current(r, s)) {
            self.tail = None;
            self.visible_since = None;
        }
    }
    pub fn clear(&mut self, ui: &Chat) {
        self.offered = None;
        self.hide = None;
        ui.set_alert_room(0);
        Native::taskbar(ui, false);
    }
    pub fn offer(&mut self, ui: &Chat, v: &Value) {
        let Some(room) = v["target"].as_i64().filter(|n| *n > 0) else {
            return;
        };
        let Some(seq) = v["sequence"].as_i64().filter(|n| *n > 0) else {
            return;
        };
        if !front() && !enabled() {
            return;
        }
        let title = match v["kind"].as_str() {
            Some("discovery") => "助手有新消息",
            Some("result") => "跟进有新结果",
            Some("failed") => "回复未完成",
            _ => "回复已完成",
        };
        self.offered = Some((room as i32, seq));
        self.hide = None;
        ui.set_alert_room(room as i32);
        ui.set_alert_label(title.into());
        ui.set_alert_seq(seq.to_string().into());
        if !front() {
            Native::taskbar(ui, true);
        }
        if !front() && Native::DELIVERY == Delivery::System {
            Native::background_message(v);
            return;
        }
        if v["passive"] != true {
            let _ = write(json!({"op":"received","id":seq}));
        }
    }
    pub fn tick(&mut self, ui: &Chat, stable: bool) {
        if ui.get_disabled_device() {
            self.tail = None;
            self.activating = None;
            *OPEN.lock().unwrap() = None;
            return;
        }
        if ui.get_alerts_enabled() != enabled() {
            ui.set_alerts_enabled(enabled());
        }
        if !front() || !ui.get_ready() || !ui.get_connected() || ui.get_pairing() {
            self.visible_since = None;
            return;
        }
        if Native::DELIVERY == Delivery::System && crate::stale_link() {
            self.visible_since = None;
            return;
        }
        if let Some(route) = pending() {
            if self.activating.as_ref() != Some(&route) {
                let mut request = route.clone();
                request["op"] = json!("activate");
                if write(request) {
                    self.activating = Some(route);
                }
            }
            self.visible_since = None;
            return;
        }
        if self.offered.is_some() {
            if ui.get_alert_room() == 0 || self.hide.is_some_and(|when| Instant::now() > when) {
                self.clear(ui);
            } else if self.hide.is_none() && ui.invoke_can_alert() {
                self.hide = Some(Instant::now() + Duration::from_secs(8));
                Native::taskbar(ui, false);
            }
        }
        if ui.get_result_room() > 0 {
            if self.result_unread && stable && ui.invoke_result_visible() {
                if self
                    .visible_since
                    .get_or_insert_with(Instant::now)
                    .elapsed()
                    >= Duration::from_millis(420)
                    && self
                        .sent
                        .is_none_or(|s| s.elapsed() >= Duration::from_secs(4))
                    && let Ok(seq) = ui.get_result_id().parse::<i64>()
                    && write(json!({"op":"presence","foreground":true,"background":enabled()}))
                    && write(json!({"op":"observed","id":ui.get_result_room(),"sequence":seq}))
                {
                    self.sent = Some(Instant::now());
                }
            } else {
                self.visible_since = None;
            }
            return;
        }
        if let Some((room, seq)) = self.tail
            && room == ui.get_active()
            && stable
            && ui.invoke_tail_visible()
        {
            if self
                .visible_since
                .get_or_insert_with(Instant::now)
                .elapsed()
                >= Duration::from_millis(420)
                && self
                    .sent
                    .is_none_or(|when| when.elapsed() >= Duration::from_secs(4))
                && write(json!({"op":"presence","foreground":true,"background":enabled()}))
                && write(json!({"op":"observed","id":room,"sequence":seq}))
            {
                // Sending on a socket doesn't mean the server committed the
                // receipt. The next authoritative index retires our retry.
                crate::diagnostics::tagged(
                    "result_visible",
                    self.tail_tag.as_deref(),
                    Some(seq),
                    None,
                    None,
                );
                self.sent = Some(Instant::now());
            }
        } else {
            self.visible_since = None;
        }
    }
}

#[cfg(test)]
mod route_tests {
    use super::*;

    #[test]
    fn tapping_during_disconnect_retries_only_until_loaded_and_newer_taps_win() {
        let mut inbox = Inbox::default();
        tap(1, 8);
        inbox.activating = pending();
        inbox.disconnected();
        assert_eq!(pending(), Some(json!({"id":1,"sequence":8})));
        inbox.activating = pending();
        tap(2, 12);
        inbox.loaded(&json!({"reattach":true}));
        inbox.loaded(&json!({"activation":{"id":1,"sequence":8}}));
        inbox.disconnected();
        assert_eq!(pending(), Some(json!({"id":2,"sequence":12})));
        inbox.activating = pending();
        inbox.loaded(&json!({"active":2,"turns":[{"seq":12}],"jump":[0,3]}));
        assert!(pending().is_some());
        inbox.loaded(&json!({"reattach":true,"activation":{"id":2,"sequence":12}}));
        inbox.disconnected();
        assert!(pending().is_none());
        assert!(!push_tapped("1/88"));
        let ticket = "7".repeat(32);
        assert!(push_tapped(&ticket));
        inbox.loaded(&json!({"activation":{"ticket":"8".repeat(32)}}));
        assert_eq!(pending(), Some(json!({"ticket":ticket})));
        inbox.loaded(&json!({"activation":{"ticket":ticket}}));
        assert!(pending().is_none());
    }
}
