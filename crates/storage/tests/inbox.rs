use agent_domain::{inbox::DAY, web};
use agent_protocol::{
    inbox::{NoticeAction, Policy},
    *,
};
use agent_storage::{Dispatch, EditSpace, Store};
use tempfile::tempdir;

fn setup(db: &Store) -> (Choice, String) {
    let configure = |api: Api, models: Vec<Model>| {
        db.configure(ServiceInput {
            service: Service {
                id: String::new(),
                name: format!("{api:?}"),
                endpoint: "http://127.0.0.1:9000".into(),
                api,
                models,
                has_key: false,
            },
            key: None,
        })
        .unwrap()
        .id
    };
    configure(
        Api::Chat,
        vec![Model {
            id: "reading".into(),
            ..Model::default()
        }],
    );
    let source = configure(Api::Searxng, vec![]);
    (db.overview().unwrap().defaults, source)
}
fn ask(db: &Store, base: &Choice, space: &str, text: &str, search: Option<&str>) {
    let mut choice = base.clone();
    if let Some(id) = search {
        choice.web = WebMode::Multiple;
        choice.sources = vec![id.into()];
    }
    let request: Send = serde_json::from_value(serde_json::json!({
        "request":new_id(),"choice":choice,"text":text,"space":space,
        "public_query":if search.is_some(){text.strip_prefix("公开：").unwrap_or("图书馆 时间")} else {""}
    }))
    .unwrap();
    let Dispatch::Start(mut turn) = db.begin(&request).unwrap() else {
        panic!()
    };
    let answer = &turn.sent.answer;
    if let Some(service) = turn.searches.first() {
        web::record(
            &mut turn.details,
            service,
            false,
            Ok(vec![citation("open", "图书馆开放")]),
        );
    }
    db.claim(answer).unwrap();
    db.finish(answer, "早上七点", &turn.details).unwrap();
}
fn citation(path: &str, title: &str) -> Citation {
    web::citation(
        &format!("https://library.example.org/{path}"),
        title,
        "七点开门",
    )
    .unwrap()
}
fn policy() -> Policy {
    Policy {
        web: true,
        history: true,
        local: true,
        quiet_start: 0,
        quiet_end: 0,
        daily: 1,
        ..Policy::initial()
    }
}

#[test]
fn follow_a_public_competition_not_a_conversation() {
    let dir = tempdir().unwrap();
    let db = Store::open(dir.path()).unwrap();
    let (choice, source) = setup(&db);
    let project = db.create_space(SpaceKind::Project, "私密项目名").unwrap();
    ask(
        &db,
        &choice,
        &project.id,
        "我想参加星河杯，想了解报名方式。",
        None,
    );
    ask(&db, &choice, &project.id, "远山杯邀请，内部资料", None);
    let mut p = Policy {
        web: true,
        history: true,
        quiet_end: 0,
        quiet_start: 0,
        ..Policy::initial()
    };
    db.set_inbox(&p, 0).unwrap();
    assert_eq!(db.inbox(false, None).unwrap().topics, 0);
    p.discovery_source = source.clone();
    p.discovery_history = true;
    p.web = false;
    assert!(db.set_inbox(&p, 0).is_err());
    p.discovery_source = choice.service.clone();
    assert!(db.set_inbox(&p, 1).is_err());
    p.discovery_source = source;
    db.set_inbox(&p, 1).unwrap();
    let queries = db.inbox(false, None).unwrap().upcoming;
    assert_eq!(queries, ["星河杯 报名 通知"]);
    let now = now_ms() + 1;
    assert!(db.reserve_inbox(now, false).unwrap().is_empty());
    let job = db
        .reserve_inbox(now + 65 * DAY, false)
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(job.terms, "星河杯 报名 通知");
    let rows = vec![
        citation("noise", "星河杯往届回顾"),
        citation("past", "2017年星河杯报名通知"),
        citation("different", "太阳杯报名通知"),
        citation("current", "关于星河杯的最新报名通知"),
    ];
    assert!(db.finish_follow(&job, Ok(rows)).unwrap());
    let items = db.inbox(false, None).unwrap().notices;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].url, "https://library.example.org/current");
    assert!(items[0].from_chat);
    assert_eq!(items[0].sources[0].space, project.id);
    assert!(db.reserve_inbox(now + 181 * DAY, false).unwrap().is_empty());
    db.allow_inbox(&project.id, false).unwrap();
    assert!(db.inbox(false, None).unwrap().notices.is_empty());
}

