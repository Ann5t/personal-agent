//! Explicit feedback belongs to a delivered finding, even when its reply thread
//! is independent of the project which produced it. Opening is not a vote.
use super::*;

pub(super) fn schema(db: &Connection) -> Result<()> {
    db.execute_batch(
        "
      CREATE TABLE finding_feedback(
         room INTEGER PRIMARY KEY, value TEXT NOT NULL CHECK(value IN ('useful','less','')),
         revision INTEGER NOT NULL);
      CREATE TRIGGER remove_finding_feedback BEFORE DELETE ON rooms
      WHEN EXISTS(SELECT 1 FROM discoveries d WHERE d.room=OLD.id) BEGIN
        UPDATE follows SET revision=revision+1
           WHERE project=(SELECT project FROM discoveries WHERE room=OLD.id);
        DELETE FROM finding_feedback WHERE room=OLD.id;
      END;
      CREATE TRIGGER hide_finding_feedback AFTER UPDATE OF folder ON rooms
      WHEN (OLD.folder='trash')!=(NEW.folder='trash') BEGIN
        UPDATE follows SET revision=revision+1
           WHERE project=(SELECT project FROM discoveries WHERE room=OLD.id);
      END;",
    )?;
    Ok(())
}

pub fn apply(db: &Connection, room: i64, change: &str) -> Result<bool> {
    let (version, value) = change.split_once(':').context("missing feedback version")?;
    let expected = version.parse::<i64>()?;
    ensure!(
        room > 0 && expected >= 0 && matches!(value, "useful" | "less" | ""),
        "invalid feedback"
    );
    let tx = db.unchecked_transaction()?;
    let Some((project, previous, revision)) = tx
        .query_row(
            "SELECT d.project,coalesce(v.value,''),coalesce(v.revision,0) FROM discoveries d
         JOIN rooms r ON r.id=d.room JOIN follows f ON f.project=d.project
         LEFT JOIN finding_feedback v ON v.room=d.room
         WHERE d.room=? AND r.folder='inbox' AND f.allowed=1
           AND NOT EXISTS(SELECT 1 FROM source_news s WHERE s.room=d.room AND s.retired=1)",
            [room],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            },
        )
        .optional()?
    else {
        return Ok(false);
    };
    if previous == value {
        return Ok(true);
    }
    if expected != revision {
        return Ok(false);
    }
    tx.execute(
        "INSERT INTO finding_feedback(room,value,revision) VALUES(?,?,1)
      ON CONFLICT(room) DO UPDATE SET value=excluded.value,revision=revision+1",
        params![room, value],
    )?;
    // A deliberate reaction acknowledges this finding, not any later task.
    // Undo never recreates an already dismissed notification.
    tx.execute(
        "UPDATE news_state SET opened=unixepoch() WHERE room=? AND opened IS NULL",
        [room],
    )?;
    // Reject a proposal prepared against the old preference, even after undo.
    // Preserve an existing due time unless other changes already require work.
    tx.execute(
        "UPDATE exploration SET stamp=CAST(CAST(stamp AS INTEGER)+1 AS TEXT)
      WHERE project=?1 AND stamp=(SELECT CAST(revision AS TEXT) FROM follows WHERE project=?1)",
        [project],
    )?;
    tx.execute(
        "UPDATE follows SET revision=revision+1 WHERE project=?",
        [project],
    )?;
    tx.commit()?;
    Ok(true)
}

