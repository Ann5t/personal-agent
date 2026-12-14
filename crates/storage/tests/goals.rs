use agent_protocol::{
    goals::{Change, State, StepState},
    runs::{Decision, Proposal, Stage, Target},
    *,
};
use agent_storage::{Dispatch, EditSpace, Follow, Reply, Store};
use std::sync::{Arc, Barrier};
use tempfile::{TempDir, tempdir};

struct Lab {
    dir: TempDir,
    db: Store,
    space: Space,
}
impl Lab {
    fn new() -> Self {
        let dir = tempdir().unwrap();
        let db = Store::open(dir.path()).unwrap();
        db.configure(ServiceInput {
            service: Service {
                id: String::new(),
                name: "本机".into(),
                endpoint: "http://127.0.0.1:9010".into(),
                api: Api::Chat,
                models: vec![Model {
                    id: "qa".into(),
                    ..Default::default()
                }],
                has_key: false,
            },
            key: None,
        })
        .unwrap();
        let space = db.create_space(SpaceKind::Project, "课程说明").unwrap();
        Self { dir, db, space }
    }
    fn submit(&self, title: &str, limit: u8) -> String {
        let input:Send=serde_json::from_value(serde_json::json!({
            "request":new_id(),"space":self.space.id,"text":title,"choice":self.db.overview().unwrap().defaults,
            "goal":{"calls":limit,"minutes":5}
        })).unwrap();
        let Dispatch::Start(turn) = self.db.begin(&input).unwrap() else {
            panic!()
        };
        let id = turn.sent.answer;
        assert!(self.db.drive_goal(&id, 1).unwrap());
        assert!(!self.db.drive_goal(&id, 1).unwrap());
        assert_eq!(self.db.reserve_steps(&id, 1, &[]).unwrap(), Some(0));
        id
    }
    fn deliver(&self, id: &str, rev: i64, index: usize, text: &str) -> Follow {
        self.db
            .return_step(
                id,
                rev,
                index,
                Ok(Reply {
                    text: text.into(),
                    ..Default::default()
                }),
            )
            .unwrap()
    }
}
fn proposal() -> Proposal {
    Proposal {
        tool: None,
        target: Target {
            tools: vec![],
            id: new_id(),
            name: "书房".into(),
            platform: "linux".into(),
            architecture: "x86_64".into(),
            runtime: "Python 3.14".into(),
        },
        code: "print(3)".into(),
        title: "检查总数".into(),
    }
}
#[test]
fn concurrent_changes_do_not_rewrite_the_other_answer() {
    let t = Lab::new();
    let id = t.submit("核对报名费用", 6);
    let other = t.submit("翻译简介", 3);
    let gate = Arc::new(Barrier::new(2));
    let calls = ["只看周末", "仅列工作日"].map(|text| {
        let (db, gate, id) = (t.db.clone(), gate.clone(), id.clone());
        std::thread::spawn(move || {
            gate.wait();
            db.adjust_goal(&id, 1, Change::Guide { text: text.into() })
        })
    });
    assert_eq!(
        calls
            .into_iter()
            .map(|j| j.join().unwrap())
            .filter(|v| v.is_ok())
            .count(),
        1
    );
    assert_eq!(t.deliver(&id, 1, 0, "过时的结论"), Follow::Obsolete);
    assert_eq!(t.deliver(&other, 1, 0, "独立完成"), Follow::Complete);
    assert_eq!(t.db.goal(&other).unwrap().progress.state, State::Done);
    assert!(t.db.drive_goal(&id, 2).unwrap());
    let goal = t.db.goal(&id).unwrap();
    assert_eq!(goal.guidance.len(), 1);
    assert_eq!(goal.steps[0].state, StepState::Interrupted);
    assert_eq!(t.db.reserve_steps(&id, 2, &[]).unwrap(), Some(1));
    assert_eq!(t.deliver(&id, 2, 1, "新结论"), Follow::Complete);
    assert_eq!(t.deliver(&id, 2, 1, "同一项再次迟交"), Follow::Obsolete);
    let data = t.db.thread(&t.space.id, None).unwrap();
    assert_eq!(data.messages[1].body, "新结论");
    assert_eq!(data.messages[3].body, "独立完成");
    assert!(t.db.goal_inputs(&id, 2).unwrap().is_none());
}

