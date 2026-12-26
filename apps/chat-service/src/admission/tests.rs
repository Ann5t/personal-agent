use super::*;

#[derive(Default, Clone)]
struct Requests(std::rc::Rc<std::cell::RefCell<Vec<u8>>>);
impl Write for Requests {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn an_acknowledged_correction_survives_stop_and_rebuild_without_resuming_work() -> Result<()> {
    let mut h = Harness::new()?;
    let first = h.service.db.begin("previous", "演出门票中午十二点半取。")?;
    h.service.db.finish(first, "旧的取票安排", "complete")?;
    let accepted = "我记反了，十二点就停止取票了。";
    let rejected = "改到火车站取";
    let unfinished = "还没查完的换乘方案";
    h.attach(1, 1);
    h.ui(
        1,
        json!({"op":"send","id":1,"key":"route","text":"从南站怎么走？"}),
    );
    h.connected(1, "route");
    h.started(2, "working");
    h.model(json!({"method":"item/agentMessage/delta","params":{"threadId":"route","turnId":"working","delta":unfinished}}));
    for (id, text) in [(3, accepted), (4, rejected)] {
        h.ui(
            1,
            json!({"op":"steer","id":1,"generation":2,"key":format!("guide-{id}"),"text":text}),
        );
        h.model(if id == 3 {
            json!({"id":id,"result":{}})
        } else {
            json!({"id":id,"error":{"message":"rejected"}})
        });
    }
    h.ui(1, json!({"op":"stop","id":1,"generation":2}));
    h.complete("route", "working", "interrupted");
    drop(h.input);
    h.service.serve(h.temporary.path())?;
    let rows = h.service.db.recent(10)?;
    assert_eq!(rows[1]["state"], "interrupted");
    assert!(rows[1]["prompt"].as_str().unwrap().contains(accepted));
    assert!(rows[1]["reply"].as_str().unwrap().contains(unfinished));
    drop(h.service);

