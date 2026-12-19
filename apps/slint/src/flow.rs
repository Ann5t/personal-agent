//! Mixed paragraphs use Parley's native inline boxes and one baseline grid.
use crate::{Equation, LayoutResult, Message, Pick, ReaderWindow, Run, render, rich};
use parley::{
    FontContext, FontWeight, InlineBox, InlineBoxKind, Layout, LayoutContext, LineHeight,
    PositionedLayoutItem, StyleProperty, VerticalAlign,
};
use slint::{ComponentHandle, Model, ModelRc, StyledText, VecModel};
use std::{cell::RefCell, rc::Rc};

pub const JOIN: char = '\u{2063}';
const BASE: u32 = 0xf0000;
pub fn is_slot(c: char) -> bool {
    (BASE..=0xffffd).contains(&(c as u32))
}

#[path = "quantities.rs"]
pub(crate) mod quantities;
use quantities::measurements;

pub fn prepare(src: &str) -> (String, ModelRc<Equation>, std::collections::VecDeque<&str>) {
    use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
    let (s, removed) = render::normalized(src);
    let mut originals = std::collections::VecDeque::new();
    let offset = |n: usize| n + removed.partition_point(|p| *p <= n);
    let mut eqs = Vec::new();
    if s.contains(is_slot) || s.contains(rich::TOKENS) {
        return (src.into(), Default::default(), originals);
    }
    let mut result = String::new();
    let mut pos = 0;
    let mut skip = false;
    let mut strong = 0usize;
    let mut protected = 0usize;
    for (e, r) in
        Parser::new_ext(&s, Options::ENABLE_MATH | Options::ENABLE_TABLES).into_offset_iter()
    {
        match e {
            Event::Start(Tag::Heading { .. } | Tag::Table(_)) => skip = true,
            Event::End(TagEnd::Heading(_) | TagEnd::Table) => skip = false,
            Event::Start(
                Tag::CodeBlock(_) | Tag::Link { .. } | Tag::Image { .. } | Tag::BlockQuote(_),
            ) => protected += 1,
            Event::End(
                TagEnd::CodeBlock | TagEnd::Link | TagEnd::Image | TagEnd::BlockQuote(_),
            ) => protected -= 1,
            Event::Start(Tag::Strong) => strong += 1,
            Event::End(TagEnd::Strong) => strong -= 1,
            Event::Text(_) if !skip && protected == 0 => {
                for (span, tex) in measurements(&s[r.clone()]) {
                    let tex = if strong > 0 {
                        format!(r"\mathbf{{{}}}", tex.replace(r"\mathrm", ""))
                    } else {
                        tex
                    };
                    let range = r.start + span.start..r.start + span.end;
                    if let Some(slot) =
                        char::from_u32(BASE + eqs.len() as u32).filter(|c| is_slot(*c))
                        && let Some(pic) = render::formula(&tex)
                    {
                        result.push_str(&s[pos..range.start]);
                        result.push(slot);
                        pos = range.end;
                        eqs.push(Equation {
                            src: s[range].into(),
                            pic: trim_formula(pic),
                        });
                    }
                }
            }
            Event::InlineMath(t) if !skip => {
                let raw = &src[offset(r.start)..offset(r.end)];
                // Markdown unescapes TeX punctuation such as the thin space command.
                let t = s[r.clone()]
                    .strip_prefix('$')
                    .and_then(|v| v.strip_suffix('$'))
                    .unwrap_or(&t);
                let a = s[..r.start].rsplit('\n').next().unwrap();
                let b = s[r.end..].split('\n').next().unwrap();
                if a.trim().is_empty()
                    && b.trim().is_empty()
                    && crate::inline::notation(t).is_none()
                {
                    originals.push_back(raw);
                    continue;
                }
                if let Some(slot) = char::from_u32(BASE + eqs.len() as u32).filter(|c| is_slot(*c))
                    && let Some(pic) = render::formula(t)
                {
                    result.push_str(&s[pos..r.start]);
                    result.push(slot);
                    pos = r.end;
                    eqs.push(Equation {
                        src: raw.into(),
                        pic: trim_formula(pic),
                    });
                } else {
                    originals.push_back(raw);
                }
            }
            Event::InlineMath(_) | Event::DisplayMath(_) => {
                originals.push_back(&src[offset(r.start)..offset(r.end)])
            }
            _ => (),
        }
    }
    result.push_str(&s[pos..]);
    (result, Rc::new(VecModel::from(eqs)).into(), originals)
}

