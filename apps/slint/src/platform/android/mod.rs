use super::{Delivery, Publication, Services, Target};
use super::{
    surface::{self, COPY, PHONE},
    touch,
    viewport::Sides,
};
use crate::{
    Chat, HOME, ROUTE, attention,
    files::{Upload, begin},
    invitation,
};
use serde_json::Value;
use std::{cell::RefCell, io::Seek, path::PathBuf};
mod alerts;

use super::geometry;
use super::surface::resolve_metrics;
use jni_sys::{JNIEnv, jobject, jstring};
include!("frame.rs");
fn present(w: u32, h: u32, scale: f32, left: f32, right: f32, fresh: bool, out: &mut [u8]) -> bool {
    surface::Frame {
        size: slint::PhysicalSize::new(w, h),
        scale,
        sides: Sides { left, right },
        stride: w as usize,
        fresh,
    }
    .present(out)
}
#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_ChatActivity_systemTheme(_: *mut JNIEnv, _: jobject, dark: u8) {
    super::system_theme(dark != 0);
}

#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_Reader_onFocusPoint(
    _: *mut JNIEnv,
    _: jobject,
    x: f32,
    y: f32,
) -> u8 {
    touch::down(x, y)
}
#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_Reader_input(_: *mut JNIEnv, _: jobject, kind: i32, x: f32, y: f32) {
    touch::input(kind, x, y)
}
#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_ChatActivity_bind(env: *mut JNIEnv, _: jobject, path: jstring, camera: u8) {
    HAS_CAMERA.set(camera != 0);
    let _ = HOME.set(crate::profiles::preview(chars(env, path)));
}
pub(crate) fn chars(env: *mut JNIEnv, s: jstring) -> String {
    // JNI strings are passed from the UI thread. Copy before the JNI call returns.
    unsafe {
        let api = &**env;
        let mut buf = vec![0u16; (api.GetStringLength.unwrap())(env, s) as usize];
        (api.GetStringRegion.unwrap())(env, s, 0, buf.len() as i32, buf.as_mut_ptr());
        String::from_utf16_lossy(&buf)
    }
}
#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_ChatActivity_navigateBack(_: *mut JNIEnv, _: jobject) -> u8 {
    surface::back() as u8
}
#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_ChatActivity_editing(
    _: *mut JNIEnv,
    _: jobject,
    x: f32,
    y: f32,
) -> i32 {
    surface::keyboard_at(x, y)
}
#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_ChatActivity_typeText(env: *mut JNIEnv, _: jobject, value: jstring) {
    surface::input_text(chars(env, value));
}

#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_ChatActivity_composeDraft(
    env: *mut JNIEnv,
    _: jobject,
    text: jstring,
    commit: u8,
    continuing: u8,
) -> u8 {
    PHONE.with_borrow(|state| {
        state.as_ref().is_some_and(|p| {
            crate::caret::compose(&p.ui, &chars(env, text), commit != 0, continuing != 0)
        }) as u8
    })
}

#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_ChatActivity_moveCursor(
    _: *mut JNIEnv,
    _: jobject,
    code: i32,
) -> u8 {
    use slint::platform::{Key, WindowEvent};
    // Android KeyEvent constants. Keep navigation outside the draft with the host.
    let key = match code {
        19 => Key::UpArrow,
        20 => Key::DownArrow,
        21 => Key::LeftArrow,
        22 => Key::RightArrow,
        122 => Key::Home,
        123 => Key::End,
        _ => return 0,
    };
    PHONE.with_borrow(|state| {
        let Some(p) = state else { return 0 };
        if !p.ui.get_editing_draft() {
            return 0;
        }
        p.win
            .dispatch_event(WindowEvent::KeyPressed { text: key.into() });
        p.win
            .dispatch_event(WindowEvent::KeyReleased { text: key.into() });
        1
    })
}

#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_ChatActivity_routeChanged(_: *mut JNIEnv, _: jobject) {
    ROUTE.send_replace(());
}

#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_ChatActivity_manualPair(_: *mut JNIEnv, _: jobject) {
    PHONE.with_borrow(|state| {
        if let Some(p) = state && p.ui.get_pairing() && p.ui.get_invited_host().is_empty() {
            p.ui.invoke_enter_manual(false);
        }
    });
}

include!("actions.rs");

thread_local! {
    static HAS_CAMERA: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static TICKET:RefCell<Option<String>>=const{RefCell::new(None)};
    static OPEN:RefCell<Option<String>>=const{RefCell::new(None)};
}
struct PendingFile {
    room: i32,
    project: i32,
    shared: bool,
    sending: Upload,
    revoked: bool,
}

struct Export {
    name: String,
    file: std::fs::File,
    print_request: i32,
}

