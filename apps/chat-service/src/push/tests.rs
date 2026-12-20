use super::*;
use crate::{Event, Store};
use std::time::{Duration, Instant};

fn setup(dir: &Path, deliver: impl Fn(&Alert) -> Outcome + Send + 'static) -> Result<Session> {
    let store = Store::open(dir)?;
    Channel::targets(&store.db, ":memory:")?;
    let (tx, rx) = mpsc::channel();
    let mut s = Session::new(store, rx);
    s.push = Some(Channel::worker(deliver)?);
    let mut clients = Vec::new();
    for (i, platform) in [(1, "harmonyos"), (2, "android"), (3, "harmonyos")] {
        let (out, lines) = mpsc::sync_channel(32);
        clients.push(lines);
        tx.send(Event::Join(i, out))?;
        tx.send(Event::Ui(
            i,
            json!({"op":"attach","device":format!("{i:032x}"),
            "paired":true,"platform":platform,"client":platform,"background":true}),
        ))?;
    }
    drop(tx);
    s.serve(dir)?;
    s.select(2);
    assert!(
        s.register_push(&json!({"enabled":true,"token":"rejected"}))
            .is_err()
    );
    s.select(1);
    assert!(
        s.register_push(&json!({"enabled":true,"token":"invalid\nheader"}))
            .is_err()
    );
    s.register_push(&json!({"enabled":true,"token":"paired-one"}))?;
    for view in s.views.values_mut() {
        view.out = None;
    }
    Ok(s)
}

fn result(s: &mut Session) -> Result<(i64, i64)> {
    let seq = s.db.begin("remote", "不要外发的行程原文")?;
    s.db.finish(seq, "下午一点五十分从家出发", "complete")?;
    s.db.db.execute("UPDATE attention SET due=0", [])?;
    Ok((s.db.active, seq))
}
fn collect(s: &mut Session) -> Result<()> {
    let channel = s.push.as_mut().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while channel.busy && Instant::now() < deadline {
        channel.collect(&s.db.db)?;
        thread::yield_now();
    }
    assert!(!channel.busy);
    Ok(())
}

#[test]
fn earlier_result_ticket_survives_another_result_and_an_out_of_order_read() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let (tx, rx) = mpsc::channel();
    let mut s = setup(tmp.path(), move |alert| {
        tx.send(alert.ticket.clone()).unwrap();
        Outcome::Accepted
    })?;
    let room = crate::discovery::deliver(&s.db.db, 0, "demo", "结论", "发现")?.unwrap();
    s.db.db.execute("UPDATE news_state SET opened=1", [])?;
    let mut delivered = Vec::new();
    for value in ["甲", "乙"] {
        assert!(crate::discovery::results::publish(
            &s.db.db, room, value, value
        )?);
        assert!(!crate::discovery::results::publish(
            &s.db.db, room, value, value
        )?);
        let seq =
            s.db.db
                .query_row("SELECT max(seq) FROM turns", [], |r| r.get::<_, i64>(0))?;
        s.db.db.execute("UPDATE attention SET due=0", [])?;
        s.distribute()?;
        collect(&mut s)?;
        delivered.push((seq, rx.try_recv()?));
    }
    assert_ne!(s.db.index()?[0]["continued"], true);
    let [(a, first), (b, second)]: [_; 2] = delivered.try_into().unwrap();
    assert_eq!(s.pushed_route(&first)?, Some((room, a)));
    s.select(3);
    assert_eq!(s.pushed_route(&first)?, None);
    s.select(1);
    s.activate_alert(&json!({"ticket":second}), None)?;
    s.views
        .get_mut(&1)
        .unwrap()
        .presence
        .update(&json!({"foreground":true}));
    s.observed(room, b)?;
    assert_eq!(s.pushed_route(&second)?, None);
    assert_eq!(s.pushed_route(&first)?, Some((room, a)));
    s.activate_alert(&json!({"ticket":first}), None)?;
    s.observed(room, a)?;
    assert_eq!(s.pushed_route(&first)?, None);
    Ok(())
}

