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
        Self::with_code("print(2 + 3)")
    }
    fn with_code(code: &str) -> Self {
        let home = tempdir().unwrap();
        let hub = Store::open(home.path()).unwrap();
        let space = hub.create_space(SpaceKind::Project, "对照").unwrap().id;
        let message = new_id();
        let target = Target {
            tools: vec![],
            id: new_id(),
            name: "书房".into(),
            platform: "linux".into(),
            architecture: "aarch64".into(),
            runtime: "Python 3.14".into(),
        };
        Connection::open(home.path().join("assistant.sqlite3")).unwrap().execute(
            "INSERT INTO messages(id,space,role,body,phase,created,details) VALUES(?1,?2,'assistant',?3,'complete',?4,'{}')",
            params![message,space,format!("示例\n{code}"),now_ms()]).unwrap();
        let request = new_id();
        let run = hub
            .propose_script(
                &message,
                &Proposal {
                    tool: None,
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
            files: vec![],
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

fn sample(body: &str) -> agent_domain::PreparedFile {
    agent_domain::PreparedFile {
        staged: None,
        name: "原始记录.csv".into(),
        mime: "text/plain".into(),
        data: body.as_bytes().to_vec(),
        shared: true,
        digest: agent_domain::digest(body.as_bytes()),
        text: body.into(),
    }
}
fn selection(file: &agent_protocol::Document) -> Input {
    Input {
        window: None,
        id: file.id.clone(),
        name: file.name.clone(),
        version: file.version,
        size: file.size,
        digest: file.digest.clone(),
    }
}
fn data_lab() -> (Lab, Input) {
    let l = Lab::with_code("print(input_data.decode('utf-8'))");
    let file = l
        .hub
        .upload(&l.space, &[sample("秒,数\n1,3\n2,8")])
        .unwrap()
        .remove(0);
    (l, selection(&file))
}
fn approve_data(l: &Lab, input: &Input) -> Run {
    l.hub
        .review_execution(
            &l.ticket.id,
            &l.fingerprint,
            Decision::Allow,
            None,
            Some(input.clone()),
            None,
        )
        .unwrap()
}
fn receive_data(l: &Lab, run: &Run) {
    let device = &run.ticket.proposal.target.id;
    assert!(
        l.hub
            .received(device, &run.ticket.id, &run.fingerprint)
            .unwrap()
    );
}
fn finish_data(l: &Lab, run: &Run) {
    let device = &run.ticket.proposal.target.id;
    assert!(
        l.hub
            .grant(device, &run.ticket.id, &run.fingerprint)
            .unwrap()
    );
    let event = Event {
        fingerprint: run.fingerprint.clone(),
        output: "秒,数\n1,6\n2,16".into(),
        ..l.event(1, Stage::Completed)
    };
    assert!(matches!(
        l.hub.report(device, &event).unwrap(),
        Response::Recorded
    ));
}
#[test]
fn data_needs_an_explicit_current_selection_from_the_originating_space() {
    let (l, f) = data_lab();
    let other = l.hub.create_space(SpaceKind::Project, "别处").unwrap();
    let private = l
        .hub
        .upload(&other.id, &[sample("秒,数\n1,4")])
        .unwrap()
        .remove(0);
    let review = |file| {
        l.hub.review_execution(
            &l.ticket.id,
            &l.fingerprint,
            Decision::Allow,
            None,
            file,
            None,
        )
    };
    assert!(review(None).is_err());
    assert!(review(Some(selection(&private))).is_err());
    let mut altered = f.clone();
    altered.size += 1;
    assert!(review(Some(altered)).is_err());
    let latest = l
        .hub
        .revise(&f.id, 1, &sample("秒,数\n1,4"), "调整")
        .unwrap();
    assert!(review(Some(f.clone())).is_err());
    assert_eq!(l.run().stage, Stage::Waiting);
    assert!(review(Some(selection(&latest))).is_ok());
    let plain = Lab::open();
    let plain_file = plain
        .hub
        .upload(&plain.space, &[sample("a,b\n1,2")])
        .unwrap()
        .remove(0);
    assert!(
        plain
            .hub
            .review_execution(
                &plain.ticket.id,
                &plain.fingerprint,
                Decision::Allow,
                None,
                Some(selection(&plain_file)),
                None
            )
            .is_err()
    );
}

#[test]
fn only_the_reviewed_version_crosses_the_receipt_channel_until_start() {
    let (l, f) = data_lab();
    let run = approve_data(&l, &f);
    let id = &run.ticket.id;
    let device = &run.ticket.proposal.target;
    let hash = &run.fingerprint;
    assert_ne!(hash, &l.fingerprint);
    assert_eq!(l.hub.next_job(device).unwrap().unwrap(), run.ticket);
    assert!(l.hub.execution_input(&device.id, id, hash, 0).is_err());
    assert!(l.hub.received(&device.id, id, &l.fingerprint).is_err());
    receive_data(&l, &run);
    l.hub
        .revise(&f.id, 1, &sample("秒,数\n1,200"), "更新")
        .unwrap();
    assert!(l.hub.execution_input("other", id, hash, 0).is_err());
    for _ in 0..2 {
        assert_eq!(
            l.hub.execution_input(&device.id, id, hash, 0).unwrap(),
            "秒,数\n1,3\n2,8".as_bytes()
        );
    }
    finish_data(&l, &run);
    assert!(l.hub.execution_input(&device.id, id, hash, 0).is_err());
    assert_eq!(
        l.hub.preview_result(id).unwrap().table.unwrap().rows[1],
        ["2", "16"]
    );
}

#[test]
fn restore_while_running_retains_both_results_and_never_overwrites() {
    let (l, f) = data_lab();
    let second = l
        .hub
        .revise(&f.id, 1, &sample("秒,数\n1,22"), "新采样")
        .unwrap();
    let run = approve_data(&l, &selection(&second));
    receive_data(&l, &run);
    let keep = |revise: bool| {
        l.hub
            .keep_result(&run.ticket.id, &run.fingerprint, revise.then_some(2))
    };
    assert!(keep(false).is_err());
    l.hub.restore(&f.id, 2, 1).unwrap();
    finish_data(&l, &run);
    assert!(keep(true).is_err());
    assert_eq!(
        l.hub
            .preview_result(&run.ticket.id)
            .unwrap()
            .target
            .unwrap()
            .version,
        3
    );
    let fresh = keep(false).unwrap();
    assert_ne!(fresh.id, f.id);
    assert_eq!(keep(false).unwrap().id, fresh.id);
    assert!(keep(true).is_err());
    assert_eq!(l.hub.versions(&f.id).unwrap().len(), 3);
    assert_eq!(
        l.hub.content(&f.id, None).unwrap().document.digest,
        f.digest
    );
    assert_eq!(
        l.hub.content(&fresh.id, None).unwrap().text,
        "秒,数\n1,6\n2,16"
    );
    assert_eq!(l.hub.files(Some(&l.space)).unwrap().len(), 2);
}
#[test]
fn reviewed_current_version_can_gain_a_successor_but_a_stale_review_cannot() {
    let (l, f) = data_lab();
    let run = approve_data(&l, &f);
    receive_data(&l, &run);
    let second = l
        .hub
        .revise(&f.id, 1, &sample("秒,数\n1,12"), "另一次采样")
        .unwrap();
    finish_data(&l, &run);
    let id = &run.ticket.id;
    let save = |version| l.hub.keep_result(id, &run.fingerprint, Some(version));
    let review = l.hub.preview_result(id).unwrap();
    assert_eq!(review.target.unwrap().version, 2);
    assert_eq!(review.replacement.unwrap(), "秒,数\n1,6\n2,16");
    assert!(save(1).is_err());
    l.hub.restore(&f.id, 2, 1).unwrap();
    assert!(save(2).is_err());
    let accepted = save(3).unwrap();
    assert_eq!((accepted.id.as_str(), accepted.version), (f.id.as_str(), 4));
    assert_eq!(save(3).unwrap().version, 4);
    assert!(save(4).is_err());
    assert_eq!(
        l.hub.content(&f.id, Some(2)).unwrap().document.digest,
        second.digest
    );
    assert_eq!(
        l.hub.content(&f.id, Some(3)).unwrap().document.digest,
        f.digest
    );
    assert_eq!(l.hub.preview_result(id).unwrap().saved.unwrap().version, 4);
}
#[test]
fn simultaneous_adoption_and_retry_after_restore_keep_the_exact_version() {
    let (l, f) = data_lab();
    let run = approve_data(&l, &f);
    receive_data(&l, &run);
    finish_data(&l, &run);
    let id = &run.ticket.id;
    assert_eq!(l.hub.preview_result(id).unwrap().target.unwrap().version, 1);
    let barrier = Arc::new(Barrier::new(6));
    let tasks = (0..6)
        .map(|_| {
            let (h, b, k, t) = (
                l.hub.clone(),
                barrier.clone(),
                id.clone(),
                run.fingerprint.clone(),
            );
            thread::spawn(move || {
                b.wait();
                h.keep_result(&k, &t, Some(1)).unwrap()
            })
        })
        .collect::<Vec<_>>();
    for t in tasks {
        let saved = t.join().unwrap();
        assert_eq!(saved.id, f.id);
        assert_eq!(saved.version, 2);
    }
    assert_eq!(l.hub.versions(&f.id).unwrap().len(), 2);
    l.hub.restore(&f.id, 2, 1).unwrap();
    let old = l.hub.keep_result(id, &run.fingerprint, Some(1)).unwrap();
    assert_eq!(old.version, 2);
    let db = Store::open(l.home.path()).unwrap();
    assert_eq!(
        db.result_origin(&f.id, 2).unwrap(),
        Some((run.ticket.message, id.clone()))
    );
    assert_eq!(db.preview_result(id).unwrap().saved.unwrap().version, 2);
    assert_eq!(db.versions(&f.id).unwrap().len(), 3);
}

#[test]
fn a_generated_name_never_relabels_an_identical_upload() {
    let (l, f) = data_lab();
    let mut same = sample("秒,数\n1,6\n2,16");
    same.name = "求和 · 计算结果.csv".into();
    let doc = l.hub.upload(&l.space, &[same]).unwrap().remove(0);
    let run = approve_data(&l, &f);
    receive_data(&l, &run);
    finish_data(&l, &run);
    let kept = l
        .hub
        .keep_result(&run.ticket.id, &run.fingerprint, None)
        .unwrap();
    assert_eq!(kept.name, "求和 · 计算结果 (2).csv");
    assert_ne!(kept.id, doc.id);
    assert!(l.hub.result_origin(&doc.id, 1).unwrap().is_none());
}

#[test]
fn purged_input_does_not_break_the_device_receipt_after_restore() -> anyhow::Result<()> {
    let (l, f) = data_lab();
    let r = approve_data(&l, &f);
    receive_data(&l, &r);
    finish_data(&l, &r);
    let file = l.hub.keep_result(&r.ticket.id, &r.fingerprint, Some(1))?;
    assert_eq!(file.id, f.id);
    l.hub.delete_file(&file.space, &file.id, file.version)?;
    let item = l.hub.trash(None)?.remove(0);
    assert!(item.can_purge);
    l.hub.purge_file(&file.space, &item.id, item.removed)?;
    let pass = b"local test passphrase";
    let dir = tempdir()?;
    let restored = Store::open(dir.path())?;
    restored.restore_backup(restored.inspect_backup(l.hub.export_backup(pass)?, pass)?)?;
    assert!(restored.content(&file.id, None).is_err());
    let receipt = restored.thread(&file.space, None)?.runs.remove(0);
    assert!(receipt.input_removed);
    assert_eq!(receipt.fingerprint, r.fingerprint);
    assert_eq!(receipt.stage, Stage::Completed);
    assert!(restored.next_job(&r.ticket.proposal.target)?.is_none());
    Ok(())
}

#[test]
fn backup_carries_the_receipt_and_result_without_reauthorizing_the_worker() {
    let (l, f) = data_lab();
    let pass = b"local test passphrase";
    assert!(l.hub.export_backup(pass).is_err());
    let r = approve_data(&l, &f);
    receive_data(&l, &r);
    assert!(l.hub.export_backup(pass).is_err());
    finish_data(&l, &r);
    let doc = l
        .hub
        .keep_result(&r.ticket.id, &r.fingerprint, None)
        .unwrap();
    let sealed = l.hub.export_backup(pass).unwrap();
    let dir = tempdir().unwrap();
    let restored = Store::open(dir.path()).unwrap();
    let plan = restored.inspect_backup(sealed, pass).unwrap();
    assert_eq!(plan.summary().runs, 1);
    restored.restore_backup(plan).unwrap();
    let saved = restored
        .preview_result(&r.ticket.id)
        .unwrap()
        .saved
        .unwrap();
    assert_eq!(saved.id, doc.id);
    assert!(
        restored
            .next_job(&r.ticket.proposal.target)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        restored.result_origin(&doc.id, 1).unwrap().unwrap().1,
        r.ticket.id
    );
    assert!(restored.overview().unwrap().attention.is_empty());
}