thread_local! {
    static PICK: RefCell<Option<PendingFile>> = const { RefCell::new(None) };
    static SAVE: RefCell<Option<Export>>=const{RefCell::new(None)};
    pub static REQUEST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn cancel_picker() {
    SAVE.take();
    if REQUEST.replace(false) {
        PICK.take();
        return;
    }
    PICK.with_borrow_mut(|pending| {
        if let Some(request) = pending {
            request.revoked = true;
        }
    });
}

pub fn picked(ui: &Chat, path: &str, name: &str) {
    let Some(PendingFile {
        room,
        project,
        shared,
        sending,
        revoked,
    }) = PICK.take()
    else {
        if !name.is_empty() {
            ui.set_file_notice("文件选择已失效，请重新选择。".into());
        }
        return;
    };
    if name.is_empty() {
        return;
    }
    if revoked
        || !ui.get_connected()
        || !ui.get_ready()
        || ui.get_busy()
        || ui.get_active() != room
        || ui.get_project() != project
        || ui.get_pairing()
    {
        ui.set_file_notice("文件未上传。请确认已连接并回到原对话，重新选择文件。".into());
        return;
    }
    let Ok(file) = std::fs::File::open(path) else {
        ui.set_file_notice("无法读取文件，请检查权限和可用空间。".into());
        return;
    };
    begin(ui, &sending, file, name.to_owned(), shared);
}

pub mod audio {
    use crate::{Chat, playback::REQUEST};
    use std::io;
    thread_local! {
        pub static AUDIO:std::cell::RefCell<Option<Vec<u8>>>=const{std::cell::RefCell::new(None)};
    }
    pub fn stop() {
        AUDIO.set(Some(vec![]));
    }
    pub fn play(data: Vec<u8>, _: u64) -> io::Result<()> {
        AUDIO.set(Some(data));
        Ok(())
    }
    pub fn finish(ui: &Chat, id: u64, ok: bool) {
        if REQUEST.get() == id {
            ui.set_playing(if ok { "" } else { "设备无法播放原音" }.into());
        }
    }
    pub fn current() -> u64 {
        REQUEST.get()
    }
}

pub struct Native;
impl Services for Native {
    fn can_scan() -> bool { HAS_CAMERA.get() }
    const FILES: bool = true;
    const DELIVERY: Delivery = Delivery::System;
    fn browse(url: &url::Url) -> bool {
        OPEN.set(Some(url.to_string()));
        true
    }
    fn invitations(ui: &Chat) {
        ui.on_import_invite(|| IMPORT_FILE.set(true));
        ui.on_scan_invite(|| SCAN.set(true));
    }
    fn export(ui: &Chat, line: &str) {
        ui.set_peer_feedback("请选择邀请文件的保存位置".into());
        TICKET.set(Some(line.to_owned()));
    }
    fn pick(ui: &Chat, sending: &Upload, shared: bool) {
        if PICK.with_borrow(Option::is_some) {
            ui.set_status("正在读取已选文件…".into());
            return;
        }
        ui.set_file_notice("".into());
        PICK.replace(Some(PendingFile {
            room: ui.get_active(),
            project: ui.get_project(),
            shared,
            sending: sending.clone(),
            revoked: false,
        }));
        REQUEST.set(true);
    }
    fn cancel_picker() {
        cancel_picker()
    }
    fn destination(ui: &Chat, name: &str) -> Option<Target> {
        let Some(file) = HOME
            .get()
            .and_then(|dir| tempfile::NamedTempFile::new_in(dir).ok())
        else {
            ui.set_status("存储空间不足，无法接收文件。".into());
            return None;
        };
        Some((name.into(), file))
    }
    fn publish(target: PathBuf, file: tempfile::NamedTempFile) -> bool {
        Self::publish_download(target, file, 0) == Publication::Pending
    }
    fn publish_download(
        target: PathBuf,
        mut file: tempfile::NamedTempFile,
        print_request: i32,
    ) -> Publication {
        if SAVE.with_borrow(Option::is_some) || file.rewind().is_err() {
            return Publication::Failed;
        }
        // An unlinked file disappears even if the picker is cancelled.
        SAVE.replace(Some(Export {
            name: target.to_string_lossy().into_owned(),
            file: file.into_file(),
            print_request,
        }));
        Publication::Pending
    }
    fn connected(_push: bool) {
        static FIRST: std::sync::Once = std::sync::Once::new();
        FIRST.call_once(|| alerts::OFFER.store(true, std::sync::atomic::Ordering::Relaxed));
    }
    fn configure_notifications(ui: &Chat) {
        ui.on_toggle_alerts(|| alerts::REQUEST.store(true, std::sync::atomic::Ordering::Relaxed));
    }
    fn resume() {
        alerts::RESUMED.notify_one()
    }
    async fn wait_before_connect() {
        // A background Android job handles ID-only checks independently.
        while !attention::front() {
            alerts::RESUMED.notified().await;
        }
    }
    fn background_message(event: &Value) {
        alerts::enqueue(event)
    }
    fn reconcile_notifications(index: &Value) {
        alerts::sync(index)
    }
    fn revoke_notifications() {
        alerts::cancel()
    }
}
