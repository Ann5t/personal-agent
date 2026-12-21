use super::*;
use std::{
    collections::{BTreeMap, HashMap},
    fs::File,
    io::{BufRead, BufReader, Read, Seek, Write},
};
use zip::{CompressionMethod, ZipArchive};

const RECORD_LIMIT: usize = 4 * 1024 * 1024;
const FILE_LIMIT: u64 = 256 * 1024 * 1024;

pub(super) fn run(path: &Path, id: i64) {
    let Ok(db) = Connection::open(path) else {
        return;
    };
    if let Err(err) = read(&db, id) {
        let failed = || -> Result<()> {
            let tx = db.unchecked_transaction()?;
            tx.execute("DELETE FROM old_incoming WHERE pack=?", [id])?;
            tx.execute("DELETE FROM old_data WHERE pack=?", [id])?;
            let hint = match err.to_string().as_str() {
                "pending" => "同一来源有一份待核对的迁入包。请先完成或取消它。",
                "removed" => "此来源已清除。旧包不会恢复它。",
                "summary" => {
                    "交接摘要只能包含旧助手整理的背景、进度、未完成项和来源说明。请单独重新打包。"
                }
                "version" => "不支持此版本。请用同版打包工具重新生成。",
                "size" => "文件过大。请分成较小的迁入包。",
                _ => "未迁入。请在本机检查原包、剩余空间和校验结果，重新选择文件。",
            };
            tx.execute(
                "UPDATE old_packs SET phase='failed',report=? WHERE id=?",
                params![json!({"error":hint}).to_string(), id],
            )?;
            tx.execute("DELETE FROM old_parts WHERE pack=?", [id])?;
            prune(&tx)?;
            Ok(tx.commit()?)
        };
        let _ = failed();
    }
}

fn input(db: &Connection, id: i64) -> Result<File> {
    let mut file = tempfile::tempfile()?;
    let mut hash = Sha256::new();
    let mut q = db.prepare("SELECT data FROM old_parts WHERE pack=? ORDER BY idx")?;
    let mut rows = q.query([id])?;
    while let Some(r) = rows.next()? {
        let b = r.get_ref(0)?.as_blob()?;
        hash.update(b);
        file.write_all(b)?;
    }
    let digest: String = db.query_row(
        "SELECT sha FROM old_packs WHERE id=? AND phase='read'",
        [id],
        |r| r.get(0),
    )?;
    ensure!(hex(&hash.finalize()) == digest, "checksum");
    file.rewind()?;
    Ok(file)
}

fn plain<'a>(row: &'a Value, key: &str, max: usize) -> Result<&'a str> {
    let val = match &row[key] {
        Value::Null => "",
        Value::String(s) => s.as_str(),
        _ => bail!("invalid field"),
    };
    ensure!(val.len() <= max && !val.contains('\0'), "field");
    Ok(val)
}

fn label<'a>(row: &'a Value, key: &str) -> Result<&'a str> {
    let t = plain(row, key, 100)?;
    ensure!(
        !t.trim().is_empty() && !t.chars().any(char::is_control),
        "name"
    );
    Ok(t)
}

