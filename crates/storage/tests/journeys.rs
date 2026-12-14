use agent_domain::prepare;
use agent_protocol::*;
use agent_storage::{Dispatch, EditSpace, Store};
use std::{
    sync::{Arc, Barrier},
    thread,
};
use tempfile::tempdir;

#[path = "journeys/materials.rs"]
mod materials;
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
        solo: false,
        skill_ref: None,
        no_search: false,
        read_links: false,
        more_sources: vec![],
        offset_minutes: None,
        worker: None,
        worker_access: None,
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
        references: vec![],
        redirect: None,
        revises: None,
        allow_service: false,
        remember_service: None,
        message_only: false,
        parse_originals: None,
    }
}
fn upload(name: &str, data: &str, shared: bool) -> Upload {
    use base64::{Engine, engine::general_purpose::STANDARD};
    Upload {
        staged: None,
        name: name.into(),
        data: STANDARD.encode(data),
        pages: vec![],
        mime: "text/plain".into(),
        shared,
    }
}

#[test]
fn ordinals_count_original_files_even_after_duplicate_names_deletion_and_restart()
-> anyhow::Result<()> {
    let dir = tempdir()?;
    let db = Store::open(dir.path())?;
    model(&db, "本机");
    let project = db.create_space(SpaceKind::Project, "记录")?.id;
    let ask = |db: &Store, question: &str, files: Vec<Upload>| -> anyhow::Result<Prompt> {
        let mut input = request(db, Some(project.clone()));
        input.text = question.into();
        input.uploads = files;
        let Dispatch::Start(turn) = db.begin(&input)? else {
            unreachable!()
        };
        assert!(db.claim(&turn.sent.answer)?);
        assert!(db.finish(&turn.sent.answer, "已收到", &turn.details)?);
        Ok(turn.prompt)
    };
    let mut ids = vec![];
    for body in ["FIRST", "SECOND", "THIRD"] {
        let prompt = ask(&db, "记录一下", vec![upload("数据.txt", body, true)])?;
        ids.push(prompt.references[0].0.id.clone());
    }
    assert_ne!(ids[0], ids[1]);
    drop(db);
    let db = Store::open(dir.path())?;
    let pick = ask(&db, "第二份文件里说什么？", vec![])?;
    assert_eq!(pick.references.len(), 1);
    assert_eq!(pick.references[0].0.id, ids[1]);
    let pick = ask(&db, "比较第一份和第三份文件", vec![])?;
    assert_eq!(pick.references.len(), 2);
    assert_eq!(pick.references[0].0.id, ids[0]);
    assert_eq!(pick.references[1].0.id, ids[2]);
    db.delete_file(&project, &ids[0], 1)?;
    let at = db.trash(Some(&project))?.remove(0).removed;
    db.purge_file(&project, &ids[0], at)?;
    let lost = ask(&db, "第一份还有吗？", vec![])?;
    assert!(lost.references.is_empty());
    assert!(lost.focused_only);
    assert!(lost.instructions.contains("缺失"));
    let pick = ask(&db, "second file", vec![])?;
    assert_eq!(pick.references.len(), 1);
    assert_eq!(pick.references[0].0.id, ids[1]);
    let pair = ask(
        &db,
        "两份新的",
        vec![
            upload("表 A.txt", "A", false),
            upload("表 B.txt", "B", false),
        ],
    )?;
    let pick = ask(&db, "第 2 个附件", vec![])?;
    assert_eq!(pick.references.len(), 1);
    assert_eq!(pick.references[0].0.id, pair.references[1].0.id);
    Ok(())
}

