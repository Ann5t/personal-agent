//! Foreground receipts and private, content-free OS delivery.
use super::{Chat, direct_mode, write};
use serde_json::{Value, json};
use slint::ComponentHandle;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

static FRONT: AtomicBool = AtomicBool::new(false);
static ENABLED: AtomicBool = AtomicBool::new(false);
mod target;
static OPEN: Mutex<target::Target> = Mutex::new(target::Target::new());
static FOCUS_EPOCH: AtomicUsize = AtomicUsize::new(0);
#[cfg(target_os = "android")]
pub(crate) static ALERT_DETAIL: Mutex<Option<String>> = Mutex::new(None);
static NOTICE: Mutex<Option<(String, i64, i64)>> = Mutex::new(None);

#[cfg(any(target_os = "android", test))]
pub(crate) fn restore_notice(profile: String, room: i64, seq: i64) {
    *NOTICE.lock().unwrap() =
        (room > 0 && seq > 0 && !profile.is_empty()).then_some((profile, room, seq));
}

pub fn remember_notice(v: &Value) {
    *NOTICE.lock().unwrap() = if v["kind"] == "result" {
        v["target"]
            .as_i64()
            .zip(v["sequence"].as_i64())
            .map(|(r, s)| (crate::profiles::current(), r, s))
    } else {
        None
    };
}

pub fn notice() -> Option<Value> {
    notice_for(&crate::profiles::current())
}

fn notice_for(profile: &str) -> Option<Value> {
    NOTICE
        .lock()
        .unwrap()
        .as_ref()
        .filter(|(owner, _, _)| owner == profile)
        .map(|(_, room, seq)| json!({"room":room,"seq":seq}))
}

#[cfg(any(target_env = "ohos", test))]
pub(crate) fn tap(room: i64, seq: i64) {
    OPEN.lock().unwrap().request = Some(json!({"id":room,"sequence":seq}));
}

#[cfg(target_os = "android")]
pub(crate) fn android_tap(root: &std::path::Path, profile: &str, room: i64, seq: i64) -> bool {
    let mut open = OPEN.lock().unwrap();
    if room == 0 && seq == 0 {
        open.restore(root, profile);
        return true;
    }
    open.open(root, profile, room, seq).is_ok()
}

#[cfg(any(target_env = "ohos", test))]
pub(crate) fn push_tapped(ticket: &str) -> bool {
    if ticket.len() != 32 || !ticket.bytes().all(|c| c.is_ascii_hexdigit()) {
        return false;
    }
    OPEN.lock().unwrap().request = Some(json!({"ticket":ticket}));
    true
}

pub fn clear_pending() {
    *NOTICE.lock().unwrap() = None;
    OPEN.lock()
        .unwrap()
        .clear(crate::HOME.get().map(|p| p.as_path()));
}

pub fn pending() -> Option<Value> {
    let open = OPEN.lock().unwrap();
    open.request.as_ref()?;
    open.current(&crate::profiles::current())
}

// The target was rendered locally or the server confirms it was retired.
fn finish_target(room: i32, seq: i64) {
    OPEN.lock().unwrap().visible(
        crate::HOME.get().map(|p| p.as_path()),
        &crate::profiles::current(),
        room.into(),
        seq,
    );
}

