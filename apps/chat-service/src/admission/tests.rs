use super::*;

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
        self.model(json!({"id":id,"result":{"thread":{"id":thread},"model":MODEL}}));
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
