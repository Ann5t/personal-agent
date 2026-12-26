use super::*;
use crate::Store;

fn fixture() -> Result<(tempfile::TempDir, Store)> {
    let root = tempfile::tempdir()?;
    let mut s = Store::open(root.path())?;
    s.db.execute(
        "INSERT INTO devices VALUES('desk','desktop',0,0),('phone','phone',0,0)",
        [],
    )?;
    s.device = "desk".into();
    s.project_select(-1, "支架试验")?;
    s.db.execute(
        "INSERT INTO assets(id,project,name,bytes,kind) VALUES(1,1,'部件图.step',2,'binary')",
        [],
    )?;
    Ok((root, s))
}
fn message(s: &mut Store, room: i64, prompt: &str) -> Result<i64> {
    s.active = room;
    let session = if room == 0 {
        uuid::Uuid::new_v4().to_string()
    } else {
        s.db.query_row("SELECT remote FROM rooms WHERE id=?", [room], |r| r.get(0))?
    };
    let t = s.begin(&session, prompt)?;
    s.finish(t, "收到", "complete")?;
    Ok(t)
}
fn prepare(s: &mut Store, name: &str, day: &str, now: bool) -> Result<i64> {
    s.active = 0;
    let action = if now { "现在就" } else { "" };
    let ask = format!(
        "请帮我{action}用自有3D打印机制作{name}2件，材料 PLA，公差 0.2 mm，最晚 {day} 到货。"
    );
    let t = s.begin(name, &ask)?;
    let plan = format!("用我的3D打印机制作{name}");
    let option = json!({"name":"原设备","devices":plan,"effect":plan,"time":"5天","money":"待核算","allowance":"本地","risk":"延迟","undo":"可撤回","human":"收货"});
    let mut b = option.clone();
    b["name"] = json!("代打");
    b["devices"] = json!("外协");
    b["effect"] = json!("询价");
    let q = json!({"action":"compare","goal":name,"facts":"现有图纸","principle":"验证装配","assumptions":"设备可用",
        "options":[option,b],"judgement":plan,"missing":"公差","trial":"试装","stop":"不符合时停止",
        "fabrication":{"part":name,"step":plan,"tool":"3D打印机","quote":ask,"drawing":1,"material":"PLA",
        "quantity":2,"tolerance":"0.2 mm","day":day,"makeDays":3,"shipDays":2}});
    let out = call(&s.db, s.active, t, &q)?;
    assert_eq!(out, call(&s.db, s.active, t, &q)?);
    s.finish(t, "已准备", "complete")?;
    Ok(out["id"].as_i64().unwrap())
}
fn equipment_fact(s: &mut Store, line: &str, previous: i64) -> Result<i64> {
    s.active = 0;
    let turn = s.begin(
        &uuid::Uuid::new_v4().to_string(),
        &format!("{line}这个项目的私人细节。"),
    )?;
    let mut ep = crate::personal::Episode::new(line);
    if previous > 0 {
        ep.call(
            &s.db,
            s.active,
            turn,
            &json!({"action":"search","query":"打印机","cursor":0}),
        )?;
    }
    ep.call(&s.db,s.active,turn,&json!({"action":"remember","quote":line,"topic":"打印机","kind":"fact","replaces":previous}))?;
    let tx = s.db.unchecked_transaction()?;
    s.finish(turn, "旧回答不可沿用", "complete")?;
    ep.commit(&tx, turn)?;
    tx.commit()?;
    Ok(turn)
}

