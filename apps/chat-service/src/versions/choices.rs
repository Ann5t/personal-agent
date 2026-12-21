use super::*;
use rusqlite::Transaction;
use sha2::{Digest, Sha256};

// A deleted family may later return with the same name. Keep the original
// numeric lock and a fingerprint, without retaining a deleted filename.
fn family(name: &str) -> Vec<u8> {
    Sha256::digest(name.as_bytes()).to_vec()
}

pub(crate) fn excluded(db: &Connection, room: i64) -> Result<Vec<i64>> {
    let locked = db
        .prepare_cached("SELECT family,asset FROM material_pins WHERE room=?")?
        .query_map([room], |r| {
            Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?))
        })?
        .collect::<rusqlite::Result<HashMap<_, _>>>()?;
    if locked.is_empty() {
        return Ok(Vec::new());
    }
    let mut stmt = db.prepare_cached(
        "SELECT a.name,a.id FROM assets a JOIN rooms r ON a.project=r.project
        WHERE r.id=? AND a.room IS NULL AND a.kind!='loading' ORDER BY a.name",
    )?;
    let mut rows = stmt.query([room])?;
    let mut last = None;
    let mut chosen = None;
    let mut out = vec![];
    while let Some(row) = rows.next()? {
        let name = row.get_ref(0)?.as_str()?;
        if last.as_deref() != Some(name) {
            chosen = locked.get(&family(name)).copied();
            last = Some(name.to_owned());
        }
        let id = row.get(1)?;
        if chosen.is_some_and(|n| n != id) {
            out.push(id);
        }
    }
    Ok(out)
}

pub(crate) fn excludes_asset(db: &Connection, room: i64, asset: i64) -> Result<bool> {
    let name = db
        .prepare_cached(
            "SELECT a.name FROM assets a JOIN rooms r ON r.project=a.project
         WHERE r.id=?1 AND a.id=?2 AND a.room IS NULL AND a.kind!='loading'
         AND EXISTS(SELECT 1 FROM material_pins WHERE room=?1)",
        )?
        .query_row([room, asset], |r| r.get::<_, String>(0))
        .optional()?;
    let Some(name) = name else {
        return Ok(false);
    };
    Ok(db
        .prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM material_pins WHERE room=?1 AND family=?2 AND asset!=?3)",
        )?
        .query_row(params![room, family(&name), asset], |r| r.get(0))?)
}

pub(super) fn schema(db: &Connection) -> Result<()> {
    let legacy = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('material_pins')
        WHERE name='name')",
        [],
        |r| r.get::<_, bool>(0),
    )?;
    if legacy {
        let tx = db.unchecked_transaction()?;
        tx.execute_batch(
            "DROP VIEW IF EXISTS excluded_material;
            DROP TRIGGER IF EXISTS lose_original;
            DROP TRIGGER IF EXISTS forget_pin_room;
            DROP TRIGGER IF EXISTS move_pin_room;
            ALTER TABLE material_pins RENAME TO named_pins;",
        )?;
        tx.execute_batch(include_str!("choices.sql"))?;
        {
            let mut stmt = tx.prepare("SELECT room,project,name,asset FROM named_pins")?;
            let mut pins = stmt.query([])?;
            while let Some(p) = pins.next()? {
                let name: Option<String> = p.get(2)?;
                let asset: i64 = p.get(3)?;
                // A removed name must never lock a later file by accident.
                let key = name
                    .as_deref()
                    .map(family)
                    .unwrap_or_else(|| asset.to_be_bytes().to_vec());
                tx.execute(
                    "INSERT INTO material_pins(room,project,family,asset) VALUES(?,?,?,?)",
                    params![p.get::<_, i64>(0)?, p.get::<_, i64>(1)?, key, asset],
                )?;
            }
        }
        tx.execute_batch("DROP TABLE named_pins")?;
        tx.commit()?;
    } else {
        db.execute_batch(include_str!("choices.sql"))?;
    }
    Ok(())
}

