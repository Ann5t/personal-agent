use super::*;
use crate::Store;

const ASK: &str = "给我准备这门课的开卷考试资料";
const SECRET: &str = "光学三班原始样本甲";
fn verified() -> Result<(tempfile::TempDir, Store, i64)> {
    let root = tempfile::tempdir()?;
    let mut s = Store::open(root.path())?;
    s.db.execute_batch("INSERT INTO devices VALUES('desk','desktop',0,0),('phone','mobile',0,0)")?;
    s.device = "desk".into();
    s.project_select(-1, SECRET)?;
    let t = s.begin("study", SECRET)?;
    let note=call(&s.db,1,t,&json!({"action":"offer","name":"按题型建索引","when":"在考场查找关系式",
      "signals":["题型","开卷考试","查找公式"],"principle":"从问题对应到求解条件","steps":["识别题型","核对实际页码"],
      "tools":"纸张","verify":"用独立题检查翻页","counterexample":"按章节提交时不要重排",
      "exception":"章节顺序有硬性要求","recover":"保留正文","alternative":"原序目录","environment":SECRET,
      "source":"report","excerpt":SECRET}))?["id"].as_i64().unwrap();
    s.finish(t, "候选", "complete")?;
    owner(
        &s.db,
        1,
        1,
        "desk",
        &json!({"id":note,"revision":0,"cmd":"trial"}),
    )?;
    s.db.execute("INSERT INTO method_exams(note,fingerprint,version,service,model,receipt,held,improved,errors,summary)
      SELECT note,fingerprint,version,?2,?3,'control',4,2,0,'{}' FROM method_defs WHERE note=?1",
         params![note,env!("CARGO_PKG_VERSION"),crate::MODEL])?;
    let report = s.db.last_insert_rowid();
    let e = exams::evidence(&s.db, note)?;
    assert_eq!(e["objective"], true);
    assert_eq!(e["feedback"], false);
    assert!(e["preference"].is_null() && e["physical"].is_null());
    owner(
        &s.db,
        1,
        1,
        "desk",
        &json!({"id":note,"revision":1,"cmd":"suggest_other","turn":report}),
    )?;
    s.project_select(-1, "高等数学")?;
    Ok((root, s, note))
}

fn ask(s: &mut Store, id: i64) -> Result<i64> {
    let turn = s.begin("math", ASK)?;
    let offer = invite(&s.db, s.active, turn, true)?.context("no proactive suggestion")?;
    assert!(!offer.to_string().contains(SECRET));
    assert!(call(&s.db, s.active, turn, &json!({"action":"read","id":id})).is_err());
    assert_eq!(layout(&s.db, s.active, turn)?, None);
    s.finish(turn, "正在检查课件。", "complete")?;
    let mut rows = [json!({"seq":turn,"state":"complete"})];
    decorate(&s.db, s.active, &mut rows)?;
    let label = rows[0]["method_question"]
        .as_str()
        .context("missing question")?;
    assert!(
        label.contains("题型索引") && label.contains("4 道") && !label.contains(SECRET),
        "{label}"
    );
    Ok(turn)
}
fn materials(s: &Store, n: i64) -> Result<Value> {
    let data = "第一章 微分\n第二章 积分";
    let (asset, _) = s.resume("高数.txt", true, &hash(data))?;
    s.append(asset, data.as_bytes())?;
    s.finish_upload(asset, data.len() as i64)?;
    crate::ingest::build(&s.db, asset)?;
    s.db.execute("DELETE FROM passages WHERE asset=?", [asset])?;
    let mut notes = vec![];
    for k in 1..=n {
        let original = format!("第{k}章正文。");
        s.db.execute(
            "INSERT INTO passages VALUES(?1,?2,?2,?2,?3,?3)",
            params![asset, k, original],
        )?;
        notes.push(json!({"topic":format!("题型 {k}"),"keys":"求导","asset":asset,"part":k,"formula":"y = ax","condition":"a 为常量","explain":"逐项求导"}));
    }
    s.db.execute(
        "UPDATE assets SET sections=?,pages=? WHERE id=?",
        [n, n, asset],
    )?;
    Ok(json!({"action":"guide","goal":"考场查找","materials":[{"asset":asset}],"notes":notes}))
}

