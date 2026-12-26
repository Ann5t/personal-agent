//! Render the actual dialogs on the software backend, without a user profile.
use slint::{
    ComponentHandle, Rgb8Pixel,
    platform::{
        Platform, PointerEventButton, WindowAdapter, WindowEvent,
        software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
    },
};
use std::rc::Rc;

slint::slint! {
    #[edition = "1.19"]
    import {Destination} from "src/relocate.slint";
    import {ProjectActions} from "src/project-actions.slint";
    import {Room} from "src/project.slint";
    import {Ink} from "src/transcript.slint";
    export component Confirmation inherits Window {
        default-font-family:Ink.face;
        callback submitted(string);
        public function open-room(token:string) {
            Ink.touch=true;
            dialog.erase(1,"光学实验稿","17",token,"几何光学实验记录");
        }
        public function open-project() {
            Ink.touch=true;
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

#[test]
fn deletion_buttons_send_the_exact_confirmed_revision() {
    let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Frame(win.clone()))).unwrap();
    let ui = Confirmation::new().unwrap();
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
        let button = px
            .iter()
            .enumerate()
            .filter(|(_, p)| p.r > 145 && p.r > p.g.saturating_add(70))
            .map(|(i, _)| i)
            .collect::<Vec<_>>();
        assert!(button.len() > 900, "{what} confirm control not visible");
        let point = button[button.len() / 2];
        tap(
            &win,
            (point % w as usize) as f32,
            (point / w as usize) as f32,
        );
        assert_eq!(sent.borrow().as_str(), expected, "{what}");
    }
    win.set_size(slint::PhysicalSize::new(320, 648));
    sent.borrow_mut().clear();
    ui.invoke_open_project();
    for page in ["project-menu", "project"] {
        let px = render(&win, 320, 648, page);
        let i = px
            .iter()
            .rposition(|p| p.r > 145 && p.r > p.g.saturating_add(70))
            .expect("delete action");
        assert!(sent.borrow().is_empty(), "requires a second confirmation");
        tap(&win, (i % 320) as f32, (i / 320) as f32);
    }
    assert_eq!(sent.borrow().as_str(), "project 4 purge:8");
}
