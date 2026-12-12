use agent_protocol::{SpaceKind, new_id, now_ms, runs::*};
use agent_storage::Store;
use rusqlite::{Connection, params};
use std::{
    sync::{Arc, Barrier},
    thread,
};
use tempfile::{TempDir, tempdir};

struct Lab {
    home: TempDir,
    hub: Store,
    space: String,
    request: String,
    ticket: Ticket,
    fingerprint: String,
}
impl Lab {
    fn open() -> Self {
        let home = tempdir().unwrap();
        let hub = Store::open(home.path()).unwrap();
        let space = hub.create_space(SpaceKind::Project, "对照").unwrap().id;
        let message = new_id();
        let target = Target {
            id: new_id(),
            name: "书房".into(),
            platform: "linux".into(),
            architecture: "aarch64".into(),
            runtime: "Python 3.14".into(),
        };
        let code = "print(2 + 3)";
        Connection::open(home.path().join("assistant.sqlite3")).unwrap().execute(
            "INSERT INTO messages(id,space,role,body,phase,created,details) VALUES(?1,?2,'assistant',?3,'complete',?4,'{}')",
            params![message,space,format!("示例\n{code}"),now_ms()]).unwrap();
        let request = new_id();
        let run = hub
            .propose_script(
                &message,
                &Proposal {
                    target,
                    title: "求和".into(),
                    code: code.into(),
                },
                &request,
            )
            .unwrap();
        Self {
            home,
            hub,
            space,
            request,
            ticket: run.ticket,
            fingerprint: run.fingerprint,
        }
    }
    fn decide(&self, what: Decision) -> Stage {
        self.hub
            .decide(&self.ticket.id, &self.fingerprint, what)
            .unwrap()
            .stage
    }
    fn grant(&self) {
        assert_eq!(self.decide(Decision::Allow), Stage::Approved);
        assert!(
            self.hub
                .received(
                    &self.ticket.proposal.target.id,
                    &self.ticket.id,
                    &self.fingerprint
                )
                .unwrap()
        );
        assert!(
            self.hub
                .grant(
                    &self.ticket.proposal.target.id,
                    &self.ticket.id,
                    &self.fingerprint
                )
                .unwrap()
        );
    }
    fn event(&self, sequence: u32, stage: Stage) -> Event {
        Event {
            id: self.ticket.id.clone(),
            fingerprint: self.fingerprint.clone(),
            sequence,
            stage,
            output: "5".into(),
            note: String::new(),
        }
    }
    fn run(&self) -> Run {
        self.hub.thread(&self.space, None).unwrap().runs.remove(0)
    }
}

#[test]
fn simultaneous_decisions_and_launch_requests_issue_exactly_one_permit() {
    let l = Lab::open();
    assert_eq!(
        l.hub.overview().unwrap().attention,
        std::slice::from_ref(&l.space)
    );
    assert!(l.hub.next_job(&l.ticket.proposal.target).unwrap().is_none());
    let gate = Arc::new(Barrier::new(8));
    let calls: Vec<_> = (0..8)
        .map(|_| {
            let (db, gate, id, device, hash) = (
                l.hub.clone(),
                gate.clone(),
                l.ticket.id.clone(),
                l.ticket.proposal.target.id.clone(),
                l.fingerprint.clone(),
            );
            thread::spawn(move || {
                gate.wait();
                db.decide(&id, &hash, Decision::Allow).unwrap();
                db.received(&device, &id, &hash).unwrap();
                db.grant(&device, &id, &hash).unwrap()
            })
        })
        .collect();
    assert_eq!(
        calls
            .into_iter()
            .map(|t| t.join().unwrap())
            .filter(|v| *v)
            .count(),
        1
    );
    let run = l.run();
    assert!(run.approved <= run.received && run.received <= run.granted);
    assert_eq!(run.stage, Stage::Granted);
    assert_eq!(l.decide(Decision::Skip), Stage::Granted);
    assert_eq!(l.hub.overview().unwrap().busy, [l.space]);
}

