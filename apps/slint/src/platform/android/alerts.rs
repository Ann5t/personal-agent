//! The socket remains active while the renderer is paused. A blocking inbox
//! wakes the Android bridge only on a real change. A scheduled job in a fresh
//! process uses a metadata-only connection and never creates a Slint window.
use super::chars;
use crate::attention::{allow, enabled, focus};
use jni_sys::{JNIEnv, jobject, jstring};
use serde_json::{Value, json};
use std::sync::{
    LazyLock,
    mpsc::{self, Receiver, Sender},
};
use std::{
    sync::{Mutex, atomic::AtomicBool},
    time::Duration,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

pub static RESUMED: tokio::sync::Notify = tokio::sync::Notify::const_new();
pub static OFFER: AtomicBool = AtomicBool::new(false);
pub static REQUEST: AtomicBool = AtomicBool::new(false);
static POSTED: Mutex<Option<(String, i64, i64)>> = Mutex::new(None);
static OUT: LazyLock<(Sender<Value>, Mutex<Receiver<Value>>)> = LazyLock::new(|| {
    let (tx, rx) = mpsc::channel();
    (tx, Mutex::new(rx))
});

pub fn enqueue(v: &Value) {
    if !enabled() {
        return;
    }
    let mut tagged = v.clone();
    let scope = crate::profiles::current();
    let seq = v["sequence"].as_i64().unwrap_or_default();
    let room = if v["kind"] == "result" {
        v["target"].as_i64().unwrap_or_default()
    } else {
        0
    };
    *POSTED.lock().unwrap() = Some((scope.clone(), room, seq));
    tagged["profile"] = json!(scope);
    let _ = OUT.0.send(tagged);
}
pub fn cancel() {
    crate::attention::clear_pending();
    *POSTED.lock().unwrap() = None;
    let _ = OUT
        .0
        .send(json!({"event":"clear","profile":crate::profiles::current()}));
}
pub fn sync(v: &Value) {
    use crate::platform::notifications::{retired, retired_result};
    let mut posted = POSTED.lock().unwrap();
    if let Some((scope, room, seq)) = posted.as_ref()
        && *scope == crate::profiles::current()
        && if *room > 0 {
            retired_result(v, *room, *seq)
        } else {
            retired(v, *seq)
        }
    {
        let _ = OUT
            .0
            .send(json!({"event":"clear","profile":scope,"sequence":seq}));
        *posted = None;
    }
}

fn result(env: *mut JNIEnv, value: &Value) -> jstring {
    java_string(env, &value.to_string())
}
fn java_string(env: *mut JNIEnv, value: &str) -> jstring {
    let s: Vec<_> = value.encode_utf16().collect();
    unsafe { ((**env).NewString.unwrap())(env, s.as_ptr(), s.len() as i32) }
}
#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_Alerts_state(
    env: *mut JNIEnv,
    _: jobject,
    active: u8,
    yes: u8,
    detail: jstring,
) {
    *crate::attention::ALERT_DETAIL.lock().unwrap() = Some(chars(env, detail));
    allow(yes != 0);
    focus(active != 0);
}
#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_Alerts_restoreRoute(
    env: *mut JNIEnv,
    _: jobject,
    scope: jstring,
    room: i64,
    seq: i64,
) {
    let id = chars(env, scope);
    *POSTED.lock().unwrap() = (seq > 0 && !id.is_empty()).then(|| (id.clone(), room, seq));
    crate::attention::restore_notice(id, room, seq);
}
#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_Alerts_next(env: *mut JNIEnv, _: jobject) -> jstring {
    let v = OUT.1.lock().unwrap().recv().unwrap_or(Value::Null);
    result(env, &v)
}
#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_Alerts_received(
    env: *mut JNIEnv,
    _: jobject,
    id: i64,
    scope: jstring,
) {
    let expected = chars(env, scope);
    let link = crate::LINK.lock().unwrap();
    if let Some(tx) = link.as_ref()
        && expected == crate::profiles::current()
    {
        let _ = tx.send(json!({"op":"received","id":id}));
    }
}
#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_Alerts_open(
    env: *mut JNIEnv,
    _: jobject,
    path: jstring,
    scope: jstring,
    room: i64,
    id: i64,
) -> u8 {
    let base = crate::profiles::preview(chars(env, path));
    let profile = chars(env, scope);
    crate::attention::android_tap(&base, &profile, room, id) as u8
}
async fn check(
    base: &std::path::Path,
    id: &str,
    mut profile: Value,
    received: i64,
    room: i64,
    seq: i64,
) -> anyhow::Result<Value> {
    let old = profile.clone();
    let mut socket = crate::connect_pair(&mut profile).await?;
    if old != profile {
        let _ = crate::profiles::remember_addresses(base, id, &profile);
    }
    let data = json!({"op":"attach","platform":"android","client":"android","poll_alert":true,"received":received,"result_notice":{"room":room,"seq":seq}});
    socket.write_all(format!("{data}\n").as_bytes()).await?;
    socket.flush().await?;
    let mut input = BufReader::new(socket).lines();
    while let Some(line) = input.next_line().await? {
        let v: Value = serde_json::from_str(&line)?;
        if v["event"] != "ping" {
            return Ok(v);
        }
    }
    anyhow::bail!("connection closed")
}
#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_Alerts_release(env: *mut JNIEnv, _: jobject) -> jstring {
    java_string(env, env!("CARGO_PKG_VERSION"))
}

// A JobService can start without a window or the in-memory HOME binding.
#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_Alerts_profile(
    env: *mut JNIEnv,
    _: jobject,
    path: jstring,
) -> jstring {
    let dir = crate::profiles::preview(chars(env, path));
    let id = crate::profiles::list(&dir)
        .ok()
        .and_then(|ids| ids.into_iter().next())
        .unwrap_or_default();
    java_string(env, &id)
}
#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_Alerts_check(
    env: *mut JNIEnv,
    _: jobject,
    path: jstring,
    scope: jstring,
    received: i64,
    room: i64,
    seq: i64,
) -> jstring {
    let base = crate::profiles::preview(chars(env, path));
    let id = chars(env, scope);
    let poll = || -> anyhow::Result<Value> {
        let profile = crate::profiles::for_poll(&base, &id)?;
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        rt.block_on(async {
            tokio::time::timeout(
                Duration::from_secs(20),
                check(&base, &id, profile, received, room, seq),
            )
            .await?
        })
    };
    let mut v = poll().unwrap_or_else(|_| json!({"event":"offline"}));
    if let Some(data) = v.as_object_mut() {
        data.insert("profile".into(), json!(id));
    }
    result(env, &v)
}

#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_Alerts_liveConnection(_: *mut JNIEnv, _: jobject) -> u8 {
    crate::paused_view::recent(
        *crate::LAST_FRAME.lock().unwrap(),
        std::time::Instant::now(),
    ) as u8
}
