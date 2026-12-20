//! Logical coordinates in the same space as Chat. The host translates its
//! gesture recognizer into these operations; selection lives only in Slint.
use super::surface::PHONE;
use crate::{Pick, WindowDesk};
use slint::{
    ComponentHandle,
    platform::{PointerEventButton, WindowEvent},
};
thread_local! {static GRIP:std::cell::Cell<Option<slint::LogicalPosition>>=const{std::cell::Cell::new(None)};}
thread_local! {static DOWN:std::cell::Cell<(f32,f32)>=const{std::cell::Cell::new((0.,0.))};}
pub fn down(x: f32, y: f32) -> u8 {
    // Some hosts can lose the end of a gesture on rotation or focus loss.
    if GRIP.get().is_some() {
        input(10, 0., 0.);
    }
    DOWN.set((x, y));
    PHONE.with(|cell| {
        let state = cell.borrow();
        let Some(p) = state.as_ref() else { return 0 };
        if p.ui.invoke_drag_window(x, y) {
            let position = slint::LogicalPosition::new(x, y);
            GRIP.set(Some(position));
            p.win.dispatch_event(WindowEvent::PointerMoved { position });
            p.win.dispatch_event(WindowEvent::PointerPressed {
                position,
                button: PointerEventButton::Left,
            });
            p.win.request_redraw();
            return 1;
        }
        let pick = p.ui.global::<Pick>();
        if !pick.get_selected() || !p.ui.invoke_in_chat(x, y) || p.ui.invoke_in_tools(x, y) {
            return 0;
        }
        let a = (x - pick.get_ax() + 5.).hypot(y - pick.get_top_y() + 17.);
        let b = (x - pick.get_bx() - 5.).hypot(y - pick.get_bottom_y() - 17.);
        if a.min(b) > 21. {
            return 0;
        }
        pick.set_adjust_start(a < b);
        pick.set_dragging(true);
        1
    })
}

pub fn input(kind: i32, x: f32, y: f32) {
    PHONE.with(|cell| {
        let mut cell = cell.borrow_mut();
        let Some(p) = cell.as_mut() else { return };
        let ui = &p.ui;
        let pick = ui.global::<Pick>();
        let position = slint::LogicalPosition::new(x, y);
        let button = PointerEventButton::Left;
        if let Some(last) = GRIP.get() {
            if kind == 4 || kind == 5 {
                GRIP.set(Some(position));
                p.win.dispatch_event(WindowEvent::PointerMoved { position });
            } else if matches!(kind, 6 | 10) {
                GRIP.set(None);
                // Release Slint's pointer capture on cancel without clicking a live
                // remote window or committing a half-finished selection.
                ui.global::<WindowDesk>().set_cancelled(kind == 10);
                p.win.dispatch_event(WindowEvent::PointerReleased {
                    position: last,
                    button,
                });
                ui.global::<WindowDesk>().set_cancelled(false);
            }
            p.win.request_redraw();
            return;
        }
        match kind {
            0 if pick.get_selected() && !ui.invoke_in_tools(x, y) => {
                if !ui.invoke_in_chat(x, y)
                    || y < pick.get_top_y() - 12.
                    || y > pick.get_bottom_y() + 12.
                    || ((y - pick.get_top_y()).abs() < 12. && x < pick.get_ax())
                    || ((y - pick.get_bottom_y()).abs() < 12. && x > pick.get_bx())
                {
                    pick.invoke_clear_range();
                }
            }
            0 => {
                p.win
                    .dispatch_event(WindowEvent::PointerPressed { position, button });
                p.win
                    .dispatch_event(WindowEvent::PointerReleased { position, button });
            }
            1 => {
                let (x0, y0) = DOWN.get();
                p.win.dispatch_event(WindowEvent::PointerScrolled {
                    position: slint::LogicalPosition::new(x0, y0),
                    delta_x: 0.,
                    delta_y: y,
                });
            }
            2 => {
                pick.set_slide_y(y);
                pick.set_slide_x(pick.get_slide_x() + x);
            }
            3 if ui.invoke_drag_handle(x, y) => {
                GRIP.set(Some(position));
                p.win
                    .dispatch_event(WindowEvent::PointerPressed { position, button });
            }
            3 => {
                if ui.invoke_in_chat(x, y) {
                    pick.invoke_mark(x, y, true);
                    pick.invoke_mark(x, y, false);
                    pick.set_px(x);
                    pick.set_py(y);
                    pick.set_dragging(true);
                }
            }
            4 | 5 if pick.get_dragging() => {
                let y = if kind == 4 {
                    y
                } else if pick.get_adjust_start() {
                    y + 17.
                } else {
                    y - 17.
                };
                pick.set_px(x);
                pick.set_py(y);
                pick.invoke_mark(x, y, false);
            }
            6 | 10 => pick.set_dragging(false),

            _ => (),
        }
        p.win.request_redraw();
    });
}
