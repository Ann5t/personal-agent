use anyhow::{Context, Result};
use std::{
    path::Path,
    time::{Duration, Instant},
};
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoop},
    platform::windows::{IconExtWindows, WindowBuilderExtWindows},
    window::{Icon, WindowBuilder},
};
use windows_sys::Win32::UI::{
    Shell::ShellExecuteW,
    WindowsAndMessaging::{MB_ICONWARNING, MessageBoxW, SW_SHOWNORMAL},
};
use wry::{NewWindowResponse, WebContext, WebViewBuilder};

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

pub fn show_error(message: &str) {
    // SAFETY: UTF-16 strings stay alive for the synchronous call. No owner window.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            wide(message).as_ptr(),
            wide("个人助手").as_ptr(),
            MB_ICONWARNING,
        );
    }
}

fn external(value: &str) {
    let Ok(url) = url::Url::parse(value) else {
        return;
    };
    if !matches!(url.scheme(), "https" | "http")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return;
    }
    // SAFETY: only canonical HTTP(S) URLs, never shell commands. Null optional parameters.
    unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            wide("open").as_ptr(),
            wide(url.as_str()).as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        );
    }
}

pub fn window(dir: &Path, url: &str, check: bool) -> Result<()> {
    let events = EventLoop::new();
    let proxy = events.create_proxy();
    let window = WindowBuilder::new()
        .with_title("个人助手")
        .with_window_icon(Icon::from_resource(1, Some((32, 32).into())).ok())
        .with_taskbar_icon(Icon::from_resource(1, Some((48, 48).into())).ok())
        .with_inner_size(LogicalSize::new(1180., 800.))
        .with_min_inner_size(LogicalSize::new(380., 480.))
        .with_visible(!check)
        .build(&events)?;
    let mut context = WebContext::new(Some(dir.join("WebView2")));
    let origin = url.split('#').next().unwrap().to_string();
    let web = WebViewBuilder::new_with_web_context(&mut context)
        .with_url(url)
        .with_devtools(cfg!(debug_assertions))
        .with_navigation_handler(move |link| link.starts_with(&origin))
        .with_new_window_req_handler(|url, _| {
            external(&url);
            NewWindowResponse::Deny
        })
        .with_ipc_handler(move |request| {
            if (check && request.body() == "ready")
                || (!check && request.body() == "installer-opened")
            {
                let _ = proxy.send_event(());
            }
        })
        .build(&window)
        .context("未能打开界面，请安装或修复 Microsoft Edge WebView2 运行时。")?;
    let deadline = Instant::now() + Duration::from_secs(30);
    events.run(move |event, _, flow| {
        let _ = (&web, &window, &context);
        *flow = if check {
            ControlFlow::WaitUntil(deadline)
        } else {
            ControlFlow::Wait
        };
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => *flow = ControlFlow::Exit,
            Event::UserEvent(()) => {
                if check {
                    println!("UI ready");
                }
                *flow = ControlFlow::Exit;
            }
            _ if check && Instant::now() >= deadline => std::process::exit(3),
            _ => {}
        }
    })
}
