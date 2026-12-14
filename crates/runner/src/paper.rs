//! Render only selected pages on the owner's machine. Untrusted compressed
//! documents are decoded in a separate, resource-bounded process. Neither
//! paths nor document bytes go into arguments, logs or the environment.
mod glyphs;
use crate::Guard;
use anyhow::{Context, Result, ensure};
use hayro::{
    PixmapSettings, RenderCache, RenderSettings, hayro_interpret::InterpreterSettings,
    hayro_syntax::Pdf, vello_cpu::color::palette::css::WHITE,
};
use image::{DynamicImage, ImageDecoder, ImageReader, Limits, codecs::jpeg::JpegEncoder};
use std::{
    fs::File,
    io::{self, BufReader, Read, Seek, Write},
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

const MAX_PAGES: usize = 6;
const MAX_OUTPUT: u64 = 12 * 1024 * 1024;
const TIME: Duration = Duration::from_secs(25);

pub struct Pages {
    pub count: usize,
    pub images: Vec<(usize, Vec<u8>)>,
}

/// A page number of zero denotes a raster image rather than a PDF.
pub fn render(mut source: File, pages: &[usize]) -> Result<Pages> {
    ensure!(!pages.is_empty() && pages.len() <= MAX_PAGES);
    decode_pages(
        run_reader(&mut source, pages.iter().map(usize::to_string))?,
        pages,
    )
}

fn suffix(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, s)| s.to_ascii_lowercase())
        .filter(|s| s.len() <= 18 && s.bytes().all(|b| b.is_ascii_alphanumeric()))
        .unwrap_or_default()
}
pub fn extract(mut source: File, name: &str) -> Result<String> {
    // Never pass the original name, a path, or any part of the document on argv.
    let bytes = run_reader(&mut source, ["extract".to_owned(), suffix(name)])?;
    Ok(String::from_utf8(bytes)?)
}

pub struct PdfText {
    pub offset: usize,
    pub text: String,
    pub more: bool,
    pub page: usize,
    pub pages: usize,
}

pub fn pdf_window(
    mut source: File,
    page: usize,
    count: usize,
    start: usize,
    size: usize,
) -> Result<PdfText> {
    let bytes = run_reader(
        &mut source,
        [
            "pdf-text".into(),
            page.to_string(),
            count.to_string(),
            start.to_string(),
            size.min(1024 * 1024).to_string(),
        ],
    )?;
    let (offset, text, more, page, pages) = serde_json::from_slice(&bytes)?;
    Ok(PdfText {
        offset,
        text,
        more,
        page,
        pages,
    })
}

pub fn text_window(
    mut source: File,
    name: &str,
    plain: bool,
    start: usize,
    size: usize,
) -> Result<(usize, String, bool)> {
    if !plain && suffix(name) == "pdf" {
        let found = pdf_window(source, 1, 0, start, size)?;
        return Ok((found.offset, found.text, found.more));
    }
    let body = run_reader(
        &mut source,
        [
            "window".into(),
            suffix(name),
            if plain {
                "text".into()
            } else {
                "document".into()
            },
            start.to_string(),
            size.to_string(),
        ],
    )?;
    Ok(serde_json::from_slice(&body)?)
}

/// Read a container member by index. Member names never become system paths.
pub fn member(
    mut source: File,
    mode: &str,
    id: usize,
    start: usize,
    size: usize,
) -> Result<(String, Option<Vec<u8>>)> {
    ensure!(matches!(
        mode,
        "list" | "text" | "image" | "hex" | "entries" | "view" | "scan"
    ));
    let body = run_reader(
        &mut source,
        [
            "member".to_string(),
            mode.to_owned(),
            id.to_string(),
            start.to_string(),
            size.to_string(),
        ],
    )?;
    if mode == "image" {
        let picture = decode_pages(body, &[0])?.images.pop().context("image")?.1;
        Ok((format!("已解码第 {id} 项中的原图。"), Some(picture)))
    } else {
        Ok((String::from_utf8(body)?, None))
    }
}