pub(super) fn inbox(db: &Connection, project: i64) -> Result<Vec<Value>> {
    let mut q = db.prepare(
        "SELECT t.reply,n.opened IS NOT NULL,coalesce(v.value,'')
        FROM discoveries d JOIN turns t ON t.seq=d.initial JOIN rooms r ON r.id=d.room
        JOIN follows f ON f.project=d.project AND f.allowed=1
        LEFT JOIN news_state n ON n.room=d.room LEFT JOIN finding_feedback v ON v.room=d.room
        WHERE d.project=? AND r.folder!='trash' AND t.state='complete'
        AND NOT EXISTS(SELECT 1 FROM stale_personal WHERE turn=d.initial)
        AND NOT EXISTS(SELECT 1 FROM source_news s WHERE s.room=d.room AND s.retired=1)
        ORDER BY d.initial DESC",
    )?;
    Ok(q.query_map([project], |r| {
        Ok(json!({"text":r.get::<_,String>(0)?,
        "opened":r.get::<_,bool>(1)?,"feedback":r.get::<_,String>(2)?}))
    })?
    .collect::<rusqlite::Result<_>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reaction_clears_only_the_finding_and_does_not_force_an_extra_search() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut s = Store::open(tmp.path())?;
        let source = s.begin("other", "时间有变化")?;
        s.finish(source, "核对", "complete")?;
        authorize(&s.db, 0, true)?;
        let stamp = stamp(&s.db, 0)?;
        publish(
            &mut s.db,
            0,
            &stamp,
            &json!({"branch":{"sources":[{"id":source,"quote":"时间有变化"}]},"items":[{"title":"改期","text":"改在下周","urls":[]}],"next":4102444800_i64}),
        )?;
        let room =
            s.db.query_row("SELECT room FROM discoveries", [], |r| r.get::<_, i64>(0))?;
        assert!(apply(&s.db, room, "0:less")?);
        assert!(apply(&s.db, room, "1:")?);
        assert!(pending(&s.db)?.is_empty());
        assert_eq!(inbox(&s.db, 0)?[0]["opened"], true);
        assert_eq!(
            s.db.query_row("SELECT count(*) FROM attention WHERE room=?", [room], |r| r
                .get::<_, i64>(0))?,
            0
        );
        let n = s.begin("other", "新的要求")?;
        s.finish(n, "收到", "complete")?;
        assert!(apply(&s.db, room, "2:useful")?);
        assert!(pending(&s.db)?.contains(&0));
        Ok(())
    }

    #[test]
    fn opening_is_not_a_vote_and_an_old_device_cannot_override_a_change() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut s = Store::open(tmp.path())?;
        s.project_select(-1, "味道")?;
        let p = s.project;
        authorize(&s.db, p, true)?;
        authorize(&s.db, 0, true)?;
        let room = deliver(&s.db, p, "f1", "咖啡", "新品")?.unwrap();
        let before = stamp(&s.db, p)?;
        assert_eq!(
            inbox(&s.db, p)?[0],
            json!({"text":"新品","feedback":"","opened":false})
        );
        s.db.execute(
            "UPDATE news_state SET opened=unixepoch() WHERE room=?",
            [room],
        )?;
        assert_eq!(inbox(&s.db, p)?[0]["feedback"], "");
        assert!(apply(&s.db, room, "0:less")?);
        let changed = stamp(&s.db, p)?;
        assert_ne!(before, changed);
        assert!(apply(&s.db, room, "0:less")?);
        assert!(!apply(&s.db, room, "0:useful")?);
        assert_eq!(stamp(&s.db, p)?, changed);
        assert_eq!(inbox(&s.db, p)?[0]["feedback"], "less");
        assert!(inbox(&s.db, 0)?.is_empty());
        assert!(apply(&s.db, room, "1:")?);
        assert_eq!(inbox(&s.db, p)?[0]["feedback"], "");
        assert!(!apply(&s.db, room, "0:useful")?);
        assert!(apply(&s.db, room, "2:useful")?);
        assert!(!publish(
            &mut s.db,
            p,
            &changed,
            &json!({"items":[{"title":"过时","text":"旧提醒","urls":[]}]})
        )?);
        assert_eq!(inbox(&s.db, p)?.len(), 1);
        drop(s);
        let mut s = Store::open(tmp.path())?;
        assert_eq!(inbox(&s.db, p)?[0]["feedback"], "useful");
        s.project_select(0, "")?;
        let original = stamp(&s.db, p)?;
        s.manage("move", room, "trash")?;
        assert_ne!(stamp(&s.db, p)?, original);
        assert!(!apply(&s.db, room, "3:")?);
        assert!(inbox(&s.db, p)?.is_empty());
        s.manage("move", room, "inbox")?;
        assert_eq!(inbox(&s.db, p)?[0]["feedback"], "useful");
        authorize(&s.db, p, false)?;
        assert!(!apply(&s.db, room, "3:")?);
        assert!(inbox(&s.db, p)?.is_empty());
        s.manage("move", room, "trash")?;
        s.manage("open", room, "")?;
        let last =
            s.db.query_row("SELECT last_seq FROM rooms WHERE id=?", [room], |r| {
                r.get(0)
            })?;
        s.purge(room, last)?;
        assert_eq!(
            s.db.query_row("SELECT count(*) FROM finding_feedback", [], |r| r
                .get::<_, i64>(0))?,
            0
        );
        Ok(())
    }

    #[test]
    fn do_not_publish_an_interrupted_review_as_a_decision() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut s = Store::open(tmp.path())?;
        authorize(&s.db, 0, true)?;
        let before = stamp(&s.db, 0)?;
        let seq = s.begin("t", "有新变化")?;
        let report = json!({"branch":{"sources":[{"id":seq,"quote":"有新变化"}]},"items":[{"title":"下雨","text":"活动移入室内","urls":[]}],"next":4102444800_i64});
        assert!(!publish(&mut s.db, 0, &before, &report)?);
        assert!(inbox(&s.db, 0)?.is_empty());
        s.finish(seq, "收到", "complete")?;
        assert!(!publish(&mut s.db, 0, &before, &report)?);
        let now = stamp(&s.db, 0)?;
        assert!(publish(&mut s.db, 0, &now, &report)?);
        assert!(!publish(&mut s.db, 0, &now, &report)?);
        assert_eq!(inbox(&s.db, 0)?.len(), 1);
        Ok(())
    }
}