#[derive(Default)]
struct Stats {
    summary: bool,
    counts: BTreeMap<String, u64>,
    objects: HashMap<String, u64>,
    added: u64,
    removed: u64,
    duplicates: u64,
    revisions: u64,
    clues: u64,
}
impl Stats {
    fn entry(&mut self, db: &Connection, id: i64, src: &str, row: &Value) -> Result<()> {
        let field = |k| plain(row, k, 512);
        let kind = field("kind")?;
        let uid = field("id")?;
        let chat = field("chat")?;
        let project = field("project")?;
        let role = field("role")?;
        let title = plain(row, "title", 8192)?;
        let body = plain(row, "text", RECORD_LIMIT)?;
        let digest = field("digest")?;
        let size = row["bytes"].as_u64().unwrap_or_default();
        let selected = row["selected"].as_bool().unwrap_or(false);
        let ordinal = row["order"].as_i64().unwrap_or_default();
        ensure!(
            !uid.is_empty() && KINDS.contains(&kind) && ordinal >= 0,
            "record"
        );
        if self.summary {
            let namespace = match kind {
                "memory" => {
                    uid.starts_with("summary:background:") || uid.starts_with("summary:source:")
                }
                "project" => uid.starts_with("summary:project:") && project.is_empty(),
                "task" => uid.starts_with("summary:task:"),
                _ => false,
            };
            ensure!(
                field("state")? == "summary"
                    && role == "assistant"
                    && namespace
                    && (project.is_empty() || project.starts_with("summary:project:"))
                    && !body.trim().is_empty()
                    && row.as_object().is_some_and(|fields| fields.keys().all(|k| {
                        matches!(
                            k.as_str(),
                            "kind" | "id" | "title" | "text" | "role" | "state" | "at" | "project"
                        )
                    })),
                "summary"
            );
        }
        if kind == "message" {
            ensure!(
                !chat.is_empty() && !body.is_empty() && matches!(role, "user" | "assistant"),
                "message"
            );
        }
        if !digest.is_empty() {
            ensure!(
                kind == "file" && valid_sha(digest) && (1..=FILE_LIMIT).contains(&size),
                "file"
            );
            ensure!(
                self.objects
                    .insert(digest.to_string(), size)
                    .is_none_or(|n| n == size),
                "object"
            );
        } else {
            ensure!(size == 0, "size");
        }
        *self.counts.entry(kind.to_string()).or_default() += 1;
        if db
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM old_removed WHERE source=?1 AND
   ((kind=?2 AND uid=?3) OR (kind='chat' AND uid=?4) OR (kind='project' AND uid=?5)))",
            )?
            .query_row(params![src, kind, uid, chat, project], |r| {
                r.get::<_, bool>(0)
            })?
        {
            self.removed += 1;
            return Ok(());
        }
        let rev = sha(row.to_string().as_bytes());
        let previous = db
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM old_data WHERE source=? AND kind=? AND uid=?)",
            )?
            .query_row(params![src, kind, uid], |r| r.get::<_, bool>(0))?;
        // This is a local reading aid only. It never mutates personal memory.
        let clue = kind == "message"
            && role == "user"
            && selected
            && [
                "我喜欢",
                "我不喜欢",
                "我希望",
                "我习惯",
                "纠正",
                "请记住",
                "以后",
                "不要再",
                "我更想",
                "I prefer ",
                "I don't like ",
                "I no longer ",
            ]
            .iter()
            .any(|w| body.contains(w));
        let n=db.prepare_cached("INSERT OR IGNORE INTO old_data
  (pack,source,kind,uid,revision,project,chat,ordinal,selected,title,body,stamp,role,state,node,parent,original,digest,size,hint)
  VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)")?.execute(params![id,src,kind,uid,rev,project,chat,ordinal,selected,title,body,field("at")?,role,field("state")?,field("node")?,field("parent")?,field("source_id")?,digest,size as i64,clue])?;
        db.prepare_cached("INSERT OR REPLACE INTO old_incoming(pack,kind,uid,record,full_chat)
          SELECT ?1,kind,uid,id,?6 FROM old_data WHERE source=?2 AND kind=?3 AND uid=?4 AND revision=?5")?
          .execute(params![id,src,kind,uid,rev,kind=="chat" && row["full_chat"]==true])?;
        if n == 0 {
            self.duplicates += 1
        } else {
            self.added += 1;
            self.clues += u64::from(clue);
            self.revisions += u64::from(previous);
        }
        Ok(())
    }
}

