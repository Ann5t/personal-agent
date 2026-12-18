#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_Reader_selected(env: *mut JNIEnv, _: jobject) -> jstring {
    let s: Vec<u16> = COPY.with(|v| {
        std::mem::take(&mut *v.borrow_mut())
            .encode_utf16()
            .collect()
    });
    // SAFETY: JNI supplies the current thread's environment. NewString copies UTF-16.
    unsafe { ((**env).NewString.unwrap())(env, s.as_ptr(), s.len() as i32) }
}

#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_Reader_frame(
    env: *mut JNIEnv,
    _: jobject,
    buf: jobject,
    w: i32,
    h: i32,
    scale: f32,
    side_left: f32,
    side_right: f32,
    fresh: u8,
) -> u8 {
    if w <= 0 || h <= 0 || !scale.is_finite() || scale <= 0. || buf.is_null() {
        return 0;
    }
    let Some(bytes) = (w as usize)
        .checked_mul(h as usize)
        .and_then(|n| n.checked_mul(4))
    else {
        return 0;
    };
    // SAFETY: the private Java frame method passes its own writable direct ByteBuffer.
    let ptr = unsafe {
        let api = &**env;
        if (api.GetDirectBufferCapacity.unwrap())(env, buf) < bytes as i64 {
            return 0;
        }
        (api.GetDirectBufferAddress.unwrap())(env, buf).cast::<u8>()
    };
    if ptr.is_null() {
        return 0;
    }
    // SAFETY: direct JNI buffer capacity is checked above. No borrow escapes.
    let out = unsafe { std::slice::from_raw_parts_mut(ptr, bytes) };
    present(
        w as u32,
        h as u32,
        scale,
        side_left,
        side_right,
        fresh != 0,
        out,
    ) as u8
}

#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_Reader_contentInsets(
    env: *mut JNIEnv,
    _: jobject,
    raw: jni_sys::jintArray,
) -> jni_sys::jintArray {
    let mut values = [0; geometry::INPUTS];
    // SAFETY: JNI owns the arguments and copies both fixed-size arrays.
    unsafe {
        let api = &**env;
        if raw.is_null() || (api.GetArrayLength.unwrap())(env, raw) != values.len() as i32 {
            return std::ptr::null_mut();
        }
        (api.GetIntArrayRegion.unwrap())(env, raw, 0, values.len() as i32, values.as_mut_ptr());
        let padding = resolve_metrics(values);
        let result = (api.NewIntArray.unwrap())(env, padding.len() as i32);
        if !result.is_null() {
            (api.SetIntArrayRegion.unwrap())(env, result, 0, padding.len() as i32, padding.as_ptr())
        }
        result
    }
}
