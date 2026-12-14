use super::broker::Broker;
use super::{Change, Receipt, Request, Work};
use agent_protocol::{new_id, preview::Frame};
use serde_json::Value;
use std::time::{Duration, Instant};

fn poll(b: &mut Broker, instance: &str, receipt: Option<Receipt>, time: Instant) -> Option<Work> {
    serde_json::from_value(
        b.report(
            "pc",
            ("工作电脑".into(), "linux".into()),
            instance.into(),
            receipt,
            time,
        )
        .unwrap(),
    )
    .unwrap()
}
fn start() -> (Broker, String, String, Instant) {
    let mut b = Broker::default();
    let t = Instant::now();
    let worker = new_id();
    assert!(poll(&mut b, &worker, None, t).is_none());
    let options = b.options("p", "实验".into(), "bytes".into(), t);
    let session = b
        .begin(
            "p",
            (
                options["ticket"].as_str().unwrap(),
                options["targets"][0]["code"].as_str().unwrap(),
            ),
            ("实验".into(), "bytes".into(), "<p>hello</p>".into()),
            t,
        )
        .unwrap();
    (b, worker, session["active"].as_str().unwrap().into(), t)
}
fn done(w: Work) -> Receipt {
    Receipt {
        id: w.id,
        seq: w.seq,
        failed: false,
        frame: Some(Frame {
            width: 360,
            height: 560,
            overflow: false,
            issues: 0,
            image: "/9j/".into(),
        }),
    }
}
#[test]
fn start_with_lost_reply_is_not_repeated() {
    let (mut b, worker, id, t) = start();
    let first = poll(&mut b, &worker, None, t).unwrap();
    assert_eq!(first.id, id);
    assert!(poll(&mut b, &worker, None, t).is_none());
    assert!(poll(&mut b, &worker, Some(done(first)), t).is_none());
    assert!(b.control("p", Request::End { id }, t).is_err());
}

#[test]
fn older_process_cannot_reappear_after_disabling() {
    let (mut b, worker, id, t) = start();
    b.retire("pc", worker.clone(), t);
    assert!(
        b.report(
            "pc",
            ("电脑".into(), "windows".into()),
            worker.clone(),
            None,
            t
        )
        .is_err()
    );
    assert!(b.control("p", Request::End { id }, t).is_err());
    let new = new_id();
    assert!(poll(&mut b, &new, None, t).is_none());
    b.retire("pc", worker, t);
    assert_eq!(
        b.options("p", "标题".into(), "k".into(), t)["targets"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn expired_manual_control_needs_a_new_snapshot() {
    let (mut b, worker, id, t) = start();
    let first = poll(&mut b, &worker, None, t).unwrap();
    let mut current = poll(&mut b, &worker, Some(done(first)), t).unwrap();
    let viewer = new_id();
    let inspect = |b: &mut Broker, now| -> Value {
        b.control(
            "p",
            Request::View {
                id: id.clone(),
                viewer: viewer.clone(),
                known: 0,
            },
            now,
        )
        .unwrap()
    };
    let revision = inspect(&mut b, t)["revision"].as_u64().unwrap();
    let result = b
        .control(
            "p",
            Request::Control {
                id: id.clone(),
                viewer: viewer.clone(),
                revision,
                change: Change::Take,
            },
            t,
        )
        .unwrap();
    assert_eq!(result["mine"], true);
    for n in 1..=7 {
        let now = t + Duration::from_secs(n);
        b.expire(now);
        current = poll(&mut b, &worker, Some(done(current)), now).unwrap()
    }
    let late = t + Duration::from_secs(9);
    b.expire(late);
    let released = inspect(&mut b, late);
    assert_eq!(released["held"], false);
    assert_eq!(released["busy"], true);
    current = poll(&mut b, &worker, Some(done(current)), late).unwrap();
    assert_eq!(inspect(&mut b, late)["busy"], true);
    poll(&mut b, &worker, Some(done(current)), late).unwrap();
    assert_eq!(inspect(&mut b, late)["busy"], false);
}
#[test]
fn no_frame_after_worker_timeout_or_revocation() {
    for revoke in [false, true] {
        let (mut b, worker, id, t) = start();
        let first = poll(&mut b, &worker, None, t).unwrap();
        if revoke {
            b.revoke("pc")
        } else {
            b.expire(t + Duration::from_secs(20))
        }
        assert!(
            poll(
                &mut b,
                &worker,
                Some(done(first)),
                t + Duration::from_secs(21)
            )
            .is_none()
        );
        assert!(
            b.control("p", Request::End { id }, t + Duration::from_secs(21))
                .is_err()
        );
    }
}
