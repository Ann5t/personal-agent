use super::*;
use std::io::{Read, Write};
fn raw(mut file: ArchiveFile) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    file.read_to_end(&mut data)?;
    Ok(data)
}
fn spool(data: &[u8]) -> Result<ArchiveFile> {
    let mut file = tempfile::tempfile()?;
    file.write_all(data)?;
    Ok(file)
}

#[test]
fn a_first_project_migrates_without_preferences_or_authorizations() -> Result<()> {
    let source = tempfile::tempdir()?;
    let destination = tempfile::tempdir()?;
    let store = Store::open(source.path())?;
    let pass = "测试换机时的备份用密码".as_bytes();
    assert!(store.export_backup(pass).is_err());
    let a = store.create_space(SpaceKind::Project, "周末读书")?;
    let sealed = store.export_backup(pass)?;
    let dest = Store::open(destination.path())?;
    let checked = dest.inspect_backup(sealed, pass)?;
    assert_eq!(checked.summary().projects, 1);
    assert!(dest.overview()?.spaces.is_empty());
    dest.restore_backup(checked)?;
    assert_eq!(dest.overview()?.spaces[0].id, a.id);
    Ok(())
}

const SECRET: &[u8] = b"test pass phrase 471";
#[test]
fn modified_payload_wrong_password_and_truncation_are_rejected_before_restore() -> Result<()> {
    let a = tempfile::tempdir()?;
    let b = tempfile::tempdir()?;
    let original = Store::open(a.path())?;
    let local = Store::open(b.path())?;
    original.create_space(SpaceKind::Project, "旅程演示标题")?;
    let sealed = raw(original.export_backup(SECRET)?)?;
    let more = raw(original.export_backup(SECRET)?)?;
    assert_ne!(&sealed[8..36], &more[8..36]);
    assert!(!String::from_utf8_lossy(&sealed).contains("旅程演示标题"));
    assert!(
        local
            .inspect_backup(spool(&more)?, b"incorrect phrase 471")
            .is_err()
    );
    let mut broken = sealed.clone();
    broken[56] ^= 0x80;
    assert!(local.inspect_backup(spool(&broken)?, SECRET).is_err());
    let mut shorter = sealed;
    shorter.pop();
    assert!(local.inspect_backup(spool(&shorter)?, SECRET).is_err());
    assert_eq!(local.revision()?, 0);
    assert!(local.overview()?.spaces.is_empty());
    Ok(())
}

#[test]
fn a_confirmed_plan_rechecks_the_destination_and_cannot_leak_partial_rows() -> Result<()> {
    let a = tempfile::tempdir()?;
    let b = tempfile::tempdir()?;
    let original = Store::open(a.path())?;
    let local = Store::open(b.path())?;
    let project = original.create_space(SpaceKind::Project, "旧设备项目")?;
    let file = agent_domain::prepare_bytes("计划.md", b"# text".to_vec(), true, &[])?;
    original.upload(&project.id, &[file])?;
    let sealed = raw(original.export_backup(SECRET)?)?;
    let first = local.inspect_backup(spool(&sealed)?, SECRET)?;
    // Corrupt only the last bytes in this test. A failure AFTER the first
    // insert must leave no projects, versions or visible revision change.
    let n = first.data.file.metadata()?.len();
    first.data.file.set_len(n - 17)?;
    assert!(local.restore_backup(first).is_err());
    assert!(local.overview()?.spaces.is_empty());
    assert_eq!(local.revision()?, 0);
    let next = local.inspect_backup(spool(&sealed)?, SECRET)?;
    let id = local.create_space(SpaceKind::Chat, "正在写的内容")?.id;
    let rev = local.revision()?;
    assert!(local.restore_backup(next).is_err());
    let after = local.overview()?;
    assert_eq!(after.spaces.len(), 1);
    assert_eq!(after.spaces[0].id, id);
    assert!(local.files(None)?.is_empty());
    assert_eq!(rev, local.revision()?);
    Ok(())
}

#[test]
fn injected_paths_and_invalid_version_chains_are_not_imported_even_if_sealed() -> Result<()> {
    let a = tempfile::tempdir()?;
    let original = Store::open(a.path())?;
    let space = original.create_space(SpaceKind::Project, "测试")?;
    let file = agent_domain::prepare_bytes("报告.txt", b"example".to_vec(), true, &[])?;
    original.upload(&space.id, &[file])?;
    let b = tempfile::tempdir()?;
    let destination = Store::open(b.path())?;
    for sql in [
        "UPDATE documents SET name='../报告.txt'",
        "UPDATE documents SET name='报告.txt',version=2",
    ] {
        original.lock()?.execute(sql, [])?;
        let envelope = original.export_backup(SECRET)?;
        assert!(destination.inspect_backup(envelope, SECRET).is_err());
        assert!(destination.overview()?.spaces.is_empty());
    }
    original
        .lock()?
        .execute("UPDATE revisions SET content=x'00'", [])?;
    assert!(original.export_backup(SECRET).is_err());
    Ok(())
}

#[test]
fn export_omits_private_settings_from_plain_records() -> Result<()> {
    let a = tempfile::tempdir()?;
    let store = Store::open(a.path())?;
    let p = store.create_space(SpaceKind::Project, "公开资料")?;
    let private = "never-transfer-permission";
    crate::set_pref(&*store.lock()?, "device", &private)?;
    store.save_draft(
        Some(&p.id),
        &agent_protocol::Draft {
            request: agent_protocol::new_id(),
            text: private.into(),
            ..Default::default()
        },
        None,
    )?;
    let mut snapshot = Vec::new();
    collect::snapshot(&*store.lock()?, &mut snapshot)?;
    let text = String::from_utf8_lossy(&snapshot);
    assert!(text.contains(&p.title));
    assert!(!text.contains(private));
    Ok(())
}
