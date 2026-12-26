//! Render the actual dialogs on the software backend, without a user profile.
#![cfg(not(pa_mobile))]

use slint::{
    ComponentHandle, Rgb8Pixel,
    platform::{
        Platform, PointerEventButton, WindowAdapter, WindowEvent,
        software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
    },
};
use std::rc::Rc;

#[path = "../src/platform/fonts.rs"]
mod fonts;

slint::slint! {
    #[edition = "1.19"]
    import {Destination} from "src/relocate.slint";
    import {ProjectActions} from "src/project-actions.slint";
    import {Room} from "src/project.slint";
    import {Ink} from "src/transcript.slint";
    export component Confirmation inherits Window {
        in-out property<string> face <=> Ink.face;
        default-font-family:root.face;
        init => { Ink.mode=1; Ink.calm=true; Ink.touch=true; }
        callback submitted(string);
        public function open-room(token:string) {
            dialog.erase(1,"光学实验稿","17",token,"几何光学实验记录");
        }
        public function open-project() {
            project.open({project:4,folder:"trash",title:"实验",chat-count:2,stamp:8});
        }
        dialog:=Destination {
            width:root.width;height:root.height;allowed:true;
            act(op,id,arg)=>{root.submitted(op+" "+id+" "+arg);}
        }
        project:=ProjectActions {
            width:root.width;height:root.height;allowed:true;
            act(id,arg)=>{root.submitted("project "+id+" "+arg);}
        }
    }
}

struct Frame(Rc<MinimalSoftwareWindow>);
impl Platform for Frame {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
}

fn tap(win: &MinimalSoftwareWindow, x: f32, y: f32) {
    let position = slint::LogicalPosition::new(x, y);
    let button = PointerEventButton::Left;
    win.dispatch_event(WindowEvent::PointerMoved { position });
    win.dispatch_event(WindowEvent::PointerPressed { position, button });
    win.dispatch_event(WindowEvent::PointerReleased { position, button });
}

fn render(win: &MinimalSoftwareWindow, width: usize, height: usize, name: &str) -> Vec<Rgb8Pixel> {
    let mut pixels = vec![Rgb8Pixel::default(); width * height];
    for _ in 0..3 {
        slint::platform::update_timers_and_animations();
        win.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, width);
        });
    }
    if let Some(dir) = std::env::var_os("PA_DOCUMENT_FRAMES") {
        let file = std::fs::File::create(std::path::PathBuf::from(dir).join(format!("{name}.png")))
            .unwrap();
        let mut enc = png::Encoder::new(file, width as u32, height as u32);
        enc.set_color(png::ColorType::Rgb);
        let data = pixels
            .iter()
            .flat_map(|p| [p.r, p.g, p.b])
            .collect::<Vec<_>>();
        enc.write_header().unwrap().write_image_data(&data).unwrap();
    }
    pixels
}

fn tap_delete(
    win: &MinimalSoftwareWindow,
    px: &[Rgb8Pixel],
    width: usize,
    page: &str,
    filled: bool,
) {
    let red = |p: &Rgb8Pixel| p.r > 145 && p.r > p.g.saturating_add(70);
    let marks: Vec<_> = px
        .iter()
        .enumerate()
        .filter_map(|(i, p)| red(p).then_some(i))
        .collect();
    assert!(!marks.is_empty(), "{page}: missing delete action");
    let top = marks[0] / width;
    let bottom = marks[marks.len() - 1] / width;
    let left = marks.iter().map(|i| i % width).min().unwrap();
    let right = marks.iter().map(|i| i % width).max().unwrap();

    // With no CJK face the digits and icons still render. Require sustained
    // dark strokes above the action, including on the short, title-less dialog.
    let ink = px[..top * width]
        .iter()
        .filter(|p| p.r.max(p.g).max(p.b) < 160)
        .count();
    assert!(
        ink > if page == "project-menu" { 400 } else { 1200 },
        "{page}: missing Chinese text"
    );

    // A solid red rectangle or a trash icon and ellipsis alone are not labels.
    let rows = if filled {
        assert!(
            marks.len() > 900 && bottom - top >= 32,
            "{page}: clipped confirm control"
        );
        top + 8..=bottom - 8
    } else {
        top..=bottom
    };
    let columns = (left..=right)
        .filter(|&x| {
            rows.clone().any(|y| {
                let p = &px[y * width + x];
                if filled {
                    p.r.min(p.g).min(p.b) > 200
                } else {
                    red(p)
                }
            })
        })
        .count();
    assert!(columns >= 30, "{page}: missing delete label");
    tap(win, (left + right) as f32 / 2., (top + bottom) as f32 / 2.);
}

#[test]
fn deletion_buttons_send_the_exact_confirmed_revision() {
    #[cfg(any(pa_linux_face, target_env = "ohos"))]
    fonts::prepare().unwrap();
    let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Frame(win.clone()))).unwrap();
    let ui = Confirmation::new().unwrap();
    ui.set_face(fonts::test_face(win.as_ref()).into());
    let sent = Rc::new(std::cell::RefCell::new(String::new()));
    let out = sent.clone();
    ui.on_submitted(move |arg| *out.borrow_mut() = arg.to_string());
    ui.show().unwrap();
    for (what, token, w, h, expected) in [
        ("chat", "", 320, 648, "purge 1 17"),
        ("saved", "6:3", 320, 648, "purge 1 17:6:3"),
        ("short", "6:3", 550, 196, "purge 1 17:6:3"),
    ] {
        sent.borrow_mut().clear();
        win.set_size(slint::PhysicalSize::new(w, h));
        ui.invoke_open_room(token.into());
        let px = render(&win, w as usize, h as usize, what);
        assert!(
            sent.borrow().is_empty(),
            "{what}: submitted before confirmation"
        );
        tap_delete(&win, &px, w as usize, what, true);
        assert_eq!(sent.borrow().as_str(), expected, "{what}");
    }
    win.set_size(slint::PhysicalSize::new(320, 648));
    sent.borrow_mut().clear();
    ui.invoke_open_project();
    for page in ["project-menu", "project"] {
        let px = render(&win, 320, 648, page);
        assert!(sent.borrow().is_empty(), "requires a second confirmation");
        tap_delete(&win, &px, 320, page, false);
    }
    assert_eq!(sent.borrow().as_str(), "project 4 purge:8");
}
