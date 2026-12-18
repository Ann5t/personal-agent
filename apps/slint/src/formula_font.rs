//! The math renderer can discover desktop fonts. On mobile the paragraph
//! face lives in the application or platform adapter, outside that lookup.
//! Keep math layout in RaTeX and draw only its missing wide glyphs here.
use ab_glyph::{Font, FontRef, VariableFont, point};
use ratex_font::FontId;
use ratex_layout::FallbackGlyphMetrics;
use ratex_types::{Color, DisplayItem, DisplayList};
use std::{collections::HashMap, sync::OnceLock};

pub(super) fn face(data: &'static [u8]) -> Option<&'static FontRef<'static>> {
    static FACE: OnceLock<Option<FontRef<'static>>> = OnceLock::new();
    FACE.get_or_init(|| {
        let mut font = FontRef::try_from_slice(data).ok()?;
        font.set_variation(b"wght", 400.);
        Some(font)
    })
    .as_ref()
}

pub(super) struct Letter {
    x: f32,
    y: f32,
    scale: f32,
    ch: char,
    color: Color,
}

fn metric(font: &FontRef<'_>, ch: char) -> Option<FallbackGlyphMetrics> {
    let id = font.glyph_id(ch);
    if id.0 == 0 {
        return None;
    }
    let upem = font.units_per_em()?;
    // ab_glyph uses font coordinates (y up) until an outline is scaled.
    let bounds = font.outline(id)?.bounds;
    Some(FallbackGlyphMetrics {
        width: (font.h_advance_unscaled(id) / upem) as f64,
        height: (bounds.min.y.max(0.) / upem) as f64,
        depth: ((-bounds.max.y).max(0.) / upem) as f64,
    })
}

pub(super) fn layout(
    tree: &[ratex_parser::ParseNode],
    src: &str,
    font: Option<&FontRef<'_>>,
) -> Option<(DisplayList, Vec<Letter>)> {
    let mut metrics = HashMap::new();
    if let Some(face) = font {
        for ch in src.chars().filter(|c| !c.is_ascii()) {
            if let std::collections::hash_map::Entry::Vacant(entry) = metrics.entry(ch)
                && let Some(value) = metric(face, ch)
            {
                entry.insert(value);
            }
        }
    }
    let metrics = std::sync::Arc::new(metrics);
    let layout = if metrics.is_empty() {
        ratex_layout::layout(tree, &Default::default())
    } else {
        ratex_layout::layout_with_fallback_metrics(tree, &Default::default(), metrics.clone())
    };
    ratex_layout::validate_layout(&layout).ok()?;
    let mut display = ratex_layout::to_display_list(&layout);
    let mut glyphs = Vec::new();
    if !metrics.is_empty() {
        display.items.retain(|item| {
            if let DisplayItem::GlyphPath {
                x,
                y,
                scale,
                font,
                char_code,
                color,
            } = item
                && matches!(
                    FontId::parse(font),
                    Some(FontId::CjkRegular | FontId::CjkFallback)
                )
                && let Some(ch) = char::from_u32(*char_code)
                && metrics.contains_key(&ch)
            {
                glyphs.push(Letter {
                    x: *x as f32,
                    y: *y as f32,
                    scale: *scale as f32,
                    ch,
                    color: *color,
                });
                return false;
            }
            true
        });
    }
    Some((display, glyphs))
}

// The decoded PNG is straight alpha. Respect the original glyph colour and
// baseline, including the smaller scales in numerators and subscripts.
pub(super) fn draw(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    options: &ratex_render::RenderOptions,
    font: &FontRef<'_>,
    glyphs: Vec<Letter>,
) -> Option<()> {
    if glyphs.is_empty() {
        return Some(());
    }
    let em = options.font_size * options.device_pixel_ratio;
    let pad = options.padding * options.device_pixel_ratio;
    let factor = em * font.height_unscaled() / font.units_per_em()?;
    for Letter {
        x,
        y,
        scale,
        ch,
        color,
    } in glyphs
    {
        let pos = point(pad + x * em, pad + y * em);
        let glyph = font
            .glyph_id(ch)
            .with_scale_and_position(scale * factor, pos);
        let outline = font.outline_glyph(glyph)?;
        let bounds = outline.px_bounds();
        if !bounds.width().is_finite()
            || !bounds.height().is_finite()
            || bounds.width() > width as f32
            || bounds.height() > height as f32
        {
            return None;
        }
        outline.draw(|x, y, coverage| {
            let x = (bounds.min.x as i64 + i64::from(x)) as u32;
            let y = (bounds.min.y as i64 + i64::from(y)) as u32;
            if x >= width || y >= height {
                return;
            }
            let i = 4 * (y as usize * width as usize + x as usize);
            let px = &mut pixels[i..i + 4];
            let a = (coverage * color.a).clamp(0., 1.);
            if a <= 0. {
                return;
            }
            let under = (1. - a) * f32::from(px[3]) / 255.;
            for (c, v) in px.iter_mut().zip([color.r, color.g, color.b]) {
                *c = ((v * 255. * a + f32::from(*c) * under) / (a + under)).round() as u8;
            }
            px[3] = ((a + under) * 255.).round() as u8;
        });
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arithmetic_and_units_have_a_plain_text_fallback_without_losing_structures() {
        let line = crate::inline::notation(r"18\div 3+5\text{ 分钟}").unwrap();
        assert!(line.contains('÷') && line.contains("分钟") && !line.contains('\\'));
        assert!(crate::inline::notation(r"\frac{1}{2}").is_none());
        assert!(crate::inline::notation(r"\begin{matrix}1&2\\3&4\end{matrix}").is_none());
    }

    #[test]
    #[ignore = "set READING_FONT to the same CJK font as the mobile build"]
    fn host_font_covers_nested_text_and_keeps_real_math() {
        let bytes = std::fs::read(std::env::var_os("READING_FONT").unwrap()).unwrap();
        let font = FontRef::try_from_slice(&bytes).unwrap();
        for (src, count) in [
            (r"t_{\text{到达}}=\frac{\text{总路程}}{v}+35\text{ 分钟}", 7),
            (r"\begin{pmatrix}\text{晴}&2\\4&\text{雨}\end{pmatrix}", 2),
            (r"\int_{0}^{1}\sqrt{x}\,dx", 0),
        ] {
            let tree = ratex_parser::parse(src).unwrap();
            let (display, letters) = layout(&tree, src, Some(&font)).unwrap();
            assert_eq!(letters.len(), count, "{src}");
            assert!(!display.items.is_empty());
            let pic = super::super::formula_using(src, Some(&font))
                .unwrap()
                .to_rgba8()
                .unwrap();
            let width = pic.width() as usize;
            let height = pic.height() as usize;
            for c in letters {
                let x = (12. + 40. * c.x).round() as usize;
                let y = (12. + 40. * c.y).round() as usize;
                let size = (40. * c.scale).round() as usize;
                assert!(x < width && y < height);
                let ink = (y.saturating_sub(size)..y).any(|i| {
                    (x..(x + size).min(width))
                        .any(|j| pic.as_bytes()[(i * width + j) * 4 + 3] > 128)
                });
                assert!(ink, "missing {} in {src}", c.ch);
            }
        }
    }
}
