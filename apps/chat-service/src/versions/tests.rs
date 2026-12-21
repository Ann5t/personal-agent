use super::*;

#[test]
fn after_the_last_copy_disappears_the_numeric_lock_only_excludes_its_own_family() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut s = Store::open(dir.path())?;
    s.project_select(-1, "课堂笔记")?;
    let f = put(&s, "离线记录.txt", "文字一", true)?;
    let other = put(&s, "独立讲义.txt", "可独立查看", true)?;
    let t = s.begin("prep", "查看讲义")?;
    s.finish(t, "", "complete")?;
    let room = s.active;
    assert!(s.pin_material(room, f, 1, true)?);
    s.discard(f)?;
    let new = put(&s, "离线记录.txt", "文字二", true)?;
    let view = Value::Array(s.catalog("还有什么资料")?.1);
    assert!(view.to_string().contains("独立讲义"));
    assert!(!view.to_string().contains("离线记录"));
    s.read_for_turn(room, &json!({"asset":other,"part":1}), None)?;
    assert!(
        s.read_for_turn(room, &json!({"asset":new,"part":1}), None)
            .is_err()
    );
    assert!(s.pin_material(room, new, 1, true)?);
    assert!(s.library()?["missing_pin"].is_null());
    Ok(())
}

#[test]
fn one_read_twice_is_not_a_suggestion_and_dismissal_follows_the_content() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = Store::open(tmp.path())?;
    s.project_select(-1, "成像")?;
    let proj = s.project;
    let f = put(&s, "记录.txt", "光程 2 m", false)?;
    let read = |s: &Store, t| -> Result<()> {
        s.read_for_turn(s.active, &json!({"asset":f,"part":1}), Some(t))?;
        Ok(())
    };
    let first = s.begin("lab", "试算")?;
    read(&s, first)?;
    read(&s, first)?;
    s.finish(first, "第一次", "complete")?;
    assert!(s.library()?["suggestion"].is_null());
    let second = s.begin("lab", "再算")?;
    read(&s, second)?;
    assert!(s.library()?["suggestion"].is_null());
    s.finish(second, "第二次", "complete")?;
    let prompt = s.library()?["suggestion"].clone();
    assert_eq!(prompt["id"], f, "a second completed turn should be enough");
    let key = prompt["token"].as_str().unwrap();
    let room = s.active;
    put(&s, "记录.txt", "另有修订", true)?;
    assert!(s.accept_material(f, key).is_err());
    let prompt = s.library()?["suggestion"].clone();
    let key = prompt["token"].as_str().unwrap();
    let report = compare_offer(&s.db, proj, room, f, key)?;
    assert!(report["text"].as_str().unwrap().contains("另有修订"));
    assert!(report["text"].as_str().unwrap().contains("光程 2 m"));
    s.remind_material(f, key, false)?;
    assert!(s.accept_material(f, key).is_err());
    drop(s);
    let mut s = Store::open(tmp.path())?;
    s.device = "另一台".into();
    s.navigate(room)?;
    assert!(s.library()?["suggestion"].is_null());
    let hidden = s.library()?["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == f)
        .unwrap()["dismissed"]
        .clone();
    s.remind_material(f, hidden.as_str().unwrap(), true)?;
    let last = s.library()?["suggestion"].clone();
    put(&s, "改名.txt", "光程 2 m", true)?;
    assert!(s.library()?["suggestion"].is_null());
    assert!(
        s.accept_material(f, last["token"].as_str().unwrap())
            .is_err()
    );
    assert_eq!(s.save_to_project(f, proj)?.as_deref(), Some("改名.txt"));
    Ok(())
}

#[test]
fn a_pinned_original_survives_a_new_project_choice_but_cannot_be_replaced_by_deletion() -> Result<()>
{
    let dir = tempfile::tempdir()?;
    let mut s = Store::open(dir.path())?;
    s.project_select(-1, "讲义")?;
    let name = "公式.txt";
    let a = put(&s, name, "甲结论", true)?;
    let b = put(&s, name, "乙结论", true)?;
    let t = s.begin("phone", "看材料")?;
    s.finish(t, "", "complete")?;
    let room = s.active;
    let token = stamp(&s, a);
    assert!(s.pin_material(room, a, token, true)?);
    assert!(!s.pin_material(room, b, token, true)?);
    let t = s.begin("phone", "只看锁定版")?;
    s.read_for_turn(room, &json!({"asset":a,"part":1}), Some(t))?;
    assert_eq!(s.choose_version(b, stamp(&s, b))?, Some(1));
    assert!(crate::changes::check(&s.db, t, false)?);
    crate::changes::check_input(&s.db, t, a)?;
    assert!(crate::changes::check_input(&s.db, t, b).is_err());
    assert!(
        s.read_for_turn(room, &json!({"asset":b,"part":1}), Some(t))
            .is_err()
    );
    let results = s.read_for_turn(room, &json!({"asset":0,"query":"结论"}), Some(t))?;
    let found = serde_json::to_string(&results)?;
    assert!(found.contains("甲结论") && !found.contains("乙结论"));
    assert!(
        s.catalog("查")?.1[0]["text"]
            .as_str()
            .unwrap()
            .contains("\"locked\":1")
    );
    s.finish(t, "", "complete")?;
    s.manage("open", 0, "")?;
    let other = s.begin("desktop", "按项目")?;
    assert!(!s.pin_material(room, b, stamp(&s, b), true)?);
    s.read_for_turn(s.active, &json!({"asset":b,"part":1}), Some(other))?;
    s.finish(other, "", "complete")?;
    s.navigate(room)?;
    s.db.execute("DELETE FROM assets WHERE id=?", [a])?;
    assert_eq!(s.library()?["missing_pin"], a);
    assert!(
        s.read_for_turn(room, &json!({"asset":b,"part":1}), None)
            .is_err()
    );
    assert!(s.pin_material(room, a, 0, false)?);
    s.read_for_turn(room, &json!({"asset":b,"part":1}), None)?;
    Ok(())
}

