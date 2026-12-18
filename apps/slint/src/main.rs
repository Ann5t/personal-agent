// Windows and Linux use Slint's Winit host.
#[cfg(not(pa_mobile))]
include!("client.rs");

#[cfg(not(pa_mobile))]
fn main() -> Result<(), slint::PlatformError> {
    platform::desktop::run()
}

// Mobile hosts load the library. Cargo may still check the bin target.
#[cfg(pa_mobile)]
fn main() {}
