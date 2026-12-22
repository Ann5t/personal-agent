use super::*;
fn seeded() -> Result<(tempfile::TempDir, Store)> {
    let tmp = tempfile::tempdir()?;
    let s = Store::open(tmp.path())?;
    discovery::authorize(&s.db, 0, true)?;
    Ok((tmp, s))
}
fn limits(now: i64, short: f64, long: f64) -> Book {
    let mut b = Book::default();
    b.begin(1, now);
    b.full(
        &json!({"ordinaryUsageAllowed":true,"accountId":"account-a",
        "rateLimits":{"limitId":"codex","spendControlReached":false,
        "primary":{"usedPercent":short,"resetsAt":now+6000,"windowDurationMins":120},
        "secondary":{"usedPercent":long,"resetsAt":now+80000,"windowDurationMins":1440}}}),
        1,
        now,
    );
    b
}
fn evidence(db: &Connection, b: &Book) -> Result<()> {
    for i in 1..=3 {
        for w in &b.windows {
            db.execute("INSERT INTO quota_samples(ticket,account,bucket,label,length,category,bytes,points,observed)
                VALUES(?,?,?,?,?,'review',8192,1,?)",params![i,b.account,w.limit,w.label,w.minutes,b.observed])?;
        }
    }
    Ok(())
}
fn enable(db: &Connection, b: &Book, now: i64) -> Result<()> {
    db.execute(
        "UPDATE quota_runtime SET book=?,beat=?,busy=0,resource_ok=1,blocked=0",
        params![b.snapshot().to_string(), now],
    )?;
    Ok(())
}

#[test]
fn ordinary_reserve_is_independent_of_concurrency_and_receipt_order() -> Result<()> {
    for batches in [vec![1; 23], vec![1, 1, 1, 20], vec![1, 1, 1, 10, 10]] {
        let (_tmp, s) = seeded()?;
        let db = &s.db;
        let at = now();
        let mut b = limits(at - 90000, 1., 1.);
        let mut next = 0;
        for batch in &batches {
            let sent = b.observed + 1;
            for _ in 0..*batch {
                next += 1;
                record(
                    db,
                    &b,
                    Call {
                        ticket: &format!("ordinary/{next}"),
                        owner: "",
                        category: "chat",
                        bytes: 512,
                        at: sent,
                    },
                    None,
                )?;
            }
            db.execute(
                "UPDATE quota_calls SET closed=?,state='spent' WHERE state='sent'",
                [sent + 2],
            )?;
            let before = b.clone();
            b.observed = sent + 36;
            for w in &mut b.windows {
                w.observed = b.observed;
                w.used += 3. * f64::from(*batch);
            }
            publish_book(db, &before, &b, b.observed, true)?;
            publish_book(db, &b, &b, b.observed, true)?;
        }
        let mut fresh = limits(at, 38., 20.);
        fresh.windows[0].reset = b.windows[0].reset + 12 * 7200;
        fresh.windows[1].reset = b.windows[1].reset + 86400;
        enable(db, &fresh, at)?;
        let estimate = assess(db, "review", 512, at)?;
        for w in &fresh.windows {
            assert_eq!(ordinary_peak(db, &fresh, w, at)?, 69., "{batches:?}");
        }
        assert_eq!(estimate.rows[0]["reserve"], 69.0);
        assert_eq!(estimate.rows[0]["reserved_for"], "peak");
        assert_eq!(
            estimate.rows[0]["samples"],
            if batches.len() == 23 { 23 } else { 3 }
        );
        assert!(!estimate.allowed, "{batches:?}");
    }
    Ok(())
}
#[test]
fn overlapping_normal_calls_debit_increments_once_without_seeding_single_call_prices() -> Result<()>
{
    let (_tmp, s) = seeded()?;
    let db = &s.db;
    let at = now() - 500;
    let mut b = limits(at, 8., 8.);
    let update = |book: &mut Book, dt: i64, used: f64| -> Result<()> {
        let old = book.clone();
        book.observed = at + dt;
        for w in &mut book.windows {
            w.used = used;
            w.observed = book.observed;
        }
        publish_book(db, &old, book, book.observed, true)
    };
    let send = |book: &Book, ticket: &str| {
        record(
            db,
            book,
            Call {
                ticket,
                category: "chat",
                bytes: 500,
                owner: "",
                at: book.observed + 1,
            },
            None,
        )
    };
    let close = |ticket: &str, t: i64| {
        db.execute(
            "UPDATE quota_calls SET closed=?,state='spent' WHERE ticket=?",
            params![at + t, ticket],
        )
    };
    let peak = |b: &Book| ordinary_peak(db, b, &b.windows[0], at + 500);
    send(&b, "one")?;
    update(&mut b, 20, 11.)?;
    send(&b, "two")?;
    close("one", 30)?;
    update(&mut b, 65, 15.)?;
    assert_eq!(peak(&b)?, 7.);
    close("two", 85)?;
    update(&mut b, 125, 18.)?;
    assert_eq!(peak(&b)?, 10.);
    assert_eq!(
        estimate(db, &b, &b.windows[0], "review", 512, at + 500)?.0,
        0
    );
    update(&mut b, 175, 25.)?;
    send(&b, "three")?;
    close("three", 180)?;
    update(&mut b, 220, 27.)?;
    assert_eq!(peak(&b)?, 12.);
    let mut other = b.clone();
    other.account = "different".into();
    assert_eq!(peak(&other)?, 0.);
    assert_eq!(ordinary_peak(db, &b, &b.windows[0], at + 32 * 86400)?, 0.);
    Ok(())
}

#[test]
fn every_window_needs_headroom_and_normal_requests_bypass_uncertain_estimates() -> Result<()> {
    let (_tmp, s) = seeded()?;
    let db = &s.db;
    let at = now();
    let b = limits(at, 4., 90.);
    enable(db, &b, at)?;
    assert!(!assess(db, "review", 130, at)?.allowed);
    observe_turn(db, 17, 130)?;
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM quota_calls WHERE mode='ordinary'",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        1
    );
    db.execute("DELETE FROM quota_calls", [])?;
    db.execute("DELETE FROM quota_holds", [])?;
    evidence(db, &b)?;
    let short = assess(db, "review", 130, at)?;
    assert!(!short.allowed);
    assert_eq!(short.rows.len(), 2);
    let b = limits(at, 2., 2.);
    enable(db, &b, at)?;
    assert!(assess(db, "review", 130, at)?.allowed);
    assert!(!assess(db, "search", 130, at)?.allowed);
    assert!(!assess(db, "review", 130, at + 6001)?.allowed);
    Ok(())
}
#[test]
fn only_one_worker_can_take_the_last_share_and_expiry_is_not_a_refund() -> Result<()> {
    let (tmp, s) = seeded()?;
    let db = &s.db;
    let at = now();
    let b = limits(at, 41., 41.);
    enable(db, &b, at)?;
    evidence(db, &b)?;
    let mut handles = vec![];
    for id in 1..=2 {
        let path = tmp.path().join("chat.sqlite3");
        handles.push(std::thread::spawn(move || -> Result<bool> {
            let db = Connection::open(path)?;
            let tx = immediate(&db)?;
            let started = reserve(&tx, &format!("t{id}"), "review", 130, "", at)?.is_some();
            tx.commit()?;
            Ok(started)
        }));
    }
    let mut started = 0;
    for h in handles {
        started += usize::from(h.join().unwrap()?);
    }
    assert_eq!(started, 1);
    let next = limits(at + 5, 1., 1.);
    assert_eq!(in_flight(db, &next, &next.windows[0])?, 100.);
    db.execute("UPDATE quota_calls SET state='unknown',closed=?", [at])?;
    assert!(!assess(db, "review", 130, at + 1)?.allowed);
    assert!(!assess(db, "review", 130, at + 5000)?.allowed);
    let mut fresh = b.clone();
    fresh.observed = at + 65;
    for w in &mut fresh.windows {
        w.observed = fresh.observed
    }
    reconcile(db, &fresh, at + 65)?;
    enable(db, &fresh, at + 65)?;
    assert!(assess(db, "review", 130, at + 65)?.allowed);
    Ok(())
}
#[test]
fn user_work_and_spending_elsewhere_interrupt_idle_admission() -> Result<()> {
    let (_tmp, mut s) = seeded()?;
    let at = now();
    let b = limits(at, 1., 2.);
    enable(&s.db, &b, at)?;
    evidence(&s.db, &b)?;
    let seq = s.begin("urgent", "我现在要做的事")?;
    assert!(!assess(&s.db, "review", 120, at)?.allowed);
    s.finish(seq, "好的", "complete")?;
    let newer = limits(at, 11., 12.);
    publish_book(&s.db, &b, &newer, at, true)?;
    assert!(!assess(&s.db, "review", 120, at)?.allowed);
    Ok(())
}