    let (tx, rx) = mpsc::channel();
    h.service = Session::new(Store::open(h.temporary.path())?, rx);
    h.service.online = true;
    h.input = tx;
    h.output.clear();
    let wire = Requests::default();
    h.service.model = Box::new(wire.clone());
    h.attach(1, 1);
    h.ui(
        1,
        json!({"op":"send","id":1,"key":"ask","text":"那我还来得及吗？"}),
    );
    h.connected(1, "again");
    h.started(2, "question");
    h.complete("again", "question", "completed");
    let s = h.run()?;
    let calls = String::from_utf8(wire.0.borrow().clone())?
        .lines()
        .map(serde_json::from_str::<Value>)
        .collect::<serde_json::Result<Vec<_>>>()?;
    assert_eq!(
        calls.iter().filter(|v| v["method"] == "turn/start").count(),
        1
    );
    let input = calls[1]["params"]["input"].to_string();
    assert!(input.contains(accepted), "{input}");
    for excluded in [unfinished, rejected, "旧的取票安排"] {
        assert!(!input.contains(excluded));
    }
    assert_eq!(
        s.db.db
            .query_row("SELECT source FROM context_links WHERE turn=3", [], |r| r
                .get::<_, i64>(
                0
            ))?,
        2
    );
    Ok(())
}

#[test]
fn a_private_chat_never_resumes_a_disk_session_or_grants_native_search() -> Result<()> {
    let mut h = Harness::new()?;
    let wire = Requests::default();
    h.service.model = Box::new(wire.clone());
    let seq = h
        .service
        .db
        .begin("old-native", "原件中的私有代号三一枫叶")?;
    h.service.db.finish(seq, "旧答复", "complete")?;
    recall::bind(&h.service.db.db, 1, "old-native")?;
    h.attach(1, 1);
    h.ui(
        1,
        json!({"op":"send","id":1,"text":"帮我找一条有效路线","key":"test"}),
    );
    h.connected(1, "new-private");
    h.started(2, "one");
    h.complete("new-private", "one", "completed");
    h.run()?;
    let data = String::from_utf8(wire.0.borrow().clone())?;
    let calls = data
        .lines()
        .map(serde_json::from_str::<Value>)
        .collect::<serde_json::Result<Vec<_>>>()?;
    assert_eq!(calls[0]["method"], "thread/start");
    let open = &calls[0]["params"];
    assert_eq!(open["config"]["web_search"], "disabled");
    assert_eq!(open["isolatedDynamicTools"], true);
    assert_eq!(open["ephemeral"], true);
    assert!(
        open["baseInstructions"]
            .as_str()
            .is_some_and(|text| text.ends_with(CONVERSATION))
    );
    assert!(
        !calls[1]["params"]["input"]
            .to_string()
            .contains(CONVERSATION)
    );
    assert!(!open.to_string().contains("三一枫叶"));
    assert!(calls[1]["params"]["input"].to_string().contains("三一枫叶"));
    Ok(())
}

struct Harness {
    temporary: tempfile::TempDir,
    service: Session,
    input: mpsc::Sender<Event>,
    output: Vec<Receiver<String>>,
}

impl Harness {
    fn new() -> Result<Self> {
        let temporary = tempfile::tempdir()?;
        let (input, rx) = mpsc::channel();
        let mut service = Session::new(Store::open(temporary.path())?, rx);
        service.online = true;
        Ok(Self {
            temporary,
            service,
            input,
            output: vec![],
        })
    }
    fn attach(&mut self, id: usize, room: i64) {
        let (out, rx) = mpsc::sync_channel(256);
        self.output.push(rx);
        self.input.send(Event::Join(id, out)).unwrap();
        self.ui(id, json!({"op":"attach","device":id.to_string(),"id":room}));
    }
    fn ui(&self, id: usize, v: Value) {
        self.input.send(Event::Ui(id, v)).unwrap();
    }
    fn model(&self, v: Value) {
        self.input.send(Event::Model(v)).unwrap();
    }
    fn connected(&self, id: u64, thread: &str) {
        self.model(
            json!({"id":id,"result":{"thread":{"id":thread,"ephemeral":true},"model":MODEL}}),
        );
    }
    fn started(&self, id: u64, turn: &str) {
        self.model(json!({"id":id,"result":{"turn":{"id":turn}}}));
    }
    fn complete(&self, thread: &str, turn: &str, status: &str) {
        self.model(json!({"method":"item/agentMessage/delta","params":{"threadId":thread,"turnId":turn,"delta":"ok"}}));
        self.model(json!({"method":"turn/completed","params":{"threadId":thread,"turn":{"id":turn,"status":status}}}));
    }
    fn queue(&mut self) {
        self.attach(1, 0);
        self.ui(1, json!({"op":"send","id":0,"text":"first","key":"a"}));
        self.connected(1, "one");
        self.started(2, "a");
        for key in ["b", "c"] {
            self.ui(
                1,
                json!({"op":"queue","id":1,"generation":1,"text":key,"key":key}),
            );
        }
    }
    fn run(self) -> Result<Session> {
        let mut s = self.service;
        drop(self.input);
        s.serve(self.temporary.path())?;
        assert!(s.pending.is_empty());
        Ok(s)
    }
}

#[test]
fn returning_a_paused_experiment_notifies_the_other_device_once() -> Result<()> {
    let mut h = Harness::new()?;
    let s = &mut h.service.db;
    let turn = s.begin("lab", "试算误差")?;
    let plan = json!({"title":"试算","question":"能否收敛","metric":"误差","direction":"min",
        "target":0.1,"rounds":3,"patience":2,"seconds":1,"fixed":false,"inputs":[],
        "program":"print('{}')"});
    execution::lab::propose(&s.db, s.active, turn, &json!({"params":{"arguments":plan}}))?;
    s.finish(turn, "请核对", "complete")?;
    let experiment: i64 =
        s.db.query_row("SELECT id FROM experiments WHERE turn=?", [turn], |r| {
            r.get(0)
        })?;
    let request = |action: &str, control: i64| {
        json!({"op":"lab","action":action,"ticket":action,"project":0,"experiment":experiment,
            "control":control,"rev":control,"busy":false})
    };
    // Pause before the runner can claim a trial. Neither device will poll a paused page.
    for (action, revision) in [("start", 1), ("pause", 2)] {
        let reply = execution::lab::command(&s.db, 0, true, &request(action, revision));
        assert!(reply["failure"].is_null(), "{reply}");
    }
    let room = s.active;
    h.attach(1, room);
    h.attach(2, room);
    h.ui(2, request("detail", 3));
    h.ui(1, request("return", 3));
    h.ui(1, request("return", 3));
    h.ui(2, request("poll", 3));
    h.ui(2, request("resume", 3));
    h.ui(2, request("resume", 4));
    let peer = h.output.pop().unwrap();
    let owner = h.output.pop().unwrap();
    let session = h.run()?;
    let events = peer
        .try_iter()
        .map(|line| serde_json::from_str::<Value>(&line).unwrap())
        .filter(|v| matches!(v["event"].as_str(), Some("lab" | "lab_changed")))
        .collect::<Vec<_>>();
    assert_eq!(events[0]["page"]["state"], "paused");
    assert_eq!(events[0]["page"]["background"], false);
    assert_eq!(
        events[1],
        json!({"event":"lab_changed","project":0,"id":experiment,"deleted":null})
    );
    assert_eq!(events.len(), 5);
    let page = &events[2]["page"];
    assert_eq!(page["control"], 4);
    assert_eq!(page["background"], true);
    assert_eq!(page["state"], "paused");
    assert_eq!(page["allowed"], false);
    assert!(events[3]["failure"].is_string());
    assert!(events[4]["failure"].is_string());
    assert!(
        !owner
            .try_iter()
            .any(|line| line.contains("\"lab_changed\""))
    );
    assert!(!execution::lab::active(&session.db.db, 0));
    Ok(())
}

#[test]
fn another_rooms_late_directive_reaches_the_right_inflight_request() -> Result<()> {
    for (task, update, hold) in [
        ("先实现界面的核对入口", "界面全部停", true),
        (
            "先实现界面的核对入口",
            "以后或许可以试一下另一种界面",
            false,
        ),
        ("先实现界面的核对入口", "进度怎么样了？", false),
        ("导入课堂材料", "界面全部停", false),
    ] {
        let mut h = Harness::new()?;
        h.attach(1, 0);
        h.ui(1, json!({"op":"send","id":0,"text":task,"key":"start"}));
        h.connected(1, "long");
        h.started(2, "a");
        h.attach(2, 0);
        h.ui(2, json!({"op":"send","id":0,"text":update,"key":"late"}));
        h.connected(3, "other");
        h.started(4, "b");
        h.complete("other", "b", "completed");
        h.complete("long", "a", "completed");
        let s = h.run()?;
        let fact = s.db.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM change_alerts a JOIN change_stream e ON e.event=a.event
           WHERE a.turn=1 AND e.source=2 AND a.level='hold' AND a.dismissed=0)",
            [],
            |r| r.get::<_, bool>(0),
        )?;
        assert_eq!(fact, hold, "{task} / {update}");
    }
    Ok(())
}

