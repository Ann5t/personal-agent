//! Keep large text edits as a piece table over an immutable file revision.
//! A persisted goal stores the replacement strings, never a truncated copy
//! of the old text. Verification, reviewing and delivery use the same reader.
use super::{Catalog, Edit, Outcome, Workspace};
use agent_protocol::{Citation, Document};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
};

const UTF8: &str = "原件含非 UTF-8 字节或二进制内容，不能按普通文本修改。";
const UNIQUE: &str = "未找到唯一对应的原文。请先核对文件并补充定位内容。";

#[derive(Serialize, Deserialize, Clone)]
enum Piece {
    Original { start: u64, len: u64 },
    Added(String),
}
impl Piece {
    fn len(&self) -> u64 {
        match self {
            Self::Original { len, .. } => *len,
            Self::Added(s) => s.len() as u64,
        }
    }
    fn slice(&self, start: u64, end: u64) -> Result<Self> {
        ensure!(start <= end && end <= self.len(), "原稿位置失效。");
        Ok(match self {
            Self::Original { start: offset, .. } => Self::Original {
                start: offset + start,
                len: end - start,
            },
            Self::Added(s) => Self::Added(
                s.get(start as usize..end as usize)
                    .context(UTF8)?
                    .to_owned(),
            ),
        })
    }
}

#[derive(Serialize, Deserialize, Clone)]
pub(super) struct Patch {
    pub source: Citation,
    pieces: Vec<Piece>,
    pub deliver: bool,
    pub reason: String,
}
pub(super) struct Reader<'a> {
    file: File,
    remaining: &'a [Piece],
    offset: u64,
}

impl Read for Reader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        while let Some((p, tail)) = self.remaining.split_first() {
            if self.offset == p.len() {
                self.remaining = tail;
                self.offset = 0;
                continue;
            }
            let n = (buf.len() as u64).min(p.len() - self.offset) as usize;
            match p {
                Piece::Original { start, .. } => {
                    if self.offset == 0 {
                        self.file.seek(SeekFrom::Start(*start))?;
                    }
                    self.file.read_exact(&mut buf[..n])?;
                }
                Piece::Added(s) => buf[..n]
                    .copy_from_slice(&s.as_bytes()[self.offset as usize..self.offset as usize + n]),
            }
            self.offset += n as u64;
            return Ok(n);
        }
        Ok(0)
    }
}

// The portion [0..advance] is new on each iteration. The overlap supports
// matches crossing both a storage part and a multibyte character boundary.
fn chunks(
    mut r: impl Read,
    overlap: usize,
    mut visit: impl FnMut(&str, usize) -> Result<bool>,
) -> Result<()> {
    let block = 65_536.max(overlap);
    let mut bytes = vec![0; block + overlap + 4];
    let mut used = 0;
    loop {
        let mut end = false;
        while used < bytes.len() {
            let n = r.read(&mut bytes[used..])?;
            if n == 0 {
                end = true;
                break;
            }
            used += n;
        }
        let body = match std::str::from_utf8(&bytes[..used]) {
            Ok(s) => s,
            Err(e) if !end && e.error_len().is_none() => {
                std::str::from_utf8(&bytes[..e.valid_up_to()])?
            }
            _ => anyhow::bail!(UTF8),
        };
        ensure!(!body.contains('\0'), UTF8);
        let advance = if end {
            body.len()
        } else {
            body.floor_char_boundary(block)
        };
        if !visit(body, advance)? || end {
            break;
        }
        bytes.copy_within(advance..used, 0);
        used -= advance;
    }
    Ok(())
}
fn position(reader: impl Read, needle: &str) -> Result<u64> {
    ensure!(!needle.is_empty(), UNIQUE);
    let mut at = 0;
    let mut found = None;
    chunks(reader, needle.len(), |s, n| {
        if let Some(i) = s.find(needle).filter(|&i| i < n) {
            ensure!(found.is_none(), UNIQUE);
            found = Some(at + i as u64);
            let next = s.ceil_char_boundary(i + 1);
            ensure!(!s[next..].contains(needle), UNIQUE)
        }
        at += n as u64;
        Ok(true)
    })?;
    found.context(UNIQUE)
}