#[test]
fn daily_personal_correction_updates_a_running_build() -> Result<()> {
    let (_tmp, mut s) = fixture()?;
    let today = now(&s.db)?;
    let due = date(&s.db, today + 60 * 86400)?;
    equipment_fact(&mut s, "我有一台3D打印机。", 0)?;
    let active = prepare(&mut s, "支架甲", &due, true)?;
    let later = prepare(&mut s, "支架乙", &due, false)?;
    let corrected = equipment_fact(&mut s, "我那台打印机卖了。", 1)?;
    tick(&s.db, today)?;
    let state = |id| {
        s.db.query_row(
            "SELECT state,source FROM build_steps WHERE note=?",
            [id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?)),
        )
    };
    assert_eq!(state(active)?, ("source".into(), Some(corrected)));
    assert_eq!(state(later)?, ("later".into(), Some(corrected)));
    assert!(s.db.query_row(
        "SELECT EXISTS(SELECT 1 FROM stale_personal WHERE turn=?)",
        [corrected],
        |r| r.get::<_, bool>(0)
    )?);
    assert_eq!(related(&s.db, s.active)?.len(), 2);
    let why = shown(&s, active)?;
    assert!(why["basis"].as_str().unwrap().contains("我那台打印机卖了"));
    assert!(!why.to_string().contains("私人细节"));
    assert!(!why.to_string().contains("旧回答"));
    assert!(!s.db.query_row(
        "SELECT EXISTS(SELECT 1 FROM build_inputs WHERE seq=?)",
        [corrected],
        |r| r.get::<_, bool>(0)
    )?);
    let future = prepare(&mut s, "后续支架", &due, true)?;
    assert_eq!(shown(&s, future)?["change"], corrected);
    assert!(!s.db.query_row(
        "SELECT EXISTS(SELECT 1 FROM public_checks WHERE state!='pending' OR sent IS NOT NULL)",
        [],
        |r| r.get::<_, bool>(0)
    )?);
    s.project_select(-1, "无关课程")?;
    let elsewhere = equipment_fact(&mut s, "我现在有打印机了。", 2)?;
    tick(&s.db, today)?;
    assert_ne!(shown(&s, active)?["change"], elsewhere);
    assert_eq!(shown(&s, active)?["state"], "planned");
    assert!(related(&s.db, s.active)?.is_empty());
    assert!(!s.db.query_row(
        "SELECT EXISTS(SELECT 1 FROM build_steps WHERE source IS NOT NULL)",
        [],
        |r| r.get::<_, bool>(0)
    )?);
    Ok(())
}

#[test]
fn planned_and_active_dependencies_follow_their_own_clocks() -> Result<()> {
    let (_tmp, mut s) = fixture()?;
    let today = now(&s.db)?;
    let due = date(&s.db, today + 60 * 86400)?;
    let a = prepare(&mut s, "支架甲", &due, true)?;
    let b = prepare(&mut s, "支架乙", &due, false)?;
    let c = prepare(&mut s, "支架丙", &due, true)?;
    owner(
        &s.db,
        3,
        1,
        "desk",
        &json!({"id":c,"revision":1,"cmd":"finish"}),
    )?;
    message(&mut s, 0, "我现在没有打印机了")?;
    tick(&s.db, today)?;
    let state = |n| {
        s.db.query_row("SELECT state FROM build_steps WHERE note=?", [n], |r| {
            r.get::<_, String>(0)
        })
    };
    assert_eq!(state(a)?, "source");
    assert_eq!(state(b)?, "later");
    assert_eq!(state(c)?, "done");
    assert_eq!(related(&s.db, s.active)?.len(), 2);
    tick(&s.db, today + 54 * 86400)?;
    assert_eq!(state(b)?, "later");
    tick(&s.db, today + 55 * 86400)?;
    assert_eq!(state(b)?, "source");
    assert_eq!(state(c)?, "done");
    Ok(())
}