#[test]
fn interlock_disagreement_cannot_grant_a_check() -> Result<()> {
    let mut h = Harness::new()?;
    let wire = Requests::default();
    h.service.model = Box::new(wire.clone());
    let room = discovery::deliver(&h.service.db.db, 0, "news", "两条线索", "A 和 B")?.unwrap();
    h.attach(1, room);
    for (i, text) in [
        "只验证 A 方案我不同意",
        "只核对 A 这件事我反对",
        "只检查这个我觉得不行",
    ]
    .iter()
    .enumerate()
    {
        h.ui(
            1,
            json!({"op":"send","id":room,"key":format!("no-{i}"),"text":text}),
        );
    }
    let s = h.run()?;
    let db = &s.db.db;
    assert!(!String::from_utf8(wire.0.borrow().clone())?.contains("turn/start"));
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM turns WHERE reply LIKE '%反对%'",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        3
    );
    for table in ["work_steps", "work_actions", "waiting"] {
        assert_eq!(
            db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                .get::<_, i64>(0))?,
            0,
            "{table}"
        );
    }
    Ok(())
}

#[test]
fn spoken_control_preserves_interest_and_progress_does_not_call_the_model() -> Result<()> {
    let mut h = Harness::new()?;
    let room = discovery::deliver(&h.service.db.db, 0, "news", "两条线索", "A 和 B")?.unwrap();
    discovery::authorize(&h.service.db.db, 0, true)?;
    h.attach(1, room);
    h.attach(2, room);
    let message = |key: &str, text: &str| json!({"op":"send","id":room,"key":key,"text":text});
    h.ui(1, message("a", "替我跟进，有结果告诉我"));
    h.ui(1, message("b", "到哪了？"));
    h.ui(2, message("c", "请只验证 A。"));
    h.ui(1, message("d", "交回空闲跟进吧"));
    h.connected(1, "late");
    h.ui(2, message("c", "请只验证 A。"));
    let s = h.run()?;
    let db = &s.db.db;
    let v = crate::work::status(db, room)?;
    assert_eq!(v["state"], "queued");
    assert_eq!(v["mode"], "spare");
    assert_eq!(v["watch"], true);
    assert_eq!(v["can_assign"], true);
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM work_steps WHERE issued IS NOT NULL",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        0
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM turns WHERE prompt!=''", [], |r| r
            .get::<_, i64>(0))?,
        4
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM work_actions", [], |r| r
            .get::<_, i64>(0))?,
        3
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM waiting", [], |r| r.get::<_, i64>(0))?,
        0
    );
    Ok(())
}

