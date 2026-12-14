//! Read an anonymous snapshot without expanding archives onto the filesystem.
//! Images and PDFs are handled by the page reader. No converter scripts,
//! macros, remote objects or links are opened.
use anyhow::{Result, ensure};
use kreuzberg::{
    ExtractionConfig, detect_mime_type, detect_mime_type_from_bytes, extract_bytes_sync,
};
use std::{
    fmt::Write as _,
    io::{Cursor, Read},
};

const PREVIEW: usize = 400_000;
const ENTRY: usize = 512 * 1024;
const ARCHIVE: usize = 16 * 1024 * 1024;

pub(super) fn parse(doc: &[u8], ext: &str) -> Result<String> {
    let sniffed = detect_mime_type_from_bytes(doc).ok();
    let declared = detect_mime_type(format!("document.{ext}"), false).ok();
    let mut tried = None;
    for mime in [declared, sniffed].into_iter().flatten() {
        if tried.as_ref() == Some(&mime)
            || matches!(
                mime.as_str(),
                "application/octet-stream" | "application/pdf" | "text/plain"
            )
            || mime.starts_with("image/")
        {
            continue;
        }
        let cfg = ExtractionConfig {
            use_cache: false,
            enable_quality_processing: false,
            disable_ocr: true,
            max_concurrent_extractions: Some(1),
            extraction_timeout_secs: Some(18),
            security_limits: Some(Default::default()),
            ..Default::default()
        };
        if let Ok(result) = extract_bytes_sync(doc, &mime, &cfg) {
            let mut text = result.content;
            for t in result.tables {
                if text.len() > PREVIEW * 4 {
                    break;
                }
                if !t.markdown.is_empty() && !text.contains(&t.markdown) {
                    text.push('\n');
                    text.push_str(&t.markdown);
                }
            }
            if !text.trim().is_empty() {
                return Ok(text);
            }
        }
        tried = Some(mime);
    }
    Ok(String::new())
}

fn member(text: &mut String, name: &str, len: u64, bytes: impl Read, left: &mut usize) {
    let label = name
        .chars()
        .filter(|c| !c.is_control())
        .take(512)
        .collect::<String>();
    let _ = writeln!(text, "\n## {label}（{len} 字节）");
    if *left == 0 || text.len() >= PREVIEW * 4 || len == 0 {
        return;
    }
    let mut data = Vec::new();
    if bytes
        .take((*left).min(ENTRY) as u64)
        .read_to_end(&mut data)
        .is_err()
    {
        text.push_str("未能解压此项。\n");
        return;
    }
    *left -= data.len();
    if let Some(plain) = agent_domain::formats::text_bytes(name, &data) {
        text.extend(plain.chars().take(60_000));
        if (data.len() as u64) < len || plain.chars().count() > 60_000 {
            text.push_str("\n（节选）")
        }
        text.push('\n');
    } else {
        text.push_str("二进制条目，未读取正文。\n");
    }
}

fn zip_index(data: &[u8]) -> Result<String> {
    let mut zip = zip::ZipArchive::new(Cursor::new(data))?;
    let mut left = ARCHIVE;
    let mut index = format!("压缩包共 {} 项\n", zip.len());
    for i in 0..zip.len().min(10_000) {
        if index.len() >= PREVIEW * 4 {
            break;
        }
        match zip.by_index(i) {
            Ok(f)
                if f.is_file()
                    && f.enclosed_name().is_some()
                    && !f.is_symlink()
                    && crate::members::safe(f.name()) =>
            {
                let name = f.name().to_owned();
                member(&mut index, &name, f.size(), f, &mut left)
            }
            Ok(_) => {}
            Err(_) => index.push_str("加密或无法打开的条目。\n"),
        }
    }
    Ok(index)
}

fn tar_index(data: impl Read) -> Result<String> {
    let mut archive = tar::Archive::new(data.take((ARCHIVE * 8) as u64));
    let mut left = ARCHIVE;
    let mut index = String::from("压缩包目录\n");
    for f in archive.entries()?.take(10_000) {
        if index.len() >= PREVIEW * 4 {
            break;
        }
        let f = f?;
        if !f.header().entry_type().is_file() {
            continue;
        }
        let name = f.path()?;
        if name.is_absolute()
            || name
                .components()
                .any(|c| c == std::path::Component::ParentDir)
        {
            continue;
        }
        let name = name.to_string_lossy().into_owned();
        if crate::members::safe(&name) {
            member(&mut index, &name, f.size(), f, &mut left);
        }
    }
    Ok(index)
}

pub(super) fn read(bytes: &[u8], ext: &str, take: usize) -> Result<String> {
    ensure!(!bytes.is_empty());
    let plain = if bytes.starts_with(b"PK\x03\x04")
        && !matches!(
            ext,
            "docx"
                | "docm"
                | "dotx"
                | "odt"
                | "xlsx"
                | "xlsb"
                | "xlsm"
                | "xltx"
                | "ods"
                | "pptx"
                | "ppsx"
                | "pptm"
                | "odp"
                | "epub"
                | "pages"
                | "key"
                | "numbers"
        ) {
        zip_index(bytes)?
    } else if bytes.get(257..262) == Some(b"ustar") {
        tar_index(bytes)?
    } else if bytes.starts_with(b"\x1f\x8b") {
        let mut data = Vec::new();
        flate2::read::GzDecoder::new(bytes)
            .take(ARCHIVE as u64)
            .read_to_end(&mut data)?;
        if data.get(257..262) == Some(b"ustar") {
            tar_index(flate2::read::GzDecoder::new(bytes))?
        } else {
            agent_domain::formats::text_bytes("contents", &data)
                .unwrap_or_default()
                .into_owned()
        }
    } else {
        parse(bytes, ext)?
    };
    Ok(plain
        .chars()
        .filter(|c| !c.is_control() || c.is_whitespace())
        .take(take)
        .collect())
}