#[test]
fn another_project_can_ask_but_only_the_answered_turn_can_use_the_method() -> Result<()> {
    for response in [
        "可以",
        "行，那就按你说的来吧",
        "不用",
        "只加一张题型索引，正文按章节",
        "正文按章节，加一页题型索引",
        "好，但只加一页索引，别动正文",
    ] {
        let (_d, mut s, id) = verified()?;
        let guide = materials(&s, 2)?;
        let origin = ask(&mut s, id)?;
        assert_eq!(
            s.db.query_row(
                "SELECT count(*) FROM method_turns WHERE turn=?",
                [origin],
                |r| r.get::<_, i64>(0)
            )?,
            0
        );
        s.device = "phone".into();
        let turn = s.begin("math", response)?;
        let result = invite(&s.db, s.active, turn, true)?.context("reply")?;
        assert!(!result.to_string().contains(SECRET));
        let read = call(&s.db, s.active, turn, &json!({"action":"read","id":id}));
        if response == "不用" {
            assert!(read.is_err());
        } else {
            let view = read?;
            assert!(!view.to_string().contains(SECRET));
            assert!(view["method"]["source"].is_null());
            assert_eq!(view["history"], json!([]));
            if response.contains("索引") {
                assert!(!view.to_string().contains("识别题型"))
            }
        }
        let out = crate::routes::call(&s.db, s.active, turn, &guide)?;
        assert_eq!(out["recorded"], true, "{out}");
        assert_eq!(
            out["id"],
            crate::routes::call(&s.db, s.active, turn, &guide)?["id"]
        );
        let (a, b): (String, String) = s.db.query_row(
            "SELECT a,b FROM study_books WHERE note=?",
            [out["id"].as_i64().unwrap()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert!(!a.contains("题型索引"));
        assert_eq!(b.contains("题型索引  1 / 1"), response != "不用");
        if response != "不用" {
            assert!(b.contains("href=\"#p4\"><b>题型 1</b>"), "{b}");
        }
        assert!(b.find("第1章正文。").unwrap() < b.find("第2章正文。").unwrap());
        let e = exams::evidence(&s.db, id)?;
        assert_eq!(e["feedback"], false);
        assert!(e["preference"].is_null());
        s.finish(turn, "两份讲义", "complete")?;
        let later = s.begin("math", "换一道题")?;
        assert!(call(&s.db, s.active, later, &json!({"action":"read","id":id})).is_err());
        assert_eq!(layout(&s.db, s.active, later)?, Some(0));
    }
    Ok(())
}

#[test]
fn silence_questions_queued_approval_and_unrelated_messages_do_not_decide() -> Result<()> {
    for (msg, direct) in [
        ("上次效果怎么样", true),
        ("为什么？", true),
        ("可以", false),
        ("有空吗", true),
        ("我要考虑一下", true),
        ("不用吗？", true),
        ("你说只加一页题型索引怎么样", true),
        ("只加一页题型索引就够了吗", true),
        ("我没同意只加一页索引", true),
        ("老师说只加一张题型索引太少了", true),
        ("我想了解一下只加一页题型索引的效果", true),
        ("只加一页索引，算了，先等等", true),
        ("只加一页题型索引，顺便把原稿也删了", true),
    ] {
        let (_root, mut s, note) = verified()?;
        let guide = materials(&s, 2)?;
        let asked = ask(&mut s, note)?;
        s.device = "phone".into();
        s.db.execute("INSERT INTO seen VALUES('phone',?,?)", [s.active, asked])?;
        let t = s.begin("math", msg)?;
        let response = invite(&s.db, s.active, t, direct)?;
        assert!(
            call(&s.db, s.active, t, &json!({"action":"read","id":note})).is_err(),
            "unexpected cross-project access for {msg}"
        );
        assert_eq!(
            s.db.query_row(
                "SELECT count(*) FROM method_questions WHERE answer IS NOT NULL",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            0
        );
        if msg == "上次效果怎么样" {
            assert!(response.unwrap().to_string().contains("2 improved"));
            let result = crate::routes::call(&s.db, s.active, t, &guide)?;
            assert_eq!(result["recorded"], false);
            s.finish(t, "对照结果", "complete")?;
            let yes = s.begin("math", "可以")?;
            assert!(invite(&s.db, s.active, yes, true)?.is_some());
            assert_eq!(layout(&s.db, s.active, yes)?, Some(usize::MAX));
            let mut history = [
                json!({"seq":asked,"state":"complete"}),
                json!({"seq":t,"state":"complete"}),
            ];
            decorate(&s.db, s.active, &mut history)?;
            assert!(
                history[0]["method_question"]
                    .as_str()
                    .unwrap()
                    .contains("已答复")
            );
            assert!(history[1]["method_question"].is_null());
        } else if msg == "只加一页题型索引就够了吗" {
            assert!(response.unwrap().to_string().contains("2 improved"));
            assert_eq!(layout(&s.db, s.active, t)?, None);
            s.finish(t, "需要参考实际题量。", "complete")?;
            let retry = s.begin("math", "可以，但这次只加一页题型索引。")?;
            invite(&s.db, s.active, retry, true)?.context("expected new answer")?;
            assert_eq!(layout(&s.db, s.active, retry)?, Some(1));
        } else if msg == "有空吗" {
            s.finish(t, "在", "complete")?;
            let other = s.begin("math", "可以")?;
            assert!(invite(&s.db, s.active, other, true)?.is_none());
        }
    }
    Ok(())
}

#[test]
fn cross_project_audit_must_include_the_original_question_and_require_both_scopes() -> Result<()> {
    let (_d, mut s, id) = verified()?;
    let guide = materials(&s, 2)?;
    let origin = ask(&mut s, id)?;
    let t = s.begin("math", "可以")?;
    invite(&s.db, s.active, t, true)?.context("answer")?;
    call(&s.db, s.active, t, &json!({"action":"read","id":id}))?;
    crate::routes::call(&s.db, s.active, t, &guide)?;
    s.finish(t, "两份讲义", "complete")?;
    crate::discovery::authorize(&s.db, 1, true)?;
    assert!(impact::Packet::next(&s.db, 1)?.is_none());
    crate::discovery::authorize(&s.db, 2, true)?;
    assert!(impact::Packet::next(&s.db, 1)?.is_none());
    s.db.execute("UPDATE exploration_recall SET enabled=1", [])?;
    let p = impact::Packet::next(&s.db, 1)?.context("expected review")?;
    let entry = &p.data["uses"][0];
    assert_eq!(entry["request"], origin);
    assert_eq!(entry["input"], ASK);
    assert_eq!(entry["turn"], t);
    assert_eq!(entry["consent"], "可以");
    crate::discovery::authorize(&s.db, 2, false)?;
    assert!(impact::Packet::next(&s.db, 1)?.is_none());
    crate::discovery::authorize(&s.db, 2, true)?;
    s.db.execute("INSERT INTO stale_personal VALUES(?)", [origin])?;
    assert!(impact::Packet::next(&s.db, 1)?.is_none());
    Ok(())
}

#[test]
fn a_bare_yes_to_two_questions_does_not_choose_a_method() -> Result<()> {
    let (_tmp, mut s, id) = verified()?;
    let t = s.begin("math", ASK)?;
    invite(&s.db, s.active, t, true)?;
    s.finish(t, "还有别的资料吗？", "complete")?;
    let t = s.begin("math", "可以")?;
    let prompt = invite(&s.db, s.active, t, true)?.context("clarify")?;
    assert!(prompt.to_string().contains("ambiguous"));
    assert!(call(&s.db, s.active, t, &json!({"action":"read","id":id})).is_err());
    assert_eq!(layout(&s.db, s.active, t)?, None);
    Ok(())
}

#[test]
fn a_personal_taste_cannot_prove_or_overrule_an_error() -> Result<()> {
    let (_root, mut s, note) = verified()?;
    s.active = 1;
    let t = s.begin("study", ASK)?;
    index(&s.db, 1, t, ASK)?;
    call(&s.db, 1, t, &json!({"action":"read","id":note}))?;
    call(
        &s.db,
        1,
        t,
        &json!({"action":"use","id":note,"reason":"核对打印版索引"}),
    )?;
    s.finish(t, "一份有索引的考场资料", "complete")?;
    let rate = |cmd: &str, revision: i64| {
        owner(
            &s.db,
            1,
            1,
            "desk",
            &json!({"cmd":cmd,"id":note,"turn":t,"revision":revision}),
        )
    };
    rate("dislike", 2)?;
    let proof = exams::evidence(&s.db, note)?;
    assert_eq!(proof["preference"], "dislike");
    assert_eq!(proof["objective"], true);
    assert_eq!(proof["feedback"], false);
    rate("like", 3)?;
    rate("failed", 4)?;
    rate("good", 5)?;
    let error = exams::evidence(&s.db, note)?;
    assert_eq!(error["preference"], "like");
    assert_eq!(error["objective"], false);
    assert_eq!(error["eligible"], false);
    assert_eq!(error["unresolved"], 1);
    assert_eq!(error["held"], proof["held"]);
    rate("clear_taste", 6)?;
    assert!(exams::evidence(&s.db, note)?["preference"].is_null());
    Ok(())
}

#[test]
fn scope_and_new_evidence_must_still_be_valid_on_the_answering_device() -> Result<()> {
    for reason in ["撤回", "设备", "更正", "本地", "旧题"] {
        let (_d, mut s, id) = verified()?;
        let turn = ask(&mut s, id)?;
        match reason {
            "撤回" => owner(
                &s.db,
                1,
                1,
                "desk",
                &json!({"id":id,"revision":2,"cmd":"unshare"}),
            )?,
            "设备" => {
                s.db.execute("UPDATE devices SET revoked=1 WHERE id='desk'", [])?;
            }
            "更正" => {
                s.db.execute("INSERT INTO method_challenges VALUES(?,3)", [id])?;
            }
            "本地" => {
                s.db.execute("INSERT INTO local_context VALUES(1)", [])?;
            }
            _ => {
                s.db.execute("UPDATE change_steps SET late=1 WHERE turn=1", [])?;
            }
        }
        s.device = "phone".into();
        let mut rows = [json!({"seq":turn,"state":"complete"})];
        decorate(&s.db, s.active, &mut rows)?;
        assert!(rows[0]["method_question"].is_null());
        let reply = s.begin("math", "可以")?;
        assert!(invite(&s.db, s.active, reply, true)?.is_none());
        assert!(call(&s.db, s.active, reply, &json!({"action":"read","id":id})).is_err());
    }
    Ok(())
}
#[test]
fn strict_chapters_and_isolated_goals_do_not_receive_the_hint() -> Result<()> {
    let (_root, mut s, _id) = verified()?;
    let t = s.begin("math", "整理开卷考试讲义，必须按教材章节提交")?;
    assert!(invite(&s.db, s.active, t, true)?.is_none());
    s.finish(t, "好", "complete")?;
    s.db.execute("INSERT INTO local_context VALUES(?)", [s.active])?;
    let t = s.begin("math", ASK)?;
    assert!(invite(&s.db, s.active, t, true)?.is_none());
    Ok(())
}
#[test]
fn one_page_is_an_actual_limit_and_cannot_silently_drop_a_topic() -> Result<()> {
    for n in [22, 23] {
        let (_root, mut s, id) = verified()?;
        let guide = materials(&s, n)?;
        ask(&mut s, id)?;
        let reply = s.begin("math", "只加一张题型索引，正文按章节")?;
        invite(&s.db, s.active, reply, true)?;
        let result = crate::routes::call(&s.db, s.active, reply, &guide)?;
        assert_eq!(result["recorded"], n == 22, "{result:?}");
        if n == 23 {
            assert_eq!(result["topics"], 23);
            assert_eq!(result["perPage"], 22);
        }
        assert_eq!(
            s.db.query_row("SELECT count(*) FROM study_books", [], |r| r
                .get::<_, i64>(0))?,
            i64::from(n == 22)
        );
        if n == 22 {
            let html =
                s.db.query_row("SELECT b FROM study_books", [], |r| r.get::<_, String>(0))?;
            assert!(html.contains("<b>题型 22</b>"));
            assert!(html.find("<b>题型 2</b>").unwrap() < html.find("<b>题型 10</b>").unwrap());
            assert!(!html.contains("题型索引  2"));
            if let Some(dir) = std::env::var_os("PA_TEST_DRAFT_PRINT") {
                std::fs::write(std::path::PathBuf::from(dir).join("topics.html"), html)?;
            }
        }
    }
    Ok(())
}