#[test]
fn completion_cannot_restart_a_stopped_or_failed_queue() -> Result<()> {
    for status in ["completed", "failed", "interrupted"] {
        let mut h = Harness::new()?;
        h.queue();
        let stopped = status == "completed";
        if stopped {
            h.ui(1, json!({"op":"stop","id":1,"generation":1}));
            // The final answer may beat the requested interrupt.
            h.model(json!({"id":3,"result":{}}));
        }
        h.complete("one", "a", status);
        h.attach(2, 1);
        h.ui(
            2,
            json!({"op":"send","id":1,"text":"different task","key":"d"}),
        );
        h.started(if stopped { 4 } else { 3 }, "d");
        h.complete("one", "d", "completed");
        let s = h.run()?;
        assert_eq!(
            s.db.db
                .query_row("SELECT count(*) FROM waiting", [], |r| r.get::<_, i64>(0))?,
            2
        );
        assert_eq!(
            s.db.db
                .query_row("SELECT count(*) FROM turns", [], |r| r.get::<_, i64>(0))?,
            2
        );
        assert!(s.jobs.is_empty());
        assert!(s.chain.is_empty());
    }
    Ok(())
}

#[test]
fn two_device_queue_attaches_the_draft_once_to_its_own_instruction() -> Result<()> {
    let mut h = Harness::new()?;
    let wire = Requests::default();
    h.service.model = Box::new(wire.clone());
    let store = &mut h.service.db;
    let first = store.begin("previous", "资料整理")?;
    store.finish(first, "好", "complete")?;
    let room = store.active;
    store.device = "1".to_owned();
    let file = store.upload("桌面讲义.txt", false)?;
    store.append(file, "光路复核".as_bytes())?;
    store.finish_upload(file, 12)?;
    h.attach(1, room);
    h.attach(2, room);
    h.ui(
        2,
        json!({"op":"send","id":room,"text":"手机先问","key":"phone"}),
    );
    h.connected(1, "fresh");
    h.started(2, "a");
    let queued =
        json!({"op":"queue","id":room,"generation":first+1,"text":"电脑看附件","key":"queue-1"});
    h.ui(1, queued.clone());
    h.ui(1, queued);
    h.ui(
        1,
        json!({"op":"queue","id":room,"generation":first+1,"text":"无关追问","key":"queue-2"}),
    );
    for (id, name) in [(2, "a"), (3, "b"), (4, "c")] {
        if id > 2 {
            h.started(id, name);
        }
        h.complete("fresh", name, "completed");
    }
    let session = h.run()?;
    let db = &session.db.db;
    let requests = String::from_utf8(wire.0.borrow().clone())?
        .lines()
        .map(serde_json::from_str::<Value>)
        .collect::<serde_json::Result<Vec<_>>>()?
        .into_iter()
        .filter(|v| v["method"] == "turn/start")
        .map(|v| v["params"]["input"].clone())
        .collect::<Vec<_>>();
    assert_eq!(requests.len(), 3);
    for (index, input) in requests.iter().enumerate() {
        let new: Vec<i64> = input
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|p| {
                p["text"]
                    .as_str()?
                    .strip_prefix("Reference catalog only.")?
                    .rsplit_once('\n')
            })
            .flat_map(|(_, s)| serde_json::from_str::<Vec<Value>>(s).unwrap())
            .filter(|f| f["scope"] == "new attachment")
            .map(|f| f["asset"].as_i64().unwrap())
            .collect();
        assert_eq!(
            new,
            if index == 1 { vec![file] } else { vec![] },
            "request {index}"
        );
    }
    assert!(!requests[0].to_string().contains("桌面讲义"));
    assert_eq!(
        db.query_row("SELECT turn FROM assets WHERE id=?", [file], |r| r
            .get::<_, i64>(0))?,
        first + 2
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM reply_files", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    Ok(())
}

