use agent_domain::prepare;
use agent_protocol::*;
use agent_storage::{Dispatch, EditSpace, Store};
use std::{
    sync::{Arc, Barrier},
    thread,
};
use tempfile::tempdir;

#[path = "journeys/project_notes.rs"]
mod project_notes;
#[path = "journeys/trash.rs"]
mod trash;

fn model(db: &Store, name: &str) -> Choice {
    let service = db
        .configure(ServiceInput {
            service: Service {
                id: String::new(),
                name: name.into(),
                endpoint: "https://test.invalid/v1".into(),
                api: Api::Chat,
                models: vec![Model {
                    id: "model-id".into(),
                    ..Model::default()
                }],
                has_key: false,
            },
            key: Some(format!("key-{name}")),
        })
        .unwrap();
    Choice {
        service: service.id,
        model: "model-id".into(),
        ..Choice::default()
    }
}
fn request(db: &Store, space: Option<String>) -> Send {
    Send {
        worker: None,
        goal: None,
        notice: None,
        public_query: String::new(),
        request: new_id(),
        space,
        text: "读书会要准备什么？".into(),
        choice: db.overview().unwrap().defaults,
        uploads: vec![],
        quote: String::new(),
        quote_from: None,
        reference: None,
        allow_service: false,
    }
}
fn upload(name: &str, data: &str, shared: bool) -> Upload {
    use base64::{Engine, engine::general_purpose::STANDARD};
    Upload {
        name: name.into(),
        data: STANDARD.encode(data),
        pages: vec![],
        mime: "text/plain".into(),
        shared,
    }
}

#[test]
fn only_an_official_deepseek_search_registration_can_be_extended_in_place() {
    let dir = tempdir().unwrap();
    let db = Store::open(dir.path()).unwrap();
    let make = |url: &str| {
        db.configure(ServiceInput {
            service: Service {
                id: String::new(),
                name: "共享".into(),
                api: Api::DeepseekSearch,
                endpoint: url.into(),
                models: vec![],
                has_key: false,
            },
            key: Some("for-test".into()),
        })
        .unwrap()
    };
    let mut service = make("https://api.deepseek.com");
    let id = service.id.clone();
    let extend = |mut service: Service| {
        service.api = Api::Deepseek;
        service.models.push(Model {
            id: "demo".into(),
            ..Model::default()
        });
        db.configure(ServiceInput { service, key: None })
    };
    assert!(extend(make("https://other.invalid")).is_err());
    service.endpoint = "https://api.deepseek.com.other.invalid".into();
    assert!(extend(service.clone()).is_err());
    service.endpoint = "https://api.deepseek.com".into();
    let upgraded = extend(service).unwrap();
    assert_eq!(upgraded.id, id);
    assert_eq!(db.credential(&upgraded).unwrap().as_str(), "for-test");
}

#[test]
fn start_offline_keep_original_and_use_project_only() {
    let dir = tempdir().unwrap();
    let db = Store::open(dir.path()).unwrap();
    let space = db.create_space(SpaceKind::Project, "读书会").unwrap();
    let other = db.create_space(SpaceKind::Project, "其他项目").unwrap();
    let docs = prepare(&[upload("读书会.txt", "要预习两章。", true)]).unwrap();
    let d = db.upload(&space.id, &docs).unwrap().remove(0);
    assert_eq!(db.upload(&space.id, &docs).unwrap()[0].id, d.id);
    assert!(db.thread(&space.id, None).unwrap().messages.is_empty());
    assert!(db.search("预习", Some(&other.id)).unwrap().is_empty());
    assert_eq!(db.search("预习", None).unwrap().len(), 1);
    let choice = model(&db, "primary");
    let mut action = request(&db, Some(space.id.clone()));
    action.uploads.push(upload("草稿.md", "新添的问题", false));
    let Dispatch::Start(turn) = db.begin(&action).unwrap() else {
        panic!()
    };
    assert_eq!(turn.prompt.references.len(), 2);
    assert!(
        turn.prompt
            .references
            .iter()
            .any(|(r, t)| r.id == d.id && t.contains("两章"))
    );
    let thread = db.thread(&space.id, None).unwrap();
    assert_eq!(thread.space.defaults, choice);
    assert_eq!(thread.files.len(), 2);
    let draft = thread.files.iter().find(|f| !f.shared).unwrap();
    db.share_file(&draft.id, true).unwrap();
    assert_eq!(db.content(&draft.id, None).unwrap().text, "新添的问题");
    let mut isolation = request(&db, Some(other.id.clone()));
    isolation.reference = Some(d.citation());
    assert!(db.begin(&isolation).is_err());
    assert!(db.thread(&other.id, None).unwrap().messages.is_empty());
    assert!(db.claim(&turn.sent.answer).unwrap());
    db.stream(&turn.sent.answer, "半截回复").unwrap();
    drop(db);
    let db = Store::open(dir.path()).unwrap();
    let old = db.thread(&space.id, None).unwrap();
    assert_eq!(old.messages.last().unwrap().phase, Phase::Interrupted);
    assert_eq!(old.messages.last().unwrap().body, "半截回复");
    assert!(!db.claim(&turn.sent.answer).unwrap());
    assert!(matches!(db.begin(&action).unwrap(), Dispatch::Existing(_)));
    let Dispatch::Start(next) = db.begin(&request(&db, Some(other.id))).unwrap() else {
        panic!()
    };
    assert!(next.prompt.references.is_empty());
}