fn run_reader(source: &mut File, arguments: impl IntoIterator<Item = String>) -> Result<Vec<u8>> {
    run_bounded(source, arguments, MAX_OUTPUT)
}
pub(crate) fn run_bounded(
    source: &mut File,
    arguments: impl IntoIterator<Item = String>,
    max_output: u64,
) -> Result<Vec<u8>> {
    source.rewind()?;
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.env_clear()
        .arg("--read-pages")
        .args(arguments)
        .env("TOKIO_WORKER_THREADS", "1")
        .env("RAYON_NUM_THREADS", "1");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.env(
            "SystemRoot",
            std::env::var_os("SystemRoot").context("SystemRoot")?,
        )
        .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    let mut child = Guard(
        cmd.stdin(Stdio::from(source.try_clone()?))
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()?,
    );
    let mut pipe = child
        .0
        .stdout
        .take()
        .context("reader")?
        .take(max_output + 1);
    let read = std::thread::spawn(move || {
        let mut body = Vec::new();
        pipe.read_to_end(&mut body)?;
        Ok::<_, io::Error>(body)
    });
    let now = Instant::now();
    loop {
        if let Some(status) = child.0.try_wait()? {
            ensure!(status.success(), "无法读取原页。");
            break;
        }
        ensure!(now.elapsed() < TIME, "原页读取超时。");
        std::thread::sleep(Duration::from_millis(15));
    }
    let body = read.join().ok().context("reader")??;
    ensure!(body.len() <= max_output as usize);
    Ok(body)
}

fn decode_pages(body: Vec<u8>, pages: &[usize]) -> Result<Pages> {
    ensure!(body.len() >= 4);
    let mut bytes = &body[..];
    fn number(buf: &mut &[u8]) -> Result<usize> {
        let mut raw = [0u8; 4];
        buf.read_exact(&mut raw)?;
        Ok(u32::from_le_bytes(raw) as usize)
    }
    let count = number(&mut bytes)?;
    let mut images = Vec::new();
    while !bytes.is_empty() {
        let page = number(&mut bytes)?;
        let len = number(&mut bytes)?;
        ensure!(pages.contains(&page) && images.len() < pages.len() && len <= bytes.len());
        let (data, rest) = bytes.split_at(len);
        ensure!(data.starts_with(b"\xff\xd8\xff"));
        images.push((page, data.to_vec()));
        bytes = rest;
    }
    Ok(Pages { count, images })
}

fn jpeg(out: &mut impl Write, n: usize, rgb: &[u8], width: u32, height: u32) -> Result<()> {
    let mut encoded = Vec::new();
    JpegEncoder::new_with_quality(&mut encoded, 88).encode(
        rgb,
        width,
        height,
        image::ExtendedColorType::Rgb8,
    )?;
    out.write_all(&(n as u32).to_le_bytes())?;
    out.write_all(&(encoded.len() as u32).to_le_bytes())?;
    out.write_all(&encoded)?;
    Ok(())
}

pub(crate) fn photo(file: impl Read + Seek, out: &mut impl Write) -> Result<()> {
    let mut decoder = ImageReader::new(BufReader::new(file)).with_guessed_format()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(32768);
    limits.max_image_height = Some(32768);
    limits.max_alloc = Some(300 * 1024 * 1024);
    decoder.limits(limits);
    let mut decoder = decoder.into_decoder()?;
    ensure!(decoder.total_bytes() <= 300 * 1024 * 1024);
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let image = DynamicImage::from_decoder(decoder)?;
    let mut image = if image.width() > 2048 || image.height() > 2048 {
        image.thumbnail(2048, 2048)
    } else {
        image
    };
    image.apply_orientation(orientation);
    let mut flat =
        image::RgbaImage::from_pixel(image.width(), image.height(), image::Rgba([255; 4]));
    image::imageops::overlay(&mut flat, &image, 0, 0);
    let rgb = DynamicImage::ImageRgba8(flat).into_rgb8();
    out.write_all(&1u32.to_le_bytes())?;
    jpeg(out, 0, rgb.as_raw(), rgb.width(), rgb.height())
}