#[test]
fn successful_completion_runs_each_queued_item_once() -> Result<()> {
    let mut h = Harness::new()?;
    h.queue();
    h.complete("one", "a", "completed");
    for (id, turn) in [(3, "b"), (4, "c")] {
        h.started(id, turn);
        h.complete("one", turn, "completed");
    }
    let s = h.run()?;
    let db = &s.db.db;
    assert_eq!(db.query_row("SELECT group_concat(prompt,',') FROM (SELECT prompt FROM turns WHERE state='complete' ORDER BY seq)",[],|r|r.get::<_,String>(0))?,"first,b,c");
    assert_eq!(
        db.query_row("SELECT count(*) FROM waiting", [], |r| r.get::<_, i64>(0))?,
        0
    );
    assert!(s.chain.is_empty());
    Ok(())
}

#[test]
fn two_devices_reply_before_the_first_thread_is_ready() -> Result<()> {
    let mut h = Harness::new()?;
    let room = discovery::deliver(&h.service.db.db, 0, "news", "路口", "南门施工")?.unwrap();
    h.attach(1, room);
    h.attach(2, room);
    for (client, text) in [
        (1, "第一问"),
        (2, "另一台的补充"),
        (1, "第一问"),
        (2, "冲突"),
    ] {
        h.ui(
            client,
            json!({"op":"send","id":room,"text":text,"key":"shared"}),
        );
    }
    h.connected(1, "news-thread");
    h.started(2, "a");
    h.complete("news-thread", "a", "completed");
    h.started(3, "b");
    h.complete("news-thread", "b", "completed");
    let mut output = std::mem::take(&mut h.output);
    let s = h.run()?;
    let messages = s.db.db.query_row(
        "SELECT group_concat(prompt, ',') FROM
        (SELECT prompt FROM turns WHERE room=? AND prompt!='' ORDER BY seq)",
        [room],
        |r| r.get::<_, String>(0),
    )?;
    assert_eq!(messages, "第一问,另一台的补充");
    for (i, rx) in output.drain(..).enumerate() {
        let events = rx
            .try_iter()
            .map(|line| serde_json::from_str::<Value>(&line).unwrap())
            .collect::<Vec<_>>();
        let first = events
            .iter()
            .position(|v| v["event"] == "accepted")
            .unwrap();
        assert!(events[..first].iter().all(|v| v["running"] != true));
        assert_eq!(
            events.iter().filter(|v| v["event"] == "accepted").count(),
            2 - i
        );
        if i == 1 {
            assert!(events.iter().any(|v| v["event"]=="notice" && v["text"].as_str().unwrap().contains("冲突")));
        }
    }
    Ok(())
}