#[test]
fn implicit_followups_keep_the_right_file_without_dragging_it_into_new_work() -> anyhow::Result<()>
{
    let dir = tempdir()?;
    let db = Store::open(dir.path())?;
    model(&db, "本机");
    let project = db.create_space(SpaceKind::Project, "测量")?.id;
    let ask = |text: &str, files: Vec<Upload>| -> anyhow::Result<Vec<String>> {
        let mut input = request(&db, Some(project.clone()));
        input.text = text.into();
        input.uploads = files;
        let Dispatch::Start(turn) = db.begin(&input)? else {
            unreachable!()
        };
        assert!(db.claim(&turn.sent.answer)?);
        assert!(db.finish(&turn.sent.answer, "已核对", &turn.details)?);
        Ok(turn
            .prompt
            .references
            .iter()
            .map(|(d, _)| d.title.clone())
            .collect())
    };
    let name = "现场.png";
    let mut photo = upload(name, "", false);
    photo.mime = "image/png".into();
    photo.data = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/w8AAgMBAWH9PzsAAAAASUVORK5CYII=".into();
    assert_eq!(ask("看这个", vec![photo])?, [name]);
    for q in [
        "右下角写的是什么字？",
        "what color is on the left?",
        "那中间呢？",
    ] {
        assert_eq!(ask(q, vec![])?, [name], "{q}");
    }
    assert!(ask("基础运算", vec![])?.is_empty());
    for q in [
        "为什么海水是咸的？",
        "我发现一个问题",
        "拒绝文件",
        "不看附件，帮我解释颜色的本质",
        "ignore the previous photo and explain color",
        "算一道乘法题",
        "git 和 svn 有什么区别",
        "写一个抓取网页标题的脚本",
        "生成一张图片",
        "别用刚才那张照片，计算 3 + 2",
        "why is the sky blue?",
    ] {
        assert_eq!(ask("再看前面那张照片", vec![])?, [name]);
        assert!(ask(q, vec![])?.is_empty(), "{q}");
    }
    assert_eq!(
        ask(
            "看下面的说明",
            vec![upload(
                "说明.txt",
                "影棚周五开门，联系电话另行通知。",
                false
            )]
        )?,
        ["说明.txt"]
    );
    assert_eq!(ask("影棚哪天开门？", vec![])?, ["说明.txt"]);
    assert!(ask("算一下 10/4", vec![])?.is_empty());
    assert_eq!(
        ask(
            "读一份新的记录",
            vec![upload("日志.csv", "时刻,数值\n2020,12\n2021,36", false)]
        )?,
        ["日志.csv"]
    );
    assert_eq!(ask("第二行的数值呢", vec![])?, ["日志.csv"]);
    assert_eq!(ask("最高的是多少？", vec![])?, ["日志.csv"]);
    assert_eq!(ask("what is the largest value?", vec![])?, ["日志.csv"]);
    assert!(ask("帮我写个表格模板", vec![])?.is_empty());
    assert_eq!(ask("上一张照片是什么", vec![])?, [name]);
    assert_eq!(
        ask("看附件", vec![upload("笔记.txt", "独立内容", false)])?,
        ["笔记.txt"]
    );
    assert!(ask("二加三等于多少？", vec![])?.is_empty());
    Ok(())
}

#[test]
fn asking_for_a_quote_follows_the_last_evidence_not_an_older_upload() -> anyhow::Result<()> {
    let dir = tempdir()?;
    let db = Store::open(dir.path())?;
    model(&db, "本机");
    let project = db.create_space(SpaceKind::Project, "讲座")?.id;
    let ask = |text: &str, uploads: Vec<Upload>| -> anyhow::Result<Prompt> {
        let mut input = request(&db, Some(project.clone()));
        input.text = text.into();
        input.uploads = uploads;
        let Dispatch::Start(turn) = db.begin(&input)? else {
            unreachable!()
        };
        assert!(db.claim(&turn.sent.answer)?);
        assert!(db.finish(&turn.sent.answer, "已核对", &turn.details)?);
        Ok(turn.prompt)
    };
    let other = ask(
        "先看我的备忘",
        vec![upload("备忘.txt", "自行车还在车棚。", false)],
    )?;
    let info = db
        .upload(
            &project,
            &prepare(&[upload("报告厅通知.txt", "周四的讲座改在明楼 306。", true)])?,
        )?
        .remove(0);
    let result = ask("参考项目资料，周四的讲座在哪？", vec![])?;
    assert_eq!(result.references[0].0.id, info.id);
    for q in ["请给我原话", "quote the exact wording", "原文怎么说的？"] {
        let reply = ask(q, vec![])?;
        assert_eq!(reply.references.len(), 1, "{q}");
        assert_eq!(reply.references[0].0.id, info.id, "{q}");
        assert!(!reply.references[0].1.contains("自行车"));
    }
    let back = ask("请给我之前发的备忘.txt 原话", vec![])?;
    assert_eq!(back.references.len(), 1);
    assert_eq!(back.references[0].0.id, other.references[0].0.id);
    Ok(())
}

