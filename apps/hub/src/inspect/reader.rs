//! Read a version-pinned snapshot for one operation. A phone's quick index
//! may contain any prefix, even when a book is short. It never establishes EOF.
use agent_protocol::Document;
use agent_storage::Store;
#[cfg(not(target_os = "android"))]
use anyhow::Context;
use anyhow::{Result, ensure};

#[derive(serde::Serialize)]
pub(crate) struct Chunk {
    pub(crate) text: String,
    pub(crate) offset: usize,
    pub(crate) next: usize,
    pub(crate) more: bool,
    pub(crate) excerpt: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) first_page: Option<usize>,
}

pub(crate) fn text(db: &Store, d: &Document, start: usize, size: usize) -> Result<Chunk> {
    Reader::new(db, d).chunk(start, size)
}

pub(crate) fn preview_text(db: &Store, d: &Document, start: usize, size: usize) -> Result<Chunk> {
    ensure!(
        d.mime == "application/pdf",
        "预览文字仅用于 PDF，请用 text 读取原文。"
    );
    Reader::new(db, d).indexed(start, size)
}

pub(super) struct Reader<'a> {
    db: &'a Store,
    doc: &'a Document,
    #[cfg(not(target_os = "android"))]
    file: Option<std::fs::File>,
    preview: Option<String>,
    encoding: Option<String>,
    decoded: Option<super::encoded::Decoded>,
    #[cfg(not(target_os = "android"))]
    pdf_native: Option<bool>,
}

impl<'a> Reader<'a> {
    pub(super) fn new(db: &'a Store, doc: &'a Document) -> Self {
        Self {
            db,
            doc,
            #[cfg(not(target_os = "android"))]
            file: None,
            preview: None,
            encoding: None,
            decoded: None,
            #[cfg(not(target_os = "android"))]
            pdf_native: None,
        }
    }

    #[cfg(not(target_os = "android"))]
    fn original(&mut self) -> Result<std::fs::File> {
        let file = match &self.file {
            Some(file) => file,
            None => self
                .file
                .insert(self.db.original(&self.doc.id, self.doc.version)?),
        };
        Ok(file.try_clone()?)
    }

    pub(super) fn chunk(&mut self, start: usize, size: usize) -> Result<Chunk> {
        let db = self.db;
        let d = self.doc;
        // Large UTF-8 originals are ranged directly. The discovery index is
        // never treated as the end of an original text file.
        if d.mime.starts_with("text/") {
            if self.encoding.is_none() {
                self.encoding = Some(db.text_encoding(&d.id, d.version)?.unwrap_or_default());
            }
            let label = self.encoding.as_deref().unwrap_or_default();
            if !label.is_empty() && label != "UTF-8" {
                if self.decoded.is_none() {
                    self.decoded = Some(super::encoded::Decoded::new(label)?)
                }
                if let Some(decoder) = self.decoded.as_mut() {
                    return decoder.chunk(db, d, start, size);
                }
            }
            if label == "UTF-8" {
                let size = size.min(agent_protocol::FILE_PART_BYTES - 8);
                let total = d.size as usize;
                ensure!(start <= total, "位置超出原文范围。");
                let bytes = db.document_part(&d.id, d.version, start as i64, size + 4)?;
                let n = bytes
                    .iter()
                    .take(3)
                    .take_while(|b| **b & 0xc0 == 0x80)
                    .count();
                let part = &bytes[n..];
                let part = match std::str::from_utf8(part) {
                    Ok(s) => Some(s),
                    Err(e) if e.error_len().is_none() => {
                        std::str::from_utf8(&part[..e.valid_up_to()]).ok()
                    }
                    _ => None,
                };
                if let Some(part) = part {
                    let end = part.ceil_char_boundary(size.min(part.len()));
                    let next = start + n + end;
                    return Ok(Chunk {
                        text: part[..end].to_string(),
                        offset: start + n,
                        next,
                        more: next < total,
                        excerpt: false,
                        first_page: None,
                    });
                }
            }
        }

        #[cfg(not(target_os = "android"))]
        if d.mime == "application/pdf" && self.pdf_native != Some(false) {
            // Do not switch from a native offset to a preview offset halfway
            // through a long read. The two extractors can differ in whitespace.
            let file = self.original()?;
            match agent_runner::paper::pdf_window(file, 1, 0, start, size) {
                Ok(found) if !found.text.trim().is_empty() || found.more || start > 0 => {
                    self.pdf_native = Some(true);
                    return Ok(Chunk {
                        offset: found.offset,
                        next: found.offset + found.text.len(),
                        first_page: Some(found.page),
                        text: found.text,
                        more: found.more,
                        excerpt: true,
                    });
                }
                Err(e) if self.pdf_native == Some(true) || d.summary.is_empty() => {
                    return Err(e);
                }
                _ => self.pdf_native = Some(false),
            }
        }
        self.indexed(start, size)
    }

    pub(super) fn preview_layer(&self) -> bool {
        self.doc.mime == "application/pdf" && self.preview.is_some()
    }

    pub(super) fn indexed(&mut self, start: usize, size: usize) -> Result<Chunk> {
        let d = self.doc;
        if self.preview.is_none() {
            self.preview = Some(self.db.content(&d.id, Some(d.version))?.text);
        }
        let plain = self.preview.as_deref().unwrap_or_default();
        #[cfg(not(target_os = "android"))]
        if start.saturating_add(size) >= plain.len()
            && plain.chars().count() >= 400_000
            && d.mime != "application/pdf"
        {
            let snapshot = self.original()?;
            let (offset, text, more) = agent_runner::paper::text_window(
                snapshot,
                &d.name,
                d.mime.starts_with("text/"),
                start,
                size,
            )
            .context("超出可解码的范围，请按字节读取原件。")?;
            return Ok(Chunk {
                offset,
                next: offset + text.len(),
                text,
                more,
                excerpt: !d.mime.starts_with("text/"),
                first_page: None,
            });
        }
        ensure!(start <= plain.len(), "位置超出可读正文范围。");
        let at = plain.ceil_char_boundary(start);
        let end = plain.ceil_char_boundary(at.saturating_add(size).min(plain.len()));
        Ok(Chunk {
            text: plain[at..end].to_owned(),
            offset: at,
            next: end,
            more: end < plain.len(),
            excerpt: true,
            first_page: (d.mime == "application/pdf")
                .then(|| 1 + plain[..at].matches('\x0c').count()),
        })
    }
}
