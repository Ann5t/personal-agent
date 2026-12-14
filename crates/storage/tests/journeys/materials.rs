use super::*;

fn populate(db: &Store, space: &str, count: usize) -> Vec<Document> {
    let mut docs = Vec::new();
    for first in (0..count).step_by(12) {
        let batch = (first..(first + 12).min(count))
            .map(|i| {
                upload(
                    &format!("日常材料{i}.txt"),
                    &format!("楼层 {i} 日常记录，没有额外说明"),
                    true,
                )
            })
            .collect::<Vec<_>>();
        docs.extend(db.upload(space, &prepare(&batch).unwrap()).unwrap());
    }
    docs
}

fn citations(db: &Store, space: &str, query: &str) -> Vec<(String, String)> {
    let mut ask = request(db, Some(space.into()));
    ask.text = query.into();
    let Dispatch::Start(turn) = db.begin(&ask).unwrap() else {
        panic!()
    };
    db.claim(&turn.sent.answer).unwrap();
    db.finish(&turn.sent.answer, "已经查找", &turn.details)
        .unwrap();
    turn.prompt
        .references
        .into_iter()
        .map(|(doc, body)| (doc.id, body))
        .collect()
}

#[test]
fn lookup_reaches_older_material_but_only_the_current_approved_version() -> anyhow::Result<()> {
    let dir = tempdir()?;
    let db = Store::open(dir.path())?;
    model(&db, "primary");
    let project = db.create_space(SpaceKind::Project, "持续积累")?.id;
    let other = db.create_space(SpaceKind::Project, "另外的工作")?.id;
    let name = "最早的一份.txt";
    let needle = prepare(&[upload(name, "橄榄石的编号为 AZURE-238，不在最新一批", true)])?;
    let first = db.upload(&project, &needle)?.remove(0);
    db.upload(&other, &needle)?;
    let mut all = populate(&db, &project, 135);
    assert_eq!(db.search("橄榄石", Some(&project))?.len(), 1);
    for query in [
        "项目资料中橄榄石的编号是什么？",
        "请查项目资料中的 azure-238",
        "只需要项目资料《最早的一份.txt》",
    ] {
        let refs = citations(&db, &project, query);
        assert_eq!(refs.len(), 1, "{query}");
        assert_eq!(refs[0].0, first.id);
        assert!(refs[0].1.contains("AZURE-238"));
    }
    let file = all.remove(1);
    let replacement = prepare(&[upload(&file.name, "橄榄石的编号改成 S117", true)])?.remove(0);
    db.revise(&file.id, 1, &replacement, "补充资料")?;
    db.share_file(&first.id, false)?;
    let refs = citations(&db, &project, "重新核对项目资料中的橄榄石编号");
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0].0, file.id);
    assert!(refs[0].1.contains("S117"));
    db.delete_file(&project, &file.id, 2)?;
    assert!(citations(&db, &project, "橄榄石的编号是什么？").is_empty());
    assert_eq!(
        citations(&db, &other, "项目资料里的橄榄石编号")[0].1,
        "橄榄石的编号为 AZURE-238，不在最新一批"
    );
    drop(db);
    let db = Store::open(dir.path())?;
    db.share_file(&first.id, true)?;
    let refs = citations(&db, &project, "项目资料里橄榄石的编号");
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0].0, first.id);
    Ok(())
}
