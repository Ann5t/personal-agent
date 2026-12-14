//! Non UTF-8 originals. The client, search tools and references all use
//! decoded UTF-8 offsets. Keep a rolling window between overlapping reads.
use super::reader::Chunk;
use agent_domain::formats::TextDecoder;
use agent_protocol::{Document, FILE_PART_BYTES};
use agent_storage::Store;
use anyhow::{Context, Result, ensure};

pub(super) struct Decoded {
    decoder: TextDecoder,
    raw: usize,
    offset: usize,
    buf: String,
}

impl Decoded {
    pub fn new(label: &str) -> Result<Self> {
        Ok(Self {
            decoder: TextDecoder::new(label).context("无法识别原文件的编码。")?,
            raw: 0,
            offset: 0,
            buf: String::new(),
        })
    }
    pub fn chunk(&mut self, db: &Store, d: &Document, start: usize, size: usize) -> Result<Chunk> {
        ensure!(start >= self.offset, "请从上次读取的位置继续。");
        let goal = start.saturating_add(size).saturating_add(4);
        while self.raw < d.size as usize && self.offset + self.buf.len() < goal {
            let chunk = db.document_part(&d.id, d.version, self.raw as i64, FILE_PART_BYTES)?;
            ensure!(!chunk.is_empty());
            self.raw += chunk.len();
            self.decoder
                .append(&chunk, self.raw == d.size as usize, &mut self.buf)
                .context("无法解码这段文字，可按字节读取原件。")?;
            // A random access request may seek past hundreds of parts.
            if self.offset + self.buf.len() <= start {
                self.offset += self.buf.len();
                self.buf.clear();
            }
        }
        ensure!(start <= self.offset + self.buf.len(), "位置超出正文范围。");
        let at = self.buf.ceil_char_boundary(start - self.offset);
        let end = self
            .buf
            .ceil_char_boundary(at.saturating_add(size).min(self.buf.len()));
        let next = self.offset + end;
        let part = Chunk {
            text: self.buf[at..end].to_owned(),
            offset: self.offset + at,
            next,
            more: end < self.buf.len() || self.raw < d.size as usize,
            excerpt: false,
            first_page: None,
        };
        if at >= FILE_PART_BYTES {
            self.buf.drain(..at);
            self.offset += at;
        }
        Ok(part)
    }
}
