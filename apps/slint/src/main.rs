#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

// Windows and Linux use Slint's Winit host.
#[cfg(not(pa_mobile))]
include!("client.rs");

#[cfg(not(pa_mobile))]
fn main() -> Result<(), slint::PlatformError> {
    if std::env::args_os().nth(1).is_some_and(|v| v == "--version") {
        println!("{}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    platform::desktop::run()
}

// Mobile hosts load the library. Cargo may still check the bin target.
#[cfg(pa_mobile)]
fn main() {}
