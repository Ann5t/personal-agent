use super::*;

fn put(s: &Store, name: &str, data: &str, shared: bool) -> Result<i64> {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(data.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let (id, _) = s.resume(name, shared, &hash)?;
    for chunk in data.as_bytes().chunks(65536) {
        s.append(id, chunk)?;
    }
    let duplicate = s.finish_upload(id, data.len() as i64)?;
    if duplicate.is_some() {
        return Ok(0);
    }
    crate::ingest::build(&s.db, id)?;
    Ok(id)
}
fn stamp(s: &Store, id: i64) -> i64 {
    catalog(&s.db, s.project).unwrap()[&id]["stamp"]
        .as_i64()
        .unwrap()
}

#[test]
fn a_new_file_selection_invalidates_old_inputs_even_if_the_first_read_was_late() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    s.project_select(-1, "光路")?;
    let a = put(&s, "公差.txt", "旧条件", true)?;
    let b = put(&s, "公差.txt", "新条件", true)?;
    s.choose_version(a, stamp(&s, a))?;
    let t = s.begin("measure", "用当前那版")?;
    s.choose_version(b, stamp(&s, b))?;
    assert!(crate::changes::check(&s.db, t, false)?);
    assert!(crate::changes::check_input(&s.db, t, a).is_err());
    crate::changes::check_input(&s.db, t, b)?;
    let more = crate::changes::call(
        &s.db,
        s.active,
        t,
        &json!({"action":"read","cursor":0,"target":0}),
    )?;
    assert_eq!(more["items"][0]["asset"], b);
    s.choose_version(a, stamp(&s, a))?;
    assert!(!crate::changes::check(&s.db, t, false)?);
    Ok(())
}

