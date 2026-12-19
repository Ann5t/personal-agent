//! Delivery for a running HarmonyOS ability. A notification must not wait
//! for the next rendered frame. This does not wake a suspended application.
use super::super::notifications;
use crate::{attention, write};
use serde_json::{Value, json};
use std::sync::{
    Mutex,
    atomic::{AtomicI64, Ordering},
};

type Sink = extern "C" fn(*const u8, usize);
static SINK: Mutex<Option<Sink>> = Mutex::new(None);
static POSTED: AtomicI64 = AtomicI64::new(0);

#[unsafe(no_mangle)]
pub extern "C" fn pa_watch_alerts(send: Option<Sink>) -> i32 {
    if cfg!(feature = "surface-lab") {
        return 0;
    }
    *SINK.lock().unwrap() = send;
    if send.is_none() {
        attention::allow(false);
    }
    1
}

fn emit(mut event: Value) {
    if let Some(sink) = *SINK.lock().unwrap() {
        event["profile"] = json!(crate::profiles::current());
        let bytes = event.to_string();
        sink(bytes.as_ptr(), bytes.len());
    }
}

pub fn command(op: &str) {
    emit(json!({"event":op}));
}

pub fn offer(push: bool) {
    // The host persists the previous decision, including refusals.
    emit(json!({"event":"connected","push":push}));
}

pub fn notify(event: &Value) {
    if attention::enabled()
        && let Some((seq, route)) = notifications::routing_only(event)
    {
        POSTED.store(seq, Ordering::Release);
        emit(route);
    }
}

pub fn reconcile(index: &Value) {
    if notifications::retired(index, POSTED.load(Ordering::Acquire)) {
        cancel();
    }
}

pub fn cancel() {
    POSTED.store(0, Ordering::Release);
    command("clear");
}

#[unsafe(no_mangle)]
pub extern "C" fn pa_alert_state(ptr: *const u8, len: usize) -> i32 {
    std::panic::catch_unwind(|| {
        let Some(mut v) = super::string(ptr, len).and_then(|s| serde_json::from_str::<Value>(&s).ok())
        else {
            return -1;
        };
        let number = |field: &str| {
            v[field]
                .as_str()
                .and_then(|s| s.parse::<i64>().ok())
                .filter(|n| *n > 0)
        };
        let profile = v["profile"].as_str().unwrap_or_default();
        match v["event"].as_str() {
            Some("state") => {
                attention::allow(v["enabled"] == true);
                if let Some(seq) = number("sequence") && profile == crate::profiles::current() {
                    let _ = POSTED.compare_exchange(0, seq, Ordering::AcqRel, Ordering::Relaxed);
                }
            }
            Some("register" | "received") if profile.is_empty() || profile != crate::profiles::current() => return -1,
            Some("register") => {
                let enabled=v["enabled"]==true;
                if enabled && (!attention::enabled() || v["token"].as_str().is_none_or(str::is_empty)) {
                    return -1;
                }
                let token=if enabled {v["token"].take()} else {Value::Null};
                if !write(json!({"op":"push_registration","enabled":enabled,"token":token})) {
                    return -1;
                }
            }
            Some("push_open") => {
                if !attention::push_tapped(v["ticket"].as_str().unwrap_or_default()) {return -1;}
            }
            Some("received") => {
                let Some(id) = number("sequence") else {
                    return -1;
                };
                if POSTED.load(Ordering::Acquire) == id {
                    let _ = write(json!({"op":"received","id":id}));
                }
            }
            Some("open") => {
                let (Some(room), Some(seq)) = (number("target"), number("sequence")) else {
                    return -1;
                };
                // The ability can receive a local Want before Slint starts.
                if !crate::HOME.get().is_some_and(|home| crate::profiles::selected(home, profile)) {
                    return -1;
                }
                attention::tap(room, seq);
                let _ = POSTED.compare_exchange(seq, 0, Ordering::AcqRel, Ordering::Relaxed);
            }
            _ => return -1,
        }
        1
    })
    .unwrap_or(-1)
}