#[test]
fn exclude_before_delivery_cancel_source_and_stop_specific_terms() {
    let dir = tempdir().unwrap();
    let db = Store::open(dir.path()).unwrap();
    let (choice, source) = setup(&db);
    let here = db.create_space(SpaceKind::Project, "这里").unwrap();
    let other = db.create_space(SpaceKind::Project, "那里").unwrap();
    ask(&db, &choice, &here.id, "之前参加过星辰杯", None);
    std::thread::sleep(std::time::Duration::from_millis(5));
    let p = Policy {
        discovery_source: source.clone(),
        ..Policy::initial()
    };
    db.set_inbox(&p, 0).unwrap();
    assert_eq!(db.inbox(false, None).unwrap().topics, 0);
    ask(&db, &choice, &here.id, "现在打算参加日光杯", None);
    ask(&db, &choice, &other.id, "我想参加深空杯", None);
    assert_eq!(db.inbox(false, None).unwrap().topics, 2);
    db.mute_topic("深空杯 报名 通知").unwrap();
    assert!(db.mute_topic("虚构").is_err());
    let mut jobs = db.reserve_inbox(now_ms() + 1, true).unwrap();
    assert_eq!(jobs.len(), 1);
    let job = jobs.pop().unwrap();
    assert_eq!(job.terms, "日光杯 报名 通知");
    assert!(db.can_follow(&job).unwrap());
    db.allow_inbox(&here.id, false).unwrap();
    assert!(!db.can_follow(&job).unwrap());
    assert!(
        !db.finish_follow(&job, Ok(vec![citation("res", "日光杯报名通知")]))
            .unwrap()
    );
    db.resume_topic("深空杯 报名 通知").unwrap();
    assert_eq!(db.inbox(false, None).unwrap().topics, 1);
    let job = db.reserve_inbox(now_ms() + 1, true).unwrap().pop().unwrap();
    db.remove_service(&source).unwrap();
    assert!(!db.can_follow(&job).unwrap());
    assert!(!db.inbox(false, None).unwrap().policy.discovery());
    assert!(db.inbox(false, None).unwrap().notices.is_empty());
}

#[test]
fn opt_in_budget_duplicate_claims_and_check_on_delivery() {
    let dir = tempdir().unwrap();
    let db = Store::open(dir.path()).unwrap();
    let (choice, source) = setup(&db);
    let space = db.create_space(SpaceKind::Project, "测试项目").unwrap();
    ask(&db, &choice, &space.id, "私有问题", Some(&source));
    let at = now_ms() + 5;
    assert!(db.reserve_inbox(at, true).unwrap().is_empty());
    db.set_inbox(&policy(), 0).unwrap();
    assert!(db.set_inbox(&policy(), 0).is_err());
    assert!(db.reserve_inbox(at, false).unwrap().is_empty());
    let job = db.reserve_inbox(at + DAY, false).unwrap().pop().unwrap();
    assert_eq!(job.terms, "图书馆 时间");
    assert!(db.reserve_inbox(at + DAY, true).unwrap().is_empty());
    assert!(
        db.reserve_inbox(at + DAY + 30 * 60_000, false)
            .unwrap()
            .is_empty()
    );
    let rows = vec![
        citation("open?utm_source=a", "图书馆旧通知"),
        citation("expired", "图书馆活动已截止"),
        citation("b", "图书馆开学安排"),
        citation("c", "其他安排"),
    ];
    assert!(db.finish_follow(&job, Ok(rows.clone())).unwrap());
    assert!(!db.finish_follow(&job, Ok(rows.clone())).unwrap());
    assert_eq!(db.overview().unwrap().inbox.unread, 1);
    assert_eq!(
        db.inbox(false, None).unwrap().notices[0].title,
        "图书馆开学安排"
    );
    let job = db
        .reserve_inbox(at + 2 * DAY, false)
        .unwrap()
        .pop()
        .unwrap();
    assert!(!db.finish_follow(&job, Ok(rows)).unwrap());
    assert_eq!(db.overview().unwrap().inbox.unread, 1);
    let late = db
        .reserve_inbox(at + 3 * DAY, false)
        .unwrap()
        .pop()
        .unwrap();
    db.allow_inbox(&space.id, false).unwrap();
    assert!(!db.can_follow(&late).unwrap());
    assert!(
        !db.finish_follow(&late, Ok(vec![citation("x", "撤回后的新通知")]))
            .unwrap()
    );
    assert!(db.inbox(false, None).unwrap().notices.is_empty());
    assert!(db.reserve_inbox(at + 4 * DAY, true).unwrap().is_empty());
}

