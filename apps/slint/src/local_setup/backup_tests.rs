use super::*;
use slint::platform::{
    Platform, PointerEventButton, WindowAdapter, WindowEvent,
    software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
};

struct Screen(Rc<MinimalSoftwareWindow>);
impl Platform for Screen {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
}

#[test]
fn recovery_is_reachable_before_login_and_review_can_return() {
    let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Screen(win.clone()))).unwrap();
    let ui = crate::platform::open().unwrap();
    ui.set_pairing(true);
    let setup = ui.global::<HostSetup>();
    setup.set_available(true);
    setup.set_restore_available(true);
    let actions = Rc::new(RefCell::new(Vec::new()));
    let sent = actions.clone();
    setup.on_launch(move |role| sent.borrow_mut().push(role.to_string()));
    let sent = actions.clone();
    setup.on_submit(move |answer| sent.borrow_mut().push(answer.to_string()));
    ui.show().unwrap();
    let draw = |name: &str, w: u32, h: u32| {
        win.set_size(slint::PhysicalSize::new(w, h));
        let mut pixels = vec![slint::Rgb8Pixel::default(); (w * h) as usize];
        for _ in 0..3 {
            slint::platform::update_timers_and_animations();
            win.draw_if_needed(|renderer| {
                renderer.render(&mut pixels, w as usize);
            });
        }
        if let Some(dir) = env::var_os("PA_TEST_BACKUP_SCREENS") {
            image::save_buffer(
                PathBuf::from(dir).join(format!("{name}.png")),
                bytemuck::cast_slice(&pixels),
                w,
                h,
                image::ColorType::Rgb8,
            )
            .unwrap();
        }
    };
    let click = |x: f32, y: f32| {
        let position = slint::LogicalPosition::new(x, y);
        let button = PointerEventButton::Left;
        win.dispatch_event(WindowEvent::PointerMoved { position });
        win.dispatch_event(WindowEvent::PointerPressed { position, button });
        win.dispatch_event(WindowEvent::PointerReleased { position, button });
    };
    draw("start", 800, 640);
    click(263., 409.);
    render(
        &ui,
        &json!({"kind":"choose","title":"备份与恢复",
            "body":"当前为原工作区\nD:\\个人助手\\本机\n\n仅支持同版。恢复到独立新目录，不覆盖当前内容。校验无需暂停。",
            "choices":["导出备份","校验备份","从备份恢复","切换工作区"]}),
    );
    draw("options", 390, 560);
    click(65., 367.);
    render(
        &ui,
        &json!({"kind":"choose","title":"核对恢复差异",
            "body":"副本含 1 个项目、1 个会话、2 份资料和附件、0 份文稿。\n\n会话锁定　副本独有 1，当前独有 1\n　副本 · 会话 8 → 原件 12\n　当前 · 会话 8 → 原件 11\n\n副本仅限本机，需重新登录和配对。返回可稍后继续核对。",
            "choices":["已核对，启用并启动副本"]}),
    );
    draw("review", 800, 640);
    click(208., 440.);
    assert_eq!(*actions.borrow(), ["restore", "3", "0"]);
}
