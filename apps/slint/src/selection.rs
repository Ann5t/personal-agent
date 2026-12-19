// Version-specific bridge: use Slint's own layout for UTF-8 hit testing.
// Never hold strong item-tree references across window callbacks.
use crate::{Pick, ReaderWindow};
use i_slint_core::{
    item_tree::{ItemRc, ParentItemTraversalMode},
    items::{Flickable, StyledTextItem},
    lengths::{LogicalPoint, ScaleFactor},
    platform::Clipboard,
    styled_text::get_raw_text,
    textlayout::sharedparley::byte_offset_under_cursor,
    window::WindowInner,
};
use slint::ComponentHandle;
use std::{cell::RefCell, ops::ControlFlow, rc::Rc};

fn text_nodes(parent: &ItemRc) -> Vec<ItemRc> {
    let mut items = vec![];
    parent.visit_descendants::<()>(|node| {
        if node.downcast::<StyledTextItem>().is_some() {
            items.push(node.clone());
        }
        ControlFlow::Continue(())
    });
    items
}
fn position(node: &ItemRc) -> LogicalPoint {
    node.map_to_window(node.geometry().origin)
}
fn panel(mut node: ItemRc) -> Option<ItemRc> {
    while let Some(next) = node.parent_item(ParentItemTraversalMode::StopAtPopups) {
        if next.downcast::<Flickable>().is_some() {
            return Some(next);
        }
        node = next;
    }
    None
}
fn raw(node: &ItemRc) -> String {
    get_raw_text(
        &node
            .downcast::<StyledTextItem>()
            .unwrap()
            .as_pin_ref()
            .text(),
    )
    .to_string()
}
fn select(node: &ItemRc, a: i32, b: i32) {
    let t = node.downcast::<StyledTextItem>().unwrap();
    let t = t.as_pin_ref();
    if a == b {
        if t.has_selection() {
            t.clear_selection();
        }
    } else {
        t.set_selection_offsets(a, b);
    }
}
fn hit(node: &ItemRc, pt: LogicalPoint, win: &slint::Window) -> usize {
    let scale = ScaleFactor::new(win.scale_factor());
    let item = node.downcast::<StyledTextItem>().unwrap();
    let area = node.geometry().size;
    let rel = pt - position(node).to_vector();
    let len = get_raw_text(&item.as_pin_ref().text()).len();
    if rel.y < 0. {
        return 0;
    }
    if rel.y >= area.height {
        return len;
    }
    if item.as_pin_ref().default_color().color().alpha() == 0 {
        return if rel.x < area.width / 2. { 0 } else { len };
    }
    byte_offset_under_cursor(scale, item.as_pin_ref(), node, area, rel * scale, win, None)
        .unwrap_or(0)
        .min(len)
}

// Invert the same hit test used for selection. Each prose run is one line;
// code blocks can contain several lines.
fn edge(node: &ItemRc, byte: usize, win: &slint::Window, trailing: bool) -> LogicalPoint {
    let origin = position(node);
    let size = node.geometry().size;
    if node
        .downcast::<StyledTextItem>()
        .unwrap()
        .as_pin_ref()
        .default_color()
        .color()
        .alpha()
        == 0
    {
        return LogicalPoint::new(
            origin.x + if trailing { size.width } else { 0. },
            origin.y + size.height / 2.,
        );
    }
    let offset = |x: f32, y: f32| hit(node, LogicalPoint::new(origin.x + x, origin.y + y), win);
    let (mut top, mut bottom) = (0., size.height);
    if size.height > 38. {
        let mut hi = bottom;
        while hi - top > 0.5 {
            let y = (hi + top) / 2.;
            if offset(size.width, y) < byte {
                top = y;
            } else {
                hi = y;
            }
        }
        let mut lo = top;
        while bottom - lo > 0.5 {
            let y = (lo + bottom) / 2.;
            if offset(0., y) <= byte {
                lo = y;
            } else {
                bottom = y;
            }
        }
    }
    let y = (top + bottom) / 2.;
    let (mut lo, mut hi) = (0., size.width);
    while hi - lo > 0.4 {
        let x = (lo + hi) / 2.;
        if offset(x, y) < byte {
            lo = x;
        } else {
            hi = x;
        }
    }
    let mut right = size.width;
    let mut left = hi;
    while right - left > 0.4 {
        let x = (left + right) / 2.;
        if offset(x, y) <= byte {
            left = x;
        } else {
            right = x;
        }
    }
    let x = if byte == 0 {
        0.
    } else if byte >= offset(size.width, y) {
        hi + 4.
    } else {
        (hi + left) / 2.
    };
    LogicalPoint::new(origin.x + x.min(size.width), origin.y + y)
}

