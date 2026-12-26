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
fn purge_preserves_only_existing_document_editors_and_readers() -> Result<()> {
    use crate::documents::{call, command, decorate, download};
    use serde_json::json;
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    s.db.execute_batch("INSERT INTO devices VALUES('desk','desktop',0,0)")?;
    s.project_select(-1, "讲义")?;
    let project = s.project;
    let turn = s.begin("a", "创建新稿")?;
    let draft = call(
        &s.db,
        s.active,
        turn,
        &json!({"action":"create","title":"讲义","quote":"创建新稿",
        "edits":[{"kind":"text","text":"原稿"}]}),
    )?;
    assert_eq!(draft["doc"], 1);
    s.finish(turn, "已写", "complete")?;
    for (remote, edit) in [("b", true), ("c", false)] {
        s.manage("open", 0, "")?;
        let t = s.begin(remote, "修改同一份稿")?;
        call(&s.db, s.active, t, &json!({"action":"read","doc":1}))?;
        if edit {
            call(
                &s.db,
                s.active,
                t,
                &json!({"action":"update","doc":1,"base":1,"reason":"继续",
                "edits":[{"part":2,"text":"合稿"}]}),
            )?;
        }
        s.finish(t, "完成", "complete")?;
    }
    let published = command(
        &s.db,
        1,
        "desk",
        &json!({"action":"publish","room":1,"doc":1,"base":2,"key":"issue"}),
    )?;
    command(
        &s.db,
        1,
        "desk",
        &json!({"action":"printed","room":1,"doc":1,"key":"paper","base":2}),
    )?;
    let sha = &published["print"]["sha"];
    let html = download(
        &s.db,
        1,
        "desk",
        &json!({"room":1,"doc":1,"version":2,"sha":sha}),
    )?;
    s.manage("open", 0, "")?;
    let other = s.begin("old", "同项目无关联对话")?;
    s.finish(other, "对照", "complete")?;
    s.change_project(project, "trash", 1)?;
    assert!(command(&s.db, 1, "desk", &json!({"action":"read","room":1,"doc":1})).is_err());
    s.change_project(project, "purge", 2)?;
    drop(s);
    let mut s = Store::open(tmp.path())?;
    for room in [1, 2, 3] {
        let mut rows = vec![json!({"seq":room})];
        decorate(&s.db, room, &mut rows)?;
        assert_eq!(rows[0]["documents"][0]["doc"], 1, "{room}");
        let read = command(
            &s.db,
            room,
            "desk",
            &json!({"action":"read","room":room,"doc":1}),
        )?;
        assert_eq!(read["writable"], room != 3);
        assert_eq!(read["follow"]["printed"], true);
        if room == 3 {
            assert!(
                command(
                    &s.db,
                    3,
                    "desk",
                    &json!({"action":"edit","room":3,"doc":1,
                "base":2,"key":"denied","edits":[{"part":2,"text":"只读不能写"}]})
                )
                .is_err()
            );
        }
        assert_eq!(
            download(
                &s.db,
                room,
                "desk",
                &json!({"room":room,"doc":1,"version":2,"sha":sha})
            )?,
            html
        );
    }
    for room in [3, 4] {
        s.navigate(room)?;
        let t = s.begin(if room == 3 { "c" } else { "old" }, "继续")?;
        assert!(
            call(&s.db, room, t, &json!({"action":"list"}))?["items"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert!(call(&s.db, room, t, &json!({"action":"read","doc":1})).is_err());
        s.finish(t, "对照", "complete")?;
    }
    s.project_select(0, "")?;
    let fresh = s.begin("unrelated", "无关独立对话")?;
    assert!(call(&s.db, s.active, fresh, &json!({"action":"read","doc":1})).is_err());
    assert!(
        command(
            &s.db,
            s.active,
            "desk",
            &json!({"action":"read","room":s.active,"doc":1})
        )
        .is_err()
    );
    assert!(
        download(
            &s.db,
            s.active,
            "desk",
            &json!({"room":s.active,"doc":1,"version":2,"sha":sha})
        )
        .is_err()
    );
    let updated = command(
        &s.db,
        2,
        "desk",
        &json!({"action":"edit","room":2,"doc":1,"base":2,
        "key":"extend","edits":[{"part":2,"text":"接着写"}]}),
    )?;
    assert_eq!(updated["version"], 3);
    Ok(())
}

#[test]
fn a_moved_editor_blocks_purge_until_the_original_scope_is_restored() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    s.project_select(-1, "甲")?;
    let project = s.project;
    let t = s.begin("owner", "制作讲义")?;
    let room = s.active;
    crate::documents::call(
        &s.db,
        room,
        t,
        &json!({"action":"create","quote":"制作讲义","title":"光线追迹","edits":[]}),
    )?;
    s.finish(t, "完成", "complete")?;
    s.relocate(room, project, "0")?;
    s.change_project(project, "trash", 1)?;
    let err = s.change_project(project, "purge", 2).unwrap_err();
    assert!(err.to_string().contains("光线追迹"), "{err}");
    s.change_project(project, "inbox", 2)?;
    s.relocate(room, 0, &project.to_string())?;
    s.change_project(project, "trash", 3)?;
    s.change_project(project, "purge", 4)?;
    let mut rows = vec![json!({"seq":t})];
    crate::documents::decorate(&s.db, room, &mut rows)?;
    assert_eq!(rows[0]["documents"][0]["title"], "光线追迹");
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