#[test]
fn method_review_cannot_spend_main_allowance_or_claim_after_withdrawal() -> Result<()> {
    use crate::methods::impact::{Packet, samples};
    let (_tmp, s, _) = samples()?;
    let db = &s.db;
    let at = now();
    let packet = Packet::next(db, 1)?.context("actual usage")?;
    let size = packet.data.to_string().len() + 2048;
    let rev: i64 = db.query_row("SELECT revision FROM follows WHERE project=1", [], |r| {
        r.get(0)
    })?;
    let mut command = std::process::Command::new("not-executed");
    let _guard = Review::open(db, 1, rev, 0, &mut command)?;
    let key = command
        .get_envs()
        .next()
        .unwrap()
        .1
        .unwrap()
        .to_str()
        .unwrap();
    let request = json!({"quota":"claim","kind":"review","size":size,"method_review":packet.stamp});
    let claim = || worker::claim(db, key, 1, &request, |_| true);
    assert!(claim()?["lease"].is_null());
    let low = limits(at, 10., 98.);
    enable(db, &low, at)?;
    evidence(db, &low)?;
    assert!(claim()?["lease"].is_null());
    enable(db, &limits(at, 10., 10.), at)?;
    db.execute("UPDATE quota_runtime SET busy=1", [])?;
    assert!(claim()?["lease"].is_null());
    db.execute("UPDATE quota_runtime SET busy=0", [])?;
    db.execute("UPDATE devices SET revoked=1", [])?;
    assert!(claim()?["lease"].is_null());
    db.execute("UPDATE devices SET revoked=0", [])?;
    assert!(claim()?["lease"].is_string());
    assert_eq!(
        db.query_row("SELECT group_concat(mode) FROM quota_calls", [], |r| r
            .get::<_, String>(
            0
        ))?,
        "spare"
    );
    Ok(())
}
#[test]
fn credential_only_works_for_the_current_scope_and_exit_keeps_unconfirmed_charges() -> Result<()> {
    let (_tmp, s) = seeded()?;
    let at = now();
    let db = &s.db;
    let b = limits(at, 10., 10.);
    enable(db, &b, at)?;
    evidence(db, &b)?;
    let mut command = std::process::Command::new("not-executed");
    let guard = Review::open(db, 0, 1, 0, &mut command)?;
    let key = command
        .get_envs()
        .find(|e| e.0 == "PA_REVIEW_TICKET")
        .unwrap()
        .1
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    let req = json!({"quota":"claim","size":200,"kind":"review"});
    assert!(worker::claim(db, "foreign", 0, &req, |_| true).is_err());
    assert!(worker::claim(db, &key, 3, &req, |_| true).is_err());
    assert!(worker::claim(db, &key, 0, &req, |_| false)?["lease"].is_null());
    let first = worker::claim(db, &key, 0, &req, |_| true)?["lease"].clone();
    assert!(first.is_string());
    assert!(worker::claim(db, &key, 0, &req, |_| true)?["lease"].is_null());
    let receipt = json!({"quota":"finish","lease":first,"state":"spent","usage":{"output_tokens":7,"text":"private"}});
    assert_eq!(worker::claim(db, &key, 0, &receipt, |_| true)?["ok"], true);
    assert_eq!(worker::claim(db, &key, 0, &receipt, |_| true)?["ok"], false);
    assert!(worker::claim(db, &key, 0, &req, |_| true)?["lease"].is_string());
    drop(guard);
    assert!(worker::claim(db, &key, 0, &req, |_| true).is_err());
    assert_eq!(in_flight(db, &b, &b.windows[0])?, 6.);
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM quota_calls WHERE state='unknown'",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        1
    );
    assert_eq!(
        db.query_row(
            "SELECT usage FROM quota_calls WHERE state='spent'",
            [],
            |r| r.get::<_, String>(0)
        )?,
        r#"{"output_tokens":7}"#
    );
    let _guard = Review::open(db, 0, 1, 0, &mut command)?;
    let key = command
        .get_envs()
        .next()
        .unwrap()
        .1
        .unwrap()
        .to_str()
        .unwrap();
    discovery::authorize(db, 0, false)?;
    discovery::authorize(db, 0, true)?;
    assert!(worker::claim(db, key, 0, &req, |_| true)?["lease"].is_null());
    Ok(())
}
#[test]
fn no_new_permission_or_private_id_from_stale_settings_and_no_phantom_first_check() -> Result<()> {
    let (_tmp, s) = seeded()?;
    let db = &s.db;
    let v = details(db)?;
    assert_eq!(v["projects"]["0"], "还没查，余量待确认");
    let at = now();
    let b = limits(at, 4., 26.);
    publish_book(db, &Book::default(), &b, at, true)?;
    enable(db, &b, at)?;
    let v = details(db)?;
    assert!(!v.to_string().contains("account-a"));
    assert!(!v.to_string().contains(&b.account));
    let change = json!({"floor":90,"revision":0,"scope":v["scope"]});
    assert!(preference(db, &change)?);
    assert!(!preference(db, &change)?);
    assert_eq!(details(db)?["floor"], 90);
    let mut newer = b.clone();
    newer.account = "f".repeat(64);
    publish_book(db, &b, &newer, at, true)?;
    assert!(!preference(db, &change)?);
    assert_eq!(details(db)?["floor"], FLOOR);
    db.execute("INSERT INTO exploration VALUES(0,NULL,'1','[]')", [])?;
    assert_eq!(details(db)?["projects"]["0"], "已查过，暂无新发现");
    Ok(())
}

