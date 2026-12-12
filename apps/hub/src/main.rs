#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(not(target_os = "android"))]
fn main() {
    if let Err(e) = agent_hub::desktop::run() {
        eprintln!("{e:#}");
        #[cfg(windows)]
        if !std::env::args_os().any(|v| v == "--headless" || v == "--check-ui") {
            agent_hub::desktop::show_error(&format!("{e:#}"));
        }
        std::process::exit(1);
    }
}

#[cfg(target_os = "android")]
fn main() {}
