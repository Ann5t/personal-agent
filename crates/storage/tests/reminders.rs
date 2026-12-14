use agent_protocol::{
    SpaceKind, new_id, now_ms,
    reminders::{Change, Reminder, Repeat, Timing},
};
use agent_storage::{EditSpace, Store};
use tempfile::tempdir;

fn add(db: &Store, at: i64, repeat: Repeat) -> anyhow::Result<Reminder> {
    let change = Change::Add {
        space: None,
        anchor: None,
        request: new_id(),
        timing: Timing {
            brief: None,
            title: "查看实验结果".into(),
            due: at,
            offset_minutes: 480,
            repeat,
        },
    };
    Ok(db.reminder(change)?.unwrap())
}

#[test]
fn late_delivery_is_once_and_replaying_a_request_must_not_create_new_receipts() -> anyhow::Result<()>
{
    let dir = tempdir()?;
    let db = Store::open(dir.path())?;
    let at = now_ms() + 3600000;
    assert!(add(&db, now_ms() - 1, Repeat::Daily).is_err());
    let new = add(&db, at, Repeat::Once)?;
    let replay = Change::Add {
        space: None,
        anchor: None,
        request: new.id.clone(),
        timing: new.timing.clone(),
    };
    assert_eq!(db.reminder(replay)?.unwrap(), new);
    let note = db.thread(&new.space, None)?;
    assert_eq!(note.messages.len(), 2);
    assert!(
        note.messages
            .iter()
            .all(|m| m.details.local_note && m.details.private)
    );
    let revision = db.revision()?;
    assert_eq!(db.due_reminders(at - 1)?, 0);
    assert_eq!(db.revision()?, revision);
    assert_eq!(db.due_reminders(at + 86_400_000)?, 1);
    assert_eq!(db.due_reminders(at + 86_400_001)?, 0);
    let done = db.reminders()?.pop().unwrap();
    assert!(done.done);
    assert_eq!(db.inbox(false, None)?.notices.len(), 1);
    assert!(
        db.reminder(Change::Remove {
            id: new.id,
            revision: 1
        })
        .is_err()
    );
    assert!(
        db.reminder(Change::Remove {
            id: done.id,
            revision: done.revision
        })?
        .is_none()
    );
    Ok(())
}

#[test]
fn restored_devices_dont_replay_original_reminders_and_one_missed_notice_covers_many_days()
-> anyhow::Result<()> {
    let dir = tempdir()?;
    let peer = tempdir()?;
    let db = Store::open(dir.path())?;
    let at = now_ms() + 3600000;
    let item = add(&db, at, Repeat::Daily)?;
    let password = b"local-test-password";
    let data = db.export_backup(password)?;
    let copy = Store::open(peer.path())?;
    copy.restore_backup(copy.inspect_backup(data, password)?)?;
    let after = at + 100 * 86_400_000_i64;
    assert_eq!(copy.due_reminders(after)?, 0);
    let imported = copy.reminders()?.pop().unwrap();
    assert!(imported.paused);
    assert_eq!(item.anchor, imported.anchor);
    assert_eq!(db.due_reminders(after)?, 1);
    assert_eq!(db.due_reminders(after + 1)?, 0);
    assert_eq!(db.reminders()?[0].timing.due, after + 86_400_000);
    Ok(())
}

#[test]
fn parent_archive_and_exclusion_pause_before_a_future_delivery() -> anyhow::Result<()> {
    let dir = tempdir()?;
    let db = Store::open(dir.path())?;
    let at = now_ms() + 3600000;
    let item = add(&db, at, Repeat::Daily)?;
    let project = db.create_space(SpaceKind::Project, "实验")?;
    db.edit_space(
        &item.space,
        1,
        EditSpace::Move {
            parent: Some(project.id.clone()),
        },
    )?;
    let archived = db.edit_space(
        &project.id,
        project.revision,
        EditSpace::Archive { archived: true },
    )?;
    assert!(db.reminders()?[0].paused);
    db.edit_space(
        &project.id,
        archived.revision,
        EditSpace::Archive { archived: false },
    )?;
    assert_eq!(db.due_reminders(at)?, 0);
    let current = &db.reminders()?[0];
    db.reminder(Change::Edit {
        id: item.id,
        revision: current.revision,
        timing: item.timing,
    })?;
    db.allow_inbox(&project.id, false)?;
    assert!(db.reminders()?[0].paused);
    assert_eq!(db.due_reminders(at)?, 0);
    Ok(())
}

#[test]
fn backup_keeps_verified_links_without_cloning_a_live_prompt_or_its_grant() -> anyhow::Result<()> {
    use agent_protocol::{
        Api, Model, Service, ServiceInput,
        reminders::{Brief, Report},
    };
    let home = tempdir()?;
    let other = tempdir()?;
    let db = Store::open(home.path())?;
    let provider = db.configure(ServiceInput {
        service: Service {
            id: String::new(),
            name: "测试".into(),
            endpoint: "https://test.invalid/v1".into(),
            api: Api::Chat,
            models: vec![Model {
                id: "qa".into(),
                ..Model::default()
            }],
            has_key: false,
        },
        key: Some("local-only".into()),
    })?;
    let at = now_ms() + 3600000;
    let time = Timing {
        brief: Some(Box::new(Brief {
            service: provider,
            model: "qa".into(),
            native: false,
            sources: vec![],
            terms: String::new(),
        })),
        title: "今天出一道数学练习题".into(),
        due: at,
        offset_minutes: 480,
        repeat: Repeat::Daily,
    };
    let add = |timing: Timing| {
        db.reminder(Change::Add {
            request: new_id(),
            space: None,
            anchor: None,
            timing,
        })
    };
    assert!(
        add(Timing {
            title: "今日 AI 资讯".into(),
            ..time.clone()
        })
        .is_err()
    );
    add(time)?;
    assert_eq!(db.due_reminders(at)?, 0);
    let item = db.reserve_briefs(at)?.pop().unwrap();
    assert!(db.reserve_briefs(at)?.is_empty());
    let report = Report {
        model: "预览".into(),
        links: vec![
            agent_domain::web::citation("https://example.org/info", "原始链接", "真实摘要")
                .unwrap(),
        ],
        ..Report::default()
    };
    assert!(db.deliver_brief(&item, "题目", &report)?);
    assert!(!db.deliver_brief(&item, "迟到", &report)?);
    // Neither a clock rollback nor an imported store may reissue the call.
    assert!(db.reserve_briefs(at)?.is_empty());
    let newer = db.reserve_briefs(at + 86_400_000)?.pop().unwrap();
    let password = b"preview-test-password";
    let data = db.export_backup(password)?;
    let copy = Store::open(other.path())?;
    copy.restore_backup(copy.inspect_backup(data, password)?)?;
    let saved = &copy.reminders()?[0];
    assert!(saved.paused && !saved.running);
    assert_eq!(
        copy.inbox(false, None)?.notices[0]
            .brief
            .as_ref()
            .unwrap()
            .links,
        report.links
    );
    assert!(!copy.brief_allowed(&newer)?);
    assert!(copy.reserve_briefs(at + 2 * 86_400_000)?.is_empty());
    assert!(db.brief_allowed(&newer)?);
    db.allow_inbox(&newer.space, false)?;
    assert!(!db.brief_allowed(&newer)?);
    assert!(!db.deliver_brief(&newer, "未授权", &report)?);
    assert!(db.inbox(false, None)?.notices.is_empty());
    Ok(())
}
