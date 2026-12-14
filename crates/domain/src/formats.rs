//! Classify the actual bytes. A file name is a hint for containers and
//! legacy text encodings, never permission to run anything.
use encoding_rs::{Encoding, GB18030, UTF_16BE, UTF_16LE, WINDOWS_1252};
use std::borrow::Cow;
mod stream;
pub use stream::{Probe, TextDecoder, complete_prefix};

const BINARY: &str = "application/octet-stream";

fn text_like(s: &str) -> bool {
    !s.contains('\0')
        && s.chars()
            .take(8192)
            .filter(|c| c.is_control() && !c.is_whitespace())
            .count()
            <= 2
}

pub fn text_bytes<'a>(name: &str, data: &'a [u8]) -> Option<Cow<'a, str>> {
    let ext = name
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let decode = |enc: &'static Encoding, bytes: &'a [u8]| {
        enc.decode_without_bom_handling_and_without_replacement(bytes)
    };
    if let Some((encoding, n)) = Encoding::for_bom(data) {
        return decode(encoding, &data[n..]).filter(|s| text_like(s));
    }
    if !data.contains(&0) {
        if let Ok(s) = std::str::from_utf8(data) {
            return text_like(s).then_some(Cow::Borrowed(s));
        }
        if matches!(
            ext.as_str(),
            "txt"
                | "csv"
                | "tsv"
                | "md"
                | "log"
                | "dat"
                | "asc"
                | "ini"
                | "conf"
                | "html"
                | "htm"
                | "xml"
                | "tex"
                | "bib"
                | "srt"
                | "json"
                | "c"
                | "cpp"
                | "h"
                | "py"
                | "m"
                | "rs"
                | "pas"
                | "bat"
                | "v"
                | "tab"
                | "s"
                | "ts"
                | "js"
                | "ps1"
                | "lua"
                | "java"
                | "sql"
                | "properties"
                | "yaml"
                | "yml"
                | "css"
                | "rtf"
        ) {
            return decode(GB18030, data)
                .or_else(|| decode(WINDOWS_1252, data))
                .filter(|s| text_like(s));
        }
    } else if data.len() >= 8 && data.len().is_multiple_of(2) {
        // Some lab instruments write a UTF-16 TSV with no BOM.
        let sample = &data[..data.len().min(8192)];
        let mut zeros = [0usize; 2];
        for (i, b) in sample.iter().enumerate() {
            if *b == 0 {
                zeros[i % 2] += 1;
            }
        }
        let encoding = if zeros[1] > sample.len() / 6 && zeros[0] == 0 {
            UTF_16LE
        } else if zeros[0] > sample.len() / 6 && zeros[1] == 0 {
            UTF_16BE
        } else {
            return None;
        };
        return decode(encoding, data).filter(|s| text_like(s));
    }
    None
}

pub(super) fn classify<'a>(name: &str, data: &'a [u8]) -> (&'static str, Option<Cow<'a, str>>) {
    let ext = name
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if data.starts_with(b"%PDF-") {
        return ("application/pdf", None);
    }
    if data.starts_with(b"PK\x03\x04") || data.starts_with(b"PK\x05\x06") {
        let mime = match ext.as_str() {
            "docx" | "docm" | "dotx" => {
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
            }
            "xlsx" | "xlsm" | "xltx" => {
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
            }
            "xlsb" => "application/vnd.ms-excel.sheet.binary.macroenabled.12",
            "pptx" | "pptm" | "ppsx" => {
                "application/vnd.openxmlformats-officedocument.presentationml.presentation"
            }
            "odt" => "application/vnd.oasis.opendocument.text",
            "ods" => "application/vnd.oasis.opendocument.spreadsheet",
            "odp" => "application/vnd.oasis.opendocument.presentation",
            "epub" => "application/epub+zip",
            "pages" => "application/vnd.apple.pages",
            "key" => "application/vnd.apple.keynote",
            "numbers" => "application/vnd.apple.numbers",
            _ => "application/zip",
        };
        return (mime, None);
    }
    if data.starts_with(b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1") {
        return (
            match ext.as_str() {
                "doc" => "application/msword",
                "ppt" | "pps" => "application/vnd.ms-powerpoint",
                "xls" => "application/vnd.ms-excel",
                "msg" => "application/vnd.ms-outlook",
                "hwp" => "application/x-hwp",
                _ => BINARY,
            },
            None,
        );
    }
    if data.starts_with(b"{\\rtf") {
        return ("application/rtf", None);
    }
    if ext == "eml" {
        return ("message/rfc822", None);
    }
    if ext == "mbox" {
        return ("application/mbox", None);
    }
    if data.starts_with(b"SQLite format 3\0") {
        return ("application/vnd.sqlite3", None);
    }
    if let Some(t) = infer::get(data) {
        let mime = t.mime_type();
        if !matches!(
            mime,
            "text/html"
                | "text/xml"
                | "text/plain"
                | "application/xml"
                | "application/json"
                | "image/svg+xml"
        ) && !mime.starts_with("text/")
        {
            return (mime, None);
        }
    }
    if let Some(text) = text_bytes(name, data) {
        return (
            match ext.as_str() {
                "md" | "markdown" | "mdx" => "text/markdown",
                _ => "text/plain",
            },
            Some(text),
        );
    }
    (BINARY, None)
}