#[test]
fn only_a_valid_reply_starts_a_chat_and_it_can_move() {
    let dir = tempdir().unwrap();
    let db = Store::open(dir.path()).unwrap();
    let (choice, source) = setup(&db);
    let project = db.create_space(SpaceKind::Project, "图书馆").unwrap();
    ask(&db, &choice, &project.id, "测试私人信息", Some(&source));
    db.set_inbox(&policy(), 0).unwrap();
    let job = db.reserve_inbox(now_ms(), true).unwrap().pop().unwrap();
    db.finish_follow(&job, Ok(vec![citation("abc", "图书馆新公告")]))
        .unwrap();
    let note = &db.inbox(false, None).unwrap().notices[0];
    db.notice_action(&note.id, NoticeAction::Read).unwrap();
    db.notice_action(&note.id, NoticeAction::Archive).unwrap();
    assert!(db.inbox(false, None).unwrap().notices.is_empty());
    assert_eq!(db.search("图书馆新公告", None).unwrap()[0].kind, "notice");
    assert!(
        db.search("图书馆新公告", Some(&project.id))
            .unwrap()
            .is_empty()
    );
    db.notice_action(&note.id, NoticeAction::Restore).unwrap();
    let mut request: Send = serde_json::from_value(
        serde_json::json!({"request":new_id(),"notice":note.id,"choice":choice,"text":""}),
    )
    .unwrap();
    assert!(db.begin(&request).is_err());
    assert_eq!(db.overview().unwrap().spaces.len(), 1);
    request.text = "还有名额吗".into();
    let Dispatch::Start(turn) = db.begin(&request).unwrap() else {
        panic!()
    };
    let history = &turn.prompt.history[0].1;
    assert!(
        history.contains("图书馆新公告") && history.contains("https://library.example.org/abc")
    );
    assert!(!history.contains("私人信息"));
    assert!(matches!(db.begin(&request).unwrap(), Dispatch::Existing(_)));
    request.request = new_id();
    assert!(db.begin(&request).is_err());
    let child = db.thread(&turn.sent.space, None).unwrap();
    assert_eq!(child.messages.len(), 3);
    assert_eq!(child.space.kind, SpaceKind::Chat);
    db.edit_space(
        &child.space.id,
        child.space.revision,
        EditSpace::Move {
            parent: Some(project.id.clone()),
        },
    )
    .unwrap();
    db.notice_action(&note.id, NoticeAction::Mute).unwrap();
    assert!(
        db.reserve_inbox(now_ms() + DAY + 1, true)
            .unwrap()
            .is_empty()
    );
    assert_eq!(db.overview().unwrap().spaces.len(), 2);
}

