#![cfg(target_os = "android")]
// Offline Android reading experiment. The View owns the direct pixel buffer.
// All calls are made synchronously on the Android UI thread.
use jni_sys::{JNIEnv, jobject, jstring};
use slint::{
    ComponentHandle,
    platform::{
        self, PointerEventButton, WindowEvent,
        software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
    },
};
use std::cell::RefCell;
include!("reader.rs");

struct Host(Rc<MinimalSoftwareWindow>);
impl platform::Platform for Host {
    fn create_window_adapter(
        &self,
    ) -> Result<Rc<dyn platform::WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
    fn set_clipboard_text(&self, s: &str, _: platform::Clipboard) {
        COPY.with(|v| *v.borrow_mut() = s.to_owned());
    }
}

#[path="../../../apps/slint/src/platform/geometry.rs"]
mod geometry;
use geometry::resolve as resolve_metrics;
include!("../../../apps/slint/src/platform/android/frame.rs");
fn present(w:u32,h:u32,scale:f32,left:f32,right:f32,_fresh:bool,out:&mut[u8])->bool{
    PHONE.with_borrow_mut(|cell|{
        if cell.is_none(){ *cell=init().ok(); }
        let Some(p)=cell else{return false};
        insets(&p.ui,left/scale,right/scale);
        let size=slint::PhysicalSize::new(w,h);
        if p.win.size()!=size||p.win.scale_factor()!=scale {
            p.win.dispatch_event(WindowEvent::ScaleFactorChanged{scale_factor:scale});
            p.win.set_size(size);
            p.pixels.resize(out.len()/4,slint::Rgb8Pixel::default());
        }
        platform::update_timers_and_animations();
        p.win.draw_if_needed(|r|{
            r.render(&mut p.pixels,w as usize);
            for(pixel,rgba) in p.pixels.iter().zip(out.chunks_exact_mut(4)){
                rgba.copy_from_slice(&[pixel.r,pixel.g,pixel.b,255]);
            }
        })
    })
}

fn insets(ui: &Lab, left: f32, right: f32) {
    if ui.get_safe_left() != left {
        ui.set_safe_left(left);
    }
    if ui.get_safe_right() != right {
        ui.set_safe_right(right);
    }
}
struct Phone {
    win: Rc<MinimalSoftwareWindow>,
    ui: Lab,
    pixels: Vec<slint::Rgb8Pixel>,
}
thread_local! {
 static PHONE:RefCell<Option<Phone>>=const{RefCell::new(None)};
 static COPY:RefCell<String>=const{RefCell::new(String::new())};
}
static CHINESE: &[u8] = include_bytes!(env!("READING_FONT"));
fn init() -> Result<Phone, slint::PlatformError> {
    let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    platform::set_platform(Box::new(Host(win.clone()))).unwrap();
    use slint::platform::WindowAdapter;

    let ui = Lab::new()?;
    // Slint binds the renderer to its context when the component is created.
    if win.renderer().register_font_from_memory(CHINESE).is_err() {
        return Err(slint::PlatformError::Other("Missing font context".into()));
    }
    ui.set_face("Noto Sans SC".into());
    install_flow(&ui);
    selection::install(&ui);
    ui.set_touch_mode(true);
    ui.set_splash(false);
    let mut rows = parse(include_str!("lesson.md"));
    rows.extend(parse(include_str!("mixed.md")));
    ui.set_rows(turns(rows));
    ui.set_sample(Rc::new(VecModel::from(parse(include_str!("sample.md")))).into());
    ui.show()?;
    Ok(Phone {
        win,
        ui,
        pixels: vec![],
    })
}

#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_Reader_onFocusPoint(
    _: *mut JNIEnv,
    _: jobject,
    x: f32,
    y: f32,
) -> u8 {
    PHONE.with(|c| {
        c.borrow()
            .as_ref()
            .is_some_and(|p| p.ui.invoke_hits_focus(x, y))
    }) as u8
}

#[unsafe(no_mangle)]
extern "system" fn Java_lab_pa_Reader_input(_: *mut JNIEnv, _: jobject, kind: i32, x: f32, y: f32) {
    PHONE.with(|cell| {
        let mut cell = cell.borrow_mut();
        let Some(p) = cell.as_mut() else { return };
        let ui = &p.ui;
        let pick = ui.global::<Pick>();
        let position = slint::LogicalPosition::new(x, y);
        let button = PointerEventButton::Left;
        match kind {
            0 if pick.get_selected() && y >= ui.invoke_bar_height() => {
                pick.invoke_mark(x, y, false)
            }
            0 => {
                p.win
                    .dispatch_event(WindowEvent::PointerPressed { position, button });
                p.win
                    .dispatch_event(WindowEvent::PointerReleased { position, button });
            }
            1 => ui.invoke_slide(y),
            2 => {
                pick.set_slide_y(y);
                pick.set_slide_x(pick.get_slide_x() + x);
            }
            3 => {
                if y >= ui.invoke_bar_height() && !ui.get_controls() {
                    if !pick.get_selected() {
                        pick.invoke_mark(x, y, true);
                    }
                    pick.invoke_mark(x, y, false);
                    pick.set_px(x);
                    pick.set_py(y);
                    pick.set_dragging(true);
                }
            }
            4 if pick.get_dragging() => {
                pick.set_px(x);
                pick.set_py(y);
                pick.invoke_mark(x, y, false);
            }
            6 => pick.set_dragging(false),
            5 => ui.invoke_shift_focus(x),
            _ => (),
        }
        p.win.request_redraw();
    });
}
