//! The OS owns the window and device services. Chat creation, selection,
//! layout and state belong to the client regardless of the window host.
use crate::Chat;
#[cfg(target_os = "android")]
pub mod android;
#[cfg(not(pa_mobile))]
pub mod desktop;
pub mod fonts;
#[cfg(any(pa_mobile, test))]
pub mod geometry;
#[cfg(target_env = "ohos")]
pub mod harmony;
#[cfg(any(pa_mobile, test))]
mod notifications;
#[cfg(pa_mobile)]
pub mod surface;
#[cfg(pa_mobile)]
pub mod touch;
pub mod viewport;

mod services;
#[cfg(target_os = "android")]
pub use android::Native;
#[cfg(not(pa_mobile))]
pub use desktop::Native;
#[cfg(target_env = "ohos")]
pub use harmony::Native;
#[cfg(not(target_env = "ohos"))]
use services::Target;
pub use services::{Delivery, Publication, Services};
#[cfg(windows)]
mod windows;
#[cfg(target_os = "android")]
pub use android::audio;
#[cfg(windows)]
pub use windows::audio;
#[cfg(not(any(target_os = "android", windows)))]
pub mod audio {
    pub fn stop() {}
    pub fn play(_: Vec<u8>, _: u64) -> std::io::Result<()> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "audio",
        ))
    }
}
#[cfg(not(any(windows, pa_mobile)))]
mod linux;
#[cfg(target_env = "ohos")]
pub const OS: &str = "harmonyos";
#[cfg(not(target_env = "ohos"))]
pub const OS: &str = std::env::consts::OS;

pub const DEVICE: &str = if cfg!(pa_mobile) { OS } else { "desktop" };
pub const AUDIO: bool = cfg!(any(windows, target_os = "android"));

// Embedded hosts can report an initial theme before the Slint platform exists.
// Reapply it on creation without changing the user's saved appearance choice.
#[cfg(any(pa_mobile, test))]
thread_local! {
    static HOST_DARK: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

#[cfg(any(pa_mobile, test))]
pub fn system_theme(dark: bool) {
    use i_slint_core::items::ColorScheme;
    HOST_DARK.set(Some(dark));
    let _ = i_slint_core::with_existing_context(|ctx| {
        ctx.set_color_scheme(if dark {
            ColorScheme::Dark
        } else {
            ColorScheme::Light
        });
    });
}

pub fn open() -> Result<Chat, slint::PlatformError> {
    use slint::ComponentHandle;
    #[cfg(any(pa_mobile, test))]
    if let Some(dark) = HOST_DARK.get() {
        system_theme(dark);
    }
    let ui = Chat::new()?;
    ui.global::<crate::AddressParser>().on_parse(crate::pairing::segment);
    ui.global::<crate::AddressParser>().on_shorter(|s| {
        let mut digits = s.to_string();
        digits.pop();
        digits.into()
    });
    ui.set_client_version(env!("CARGO_PKG_VERSION").into());
    ui.on_local_endpoint(|address| crate::pairing::local_endpoint(address.as_str()));
    ui.on_check_pair(|input| crate::pairing::problem(input.as_str()).into());
    ui.on_clearance(viewport::clearance);
    ui.on_rounded_clearance(viewport::rounded_clearance);
    ui.set_touch_mode(cfg!(pa_mobile));
    ui.set_supports_scan(Native::can_scan());
    ui.set_supports_files(Native::FILES);
    ui.set_supports_alerts(Native::DELIVERY != Delivery::Unavailable);
    ui.set_face(fonts::family().into());
    Ok(ui)
}
