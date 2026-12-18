//! Shared embedded Slint runtime. Both adapters submit a borrowed RGBA surface;
//! they never own a second chat model, document layout or editor.
use super::viewport::{self, Sides};
use crate::Chat;
use slint::{
    ComponentHandle,
    platform::{
        self, WindowAdapter, WindowEvent,
        software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType},
    },
};
use std::{cell::RefCell, rc::Rc};

pub(crate) struct Host(pub Rc<MinimalSoftwareWindow>);
impl platform::Platform for Host {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
    fn set_clipboard_text(&self, text: &str, _: platform::Clipboard) {
        COPY.set(text.to_owned());
    }
}

pub struct Phone {
    pub win: Rc<MinimalSoftwareWindow>,
    pub ui: Chat,
    _timer: slint::Timer,
}
thread_local! {
    // Geometry notifications and paint run on the same UI thread. Use
    // the actual window orientation, not a viewport shortened by the IME.
    static METRICS:std::cell::Cell<[i32;super::geometry::INPUTS]>=const{std::cell::Cell::new([0;super::geometry::INPUTS])};
    pub static PHONE:RefCell<Option<Phone>>=const{RefCell::new(None)};
    pub static COPY:RefCell<String>=const{RefCell::new(String::new())};
}

pub fn resolve_metrics(raw: [i32; super::geometry::INPUTS]) -> [i32; super::geometry::OUTPUTS] {
    METRICS.set(raw);
    super::geometry::placement(raw).host
}
pub fn init() -> Result<Phone, slint::PlatformError> {
    #[cfg(target_env = "ohos")]
    super::fonts::prepare()?;
    let win = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
    platform::set_platform(Box::new(Host(win.clone())))
        .map_err(slint::PlatformError::SetPlatformError)?;
    let ui = super::open()?;
    if let Some(bytes) = super::fonts::data() {
        win.renderer()
            .register_font_from_memory(bytes)
            .map_err(|_| slint::PlatformError::Other("无法注册字体".into()))?;
    }
    let timer = crate::install_chat(&ui);
    ui.show()?;
    Ok(Phone {
        win,
        ui,
        _timer: timer,
    })
}

pub struct Frame {
    pub size: slint::PhysicalSize,
    pub scale: f32,
    pub sides: Sides,
    /// In pixels, including any native row alignment.
    pub stride: usize,
    /// True when the host replaced its backing store, even at the same size.
    pub fresh: bool,
}
impl Frame {
    pub fn present(&self, out: &mut [u8]) -> bool {
        let Self {
            size,
            scale,
            sides,
            stride,
            fresh,
        } = *self;
        if size.width == 0
            || size.height == 0
            || stride < size.width as usize
            || !scale.is_finite()
            || scale <= 0.
            || stride
                .checked_mul(size.height as usize)
                .and_then(|n| n.checked_mul(4))
                != Some(out.len())
        {
            return false;
        }
        PHONE.with_borrow_mut(|slot| {
            if slot.is_none() {
                *slot = init().ok();
            }
            let Some(p) = slot else { return false };
            viewport::apply(&p.ui, METRICS.get(), scale, sides);
            let scaled = p.win.scale_factor() != scale;
            let resized = p.win.size() != size;
            if scaled {
                p.win.dispatch_event(WindowEvent::ScaleFactorChanged {
                    scale_factor: scale,
                });
            }
            if scaled || resized {
                p.win.set_size(size);
            }
            if fresh || scaled || resized {
                p.win.request_redraw();
            }
            platform::update_timers_and_animations();
            p.win.draw_if_needed(|renderer| {
                renderer.set_repaint_buffer_type(if fresh || resized || scaled {
                    RepaintBufferType::NewBuffer
                } else {
                    RepaintBufferType::ReusedBuffer
                });
                let pixels: &mut [PremultipliedRgbaColor] = bytemuck::cast_slice_mut(out);
                renderer.render(pixels, stride);
            })
        })
    }
}
pub fn input_text(s: String) {
    PHONE.with_borrow(|state| {
        let Some(p) = state else { return };
        let text: slint::SharedString = match s.as_str() {
            "\u{8}" => slint::platform::Key::Backspace.into(),
            "\n" => slint::platform::Key::Return.into(),
            _ => s.into(),
        };
        p.win
            .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        p.win.dispatch_event(WindowEvent::KeyReleased { text });
    });
}
pub fn keyboard_at(x: f32, y: f32) -> i32 {
    PHONE.with_borrow(|state| state.as_ref().map_or(0, |p| p.ui.invoke_keyboard_at(x, y)))
}
pub fn back() -> bool {
    PHONE.with_borrow(|state| state.as_ref().is_some_and(|p| p.ui.invoke_back()))
}