#[test]
fn concurrent_retry_sends_once_and_cancellation_wins() {
    let dir = tempdir().unwrap();
    let db = Store::open(dir.path()).unwrap();
    model(&db, "one");
    let barrier = Arc::new(Barrier::new(8));
    let req = Arc::new(request(&db, None));
    let results = (0..8)
        .map(|_| {
            let (r, b, db) = (req.clone(), barrier.clone(), db.clone());
            thread::spawn(move || {
                b.wait();
                db.begin(&r).unwrap()
            })
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|handle| handle.join().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        results
            .iter()
            .filter(|d| matches!(d, Dispatch::Start(_)))
            .count(),
        1
    );
    let Dispatch::Existing(sent) = db.begin(&req).unwrap() else {
        panic!()
    };
    let id = &sent.answer;
    assert!(db.claim(id).unwrap());
    assert!(!db.claim(id).unwrap());
    assert!(db.stream(id, "已生成").unwrap());
    assert!(db.stop(id).unwrap());
    assert!(!db.stream(id, "晚到").unwrap());
    assert!(!db.finish(id, "覆盖", &Details::default()).unwrap());
    let thread = db.thread(&sent.space, None).unwrap();
    assert_eq!(thread.messages.len(), 2);
    assert_eq!(thread.messages[1].body, "已生成");
    assert_eq!(thread.messages[1].phase, Phase::Stopped);
    let mut changed = request(&db, None);
    changed.request = req.request.clone();
    changed.text = "另一个问题".into();
    assert!(db.begin(&changed).is_err());
    assert_eq!(db.overview().unwrap().spaces.len(), 1);
}

#[test]
fn an_old_revision_never_overwrites_current_work() {
    let dir = tempdir().unwrap();
    let db = Store::open(dir.path()).unwrap();
    let p = db.create_space(SpaceKind::Project, "笔记").unwrap();
    let orig = prepare(&[upload("计划.txt", "初稿", true)]).unwrap();
    let draft = prepare(&[upload("计划.txt", "第二稿", true)]).unwrap();
    let d = db.upload(&p.id, &orig).unwrap().remove(0);
    let v2 = db.revise(&d.id, 1, &draft[0], "个人修改").unwrap();
    assert_eq!(v2.version, 2);
    let v3 = db.restore(&d.id, 2, 1).unwrap();
    assert_eq!(v3.version, 3);
    assert!(db.revise(&d.id, 2, &draft[0], "迟到提交").is_err());
    assert_eq!(db.content(&d.id, None).unwrap().text, "初稿");
    assert_eq!(db.content(&d.id, Some(2)).unwrap().text, "第二稿");
}

#[test]
fn two_services_need_separate_consent_and_keys() {
    let dir = tempdir().unwrap();
    let db = Store::open(dir.path()).unwrap();
    let original = model(&db, "original");
    let p = db.create_space(SpaceKind::Project, "课程").unwrap();
    let other = model(&db, "second");
    let mut msg = request(&db, Some(p.id.clone()));
    msg.choice = other.clone();
    assert!(db.begin(&msg).is_err());
    assert!(db.thread(&p.id, None).unwrap().messages.is_empty());
    msg.allow_service = true;
    let Dispatch::Start(turn) = db.begin(&msg).unwrap() else {
        panic!()
    };
    assert_eq!(*db.credential(&turn.service).unwrap(), "key-second");
    assert_eq!(db.thread(&p.id, None).unwrap().space.defaults, original);
    let view = db.overview().unwrap();
    assert!(!serde_json::to_string(&view).unwrap().contains("key-"));
    let mut evil = turn.service;
    evil.endpoint = "https://other.invalid/".into();
    assert!(db.credential(&evil).is_err());
    assert!(
        db.configure(ServiceInput {
            service: evil,
            key: None
        })
        .is_err()
    );
    drop(db);
    let data = std::fs::read(dir.path().join("assistant.sqlite3")).unwrap();
    assert!(!data.windows(10).any(|w| w == b"key-second"));
}

#[test]
fn move_and_archive_do_not_drop_messages_or_change_permissions() {
    let dir = tempdir().unwrap();
    let db = Store::open(dir.path()).unwrap();
    model(&db, "main");
    let p = db.create_space(SpaceKind::Project, "周会").unwrap();
    let Dispatch::Start(sent) = db.begin(&request(&db, None)).unwrap() else {
        panic!()
    };
    let id = &sent.sent.space;
    let moved = db
        .edit_space(
            id,
            1,
            EditSpace::Move {
                parent: Some(p.id.clone()),
            },
        )
        .unwrap();
    assert!(
        db.edit_space(id, 1, EditSpace::Archive { archived: true })
            .is_err()
    );
    assert!(!db.search("读书", Some(&p.id)).unwrap().is_empty());
    let again = db
        .edit_space(id, moved.revision, EditSpace::Move { parent: None })
        .unwrap();
    assert!(db.search("读书", Some(&p.id)).unwrap().is_empty());
    let archived = db
        .edit_space(id, again.revision, EditSpace::Archive { archived: true })
        .unwrap();
    assert!(archived.archived);
    assert!(db.begin(&request(&db, Some(id.clone()))).is_err());
    assert_eq!(db.thread(id, None).unwrap().messages.len(), 2);
    assert!(db.claim(&sent.sent.answer).unwrap());
}
#[test]
fn retry_is_scoped_to_a_failed_search_and_does_not_rewrite_the_answer() {
    let home = tempdir().unwrap();
    let store = Store::open(home.path()).unwrap();
    model(&store, "对话");
    let source = store
        .configure(ServiceInput {
            service: Service {
                id: String::new(),
                name: "搜索甲".into(),
                endpoint: "https://a.invalid".into(),
                api: Api::Searxng,
                models: vec![],
                has_key: false,
            },
            key: None,
        })
        .unwrap();
    let mut send = request(&store, None);
    send.choice.web = WebMode::Multiple;
    send.choice.sources = vec![source.id.clone()];
    assert!(store.begin(&send).is_err());
    send.public_query = "图书馆 暑期".into();
    let Dispatch::Start(mut turn) = store.begin(&send).unwrap() else {
        panic!()
    };
    let id = &turn.sent.answer;
    assert_eq!(turn.searches, std::slice::from_ref(&source));
    assert!(store.claim(id).unwrap());
    agent_domain::web::record(&mut turn.details, &source, false, Err("timeout".into()));
    store.attach_search(id, &turn.details).unwrap();
    assert!(store.start_retry(id, &source.id, 0).is_err());
    store.finish(id, "已存回答", &turn.details).unwrap();
    let (srv, query, claim) = store.start_retry(id, &source.id, 0).unwrap();
    assert_eq!(query, send.public_query);
    assert!(store.start_retry(id, &source.id, 0).is_err());
    assert!(store.start_retry(id, &source.id, claim).is_err());
    store.mark(id, true).unwrap();
    store
        .complete_retry(
            id,
            &srv,
            claim,
            Ok(vec![
                agent_domain::web::citation("https://example.org", "公告", "初八").unwrap(),
            ]),
        )
        .unwrap();
    assert!(
        store
            .complete_retry(id, &srv, claim, Err("late".into()))
            .is_err()
    );
    drop(store);
    let store = Store::open(home.path()).unwrap();
    let answer = store
        .thread(&turn.sent.space, None)
        .unwrap()
        .messages
        .pop()
        .unwrap();
    assert_eq!(answer.body, "已存回答");
    assert!(answer.details.known);
    assert_eq!(answer.details.citations[0].title, "公告");
    assert!(
        store
            .start_retry(id, &source.id, answer.details.checks[0].attempt)
            .is_err()
    );
}
