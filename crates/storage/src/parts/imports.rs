//! Device-private project selections. Commits advance the cursor inside the
//! document transaction. A retried request cannot overwrite a changed file.
use super::*;
use agent_protocol::SpaceKind;
use serde::Serialize;

const STALE: Invalid = Invalid("这批上传已结束或进度有变化。请重新打开项目资料。");
pub(super) const CHANGED: Invalid = Invalid("选择的文件与上次不同，请重新选择原件。");

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    name: String,
    size: i64,
    #[serde(default)]
    mime: String,
    sha256: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ticket {
    pub space: String,
    id: String,
    position: i64,
}

struct Current {
    files: Vec<Item>,
    payload: Option<String>,
    position: i64,
    skipped: i64,
}

fn current(db: &Connection, owner: &str, key: &Ticket) -> Result<Current> {
    let cutoff = now_ms() - 86_400_000;
    let row: Option<(String, Option<String>, i64, i64, bool)> = db.query_row(
        "SELECT files,payload,position,skipped,
            (touched>=?4 OR EXISTS(SELECT 1 FROM payloads WHERE payloads.id=imports.payload AND payloads.touched>=?4))
         FROM imports WHERE id=?1 AND owner=?2 AND space=?3",
        params![key.id,owner,key.space,cutoff],
        |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?))
    ).optional()?;
    let (json, payload, position, skipped, fresh) = row.ok_or(STALE)?;
    let files: Vec<Item> = serde_json::from_str(&json)?;
    ensure!(
        fresh && position == key.position && !files.is_empty(),
        STALE
    );
    Ok(Current {
        files,
        payload,
        position,
        skipped,
    })
}

fn check_project(db: &Connection, space: &str) -> Result<()> {
    let p = crate::spaces::get(db, space)?;
    ensure!(
        p.kind == SpaceKind::Project && !p.archived,
        Invalid("请选择使用中的项目。")
    );
    Ok(())
}

pub(super) fn begin(
    db: &Connection,
    owner: &str,
    space: &str,
    id: &str,
    files: &[Item],
) -> Result<Value> {
    check_project(db, space)?;
    ensure!(
        id.len() == 32
            && id.bytes().all(|c| c.is_ascii_hexdigit())
            && !files.is_empty()
            && files.iter().all(|f| f.size >= 0
                && f.name.chars().count() <= 1024
                && f.mime.len() <= 512
                && f.sha256.len() == 64
                && f.sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))),
        Invalid("请重新选择上传文件。")
    );
    expire(db)?;
    let data = serde_json::to_string(files)?;
    let n = db.execute(
        "INSERT OR IGNORE INTO imports(id,owner,space,files,touched) VALUES(?1,?2,?3,?4,?5)",
        params![id, owner, space, data, now_ms()],
    )?;
    if n == 0 {
        let same:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM imports WHERE id=?1 AND owner=?2 AND space=?3 AND files=?4 AND position=0)",
                params![id,owner,space,data], |r|r.get(0))?;
        ensure!(same, STALE)
    }
    Ok(Value::Null)
}

