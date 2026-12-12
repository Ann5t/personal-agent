use super::*;

fn complete(db: &Store, project: &str, question: &str, answer: &str) -> String {
    let mut action = request(db, Some(project.into()));
    action.text = question.into();
    let Dispatch::Start(turn) = db.begin(&action).unwrap() else {
        panic!()
    };
    let id = turn.sent.answer.clone();
    assert!(db.claim(&id).unwrap());
    assert!(db.finish(&id, answer, &turn.details).unwrap());
    id
}

#[test]
fn quotes_carry_only_the_approved_excerpt_and_survive_moving_the_chat_back() {
    let dir = tempdir().unwrap();
    let db = Store::open(dir.path()).unwrap();
    model(&db, "one");
    let project = db.create_space(SpaceKind::Project, "出发").unwrap();
    let child = db.create_space(SpaceKind::Chat, "候车路线").unwrap();
    let content = "路线🌲".repeat(800);
    let source = complete(&db, &child.id, "其他问题完全无关", &content);
    let mut linked = request(&db, Some(project.id.clone()));
    linked.quote = content.chars().take(2000).collect();
    linked.quote_from = Some(QuoteOrigin {
        space: child.id.clone(),
        message: source.clone(),
    });
    assert!(db.begin(&linked).is_err());
    let child = db.thread(&child.id, None).unwrap().space;
    let moved = db
        .edit_space(
            &child.id,
            child.revision,
            EditSpace::Move {
                parent: Some(project.id.clone()),
            },
        )
        .unwrap();
    let quote = linked.quote.clone();
    linked.quote = "另一段文字".into();
    assert!(db.begin(&linked).is_err());
    linked.quote = quote.clone();
    let draft = Draft {
        quote: quote.clone(),
        quote_from: linked.quote_from.clone(),
        request: new_id(),
        text: "明天再发送".into(),
        ..Default::default()
    };
    db.save_draft(Some(&project.id), &draft, None).unwrap();
    let Dispatch::Start(turn) = db.begin(&linked).unwrap() else {
        panic!()
    };
    assert!(turn.prompt.question.contains(&quote));
    assert!(!turn.prompt.question.contains(&content));
    assert!(turn.prompt.history.is_empty() && turn.prompt.references.is_empty());
    let shown = db.thread(&project.id, None).unwrap();
    assert_eq!(
        shown.messages[0]
            .details
            .quote_from
            .as_ref()
            .unwrap()
            .message,
        source
    );
    assert!(
        db.write_note(&project.id, &source, "笔记", "试写", None)
            .is_err()
    );
    db.edit_space(&moved.id, moved.revision, EditSpace::Move { parent: None })
        .unwrap();
    // A request that reached the server before disconnect is idempotent.
    assert!(matches!(db.begin(&linked).unwrap(), Dispatch::Existing(_)));
    linked.request = new_id();
    assert!(db.begin(&linked).is_err());
    drop(db);
    let db = Store::open(dir.path()).unwrap();
    let existing = db.draft(Some(&project.id)).unwrap();
    assert_eq!(existing.quote, quote);
    assert_eq!(existing.quote_from.unwrap().message, source);
    let Dispatch::Start(next) = db.begin(&request(&db, Some(project.id))).unwrap() else {
        panic!()
    };
    assert!(next.prompt.history.iter().any(|(_, s)| s.contains(&quote)));
    assert!(
        next.prompt
            .history
            .iter()
            .all(|(_, s)| !s.contains("完全无关"))
    );
}