// Trim transparent raster rows, not glyphs. Keep horizontal breathing room.
pub(crate) fn trim_formula(pic: slint::Image) -> slint::Image {
    let Some(buf) = pic.to_rgba8() else {
        return pic;
    };
    let stride = buf.width() as usize * 4;
    if stride == 0 {
        return pic;
    }
    let mut rows = buf
        .as_bytes()
        .chunks_exact(stride)
        .enumerate()
        .filter(|(_, r)| r.iter().skip(3).step_by(4).any(|a| *a != 0))
        .map(|(i, _)| i);
    let Some(first) = rows.next() else { return pic };
    let last = rows.next_back().unwrap_or(first);
    let mut left = stride;
    let mut right = 0;
    for row in buf.as_bytes().chunks_exact(stride) {
        for (x, alpha) in row.iter().skip(3).step_by(4).enumerate() {
            if *alpha != 0 {
                left = left.min(x * 4);
                right = right.max(x * 4 + 4);
            }
        }
    }
    let mut cropped = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(
        ((right - left) / 4) as u32,
        (last - first + 1) as u32,
    );
    for (out, row) in cropped
        .make_mut_bytes()
        .chunks_exact_mut(right - left)
        .zip(buf.as_bytes().chunks_exact(stride).skip(first))
    {
        out.copy_from_slice(&row[left..right]);
    }
    slint::Image::from_rgba8(cropped)
}

pub fn install(ui: &ReaderWindow) {
    ui.global::<Pick>()
        .on_scale_picture(|pic, w, h| resample(&pic, w, h));
    let mut fonts = FontContext::new();
    if let Some(data) = crate::shared_fonts::data() {
        fonts.collection.register_fonts(
            parley::fontique::Blob::new(std::sync::Arc::new(data)), None,
        );
    }
    let state = RefCell::new((fonts, LayoutContext::<()>::new()));
    ui.global::<Pick>()
        .on_layout_text(move |msg, w, size, gap, scale, expanded| {
            let (fonts, ctx) = &mut *state.borrow_mut();
            let mine = msg.mine;
            let mut out = layout(fonts, ctx, msg, w.max(1.), size, gap, scale);
            if mine && out.extent > size * 10. {
                out.foldable = true;
                if !expanded {
                    let visible: Vec<_> =
                        out.runs.iter().take_while(|r| r.top < size * 6.3).collect();
                    out.extent = visible.last().map_or(0., |r| r.top + r.tall);
                    let visible_bands: Vec<_> = out.bands.iter().take_while(|b| b.top < out.extent).collect();
                    out.bands = Rc::new(VecModel::from(visible_bands)).into();
                    out.runs = Rc::new(VecModel::from(visible)).into();
                }
            }
            out
        });
}
fn math_spaces(left: &str, right: &str) -> (usize, usize) {
    let cjk = |c: char| matches!(c,'\u{3000}'..='\u{30ff}'|'\u{3400}'..='\u{9fff}'|'\u{ff01}'..='\u{ff60}');
    let a = left.trim_end_matches(' ');
    let b = right.trim_start_matches(' ');
    (
        if a.ends_with(cjk) {
            left.len() - a.len()
        } else {
            0
        },
        if b.starts_with(cjk) {
            right.len() - b.len()
        } else {
            0
        },
    )
}
#[test]
fn cjk_math_spacing() {
    assert_eq!(math_spaces("取 ", " ，"), (1, 1));
    assert_eq!(math_spaces("where ", " is"), (0, 0));
}

