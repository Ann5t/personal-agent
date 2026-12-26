//! HarmonyOS UI thread ABI. No second component tree or Rust executor.
use super::{
    surface::{self, Frame, PHONE},
    touch,
    viewport::Sides,
};
use slint::platform;
use std::{panic::catch_unwind, path::PathBuf};

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pa_resolve(raw: *const i32, len: usize, out: *mut i32, cap: usize) -> i32 {
    if raw.is_null()
        || out.is_null()
        || len != super::geometry::INPUTS
        || cap != super::geometry::OUTPUTS
    {
        return -1;
    }
    // SAFETY: N-API supplies the arrays with verified element counts.
    unsafe {
        let values = raw.cast::<[i32; super::geometry::INPUTS]>().read();
        out.cast::<[i32; super::geometry::OUTPUTS]>()
            .write(super::surface::resolve_metrics(values));
    }
    0
}

fn string(ptr: *const u8, len: usize) -> Option<String> {
    if ptr.is_null() || len > isize::MAX as usize {
        return None;
    }
    // SAFETY: the N-API caller owns len UTF-8 bytes until this call returns.
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    std::str::from_utf8(bytes).ok().map(str::to_owned)
}

#[unsafe(no_mangle)]
pub extern "C" fn pa_preview() -> *const std::ffi::c_char {
    concat!(env!("CARGO_PKG_VERSION"), "\0").as_ptr().cast()
}

#[unsafe(no_mangle)]
pub extern "C" fn pa_bind(dir: *const u8, len: usize) -> i32 {
    catch_unwind(|| {
        let Some(path) = string(dir, len)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
        else {
            return -1;
        };
        let home = crate::profiles::preview(path.join("direct"));
        if crate::HOME.get_or_init(|| home.clone()) != &home {
            return -1;
        }
        1
    })
    .unwrap_or(-1)
}

/// Return 1 for a drawn buffer, 0 for an unchanged window and -1 for failure.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pa_surface(
    width: u32,
    height: u32,
    stride: u32,
    scale: f32,
    left: f32,
    right: f32,
    out: *mut u8,
    len: usize,
    force: i32,
) -> i32 {
    if out.is_null()
        || len > isize::MAX as usize
        || stride < width
        || width == 0
        || height == 0
        || (stride as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))
            != Some(len)
        || !scale.is_finite()
        || scale <= 0.
        || crate::HOME.get().is_none()
    {
        return -1;
    }
    catch_unwind(|| {
        let sides = Sides { left, right };
        let frame = Frame {
            size: slint::PhysicalSize::new(width, height),
            stride: stride as usize,
            scale,
            sides,
            fresh: force != 0,
        };
        // SAFETY: native host exclusively maps the writable buffer for this call.
        let changed = frame.present(unsafe { std::slice::from_raw_parts_mut(out, len) });
        if PHONE.with_borrow(Option::is_none) {
            return -1;
        }
        changed as i32
    })
    .unwrap_or(-1)
}

#[unsafe(no_mangle)]
pub extern "C" fn pa_input(kind: i32, x: f32, y: f32) -> i32 {
    if !x.is_finite() || !y.is_finite() {
        return -1;
    }
    catch_unwind(|| match kind {
        -1 => touch::down(x, y) as i32,
        0..=6 | 10 => {
            let editor = if kind == 0 { surface::keyboard_at(x, y) } else { 0 };
            touch::input(kind, x, y);
            editor
        }
        7 => surface::back() as i32,
        8 => {
            crate::attention::focus(x != 0.);
            0
        }
        9 => {
            super::system_theme(x != 0.);
            0
        }
        11 => surface::keyboard_at(-1., -1.),
        _ => -1,
    })
    .unwrap_or(-1)
}
#[unsafe(no_mangle)]
pub extern "C" fn pa_text(ptr: *const u8, len: usize) -> i32 {
    catch_unwind(|| {
        let Some(s) = string(ptr, len) else { return -1 };
        surface::input_text(s);
        1
    })
    .unwrap_or(-1)
}
#[unsafe(no_mangle)]
pub extern "C" fn pa_paper() -> i32 {
    use slint::ComponentHandle;
    catch_unwind(|| {
        PHONE.with_borrow(|s| {
            s.as_ref().map_or(-1, |p| {
                let paper = p.ui.global::<crate::Ink>().get_paper();
                (paper.as_argb_encoded() & 0xff_ffff) as i32
            })
        })
    })
    .unwrap_or(-1)
}
#[unsafe(no_mangle)]
pub extern "C" fn pa_delay() -> i32 {
    catch_unwind(|| {
        if PHONE.with_borrow(|s| s.as_ref().is_some_and(|p| p.win.has_active_animations())) {
            return 0;
        }
        platform::duration_until_next_timer_update()
            .map_or(-1, |dt| dt.as_millis().min(i32::MAX as u128) as i32)
    })
    .unwrap_or(-1)
}

/// The clipboard stays in the OS. Only hand out the result of an explicit
/// in-app copy, once, on the same thread as the preceding input event.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pa_take_copy(ptr: *mut u8, capacity: usize) -> usize {
    surface::COPY.with_borrow_mut(|text| {
        let n = text.len();
        if !ptr.is_null() && capacity >= n {
            // SAFETY: caller owns a writable buffer of capacity bytes.
            unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), ptr, n) };
            text.clear();
        }
        n
    })
}

mod alerts;
pub struct Native;
impl super::Services for Native {
    const DELIVERY: super::Delivery = if cfg!(feature = "surface-lab") {
        super::Delivery::Unavailable
    } else {
        super::Delivery::System
    };
    fn connected(push: bool) {
        alerts::offer(push);
    }
    fn configure_notifications(ui: &crate::Chat) {
        ui.on_toggle_alerts(|| alerts::command("toggle"));
    }
    fn background_message(event: &serde_json::Value) {
        alerts::notify(event);
    }
    fn reconcile_notifications(index: &serde_json::Value) {
        alerts::reconcile(index);
    }
    fn revoke_notifications() {
        alerts::command("revoked");
        alerts::cancel();
    }
}
