//! A bounded batch of decoded windows. The search string never appears in
//! a command line, an environment variable or a temporary file.
use super::{Request, label};
use anyhow::Result;
use serde_json::{Value, json};
use std::io::{Read, Write};

const ITEMS: usize = 128;
const MAX_TEXT: usize = 1024 * 1024;

pub(super) struct Batch {
    first: usize,
    offset: usize,
    remaining: usize,
    examined: usize,
    expanded: u64,
    skipped: usize,
    next: Option<[usize; 2]>,
    entries: Vec<Value>,
}

impl Batch {
    pub(super) fn new(first: usize, offset: usize, size: usize) -> Self {
        Self {
            first: first.max(1),
            offset,
            remaining: size.clamp(4096, MAX_TEXT),
            examined: 0,
            expanded: 0,
            skipped: 0,
            next: None,
            entries: vec![],
        }
    }

    pub(super) fn consume(
        &mut self,
        id: usize,
        name: &str,
        size: u64,
        bytes: &mut dyn Read,
    ) -> Result<bool> {
        if id < self.first || size == 0 {
            return Ok(false);
        }
        let start = if id == self.first { self.offset } else { 0 };
        if self.examined >= ITEMS || self.remaining < 4096 || self.expanded >= super::DECODE {
            self.next = Some([id, start]);
            return Ok(true);
        }
        self.examined += 1;
        let suffix = name
            .rsplit('.')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        // Leave embedded media for read_archive image / hex. No nested archive
        // expansion just to find a word in source code or notes.
        if matches!(
            suffix.as_str(),
            "zip"
                | "rar"
                | "gz"
                | "7z"
                | "tar"
                | "exe"
                | "dll"
                | "png"
                | "jpeg"
                | "jpg"
                | "webp"
                | "gif"
                | "tif"
                | "tiff"
                | "mp4"
                | "wav"
                | "mp3"
                | "flac"
                | "avi"
                | "webm"
        ) {
            self.skipped += 1;
            return Ok(false);
        }
        let req = Request {
            mode: "view",
            entry: id,
            start,
            size: self.remaining,
        };
        self.expanded += size.min(super::DECODE);
        let mut body = Vec::new();
        if req.handle(name, size, bytes, &mut body).is_err() {
            self.skipped += 1;
            return Ok(false);
        }
        let mut part: Value = serde_json::from_slice(&body)?;
        part["entry"] = json!({"id":id,"name":label(name),"size":size});
        let more = part["more"] == true;
        if more {
            self.next = Some([id, part["next"].as_u64().unwrap_or(0) as usize]);
        }
        self.remaining = self
            .remaining
            .saturating_sub(part["text"].as_str().map_or(0, str::len));
        self.entries.push(part);
        Ok(more)
    }
    pub(super) fn write(self, out: impl Write) -> Result<()> {
        serde_json::to_writer(
            out,
            &json!({"entries":self.entries,"skipped":self.skipped,"next":self.next}),
        )?;
        Ok(())
    }
}