fn layout(
    fonts: &mut FontContext,
    ctx: &mut LayoutContext<()>,
    msg: Message,
    w: f32,
    size: f32,
    gap: f32,
    dpi: f32,
) -> LayoutResult {
    let mut text = String::new();
    let mut boxes = Vec::new();
    let mut marks = Vec::new();
    let mut chars = msg.marked.chars();
    while let Some(c) = chars.next() {
        if is_slot(c)
            && let Some(mut eq) = msg.equations.row_data((c as u32 - BASE) as usize)
        {
            // Keep separators in the selectable TeX source, not in the shaped
            // Chinese line. English word boundaries and TeX spacing are untouched.
            let (before, after) = math_spaces(&text, chars.as_str());
            if before + after > 0 {
                let cut = text.len() - before;
                eq.src = format!("{}{}{}", &text[cut..], eq.src, &chars.as_str()[..after]).into();
                text.truncate(cut);
                for (pos, _) in marks.iter_mut().rev() {
                    if *pos <= cut {
                        break;
                    }
                    *pos = cut;
                }
                chars = chars.as_str()[after..].chars();
            }
            boxes.push((text.len(), eq));
        } else if rich::TOKENS.contains(&c) {
            marks.push((text.len(), c))
        } else {
            text.push(c)
        }
    }
    // Parley shapes an empty string with a synthetic byte. It is not source
    // text and must never leak into the selection or a Rust byte range.
    if text.is_empty() && boxes.is_empty() {
        return LayoutResult::default();
    }
    let pitch = (size * 1.60 + (gap - 16.) * 0.28).round();
    let mut b = ctx.ranged_builder(fonts, &text, 1., false);
    b.push_default(StyleProperty::FontSize(size));
    b.push_default(StyleProperty::FontFamily(crate::shared_fonts::family().into()));
    b.push_default(StyleProperty::LineHeight(LineHeight::Absolute(pitch)));
    let mut start = 0;
    let mut bands: Vec<crate::CodeBand> = Vec::new();
    let mut code_start = 0;
    let mut code_ranges = Vec::new();
    for &(i, c) in &marks {
        if c == rich::TOKENS[2] {
            code_start = i;
        } else if c == rich::TOKENS[3] && i > code_start {
            code_ranges.push(code_start..i);
        }
        if c == rich::TOKENS[0] {
            start = i
        }
        if c == rich::TOKENS[1] {
            b.push(StyleProperty::FontWeight(FontWeight::BOLD), start..i);
        }
    }
    for (id, (index, eq)) in boxes.iter().enumerate() {
        let dim = eq.pic.size();
        let scale = (size / 37.)
            .min(((pitch + 1.) / dim.height as f32).max(size / 44.))
            .min(w / dim.width as f32);
        let height = dim.height as f32 * scale;
        b.push_inline_box(InlineBox {
            id: id as u64,
            index: *index,
            kind: InlineBoxKind::InFlow,
            width: dim.width as f32 * scale,
            height: (height - size * 0.46).max(pitch),
            baseline: Some((height - size * 0.46).max(pitch) / 2. + size * 0.36),
            vertical_align: VerticalAlign::BASELINE,
        });
    }
    let mut layout: Layout<()> = b.build(&text);
    let hanging = if msg.bullet && boxes.is_empty() {
        if text.starts_with("• ") {
            size * 0.7
        } else {
            size * 1.2
        }
    } else {
        0.
    };
    let width = (w - size * 0.9 - hanging).max(1.);
    layout.break_all_lines(Some(width));
    // Try slightly shorter measures only if the final line is stranded.
    let n = layout.len();
    let orphan = |l: &Layout<()>| {
        l.lines().skip(1).any(|line| {
            text.get(line.text_range())
                .unwrap_or_default()
                .starts_with(['。', '，', '；', '：', '、', '？', '！', '）'])
                && !matches!(
                    line.items().next(),
                    Some(PositionedLayoutItem::InlineBox(_))
                )
        }) || l.lines().last().is_some_and(|line| {
            let s = text.get(line.text_range()).unwrap_or_default().trim();
            !s.is_empty()
                && s.chars().count() <= 3
                && s.chars().any(|c| !c.is_ascii())
                && !line
                    .items()
                    .any(|item| matches!(item, PositionedLayoutItem::InlineBox(_)))
        })
    };
    if n > 1 && width > size * 10. && orphan(&layout) {
        for step in 0..=4 {
            layout.break_all_lines(Some(if step == 0 {
                width + size * 0.65
            } else {
                width - size * step as f32
            }));
            if layout.len() == n && !orphan(&layout) {
                break;
            }
            if (layout.len() != n && step > 0) || step == 4 {
                layout.break_all_lines(Some(width));
                break;
            }
        }
    }
    let mut runs = vec![];
    let mut top = 0.;
    let mut prior = 0.;
    for line in layout.lines() {
        // Centre adjacent lines on one grid. Add space only where two tall
        // ink bounds would meet, rather than padding every line containing math.
        let ink = line
            .items()
            .filter_map(|i| {
                if let PositionedLayoutItem::InlineBox(p) = i {
                    let d = boxes[p.id as usize].1.pic.size();
                    Some(p.width * d.height as f32 / d.width as f32)
                } else {
                    None
                }
            })
            .fold(size, f32::max);
        let tall = pitch;
        if top == 0. {
            top = (ink - pitch).max(0.) / 2.;
        }
        let leading = if prior == 0. {
            0.
        } else {
            // Large fraction bars need a little more breathing room than plain text.
            let clearance = (size * 0.27).ceil();
            ((prior + ink) / 2. + clearance - pitch).max(0.)
        };
        top += leading;
        prior = ink;
        let range = line.text_range();
        let mut x = if range.start > 0 { hanging } else { 0. };
        // Paint code separately so fallback fonts keep the same highlight.
        // Follow visual clusters after wrapping, leaving selection text intact.
        if !code_ranges.is_empty() {
            let inset = (pitch - size * 1.29).max(0.) / 2.;
            let mut previous = None;
            for item in line.items() {
                let PositionedLayoutItem::GlyphRun(glyphs) = item else {
                    previous = None;
                    continue;
                };
                let mut left = glyphs.offset() + x;
                for cluster in glyphs.run().visual_clusters() {
                    let byte = cluster.text_range().start;
                    let index = code_ranges.partition_point(|r| r.end <= byte);
                    let width = cluster.advance();
                    if code_ranges.get(index).is_some_and(|r| r.contains(&byte)) {
                        if previous == Some(index) {
                            bands.last_mut().unwrap().span += width;
                        } else {
                            bands.push(crate::CodeBand {
                                left: left - 1.,
                                top: top + inset,
                                span: width + 2.,
                                height: pitch - 2. * inset,
                            });
                        }
                        previous = Some(index);
                    } else {
                        previous = None;
                    }
                    left += width;
                }
            }
        }
        let mut cursor = range.start;
        let mut add = |x: f32, runs: &mut Vec<Run>, end: usize, right: f32| {
            if end > cursor {
                let mut marked = String::new();
                let mut active = [false; 2];
                for &(i, c) in &marks {
                    if i >= cursor {
                        break;
                    }
                    let k = rich::TOKENS.iter().position(|t| *t == c).unwrap();
                    active[k / 2] = k % 2 == 0;
                }
                for (k, a) in active.iter().enumerate() {
                    if *a {
                        marked.push(rich::TOKENS[k * 2]);
                    }
                }
                // Keep the invisible selection join inside the active span. Otherwise
                // Markdown treats ** followed by punctuation as a literal delimiter.
                if !runs.is_empty() {
                    marked.push(JOIN);
                }
                for (j, c) in text[cursor..end].char_indices() {
                    for &(_, token) in marks.iter().filter(|(i, _)| *i == cursor + j) {
                        marked.push(token);
                        let k = rich::TOKENS.iter().position(|t| *t == token).unwrap();
                        active[k / 2] = k % 2 == 0;
                    }
                    marked.push(c);
                }
                for (k, a) in active.iter().enumerate().rev() {
                    if *a {
                        marked.push(rich::TOKENS[k * 2 + 1]);
                    }
                }
                let mut row = crate::message(false, &marked);
                if marks.is_empty() {
                    row.rich = StyledText::from_plain_text(&marked)
                } else {
                    row.body = marked.replace([rich::TOKENS[2], rich::TOKENS[3]], "").into();
                    rich::style(&mut row);
                }
                runs.push(Run {
                    offset: x,
                    top,
                    span: (right - x).max(1.),
                    tall,
                    rich: row.rich,
                    ..Default::default()
                });
            }
            cursor = end;
        };
        for item in line.items() {
            if let PositionedLayoutItem::InlineBox(p) = item {
                let (index, eq) = &boxes[p.id as usize];
                add(x, &mut runs, *index, p.x);
                let src = format!(
                    "{}{}",
                    if runs.is_empty() { "" } else { "\u{2063}" },
                    eq.src
                );
                runs.push(Run {
                    offset: p.x,
                    top,
                    span: p.width,
                    tall,
                    rich: StyledText::from_plain_text(&src),
                    pic: resample(
                        &eq.pic,
                        p.width * dpi,
                        p.width * eq.pic.size().height as f32 / eq.pic.size().width as f32 * dpi,
                    ),
                });
                x = p.x + p.width;
            }
        }
        add(x, &mut runs, range.end.min(text.len()), w);
        top += pitch;
    }
    LayoutResult {
        bands: Rc::new(VecModel::from(bands)).into(),
        used: layout.width() + hanging,
        foldable: false,
        extent: top + (prior - pitch).max(0.) / 2.,
        runs: Rc::new(VecModel::from(runs)).into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use i_slint_core::styled_text::get_raw_text;
    #[test]
    fn bubble_measures_ink_without_filling_column() {
        let short = lines("你好", 480.).used;
        assert!((short - lines("你好", 120.).used).abs() < 0.1);
        assert!((short * 2. - lines("你好你好", 480.).used).abs() < 1.);
        assert!(short > 0. && short < 48.);
        assert!(lines("这是一段更长的文字", 480.).used > short);
    }
    fn lines(s: &str, width: f32) -> LayoutResult {
        let msg = crate::parse(s).remove(0);
        layout(
            &mut FontContext::new(),
            &mut LayoutContext::new(),
            msg,
            width,
            14.,
            16.,
            1.,
        )
    }
    #[test]
    fn inline_code_bands_follow_wrapping_without_changing_copy_text() {
        let plain = "文件六月已完成骑行.csv和x.rs。";
        for width in [105., 460.] {
            let result = lines("文件`六月已完成骑行.csv`和`x.rs`。", width);
            let copy: String = result.runs.iter().map(|r| get_raw_text(&r.rich).replace(JOIN, "")).collect();
            assert_eq!(copy, plain);
            assert!(result.bands.row_count() >= 2);
            if width > 400. { assert_eq!(result.bands.row_count(), 2); }
            assert_eq!(lines(plain,width).bands.row_count(), 0);
        }
    }
    #[test]
    fn empty_or_math_only_stream() {
        let empty = layout(
            &mut FontContext::new(),
            &mut LayoutContext::new(),
            Message::default(),
            320.,
            15.,
            16.,
            1.,
        );
        assert_eq!(empty.runs.row_count(), 0);
        let only = lines("$P$", 210.);
        assert_eq!(only.runs.row_count(), 1);
        assert_eq!(get_raw_text(&only.runs.row_data(0).unwrap().rich), "$P$");
    }
    #[test]
    fn avoid_short_tail() {
        // Force a two-character final line before balancing, including on
        // minimal Linux hosts where the fallback glyph is narrower than 1 em.
        let advance = lines("光光光光", 480.).used / 4.;
        assert!(advance > 0. && advance.is_finite());
        let capacity = ((166. - 14. * 0.9) / advance).floor() as usize;
        assert!((1..=64).contains(&capacity));
        let src = "光".repeat(capacity * 2 + 2);
        let layout = lines(&src, 166.);
        let last = layout.runs.iter().last().unwrap();
        assert!(
            get_raw_text(&last.rich)
                .trim_start_matches(JOIN)
                .chars()
                .count()
                > 2
        );
        assert_eq!(layout.runs.row_count(), 3);
    }
    #[test]
    fn same_pitch() {
        assert_eq!(lines("光轴", 500.).extent, lines("**光轴**", 500.).extent);
    }
    #[test]
    fn copy_inferred_quantity_in_bold() {
        let src = "结果：像距为 20 cm，形成倒立、等大的实像。";
        for width in [160., 600.] {
            let runs = lines(&format!("**{src}**"), width).runs;
            let joined: String = runs
                .iter()
                .map(|r| get_raw_text(&r.rich).trim_start_matches(JOIN).to_owned())
                .collect();
            assert_eq!(joined, src);
            assert_eq!(runs.iter().filter(|r| r.pic.size().width > 0).count(), 1);
        }
    }
    #[test]
    fn copy_across_wrap() {
        let src = r"两个球面的作用相加，得到 $P=\frac{n_l-n_1}{R_1}+\frac{n_2-n_l}{R_2}$。这里要保留曲率半径的正负号，不能把两个半径都当成正数。";
        for width in [172., 330., 736.] {
            let runs = lines(src, width).runs;
            let joined: String = runs
                .iter()
                .map(|r| get_raw_text(&r.rich).trim_start_matches(JOIN).to_owned())
                .collect();
            assert_eq!(joined, src);
            assert_eq!(runs.iter().filter(|r| r.pic.size().width > 0).count(), 1);
            assert!(runs.iter().all(|r| r.offset + r.span <= width + 0.5));
        }
    }
    #[test]
    fn single_symbols_and_subscripts_are_tex_in_prose() {
        let src = "据 BSc Optics，$P$ 是光焦度，$y_2=y_1$。";
        for width in [180., 720.] {
            let runs = lines(src, width).runs;
            let images: Vec<_> = runs
                .iter()
                .filter(|r| r.pic.size().width > 0)
                .map(|r| get_raw_text(&r.rich).trim_start_matches(JOIN).to_owned())
                .collect();
            // The invisible separator travels with the inline box for lossless range copying.
            assert_eq!(images, ["$P$ ", "$y_2=y_1$"]);
            assert_eq!(
                runs.iter()
                    .map(|r| get_raw_text(&r.rich).trim_start_matches(JOIN).to_owned())
                    .collect::<String>(),
                src
            );
        }
        assert_eq!(
            crate::parse("BSc Optics 与 Python")[0]
                .equations
                .row_count(),
            0
        );
        assert_eq!(crate::parse("执行 `$P$`")[0].equations.row_count(), 0);
    }
    #[test]
    fn large_fractions_keep_text_and_clearance() {
        let src = r"对平行入射的光线 $\alpha=-\frac{Py}{n}$，再由 $f=\frac{n}{P}$ 比较像距和焦距。";
        for width in [160., 310., 680.] {
            let mut fonts = FontContext::new();
            let result = layout(
                &mut fonts,
                &mut LayoutContext::new(),
                crate::parse(src).remove(0),
                width,
                18.,
                16.,
                2.,
            );
            let mut prev: Option<(f32, f32)> = None;
            let mut copy = String::new();
            for r in result.runs.iter() {
                copy.push_str(get_raw_text(&r.rich).trim_start_matches(JOIN));
                let h = if r.pic.size().width > 0 {
                    r.pic.size().height as f32 / 2.
                } else {
                    18.
                };
                if let Some((top, ink)) = prev {
                    if top == r.top {
                        prev = Some((top, ink.max(h)));
                        continue;
                    }
                    assert!(r.top - top >= (ink + h) / 2. + 4.);
                }
                prev = Some((r.top, h));
            }
            assert_eq!(src, copy);
        }
    }
}

// Downsample coverage before software rendering so thin strokes survive.
fn resample(pic: &slint::Image, w: f32, h: f32) -> slint::Image {
    let Some(buf) = pic.to_rgba8() else {
        return pic.clone();
    };
    let Some(img) = image::RgbaImage::from_raw(buf.width(), buf.height(), buf.as_bytes().to_vec())
    else {
        return pic.clone();
    };
    let small = image::imageops::resize(
        &img,
        (w.round() as u32).max(1),
        (h.round() as u32).max(1),
        image::imageops::FilterType::Lanczos3,
    );
    let mut pixels =
        slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(small.width(), small.height());
    pixels.make_mut_bytes().copy_from_slice(small.as_raw());
    slint::Image::from_rgba8(pixels)
}
