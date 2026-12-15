use agent_protocol::{
    Phase, new_id, now_ms,
    runs::{Proposal, Readout, ReturnAccess, Run, Stage, Target, Ticket},
    usage::Usage,
};
use agent_storage::Store;
use rusqlite::{Connection, params};
use std::sync::{Arc, Mutex};

#[test]
fn observer_fires_once_for_each_committed_revision_bump_and_never_for_reads_or_noops() {
    let dir = tempfile::tempdir().unwrap();
    let seen: Arc<Mutex<Vec<i64>>> = Arc::default();
    let sink = seen.clone();
    let db = Store::open(dir.path())
        .unwrap()
        .with_observer(move |revision| sink.lock().unwrap().push(revision));
    let base = db.revision().unwrap();
    assert!(seen.lock().unwrap().is_empty());

    // Reads neither bump nor notify.
    let _ = db.overview().unwrap();
    let _ = db.revision().unwrap();
    assert!(seen.lock().unwrap().is_empty(), "reads must not notify");

    db.create_space(agent_protocol::SpaceKind::Project, "审计")
        .unwrap();
    assert_eq!(db.revision().unwrap(), base + 1);
    assert_eq!(*seen.lock().unwrap(), vec![base + 1]);

    // A write transaction that changes no rows must not notify or bump.
    assert!(!db.claim("missing-message").unwrap());
    assert_eq!(db.revision().unwrap(), base + 1);
    assert_eq!(
        seen.lock().unwrap().len(),
        1,
        "a no-op write must not notify"
    );

    // Device settings explicitly marked unpublished keep revision untouched...
    db.save_device_settings(&serde_json::json!({"probe": "not-published"}), false)
        .unwrap();
    assert_eq!(db.revision().unwrap(), base + 1);
    assert_eq!(seen.lock().unwrap().len(), 1);
    // ...while a publishing change advances the revision and reports exactly that value.
    db.save_device_settings(&serde_json::json!({"probe": "published"}), true)
        .unwrap();
    assert_eq!(db.revision().unwrap(), base + 2);
    assert_eq!(*seen.lock().unwrap(), vec![base + 1, base + 2]);
}

fn pending_readout(now: i64) -> Run {
    let message = new_id();
    let target = Target {
        tools: vec![],
        id: new_id(),
        name: "书房".into(),
        platform: "linux".into(),
        architecture: "x86_64".into(),
        runtime: "Python 3.14".into(),
    };
    Run {
        input_removed: false,
        readout: Some(Readout {
            phase: Phase::Pending,
            body: String::new(),
            usage: Usage::default(),
        }),
        access: Some(ReturnAccess::Explain),
        files: vec![],
        files_digest: String::new(),
        ticket: Ticket {
            input: None,
            id: new_id(),
            message,
            proposal: Proposal {
                tool: None,
                target,
                title: "检查结果".into(),
                code: "print(1)".into(),
            },
            expires: now + 60_000,
        },
        fingerprint: "0".repeat(64),
        stage: Stage::Completed,
        created: now - 200_000,
        updated: now - 200_000,
        approved: Some(now - 199_000),
        received: Some(now - 198_000),
        granted: Some(now - 197_000),
        started: Some(now - 196_000),
        stop_requested: None,
        sequence: 0,
        output: "5".into(),
        note: String::new(),
    }
}

#[test]
fn expiring_a_stale_interpretation_is_bumped_and_notified() {
    let dir = tempfile::tempdir().unwrap();
    let seen: Arc<Mutex<Vec<i64>>> = Arc::default();
    let sink = seen.clone();
    let db = Store::open(dir.path())
        .unwrap()
        .with_observer(move |revision| sink.lock().unwrap().push(revision));
    let base = db.revision().unwrap();
    let now = now_ms();
    let run = pending_readout(now);
    let message = run.ticket.message.clone();
    let space = new_id();
    let conn = Connection::open(dir.path().join("assistant.sqlite3")).unwrap();
    conn.execute(
        "INSERT INTO spaces(id,kind,title,archived,config,created,updated) VALUES(?1,'project','审计',0,'{}',?2,?2)",
        params![space, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO messages(id,space,role,body,phase,created,details) VALUES(?1,?2,'assistant','','complete',?3,'{}')",
        params![message, space, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO runs(id,space,message,target,active,waiting,due,data,summary) VALUES(?1,?2,?3,?4,0,0,?5,?6,'')",
        params![run.ticket.id, space, message, run.ticket.proposal.target.id, now - 250_000, serde_json::to_string(&run).unwrap()],
    )
    .unwrap();
    drop(conn);

    // next_interpretation stops a stale pending readout and returns None. The
    // revision still advances, so the observer must be told about it.
    assert!(db.next_interpretation().unwrap().is_none());
    assert_eq!(db.revision().unwrap(), base + 1);
    assert_eq!(*seen.lock().unwrap(), vec![base + 1]);

    // The readout is terminal now: polling again neither bumps nor notifies.
    assert!(db.next_interpretation().unwrap().is_none());
    assert_eq!(db.revision().unwrap(), base + 1);
    assert_eq!(seen.lock().unwrap().len(), 1);
}
