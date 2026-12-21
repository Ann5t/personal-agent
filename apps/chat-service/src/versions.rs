//! Immutable originals, optional user-selected current versions. Grouping by
//! exact file name is a comparison aid; upload order never decides authority.
use crate::store::Store;
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use std::collections::HashMap;

mod choices;
pub(crate) use choices::{compare_offer, excluded, excludes_asset, missing, suggestions, visible};

#[cfg(test)]
mod tests;

pub fn schema(db: &Connection) -> Result<()> {
    db.execute_batch("
      CREATE INDEX IF NOT EXISTS project_names ON assets(project,name) WHERE room IS NULL;
      CREATE TABLE IF NOT EXISTS version_groups(
        project INTEGER NOT NULL,name TEXT NOT NULL,stamp INTEGER NOT NULL,
        selected INTEGER, version INTEGER NOT NULL, high INTEGER NOT NULL,
        PRIMARY KEY(project,name)) WITHOUT ROWID;
      CREATE TABLE IF NOT EXISTS version_members(asset INTEGER PRIMARY KEY, number INTEGER NOT NULL);
      CREATE TABLE IF NOT EXISTS version_history(
        project INTEGER NOT NULL,name TEXT NOT NULL,version INTEGER NOT NULL,
        asset INTEGER NOT NULL,PRIMARY KEY(project,name,version)) WITHOUT ROWID;
      CREATE INDEX IF NOT EXISTS version_origin ON version_history(asset);
      CREATE TRIGGER IF NOT EXISTS assign_material_number AFTER INSERT ON version_members
      BEGIN
        INSERT INTO version_groups(project,name,stamp,version,high)
          SELECT project,name,1,0,1 FROM assets WHERE id=NEW.asset AND project>0 AND room IS NULL
          ON CONFLICT(project,name) DO UPDATE SET stamp=stamp+1,high=high+1;
        UPDATE version_members SET number=(SELECT g.high FROM assets a JOIN version_groups g
          ON a.project=g.project AND a.name=g.name WHERE a.id=NEW.asset) WHERE asset=NEW.asset;
      END;
      CREATE TRIGGER IF NOT EXISTS register_material AFTER UPDATE OF kind ON assets
      WHEN OLD.kind='loading' AND NEW.kind!='loading' AND NEW.room IS NULL AND NEW.project>0 BEGIN
        INSERT OR IGNORE INTO version_members VALUES(NEW.id,0);
      END;
      CREATE TRIGGER IF NOT EXISTS register_original AFTER INSERT ON assets
      WHEN NEW.kind!='loading' AND NEW.room IS NULL AND NEW.project>0 BEGIN
        INSERT OR IGNORE INTO version_members VALUES(NEW.id,0);
      END;
      CREATE TRIGGER IF NOT EXISTS drop_version AFTER DELETE ON assets
      WHEN OLD.room IS NULL AND OLD.project>0 AND OLD.kind!='loading' BEGIN
        DELETE FROM version_members WHERE asset=OLD.id;
        DELETE FROM version_history WHERE asset=OLD.id;
        UPDATE version_groups SET stamp=stamp+1,
          selected=CASE WHEN selected=OLD.id THEN NULL ELSE selected END
          WHERE project=OLD.project AND name=OLD.name;
        DELETE FROM version_groups WHERE project=OLD.project AND name=OLD.name
          AND NOT EXISTS(SELECT 1 FROM assets WHERE project=OLD.project AND name=OLD.name
                          AND room IS NULL AND kind!='loading');
      END;
      INSERT OR IGNORE INTO version_members(asset,number)
         SELECT id,0 FROM assets WHERE room IS NULL AND project>0 AND kind!='loading'
         ORDER BY id;")?;
    choices::schema(db)
}

#[derive(Clone)]
struct File {
    asset: i64,
    number: i64,
    kind: String,
    bytes: i64,
    used: bool,
}

struct Group {
    stamp: i64,
    current: Option<i64>,
    version: i64,
    files: Vec<File>,
}

fn groups(db: &Connection, project: i64, only: Option<&str>) -> Result<HashMap<String, Group>> {
    let mut q = db.prepare(
        "SELECT a.name,g.stamp,g.selected,g.version,a.id,m.number,a.kind,a.bytes,
        EXISTS(SELECT 1 FROM version_history h WHERE h.asset=a.id)
        FROM assets a JOIN version_members m ON m.asset=a.id
        JOIN version_groups g ON a.project=g.project AND a.name=g.name
        WHERE a.project=?1 AND a.room IS NULL AND a.kind!='loading' AND (?2 IS NULL OR a.name=?2)
        AND a.id NOT IN (SELECT asset FROM repeated_material) ORDER BY m.number",
    )?;
    let mut rows = q.query(params![project, only])?;
    let mut groups = HashMap::new();
    while let Some(r) = rows.next()? {
        let name: String = r.get(0)?;
        let g = groups.entry(name).or_insert(Group {
            stamp: r.get(1)?,
            current: r.get(2)?,
            version: r.get(3)?,
            files: vec![],
        });
        g.files.push(File {
            asset: r.get(4)?,
            number: r.get(5)?,
            kind: r.get(6)?,
            bytes: r.get(7)?,
            used: r.get(8)?,
        });
    }
    groups.retain(|_, g| g.files.len() > 1);
    Ok(groups)
}

pub fn catalog(db: &Connection, project: i64) -> Result<HashMap<i64, Value>> {
    let mut out = HashMap::new();
    for group in groups(db, project, None)?.into_values() {
        let chosen = group.files.iter().find(|m| Some(m.asset) == group.current);
        for f in &group.files {
            out.insert(
                f.asset,
                json!({
                    "number":f.number,"stamp":group.stamp,"version":group.version,
                    "current":chosen.map(|c|c.number),"previously_used":f.used,
                }),
            );
        }
    }
    Ok(out)
}

fn resolve(db: &Connection, project: i64, id: i64) -> Result<Option<(String, Group)>> {
    let Some(name) = db
        .query_row(
            "SELECT name FROM assets WHERE id=? AND project=? AND room IS NULL AND kind!='loading'",
            [id, project],
            |r| r.get::<_, String>(0),
        )
        .optional()?
    else {
        return Ok(None);
    };
    Ok(groups(db, project, Some(&name))?
        .remove(&name)
        .filter(|g| g.files.iter().any(|m| m.asset == id))
        .map(|g| (name, g)))
}

impl Store {
    pub fn choose_version(&mut self, id: i64, stamp: i64) -> Result<Option<i64>> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some((name, group)) = resolve(&tx, self.project, id)? else {
            return Ok(None);
        };
        if group.stamp != stamp
            || group
                .files
                .iter()
                .any(|m| matches!(m.kind.as_str(), "indexing" | "processing"))
        {
            return Ok(None);
        }
        if group.current == Some(id) {
            return Ok(Some(group.version));
        }
        let version = group.version + 1;
        tx.execute(
            "INSERT INTO version_history VALUES(?,?,?,?)",
            params![self.project, name, version, id],
        )?;
        tx.execute("UPDATE version_groups SET stamp=stamp+1,selected=?,version=? WHERE project=? AND name=?",
            params![id,version,self.project,name])?;
        // A review prepared with the previous selection must not be published.
        tx.execute(
            "UPDATE follows SET revision=revision+1 WHERE project=?",
            [self.project],
        )?;
        tx.commit()?;
        Ok(Some(version))
    }
}