#[test]
fn budget_reserves_the_whole_group_or_none_then_rechecks_limit() {
    let t = Lab::new();
    let id = t.submit("比较两份说明", 3);
    let Follow::Divide(tasks) = t.deliver(
        &id,
        1,
        0,
        r#"{"action":"divide","jobs":["核对时间","核对价格"]}"#,
    ) else {
        panic!()
    };
    assert_eq!(t.db.reserve_steps(&id, 1, &tasks).unwrap(), None);
    let paused = t.db.goal(&id).unwrap();
    assert_eq!(paused.progress.used, 1);
    assert_eq!(paused.progress.state, State::Paused);
    let v =
        t.db.adjust_goal(
            &id,
            2,
            Change::Resume {
                extra: 3,
                add_budget: 0,
            },
        )
        .unwrap()
        .unwrap();
    assert!(t.db.drive_goal(&id, v).unwrap());
    assert_eq!(t.db.reserve_steps(&id, v, &tasks).unwrap(), Some(1));
    assert!(t.db.reserve_steps(&id, v, &tasks).is_err());
    assert_eq!(t.deliver(&id, v, 2, "周五"), Follow::Part);
    assert_eq!(t.deliver(&id, v, 1, "免费"), Follow::Part);
    let index = t.db.reserve_steps(&id, v, &[]).unwrap().unwrap();
    t.deliver(
        &id,
        v,
        index,
        r#"{"action":"divide","jobs":["核对时间","核对价格"]}"#,
    );
    let late = t.db.goal(&id).unwrap();
    assert_eq!(late.progress.state, State::Paused);
    assert_eq!(late.progress.label, agent_domain::goals::REPEAT);
}
#[test]
fn guidance_invalidates_a_waiting_approval_and_cannot_repeat_a_device_action() {
    let t = Lab::new();
    let id = t.submit("核对总数", 6);
    let items = vec![proposal()];
    let offer = |index, rev| {
        t.db.return_step(
            &id,
            rev,
            index,
            Ok(Reply {
                proposals: items.clone(),
                ..Default::default()
            }),
        )
        .unwrap()
    };
    assert_eq!(offer(0, 1), Follow::Device);
    let row = &t.db.thread(&t.space.id, None).unwrap().runs[0];
    assert_eq!(row.stage, Stage::Waiting);
    assert!(
        t.db.decide(&row.ticket.id, &row.fingerprint, Decision::Allow)
            .is_err()
    );
    assert!(
        t.db.decide_with_recipient(
            &row.ticket.id,
            &row.fingerprint,
            Decision::Allow,
            Some("other")
        )
        .is_err()
    );
    let rev =
        t.db.adjust_goal(
            &id,
            1,
            Change::Guide {
                text: "先不要运行".into(),
            },
        )
        .unwrap()
        .unwrap();
    let old =
        t.db.decide(&row.ticket.id, &row.fingerprint, Decision::Allow)
            .unwrap();
    assert_eq!(old.stage, Stage::Rejected);
    assert!(t.db.drive_goal(&id, rev).unwrap());
    t.db.reserve_steps(&id, rev, &[]).unwrap();
    assert_eq!(offer(1, rev), Follow::Complete);
    assert_eq!(t.db.goal(&id).unwrap().progress.state, State::Paused);
    assert_eq!(t.db.thread(&t.space.id, None).unwrap().runs.len(), 1);
}
#[test]
fn archive_only_changes_visibility_and_cannot_duplicate_a_goal() {
    let t = Lab::new();
    let id = t.submit("核对报名费用", 6);
    t.db.edit_space(
        &t.space.id,
        t.space.revision,
        EditSpace::Archive { archived: true },
    )
    .unwrap();
    assert_eq!(t.db.goal(&id).unwrap().progress.state, State::Working);
    assert!(t.db.goal_live(&id, 1).unwrap());
    assert!(t.db.goal_inputs(&id, 1).unwrap().is_some());
    assert!(!t.db.drive_goal(&id, 1).unwrap());
    assert!(t.db.stop(&id).unwrap());
    assert!(!t.db.stop(&id).unwrap());
}
#[test]
fn restart_preserves_completed_subwork_but_never_replays_inflight_calls() {
    let t = Lab::new();
    let id = t.submit("核对两份说明", 6);
    let Follow::Divide(tasks) = t.deliver(
        &id,
        1,
        0,
        r#"{"action":"divide","jobs":["核对时间","核对价格"]}"#,
    ) else {
        panic!()
    };
    t.db.reserve_steps(&id, 1, &tasks).unwrap();
    t.deliver(&id, 1, 1, "周五晚六点");
    drop(t.db);
    let db = Store::open(t.dir.path()).unwrap();
    let work = db.goal(&id).unwrap();
    assert_eq!(work.progress.used, 3);
    assert_eq!(work.progress.state, State::Paused);
    assert_eq!(work.steps[1].result, "周五晚六点");
    assert_eq!(work.steps[2].state, StepState::Interrupted);
    assert!(!db.drive_goal(&id, 1).unwrap());
    let v = db
        .adjust_goal(
            &id,
            work.progress.revision,
            Change::Resume {
                extra: 0,
                add_budget: 0,
            },
        )
        .unwrap()
        .unwrap();
    assert!(db.drive_goal(&id, v).unwrap());
    assert_eq!(db.reserve_steps(&id, v, &[]).unwrap(), Some(3));
}

#[test]
fn backup_turns_paused_work_into_history_only_on_the_new_computer() {
    let lab = Lab::new();
    let id = lab.submit("核对讲义", 6);
    let pass = b"local test passphrase";
    assert!(lab.db.export_backup(pass).is_err());
    lab.db.adjust_goal(&id, 1, Change::Pause).unwrap();
    let sealed = lab.db.export_backup(pass).unwrap();
    assert_eq!(lab.db.goal(&id).unwrap().progress.state, State::Paused);
    let dest = tempdir().unwrap();
    let store = Store::open(dest.path()).unwrap();
    let plan = store.inspect_backup(sealed, pass).unwrap();
    store.restore_backup(plan).unwrap();
    let view = store.goal(&id).unwrap();
    assert_eq!(view.progress.state, State::Stopped);
    assert!(
        store
            .adjust_goal(
                &id,
                view.progress.revision,
                Change::Resume {
                    extra: 2,
                    add_budget: 0
                }
            )
            .is_err()
    );
    assert!(store.overview().unwrap().busy.is_empty());
    assert!(store.overview().unwrap().services.is_empty());
}