#[test]
fn related_work_is_local_respects_boundaries_and_preserves_independent_chats() {
    let dir = tempdir().unwrap();
    let db = Store::open(dir.path()).unwrap();
    let (choice, _) = setup(&db);
    let a = db.create_space(SpaceKind::Project, "甲").unwrap();
    let b = db.create_space(SpaceKind::Chat, "乙").unwrap();
    let mut settings = policy();
    settings.web = false;
    db.set_inbox(&settings, 0).unwrap();
    ask(&db, &choice, &a.id, "我想研究非线性滤波器的结构", None);
    ask(&db, &choice, &b.id, "非线性滤波器参数", None);
    assert_eq!(db.overview().unwrap().inbox.unread, 1);
    assert!(db.reserve_inbox(now_ms(), true).unwrap().is_empty());
    assert_eq!(db.inbox(false, None).unwrap().notices[0].sources.len(), 2);
    let b = db.thread(&b.id, None).unwrap().space;
    db.edit_space(
        &b.id,
        b.revision,
        EditSpace::Move {
            parent: Some(a.id.clone()),
        },
    )
    .unwrap();
    db.allow_inbox(&a.id, false).unwrap();
    assert!(db.inbox(false, None).unwrap().notices.is_empty());
    assert_eq!(db.thread(&b.id, None).unwrap().messages.len(), 2);
}

#[test]
fn one_daily_slot_rotates_without_replaying_the_remaining_hits() {
    let dir = tempdir().unwrap();
    let db = Store::open(dir.path()).unwrap();
    let (choice, source) = setup(&db);
    let space = db.create_space(SpaceKind::Chat, "读书").unwrap();
    for query in [
        "公开：图书馆 校历",
        "公开：美术馆 展期",
        "公开：图书馆 开放",
    ] {
        ask(&db, &choice, &space.id, query, Some(&source));
    }
    db.set_inbox(&policy(), 0).unwrap();
    let start = now_ms() + DAY;
    for (i, expected) in ["图书馆 开放", "美术馆 展期", "图书馆 校历", "图书馆 开放"]
        .iter()
        .enumerate()
    {
        let job = db
            .reserve_inbox(start + i as i64 * DAY, false)
            .unwrap()
            .pop()
            .unwrap();
        assert_eq!(&job.terms, expected);
        let rows = vec![
            citation("alpha", "图书馆 开放"),
            citation("beta", "图书馆"),
            citation("gamma", "图书馆"),
        ];
        assert_eq!(db.finish_follow(&job, Ok(rows)).unwrap(), i == 0);
    }
    assert_eq!(db.overview().unwrap().inbox.unread, 1);
}

#[test]
fn page_boundaries_keep_unread_entries_with_equal_timestamps() {
    let dir = tempdir().unwrap();
    let db = Store::open(dir.path()).unwrap();
    let (choice, source) = setup(&db);
    let space = db.create_space(SpaceKind::Chat, "历史记录").unwrap();
    ask(&db, &choice, &space.id, "私有问题", Some(&source));
    db.set_inbox(&policy(), 0).unwrap();
    let job = db.reserve_inbox(now_ms(), true).unwrap().pop().unwrap();
    db.finish_follow(&job, Ok(vec![citation("first", "新书")]))
        .unwrap();
    let first = db.inbox(false, None).unwrap().notices[0].clone();
    let fixture = rusqlite::Connection::open(dir.path().join("assistant.sqlite3")).unwrap();
    for _ in 0..53 {
        fixture
            .execute(
                "INSERT INTO notices(id,identity,anchor,topic,title,summary,url,via,created)
          SELECT ?1,?1,anchor,topic,title,summary,url,via,created FROM notices WHERE id=?2",
                rusqlite::params![new_id(), first.id],
            )
            .unwrap();
    }
    let part = db.inbox(false, None).unwrap();
    assert_eq!(part.notices.len(), 50);
    let next = db.inbox_page(false, None, part.before).unwrap();
    assert_eq!(next.notices.len(), 4);
    assert!(next.before.is_none());
    assert!(
        next.notices
            .iter()
            .all(|row| !part.notices.iter().any(|n| n.id == row.id))
    );
    assert_eq!(db.overview().unwrap().inbox.unread, 54);
}