#[test]
fn approval_never_survives_changed_device_input_timeout_or_refusal() {
    for mode in 0..3 {
        let l = Lab::open();
        let t = &l.ticket;
        let mut other = t.proposal.clone();
        other.target.id = new_id();
        assert!(
            l.hub
                .propose_script(&t.message, &other, &l.request)
                .is_err()
        );
        other.code.push_str("changed");
        assert!(l.hub.propose_script(&t.message, &other, &new_id()).is_err());
        assert!(l.hub.decide(&t.id, "forged", Decision::Allow).is_err());
        assert!(
            l.hub
                .received(&other.target.id, &t.id, &l.fingerprint)
                .is_err()
        );
        assert!(
            l.hub
                .report(&t.proposal.target.id, &l.event(1, Stage::Completed))
                .is_err()
        );
        match mode {
            0 => {
                assert_eq!(l.decide(Decision::Skip), Stage::Rejected);
            }
            1 => {
                l.hub.expire_runs(t.expires + 1).unwrap();
                assert_eq!(l.run().stage, Stage::Expired);
            }
            _ => {
                l.decide(Decision::Allow);
                l.hub.withdraw(&t.proposal.target.id).unwrap();
            }
        }
        assert!(!l.decide(Decision::Allow).active());
        assert!(l.hub.next_job(&t.proposal.target).unwrap().is_none());
        assert!(
            !l.hub
                .grant(&t.proposal.target.id, &t.id, &l.fingerprint)
                .unwrap()
        );
    }
}

#[test]
fn stop_pending_is_not_stopped_and_a_late_completion_is_kept() {
    let l = Lab::open();
    l.grant();
    let device = &l.ticket.proposal.target.id;
    l.hub.report(device, &l.event(1, Stage::Running)).unwrap();
    assert_eq!(l.decide(Decision::Stop), Stage::Stopping);
    assert!(
        l.hub
            .should_stop(device, &l.ticket.id, &l.fingerprint)
            .unwrap()
    );
    assert_eq!(
        l.hub.report(device, &l.event(2, Stage::Running)).unwrap(),
        Response::Stop
    );
    l.hub.expire_runs(now_ms() + 100_000).unwrap();
    assert_eq!(l.run().stage, Stage::Uncertain);
    let done = l.event(3, Stage::Completed);
    for _ in 0..5 {
        assert_eq!(l.hub.report(device, &done).unwrap(), Response::Recorded);
        l.hub.report(device, &l.event(1, Stage::Running)).unwrap();
    }
    let mut altered = done;
    altered.output.push('0');
    assert!(l.hub.report(device, &altered).is_err());
    assert_eq!(l.run().stage, Stage::Completed);
    assert_eq!(l.run().output, "5");
    assert!(l.run().stop_requested.is_some());
}

#[test]
fn both_machines_restart_before_delivery_and_replay_only_the_saved_result() {
    for completed in [false, true] {
        let l = Lab::open();
        let dir = tempdir().unwrap();
        let runner = Store::open(dir.path()).unwrap();
        let device = &l.ticket.proposal.target.id;
        assert!(runner.remember_ticket(device, &l.ticket).unwrap());
        l.grant();
        assert!(runner.arm(device, &l.ticket).unwrap());
        assert!(!runner.arm(device, &l.ticket).unwrap());
        if completed {
            runner
                .retain_result(device, &l.event(27, Stage::Completed))
                .unwrap();
        }
        drop(runner);
        drop(l.hub);
        let runner = Store::open(dir.path()).unwrap();
        let hub = Store::open(l.home.path()).unwrap();
        let saved = runner.pending_result(device).unwrap().unwrap();
        assert_eq!(
            saved.stage,
            if completed {
                Stage::Completed
            } else {
                Stage::Uncertain
            }
        );
        assert!(!runner.remember_ticket(device, &l.ticket).unwrap());
        assert!(runner.pending_result("other").unwrap().is_none());
        assert_eq!(hub.report(device, &saved).unwrap(), Response::Recorded);
        assert_eq!(hub.report(device, &saved).unwrap(), Response::Recorded);
        runner.acknowledge(device, &saved).unwrap();
        assert!(runner.pending_result(device).unwrap().is_none());
        assert!(!runner.arm(device, &l.ticket).unwrap());
        assert!(hub.next_job(&l.ticket.proposal.target).unwrap().is_none());
    }
}

#[test]
fn changing_a_script_after_receipt_cannot_start_it() {
    let l = Lab::open();
    let mut changed = l.ticket.clone();
    assert!(l.hub.remember_ticket("owner", &l.ticket).unwrap());
    changed.proposal.code.push_str("\nprint(9)");
    assert!(l.hub.remember_ticket("owner", &changed).is_err());
    assert!(!l.hub.arm("owner", &changed).unwrap());
    changed.proposal.code = "\u{202e}abc".into();
    assert!(l.hub.remember_ticket("owner", &changed).is_err());
}
