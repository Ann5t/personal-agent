//! Intersect an occupied vertical span with each edge. Units here are Slint
//! logical pixels. The host has already dealt with *rectangular* system bars.
use crate::ScreenEdge;

/// Both offsets measure distance from the edge of the usable pane.
/// Corners are evaluated after subtracting the radius of a rounded control:
/// the leftmost point of the pill is not at its bottom edge.
pub fn rounded_clearance(
    mut side: ScreenEdge,
    start: f32,
    end: f32,
    height: f32,
    radius: f32,
) -> f32 {
    let radius = radius.max(0.).min((height - start - end).max(0.) / 2.);
    side.upper = (side.upper - radius).max(0.);
    side.lower = (side.lower - radius).max(0.);
    clearance(side, start, end, height)
}

/// A cutout behind the keyboard, or below a short toolbar, costs it nothing.
pub fn clearance(side: ScreenEdge, start: f32, end: f32, height: f32) -> f32 {
    let top = start.max(0.);
    let bottom = end.max(0.);
    if height <= top + bottom {
        return 0.;
    }
    let arc = |radius: f32, inset: f32| {
        // x at the intersection with the reported quarter circle.
        let y = (radius - inset).clamp(0., radius.max(0.));
        (radius - (radius * radius - y * y).max(0.).sqrt() - side.horizontal).max(0.)
    };
    let guard = arc(side.upper, side.top + top).max(arc(side.lower, side.bottom + bottom));
    if side.cut_start < height - bottom && (side.cut_end <= side.cut_start || side.cut_end > top) {
        guard.max(side.depth)
    } else {
        guard
    }
}

#[derive(Default, Debug, Copy, Clone, PartialEq)]
#[cfg(any(pa_mobile, test))]
pub struct Sides {
    pub left: f32,
    pub right: f32,
}

#[cfg(any(pa_mobile, test))]
fn profiles(raw: [i32; super::geometry::INPUTS], scale: f32, sides: Sides) -> [ScreenEdge; 2] {
    let insets = super::geometry::resolve(raw);
    let taken = |i: usize| raw[16 + i].max(0).saturating_add(insets[i]) as f32 / scale;
    let positive = |x: f32| if x.is_finite() { x.max(0.) / scale } else { 0. };
    let edge = |right: bool, depth: f32| {
        let i = usize::from(right);
        ScreenEdge {
            upper: positive(raw[20 + i] as f32),
            lower: positive(raw[23 - i] as f32),
            top: taken(1),
            bottom: taken(3),
            horizontal: taken(i * 2),
            depth: positive(depth),
            cut_start: positive(raw[24 + i] as f32) - taken(1),
            cut_end: positive(raw[29 + i] as f32) - taken(1),
        }
    };
    [edge(false, sides.left), edge(true, sides.right)]
}

#[cfg(pa_mobile)]
pub fn apply(ui: &crate::Chat, raw: [i32; super::geometry::INPUTS], scale: f32, sides: Sides) {
    let [left, right] = profiles(raw, scale, sides);
    let placement = super::geometry::placement(raw);
    let top = placement.top as f32 / scale;
    let bottom = placement.bottom as f32 / scale;
    if ui.get_under_top() != top {
        ui.set_under_top(top);
    }
    if ui.get_under_bottom() != bottom {
        ui.set_under_bottom(bottom);
    }
    if ui.get_keyboard_resized() != placement.keyboard {
        ui.set_keyboard_resized(placement.keyboard);
    }
    if ui.get_window_orientation() != raw[27] {
        ui.set_window_orientation(raw[27]);
    }
    if ui.get_display_left() != left {
        ui.set_display_left(left);
    }
    if ui.get_display_right() != right {
        ui.set_display_right(right);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::geometry::{INPUTS, resolve};
    #[test]
    fn side_hole_is_local_to_its_vertical_band() {
        let mut raw = [0; INPUTS];
        raw[4] = 120;
        raw[24] = 300;
        raw[29] = 430;
        raw[16] = 15;
        raw[1] = 60;
        let [_, _, _, _, l, r] = resolve(raw);
        let [a, b] = profiles(
            raw,
            3.,
            Sides {
                left: l as f32,
                right: r as f32,
            },
        );
        assert_eq!(clearance(a.clone(), 0., 220., 300.), 0.); // top ends at 80
        assert_eq!(clearance(a.clone(), 0., 219., 300.), 35.);
        assert_eq!(clearance(a.clone(), 100., 120., 300.), 35.);
        assert_eq!(clearance(a, 140., 0., 300.), 0.);
        assert_eq!(clearance(b, 50., 50., 300.), 0.);
    }
    #[test]
    fn corners_affect_the_ends_only() {
        let mut raw = [0; INPUTS];
        raw[20..24].fill(96);
        raw[19] = 180;
        let [side, _] = profiles(raw, 2., Sides::default());
        assert_eq!(clearance(side.clone(), 0., 200., 300.), 48.);
        assert_eq!(clearance(side.clone(), 48., 0., 300.), 0.);
        assert_eq!(clearance(side.clone(), 90., 150., 300.), 0.);
        for top in 0..=48 {
            let y = top as f32;
            let x = clearance(side.clone(), y, 0., 300.);
            assert!(((48. - x).powi(2) + (48. - y).powi(2) - 48f32.powi(2)).abs() < 0.001);
        }
    }
    #[test]
    fn curved_dock_can_use_the_space_that_its_corners_leave_empty() {
        let side = ScreenEdge {
            lower: 44.,
            ..Default::default()
        };
        let x = rounded_clearance(side.clone(), 100., 6., 160., 22.);
        assert!(x < clearance(side.clone(), 100., 6., 160.));
        assert!(((22. - x).hypot(22. - 6.) - 22.).abs() < 0.001);
        let hole = ScreenEdge {
            depth: 31.,
            cut_start: 120.,
            cut_end: 135.,
            ..side
        };
        assert_eq!(rounded_clearance(hole, 100., 6., 160., 22.), 31.);
    }
    #[test]
    fn no_cutout_no_extra_space_and_missing_position_is_conservative() {
        let zero = ScreenEdge::default();
        assert_eq!(clearance(zero, 0., 0., 402.), 0.);
        let unknown = ScreenEdge {
            depth: 11.,
            ..Default::default()
        };
        assert_eq!(clearance(unknown, 100., 20., 330.), 11.);
    }
}
