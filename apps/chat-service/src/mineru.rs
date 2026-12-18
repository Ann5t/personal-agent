//! Durable, server-owned project conversions. The helper has no database access protocol.
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, params};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

pub fn init(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS conversions(pdf INTEGER PRIMARY KEY, running INTEGER NOT NULL, status TEXT NOT NULL, html INTEGER UNIQUE);
 CREATE TABLE IF NOT EXISTS citation_regions(html INTEGER,first INTEGER,last INTEGER,page INTEGER,center INTEGER,PRIMARY KEY(html,first)) WITHOUT ROWID;
 CREATE TRIGGER IF NOT EXISTS clear_regions AFTER DELETE ON conversions BEGIN DELETE FROM citation_regions WHERE html=old.html; END;
 CREATE TRIGGER IF NOT EXISTS drop_conversion AFTER DELETE ON assets BEGIN DELETE FROM conversions WHERE pdf=old.id OR html=old.id; END;")?;
    Ok(())
}
pub fn submit(db: &Connection, project: i64, id: i64) -> Result<()> {
    ensure!(project>0 && db.query_row("SELECT EXISTS(SELECT 1 FROM assets WHERE id=? AND project=? AND room IS NULL AND kind!='loading' AND (SELECT substr(data,1,5) FROM parts WHERE asset=assets.id ORDER BY idx LIMIT 1)=CAST('%PDF-' AS BLOB) AND lower(name) LIKE '%.pdf')", params![id,project],|r|r.get::<_,bool>(0))?,"invalid pdf");
    db.execute("INSERT INTO conversions(pdf,running,status) VALUES(?,1,'服务端排队中') ON CONFLICT(pdf) DO UPDATE SET running=1,status=excluded.status WHERE running=0 AND html IS NULL",[id])?;
    Ok(())
}
pub fn start(path: PathBuf) -> Result<(mpsc::Sender<()>, mpsc::Receiver<bool>)> {
    let db = Connection::open(&path)?;
    db.busy_timeout(Duration::from_secs(5))?;
    let (wake, rx) = mpsc::channel();
    let (tx, events) = mpsc::channel();
    thread::spawn(move || {
        while rx.recv().is_ok() {
            while let Ok(id) = db.query_row(
                "SELECT pdf FROM conversions WHERE running=1 ORDER BY pdf LIMIT 1",
                [],
                |r| r.get::<_, i64>(0),
            ) {
                let task = path.parent().unwrap().join("mineru").join(id.to_string());
                let progress = |msg: &str| -> Result<()> {
                    ensure!(
                        db.execute(
                            "UPDATE conversions SET status=? WHERE pdf=?",
                            params![msg, id]
                        )? == 1,
                        "removed"
                    );
                    tx.send(false)?;
                    Ok(())
                };
                let result = convert(&db, id, &task, progress);
                let _ = fs::remove_file(task.join("source.pdf"));
                if result.is_err() && db.execute(
                    "UPDATE conversions SET running=0,status=CASE WHEN status LIKE '失败%' THEN status
                    ELSE '解析中断，请检查服务端配置后重试' END WHERE pdf=?", [id],
                ).is_err(){return;}
                if result.is_ok()
                    || !db
                        .query_row(
                            "SELECT EXISTS(SELECT 1 FROM assets WHERE id=?)",
                            [id],
                            |r| r.get::<_, bool>(0),
                        )
                        .unwrap_or(true)
                {
                    let _ = fs::remove_dir_all(task);
                }
                if tx.send(result.is_ok()).is_err() {
                    return;
                }
            }
        }
    });
    wake.send(())?;
    Ok((wake, events))
}
fn convert(
    db: &Connection,
    id: i64,
    task: &Path,
    progress: impl Fn(&str) -> Result<()>,
) -> Result<()> {
    let (project, name): (i64, String) = db.query_row(
        "SELECT project,name FROM assets WHERE id=? AND room IS NULL",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    fs::create_dir_all(task)?;
    let output = task.join("offline.html");
    if !output.exists() {
        let Some(script) = std::env::var_os("PA_MINERU_WORKER") else {
            progress("失败 · 服务端尚未配置 MinerU")?;
            anyhow::bail!("missing worker")
        };
        let mut file = fs::File::create(task.join("source.pdf"))?;
        let mut q = db.prepare("SELECT data FROM parts WHERE asset=? ORDER BY idx")?;
        let mut rows = q.query([id])?;
        while let Some(r) = rows.next()? {
            file.write_all(r.get_ref(0)?.as_blob()?)?;
        }
        drop(rows);
        drop(q);
        drop(file);
        let mut child =
            Command::new(std::env::var_os("PA_MINERU_PYTHON").unwrap_or_else(|| "python".into()))
                .args(["-B", "-X", "utf8"])
                .arg(script)
                .arg(task)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()?;
        for line in BufReader::new(child.stdout.take().context("worker pipe")?).lines() {
            if line.map_or(true, |s| progress(&s).is_err()) {
                let _ = child.kill();
                break;
            }
        }
        ensure!(child.wait()?.success(), "conversion failed");
    }
    let regions: Vec<[i64; 4]> =
        serde_json::from_reader(fs::File::open(task.join("regions.json"))?)?;
    let mut html = fs::File::open(output)?;
    let tx = rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)?;
    ensure!(
        tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM assets WHERE id=? AND project=? AND room IS NULL)",
            params![id, project],
            |r| r.get::<_, bool>(0)
        )?,
        "removed"
    );
    tx.execute("INSERT INTO material_ids DEFAULT VALUES", [])?;
    let aid = tx.last_insert_rowid();
    tx.execute(
        "INSERT INTO assets(id,project,name,bytes,kind) VALUES(?,?,?,?,'indexing')",
        params![
            aid,
            project,
            format!("{} · MinerU {id}.html", &name[..name.len() - 4]),
            i64::try_from(html.metadata()?.len())?
        ],
    )?;
    {
        let mut insert = tx.prepare("INSERT INTO citation_regions VALUES(?,?,?,?,?)")?;
        for [first, last, page, center] in regions {
            insert.execute(params![aid, first, last, page, center])?;
        }
    }
    let mut block = vec![0; 192 * 1024];
    loop {
        let n = html.read(&mut block)?;
        if n == 0 {
            break;
        }
        tx.execute(
            "INSERT INTO parts(asset,data) VALUES(?,?)",
            params![aid, &block[..n]],
        )?;
    }
    ensure!(
        tx.execute(
            "UPDATE conversions SET running=0,html=?,status='离线 HTML 已保存到项目' WHERE pdf=?",
            params![aid, id]
        )? == 1,
        "missing job"
    );
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restart_publishes_completed_archive_without_resubmission() -> Result<()> {
        let home = tempfile::tempdir()?;
        let mut store = crate::store::Store::open(home.path())?;
        store.project_select(-1, "papers")?;
        let id = store.upload("book.pdf", true)?;
        store.append(id, b"%PDF-example")?;
        store.finish_upload(id, 12)?;
        submit(&store.db, store.project, id)?;
        let task = home.path().join("mineru").join(id.to_string());
        fs::create_dir_all(&task)?;
        fs::write(task.join("offline.html"), b"archive")?;
        fs::write(task.join("regions.json"), "[[3,5,42,812]]")?;
        drop(store);
        let (wake, status) = start(home.path().join("chat.sqlite3"))?;
        assert!(status.recv_timeout(Duration::from_secs(5))?);
        drop(wake);
        let db = Connection::open(home.path().join("chat.sqlite3"))?;
        let page=db.query_row("SELECT page FROM citation_regions JOIN conversions USING(html) WHERE pdf=? AND running=0",[id],|r|r.get::<_,i64>(0))?;
        assert_eq!(page, 42);
        Ok(())
    }
}
