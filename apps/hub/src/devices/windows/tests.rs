use super::{broker::Broker, *};

fn key() -> String {
    new_id().replace('-', "")
}
fn shot(n: u8) -> Frame {
    Frame {
        width: 640,
        height: 480,
        image: format!("/9j/000{n}"),
        site: "example.org".into(),
        private: false,
        note: String::new(),
    }
}
fn action(response: Response) -> Step {
    match response {
        Response::Work { step } => step,
        _ => panic!("no active frame"),
    }
}

struct Stage {
    broker: Broker,
    actor: String,
    owner: String,
    session: String,
    instance: String,
}

impl Stage {
    fn new() -> Self {
        let mut stage = Stage {
            broker: Broker::default(),
            actor: new_id(),
            owner: key(),
            session: String::new(),
            instance: new_id(),
        };
        assert!(matches!(stage.send(None), Response::Idle));
        let offer = stage.broker.list()[0]["offer"].as_str().unwrap().to_owned();
        stage.session = stage
            .broker
            .start(&stage.actor, stage.owner.clone(), offer, Instant::now())
            .unwrap()["session"]
            .as_str()
            .unwrap()
            .to_owned();
        stage
    }
    fn send(&mut self, receipt: Option<Receipt>) -> Response {
        self.broker
            .heartbeat(
                "worker".into(),
                Kind::Browser,
                self.instance.clone(),
                ("name".into(), "windows".into(), "id".into()),
                receipt,
                Instant::now(),
            )
            .unwrap()
    }
    fn flush(&mut self, step: Step, frame: Frame) -> Step {
        action(self.send(Some(Receipt {
            session: self.session.clone(),
            sequence: step.sequence,
            hash: hash(&frame),
            frame: Some(frame),
            skipped: false,
            failure: false,
        })))
    }
    fn view(&mut self) -> Value {
        self.broker
            .view(
                &self.actor,
                self.owner.clone(),
                &self.session,
                0,
                Instant::now(),
            )
            .unwrap()
    }
    fn rev(&mut self) -> u64 {
        self.view()["revision"].as_u64().unwrap()
    }
    fn control(&mut self, rev: u64, change: Change) -> Result<Value> {
        self.broker.control(
            &self.actor,
            self.owner.clone(),
            &self.session,
            rev,
            change,
            Instant::now(),
        )
    }
    fn ask(&mut self) -> String {
        let snapshot = self.view();
        let req=serde_json::from_value(json!({"viewer":self.owner,"session":self.session,"number":snapshot["number"],"revision":snapshot["revision"],"endpoint":"https://example.org","choice":{},"task":"test"})).unwrap();
        self.broker
            .begin(&self.actor, &req, Instant::now())
            .unwrap()
            .0
    }
}

#[test]
fn changed_frame_keeps_advice_but_rejects_clicks_and_old_approvals() {
    let mut s = Stage::new();
    let mut step = action(s.send(None));
    step = s.flush(step, shot(1));
    s.control(1, Change::Give).unwrap();
    // Flush a pre-handoff snapshot and acquire a fresh one.
    for _ in 0..2 {
        step = s.flush(step, shot(1))
    }
    let nonce = s.ask();
    assert!(s.broker.active(&s.session, &nonce, true));
    step = s.flush(step, shot(2));
    assert!(!s.broker.active(&s.session, &nonce, true));
    assert!(s.broker.active(&s.session, &nonce, false));
    let advice = Operation::Click {
        x: 10,
        y: 24,
        double: false,
        right: false,
    };
    s.broker
        .finish(&s.session, &nonce, Ok(("point".into(), Some(advice))));
    let plan = &s.view()["plan"];
    assert_eq!(plan["reason"], "point");
    assert_eq!(plan["matches"], false);
    let allow = || Change::Allow {
        nonce: nonce.clone(),
    };
    let rev = s.rev();
    assert!(s.control(rev, allow()).is_err());
    step = s.flush(step, shot(1));
    assert_eq!(s.view()["plan"]["matches"], true);
    assert!(s.control(rev, allow()).is_err());
    let rev = s.rev();
    s.control(rev, allow()).unwrap();
    // The worker was polling while the approval was issued.
    step = s.flush(step, shot(2));
    assert!(matches!(step.operation, Operation::Refresh));
    step = s.flush(step, shot(1));
    assert!(matches!(step.operation, Operation::Refresh));
    assert!(s.view()["plan"].is_null());
    assert!(!s.view()["busy"].as_bool().unwrap());
    assert_eq!(s.view()["count"], 0);
    assert!(s.control(rev, allow()).is_err());
}

#[test]
fn privacy_revoke_unreported_receipt_and_leave_do_not_replay_input() {
    let mut s = Stage::new();
    let step = action(s.send(None));
    let mut private = shot(1);
    private.private = true;
    let mut step = s.flush(step, private);
    assert!(s.control(1, Change::Give).is_err());
    step = s.flush(step, shot(2));
    s.control(1, Change::Give).unwrap();
    for _ in 0..2 {
        step = s.flush(step, shot(2))
    }
    let nonce = s.ask();
    let mut private = shot(2);
    private.private = true;
    step = s.flush(step, private);
    assert!(!s.broker.active(&s.session, &nonce, false));
    assert!(s.view()["plan"].is_null());
    assert!(s.view()["frame"].is_null());
    let rev = s.rev();
    s.control(rev, Change::Take).unwrap();
    for _ in 0..2 {
        step = s.flush(step, shot(3))
    }
    let rev = s.rev();
    let send = || Change::Input {
        operation: Operation::Key {
            key: "Enter".into(),
        },
    };
    s.control(rev, send()).unwrap();
    s.broker.leave(&s.actor, s.owner.clone(), &s.session);
    step = s.flush(step, shot(3));
    assert!(matches!(step.operation, Operation::Refresh));
    assert!(s.view()["frame"].is_null());
    let rev = s.rev();
    s.control(rev, Change::Take).unwrap();
    for _ in 0..2 {
        step = s.flush(step, shot(3))
    }
    let rev = s.rev();
    s.control(rev, send()).unwrap();
    step = s.flush(step, shot(3));
    assert!(matches!(step.operation, Operation::Key { .. }));
    assert!(matches!(s.send(None), Response::Idle));
    assert!(s.broker.list()[0]["session"].is_null());
    assert!(s.control(rev, send()).is_err());
}