pub fn front() -> bool {
    FRONT.load(Ordering::Relaxed)
}
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}
pub fn focus(front: bool) {
    if FRONT.swap(front, Ordering::Relaxed) != front && direct_mode() {
        FOCUS_EPOCH.fetch_add(1, Ordering::Relaxed);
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
    visible_since: Option<(usize, i32, i64, Instant)>,
    sent: Option<Instant>,
    result_unread: bool,
    // A read receipt is only valid on the connection that delivered the detail.
    reconnecting: bool,
    restoring: Option<(i32, i64)>,
    offered: Option<(i32, i64)>,
    hide: Option<Instant>,
    last_hint: i64,
    // Keep a tapped OS route until history is actually returned. A send
    // can succeed locally just as the sleeping transport is being closed.
    activating: Option<Value>,
}

fn requested(ui: &Chat) -> Option<(i32, i64)> {
    let room = ui.get_requested_result_room();
    if room <= 0 {
        return None;
    }
    Some((room, ui.get_requested_result_id().parse().ok()?))
}
pub fn cancel_request(ui: &Chat) {
    if let Some((room, seq)) = requested(ui) {
        let _ = write(json!({"op":"close_result","id":room,"text":seq.to_string()}));
    }
    ui.set_requested_result_room(0);
}
impl Inbox {
    fn dismiss(&mut self, ui: &Chat, room: i32, seq: i64) {
        if ui.get_result_room() == room && ui.get_result_id().parse::<i64>().ok() == Some(seq) {
            ui.set_result_room(0);
            ui.set_result_body("".into());
            ui.set_result_title("".into());
            self.visible_since = None;
            self.sent = None;
            self.result_unread = false;
            let _ = write(json!({"op":"close_result","id":room,"text":seq.to_string()}));
        }
    }
    pub fn receive_result(&mut self, ui: &Chat, v: &Value) {
        let d = &v["detail"];
        let Some((room, seq)) = v["room"]
            .as_i64()
            .or_else(|| d["room"].as_i64())
            .zip(v["seq"].as_i64().or_else(|| d["seq"].as_i64()))
        else {
            return;
        };
        let room = room as i32;
        let open =
            ui.get_result_room() == room && ui.get_result_id().parse::<i64>().ok() == Some(seq);
        let wanted = requested(ui);
        let matched = wanted == Some((room, seq))
            || (wanted.is_none() && self.restoring == Some((room, seq)) && open);
        if self.restoring == Some((room, seq)) {
            self.restoring = None;
        }
        if !matched {
            if !open {
                let _ = write(json!({"op":"close_result","id":room,"text":seq.to_string()}));
            }
            return;
        }
        ui.set_requested_result_room(0);
        if d["room"] == room && d["seq"] == seq && d["text"].is_string() {
            self.show_result(ui, d);
        } else {
            if !open {
                let _ = write(json!({"op":"close_result","id":room,"text":seq.to_string()}));
            }
            self.dismiss(ui, room, seq);
            self.clear(ui);
            ui.set_status("这条跟进结果已移除。".into());
        }
    }
    pub fn show_result(&mut self, ui: &Chat, v: &Value) {
        if let (Some(room), Some(seq), Some(text)) =
            (v["room"].as_i64(), v["seq"].as_i64(), v["text"].as_str())
        {
            ui.set_requested_result_room(0);
            self.clear(ui);
            self.visible_since = None;
            self.sent = None;
            self.result_unread = v["unread"] == true;
            self.reconnecting = false;
            self.restoring = None;
            ui.set_result_title(v["title"].as_str().unwrap_or("跟进结果").into());
            ui.set_result_body(text.into());
            ui.set_result_id(seq.to_string().into());
            ui.set_result_room(room as i32);
        }
    }
    pub fn disconnected(&mut self) {
        OPEN.lock().unwrap().retry();
        self.reconnecting = true;
        self.restoring = None;
        self.sent = None;
        self.visible_since = None;
        self.activating = None;
    }
    pub fn loaded(&mut self, v: &Value) {
        self.visible_since = None;
        self.sent = None;
        if v["activation"].is_object() {
            if self.activating.as_ref() == Some(&v["activation"]) {
                self.activating = None;
            }
            if OPEN
                .lock()
                .unwrap()
                .expired(crate::HOME.get().map(|p| p.as_path()), v)
            {
                self.tail = None;
                self.tail_tag = None;
                return;
            }
        }
        let ordinary = v["turns"]
            .as_array()
            .and_then(|rows| match v.get("answer_seq") {
                Some(seq) => rows.iter().rev().find(|row| row["seq"] == *seq),
                None => rows.last(),
            });
        self.tail_tag = ordinary
            .and_then(|row| row["trace"].as_str())
            .filter(|tag| crate::diagnostics::valid_tag(tag))
            .map(str::to_string);
        self.tail = if (v["newer"] == true && v["answer_at_edge"] != true)
            || v["generation"].is_number()
            || v["folder"] != "inbox"
        {
            None
        } else {
            ordinary.and_then(|row| Some((v["active"].as_i64()? as i32, row["seq"].as_i64()?)))
        };
    }
    pub fn index(&mut self, ui: &Chat, v: &Value) {
        if v["offline"] == true {
            return;
        }
        let paged = v["capabilities"]["result_pages"] == 1;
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
        let room = ui.get_result_room();
        if let Some((room, seq)) = requested(ui) {
            if self.reconnecting
                && pending().is_none()
                && write(json!({"op":"read_result","id":room,"text":seq.to_string()}))
            {
                self.reconnecting = false;
            }
        } else if room > 0
            && let Ok(seq) = ui.get_result_id().parse::<i64>()
        {
            let open = &v["open_result"];
            let confirmed = open["room"] == room && open["seq"] == seq;
            if (confirmed && open["available"] == false) || (!paged && !result(room, seq, false)) {
                finish_target(room, seq);
                self.dismiss(ui, room, seq);
                self.reconnecting = false;
            } else if self.reconnecting && !confirmed && pending().is_none() {
                if write(json!({"op":"read_result","id":room,"text":seq.to_string()})) {
                    self.restoring = Some((room, seq));
                    self.reconnecting = false;
                }
            } else if confirmed || !paged {
                self.result_unread = if confirmed {
                    open["unread"] == true
                } else {
                    result(room, seq, true)
                };
                if !self.result_unread {
                    finish_target(room, seq);
                }
                self.reconnecting = false;
            }
        } else {
            self.reconnecting = false;
        }
        let current = |room: i32, seq: i64| {
            (v["result_notice"]["room"] == room
                && v["result_notice"]["seq"] == seq
                && v["result_notice"]["unread"] == true)
                || (!paged && result(room, seq, true))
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
        if let Some((room, seq)) = self.tail
            && !current(room, seq)
        {
            if v["rooms"].is_array() {
                finish_target(room, seq);
            }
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
        ui.set_alert_passive_result(v["kind"] == "result" && v["passive"] == true);
        remember_notice(v);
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
    fn readable(&mut self, epoch: usize, room: i32, seq: i64, now: Instant) -> bool {
        // Pausing can stop every frame. Neither time spent locked nor time
        // spent reading an overlay counts toward the page underneath.
        if let Some((focus, r, s, since)) = self.visible_since
            && (epoch, room, seq) == (focus, r, s)
        {
            return now.duration_since(since) >= Duration::from_millis(420);
        }
        self.visible_since = Some((epoch, room, seq, now));
        false
    }
    fn observe(&mut self, room: i32, seq: i64) -> bool {
        if self.readable(
            FOCUS_EPOCH.load(Ordering::Relaxed),
            room,
            seq,
            Instant::now(),
        ) && self
            .sent
            .is_none_or(|when| when.elapsed() >= Duration::from_secs(4))
            && front()
            && write(json!({"op":"presence","foreground":true,"background":enabled()}))
            && write(json!({"op":"observed","id":room,"sequence":seq}))
        {
            // Sending on a socket doesn't mean the server committed the
            // receipt. The next authoritative index retires our retry.
            self.sent = Some(Instant::now());
            return true;
        }
        false
    }
    pub fn tick(&mut self, ui: &Chat, stable: bool) {
        if ui.get_disabled_device() {
            self.tail = None;
            self.activating = None;
            OPEN.lock().unwrap().clear(None);
            return;
        }
        #[cfg(target_os = "android")]
        if let Some(detail) = ALERT_DETAIL.lock().unwrap().take() {
            ui.set_alert_detail(detail.into());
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
        if requested(ui).is_some() {
            self.visible_since = None;
            return;
        }
        if ui.get_result_room() > 0 {
            if self.result_unread
                && !self.reconnecting
                && self.restoring.is_none()
                && stable
                && ui.invoke_result_visible()
                && let Ok(seq) = ui.get_result_id().parse::<i64>()
            {
                if self.visible_since.is_none() {
                    finish_target(ui.get_result_room(), seq);
                }
                self.observe(ui.get_result_room(), seq);
            } else {
                self.visible_since = None;
            }
            return;
        }
        if let Some((room, seq)) = self.tail
            && room == ui.get_active()
            && stable
        {
            // Opening a notification ends when its page is on screen. The
            // read receipt still requires dwelling at the end of the answer.
            let at_end = ui.invoke_tail_visible();
            {
                let mut target = OPEN.lock().unwrap();
                if target.awaiting_frame() {
                    target.reply_frame(
                        crate::HOME.get().map(|p| p.as_path()),
                        &crate::profiles::current(),
                        (room, seq),
                        at_end,
                        &ui.invoke_notification_anchor(),
                    );
                }
            }
            if !at_end {
                self.visible_since = None;
                return;
            }
            if self.observe(room, seq) {
                crate::diagnostics::tagged(
                    "result_visible",
                    self.tail_tag.as_deref(),
                    Some(seq),
                    None,
                    None,
                );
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
    fn locked_intervals_and_another_reply_do_not_count_as_reading() {
        let mut inbox = Inbox::default();
        let start = Instant::now();
        let after = |ms| start + Duration::from_millis(ms);
        assert!(!inbox.readable(0, 5, 27, start));
        assert!(!inbox.readable(2, 5, 27, after(5000)));
        assert!(!inbox.readable(2, 5, 27, after(5419)));
        assert!(inbox.readable(2, 5, 27, after(5420)));
        assert!(!inbox.readable(2, 5, 28, after(5500)));
        assert!(!inbox.readable(2, 6, 28, after(5999)));
        inbox.disconnected();
        assert!(!inbox.readable(2, 6, 28, after(6500)));
        assert!(inbox.readable(2, 6, 28, after(6920)));
    }

    #[test]
    fn cold_notification_only_goes_to_its_original_connection() {
        restore_notice("primary".into(), 7, 54);
        assert_eq!(notice_for("primary"), Some(json!({"room":7,"seq":54})));
        assert_eq!(notice_for("other"), None);
        restore_notice("primary".into(), 0, 0);
        assert!(notice_for("primary").is_none());
    }

    #[test]
    fn a_result_at_the_tail_is_never_an_ordinary_read_receipt() {
        let mut inbox = Inbox::default();
        let mut history = json!({"active":3,"folder":"inbox","answer_seq":12,
          "turns":[{"seq":11},{"seq":12},{"seq":13}]});
        inbox.loaded(&history);
        assert_eq!(inbox.tail, Some((3, 12)));
        history["answer_seq"] = json!(1);
        inbox.loaded(&history);
        assert_eq!(inbox.tail, None);
        history["answer_seq"] = json!(13);
        history["newer"] = json!(true);
        inbox.loaded(&history);
        assert_eq!(inbox.tail, None);
        history["answer_at_edge"] = json!(true);
        inbox.loaded(&history);
        assert_eq!(inbox.tail, Some((3, 13)));
    }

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
