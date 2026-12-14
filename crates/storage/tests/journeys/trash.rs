use super::*;
use agent_storage::CopyDestination::{New, Project};

#[test]
fn trash_excludes_every_version_from_lookup_search_and_fresh_prompts() -> anyhow::Result<()> {
    let dir = tempdir()?;
    let db = Store::open(dir.path())?;
    model(&db, "primary");
    let project = db.create_space(SpaceKind::Project, "读书会")?.id;
    let other = db.create_space(SpaceKind::Project, "别的项目")?.id;
    let inputs = prepare(&[upload("资料.txt", "仅在资料中出现的编号", true)])?;
    let doc = db.upload(&project, &inputs)?.remove(0);
    let new = prepare(&[upload("资料.txt", "仅在资料中出现的编号2", true)])?;
    let next = db.revise(&doc.id, 1, &new[0], "更新")?;
    assert!(db.delete_file(&other, &doc.id, next.version).is_err());
    assert!(db.delete_file(&project, &doc.id, 1).is_err());
    db.delete_file(&project, &doc.id, next.version)?;
    assert!(db.files(None)?.is_empty());
    assert!(db.search("资料.txt", None)?.is_empty());
    assert!(db.search("仅在资料", Some(&project))?.is_empty());
    assert!(db.content(&doc.id, Some(1)).is_err());
    assert!(db.versions(&doc.id).is_err());
    assert!(db.share_file(&doc.id, true).is_err());
    assert!(db.restore(&doc.id, next.version, 1).is_err());
    let mut turn = request(&db, Some(project.clone()));
    turn.references = vec![doc.citation()];
    assert!(db.begin(&turn).is_err());
    turn.references.clear();
    turn.text = "参考项目资料".into();
    let Dispatch::Start(reply) = db.begin(&turn)? else {
        panic!()
    };
    assert!(reply.prompt.references.is_empty());
    let duplicate = db.upload(&project, &inputs)?.remove(0);
    assert_ne!(duplicate.id, doc.id);
    let removed = db.trash(Some(&project))?.remove(0);
    assert!(removed.can_purge);
    assert!(db.recover_file(&other, &doc.id, removed.removed).is_err());
    db.recover_file(&project, &doc.id, removed.removed)?;
    assert_eq!(db.files(Some(&project))?.len(), 2);
    assert_eq!(db.versions(&doc.id)?.len(), 2);
    db.delete_file(&project, &doc.id, next.version)?;
    assert!(db.purge_file(&project, &doc.id, removed.removed).is_err());
    let again = db.trash(None)?.remove(0);
    db.purge_file(&project, &doc.id, again.removed)?;
    assert!(db.trash(None)?.is_empty());
    assert_eq!(db.files(Some(&project))?[0].id, duplicate.id);
    Ok(())
}

#[test]
fn deletion_survives_backup_without_breaking_historical_citations() -> anyhow::Result<()> {
    let dir = tempdir()?;
    let db = Store::open(dir.path())?;
    model(&db, "primary");
    let project = db.create_space(SpaceKind::Project, "读书会")?.id;
    let mut turn = request(&db, Some(project.clone()));
    turn.uploads.push(upload("计划.md", "九点开门", true));
    let Dispatch::Start(reply) = db.begin(&turn)? else {
        panic!()
    };
    db.claim(&reply.sent.answer)?;
    db.delete_file(&project, &reply.prompt.references[0].0.id, 1)?;
    let live = db.trash(None)?.remove(0);
    assert!(!live.can_purge);
    assert!(db.purge_file(&project, &live.id, live.removed).is_err());
    db.recover_file(&project, &live.id, live.removed)?;
    drop(db);
    let db = Store::open(dir.path())?;
    let doc = db.files(Some(&project))?.remove(0);
    db.delete_file(&project, &doc.id, doc.version)?;
    let row = db.trash(None)?.remove(0);
    assert!(row.can_purge);
    let password = "一次性测试口令 123".as_bytes();
    let data = db.export_backup(password)?;
    let other = tempdir()?;
    let peer = Store::open(other.path())?;
    peer.restore_backup(peer.inspect_backup(data, password)?)?;
    assert!(peer.files(None)?.is_empty());
    assert_eq!(peer.overview()?.trash.get(&project), Some(&1));
    peer.recover_file(&project, &doc.id, row.removed)?;
    assert_eq!(peer.content(&doc.id, None)?.text, "九点开门");
    db.purge_file(&project, &doc.id, row.removed)?;
    assert!(db.content(&doc.id, None).is_err());
    let another = tempdir()?;
    let reader = Store::open(another.path())?;
    reader.restore_backup(reader.inspect_backup(db.export_backup(password)?, password)?)?;
    assert!(reader.content(&doc.id, None).is_err());
    assert!(reader.trash(None)?.is_empty());
    let t = reader.thread(&project, None)?;
    assert_eq!(t.messages[0].details.files[0].id, doc.id);
    assert!(t.files.is_empty());
    Ok(())
}