#[test]
fn monitor_rejects_a_late_account_reply_and_never_confuses_turns_with_snapshots() -> Result<()> {
    let (_tmp, store) = seeded()?;
    let mut s = Session::new(store, std::sync::mpsc::channel().1);
    s.online = true;
    s.budget = Monitor::connected();
    s.budget_tick(false)?;
    assert_eq!(s.seq, 1);
    let at = now();
    let raw = json!({"accountId":"one","ordinaryUsageAllowed":true,"rateLimitsByLimitId":{
        "codex":{"limitId":"codex","primary":{"windowDurationMins":180,"usedPercent":21,"resetsAt":at+500},
        "secondary":null,"spendControlReached":false}}});
    assert!(!s.budget_event(&json!({"id":2,"result":{"turn":{"id":"t"}}}))?);
    assert!(s.budget_event(&json!({"id":1,"result":raw}))?);
    let b = current(&s.db.db)?;
    assert!(b.eligible(now(), AGE).is_ok());
    s.budget_event(
        &json!({"method":"account/rateLimits/updated","params":{"rateLimits":{
        "limitId":"codex","primary":{"usedPercent":35}}}}),
    )?;
    assert_eq!(current(&s.db.db)?.windows[0].used, 35.);
    s.budget_event(&json!({"method":"account/updated","params":{}}))?;
    assert!(!s.budget_event(&json!({"id":1,"result":raw}))?);
    assert!(current(&s.db.db)?.eligible(now(), AGE).is_err());
    Ok(())
}