pub(crate) fn visible(db: &Connection, room: i64, project: i64) -> Result<HashMap<i64, Value>> {
    let mut versions = catalog(db, project)?;
    let mut stmt = db.prepare(
        "SELECT a.id,m.number,g.stamp,g.version,lock.number,g.selected
     FROM assets a JOIN version_members m ON m.asset=a.id
     JOIN version_groups g ON g.project=a.project AND g.name=a.name
     LEFT JOIN (SELECT p.asset,p.project,o.name FROM material_pins p JOIN assets o ON o.id=p.asset
                WHERE p.room=?1) p ON p.project=a.project AND p.name=a.name
     LEFT JOIN version_members lock ON lock.asset=p.asset
     WHERE a.project=?2 AND a.room IS NULL",
    )?;
    let mut rows = stmt.query([room, project])?;
    while let Some(r) = rows.next()? {
        let id = r.get::<_, i64>(0)?;
        let locked = r.get::<_, Option<i64>>(4)?;
        if let Some(v) = versions.get_mut(&id) {
            v["locked"] = json!(locked);
            v["multiple"] = json!(true);
        } else {
            let number = r.get::<_, i64>(1)?;
            let current = (r.get::<_, Option<i64>>(5)? == Some(id)).then_some(number);
            versions.insert(
                id,
                json!({"locked":locked,"number":number,"multiple":false,
                "current":current,"version":r.get::<_,i64>(3)?,"stamp":r.get::<_,i64>(2)?}),
            );
        }
    }
    Ok(versions)
}

pub(crate) fn missing(db: &Connection, room: i64) -> Result<Option<i64>> {
    Ok(db
        .query_row(
            "SELECT asset FROM material_pins WHERE room=? AND NOT EXISTS(
     SELECT 1 FROM version_members WHERE asset=material_pins.asset) ORDER BY asset LIMIT 1",
            [room],
            |r| r.get(0),
        )
        .optional()?)
}

impl Store {
    pub fn pin_material(&mut self, room: i64, id: i64, stamp: i64, pin: bool) -> Result<bool> {
        if room <= 0 || self.active != room || self.project <= 0 {
            return Ok(false);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM rooms WHERE id=? AND project=? AND folder='inbox')",
            [room, self.project],
            |r| r.get::<_, bool>(0),
        )? || !crate::projects::active(&tx, self.project)?
        {
            return Ok(false);
        }
        if stamp == 0 && !pin && missing(&tx, room)? == Some(id) {
            tx.execute(
                "DELETE FROM material_pins WHERE room=? AND asset=?",
                [room, id],
            )?;
            tx.commit()?;
            return Ok(true);
        }
        let Some((name,selected))=tx.query_row("SELECT a.name,g.selected FROM version_groups g
           JOIN assets a ON g.name=a.name AND g.project=a.project JOIN version_members m ON m.asset=a.id
           WHERE a.id=? AND a.project=? AND g.stamp=? AND a.room IS NULL AND a.kind NOT IN ('loading','indexing','processing')
           AND NOT EXISTS(SELECT 1 FROM repeated_material WHERE asset=a.id)",
           [id,self.project,stamp],|r|Ok((r.get::<_,String>(0)?,r.get::<_,Option<i64>>(1)?))).optional()?
        else {return Ok(false)};
        if pin {
            tx.execute("INSERT INTO material_pins VALUES(?,?,?,?) ON CONFLICT(room,family) DO UPDATE SET asset=excluded.asset",
                       params![room,self.project,family(&name),id])?;
        } else if tx.execute(
            "DELETE FROM material_pins WHERE room=? AND asset=?",
            [room, id],
        )? == 0
        {
            return Ok(false);
        }
        tx.execute(
            "UPDATE version_groups SET stamp=stamp+1 WHERE project=? AND name=?",
            params![self.project, name],
        )?;
        if let Some(picked) = if pin { Some(id) } else { selected } {
            tx.execute("INSERT INTO change_stream(project,room,source,kind,ref) VALUES(?,?,0,'selection',?)",
                       [self.project,room,picked])?;
        }
        tx.commit()?;
        Ok(true)
    }
}

struct Suggestion {
    id: i64,
    name: String,
    key: String,
    digest: String,
    muted: bool,
    readings: i64,
    other: Option<i64>,
}