fn put(s: &Store, name: &str, data: &str, shared: bool) -> Result<i64> {
    put_bytes(s, name, data.as_bytes(), shared)
}

fn put_bytes(s: &Store, name: &str, data: &[u8], shared: bool) -> Result<i64> {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let (id, _) = s.resume(name, shared, &hash)?;
    for chunk in data.chunks(65536) {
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

fn start_with_original(s: &mut Store, old: i64, pinned: bool) -> Result<i64> {
    assert_eq!(s.choose_version(old, stamp(s, old))?, Some(1));
    if pinned {
        let first = s.begin("phone", "准备")?;
        s.finish(first, "", "complete")?;
        assert!(s.pin_material(s.active, old, stamp(s, old), true)?);
    }
    s.begin("phone", "核对原始数据")
}

#[test]
fn calculation_continuation_rechecks_the_selected_input_unless_pinned() -> Result<()> {
    for pinned in [true, false] {
        let dir = tempfile::tempdir()?;
        let mut s = Store::open(dir.path())?;
        s.project_select(-1, "计算")?;
        let old = put(&s, "读数.txt", "16", true)?;
        let new = put(&s, "读数.txt", "21", true)?;
        let turn = start_with_original(&mut s, old, pinned)?;
        crate::changes::check_input(&s.db, turn, old)?;
        s.db.execute(
            "INSERT INTO calculations(turn,request,program,file_name,state)
             VALUES(?,'sample','print(16)','','complete')",
            [turn],
        )?;
        let run = s.db.last_insert_rowid();
        s.db.execute("INSERT INTO calculation_inputs VALUES(?,?)", [run, old])?;
        s.db.execute(
            "INSERT INTO calculation_output VALUES(?1,1,'读数'),(?1,2,'16')",
            [run],
        )?;
        let mut pool = crate::execution::Pool::default();
        let mut page = |s: &Store, part: i64| -> Result<Value> {
            let request = json!({"id":part,"params":{"arguments":{"run":run,"part":part,
                "program":"","filename":"","inputs":[]}}});
            let reply = pool.submit(&s.db, s.active, turn, &request)?.unwrap();
            Ok(serde_json::from_str(
                reply["result"]["contentItems"][0]["text"].as_str().unwrap(),
            )?)
        };
        assert_eq!(page(&s, 1)?["next"], 2);
        assert_eq!(s.choose_version(new, stamp(&s, new))?, Some(2));
        let next = page(&s, 2)?;
        assert_eq!(next["ok"], pinned);
        if pinned {
            assert_eq!(next["output"], "16");
        } else {
            assert!(next["output"].is_null());
            assert!(next["error"].as_str().unwrap().contains("change"));
        }
        assert!(!pool.busy());
    }
    Ok(())
}

#[test]
fn late_material_read_checks_only_returned_hits_after_selection() -> Result<()> {
    for pinned in [true, false] {
        let dir = tempfile::tempdir()?;
        let mut s = Store::open(dir.path())?;
        s.project_select(-1, "光路")?;
        let old = put(&s, "公差.txt", "测量旧值", true)?;
        let new = put(&s, "公差.txt", "测量新值", true)?;
        let other = put(&s, "基准.txt", "测量基准", true)?;
        put(&s, "条件.txt", "测量条件", true)?;
        let last = put(&s, "结论.txt", "测量结论", true)?;
        let turn = start_with_original(&mut s, old, pinned)?;
        assert_eq!(s.choose_version(new, stamp(&s, new))?, Some(2));
        assert!(crate::changes::check(&s.db, turn, false)?);
        let read = |args: Value| s.read_for_turn(s.active, &args, Some(turn));
        let used = |id| {
            s.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM change_inputs WHERE turn=? AND kind='asset' AND source=?)",
                [turn, id],
                |r| r.get::<_, bool>(0),
            )
        };
        let found = read(json!({"asset":0,"query":"基准"}))?;
        assert_eq!(found.len(), 1);
        assert!(used(other)? && !used(old)? && !used(new)?);
        let found = serde_json::to_string(&read(json!({"asset":0,"query":"测量"}))?)?;
        assert!(found.contains("测量基准"));
        assert_eq!(found.contains("测量旧值"), pinned);
        assert_eq!(found.contains("测量新值"), !pinned);
        assert_eq!(found.contains("was not read"), !pinned);
        assert_eq!(used(old)?, pinned);
        assert_eq!(used(new)?, !pinned);
        if !pinned {
            assert!(found.contains("part=4"));
            assert!(!used(last)?);
            let more = read(json!({"asset":0,"query":"测量","part":4}))?;
            assert_eq!(more.len(), 1);
            assert!(more[0]["text"].as_str().unwrap().contains("测量结论"));
            assert!(used(last)?);
        }
        assert_eq!(read(json!({"asset":old,"part":1})).is_ok(), pinned);
        assert_eq!(read(json!({"asset":new,"part":1})).is_ok(), !pinned);
        assert!(crate::changes::check(&s.db, turn, false)?);
    }
    Ok(())
}