#[test]
fn offline_push_remains_unread_is_device_bound_and_disappears_after_reading() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let (tx, rx) = mpsc::channel();
    let mut s = setup(tmp.path(), move |alert| {
        assert_eq!(alert.label, "回复已完成");
        assert_eq!(alert.token.as_str(), "paired-one");
        tx.send(alert.ticket.clone()).unwrap();
        Outcome::Accepted
    })?;
    let (room, seq) = result(&mut s)?;
    s.views
        .get_mut(&1)
        .unwrap()
        .presence
        .update(&json!({"foreground":true}));
    assert!(!s.push_if_idle(Some(1))?);
    s.views
        .get_mut(&1)
        .unwrap()
        .presence
        .update(&json!({"foreground":false}));
    assert!(rx.try_recv().is_err());
    s.distribute()?;
    collect(&mut s)?;
    let ticket = rx.try_recv()?;
    assert_eq!(ticket.len(), 32);
    assert_eq!(s.pushed_route(&ticket)?, Some((room, seq)));
    s.select(3);
    assert_eq!(s.pushed_route(&ticket)?, None);
    s.select(1);
    assert_eq!(s.pushed_route(&"f".repeat(32))?, None);
    s.db.db.execute("UPDATE attention SET due=0", [])?;
    s.distribute()?;
    assert!(rx.try_recv().is_err());
    assert!(s.next_alert("other")?.is_none());
    assert_eq!(
        s.db.db.query_row(
            "SELECT count(*) FROM attention WHERE delivered IS NULL",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        1
    );
    s.activate_alert(&json!({"ticket":ticket}), None)?;
    assert_eq!(s.db.active, room);
    assert_eq!(
        s.db.db
            .query_row("SELECT count(*) FROM seen", [], |r| r.get::<_, i64>(0))?,
        0
    );
    s.views
        .get_mut(&1)
        .unwrap()
        .presence
        .update(&json!({"foreground":true}));
    s.observed(room, seq)?;
    assert!(s.pushed_route(&ticket)?.is_none());
    assert_eq!(
        s.db.db
            .query_row("SELECT count(*) FROM push_dispatch", [], |r| r
                .get::<_, i64>(0))?,
        0
    );
    Ok(())
}

#[test]
fn token_rotation_disable_revoke_and_network_failure_preserve_normal_delivery() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = setup(tmp.path(), |_| Outcome::InvalidDevice)?;
    let (_, seq) = result(&mut s)?;
    let count = |s: &Session| {
        s.db.db
            .query_row("SELECT count(*) FROM private_push.registrations", [], |r| {
                r.get::<_, i64>(0)
            })
    };
    s.distribute()?;
    s.register_push(&json!({"enabled":true,"token":"paired-new"}))?;
    collect(&mut s)?;
    assert_eq!(count(&s)?, 1);
    assert_eq!(s.next_alert("ordinary")?.unwrap()["sequence"], seq);
    s.register_push(&json!({"enabled":false}))?;
    assert_eq!(count(&s)?, 0);
    s.register_push(&json!({"enabled":true,"token":"paired-new"}))?;
    let device = s.views[&1].device.clone();
    s.toggle_peer(&device, true)?;
    assert_eq!(count(&s)?, 0);
    s.toggle_peer(&device, false)?;
    assert_eq!(count(&s)?, 0);
    Ok(())
}

#[test]
fn unconfirmed_retries_reuse_ticket_and_rechecking_read_state_suppresses_resend() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let (tx, rx) = mpsc::channel();
    let mut s = setup(tmp.path(), move |a| {
        tx.send(a.ticket.clone()).unwrap();
        Outcome::Retry
    })?;
    let (room, _) = result(&mut s)?;
    s.distribute()?;
    collect(&mut s)?;
    let ticket = rx.try_recv()?;
    s.distribute()?;
    assert!(rx.try_recv().is_err());
    s.db.db.execute("UPDATE push_dispatch SET updated=0", [])?;
    s.distribute()?;
    collect(&mut s)?;
    assert_eq!(rx.try_recv()?, ticket);
    s.db.db
        .execute("UPDATE rooms SET folder='archive' WHERE id=?", [room])?;
    s.distribute()?;
    assert!(rx.try_recv().is_err());
    assert!(s.pushed_route(&ticket)?.is_none());
    Ok(())
}