#[test]
fn observed_cost_requires_a_later_confirmation_for_each_separate_ordinary_call() -> Result<()> {
    let (_tmp, mut s) = seeded()?;
    let at = now() - 180;
    let mut b = limits(at, 1., 1.);
    for i in 1..=3 {
        let t = at + i * 50;
        let seq = s.begin("ordinary-thread", "做一次有明确范围的核对")?;
        let ticket = format!("turn/{seq}");
        record(
            &s.db,
            &b,
            Call {
                ticket: &ticket,
                owner: "",
                category: "chat",
                bytes: 512,
                at: t,
            },
            None,
        )?;
        s.finish(seq, "已核对", "complete")?;
        s.db.execute(
            "UPDATE quota_calls SET closed=? WHERE ticket=?",
            params![t + 1, ticket],
        )?;
        let old = b.clone();
        b.observed = t + 35;
        for w in &mut b.windows {
            w.observed = b.observed;
            w.used += 1.
        }
        reconcile(&s.db, &old, t + 34)?;
        assert_eq!(in_flight(&s.db, &old, &old.windows[0])?, 100.);
        publish_book(&s.db, &old, &b, t + 35, true)?;
        assert_eq!(in_flight(&s.db, &b, &b.windows[0])?, 0.);
        assert_eq!(
            estimate(&s.db, &b, &b.windows[0], "review", 128, t + 35)?.0,
            i
        );
    }
    enable(&s.db, &b, b.observed)?;
    assert!(assess(&s.db, "review", 128, b.observed)?.allowed);
    assert!(!assess(&s.db, "review", 12000, b.observed)?.allowed);
    assert!(!assess(&s.db, "search", 128, b.observed)?.allowed);
    Ok(())
}