fn check_late_image(embedded: bool) -> Result<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    for pinned in [true, false] {
        let dir = tempfile::tempdir()?;
        let mut s = Store::open(dir.path())?;
        s.project_select(-1, "图件")?;
        let add = |color| -> Result<i64> {
            let mut png = std::io::Cursor::new(Vec::new());
            image::RgbImage::from_pixel(2, 2, image::Rgb([color, 0, 0]))
                .write_to(&mut png, image::ImageFormat::Png)?;
            if embedded {
                let pixels = STANDARD.encode(png.get_ref());
                let index = STANDARD.encode("[图 1]");
                let html = format!(
                    "<!doctype html><!--pa-mineru-v1--><img src=\"data:image/png;base64,{pixels}\"><!--pa-text:{index}-->"
                );
                put(&s, "记录.html", &html, true)
            } else {
                put_bytes(&s, "记录.png", png.get_ref(), true)
            }
        };
        let old = add(11)?;
        let new = add(22)?;
        let turn = start_with_original(&mut s, old, pinned)?;
        assert_eq!(s.choose_version(new, stamp(&s, new))?, Some(2));
        assert!(crate::changes::check(&s.db, turn, false)?);
        let part = if embedded { -1 } else { 1 };
        let read =
            |id: i64| s.read_for_turn(s.active, &json!({"asset":id,"part":part}), Some(turn));
        let (expected, denied) = if pinned { (old, new) } else { (new, old) };
        assert!(read(denied).is_err());
        assert_eq!(read(expected)?[1]["type"], "inputImage");
        let inputs = s.db.query_row(
            "SELECT group_concat(source) FROM change_inputs WHERE turn=? AND kind='asset'",
            [turn],
            |r| r.get::<_, Option<String>>(0),
        )?;
        assert_eq!(inputs, Some(expected.to_string()));
        assert_eq!(s.choose_version(old, stamp(&s, old))?, Some(3));
        assert_eq!(crate::changes::check(&s.db, turn, false)?, pinned);
    }
    Ok(())
}

#[test]
fn late_image_tile_tracks_only_the_permitted_version() -> Result<()> {
    check_late_image(false)
}

#[test]
fn late_embedded_figure_tracks_only_the_permitted_version() -> Result<()> {
    check_late_image(true)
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

#[test]
fn name_based_pins_migrate_once_and_missing_names_stay_unavailable() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let s = Store::open(dir.path())?;
    s.db.execute_batch(
        "DROP TABLE material_pins;
        CREATE TABLE material_pins(room,project,name TEXT,asset,PRIMARY KEY(room,asset));
        INSERT INTO material_pins VALUES(1,1,'笔记.txt',38),(1,1,NULL,39);",
    )?;
    drop(s);
    for _ in 0..2 {
        let s = Store::open(dir.path())?;
        let pins =
            s.db.prepare("SELECT asset,length(family) FROM material_pins ORDER BY asset")?
                .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
        assert_eq!(pins, vec![(38, 32), (39, 8)]);
    }
    Ok(())
}

#[test]
fn one_input_and_the_catalog_observe_the_same_pins() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut s = Store::open(dir.path())?;
    s.project_select(-1, "试卷")?;
    let current = put(&s, "第一章.txt", "第一版", true)?;
    let later = put(&s, "第一章.txt", "修订版", true)?;
    let second = put(&s, "第二章.txt", "另一讲", true)?;
    let local = put(&s, "第一章.txt", "本次附件", false)?;
    let t = s.begin("tablet", "请只看锁定的原文")?;
    s.finish(t, "", "complete")?;
    let room = s.active;
    let verify = |s: &Store, selected: &[i64]| -> Result<()> {
        let all = excluded(&s.db, room)?;
        for asset in [current, later, second, local] {
            assert_eq!(all.contains(&asset), selected.contains(&asset));
            assert_eq!(excludes_asset(&s.db, room, asset)?, all.contains(&asset));
        }
        Ok(())
    };
    verify(&s, &[])?;
    assert!(s.pin_material(room, current, stamp(&s, current), true)?);
    verify(&s, &[later])?;
    s.discard(current)?;
    verify(&s, &[later])?;
    assert_eq!(missing(&s.db, room)?, Some(current));
    assert!(s.pin_material(room, current, 0, false)?);
    verify(&s, &[])?;
    Ok(())
}