#[test]
fn a_delayed_new_thread_does_not_block_interrupt_or_another_send() -> Result<()> {
    let mut h = Harness::new()?;
    h.queue();
    h.attach(2, 0);
    h.ui(2, json!({"op":"send","id":0,"text":"slow","key":"slow"})); // reply 3 delayed
    h.ui(1, json!({"op":"stop","id":1,"generation":1})); // request 4
    h.model(json!({"id":4,"result":{}}));
    h.complete("one", "a", "interrupted");
    h.attach(3, 0);
    h.ui(3, json!({"op":"send","id":0,"text":"quick","key":"fast"}));
    h.connected(5, "other");
    h.started(6, "quick");
    h.complete("other", "quick", "completed");
    h.ui(2, json!({"op":"open","id":1}));
    h.connected(3, "later");
    h.started(7, "slow");
    h.complete("later", "slow", "completed");
    let s = h.run()?;
    assert_eq!(s.views[&2].active, 1);
    assert_eq!(s.views[&3].active, 2);
    assert_eq!(
        s.db.db
            .query_row("SELECT room FROM actions WHERE key='slow'", [], |r| r
                .get::<_, i64>(0))?,
        3
    );
    assert!(s.jobs.is_empty());
    Ok(())
}

#[test]
fn receipt_survives_restart_and_pins_draft_attachments_until_explicit_resume() -> Result<()> {
    let mut h = Harness::new()?;
    let room = discovery::deliver(&h.service.db.db, 0, "doors", "两处入口", "东门和西门")?.unwrap();
    let db = &h.service.db.db;
    for (asset, device) in [(1, "1"), (2, "2")] {
        db.execute(
            "INSERT INTO assets(id,room,project,name,kind) VALUES(?,?,0,?,'original')",
            params![asset, room, format!("附件{device}")],
        )?;
        db.execute(
            "INSERT INTO drafts_owner VALUES(?,?)",
            params![asset, device],
        )?;
    }
    h.attach(1, room);
    h.attach(2, room);
    let message = json!({"op":"send","id":room,"text":"只看提交时的附件","key":"r"});
    h.ui(1, message.clone());
    h.ui(2, json!({"op":"send","id":room,"text":"补充","key":"r"}));
    drop(h.input);
    h.service.serve(h.temporary.path())?;
    assert_eq!(h.service.pending.len(), 1);
    assert!(h.service.db.index()?[0]["continued"] == true);
    for rx in &h.output {
        assert!(rx.try_iter().any(|s| s.contains("\"accepted\"")));
    }
    drop(h.service);
    let store = Store::open(h.temporary.path())?;
    store.db.execute(
        "INSERT INTO assets(id,room,project,name,kind) VALUES(3,?,0,'新草稿','original')",
        [room],
    )?;
    store
        .db
        .execute("INSERT INTO drafts_owner VALUES(3,'1')", [])?;
    let (tx, rx) = mpsc::channel();
    h.service = Session::new(store, rx);
    h.service.online = true;
    h.input = tx;
    h.output.clear();
    h.attach(1, room);
    h.ui(1, message);
    let token = queue::stamp(&h.service.db.db, room)?;
    h.ui(1, json!({"op":"continue_queue","id":room,"text":token}));
    h.connected(1, "one");
    h.started(2, "1");
    h.complete("one", "1", "completed");
    h.started(3, "2");
    h.complete("one", "2", "completed");
    let s = h.run()?;
    assert_eq!(
        s.db.db
            .query_row("SELECT count(*) FROM turns", [], |r| r.get::<_, i64>(0))?,
        3
    );
    for id in [1, 2, 3] {
        assert_eq!(
            s.db.db
                .query_row("SELECT turn FROM assets WHERE id=?", [id], |r| r
                    .get::<_, Option<i64>>(0))?,
            (id < 3).then_some(id + 1)
        );
    }
    Ok(())
}