#[test]
fn continuation_charges_the_same_check_and_cannot_pass_a_changed_window_or_busy_account()
-> Result<()> {
    let (_tmp, s) = seeded()?;
    let db = &s.db;
    let at = now();
    let b = limits(at, 1., 1.);
    enable(db, &b, at)?;
    evidence(db, &b)?;
    let tx = immediate(db)?;
    assert!(reserve(&tx, "check/7", "review", 250, "", at)?.is_some());
    tx.commit()?;
    let charges = || -> Result<Vec<(i64, f64)>> {
        Ok(db.prepare("SELECT bytes,points FROM quota_calls JOIN quota_holds USING(ticket) WHERE ticket='check/7' ORDER BY label")?
            .query_map([],|r|Ok((r.get(0)?,r.get(1)?)))?.collect::<rusqlite::Result<_>>()?)
    };
    let more = |size| -> Result<()> {
        let tx = immediate(db)?;
        extend_check(&tx, 7, size, true)?;
        tx.commit()?;
        Ok(())
    };
    assert_eq!(charges()?, vec![(250, 3.); 2]);
    more(6000)?;
    assert_eq!(charges()?, vec![(6000, 6.); 2]);
    assert!(more(45000).is_err());
    db.execute("UPDATE quota_runtime SET busy=1", [])?;
    assert!(more(6100).is_err());
    let mut missing = b.clone();
    missing.windows.pop();
    enable(db, &missing, at)?;
    assert!(more(6150).is_err());
    enable(db, &limits(at + 1, 2., 2.), at)?;
    assert!(more(6200).is_err());
    assert_eq!(charges()?, vec![(6000, 6.); 2]);
    let tx = immediate(db)?;
    extend_check(&tx, 8, 45000, false)?;
    Ok(())
}