pub fn compare(db: &Connection, project: i64, id: i64, stamp: i64) -> Result<Value> {
    let tx = db.unchecked_transaction()?;
    let (name, g) = resolve(&tx, project, id)?.context("no alternatives")?;
    ensure!(stamp == g.stamp, "list changed");
    let file = g.files.iter().find(|f| f.asset == id).context("file")?;
    let mut lines = vec![format!("第 {} 份 · {} 字节", file.number, file.bytes)];
    let head = g.files.iter().find(|m| Some(m.asset) == g.current);
    lines.push(
        head.map(|current| format!("当前采用第 {} 份（版本 {}）。", current.number, g.version))
            .unwrap_or_else(|| "尚未指定当前版本。上传顺序不能说明哪份有效。".into()),
    );
    lines.push("每份只列出文字的第一处差异，完整内容请查原件。".into());
    for other in g.files.iter().filter(|f| f.asset != id) {
        lines.push(format!(
            "与第 {} 份比较 · {} 字节",
            other.number, other.bytes
        ));
        lines.push(difference(&tx, file, other)?);
    }
    let history=tx.prepare("SELECT h.version,m.number FROM version_history h
             JOIN version_members m ON m.asset=h.asset WHERE h.project=? AND h.name=? ORDER BY h.version DESC")?
            .query_map(params![project,name],|r|Ok(format!("版本 {}  ·  第 {} 份",r.get::<_,i64>(0)?,r.get::<_,i64>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
    if !history.is_empty() {
        lines.push(format!("采用记录\n{}", history.join("\n")));
    }
    tx.commit()?;
    ensure!(
        resolve(db, project, id)?.is_some_and(|(_, g)| g.stamp == stamp),
        "list changed"
    );
    Ok(
        json!({"event":"preview","asset":id,"version_project":project,"version_stamp":stamp,"position":format!("{name} · 版本与差异"),
          "part":1,"count":1,"text":lines.join("\n\n")}),
    )
}

// Compare in reading order without assuming that two uploads used the same
// block boundaries. Keep just the current passage and a little context.
struct Cursor<'a> {
    rows: rusqlite::Rows<'a>,
    body: String,
    index: usize,
    line: i64,
}
impl<'a> Cursor<'a> {
    fn open(q: &'a mut rusqlite::Statement<'_>, asset: i64) -> Result<Self> {
        Ok(Self {
            rows: q.query([asset])?,
            body: String::new(),
            index: 0,
            line: 1,
        })
    }
    fn next(&mut self) -> Result<Option<char>> {
        while self.index == self.body.len() {
            let Some(r) = self.rows.next()? else {
                return Ok(None);
            };
            self.line = r.get(0)?;
            self.body = r.get(1)?;
            self.index = 0;
        }
        let c = self.body[self.index..]
            .chars()
            .next()
            .context("character")?;
        self.index += c.len_utf8();
        if c == '\n' {
            self.line += 1;
        }
        Ok(Some(c))
    }
    fn context(&mut self, c: Option<char>, number: i64, prior: &str) -> Result<String> {
        let mut text = prior.to_string();
        let line = if c == Some('\n') {
            self.line - 1
        } else {
            self.line
        };
        match c {
            None => text.push_str("〔到此结束〕"),
            Some('\n') => text.push_str("〔换行〕"),
            Some(c) => text.push(c),
        }
        for _ in 0..80 {
            match self.next()? {
                Some(c) if c != '\n' => text.push(c),
                _ => break,
            }
        }
        let label = if number == 0 {
            "对话附件".to_owned()
        } else {
            format!("第 {number} 份")
        };
        Ok(format!("{label} · 第 {line} 行\n{text}"))
    }
}
fn difference(db: &Connection, a: &File, b: &File) -> Result<String> {
    if a.kind != "text" || b.kind != "text" {
        return Ok("至少一份暂无可比对的文字，请分别查看原件。".into());
    }
    let sql = "SELECT line,body FROM passages WHERE asset=? ORDER BY part";
    let (mut left, mut right) = (db.prepare(sql)?, db.prepare(sql)?);
    let (mut x, mut y) = (
        Cursor::open(&mut left, a.asset)?,
        Cursor::open(&mut right, b.asset)?,
    );
    let mut prefix = std::collections::VecDeque::with_capacity(33);
    loop {
        let (l, r) = (x.next()?, y.next()?);
        if l != r {
            let prior = prefix.iter().collect::<String>();
            return Ok(format!(
                "{}\n\n{}",
                x.context(l, a.number, &prior)?,
                y.context(r, b.number, &prior)?
            ));
        }
        let Some(ch) = l else {
            return Ok("已提取文字一致，图片或格式仍可能不同。".into());
        };
        if ch == '\n' {
            prefix.clear();
        } else {
            if prefix.len() == 32 {
                prefix.pop_front();
            }
            prefix.push_back(ch);
        }
    }
}