pub fn helper() -> Result<()> {
    #[cfg(windows)]
    let file = {
        use std::os::windows::io::AsHandle;
        File::from(io::stdin().as_handle().try_clone_to_owned()?)
    };
    #[cfg(unix)]
    let file = {
        use std::os::fd::AsFd;
        File::from(io::stdin().as_fd().try_clone_to_owned()?)
    };
    ensure!(file.metadata()?.is_file());
    #[cfg(windows)]
    let _job = crate::windows::decoder_job()?;
    #[cfg(target_os = "linux")]
    {
        let bytes = file
            .metadata()?
            .len()
            .checked_add(640 * 1024 * 1024)
            .context("size")?;
        let limit = libc::rlimit {
            rlim_cur: bytes,
            rlim_max: bytes,
        };
        // SAFETY: valid limit on this short-lived helper only.
        ensure!(unsafe { libc::setrlimit(libc::RLIMIT_AS, &limit) } == 0);
    }
    if std::env::args().nth(2).as_deref() == Some("pdf-text") {
        let mut args = std::env::args().skip(3);
        let mut next = || -> Result<usize> { Ok(args.next().context("argument")?.parse()?) };
        return glyphs::run(file, next()?, next()?, next()?, next()?);
    }
    if std::env::args().nth(2).as_deref() == Some("folder") {
        return crate::bundle::read(file, io::stdout().lock());
    }
    if std::env::args().nth(2).as_deref() == Some("member") {
        // SAFETY: the parent only passes a private, immutable snapshot.
        let data = unsafe { memmap2::Mmap::map(&file)? };
        return crate::members::run(&data, std::env::args().skip(3), io::stdout().lock());
    }
    if std::env::args().nth(2).as_deref() == Some("window") {
        let mut args = std::env::args().skip(3);
        let ext = args.next().context("extension")?;
        ensure!(ext.len() <= 18 && ext.bytes().all(|b| b.is_ascii_alphanumeric()));
        let format = args.next().context("format")?;
        let start = args.next().context("offset")?.parse::<usize>()?;
        let size = args
            .next()
            .context("length")?
            .parse::<usize>()?
            .min(1024 * 1024);
        // SAFETY: only a private read-only snapshot is passed here.
        let data = unsafe { memmap2::Mmap::map(&file)? };
        let view = if format == "text" {
            agent_domain::formats::text_window(&data, start, size).context("decode")?
        } else {
            let plain =
                crate::extract::read(&data, &ext, start.saturating_add(size).saturating_add(4))?;
            ensure!(start <= plain.len());
            let at = plain.ceil_char_boundary(start);
            let end = plain.ceil_char_boundary((at + size).min(plain.len()));
            (at, plain[at..end].to_owned(), end < plain.len())
        };
        serde_json::to_writer(io::stdout().lock(), &view)?;
        return Ok(());
    }
    if std::env::args().nth(2).as_deref() == Some("extract") {
        let ext = std::env::args().nth(3).unwrap_or_default();
        ensure!(ext.len() <= 18 && ext.bytes().all(|b| b.is_ascii_alphanumeric()));
        // SAFETY: the input is a private, immutable, anonymized snapshot.
        let data = unsafe { memmap2::Mmap::map(&file)? };
        let text = crate::extract::read(&data, &ext, 400_000)?;
        io::stdout().lock().write_all(text.as_bytes())?;
        return Ok(());
    }
    let pages = std::env::args()
        .skip(2)
        .map(|n| n.parse::<usize>())
        .collect::<Result<Vec<_>, _>>()?;
    ensure!(!pages.is_empty() && pages.len() <= MAX_PAGES);
    let mut out = io::BufWriter::new(io::stdout().lock());
    if pages == [0] {
        photo(file, &mut out)?;
    } else {
        // SAFETY: parent hands off a completed, anonymous snapshot without
        // any remaining writer. No paths are opened by this process.
        let data = unsafe { memmap2::Mmap::map(&file)? };
        let pdf = Pdf::new(Arc::new(data)).ok().context("PDF")?;
        let book = pdf.pages();
        out.write_all(&(book.len() as u32).to_le_bytes())?;
        let cache = RenderCache::new();
        let fonts = InterpreterSettings::default();
        for n in pages {
            let Some(page) = n.checked_sub(1).and_then(|i| book.get(i)) else {
                continue;
            };
            let (w, h) = page.render_dimensions();
            ensure!(w > 0.0 && h > 0.0 && w.is_finite() && h.is_finite());
            let scale = 1664.0 / w.max(h);
            let pixels = hayro::render(
                page,
                &cache,
                &fonts,
                &RenderSettings::default(),
                &PixmapSettings {
                    x_scale: scale,
                    y_scale: scale,
                    bg_color: WHITE,
                },
            );
            let rgb = pixels
                .data_as_u8_slice()
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|rgba| [rgba[0], rgba[1], rgba[2]])
                .collect::<Vec<u8>>();
            jpeg(
                &mut out,
                n,
                &rgb,
                pixels.width().into(),
                pixels.height().into(),
            )?;
        }
    }
    out.flush()?;
    Ok(())
}