fn records(
    db: &Connection,
    id: i64,
    src: &str,
    zip: &mut ZipArchive<File>,
    meta: &Value,
) -> Result<Stats> {
    let mut stats = Stats {
        summary: meta["summary"] == true,
        ..Stats::default()
    };
    let mut input = BufReader::new(zip.by_name("records.jsonl")?);
    let mut hash = Sha256::new();
    let mut line = Vec::new();
    // Release the write lock frequently. Nothing is visible before approval.
    loop {
        let tx =
            rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)?;
        let mut done = false;
        let mut amount = 0;
        for _ in 0..160 {
            line.clear();
            if input
                .by_ref()
                .take((RECORD_LIMIT + 2) as u64)
                .read_until(b'\n', &mut line)?
                == 0
            {
                done = true;
                break;
            }
            ensure!(
                line.last() == Some(&b'\n') && line.len() <= RECORD_LIMIT + 1,
                "size"
            );
            hash.update(&line);
            let row: Value = serde_json::from_slice(&line)?;
            stats.entry(&tx, id, src, &row)?;
            amount += line.len();
            if amount >= 1024 * 1024 {
                break;
            }
        }
        tx.commit()?;
        if done {
            break;
        }
        std::thread::yield_now();
    }
    ensure!(
        hex(&hash.finalize()) == meta["records_sha256"]
            && !stats.counts.is_empty()
            && meta["counts"] == json!(stats.counts)
            && meta["objects"] == stats.objects.len(),
        "records"
    );
    Ok(stats)
}

fn object(db: &Connection, zip: &mut ZipArchive<File>, sha: &str, size: u64) -> Result<()> {
    let mut f = zip.by_name(&format!("objects/{sha}"))?;
    ensure!(size == f.size(), "object");
    let write = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM old_data WHERE digest=?1)
 AND NOT EXISTS(SELECT 1 FROM old_bytes WHERE digest=?1)",
        [sha],
        |r| r.get::<_, bool>(0),
    )?;
    let mut hash = Sha256::new();
    let mut buf = vec![0; 192 * 1024];
    let mut offset = 0;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        if write {
            db.execute(
                "INSERT INTO old_bytes VALUES(?,?,?)",
                params![sha, offset as i64, &buf[..n]],
            )?;
        }
        offset += n as u64;
    }
    ensure!(offset == size && hex(&hash.finalize()) == sha, "object");
    Ok(())
}

fn read(db: &Connection, id: i64) -> Result<()> {
    let mut zip = ZipArchive::new(input(db, id)?)?;
    ensure!((2..=50002).contains(&zip.len()), "size");
    let mut expanded = 0;
    for i in 0..zip.len() {
        let e = zip.by_index_raw(i)?;
        ensure!(
            e.compression() == CompressionMethod::Stored
                && !e.is_dir()
                && !e.is_symlink()
                && e.size() == e.compressed_size(),
            "entry"
        );
        ensure!(e.size() <= LIMIT as u64 - expanded, "size");
        expanded += e.size();
    }
    let meta: Value = {
        let f = zip.by_name("manifest.json")?;
        ensure!(f.size() < 65536, "size");
        serde_json::from_reader(f)?
    };
    ensure!(meta["format"] == "personal-agent-history/1", "version");
    let provider = label(&meta, "provider")?;
    let account = label(&meta, "account")?;
    let src = sha(json!([provider, account]).to_string().as_bytes());
    let name = format!("{provider} · {account}");
    let tx = rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)?;
    ensure!(
        !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM old_removed WHERE source=? AND kind='source')",
            [&src],
            |r| r.get::<_, bool>(0)
        )?,
        "removed"
    );
    ensure!(
        !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM old_packs WHERE source=? AND phase IN ('read','review'))",
            [&src],
            |r| r.get::<_, bool>(0)
        )?,
        "pending"
    );
    db.execute(
        "UPDATE old_packs SET source=?,label=?,records=? WHERE id=?",
        params![src, name, plain(&meta, "records_sha256", 64)?, id],
    )?;
    tx.commit()?;
    let stats = records(db, id, &src, &mut zip, &meta)?;
    ensure!(zip.len() == stats.objects.len() + 2, "entries");
    for (sha, size) in &stats.objects {
        object(db, &mut zip, sha, *size)?
    }
    let report = json!({"summary":stats.summary,"counts":stats.counts,"objects":stats.objects.len(),
  "added":stats.added,"removed":stats.removed,"duplicates":stats.duplicates,"revisions":stats.revisions,
  "clues":stats.clues,"omissions":meta["omissions"]});
    let tx = db.unchecked_transaction()?;
    tx.execute("DELETE FROM old_parts WHERE pack=?", [id])?;
    tx.execute(
        "UPDATE old_packs SET phase='review',report=? WHERE id=?",
        params![report.to_string(), id],
    )?;
    tx.commit()?;
    Ok(())
}
