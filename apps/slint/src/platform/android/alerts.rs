//! The socket remains active while the renderer is paused. A blocking inbox
//! wakes the Android bridge only on a real change. A scheduled job in a fresh
//! process uses a metadata-only connection and never creates a Slint window.
use super::chars;
use crate::{
    attention::{allow, enabled, focus, tap},
};
use jni_sys::{JNIEnv, jobject, jstring};
use serde_json::{Value, json};
use std::sync::{
    LazyLock,
    atomic::AtomicI64,
    mpsc::{self, Receiver, Sender},
};
use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

pub static RESUMED: tokio::sync::Notify = tokio::sync::Notify::const_new();
pub static OFFER: AtomicBool = AtomicBool::new(false);
pub static REQUEST: AtomicBool = AtomicBool::new(false);
static POSTED: AtomicI64 = AtomicI64::new(0);
static OUT: LazyLock<(Sender<Value>, Mutex<Receiver<Value>>)> = LazyLock::new(|| {
    let (tx, rx) = mpsc::channel();
    (tx, Mutex::new(rx))
});

pub fn enqueue(v: &Value) {
    if !enabled() {
        return;
    }
    POSTED.store(v["sequence"].as_i64().unwrap_or(0), Ordering::Relaxed);
    let mut tagged = v.clone();
    tagged["profile"] = json!(crate::profiles::current());
    let _ = OUT.0.send(tagged);
}
pub fn cancel() {
    POSTED.store(0, Ordering::Relaxed);
    let _ = OUT.0.send(json!({"event":"clear","profile":crate::profiles::current()}));
}
pub fn sync(v: &Value) {
    let seq = POSTED.load(Ordering::Relaxed);
    if crate::platform::notifications::retired(v, seq) {
        cancel();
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
    _: *mut JNIEnv,
    _: jobject,
    active: u8,
    yes: u8,
    last: i64,
) {
    if last > 0 {
        POSTED.store(last, Ordering::Relaxed);
    }
    allow(yes != 0);
    focus(active != 0);
}
#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_Alerts_next(env: *mut JNIEnv, _: jobject) -> jstring {
    let v = OUT.1.lock().unwrap().recv().unwrap_or(Value::Null);
    result(env, &v)
}
#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_Alerts_received(env: *mut JNIEnv, _: jobject, id: i64, scope: jstring) {
    let expected = chars(env, scope);
    let link = crate::LINK.lock().unwrap();
    if let Some(tx) = link.as_ref() && expected == crate::profiles::current() {
        let _ = tx.send(json!({"op":"received","id":id}));
    }
}
#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_Alerts_open(_: *mut JNIEnv, _: jobject, room: i64, id: i64) {
    if room > 0 && id > 0 {
        tap(room, id);
    }
}
async fn check(mut profile: Value, received: i64) -> anyhow::Result<Value> {
    let mut socket = crate::connect_pair(&mut profile).await?;
    let data = json!({"op":"attach","platform":"android","client":"android","poll_alert":true,"received":received});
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
extern "system" fn Java_lab_pa_Alerts_profile(env: *mut JNIEnv, _: jobject, path: jstring) -> jstring {
    let dir = crate::profiles::preview(chars(env, path));
    let id = crate::profiles::list(&dir).ok().and_then(|ids| ids.into_iter().next()).unwrap_or_default();
    java_string(env, &id)
}
#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_Alerts_check(
    env: *mut JNIEnv,
    _: jobject,
    path: jstring,
    scope: jstring,
    received: i64,
) -> jstring {
    let base = crate::profiles::preview(chars(env, path));
    let id = chars(env, scope);
    let poll = || -> anyhow::Result<Value> {
        let profile = crate::profiles::for_poll(&base, &id)?;
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        rt.block_on(async {
            tokio::time::timeout(Duration::from_secs(20), check(profile, received)).await?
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
