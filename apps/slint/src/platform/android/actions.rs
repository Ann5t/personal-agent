thread_local! {
    pub(crate) static SCAN:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};
    pub(crate) static IMPORT_FILE:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};
}
#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_ChatActivity_action(_: *mut JNIEnv, _: jobject) -> i64 {
    if SAVE.with_borrow(Option::is_some) {
        return -6;
    }
    if alerts::REQUEST.swap(false, std::sync::atomic::Ordering::Relaxed) {
        return -5;
    }
    if alerts::OFFER.swap(false, std::sync::atomic::Ordering::Relaxed) {
        return -8;
    }
    if TICKET.with_borrow(Option::is_some) {
        return -4;
    }
    if OPEN.with_borrow(Option::is_some) {
        return -3;
    }
    if REQUEST.replace(false) {
        return -2;
    }
    if SCAN.replace(false) {
        return -7;
    }
    if IMPORT_FILE.replace(false) {
        return -1;
    }
    if audio::AUDIO.with_borrow(Option::is_some) {
        return audio::current() as i64;
    }
    0
}
#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_ChatActivity_saveName(env: *mut JNIEnv, _: jobject) -> jstring {
    let name = SAVE.with_borrow(|file| file.as_ref().map(|f| f.name.clone()).unwrap_or_default());
    let units: Vec<u16> = name.encode_utf16().collect();
    unsafe { ((**env).NewString.unwrap())(env, units.as_ptr(), units.len() as i32) }
}
#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_ChatActivity_saveRequest(_: *mut JNIEnv, _: jobject) -> i32 {
    SAVE.with_borrow(|file| file.as_ref().map_or(0, |f| f.print_request))
}
#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_ChatActivity_printSaved(
    _: *mut JNIEnv, _: jobject, request: i32, status: i32,
) {
    PHONE.with_borrow(|state| {
        if let Some(phone) = state {
            crate::documents::print_saved(&phone.ui, request, status);
        }
    });
}
#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_ChatActivity_saveFd(_: *mut JNIEnv, _: jobject) -> i32 {
    use std::os::fd::IntoRawFd;
    SAVE.take()
        .map(|f| f.file.into_raw_fd())
        .unwrap_or(-1)
}
#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_ChatActivity_ticket(env: *mut JNIEnv, _: jobject) -> jstring {
    let s = TICKET.take().unwrap_or_default();
    let units: Vec<u16> = s.encode_utf16().collect();
    unsafe { ((**env).NewString.unwrap())(env, units.as_ptr(), units.len() as i32) }
}
#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_ChatActivity_ticketSaved(_: *mut JNIEnv, _: jobject, status: i32) {
    PHONE.with_borrow(|phone| {
        if let Some(state) = phone {
            state.ui.set_peer_feedback(
                match status {
                    1 => "已保存。在新设备的连接页导入此文件。",
                    0 => "",
                    _ => "保存失败，请重试",
                }
                .into(),
            );
        }
    });
}
#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_ChatActivity_takeUrl(env: *mut JNIEnv, _: jobject) -> jstring {
    let s = OPEN.take().unwrap_or_default();
    let units: Vec<u16> = s.encode_utf16().collect();
    unsafe { ((**env).NewString.unwrap())(env, units.as_ptr(), units.len() as i32) }
}
#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_ChatActivity_samples(
    env: *mut JNIEnv,
    _: jobject,
) -> jni_sys::jbyteArray {
    let Some(samples) = audio::AUDIO.take() else {
        return std::ptr::null_mut();
    };
    if samples.is_empty() {
        return std::ptr::null_mut();
    }
    let pcm = &samples[44..];
    unsafe {
        let api = &**env;
        let a = (api.NewByteArray.unwrap())(env, pcm.len() as i32);
        if !a.is_null() {
            (api.SetByteArrayRegion.unwrap())(env, a, 0, pcm.len() as i32, pcm.as_ptr().cast());
        }
        a
    }
}
#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_ChatActivity_finished(_: *mut JNIEnv, _: jobject, id: i64, ok: u8) {
    PHONE.with_borrow(|state| {
        if let Some(p) = state {
            audio::finish(&p.ui, id as u64, ok != 0)
        }
    });
}
#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_ChatActivity_importFile(env: *mut JNIEnv, _: jobject, s: jstring) {
    let line = chars(env, s);
    PHONE.with_borrow(|state| {
        if let Some(p) = state
            && p.ui.get_pairing()
        {
            if invitation(&line).is_ok() {
                p.ui.set_invited_host(crate::pairing::display_host(&line).into());
                p.ui.set_invitation(line.trim().into());
                p.ui.set_pair_error("".into());
            } else {
                p.ui.set_pair_error("无法读取，请选择服务端生成的邀请文件".into());
            }
        }
    });
}

#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_ChatActivity_document(
    env: *mut JNIEnv,
    _: jobject,
    path: jstring,
    name: jstring,
) {
    let (path, name) = (chars(env, path), chars(env, name));
    PHONE.with_borrow(|state| {
        if let Some(p) = state {
            picked(&p.ui, &path, &name);
        }
    });
}

// Use the same project/room snapshot and revocation checks as the file picker.
#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_ChatActivity_projectDrop(
    _: *mut JNIEnv,
    _: jobject,
    phase: i32,
) -> u8 {
    PHONE.with_borrow(|state| {
        let Some(p) = state else { return 0 };
        let ui = &p.ui;
        let allowed = ui.invoke_accepts_drop() && ui.get_ready();
        ui.set_hover_file(phase == 0 && allowed);
        if phase == 1 && allowed {
            ui.invoke_file("share".into(), 0);
            return REQUEST.replace(false) as u8;
        }
        allowed as u8
    })
}

#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_ChatActivity_decodeQr(
    env: *mut JNIEnv,
    _: jobject,
    frame: jni_sys::jbyteArray,
    w: i32,
    h: i32,
) -> jstring {
    let empty = std::ptr::null_mut();
    if frame.is_null() || w <= 0 || h <= 0 {
        return empty;
    }
    let Some(len) = w.checked_mul(h) else {
        return empty;
    };
    // The camera supplies NV21. Only copy its luminance plane.
    let api = unsafe { &**env };
    if unsafe { (api.GetArrayLength.unwrap())(env, frame) } < len {
        return empty;
    }
    let mut y = vec![0u8; len as usize];
    unsafe { (api.GetByteArrayRegion.unwrap())(env, frame, 0, len, y.as_mut_ptr().cast()) }
    let mut img = rqrr::PreparedImage::prepare_from_greyscale(w as usize, h as usize, |x, row| {
        y[row * w as usize + x]
    });
    for grid in img.detect_grids() {
        if let Ok((_, line)) = grid.decode()
            && invitation(&line).is_ok()
        {
            let chars: Vec<u16> = line.encode_utf16().collect();
            return unsafe { (api.NewString.unwrap())(env, chars.as_ptr(), chars.len() as i32) };
        }
    }
    empty
}