#[test]
fn notes_keep_origin_use_latest_revision_beyond_recent_history_and_respect_scope() {
    let dir = tempdir().unwrap();
    let db = Store::open(dir.path()).unwrap();
    model(&db, "one");
    let project = db.create_space(SpaceKind::Project, "周末").unwrap();
    let other = db.create_space(SpaceKind::Project, "课程").unwrap();
    let answer = complete(&db, &project.id, "上车点", "原回答是八点三十分");
    let title = "接驳安排";
    let text = "北门七点半上车";
    let existing = db
        .upload(
            &project.id,
            &prepare(&[upload("接驳安排.md", text, true)]).unwrap(),
        )
        .unwrap()
        .remove(0);
    for bad in ["", "..", "../路径", "a:b", "a\u{202e}b"] {
        assert!(
            db.write_note(&project.id, &answer, bad, text, None)
                .is_err()
        );
    }
    assert!(
        db.write_note(&other.id, &answer, title, text, None)
            .is_err()
    );
    let first = db
        .write_note(&project.id, &answer, title, text, None)
        .unwrap();
    assert_eq!(first.note_from.as_deref(), Some(answer.as_str()));
    assert_ne!(first.id, existing.id);
    assert_eq!(first.name, "接驳安排 (2).md");
    assert_eq!(
        db.write_note(&project.id, &answer, title, text, None)
            .unwrap()
            .id,
        first.id
    );
    assert!(
        db.write_note(&project.id, &answer, title, "临时", None)
            .is_err()
    );
    let user = db.thread(&project.id, None).unwrap().messages[0].id.clone();
    assert!(
        db.write_note(&project.id, &user, title, text, None)
            .is_err()
    );
    let now = "西门六点半出发";
    let updated = db
        .write_note(&project.id, &answer, title, now, Some(1))
        .unwrap();
    assert_eq!(
        db.write_note(&project.id, &answer, title, now, Some(1))
            .unwrap()
            .version,
        2
    );
    assert!(
        db.write_note(&project.id, &answer, title, "迟到的编辑", Some(1))
            .is_err()
    );
    assert!(db.share_file(&first.id, false).is_err());
    for i in 0..15 {
        complete(&db, &project.id, &format!("第 {i} 条"), "今天有风");
    }
    for i in 0..10 {
        let files: Vec<_> = (0..11)
            .map(|j| upload(&format!("条目{i}-{j}.txt"), "票价", true))
            .collect();
        db.upload(&project.id, &prepare(&files).unwrap()).unwrap();
    }
    let mut turn = request(&db, Some(project.id.clone()));
    turn.text = "按上次定的，几点见？".into();
    let Dispatch::Start(next) = db.begin(&turn).unwrap() else {
        panic!()
    };
    assert!(
        next.prompt
            .history
            .iter()
            .all(|(_, v)| !v.contains("原回答"))
    );
    let (citation, excerpt) = &next.prompt.references[0];
    assert_eq!((&citation.id, citation.version), (&first.id, 2));
    assert!(excerpt.contains(now) && !excerpt.contains(text));
    turn.space = Some(other.id);
    turn.request = new_id();
    let Dispatch::Start(isolated) = db.begin(&turn).unwrap() else {
        panic!()
    };
    assert!(isolated.prompt.references.is_empty());
    let recovered = db.restore(&updated.id, updated.version, 1).unwrap();
    assert_eq!(recovered.note_from.as_deref(), Some(answer.as_str()));
    assert_eq!(recovered.version, 3);
    assert_eq!(db.content(&recovered.id, None).unwrap().text, text);
    let project = db.thread(&project.id, None).unwrap().space;
    db.edit_space(
        &project.id,
        project.revision,
        EditSpace::Archive { archived: true },
    )
    .unwrap();
    assert!(
        db.write_note(&project.id, &answer, title, "新内容", Some(3))
            .is_err()
    );
    assert!(db.restore(&updated.id, 3, 2).is_err());
}
#[test]
fn two_sessions_editing_one_note_create_one_revision() {
    let dir = tempdir().unwrap();
    let db = Store::open(dir.path()).unwrap();
    model(&db, "one");
    let project = db.create_space(SpaceKind::Project, "周末").unwrap();
    let answer = complete(&db, &project.id, "用什么", "最初的建议");
    let first = db
        .write_note(&project.id, &answer, "选择", "未定", None)
        .unwrap();
    let barrier = Arc::new(Barrier::new(2));
    let workers: Vec<_> = ["红色", "绿色"]
        .into_iter()
        .map(|text| {
            let (db, project, message, gate) = (
                db.clone(),
                project.id.clone(),
                answer.clone(),
                barrier.clone(),
            );
            thread::spawn(move || {
                gate.wait();
                db.write_note(&project, &message, "选择", text, Some(1))
            })
        })
        .collect();
    let results: Vec<_> = workers.into_iter().map(|job| job.join().unwrap()).collect();
    assert_eq!(results.iter().filter(|x| x.is_ok()).count(), 1);
    assert_eq!(db.versions(&first.id).unwrap().len(), 2);
}
