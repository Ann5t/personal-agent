//! Search inside ordinary archives, including files beyond the quick index.
//! A cursor identifies a member and decoded byte offset. It is opaque to
//! clients. Only the matched snippets, never the full batch, cross the wire.
use super::{Entry, Matches, Search, reader::Chunk};
use agent_protocol::Document;
use agent_storage::Store;
use anyhow::{Result, ensure};
use serde::Deserialize;

#[derive(Deserialize)]
struct Batch {
    entries: Vec<Window>,
    next: Option<[usize; 2]>,
    skipped: usize,
}
#[derive(Deserialize)]
struct Window {
    entry: Entry,
    offset: usize,
    next: usize,
    more: bool,
    text: String,
}

// Leave space for 1 GiB per member (the reader's scan limit is 512 MiB).
// The cursor still fits in a JS integer for over 8 million entries.
const SPAN: usize = 1 << 30;
fn cursor(id: usize, offset: usize) -> Result<usize> {
    ensure!(offset < SPAN && id <= 8_388_607, "超出压缩包检索范围。");
    Ok(id * SPAN + offset)
}

impl Search {
    pub(super) fn archive(
        &self,
        db: &Store,
        doc: &Document,
        start: usize,
        limit: usize,
        budget: usize,
    ) -> Result<Matches> {
        let file = db.original(&doc.id, doc.version)?;
        let mut output = Matches {
            hits: vec![],
            next: Some(start),
            scanned: 0,
            skipped: 0,
            preview: false,
        };
        // A packet can contain many empty or unreadable entries. Bound
        // work even when the amount of decoded text is negligible.
        for _ in 0..8 {
            let Some(pos) = output.next.take() else { break };
            let id = (pos / SPAN).max(1);
            let (body, _) = agent_runner::paper::member(
                file.try_clone()?,
                "scan",
                id,
                pos % SPAN,
                (budget - output.scanned).min(1024 * 1024),
            )?;
            let batch: Batch = serde_json::from_str(&body)?;
            output.skipped += batch.skipped;
            let mut pending = batch.entries.into_iter().peekable();
            while let Some(w) = pending.next() {
                let mut part = Some(Chunk {
                    offset: w.offset,
                    next: w.next,
                    text: w.text,
                    more: w.more,
                    first_page: None,
                    excerpt: true,
                });
                let found = self.scan(
                    |_, _| {
                        part.take()
                            .ok_or_else(|| anyhow::anyhow!("请继续检索下一段。"))
                    },
                    w.offset,
                    limit - output.hits.len(),
                    1,
                )?;
                for mut hit in found.hits {
                    hit.entry = Some(w.entry.clone());
                    output.hits.push(hit);
                }
                output.scanned += found.scanned;
                if let Some(at) = found.next {
                    output.next = Some(cursor(w.entry.id, at)?);
                } else if let Some(item) = pending.peek() {
                    output.next = Some(cursor(item.entry.id, item.offset)?);
                } else {
                    output.next = None;
                }
                if output.hits.len() >= limit || output.scanned >= budget {
                    break;
                }
            }
            if output.next.is_none()
                && let Some([entry, at]) = batch.next
            {
                output.next = Some(cursor(entry, at)?)
            }
            ensure!(output.next.is_none_or(|n| n > pos), "检索位置没有前进。");
            if output.hits.len() >= limit || output.scanned >= budget {
                break;
            }
        }
        Ok(output)
    }
}