fn candidates(db: &Connection, project: i64, room: i64, id: i64) -> Result<Vec<Suggestion>> {
    if room <= 0 || project <= 0 {
        return Ok(vec![]);
    }
    let mut query=db.prepare_cached("SELECT f.id,f.name,f.digest,f.stamp,f.selected,f.revision,f.muted,f.readings,
      (SELECT max(a.id) FROM assets a WHERE a.project=f.project AND a.name=f.name AND a.room IS NULL
       AND a.kind!='loading') FROM read_attachments f WHERE f.project=? AND f.room=? AND (?3=0 OR f.id=?3)
       AND f.readings>=2 ORDER BY f.id DESC")?;
    Ok(query
        .query_map([project, room, id], |r| {
            let (id, stamp, selected, revision, readings, newest) = (
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, i64>(7)?,
                r.get::<_, Option<i64>>(8)?,
            );
            let key = format!(
                "{project}.{room}.{id}.{stamp}.{selected}.{revision}.{readings}.{}",
                newest.unwrap_or(0)
            );
            Ok(Suggestion {
                id,
                name: r.get(1)?,
                key,
                digest: r.get(2)?,
                muted: r.get(6)?,
                readings,
                other: (selected > 0).then_some(selected).or(newest),
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn suggestions(
    db: &Connection,
    project: i64,
    room: i64,
    files: &mut [Value],
) -> Result<Value> {
    let mut offer = Value::Null;
    for c in candidates(db, project, room, 0)? {
        if c.muted {
            if let Some(f) = files.iter_mut().find(|f| f["id"] == c.id) {
                f["dismissed"] = json!(c.key);
            }
        } else if offer.is_null() {
            offer =
                json!({"id":c.id,"name":c.name,"count":c.readings,"token":c.key,"other":c.other});
        }
    }
    Ok(offer)
}

fn validate(
    db: &Connection,
    project: i64,
    room: i64,
    id: i64,
    key: &str,
    muted: bool,
) -> Result<Suggestion> {
    ensure!(crate::projects::active(db, project)?, "project closed");
    candidates(db, project, room, id)?
        .into_iter()
        .find(|c| c.id == id && c.key == key && c.muted == muted)
        .context("attachment or choice changed")
}

pub(crate) fn compare_offer(
    db: &Connection,
    project: i64,
    room: i64,
    id: i64,
    key: &str,
) -> Result<Value> {
    let tx = db.unchecked_transaction()?;
    let c = validate(&tx, project, room, id, key, false)?;
    let file = |id| -> Result<File> {
        Ok(tx.query_row(
            "SELECT a.kind,a.bytes,coalesce(m.number,0) FROM assets a
         LEFT JOIN version_members m ON m.asset=a.id WHERE a.id=?",
            [id],
            |r| {
                Ok(File {
                    asset: id,
                    kind: r.get(0)?,
                    bytes: r.get(1)?,
                    number: r.get(2)?,
                    used: false,
                })
            },
        )?)
    };
    let attachment = file(id)?;
    let other = file(c.other.context("no same-name project file")?)?;
    let diff = difference(&tx, &attachment, &other)?;
    let body = format!(
        "对话附件 · {} 字节\n项目第 {} 份 · {} 字节\n\n只列第一处文字差异。存入后仍保留两份原件，项目当前版本不变。\n\n{}",
        attachment.bytes, other.number, other.bytes, diff
    );
    tx.commit()?;
    validate(db, project, room, id, key, false)?;
    Ok(
        json!({"event":"preview","offer_room":room,"offer_key":key,"asset":id,
       "position":format!("{} · 存入前比较",c.name),"part":1,"count":1,"text":body}),
    )
}

impl Store {
    pub fn remind_material(&self, id: i64, key: &str, enable: bool) -> Result<()> {
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        let c = validate(&tx, self.project, self.active, id, key, enable)?;
        tx.execute(
            "INSERT OR REPLACE INTO material_choices(project,digest,muted) VALUES(?,?,?)",
            params![self.project, c.digest, !enable],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn accept_material(&self, id: i64, key: &str) -> Result<Option<String>> {
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        validate(&tx, self.project, self.active, id, key, false)?;
        self.copy_attachment(tx, id, self.project)
    }
}
