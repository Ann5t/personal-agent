//! Pull text from a specific range of the original PDF. Layout and scanned
//! illustrations still require the separate page rendering path.
use anyhow::{Context as _, Result, ensure};
use hayro::{
    hayro_interpret::{
        BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
        InterpreterCache, InterpreterSettings, SoftMask,
        font::GlyphRun,
        hayro_cmap::BfString,
        interpret_page,
        kurbo::{Affine, BezPath, Point, Rect},
    },
    hayro_syntax::Pdf,
};
use std::{fs::File, io, sync::Arc};

#[derive(Default)]
struct Text {
    body: String,
    last: Option<Point>,
}
impl Device<'_> for Text {
    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, '_>, props: DrawProps<'_>, _: &DrawMode) {
        for glyph in run.glyphs() {
            let Some(text) = glyph.as_unicode() else {
                continue;
            };
            let point = props.transform * glyph.transform() * Point::ZERO;
            if let Some(before) = self.last {
                let dy = (point.y - before.y).abs();
                if (dy > 4.0 || (dy > 1.0 && point.x + 8.0 < before.x))
                    && !self.body.ends_with('\n')
                {
                    self.body.push('\n');
                } else if point.x > before.x + 18.0 && !self.body.ends_with(char::is_whitespace) {
                    self.body.push(' ');
                }
            }
            self.last = Some(point);
            match text {
                BfString::Char(ch) if !ch.is_control() => self.body.push(ch),
                BfString::String(s) => self.body.extend(s.chars().filter(|c| !c.is_control())),
                _ => {}
            }
        }
    }
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'_>, _: &DrawMode) {}
    fn draw_image(&mut self, _: Image<'_, '_>, _: ImageDrawProps<'_>) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn pop_clip(&mut self) {}
    fn push_transparency_group(
        &mut self,
        _: f32,
        _: Option<SoftMask<'_>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
    }
    fn pop_transparency_group(&mut self) {}
}

pub(super) fn run(
    file: File,
    start_page: usize,
    count: usize,
    offset: usize,
    length: usize,
) -> Result<()> {
    // SAFETY: the parent created an immutable private snapshot for this helper.
    let bytes = unsafe { memmap2::Mmap::map(&file)? };
    let pdf = Pdf::new(Arc::new(bytes)).ok().context("PDF")?;
    let book = pdf.pages();
    let start = start_page.checked_sub(1).context("page")?;
    ensure!(start < book.len() && length > 0 && length <= 1024 * 1024);
    let end = if count == 0 {
        book.len()
    } else {
        start.saturating_add(count).min(book.len())
    };
    let cache = InterpreterCache::new();
    let mut body = String::new();
    let mut passed = 0usize;
    let mut first = None;
    let mut more = false;
    for idx in start..end {
        let page = &book[idx];
        let (width, height) = page.render_dimensions();
        let mut context = Context::new(
            Affine::IDENTITY,
            Rect::new(0., 0., width as f64, height as f64),
            &cache,
            pdf.xref(),
            InterpreterSettings::default(),
        );
        let mut out = Text::default();
        interpret_page(page, &mut context, &mut out);
        if idx + 1 < end {
            out.body.push('\x0c');
        }
        let item = out.body;
        let prev = passed;
        passed = passed.checked_add(item.len()).context("offset")?;
        if passed <= offset {
            continue;
        }
        let at = item.ceil_char_boundary(offset.saturating_sub(prev));
        let (_, base) = *first.get_or_insert((idx + 1, prev + at));
        let budget = base.saturating_add(length).saturating_sub(prev);
        let stop = item.ceil_char_boundary(item.len().min(budget));
        body.push_str(&item[at..stop]);
        if stop < item.len() || body.len() >= length {
            more = stop < item.len() || idx + 1 < end;
            break;
        }
    }
    ensure!(offset <= passed);
    let (page, base) = first.unwrap_or((end, passed));
    serde_json::to_writer(io::stdout().lock(), &(base, body, more, page, book.len()))?;
    Ok(())
}