#[test]
fn saved_copies_survive_removal_without_exporting_history_or_changing_other_files()
-> anyhow::Result<()> {
    let dir = tempdir()?;
    let db = Store::open(dir.path())?;
    model(&db, "primary");
    let chat = db.create_space(SpaceKind::Chat, "私下讨论")?.id;
    let target = db.create_space(SpaceKind::Project, "资料库")?.id;
    let other = db.create_space(SpaceKind::Project, "同名的项目")?.id;
    let attach = |place: &str, file: Upload| -> anyhow::Result<Document> {
        let mut send = request(&db, Some(place.into()));
        send.uploads.push(file);
        let Dispatch::Start(turn) = db.begin(&send)? else {
            unreachable!()
        };
        db.claim(&turn.sent.answer)?;
        db.finish(&turn.sent.answer, "已核对", &turn.details)?;
        Ok(db.content(&turn.prompt.references[0].0.id, None)?.document)
    };
    let name = "行程.md";
    let content = "仅选中这一份";
    let original = attach(&chat, upload(name, content, false))?;
    let private = attach(&target, upload(name, content, false))?;
    assert_eq!(original.origin, FileOrigin::Attachment);
    assert!(
        db.save_copy(&original.id, 1, Project(chat.clone()))
            .is_err()
    );
    assert!(
        db.save_copy(&original.id, 2, Project(target.clone()))
            .is_err()
    );
    assert!(
        db.save_copy(&private.id, 1, Project(target.clone()))
            .is_err()
    );
    let input = prepare(&[upload(name, content, true)])?;
    let direct = db.upload(&target, &input)?.remove(0);
    assert_ne!(direct.id, private.id);
    assert_eq!(direct.id, db.upload(&target, &input)?[0].id);
    assert!(!db.content(&private.id, None)?.document.shared);
    let backup = db.save_copy(&original.id, 1, Project(target.clone()))?;
    assert!(backup.shared);
    assert_ne!(backup.id, private.id);
    assert_ne!(backup.name, name);
    assert!(!db.content(&private.id, None)?.document.shared);
    assert_eq!(
        backup.id,
        db.save_copy(&original.id, 1, Project(target.clone()))?.id
    );
    db.delete_file(&chat, &original.id, 1)?;
    assert!(db.content(&original.id, None).is_err());
    assert!(
        db.save_copy(&original.id, 1, Project(other.clone()))
            .is_err()
    );
    let row = db.trash(Some(&chat))?.remove(0);
    db.recover_file(&chat, &original.id, row.removed)?;
    assert!(!db.content(&original.id, None)?.document.shared);
    db.delete_file(&chat, &original.id, 1)?;
    let row = db.trash(Some(&chat))?.remove(0);
    db.purge_file(&chat, &original.id, row.removed)?;
    assert_eq!(db.content(&backup.id, None)?.data, content.as_bytes());
    let new = prepare(&[upload(&backup.name, "新内容", true)])?.remove(0);
    let edited = db.revise(&backup.id, 1, &new, "自己修改")?;
    assert_eq!(edited.origin, FileOrigin::Saved);
    let copy = db.save_copy(&backup.id, 1, Project(other.clone()))?;
    assert_eq!(db.versions(&copy.id)?.len(), 1);
    assert_eq!(db.content(&copy.id, None)?.data, content.as_bytes());
    assert_eq!(db.content(&backup.id, None)?.data, "新内容".as_bytes());
    assert!(db.search("新内容", Some(&other))?.is_empty());
    assert!(!copy.source.contains("私下讨论"));
    let count = db.overview()?.spaces.len();
    assert!(
        db.save_copy(&original.id, 1, New("不应创建".into()))
            .is_err()
    );
    assert_eq!(count, db.overview()?.spaces.len());
    let fresh = db.save_copy(&copy.id, 1, New("新的项目".into()))?;
    assert_eq!(db.files(Some(&fresh.space))?.len(), 1);
    assert_eq!(fresh.digest, copy.digest);
    Ok(())
}