#[test]
fn backup_keeps_the_inbox_but_does_not_restart_background_search() {
    let dir = tempdir().unwrap();
    let db = Store::open(dir.path()).unwrap();
    let (choice, _) = setup(&db);
    let a = db.create_space(SpaceKind::Project, "读书会").unwrap();
    let b = db.create_space(SpaceKind::Chat, "课程").unwrap();
    db.set_inbox(&policy(), 0).unwrap();
    ask(&db, &choice, &a.id, "我想研究非线性滤波器的结构", None);
    ask(&db, &choice, &b.id, "非线性滤波器参数", None);
    let pass = b"portable backup pass";
    let sealed = db.export_backup(pass).unwrap();
    let dest = tempdir().unwrap();
    let next = Store::open(dest.path()).unwrap();
    let plan = next.inspect_backup(sealed, pass).unwrap();
    assert_eq!(plan.summary().notices, 1);
    next.restore_backup(plan).unwrap();
    assert_eq!(next.inbox(false, None).unwrap().notices[0].sources.len(), 2);
    assert!(!next.overview().unwrap().inbox.enabled);
    assert!(next.reserve_inbox(now_ms(), true).unwrap().is_empty());
}

#[test]
fn different_days_on_one_page_are_distinct_and_reposts_do_not_repeat() {
    let dir = tempdir().unwrap();
    let db = Store::open(dir.path()).unwrap();
    let (choice, source) = setup(&db);
    let space = db.create_space(SpaceKind::Chat, "更新").unwrap();
    ask(&db, &choice, &space.id, "公开：图书馆 通知", Some(&source));
    db.set_inbox(&policy(), 0).unwrap();
    let at = now_ms() + DAY;
    let run = |day: i64, data: Vec<Citation>| {
        let job = db
            .reserve_inbox(at + day * DAY, false)
            .unwrap()
            .pop()
            .unwrap();
        db.finish_follow(&job, Ok(data)).unwrap()
    };
    let a = citation("index", "2026年12月12日 图书馆更新通知");
    assert!(run(0, vec![a.clone()]));
    let b = citation("repost", "【转载】2026年12月12日 图书馆更新通知 - 新媒体");
    assert!(!run(1, vec![b]));
    let old = citation("yesterday", "图书馆志愿活动报名截止时间为 2020-11-04");
    let none = web::citation(
        "https://other.example.org/announcement",
        "不相关的话题",
        "推广",
    )
    .unwrap();
    assert!(!run(2, vec![old, none]));
    let mut changed = a.clone();
    changed.excerpt = "仅摘要变化".into();
    assert!(!run(3, vec![changed]));
    let update = citation("index", "2026年12月14日 图书馆更新通知");
    assert!(run(4, vec![update]));
    assert_eq!(db.inbox(false, None).unwrap().notices.len(), 2);
}

#[test]
fn scheduled_news_search_uses_each_new_local_day() {
    let dir = tempdir().unwrap();
    let db = Store::open(dir.path()).unwrap();
    let (choice, source) = setup(&db);
    let space = db.create_space(SpaceKind::Chat, "更新").unwrap();
    ask(&db, &choice, &space.id, "公开：今日 AI 资讯", Some(&source));
    db.set_inbox(&policy(), 0).unwrap();
    let at = now_ms() + DAY;
    let day = web::calendar("今日 AI 资讯", at, 0).unwrap().1.unwrap();
    let job = db.reserve_inbox(at, false).unwrap().pop().unwrap();
    assert_eq!(job.query(), format!("今日 AI 资讯 {}", day.date));
    let stale = citation("old", "2020-06-30 AI 资讯");
    let fresh = citation("new", &format!("{} AI 资讯", day.date));
    assert!(db.finish_follow(&job, Ok(vec![stale, fresh])).unwrap());
    assert!(
        db.inbox(false, None).unwrap().notices[0]
            .url
            .ends_with("/new")
    );
}