#[test]
fn resumable_review_keeps_only_matching_private_pages_across_a_restart() -> Result<()> {
    let (d, s) = seeded()?;
    let t = now();
    let book = limits(t, 10., 10.);
    let page = "a".repeat(64);
    let req = json!({"quota":"claim","size":100,"kind":"review","page":page});
    let open = |db: &Connection, key: &str| -> Result<()> {
        db.execute(
            "INSERT INTO quota_workers(key,project,rev,asset) VALUES(?,0,1,0)",
            [key],
        )?;
        Ok(())
    };
    enable(&s.db, &book, t)?;
    evidence(&s.db, &book)?;
    open(&s.db, "first")?;
    let issued = worker::claim(&s.db, "first", 0, &req, |_| true)?;
    assert!(issued["lease"].is_string());
    let receipt = json!({"quota":"finish","lease":issued["lease"],"state":"spent","page":page,"decision":{"ids":[1]}});
    assert_eq!(
        worker::claim(&s.db, "first", 0, &receipt, |_| true)?["ok"],
        true
    );
    drop(s);
    let s = Store::open(d.path())?;
    let db = &s.db;
    enable(db, &book, t)?;
    open(db, "new")?;
    assert_eq!(
        worker::claim(db, "new", 0, &req, |_| true)?["resume"],
        json!({"ids":[1]})
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM quota_calls", [], |r| r
            .get::<_, i64>(0))?,
        1
    );
    let mut different = req.clone();
    different["page"] = "b".repeat(64).into();
    assert!(worker::claim(db, "new", 0, &different, |_| false)?["resume"].is_null());
    let mut other = book.clone();
    other.account = "changed".into();
    enable(db, &other, t)?;
    open(db, "different")?;
    assert!(worker::claim(db, "different", 0, &req, |_| false)?["resume"].is_null());
    enable(db, &book, t)?;
    discovery::authorize(db, 0, false)?;
    assert_eq!(
        db.query_row("SELECT count(*) FROM review_progress", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    assert!(worker::claim(db, "new", 0, &req, |_| true)?["resume"].is_null());
    Ok(())
}

#[test]
fn long_pending_check_reports_its_own_sample_band_and_a_paused_batch_skips_work() -> Result<()> {
    let (_d, s) = seeded()?;
    let db = &s.db;
    let t = now();
    let book = limits(t, 10., 10.);
    enable(db, &book, t)?;
    evidence(db, &book)?;
    db.execute("UPDATE quota_samples SET bytes=1000", [])?;
    db.execute("INSERT INTO devices VALUES('worker','desktop',0,0)", [])?;
    let room = discovery::deliver(db, 0, "large", "检查", "大任务")?.unwrap();
    db.execute("UPDATE work_items SET watching=1,watcher='worker'", [])?;
    db.execute(
        "INSERT INTO work_steps(item,device,scope,source_revision,mode,state,basis)
                SELECT id,'worker','核对',revision,'spare','queued',source FROM work_items",
        [],
    )?;
    assert_eq!(details(db)?["ready"], true);
    let mut batch = Batch {
        forecast: Forecast::snapshot(db, t, false)?.unwrap(),
        decisions: Default::default(),
    };
    assert!(!batch.ready(db, 1, 9000)?);
    assert!(!batch.ready(db, 1, 9100)?);
    assert_eq!(batch.decisions.len(), 1);
    let v = details(db)?;
    assert_eq!(v["ready"], false);
    assert_eq!(v["check_bytes"], 9100);
    assert_eq!(v["windows"][0]["samples"], 0);
    assert!(v["windows"][0]["free"].is_null());
    let state = crate::work::status(db, room)?;
    let label = state["label"].as_str().unwrap();
    assert!(
        label.contains(COLD) && label.contains("自动核对") && !label.contains("字节"),
        "{label}"
    );
    db.execute("UPDATE quota_runtime SET busy=1", [])?;
    assert!(Batch::open(db)?.is_none());
    Ok(())
}