#[test]
fn fresh_export_does_not_overwrite_a_restored_table_or_follow_the_chat() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    s.project_select(-1, "温度观测")?;
    let project = s.project;
    let name = "测量.csv";
    let one = put(&s, name, "日期,温度\n周一,16", true)?;
    let two = put(&s, name, "日期,温度\n周一,21", true)?;
    s.choose_version(two, stamp(&s, two))?;
    s.choose_version(one, stamp(&s, one))?;
    let original = stamp(&s, one);
    let values = "日期,温度\n周一,19";
    // Older calculated exports have parts but no upload digest.
    let private = s.upload(name, false)?;
    s.append(private, values.as_bytes())?;
    s.finish_upload(private, values.len() as i64)?;
    crate::ingest::build(&s.db, private)?;
    assert!(s.save_to_project(private, project).is_err());
    let seq = s.begin("model", "复测")?;
    assert!(s.save_to_project(private, project).is_err());
    s.finish(seq, "已完成", "complete")?;
    let listing = s.library()?;
    let rows = listing["files"].as_array().unwrap();
    assert!(
        rows.iter()
            .any(|f| f["id"] == private && f["ordinal"] == 1 && f["generated_by"].is_null())
    );
    assert!(
        rows.iter()
            .filter(|f| f["shared"] == true)
            .all(|f| f["ordinal"].is_null())
    );
    assert!(s.save_to_project(private, project + 1).is_err());
    assert!(s.save_to_project(two, project).is_err());
    assert_eq!(s.save_to_project(private, project)?, None);
    let marked = |s: &Store| -> Result<bool> {
        Ok(s.library()?["files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["id"] == private && f["in_project"] == true))
    };
    assert!(marked(&s)?);
    let files = catalog(&s.db, project)?;
    let third = *files.iter().find(|(_, v)| v["number"] == 3).unwrap().0;
    crate::ingest::build(&s.db, third)?;
    assert_eq!(s.save_to_project(private, project)?.as_deref(), Some(name));
    assert_eq!(catalog(&s.db, project)?.len(), 3);
    assert_eq!(files[&third]["current"], 1);
    assert_eq!(s.choose_version(third, original)?, None);
    assert_eq!(s.choose_version(third, stamp(&s, third))?, Some(3));
    assert_eq!(s.bytes(private)?, values.as_bytes());
    s.discard(third)?;
    assert!(!marked(&s)?);
    assert_eq!(s.bytes(private)?, values.as_bytes());
    assert_eq!(s.bytes(one)?, "日期,温度\n周一,16".as_bytes());
    Ok(())
}

#[test]
fn unchanged_name_and_length_new_end_is_a_choice_not_an_overwrite() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    s.project_select(-1, "徒步")?;
    let project = s.project;
    let first = "路线说明\n".repeat(5800) + "集合在南门";
    let second = first.replace("南门", "西门");
    let name = "计划.txt";
    let a = put(&s, name, &first, true)?;
    assert!(catalog(&s.db, project)?.is_empty());
    let b = put(&s, name, &second, true)?;
    let original = stamp(&s, b);
    let report = compare(&s.db, project, b, original)?;
    let text = report["text"].as_str().unwrap();
    assert!(text.contains("南门") && text.contains("西门") && text.contains("5801"));
    let files = s.library()?["files"].as_array().unwrap().clone();
    assert!(files.iter().all(|f| f["version"]["current"].is_null()));
    assert_eq!(s.choose_version(a, original)?, Some(1));
    assert_eq!(s.choose_version(b, original)?, None);
    assert!(compare(&s.db, project, b, original).is_err());
    assert_eq!(s.choose_version(b, stamp(&s, b))?, Some(2));
    assert_eq!(s.choose_version(a, stamp(&s, a))?, Some(3));
    assert_eq!(s.choose_version(a, stamp(&s, a))?, Some(3));
    assert_eq!(put(&s, name, &first, true)?, 0);
    drop(s);
    let mut s = Store::open(tmp.path())?;
    s.project_select(project, "")?;
    let m = catalog(&s.db, project)?;
    assert_eq!(m[&a]["current"], m[&a]["number"]);
    let view = compare(&s.db, project, b, stamp(&s, b))?;
    let text = view["text"].as_str().unwrap();
    for n in 1..=3 {
        assert!(text.contains(&format!("版本 {n}  ·")));
    }
    assert_eq!(s.bytes(a)?, first.as_bytes());
    assert_eq!(s.bytes(b)?, second.as_bytes());
    let (_, list) = s.catalog("按当前版")?;
    assert!(list[0]["text"].as_str().unwrap().contains("\"current\":1"));
    Ok(())
}

#[test]
fn stale_list_after_upload_delete_and_unrelated_files_do_not_cross_scope() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    s.project_select(-1, "甲")?;
    let project = s.project;
    let a = put(&s, "说明.txt", "东门", true)?;
    let b = put(&s, "说明.txt", "南门", true)?;
    let old = stamp(&s, b);
    let c = put(&s, "说明.txt", "西门", true)?;
    assert_eq!(s.choose_version(a, old)?, None);
    assert_eq!(s.choose_version(a, stamp(&s, a))?, Some(1));
    let token = stamp(&s, a);
    let private = put(&s, "说明.txt", "本地会话资料", false)?;
    assert_eq!(stamp(&s, c), token);
    assert!(compare(&s.db, s.project, private, token).is_err());
    assert!(
        !compare(&s.db, project, a, token)?
            .to_string()
            .contains("本地会话")
    );
    s.project_select(-1, "乙")?;
    assert!(catalog(&s.db, s.project)?.is_empty());
    assert!(compare(&s.db, s.project, a, token).is_err());
    assert_eq!(s.choose_version(a, token)?, None);
    s.project_select(project, "")?;
    s.discard(a)?;
    assert_eq!(s.choose_version(c, token)?, None);
    assert!(catalog(&s.db, project)?[&b]["current"].is_null());
    assert!(
        !compare(&s.db, project, c, stamp(&s, c))?
            .to_string()
            .contains("东门")
    );
    s.discard(b)?;
    assert!(catalog(&s.db, project)?.is_empty());
    s.discard(c)?;
    assert_eq!(
        s.db.query_row("SELECT count(*) FROM version_groups", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    Ok(())
}