#[test]
fn restart_after_dispatch_does_not_run_the_same_question_twice() -> Result<()> {
    let mut h = Harness::new()?;
    let room = discovery::deliver(&h.service.db.db, 0, "roads", "路线", "出发")?.unwrap();
    h.attach(1, room);
    let command = json!({"op":"send","id":room,"text":"何时出发","key":"k"});
    h.ui(1, command.clone());
    h.connected(1, "thread");
    drop(h.input);
    h.service.serve(h.temporary.path())?;
    drop(h.service);
    let (tx, rx) = mpsc::channel();
    h.service = Session::new(Store::open(h.temporary.path())?, rx);
    h.service.online = true;
    h.input = tx;
    h.output.clear();
    h.attach(1, room);
    h.ui(1, command);
    let output = h.output.pop().unwrap();
    let s = h.run()?;
    assert!(
        output
            .try_iter()
            .any(|s| s.contains("\"status\":\"interrupted\""))
    );
    assert_eq!(
        s.db.db
            .query_row("SELECT count(*) FROM turns WHERE prompt!=''", [], |r| r
                .get::<_, i64>(0))?,
        1
    );
    Ok(())
}

#[test]
fn a_local_receipt_cannot_hide_the_model_context_from_forget() -> Result<()> {
    let mut h = Harness::new()?;
    let db = &h.service.db.db;
    let room = discovery::deliver(db, 0, "review", "复习", "有一道例题")?.unwrap();
    discovery::authorize(db, 0, true)?;
    h.attach(1, room);
    let preference = "我平时希望先讲原理。";
    h.ui(
        1,
        json!({"op":"send","id":room,"text":preference,"key":"a"}),
    );
    h.connected(1, "model");
    h.started(2, "first");
    h.model(json!({"method":"item/tool/call","id":"remember","params":{
        "threadId":"model","turnId":"first","tool":"personal_memory",
        "arguments":{"action":"remember","topic":"回答顺序","kind":"preference","quote":preference,"replaces":0}
    }}));
    h.complete("model", "first", "completed");
    h.ui(
        1,
        json!({"op":"send","id":room,"text":"替我跟进","key":"b"}),
    );
    h.ui(
        1,
        json!({"op":"send","id":room,"text":"按我的习惯解释一下","key":"c"}),
    );
    h.started(3, "second");
    h.complete("model", "second", "completed");
    drop(h.input);
    h.service.serve(h.temporary.path())?;
    let db = &h.service.db.db;
    let (first, entry): (i64, i64) =
        db.query_row("SELECT source,entry FROM personal_sources", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    let latest = recall::bridge(db, room)?.unwrap().0;
    assert_eq!(latest, first + 2);
    assert_eq!(work::status(db, room)?["watch"], true);
    assert_eq!(
        db.query_row(
            "SELECT source FROM context_links WHERE turn=?",
            [latest],
            |r| r.get::<_, i64>(0)
        )?,
        first
    );
    personal::forget(db, room, first, entry)?;
    drop(h.service);
    let reopened = Store::open(h.temporary.path())?;
    assert!(!recall::valid(&reopened.db, room, "model")?);
    // The local confirmation is unrelated to the retracted preference.
    assert_eq!(recall::bridge(&reopened.db, room)?.unwrap().0, first + 1);
    Ok(())
}

#[test]
fn a_retracted_finding_is_not_injected_into_new_or_continued_answers() -> Result<()> {
    for already_seen in [true, false] {
        let mut h = Harness::new()?;
        let wire = Requests::default();
        h.service.model = Box::new(wire.clone());
        let db = &h.service.db.db;
        let room = discovery::deliver(db, 0, "note", "试验", "撤销的旧资料四号")?.unwrap();
        let initial: i64 = db.query_row(
            "SELECT initial FROM discoveries WHERE room=?",
            [room],
            |r| r.get(0),
        )?;
        if !already_seen {
            db.execute("INSERT INTO stale_personal VALUES(?)", [initial])?;
        }
        h.attach(1, room);
        h.ui(
            1,
            json!({"op":"send","id":room,"text":"怎么看？","key":"k"}),
        );
        h.connected(1, "fresh");
        h.started(2, "check");
        h.complete("fresh", "check", "completed");
        let s = h.run()?;
        assert_eq!(
            String::from_utf8(wire.0.borrow().clone())?.contains("撤销的旧资料四号"),
            already_seen
        );
        if already_seen {
            assert!(recall::bridge(&s.db.db, room)?.is_some());
            s.db.db
                .execute("INSERT INTO stale_personal VALUES(?)", [initial])?;
            assert!(recall::bridge(&s.db.db, room)?.is_none());
        }
    }
    Ok(())
}

#[test]
fn a_blocked_suggestion_is_not_reported_as_a_successful_write() -> Result<()> {
    let mut h = Harness::new()?;
    let wire = Requests::default();
    h.service.model = Box::new(wire.clone());
    for (owner, text, name) in [(1, "比较方案", "first"), (2, "我下午有一场讲座", "second")]
    {
        h.attach(owner, 0);
        h.ui(owner, json!({"op":"send","id":0,"key":name,"text":text}));
        h.connected(2 * owner as u64 - 1, name);
        h.started(2 * owner as u64, name);
    }
    for (id, tool, args) in [
        (
            "propose",
            "plan_route",
            json!({"action":"suggest","provider":"github","query":"optics","reason":"比较已有功能"}),
        ),
        (
            "inspect",
            "check_changes",
            json!({"action":"read","target":0,"cursor":0}),
        ),
    ] {
        h.model(json!({"id":id,"method":"item/tool/call","params":{"threadId":"first","turnId":"first","tool":tool,"arguments":args}}));
    }
    h.complete("first", "first", "completed");
    h.complete("second", "second", "completed");
    let s = h.run()?;
    let parts = wire
        .0
        .borrow()
        .split(|&b| b == b'\n')
        .filter(|s| !s.is_empty())
        .map(serde_json::from_slice::<Value>)
        .collect::<serde_json::Result<Vec<_>>>()?;
    for (id, ok) in [("propose", false), ("inspect", true)] {
        let answer = &parts.iter().find(|p| p["id"] == id).unwrap()["result"];
        let body: Value =
            serde_json::from_str(answer["contentItems"][0]["text"].as_str().unwrap())?;
        assert_eq!(body["blocked"], true, "{body}");
        assert_eq!(answer["success"], ok);
    }
    assert_eq!(changes::status(&s.db.db, 1)?["count"], 1);
    Ok(())
}

#[test]
fn method_completion_refreshes_each_expanded_conversation_only_once() -> Result<()> {
    let mut h = Harness::new()?;
    let s = &mut h.service.db;
    let first = s.begin("source", "第一次装还不知道怎么开通知")?;
    let room = s.active;
    crate::methods::call(&s.db, room, first, &crate::methods::test_method())?;
    s.finish(first, "先试试", "complete")?;
    for i in 1..=32 {
        let seq = s.begin("source", &format!("练习 {i}"))?;
        s.finish(seq, "保留在展开的历史中", "complete")?;
    }
    for device in [1, 2] {
        h.attach(device, room);
        h.ui(device, json!({"op":"more","id":room}));
    }
    h.ui(
        1,
        json!({"op":"send","id":room,"key":"a","text":"试用这套方法"}),
    );
    h.connected(1, "fresh");
    h.started(2, "new");
    h.complete("fresh", "new", "completed");
    let peers = std::mem::take(&mut h.output);
    h.run()?;
    for rx in peers {
        let events = rx
            .try_iter()
            .map(|v| serde_json::from_str::<Value>(&v).unwrap())
            .collect::<Vec<_>>();
        let begin = events
            .iter()
            .position(|v| v["event"] == "routes_changed")
            .with_context(|| {
                format!(
                    "missing update {:?}",
                    events
                        .iter()
                        .map(|v| (&v["event"], &v["text"], &v["generation"]))
                        .collect::<Vec<_>>()
                )
            })?;
        let end = &events[begin..];
        for key in ["routes_changed", "history", "index", "library"] {
            assert_eq!(
                end.iter().filter(|v| v["event"] == key).count(),
                1,
                "{key}: {:?}",
                end.iter().map(|v| &v["event"]).collect::<Vec<_>>()
            );
        }
        let history = end.iter().find(|v| v["event"] == "history").unwrap();
        assert!(history["turns"].as_array().unwrap().len() > 30);
    }
    Ok(())
}
