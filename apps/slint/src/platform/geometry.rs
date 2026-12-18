//! OS-independent layout of the drawable rectangle. All measurements, including
//! the host's already consumed space, are physical pixels relative to the window.
//! Input order: bars, cutout, waterfall, IME, consumed (each L,T,R,B), then
//! corner radii clockwise from top left, side cutout tops and
//! the height of a logical unit in thousandths of a pixel, and window
//! orientation (0 unknown, 1 portrait, 2 landscape), window height (0 unknown), and the two side cutout ends.
//! Output: padding L,T,R,B and remaining
//! horizontal content insets. Controls outside a side cutout can use the gutter.
pub const INPUTS: usize = 31;
pub const OUTPUTS: usize = 6;
pub fn resolve(raw: [i32; INPUTS]) -> [i32; OUTPUTS] {
    let raw = raw.map(|x| x.max(0));
    let bars = &raw[0..4];
    let cut = &raw[4..8];
    let curve = &raw[8..12];
    let ime = &raw[12..16];
    let consumed = &raw[16..20];
    // Only rectangular exclusions belong to the entire surface. Round
    // corners and side cutouts are evaluated per occupied span in viewport.
    let edge = |i: usize| bars[i].max(curve[i]).max(ime[i]).max(consumed[i]);
    let (left, top, right, bottom) = (edge(0), edge(1).max(cut[1]), edge(2), edge(3).max(cut[3]));
    let visible_end = raw[28].saturating_sub(bottom);
    let side = |depth: i32, upper: i32, lower: i32, inset: i32| {
        if (visible_end > 0 && upper >= visible_end) || (lower > upper && lower <= top) {
            0
        } else {
            (depth - inset).max(0)
        }
    };
    [
        left - consumed[0],
        top - consumed[1],
        right - consumed[2],
        bottom - consumed[3],
        side(cut[0], raw[24], raw[29], left),
        side(cut[2], raw[25], raw[30], right),
    ]
}
/// Interactions fit inside the visible bands, but the application paints
/// behind the system bars. Only the keyboard (and any area that the host
/// already resized away) consumes vertical surface pixels.
#[derive(Debug, PartialEq)]
pub struct Placement {
    pub host: [i32; OUTPUTS],
    pub top: i32,
    pub bottom: i32,
    pub keyboard: bool,
}

pub fn placement(raw: [i32; INPUTS]) -> Placement {
    let mut host = resolve(raw);
    let bar = raw[3].max(raw[7]).max(raw[11]).max(0);
    let key = raw[15].max(raw[19]);
    // Some hosts only deliver the new root size. One physical pixel of
    // rounding between the root and the window is not a keyboard.
    let keyboard = raw[15] > bar || key > bar.saturating_add(1);
    let top = std::mem::take(&mut host[1]);
    let bottom = if keyboard {
        0
    } else {
        std::mem::take(&mut host[3])
    };
    Placement {
        host,
        top,
        bottom,
        keyboard,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn system_bars_only_inset_controls_even_when_the_host_consumes_part() {
        let mut raw = [0; INPUTS];
        assert_eq!(placement(raw).host, [0; OUTPUTS]);
        raw[1] = 76;
        raw[3] = 46;
        raw[5] = 82;
        for used in [0, 9, 46] {
            raw[17] = used;
            raw[19] = used;
            let p = placement(raw);
            assert_eq!(p.host, [0; OUTPUTS]);
            assert_eq!(p.top + used, 82);
            assert_eq!(p.bottom + used, 46);
            assert!(!p.keyboard);
        }
        raw[19] = 47;
        assert!(!placement(raw).keyboard);
    }
    #[test]
    fn keyboard_replaces_navigation_inset_in_overlay_and_resize_modes() {
        let mut raw = [0; INPUTS];
        raw[3] = 75;
        for (reported, used) in [(610, 0), (610, 75), (0, 610), (610, 610)] {
            raw[15] = reported;
            raw[19] = used;
            let p = placement(raw);
            assert!(p.keyboard);
            assert_eq!(p.bottom, 0);
            assert_eq!(p.host[3] + used, 610);
        }
        raw[15] = 0;
        raw[19] = 0;
        assert_eq!(placement(raw).bottom, 75);
    }
    #[test]
    fn resized_and_overlay_hosts_agree() {
        let mut raw = [0; INPUTS];
        raw[1] = 80;
        raw[3] = 42;
        raw[15] = 750;
        assert_eq!(resolve(raw), [0, 80, 0, 750, 0, 0]);
        raw[17] = 80;
        raw[19] = 750;
        assert_eq!(resolve(raw), [0; 6]);
        raw[19] = 42;
        assert_eq!(resolve(raw)[3], 708);
    }
    #[test]
    fn rotation_swaps_residual_cutout_not_both_margins() {
        let mut raw = [0; INPUTS];
        assert_eq!(resolve(raw), [0; 6]);
        raw[4] = 120;
        raw[8] = 28;
        raw[16] = 13;
        raw[24] = 300;
        raw[25] = 300;
        raw[26] = 3000;
        assert_eq!(resolve(raw), [15, 0, 0, 0, 92, 0]);
        raw.swap(4, 6);
        raw.swap(8, 10);
        raw.swap(16, 18);
        assert_eq!(resolve(raw), [0, 0, 15, 0, 0, 92]);
    }
    #[test]
    fn keyboard_and_resized_host_hide_only_disjoint_cutouts() {
        let mut raw = [0; INPUTS];
        raw[28] = 1060;
        raw[27] = 2;
        raw[26] = 2350;
        raw[4] = 93;
        raw[24] = 400;
        assert_eq!(resolve(raw)[4], 93);
        raw[15] = 660;
        assert_eq!(resolve(raw), [0, 0, 0, 660, 0, 0]);
        raw[15] = 0;
        raw[19] = 660;
        assert_eq!(resolve(raw), [0; 6]);
        raw[19] -= 1;
        assert_eq!(resolve(raw)[4], 93);
        raw[24] = 0;
        assert_eq!(resolve(raw)[4], 93);
        raw[24] = 400;
        raw[28] = 0;
        assert_eq!(resolve(raw)[4], 93);
    }
    #[test]
    fn clipped_or_inconsistent_window_never_creates_a_negative_inset() {
        let mut raw = [0; INPUTS];
        raw[16] = -100;
        raw[18] = -550;
        raw[11] = -50;
        assert_eq!(resolve(raw), [0; 6]);
        raw[20..24].fill(95);
        assert_eq!(resolve(raw), [0; 6]);
        raw[17] = 118;
        raw[6] = 37;
        raw[25] = 6;
        raw[30] = 114;
        assert_eq!(resolve(raw), [0; 6]);
    }
}