#[test]
fn abbreviated_followups_reopen_only_recent_and_still_shared_evidence() {
    let dir = tempdir().unwrap();
    let db = Store::open(dir.path()).unwrap();
    model(&db, "本地模型");
    let project = db.create_space(SpaceKind::Project, "志愿活动").unwrap();
    let original = db
        .upload(
            &project.id,
            &prepare(&[upload(
                "集合通知.txt",
                "志愿服务集合在松林楼 407 室，上午 9 点 15 分。",
                true,
            )])
            .unwrap(),
        )
        .unwrap()
        .remove(0);
    let chat = db.create_space(SpaceKind::Chat, "时间").unwrap();
    db.edit_space(
        &chat.id,
        chat.revision,
        EditSpace::Move {
            parent: Some(project.id.clone()),
        },
    )
    .unwrap();
    for id in [chat.id, project.id] {
        let ask = |q: &str| {
            let mut input = request(&db, Some(id.clone()));
            input.text = q.to_owned();
            let Dispatch::Start(turn) = db.begin(&input).unwrap() else {
                panic!()
            };
            assert!(db.claim(&turn.sent.answer).unwrap());
            assert!(
                db.finish(&turn.sent.answer, "407 室", &turn.details)
                    .unwrap()
            );
            turn.prompt.references
        };
        for q in [
            "志愿服务集合地点在哪？",
            "那要几点到？请简短回答。",
            "what time should I arrive?",
        ] {
            let docs = ask(q);
            assert_eq!(docs.len(), 1, "{q}");
            assert_eq!(docs[0].0.id, original.id);
            assert!(docs[0].1.contains("9 点 15 分"));
            assert!(!docs[0].0.show_passage);
        }
        let cited = ask("请引用集合时间的完整原文");
        assert_eq!(cited.len(), 1);
        assert_eq!(
            cited[0].0.excerpt,
            "志愿服务集合在松林楼 407 室，上午 9 点 15 分。"
        );
        assert!(cited[0].0.show_passage);
        if id != original.space {
            db.share_file(&original.id, false).unwrap();
            assert!(ask("那要几点到？").is_empty());
            db.share_file(&original.id, true).unwrap();
        }
        assert!(ask("换个话题，为什么海水是咸的？").is_empty());
        assert!(ask("那淡水呢？").is_empty());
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
    isolation.references = vec![d.citation()];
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

#[test]
fn removing_a_project_does_not_follow_moved_conversations_or_leave_index_entries() {
    let home = tempdir().unwrap();
    let db = Store::open(home.path()).unwrap();
    model(&db, "alpha");
    let p = db.create_space(SpaceKind::Project, "测试文件室").unwrap();
    let c = db.create_space(SpaceKind::Chat, "独立访谈").unwrap();
    let c = db
        .edit_space(
            &c.id,
            c.revision,
            EditSpace::Move {
                parent: Some(p.id.clone()),
            },
        )
        .unwrap();
    let p = db
        .edit_space(
            &p.id,
            p.revision,
            EditSpace::Instructions {
                instructions: "请仔细核对单位".into(),
            },
        )
        .unwrap();
    let mut send = request(&db, Some(p.id.clone()));
    send.uploads = vec![upload("独立记录.txt", "不能留在检索中 K3915", true)];
    let Dispatch::Start(t) = db.begin(&send).unwrap() else {
        panic!()
    };
    let reply = t.sent.answer;
    assert!(db.edit_space(&p.id, p.revision, EditSpace::Remove).is_err());
    assert!(db.claim(&reply).unwrap());
    assert!(t.prompt.instructions.contains("请仔细核对单位"));
    assert!(db.finish(&reply, "完成内容K3915", &t.details).unwrap());
    let doc = db.files(Some(&p.id)).unwrap().pop().unwrap();
    let removed = db.edit_space(&p.id, p.revision, EditSpace::Remove).unwrap();
    assert!(db.thread(&p.id, None).is_err());
    assert!(db.files(None).unwrap().is_empty());
    assert!(db.document_header(&doc.id, 1).is_err());
    assert!(db.search("K3915", None).unwrap().is_empty());
    let archive = db.export_backup(b"local-test-password").unwrap();
    let restored = tempdir().unwrap();
    let peer = Store::open(restored.path()).unwrap();
    let plan = peer
        .inspect_backup(archive, b"local-test-password")
        .unwrap();
    peer.restore_backup(plan).unwrap();
    let before = peer.overview().unwrap();
    assert_eq!(before.spaces.len(), 1);
    let deleted = &before.removed_spaces[0];
    assert_eq!(deleted.instructions, p.instructions);
    peer.edit_space(&p.id, deleted.revision, EditSpace::Restore)
        .unwrap();
    assert!(!peer.search("K3915", None).unwrap().is_empty());
    assert_eq!(peer.files(None).unwrap().len(), 1);
    let operation = |n| EditSpace::Purge { removed: n };
    let stamp = removed.removed.unwrap();
    assert!(
        db.edit_space(&p.id, removed.revision, operation(stamp - 1))
            .is_err()
    );
    db.edit_space(&p.id, removed.revision, operation(stamp))
        .unwrap();
    let updated = db.thread(&c.id, None).unwrap().space;
    assert_eq!(updated.parent, None);
    assert!(updated.revision > c.revision);
    assert!(db.overview().unwrap().removed_spaces.is_empty());
    assert!(db.document_header(&doc.id, 1).is_err());
    assert!(db.thread(&p.id, None).is_err());
    assert!(db.search("K3915", None).unwrap().is_empty());
    let empty = request(&db, Some(c.id));
    let Dispatch::Start(another) = db.begin(&empty).unwrap() else {
        panic!()
    };
    assert!(!another.prompt.instructions.contains("请仔细核对单位"));
}

#[test]
fn share_only_an_explicit_message_and_recheck_reusable_permission_on_each_send() {
    let dir = tempdir().unwrap();
    let db = Store::open(dir.path()).unwrap();
    let original = model(&db, "usual");
    let other = model(&db, "special");
    let created = db.create_space(SpaceKind::Project, "课程").unwrap();
    let p = db
        .edit_space(
            &created.id,
            created.revision,
            EditSpace::Instructions {
                instructions: "项目密语".into(),
            },
        )
        .unwrap();
    let mut first = request(&db, Some(p.id.clone()));
    first
        .uploads
        .push(upload("项目资料.txt", "第一条密语", true));
    let _ = db.begin(&first).unwrap();
    let mut msg = request(&db, Some(p.id.clone()));
    msg.allow_service = true;
    msg.choice = other.clone();
    msg.text = "查看之前上传的项目资料".into();
    msg.message_only = true;
    msg.quote = "摘录".into();
    msg.uploads.push(upload("只看.txt", "本条附件", false));
    msg.remember_service = Some(p.revision);
    assert!(db.begin(&msg).is_err());
    msg.remember_service = None;
    let Dispatch::Start(one) = db.begin(&msg).unwrap() else {
        panic!()
    };
    assert!(one.prompt.history.is_empty() && one.prompt.instructions.is_empty());
    assert!(one.prompt.message_only && one.prompt.focused_only);
    assert_eq!(one.prompt.references.len(), 1);
    assert!(one.prompt.references[0].1.contains("本条附件"));
    assert!(one.prompt.question.contains("摘录"));
    let mut ok = request(&db, Some(p.id.clone()));
    ok.choice = other.clone();
    ok.allow_service = true;
    ok.remember_service = Some(p.revision);
    let _ = db.begin(&ok).unwrap();
    let get = || db.thread(&p.id, None).unwrap().space;
    assert_eq!(get().access, vec![other.service.clone()]);
    assert_eq!(get().defaults, original);
    let mut reuse = request(&db, Some(p.id.clone()));
    reuse.choice = other.clone();
    let Dispatch::Start(sent) = db.begin(&reuse).unwrap() else {
        panic!()
    };
    assert!(sent.prompt.instructions.contains("项目密语"));
    reuse.request = new_id();
    reuse.space = Some(db.create_space(SpaceKind::Chat, "另一个").unwrap().id);
    assert!(db.begin(&reuse).is_err());
    reuse.space = Some(p.id.clone());
    db.edit_space(
        &p.id,
        get().revision,
        EditSpace::Revoke {
            service: other.service.clone(),
        },
    )
    .unwrap();
    assert!(db.begin(&reuse).is_err());
    ok.request = new_id();
    assert!(db.begin(&ok).is_err());
    ok.remember_service = Some(get().revision);
    let _ = db.begin(&ok).unwrap();
    db.configure(ServiceInput {
        service: sent.service,
        key: Some("replacement-key".into()),
    })
    .unwrap();
    assert!(get().access.is_empty());
    assert!(db.begin(&reuse).is_err());
}

#[test]
fn moved_chat_inherits_only_shared_files_and_loses_access_when_moved_out() {
    let dir = tempdir().unwrap();
    let db = Store::open(dir.path()).unwrap();
    let main = model(&db, "主模型");
    let p = db.create_space(SpaceKind::Project, "设计").unwrap();
    let docs = prepare(&[upload("颜色.txt", "蓝色编号 28410", true)]).unwrap();
    let original = db.upload(&p.id, &docs).unwrap().remove(0);
    let mut secret = request(&db, Some(p.id.clone()));
    secret.uploads = vec![upload("底价.txt", "confidential", false)];
    let Dispatch::Start(own) = db.begin(&secret).unwrap() else {
        panic!()
    };
    let private = db
        .thread(&p.id, None)
        .unwrap()
        .files
        .into_iter()
        .find(|d| !d.shared)
        .unwrap();
    assert!(db.claim(&own.sent.answer).unwrap());
    assert!(
        db.finish(&own.sent.answer, "仅此对话", &own.details)
            .unwrap()
    );
    let chat = db.create_space(SpaceKind::Chat, "旧议题").unwrap();
    let moved = db
        .edit_space(
            &chat.id,
            chat.revision,
            EditSpace::Move {
                parent: Some(p.id.clone()),
            },
        )
        .unwrap();
    assert!(db.shares_with(&moved.id, &p.id, &main.service).unwrap());
    let visible = db.thread(&chat.id, None).unwrap().files;
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].id, original.id);
    let mut send = request(&db, Some(chat.id.clone()));
    send.text = "参考项目资料里的颜色编号".to_owned();
    let Dispatch::Start(t) = db.begin(&send).unwrap() else {
        panic!()
    };
    assert_eq!(t.prompt.shared_project.as_ref(), Some(&p.id));
    assert_eq!(t.prompt.references.len(), 1);
    assert!(t.prompt.references[0].1.contains("28410"));
    assert!(t.prompt.history.is_empty());
    let other = model(&db, "其他");
    let mut different = request(&db, Some(chat.id.clone()));
    different.choice = other;
    different.allow_service = true;
    different.references = vec![original.citation()];
    assert!(db.begin(&different).is_err());
    different.references.clear();
    let Dispatch::Start(another) = db.begin(&different).unwrap() else {
        panic!()
    };
    assert!(another.prompt.shared_project.is_none());
    assert!(another.prompt.references.is_empty());
    let mut chosen = request(&db, Some(chat.id.clone()));
    chosen.choice = main.clone();
    chosen.message_only = true;
    chosen.references = vec![private.citation()];
    assert!(db.begin(&chosen).is_err());
    chosen.references = vec![original.citation()];
    let Dispatch::Start(explicit) = db.begin(&chosen).unwrap() else {
        panic!()
    };
    assert_eq!(explicit.prompt.references[0].0.id, original.id);
    assert!(explicit.prompt.focused_only);
    let mut copy = [agent_storage::Delivery {
        original: Some(original.citation()),
        reason: "改成绿色".into(),
        prepared: prepare(&[upload("建议.txt", "绿色", false)])
            .unwrap()
            .remove(0),
    }];
    let a = &t.sent.answer;
    assert!(db.claim(a).unwrap());
    assert!(
        db.finish_delivery(a, "建议", &t.details, &[], &mut copy)
            .unwrap()
    );
    let thread = db.thread(&chat.id, None).unwrap();
    let update = &thread
        .messages
        .iter()
        .find(|m| &m.id == a)
        .unwrap()
        .details
        .changes[0];
    db.share_file(&original.id, false).unwrap();
    assert!(
        db.accept_change(a, &update.candidate.id, original.version)
            .is_err()
    );
    db.share_file(&original.id, true).unwrap();
    db.edit_space(&chat.id, moved.revision, EditSpace::Move { parent: None })
        .unwrap();
    assert!(
        db.accept_change(a, &update.candidate.id, original.version)
            .is_err()
    );
    assert!(!db.shares_with(&chat.id, &p.id, &main.service).unwrap());
    chosen.request = new_id();
    assert!(db.begin(&chosen).is_err());
    assert!(
        db.thread(&chat.id, None)
            .unwrap()
            .files
            .iter()
            .all(|f| f.space == chat.id)
    );
    assert_eq!(
        db.files(Some(&p.id))
            .unwrap()
            .into_iter()
            .find(|d| d.id == original.id)
            .unwrap()
            .version,
        1
    );
}