#[derive(Default)]
struct Selection {
    edges: Option<(LogicalPoint, LogicalPoint)>,
    anchor: Option<(usize, usize)>,
    copied: String,
    focus: Option<(usize, usize)>,
}
impl Selection {
    fn change(
        &mut self,
        win: &slint::Window,
        x: f32,
        y: f32,
        begin: bool,
        adjust_start: bool,
        touch: bool,
    ) {
        let Some(root) = WindowInner::from_pub(win).window_item_rc() else {
            return;
        };
        let pt = LogicalPoint::new(x, y);
        let nodes = text_nodes(&root);
        let mut owner = None;
        if begin {
            self.anchor = None;
            self.focus = None;
            self.copied.clear();
            for node in &nodes {
                select(node, 0, 0);
            }
        }
        for node in &nodes {
            if node.is_visible() {
                owner = panel(node.clone());
                break;
            }
        }
        let Some(owner) = owner else { return };
        let mut blocks = text_nodes(&owner);
        blocks.sort_by_cached_key(|n| {
            let p = position(n);
            (p.y.round() as i32, p.x.round() as i32)
        });
        let Some((i, target)) = blocks.iter().enumerate().min_by_key(|(_, n)| {
            let local = pt - position(n).to_vector();
            let size = n.geometry().size;
            let dy = (local.y - local.y.clamp(0., size.height.max(0.))).abs();
            let dx = (local.x - local.x.clamp(0., size.width.max(0.))).abs();
            ((dy * 100.) as i32, (dx * 100.) as i32)
        }) else {
            return;
        };
        let mut end = (i, hit(target, pt, win));
        let atomic = touch
            && target
                .downcast::<StyledTextItem>()
                .unwrap()
                .as_pin_ref()
                .default_color()
                .color()
                .alpha()
                == 0;
        if atomic {
            let value = raw(target);
            end.1 = if begin || self.anchor.is_some_and(|a| a.0 > i) {
                value.len()
                    - value
                        .trim_start_matches(crate::flow::JOIN)
                        .trim_start_matches(' ')
                        .len()
            } else {
                value.trim_end_matches(' ').len()
            };
        }
        if begin {
            self.anchor = Some(end);
            return;
        }
        let Some(start) = self.anchor else { return };
        let fixed = if adjust_start {
            self.focus.unwrap_or(start)
        } else {
            start
        };
        if atomic && adjust_start {
            end.1 = 0;
        }
        if touch && end == fixed {
            if self.focus.is_some() {
                return;
            }
            let t = raw(target);
            if let Some(c) = t
                .get(end.1..)
                .and_then(|s| s.chars().next())
                .filter(|&c| c != '\n')
            {
                end.1 += c.len_utf8();
            } else if let Some((idx, _)) = t[..end.1].char_indices().next_back() {
                end.1 = idx;
            }
        }
        if adjust_start {
            self.anchor = Some(end);
        } else {
            self.focus = Some(end);
        }
        let (first, last) = (fixed.min(end), fixed.max(end));
        {
            let (Some(a), Some(b)) = (blocks.get(first.0), blocks.get(last.0)) else {
                return;
            };
            self.edges = Some((edge(a, first.1, win, false), edge(b, last.1, win, true)));
            if touch {
                self.anchor = Some(first);
                self.focus = Some(last);
            }
        }
        self.copied.clear();
        let mut prev = None;
        for (j, node) in blocks.iter().enumerate() {
            if !(first.0..=last.0).contains(&j) {
                select(node, 0, 0);
                continue;
            }
            let raw = raw(node);
            let a = if j == first.0 { first.1 } else { 0 };
            let b = if j == last.0 { last.1 } else { raw.len() };
            select(node, a as i32, b as i32);
            if let Some(part) = raw.get(a..b).filter(|s| !s.is_empty()) {
                let y = position(node).y.round() as i32;
                if !self.copied.is_empty() && !raw.starts_with(crate::flow::JOIN) {
                    self.copied.push(if prev == Some(y) { '\t' } else { '\n' });
                }
                self.copied
                    .push_str(part.trim_start_matches(crate::flow::JOIN));
                prev = Some(y);
            }
        }
    }
}
pub fn install(ui: &ReaderWindow) {
    let state = Rc::new(RefCell::new(Selection::default()));
    let weak = ui.as_weak();
    let pick = ui.global::<Pick>();
    let s = state.clone();
    let code_window = ui.as_weak();
    pick.on_copy_code(move |text| {
        if let Some(ui) = code_window.upgrade() {
            WindowInner::from_pub(ui.window())
                .context()
                .platform()
                .set_clipboard_text(&text, Clipboard::DefaultClipboard);
        }
    });
    pick.on_mark(move |x, y, begin| {
        if let Some(ui) = weak.upgrade() {
            let pick = ui.global::<Pick>();
            if begin {
                pick.set_source("".into());
                pick.set_py(y);
                pick.set_probe(pick.get_probe().wrapping_add(1));
                pick.set_adjust_start(false);
            }
            let mut sel = s.borrow_mut();
            sel.change(ui.window(), x, y, begin, pick.get_adjust_start(), ui.get_touch_mode());
            if let Some((a, b)) = sel.edges {
                pick.set_ax(a.x);
                pick.set_ay(a.y);
                pick.set_bx(b.x);
                pick.set_by(b.y);
                pick.set_origin_scroll(pick.get_scroll());
            }
            pick.set_snippet(sel.copied.as_str().into());
            pick.set_selected(!sel.copied.is_empty());
        }
    });
    let weak = ui.as_weak();
    let s = state.clone();
    pick.on_clear_range(move || {
        if let Some(ui) = weak.upgrade() {
            let pick = ui.global::<Pick>();
            pick.set_selected(false);
            pick.set_source("".into());
            pick.set_snippet("".into());
            pick.set_dragging(false);
            pick.set_adjust_start(false);
            *s.borrow_mut() = Selection::default();
            if let Some(root) = WindowInner::from_pub(ui.window()).window_item_rc() {
                for n in text_nodes(&root) {
                    select(&n, 0, 0);
                }
            }
        }
    });
    let weak = ui.as_weak();
    pick.on_copy_range(move || {
        let s = state.borrow();
        if let Some(ui) = weak.upgrade()
            && !s.copied.is_empty()
        {
            WindowInner::from_pub(ui.window())
                .context()
                .platform()
                .set_clipboard_text(&s.copied, Clipboard::DefaultClipboard);
        }
    });
}