/// Decode a window at a UTF-8 byte position even for a UTF-16 or GB18030
/// original. This never allocates a second full-size copy of the file.
pub fn text_window(bytes: &[u8], start: usize, size: usize) -> Option<(usize, String, bool)> {
    use encoding_rs::CoderResult;
    let encoding = Encoding::for_label(Probe::detect(bytes).as_bytes())?;
    let mut decoder = encoding.new_decoder_with_bom_removal();
    let mut buf = vec![0u8; 65536];
    let mut rest = bytes;
    let mut at = 0;
    let mut offset = None;
    let mut out = String::new();
    loop {
        let (why, read, written, errors) = decoder.decode_to_utf8(rest, &mut buf, true);
        if errors {
            return None;
        }
        let data = std::str::from_utf8(&buf[..written]).ok()?;
        let done = matches!(why, CoderResult::InputEmpty);
        if at + written >= start {
            let begin = data.ceil_char_boundary(start.saturating_sub(at));
            let end = data.ceil_char_boundary(
                begin
                    .saturating_add(size.saturating_sub(out.len()))
                    .min(written),
            );
            offset.get_or_insert(at + begin);
            out.push_str(&data[begin..end]);
            if out.len() >= size || done {
                return Some((offset?, out, !done || end < written));
            }
        }
        if done || read + written == 0 {
            return None;
        }
        rest = &rest[read..];
        at += written;
    }
}

pub fn wants_extraction(mime: &str) -> bool {
    !mime.starts_with("text/")
        && !mime.starts_with("image/")
        && !mime.starts_with("audio/")
        && !mime.starts_with("video/")
        && !matches!(
            mime,
            "application/pdf" | "application/x-dosexec" | "application/x-executable"
        )
}

/// Original image bytes avoid a lossy conversion for screenshots and text.
/// Only the model request is bounded. Larger originals remain in the library.
pub fn original_photo(doc: &agent_protocol::Document) -> bool {
    can_send_image(&doc.mime) && (1..=8 * 1024 * 1024).contains(&doc.size)
}

pub fn can_send_image(mime: &str) -> bool {
    matches!(
        mime,
        "image/png" | "image/jpeg" | "image/gif" | "image/webp"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_text_has_seekable_utf8_boundaries() {
        let mut text = "原件\n".repeat(50000);
        let last = text.len();
        text.push_str("标记与单位");
        for bytes in [
            GB18030.encode(&text).0.to_vec(),
            std::iter::once(0xfeffu16)
                .chain(text.encode_utf16())
                .flat_map(u16::to_le_bytes)
                .collect(),
        ] {
            assert_eq!(
                text_window(&bytes, last + 1, 4),
                Some((last + 3, "记与".into(), true))
            );
            assert_eq!(
                text_window(&bytes, last, 20),
                Some((last, "标记与单位".into(), false))
            );
        }
    }

    #[test]
    fn unknown_sources_and_encoded_data_are_readable() {
        for file in [
            "CMakeLists.txt",
            "README",
            "模拟.zmx",
            "log.abc987",
            "实验.f90",
            "main.swift",
            "test.m",
            "run.R",
            "index.tsx",
            "Dockerfile",
            "数据.rst",
            "a.svg",
        ] {
            assert_eq!(
                classify(file, "焦距 ≈ 10.2\n".as_bytes()).1.unwrap(),
                "焦距 ≈ 10.2\n"
            )
        }
        let t = "波长\t能量\n450\t0.1";
        assert_eq!(classify("仪器.csv", &GB18030.encode(t).0).1.unwrap(), t);
        let mut raw = vec![255, 254];
        raw.extend(t.encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(classify("测量.tsv", &raw).1.unwrap(), t);
        assert!(
            classify("foo.dat", &[0, 1, 2, 0, 0, 0, 255, 1, 12, 155, 200, 32])
                .1
                .is_none()
        );
        assert_eq!(classify("test.zip", b"PK\x03\x04x").0, "application/zip");
    }
}