pub(super) fn pending(
    db: &Connection,
    owner: &str,
    space: &str,
    request: Option<&str>,
) -> Result<Value> {
    // The 24 hour deadline is measured from the most recent received part,
    // so a lengthy transfer itself cannot expire the selection.
    let key: Option<(String, i64, String)> = db
        .query_row(
            "SELECT id,position,files FROM imports i WHERE owner=?1 AND space=?2
        AND ((?3 IS NULL AND files<>'[]') OR id=?3)
        AND (i.touched>=?4 OR EXISTS(SELECT 1 FROM payloads WHERE id=i.payload AND touched>=?4))",
            params![owner, space, request, now_ms() - 86_400_000],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((id, position, files)) = key else {
        return Ok(Value::Null);
    };
    if files == "[]" {
        return Ok(json!({"id":id,"position":position,"files":[]}));
    }
    let ticket = Ticket {
        id,
        space: space.into(),
        position,
    };
    let items = current(db, owner, &ticket)?;
    let mut progress = None;
    if let Some(id) = items.payload {
        let (size, received, hash) = status(db, &id, owner)?;
        progress = Some(json!({"id":id,"received":received,"size":size,"complete":hash.is_some()}))
    }
    Ok(
        json!({"id":ticket.id,"position":items.position,"skipped":items.skipped,"files":items.files,"progress":progress}),
    )
}

pub(super) fn start(db: &Connection, owner: &str, key: &Ticket, size: i64) -> Result<Value> {
    let job = current(db, owner, key)?;
    check_project(db, &key.space)?;
    ensure!(size > 0 && job.files[0].size == size, CHANGED);
    let (id, received) = if let Some(id) = job.payload {
        let (actual, next, _) = status(db, &id, owner)?;
        ensure!(size == actual, STALE);
        (id, next)
    } else {
        (create(db, owner, size)?, 0)
    };
    db.execute(
        "UPDATE imports SET payload=?1 WHERE id=?2",
        params![id, key.id],
    )?;
    Ok(json!({"id":id,"part":FILE_PART_BYTES,"received":received}))
}

/// The owner may verify old pieces before resuming from a reselected file.
/// A name and a byte count are not evidence of identical contents.
pub(super) fn proof(db: &Connection, owner: &str, id: &str, offset: i64) -> Result<Value> {
    require_live_payload(db, owner, id)?;
    let (_, n, _) = status(db, id, owner)?;
    ensure!(offset >= 0 && offset % PART == 0 && offset < n, ORDER);
    let mut stmt = db.prepare(
        "SELECT digest FROM payload_parts WHERE payload=?1 AND start>=?2 ORDER BY start LIMIT 256",
    )?;
    let hashes = stmt
        .query_map(params![id, offset], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(json!(hashes))
}

/// Append/finish/read/proof also carry only a payload id. Check the link to
/// its import as well as its age, so an expired ticket cannot keep reviving
/// through a path that never calls pending. Ordinary non-project transfers
/// have no import row and keep their existing lifetime policy.
pub(super) fn require_live_payload(db: &Connection, owner: &str, id: &str) -> Result<()> {
    let cutoff = now_ms() - 86_400_000;
    let expired: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM imports WHERE owner=?1 AND payload=?2 AND touched<?3
            AND NOT EXISTS(SELECT 1 FROM payloads WHERE payloads.id=imports.payload AND payloads.touched>=?3))",
        params![owner, id, cutoff],
        |row| row.get(0),
    )?;
    ensure!(!expired, STALE);
    Ok(())
}

/// Full-file identity captured when the import is first selected. The server
/// checks the assembled bytes against it before sealing; a resumed file that
/// differs only after the already received prefix therefore cannot be joined.
pub(super) fn expected_digest(db: &Connection, owner: &str, id: &str) -> Result<Option<String>> {
    let files: Option<String> = db
        .query_row(
            "SELECT files FROM imports WHERE owner=?1 AND payload=?2",
            params![owner, id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(files) = files else { return Ok(None) };
    let items: Vec<Item> = serde_json::from_str(&files)?;
    Ok(items.first().map(|item| item.sha256.clone()))
}

pub(crate) fn advance(
    db: &Connection,
    owner: &str,
    key: &Ticket,
    files: &[PreparedFile],
) -> Result<()> {
    let row = current(db, owner, key)?;
    ensure!(!files.is_empty() && files.len() <= row.files.len(), STALE);
    for (i, (file, item)) in files.iter().zip(&row.files).enumerate() {
        let len = file
            .staged
            .as_ref()
            .map_or(file.data.len() as i64, |s| s.size);
        let expected = if i == 0 { row.payload.as_deref() } else { None };
        ensure!(
            file.name == item.name.trim()
                && len == item.size
                && file.digest == item.sha256
                && file.staged.as_ref().map(|s| s.id.as_str()) == expected,
            CHANGED
        );
    }
    save(db, key, row, files.len(), false)
}

fn save(db: &Connection, key: &Ticket, row: Current, n: usize, skip: bool) -> Result<()> {
    let plan = serde_json::to_string(&row.files[n..])?;
    ensure!(db.execute("UPDATE imports SET position=position+?1,files=?2,payload=NULL,touched=?3,skipped=skipped+?4 WHERE id=?5",
        params![n as i64,plan,now_ms(),skip,key.id])?==1,STALE);
    Ok(())
}

pub(super) fn remove(db: &Connection, owner: &str, key: &Ticket, skip: bool) -> Result<Value> {
    let row = current(db, owner, key)?;
    if let Some(id) = &row.payload {
        discard(db, owner, id)?
    }
    if skip {
        save(db, key, row, 1, true)?;
    } else {
        db.execute("DELETE FROM imports WHERE id=?1", [&key.id])?;
    }
    Ok(Value::Null)
}
