use super::*;
use zeroize::Zeroizing;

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
    turn.reference = Some(doc.citation());
    assert!(db.begin(&turn).is_err());
    turn.reference = None;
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
    drop(db);
    let db = Store::open(dir.path())?;
    let doc = db.files(Some(&project))?.remove(0);
    db.delete_file(&project, &doc.id, doc.version)?;
    let row = db.trash(None)?.remove(0);
    assert!(!row.can_purge);
    assert!(db.purge_file(&project, &doc.id, row.removed).is_err());
    let password = "一次性测试口令 123".as_bytes();
    let data = db.export_backup(password)?;
    let other = tempdir()?;
    let peer = Store::open(other.path())?;
    peer.restore_backup(peer.inspect_backup(Zeroizing::new(data), password)?)?;
    assert!(peer.files(None)?.is_empty());
    assert_eq!(peer.overview()?.trash.unwrap().get(&project), Some(&1));
    peer.recover_file(&project, &doc.id, row.removed)?;
    assert_eq!(peer.content(&doc.id, None)?.text, "九点开门");
    Ok(())
}
