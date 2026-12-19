use super::*;
use crate::{discovery, ingest};

fn add(s: &Store, name: &str, shared: bool) -> Result<i64> {
    let id = s.upload(name, shared)?;
    s.append(id, name.as_bytes())?;
    s.finish_upload(id, name.len() as i64)?;
    ingest::build(&s.db, id)?;
    Ok(id)
}

#[test]
fn normalize_names_for_new_move_and_rename_without_merging_old_projects() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    s.project_select(-1, "  A  课题 ")?;
    let id = s.project;
    assert!(s.project_select(-1, "a 课题").is_err());
    s.rename_project(id, "A 课题")?;
    s.project_select(-1, "B")?;
    assert!(s.rename_project(s.project, "a   课题").is_err());
    let turn = s.begin("old", "chat")?;
    s.finish(turn, "done", "complete")?;
    assert!(s.relocate(s.active, s.project, "new:a  课题").is_err());
    s.change_project(id, "archive", 1).unwrap_err();
    s.change_project(id, "archive", 2)?;
    assert!(s.project_select(-1, "A 课题").is_err());
    assert!(s.relocate(s.active, s.project, &id.to_string()).is_err());
    assert_eq!(s.projects()?.len(), 2);
    Ok(())
}

#[test]
fn restore_preserves_each_folder_and_purge_keeps_independent_chats_and_attachments() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    s.project_select(-1, "星图")?;
    let project = s.project;
    let shared = add(&s, "共享.txt", true)?;
    let local = add(&s, "聊天.txt", false)?;
    let turn = s.begin("chat", "文字")?;
    let room = s.active;
    assert!(s.change_project(project, "archive", 1).is_err());
    s.finish(turn, "结果", "complete")?;
    discovery::authorize(&s.db, project, true)?;
    s.manage("open", 0, "")?;
    let second = s.begin("second", "原先已归档")?;
    let archived = s.active;
    s.finish(second, "是", "complete")?;
    s.manage("move", archived, "archive")?;
    s.project_select(0, "")?;
    let third = s.begin("third", "移入")?;
    let moved = s.active;
    s.finish(third, "是", "complete")?;
    s.relocate(moved, 0, &project.to_string())?;
    s.manage("move", moved, "trash")?;
    s.change_project(project, "archive", 1)?;
    assert!(!discovery::allowed(&s.db, project));
    assert!(discovery::authorize(&s.db, project, true).is_err());
    assert!(s.project_select(project, "").is_err());
    s.navigate(room)?;
    assert!(!s.writable()?);
    s.change_project(project, "trash", 2)?;
    assert!(s.change_project(project, "purge", 2).is_err());
    s.change_project(project, "inbox", 3)?;
    s.change_project(project, "trash", 4)?;
    assert!(s.change_project(project, "purge", 3).is_err());
    s.change_project(project, "purge", 5)?;
    drop(s);
    let mut s = Store::open(tmp.path())?;
    for (id, folder) in [(room, "inbox"), (archived, "archive"), (moved, "trash")] {
        let row =
            s.db.query_row("SELECT project,folder FROM rooms WHERE id=?", [id], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })?;
        assert_eq!(row, (0, folder.into()));
    }
    for table in ["assets", "passages", "parts", "version_members"] {
        let key = if table == "assets" { "id" } else { "asset" };
        assert_eq!(
            s.db.query_row(
                &format!("SELECT count(*) FROM {table} WHERE {key}=?"),
                [shared],
                |r| r.get::<_, i64>(0)
            )?,
            0
        );
    }
    assert_eq!(
        s.db.query_row(
            "SELECT project,room,turn FROM assets WHERE id=?",
            [local],
            |r| Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?
            ))
        )?,
        (0, room, turn)
    );
    s.project_select(-1, "星图")?;
    assert!(s.project > project);
    Ok(())
}

#[test]
fn removing_finding_never_deletes_the_users_continuation() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    s.project_select(-1, "提醒")?;
    let project = s.project;
    for room in 1..=2 {
        s.project_select(0, "")?;
        let turn = s.begin(&format!("d{room}"), "finding")?;
        s.finish(turn, "原资料", "complete")?;
        s.db.execute(
            "INSERT INTO discoveries VALUES(?,?,?,?)",
            params![s.active, project, format!("key{room}"), turn],
        )?;
        if room == 2 {
            let answer = s.begin("d2", "继续问")?;
            s.finish(answer, "已完成", "complete")?;
        }
    }
    s.change_project(project, "trash", 1)?;
    s.change_project(project, "purge", 2)?;
    assert_eq!(
        s.db.query_row("SELECT count(*) FROM rooms", [], |r| r.get::<_, i64>(0))?,
        1
    );
    assert_eq!(
        s.db.query_row("SELECT group_concat(prompt) FROM turns", [], |r| r
            .get::<_, String>(0))?,
        "继续问"
    );
    Ok(())
}
