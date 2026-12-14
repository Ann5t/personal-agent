#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(not(target_os = "android"))]
fn main() {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--read-pages")) {
        std::process::exit(if agent_runner::paper::helper().is_ok() {
            0
        } else {
            1
        });
    }
    #[cfg(windows)]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--python-container" || arg == "--node-container")
    {
        std::process::exit(agent_runner::helper().unwrap_or(125));
    }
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