// A recently backgrounded ability can still post its own service reminder.
// The same device may instead freeze immediately after receiving the offer.
#[test]
fn online_mobile_gets_first_chance_and_only_unconfirmed_work_uses_push() -> Result<()> {
    for confirmed in [true, false] {
        let tmp = tempfile::tempdir()?;
        let (forward, broadcasts) = mpsc::channel();
        let mut s = setup(tmp.path(), move |a| {
            forward.send(a.ticket.clone()).unwrap();
            Outcome::Accepted
        })?;
        let (out, events) = mpsc::sync_channel(16);
        let v = s.views.get_mut(&1).unwrap();
        let device = v.device.clone();
        v.out = Some(out);
        v.presence.update(&json!({"background":true}));
        let (room, seq) = result(&mut s)?;
        s.distribute()?;
        let event: Value = serde_json::from_str(&events.try_recv()?)?;
        assert_eq!(event["event"], "attention");
        assert_eq!(event["target"], room);
        let message_id = event["message_id"].as_str().unwrap();
        assert_eq!(message_id.len(), 32);
        assert!(s.pushed_route(message_id)?.is_none());
        assert!(!s.push.as_ref().unwrap().busy);
        assert!(broadcasts.try_recv().is_err());
        if confirmed {
            s.delivery_ack(&device, seq)?;
        }
        s.db.db.execute("UPDATE attention SET due=0", [])?;
        s.distribute()?;
        collect(&mut s)?;
        assert!(events.try_recv().is_err());
        if confirmed {
            assert!(broadcasts.try_recv().is_err());
        } else {
            assert_eq!(broadcasts.try_recv()?, message_id);
            assert_eq!(s.pushed_route(message_id)?, Some((room, seq)));
            s.delivery_ack(&device, seq)?;
            s.distribute()?;
            assert!(broadcasts.try_recv().is_err());
        }
    }
    Ok(())
}

#[test]
fn a_lost_offer_can_move_to_another_phone_but_not_another_phones_ticket() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let (forward, broadcasts) = mpsc::channel();
    let mut s = setup(tmp.path(), move |a| {
        forward
            .send((a.token.to_string(), a.ticket.clone()))
            .unwrap();
        Outcome::Accepted
    })?;
    let (room, seq) = result(&mut s)?;
    let id = s.views[&1].device.clone();
    let first = s.next_alert(&id)?.unwrap();
    s.select(3);
    // The system moved the registration to the new pairing.
    s.register_push(&json!({"enabled":true,"token":"paired-one"}))?;
    s.db.db.execute("UPDATE attention SET due=0", [])?;
    s.distribute()?;
    collect(&mut s)?;
    let (target, ticket) = broadcasts.try_recv()?;
    assert_eq!(target, "paired-one");
    assert_ne!(first["message_id"], ticket);
    assert_eq!(s.pushed_route(&ticket)?, Some((room, seq)));
    s.select(1);
    assert_eq!(s.pushed_route(&ticket)?, None);
    Ok(())
}

#[test]
fn missed_android_delivery_does_not_keep_the_system_route_waiting_forever() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut s = setup(tmp.path(), |_| Outcome::Accepted)?;
    let (out, rx) = mpsc::sync_channel(8);
    let view = s.views.get_mut(&2).unwrap();
    view.presence.update(&json!({"background":true}));
    view.out = Some(out);
    result(&mut s)?;
    s.distribute()?;
    assert!(!rx.try_recv()?.contains("message_id"));
    assert!(!s.push.as_ref().unwrap().busy);
    s.db.db.execute("UPDATE attention SET due=0", [])?;
    s.distribute()?;
    assert!(s.push.as_ref().unwrap().busy);
    collect(&mut s)?;
    assert!(rx.try_recv().is_err());
    Ok(())
}
