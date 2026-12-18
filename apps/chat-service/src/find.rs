//! Search is a local explicit action. A hit points to a turn, not just to a room.
use anyhow::{Result, ensure};
use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc::SyncSender,
    },
};

const PAGE: usize = 24;
const FLANK: usize = 25;

fn preview_line(text: &str) -> &str {
    let trimmed = text.trim_start();
    let heading = trimmed.trim_start_matches('#');
    match trimmed.len() - heading.len() {
        1..=6 => heading.strip_prefix(' ').unwrap_or(trimmed),
        _ => trimmed,
    }
}

fn excerpt(text: &str, terms: &[String]) -> Option<String> {
    let lower = text.to_lowercase();
    let mut at = lower.len();
    for term in terms {
        at = at.min(lower.find(term)?);
    }
    let start = lower[..at].chars().count().saturating_sub(FLANK);
    let piece = text.chars().skip(start).take(FLANK * 3).collect::<String>();
    let after = text.chars().nth(start + FLANK * 3).is_some();
    Some(format!(
        "{}{}{}",
        if start > 0 { "…" } else { "" },
        piece
            .lines()
            .map(preview_line)
            .flat_map(str::split_whitespace)
            .collect::<Vec<_>>()
            .join(" "),
        if after { "…" } else { "" }
    ))
}

fn page(
    db: &Connection,
    phrase: &str,
    trash: bool,
    before: i64,
    obsolete: impl Fn() -> bool,
) -> Result<Value> {
    let terms = phrase
        .split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>();
    ensure!(!terms.is_empty() && before >= 0, "invalid query");
    let mut stmt=db.prepare("SELECT t.seq,r.id,r.title,r.project,r.folder,coalesce(p.name,''),t.prompt,t.reply,
            t.seq=r.last_seq, d.initial FROM turns t JOIN rooms r ON t.room=r.id
            LEFT JOIN projects p ON p.id=r.project LEFT JOIN discoveries d ON d.room=r.id
            WHERE (?1=0 OR t.seq<?1) AND (r.folder='trash')=?2
            AND NOT EXISTS (SELECT 1 FROM source_news n WHERE n.room=t.room AND n.retired=1 AND d.initial=t.seq)
            ORDER BY t.seq DESC")?;
    let mut rows = stmt.query(params![before, trash])?;
    let mut out = Vec::new();
    let mut next = 0;
    while let Some(row) = rows.next()? {
        ensure!(!obsolete(), "replaced search");
        let title: String = row.get(2)?;
        let Some((kind, preview)) = excerpt(row.get_ref(6)?.as_str()?, &terms)
            .map(|s| (1, s))
            .or_else(|| excerpt(row.get_ref(7).ok()?.as_str().ok()?, &terms).map(|s| (2, s)))
            .or_else(|| {
                row.get::<_, bool>(8)
                    .ok()?
                    .then(|| excerpt(&title, &terms))?
                    .map(|_| (0, String::new()))
            })
        else {
            continue;
        };
        if out.len() == PAGE {
            next = out
                .last()
                .and_then(|v: &Value| v["seq"].as_i64())
                .unwrap_or_default();
            break;
        }
        let project: String = row.get(5)?;
        let folder: String = row.get(4)?;
        let mut origin = if project.is_empty() {
            if row.get::<_, Option<i64>>(9)?.is_some() {
                "助手".to_owned()
            } else {
                "独立对话".to_owned()
            }
        } else {
            project
        };
        if folder == "archive" {
            origin.push_str(" · 归档");
        }
        if folder == "trash" {
            origin.push_str(" · 回收站");
        }
        out.push(json!({"seq":row.get::<_,i64>(0)?,"id":row.get::<_,i64>(1)?,"title":title,"origin":origin,
             "project":row.get::<_,i64>(3)?,"folder":folder,"kind":kind,"preview":preview}));
    }
    Ok(json!({"items":out,"next":next}))
}

#[derive(Default)]
pub struct Search(Arc<AtomicUsize>);
impl Search {
    pub fn cancel(&self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
    pub fn start(
        &self,
        path: PathBuf,
        tx: SyncSender<String>,
        phrase: String,
        trash: bool,
        before: i64,
    ) {
        self.cancel();
        if phrase.trim().is_empty() {
            return;
        }
        let serial = self.0.load(Ordering::Relaxed);
        let latest = self.0.clone();
        std::thread::spawn(move || {
            let stale = || latest.load(Ordering::Relaxed) != serial;
            let result = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
                .map_err(anyhow::Error::from)
                .and_then(|db| page(&db, &phrase, trash, before, stale));
            if !stale() {
                let mut answer = result.unwrap_or_else(|_| json!({"failed":true}));
                answer["event"] = "matches".into();
                answer["text"] = phrase.into();
                answer["before"] = before.into();
                answer["trash"] = trash.into();
                let _ = tx.send(answer.to_string());
            }
        });
    }
}
impl Drop for Search {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;
    #[test]
    fn titles_and_ordinary_hashes() {
        assert_eq!(
            excerpt("## 蓝桥\n途经 #2 号门", &["蓝桥".into()]).as_deref(),
            Some("蓝桥 途经 #2 号门")
        );
        assert_eq!(preview_line("#include <chrono>"), "#include <chrono>");
    }
    #[test]
    fn beyond_first_page_archived_and_trash() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut s = Store::open(tmp.path())?;
        let mut first = 0;
        for i in 0..61 {
            let seq = s.begin("chat", "周末记录")?;
            if i == 0 {
                first = seq;
            }
            s.finish(
                seq,
                &format!("{}第{i}次，候鸟在山顶", "春".repeat(200)),
                "complete",
            )?;
        }
        s.manage("move", s.active, "archive")?;
        let active =
            s.db.query_row("SELECT id FROM rooms", [], |r| r.get::<_, i64>(0))?;
        let mut cursor = 0;
        let mut found = vec![];
        loop {
            let results = page(&s.db, "候鸟 山顶", false, cursor, || false)?;
            for row in results["items"].as_array().unwrap() {
                assert!(
                    row["preview"].as_str().unwrap().contains("候鸟") && row["folder"] == "archive"
                );
                found.push(row["seq"].as_i64().unwrap());
            }
            cursor = results["next"].as_i64().unwrap();
            if cursor == 0 {
                break;
            }
        }
        // The result can be very old. The initial window stays near it,
        // and every following record can still be reached in sequence.
        s.navigate(active)?;
        let window = s.window_after(first, 14)?;
        let near = s.read_window(30, window)?;
        assert_eq!(near.len(), 15);
        assert_eq!(near[0]["seq"], first);
        let next = s.window_after(window, 30)?;
        assert!(next > window);
        assert_eq!(s.read_window(60, next)?.len(), 45);
        assert_eq!(s.window_after(next, 30)?, 0);
        assert_eq!(s.read_window(90, 0)?.len(), 61);
        assert_eq!(found.len(), 61);
        assert_eq!(found.last(), Some(&first));
        s.manage("move", active, "trash")?;
        assert_eq!(page(&s.db, "山顶", false, 0, || false)?["items"], json!([]));
        assert_eq!(
            page(&s.db, "山顶", true, 0, || false)?["items"][0]["id"],
            active
        );
        assert!(page(&s.db, "山顶", true, 0, || true).is_err());
        Ok(())
    }
}
