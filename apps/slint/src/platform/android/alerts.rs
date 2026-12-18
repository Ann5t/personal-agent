//! The socket remains active while the renderer is paused. A blocking inbox
//! wakes the Android bridge only on a real change. A scheduled job in a fresh
//! process uses a metadata-only connection and never creates a Slint window.
use super::chars;
use crate::{
    attention::{allow, enabled, focus, tap},
    write,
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
    let _ = OUT.0.send(v.clone());
}
pub fn cancel() {
    POSTED.store(0, Ordering::Relaxed);
    let _ = OUT.0.send(json!({"event":"clear"}));
}
pub fn sync(v: &Value) {
    let seq = POSTED.load(Ordering::Relaxed);
    if crate::platform::notifications::retired(v, seq) {
        cancel();
    }
}

fn result(env: *mut JNIEnv, value: &Value) -> jstring {
    let s: Vec<_> = value.to_string().encode_utf16().collect();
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
extern "system" fn Java_lab_pa_Alerts_received(_: *mut JNIEnv, _: jobject, id: i64) {
    let _ = write(json!({"op":"received","id":id}));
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
extern "system" fn Java_lab_pa_Alerts_check(
    env: *mut JNIEnv,
    _: jobject,
    path: jstring,
    received: i64,
) -> jstring {
    let path = std::path::PathBuf::from(chars(env, path)).join("connection");
    let poll = || -> anyhow::Result<Value> {
        let profile = serde_json::from_slice(&std::fs::read(path)?)?;
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        rt.block_on(async {
            tokio::time::timeout(Duration::from_secs(20), check(profile, received)).await?
        })
    };
    let v = poll().unwrap_or_else(|_| json!({"event":"offline"}));
    result(env, &v)
}

#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_Alerts_liveConnection(_: *mut JNIEnv, _: jobject) -> u8 {
    crate::paused_view::recent(
        *crate::LAST_FRAME.lock().unwrap(),
        std::time::Instant::now(),
    ) as u8
}