fn quote(s: &mut Store, room: i64, ids: &[i64], vendor: &str, original: &str) -> Result<Value> {
    s.active = room;
    let session =
        s.db.query_row("SELECT remote FROM rooms WHERE id=?", [room], |r| {
            r.get::<_, String>(0)
        })?;
    let t = s.begin(&session, original)?;
    let result = call(
        &s.db,
        room,
        t,
        &json!({"action":"quote","offer":{"plans":ids,"supplier":vendor,"quote":original}}),
    );
    s.finish(t, "收到了报价", "complete")?;
    result
}
fn shown(s: &Store, id: i64) -> Result<Value> {
    let r = get(&s.db, id)?.context("not visible")?;
    let mut value = json!({"id":r.note});
    attach(&s.db, &mut value)?;
    Ok(value["build"].take())
}
#[test]
fn restored_plans_remain_visible_but_only_a_current_owner_can_restart() -> Result<()> {
    let (_tmp, mut s) = fixture()?;
    let day = date(&s.db, now(&s.db)? + 86400 * 10)?;
    let a = prepare(&mut s, "保留支架", &day, true)?;
    let b = prepare(&mut s, "撤回支架", &day, true)?;
    s.db.execute_batch(
        "UPDATE build_steps SET mode='paused',device='',rev=rev+1;
        UPDATE turn_senders SET device=CASE WHEN turn=1 THEN '' ELSE 'withdrawn' END;
        DELETE FROM devices WHERE id='desk';",
    )?;
    assert_eq!(shown(&s, a)?["mode"], "paused");
    assert!(get(&s.db, b)?.is_none());
    let restart = json!({"id":a,"revision":2,"cmd":"start"});
    assert!(owner(&s.db, 1, 1, "desk", &restart).is_err());
    owner(&s.db, 1, 1, "phone", &restart)?;
    assert_eq!(shown(&s, a)?["mode"], "active");
    assert!(get(&s.db, b)?.is_none());
    Ok(())
}
#[test]
fn landed_costs_require_one_delivery_that_meets_every_deadline() -> Result<()> {
    for delayed in [false, true] {
        let (_tmp, mut s) = fixture()?;
        let start = now(&s.db)?;
        let near = date(&s.db, start + 6 * 86400)?;
        let far = date(&s.db, start + 20 * 86400)?;
        let mut ids = vec![];
        for name in ["支架甲", "支架乙", "支架丙"] {
            ids.push(prepare(
                &mut s,
                name,
                if name == "支架甲" { &near } else { &far },
                true,
            )?)
        }
        message(&mut s, 0, "我没有打印机了")?;
        tick(&s.db, start)?;
        for (id, name) in ids.iter().zip(["支架甲", "支架乙", "支架丙"]) {
            let statement = format!("蓝厂 正式报价 {name}2件 加工费23.25元 运费5.20元 {near}到货");
            let q = quote(&mut s, *id, &[*id], "蓝厂", &statement)?;
            assert_eq!(q["verifiedFields"]["cost"], 2845);
            assert_eq!(q["sent"], false)
        }
        let when = if delayed { &far } else { &near };
        quote(
            &mut s,
            1,
            &ids,
            "合厂",
            &format!("合厂 支架甲2件、支架乙2件、支架丙2件 合单 到手价75元 {when}到货"),
        )?;
        quote(
            &mut s,
            1,
            &[1],
            "图厂",
            "图厂 支架甲2件 要上传图纸后才能报价",
        )?;
        quote(
            &mut s,
            1,
            &[1],
            "慢厂",
            &format!("慢厂 支架甲2件 到手价5元 {far}到货"),
        )?;
        quote(
            &mut s,
            1,
            &[1],
            "杂厂",
            &format!("杂厂 支架甲2件 加工费1元 运费另计 {near}到货"),
        )?;
        let v = shown(&s, 1)?;
        let view = v.to_string();
        let comparison = v["comparison"].as_str().unwrap();
        assert!(
            view.contains("需要发图询价") && view.contains("到货太晚") && view.contains("未发图")
        );
        assert!(
            !comparison.contains("图厂")
                && !comparison.contains("慢厂")
                && !comparison.contains("杂厂")
        );
        assert!(
            v["inquiry"]
                .as_str()
                .is_some_and(|v| !v.contains("部件图") && v.contains("0.2 mm"))
        );
        assert_eq!(
            comparison.contains("合单少 10.35 元"),
            !delayed,
            "{comparison}"
        );
        assert_eq!(comparison.contains("分单 85.35 元"), !delayed);
        assert_eq!(comparison.contains("合厂"), !delayed);
        assert_eq!(
            shown(&s, 2)?["comparison"]
                .as_str()
                .unwrap()
                .contains("合厂"),
            !delayed
        );
        assert_eq!(
            s.db.query_row(
                "SELECT count(*) FROM public_checks WHERE sent IS NOT NULL",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            0
        );
        s.db.execute("INSERT INTO local_context VALUES(1)", [])?;
        assert!(!shown(&s, 2)?.to_string().contains("合厂"));
    }
    Ok(())
}

#[test]
fn missing_tools_must_be_first_person_facts_not_examples_or_incidental_mentions() -> Result<()> {
    let (_d, mut s) = fixture()?;
    let d = now(&s.db)?;
    let day = date(&s.db, d + 4 * 86400)?;
    let a = prepare(&mut s, "夹具甲", &day, true)?;
    for prompt in [
        "如果我没有打印机了呢？",
        "我同学没有打印机了",
        "要是我那台打印机卖了呢？",
        "同学那台打印机卖了。",
        "我那台打印机的耗材卖了。",
        "我没有打印机的耗材",
        "我没有激光打印机",
        "我没说我没有打印机",
        "引用“我没有打印机了”",
        "我不是没有打印机",
        "以前说的是 HUD，不是打印机",
    ] {
        message(&mut s, 0, prompt)?;
        tick(&s.db, d)?;
        assert_eq!(shown(&s, a)?["state"], "planned", "{prompt}")
    }
    let changed = message(&mut s, 0, "我没有3D打印机了。")?;
    tick(&s.db, d)?;
    let state = shown(&s, a)?;
    assert_eq!(state["state"], "source");
    assert_eq!(state["change"], changed);
    s.db.execute("INSERT INTO stale_personal VALUES(?)", [changed])?;
    assert_eq!(shown(&s, a)?["state"], "planned");
    message(&mut s, 0, "打印机坏了。")?;
    assert_eq!(shown(&s, a)?["state"], "source");
    message(&mut s, 0, "我的打印机修好了。")?;
    assert_eq!(shown(&s, a)?["state"], "available");
    assert!(shown(&s, a)?["inquiry"].is_null());
    Ok(())
}

#[test]
fn changed_drawings_revocation_and_stale_phone_actions_never_authorize_work() -> Result<()> {
    let (_tmp, mut s) = fixture()?;
    let d = now(&s.db)?;
    let day = date(&s.db, d + 3 * 86400)?;
    let a = prepare(&mut s, "支架甲", &day, true)?;
    message(&mut s, 0, "手头没有打印机")?;
    tick(&s.db, d)?;
    let valid = format!("蓝厂 支架甲2件 加工费12元 包邮 {day}送达");
    assert!(quote(&mut s, 1, &[a], "蓝厂", &valid.replace("2件", "12件")).is_err());
    quote(&mut s, 1, &[a], "蓝厂", &valid)?;
    let proposed = shown(&s, 1)?;
    assert!(
        proposed["comparison"]
            .as_str()
            .unwrap()
            .contains("12.00 元")
    );
    let snapshot = |cmd: &str| json!({"id":a,"revision":proposed["revision"],"cmd":cmd});
    owner(&s.db, 1, 1, "desk", &snapshot("pause"))?;
    assert!(owner(&s.db, 1, 1, "phone", &snapshot("finish")).is_err());
    assert!(shown(&s, 1)?["offers"].is_null());
    owner(
        &s.db,
        1,
        1,
        "desk",
        &json!({"cmd":"start","id":a,"revision":2}),
    )?;
    assert!(!shown(&s, 1)?.to_string().contains("12.00 元"));
    s.db.execute(
        "INSERT INTO assets(id,project,name,bytes,kind) VALUES(2,1,'部件图.step',6,'binary')",
        [],
    )?;
    assert_eq!(shown(&s, 1)?["state"], "drawing");
    assert!(quote(&mut s, 1, &[a], "蓝厂", &valid).is_err());
    s.db.execute("UPDATE devices SET revoked=1 WHERE id='desk'", [])?;
    assert!(get(&s.db, a)?.is_none());
    Ok(())
}

#[test]
fn public_estimates_require_matching_lines_and_closed_cases_keep_their_receipts() -> Result<()> {
    let (_root, mut s) = fixture()?;
    let t = now(&s.db)?;
    let day = date(&s.db, t + 7 * 86400)?;
    let late = date(&s.db, t + 8 * 86400)?;
    let a = prepare(&mut s, "支架甲", &day, true)?;
    message(&mut s, 0, "我现在没有打印机了")?;
    tick(&s.db, t)?;
    let data = json!({"results":[
        {"title":"可核价","url":"https://shop.example.org/catalog","content":format!("支架甲2件 加工费28.5元 运费5元 {day}送达")},
        {"title":"便宜但迟到","url":"https://late.example.org/price","content":format!("支架甲2件 加工费3元 包邮 {late}送达")},
        {"title":"先发图","url":"https://file.example.org/price","content":format!("支架甲2件 先发图 加工费2元 包邮 {day}送达")},
        {"title":"其他规格","url":"https://low.example.org/price","content":format!("支架甲12件 加工费1元 包邮 {day}送达")},
        {"title":"不可信","url":"javascript:alert(1)","content":"支架甲2件 加工费1元 包邮"}
    ]});
    let receipt = gateway::sources("web", &data)?;
    s.db.execute("INSERT INTO public_checks(project,room,turn,origin,scope,provider,term,address,reason,token,state,device,sent,receipt,response)
       VALUES(1,1,1,'chat',0,'web','代打印','https://search.example.org','询价','public-test','done','phone',unixepoch(),unixepoch(),?)",[json!(receipt).to_string()])?;
    let check = s.db.last_insert_rowid();
    s.db.execute(
        "UPDATE build_steps SET dirty=1,lookup=? WHERE note=?",
        [check, a],
    )?;
    s.db.execute(
        "INSERT INTO build_queries SELECT lookup,note,stamp FROM build_steps WHERE note=?",
        [a],
    )?;
    tick(&s.db, t)?;
    let shown1 = shown(&s, a)?;
    assert_eq!(shown1["offers"].as_array().unwrap().len(), 3, "{shown1}");
    assert_eq!(
        shown1["offers"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|q| q["available"] == true)
            .count(),
        1
    );
    assert!(shown1["comparison"].as_str().unwrap().contains("33.50 元"));
    assert!(
        shown1["offers"].to_string().contains("到货太晚")
            && shown1["offers"].to_string().contains("需要发图")
    );
    assert_eq!(shown1["ordered"], false);
    owner(
        &s.db,
        1,
        1,
        "desk",
        &json!({"id":a,"cmd":"finish","revision":1}),
    )?;
    let history = shown(&s, a)?;
    assert_eq!(history["state"], "done");
    assert!(
        history["offers"].is_null()
            && history["checklist"]
                .to_string()
                .contains("shop.example.org")
    );
    message(&mut s, 2, "我买了3D打印机，现在可以用了。")?;
    tick(&s.db, t)?;
    assert_eq!(history, shown(&s, a)?);
    s.db.execute("UPDATE devices SET revoked=1 WHERE id='phone'", [])?;
    assert!(!shown(&s, a)?.to_string().contains("shop.example.org"));
    Ok(())
}
#[test]
fn approval_rechecks_the_device_even_before_the_next_tick() -> Result<()> {
    let (_root, mut s) = fixture()?;
    let t = now(&s.db)?;
    let day = date(&s.db, t + 7 * 86400)?;
    let a = prepare(&mut s, "支架甲", &day, true)?;
    message(&mut s, 0, "手头没有打印机")?;
    tick(&s.db, t)?;
    let check = lookup::suggest(
        &s.db,
        lookup::Suggestion {
            room: 1,
            turn: 1,
            watch: None,
            provider: "github",
            term: "3D printing",
            reason: "公开查证",
        },
    )?["id"]
        .as_i64()
        .unwrap();
    s.db.execute("UPDATE build_steps SET lookup=? WHERE note=?", [check, a])?;
    s.db.execute(
        "INSERT INTO build_queries SELECT lookup,note,stamp FROM build_steps WHERE note=?",
        [a],
    )?;
    let request=s.db.query_row("SELECT token,address FROM public_checks WHERE id=?",[check],|r|Ok(json!({"action":"allow","id":check,"token":r.get::<_,String>(0)?,"address":r.get::<_,String>(1)?})))?;
    let job = lookup::authorize(&s.db, 1, 1, "desk", &request)?;
    message(&mut s, 2, "我买了3D打印机，现在可以用了。")?;
    assert!(!signals::lookup_active(&s.db, check)?);
    lookup::run(&s.db, job, |_| panic!("must not send"))?;
    assert!(s.db.query_row(
        "SELECT state='withdrawn' AND sent IS NULL FROM public_checks WHERE id=?",
        [check],
        |r| r.get::<_, bool>(0)
    )?);
    let rooms = tick(&s.db, t)?;
    assert!(rooms.contains(&1) && rooms.contains(&2));
    assert_eq!(shown(&s, a)?["state"], "available");
    assert!(related(&s.db, 2)?.is_empty());
    Ok(())
}

#[test]
fn missing_tool_holds_dependent_work_only_and_stops_are_observed() -> Result<()> {
    let (_root, mut s) = fixture()?;
    let t = now(&s.db)?;
    let day = date(&s.db, t + 7 * 86400)?;
    let a = prepare(&mut s, "支架甲", &day, true)?;
    let consumer = message(&mut s, 0, "按上一份方案继续加工")?;
    s.db.execute(
        "INSERT OR IGNORE INTO prior_reads(turn,source) VALUES(?,1)",
        [consumer],
    )?;
    let other = message(&mut s, 0, "整理课程作业")?;
    message(&mut s, 0, "手头没有打印机")?;
    tick(&s.db, t)?;
    assert!(!crate::changes::allowed(&s.db, consumer, false)?);
    assert!(crate::changes::allowed(&s.db, other, false)?);
    // An unrelated external effect still needs the usual critical review.
    assert!(!crate::changes::allowed(&s.db, other, true)?);
    message(&mut s, 1, "先停一下")?;
    tick(&s.db, t)?;
    assert_eq!(shown(&s, a)?["state"], "stopped");
    assert_eq!(
        s.db.query_row("SELECT state FROM build_steps WHERE note=?", [a], |r| {
            r.get::<_, String>(0)
        })?,
        "stopped"
    );
    Ok(())
}

#[test]
fn only_the_reviewed_page_and_only_until_the_equipment_changes() -> Result<()> {
    // Isolate the provider setting from parallel tests. The transport itself
    // is an in-process fixture, including the test for the second page.
    if std::env::var_os("PA_MOCK_QUOTE_PROVIDER").is_none() {
        let output=std::process::Command::new(std::env::current_exe()?)
            .env("PA_MOCK_QUOTE_PROVIDER","yes")
            .env("PA_SEARXNG_ORIGIN","https://search.example.org")
            .args(["--exact","routes::supply::tests::only_the_reviewed_page_and_only_until_the_equipment_changes","--nocapture"])
            .output()?;
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return Ok(());
    }
    let (_root, mut s) = fixture()?;
    let t = now(&s.db)?;
    let day = date(&s.db, t + 7 * 86400)?;
    let a = prepare(&mut s, "支架私密甲", &day, true)?;
    message(&mut s, 0, "手头没有打印机")?;
    tick(&s.db, t)?;
    let lookup =
        |db: &Connection| -> Result<Value> { Ok(review::page(db, 1, 1, 0)?["checks"][0].clone()) };
    let mut request = lookup(&s.db)?;
    assert_eq!(request["state"], "pending");
    assert_eq!(request["term"], "3D打印 代打 打样 计价 交期");
    request["action"] = json!("allow");
    let job = lookup::authorize(&s.db, 1, 1, "desk", &request)?;
    lookup::run(&s.db, job, |url| {
        let address = reqwest::Url::parse(url)?;
        let sent = address.query_pairs().find(|(k, _)| k == "q").unwrap();
        assert_eq!(sent.1, "3D打印 代打 打样 计价 交期");
        assert!(!url.contains("step"));
        Ok(
            json!({"results":[{"title":"代打印店","url":"https://quote.example.org","content":"提供咨询，需要图纸"}]}),
        )
    })?;
    tick(&s.db, t)?;
    let mut next = lookup(&s.db)?;
    assert_eq!(next["can_next"], true);
    next["action"] = json!("next_query");
    next["project"] = json!(1);
    let page = review::command(&mut lookup::Worker::default(), &s.db, 1, 1, "desk", &next);
    assert_eq!(page["ok"], true, "{page}");
    let mut second = lookup(&s.db)?;
    assert_eq!(second["page"], 2);
    assert_ne!(request["token"], second["token"]);
    second["action"] = json!("allow");
    let job = lookup::authorize(&s.db, 1, 1, "desk", &second)?;
    message(&mut s, 2, "我的打印机修好了")?;
    lookup::run(&s.db, job, |_| panic!("stale page sent"))?;
    tick(&s.db, t)?;
    assert_eq!(shown(&s, a)?["state"], "available");
    assert_eq!(lookup(&s.db)?["state"], "withdrawn");
    message(&mut s, 2, "我又卖了打印机")?;
    tick(&s.db, t)?;
    let replacement = lookup(&s.db)?;
    assert_eq!(replacement["page"], 1);
    assert_eq!(replacement["state"], "pending");
    assert_ne!(request["token"], replacement["token"]);
    assert_eq!(
        s.db.query_row(
            "SELECT count(*) FROM public_checks WHERE sent IS NOT NULL",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        1
    );
    Ok(())
}