impl Patch {
    fn new(d: &Document) -> Self {
        Self {
            source: d.citation(),
            pieces: vec![Piece::Original {
                start: 0,
                len: d.size as u64,
            }],
            deliver: false,
            reason: String::new(),
        }
    }
    pub fn len(&self) -> u64 {
        self.pieces.iter().map(Piece::len).sum()
    }
    pub fn reader(&self, catalog: &Catalog) -> Result<Reader<'_>> {
        ensure!(
            catalog.can_reuse(&self.source),
            "文件权限或版本已变化，已停止处理。"
        );
        let file = catalog
            .store()
            .original(&self.source.id, self.source.version)?;
        Ok(Reader {
            file,
            remaining: &self.pieces,
            offset: 0,
        })
    }
    fn replace(&mut self, start: u64, end: u64, text: String) -> Result<()> {
        ensure!(start < end && end <= self.len(), "替换位置无效。");
        let mut pieces = vec![];
        let mut replacement = (!text.is_empty()).then_some(Piece::Added(text));
        let mut at = 0;
        for p in &self.pieces {
            let tail = at + p.len();
            if at < start {
                pieces.push(p.slice(0, p.len().min(start - at))?)
            }
            if tail >= start
                && let Some(add) = replacement.take()
            {
                pieces.push(add)
            }
            if tail > end {
                pieces.push(p.slice(end.saturating_sub(at), p.len())?)
            }
            at = tail
        }
        self.pieces = pieces;
        self.deliver = true;
        Ok(())
    }
    pub fn excerpt(&self, catalog: &Catalog, mut skip: usize) -> Result<String> {
        let mut out = String::new();
        let mut left = 16_000;
        chunks(self.reader(catalog)?, 0, |s, n| {
            let s = &s[..n];
            let len = s.chars().count();
            if len > skip {
                out.extend(s.chars().skip(skip).take(left));
                left = left.saturating_sub(len - skip);
            }
            skip = skip.saturating_sub(len);
            Ok(left > 0)
        })?;
        Ok(out)
    }
    pub fn find(
        &self,
        catalog: &Catalog,
        query: &str,
        mut hit: impl FnMut(usize, &str),
    ) -> Result<()> {
        let mut line = 1;
        let mut previous = 0;
        chunks(self.reader(catalog)?, query.len() + 220, |s, n| {
            let mut from = 0;
            while let Some(i) = s[from..].find(query).map(|i| from + i).filter(|i| *i < n) {
                line += s.as_bytes()[from..i]
                    .iter()
                    .filter(|v| **v == b'\n')
                    .count();
                if line != previous {
                    let start = s.ceil_char_boundary(i.saturating_sub(60));
                    let part = &s[start..i];
                    let begin = part.rfind('\n').map_or(start, |x| x + start + 1);
                    hit(line, s[begin..].split('\n').next().unwrap_or(""));
                    previous = line;
                }
                from = s[i..n].find('\n').map_or(n, |k| i + k + 1);
                if from < n || s[..n].ends_with('\n') {
                    line += 1;
                }
            }
            line += s.as_bytes()[from..n]
                .iter()
                .filter(|v| **v == b'\n')
                .count();
            Ok(true)
        })
    }
}

impl Workspace {
    pub(super) fn stream_edit(
        &mut self,
        catalog: &Catalog,
        d: &Document,
        q: Edit,
    ) -> Result<Outcome> {
        self.check_path(&d.name)?;
        ensure!(
            !self.copies.contains_key(&d.name) && self.tree.is_none(),
            "已有同名草稿或目录。"
        );
        let mut patch = self
            .patches
            .get(&d.name)
            .cloned()
            .unwrap_or_else(|| Patch::new(d));
        ensure!(
            patch.source.id == d.id && patch.source.version == d.version,
            "同名草稿的来源不同。"
        );
        let start = position(patch.reader(catalog)?, &q.before)?;
        patch.replace(start, start + q.before.len() as u64, q.after)?;
        patch.reason = agent_domain::summary(&q.reason, 140);
        let mut out = Outcome::text(
            format!("已修改 {} 的副本", d.name),
            format!(
                "在字节位置 {start} 完成唯一替换，副本共 {} 字节。其余原始字节完整保留，采用之前原件不变。",
                patch.len()
            ),
        );
        out.sources.push(d.citation());
        self.patches.insert(d.name.clone(), patch);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unique_match_crosses_chunks_and_utf8() {
        let data = format!("{}开头中间结尾{}", "a".repeat(65534), "字".repeat(40001));
        assert_eq!(position(data.as_bytes(), "开头中间").unwrap(), 65534);
        assert!(position("aaa".as_bytes(), "aa").is_err());
        assert!(position(data.as_bytes(), "字").is_err());
        assert!(position(b"abc\xfe".as_slice(), "a").is_err());
    }
}
