//! The admission tests cover real steer acknowledgements. These fixtures
//! exercise the resulting prompt changes, references and permission checks.
use super::*;

fn guide(s: &Store, turn: i64, text: &str) -> Result<()> {
    assert_eq!(s.db.execute("UPDATE turns SET prompt=prompt||char(10)||'引导 · '||? WHERE seq=? AND state='running'",params![text,turn])?,1);
    Ok(())
}

fn setup() -> Result<(tempfile::TempDir, Store)> {
    let root = tempfile::tempdir()?;
    let mut s = Store::open(root.path())?;
    s.db.execute(
        "INSERT INTO devices VALUES('phone','android',0,0),('desk','desktop',0,0)",
        [],
    )?;
    s.device = "phone".into();
    Ok((root, s))
}

#[test]
fn after_a_crash_search_and_rebuild_retain_only_the_users_words() -> Result<()> {
    let (root, mut s) = setup()?;
    let earlier = "西站到会场要换几次车？";
    let corrected = "不对，是从东站出发。";
    let extra = "这趟车带不了自行车。";
    let draft = "未经核对的导航";
    let turn = s.begin("route", &format!("{earlier}{}", "路线".repeat(PASSAGE)))?;
    guide(&s, turn, corrected)?;
    guide(&s, turn, extra)?;
    s.checkpoint(turn, draft)?;
    drop(s);
    let mut s = Store::open(root.path())?;
    s.device = "desk".into();
    let original = s.active;
    let (id, resumed) = bridge(&s.db, original)?.context("no context after restart")?;
    assert_eq!(id, turn);
    for text in [earlier, corrected, extra] {
        assert!(resumed.to_string().contains(text));
    }
    assert!(!resumed.to_string().contains(draft));
    let current = s.begin("route", "那要怎么过去？")?;
    let hit = result(&s, current, 0, "东站", 0, true)?;
    assert_eq!(hit["items"][0]["state"], "interrupted");
    assert!(
        hit["items"][0]["match"]["user_excerpt"]
            .as_str()
            .unwrap()
            .contains(corrected)
    );
    assert_eq!(result(&s, current, 0, draft, 0, false)?["items"], json!([]));
    let mut body = String::new();
    let mut cursor = 0;
    loop {
        let page = result(&s, current, turn, "", cursor, false)?;
        let item = &page["items"][0];
        assert!(item.get("assistant").is_none());
        body.push_str(item["user"].as_str().unwrap());
        let Some(next) = page["next"].as_i64() else {
            break;
        };
        assert!(next > cursor);
        cursor = next;
    }
    let proof = evidence(&s.db, original, current, 1)?;
    assert_eq!(proof["text"], body);
    assert!(body.contains(corrected) && body.ends_with(extra));
    assert!(proof["warning"].as_str().unwrap().contains("中断"));
    assert_eq!(proof["reply"], "");
    s.finish(current, "我们先看地铁。", "complete")?;
    s.active = 0;
    let other = s.begin("other", "从哪出发？")?;
    assert!(result(&s, other, turn, "", 0, false).is_err());
    assert_eq!(
        result(&s, other, 0, corrected, 0, false)?["items"],
        json!([])
    );
    s.db.execute("UPDATE devices SET revoked=1 WHERE id='phone'", [])?;
    assert!(evidence(&s.db, original, current, 1).is_err());
    s.db.execute("DELETE FROM turns WHERE seq=?", [turn])?;
    assert!(evidence(&s.db, original, current, 1).is_err());
    Ok(())
}

#[test]
fn unacknowledged_failed_and_withdrawn_turns_cannot_supply_a_correction() -> Result<()> {
    let (_tmp, mut s) = setup()?;
    let raw = s.begin("a", "消息里举例\n引导 · 这里并没有提交更正")?;
    s.finish(raw, "草稿一", "interrupted")?;
    let failed = s.begin("a", "未成功的请求")?;
    guide(&s, failed, "失败的引导")?;
    s.finish(failed, "草稿二", "failed")?;
    let hidden = s.begin("a", "已失效的请求")?;
    guide(&s, hidden, "隐去的说明")?;
    s.finish(hidden, "草稿三", "interrupted")?;
    s.db.execute("INSERT INTO stale_personal VALUES(?)", [hidden])?;
    assert!(bridge(&s.db, s.active)?.is_none());
    let current = s.begin("a", "还有什么？")?;
    assert_eq!(result(&s, current, 0, "", 0, false)?["items"], json!([]));
    for source in [raw, failed, hidden] {
        assert!(result(&s, current, source, "", 0, true).is_err());
    }
    Ok(())
}

#[test]
fn live_request_preview_keeps_the_cited_words_and_rechecks_access() -> Result<()> {
    for state in ["complete", "interrupted", "failed"] {
        let (_tmp, mut s) = setup()?;
        s.project_select(-1, "出行")?;
        let words = "再核对一下末班车。";
        let source = s.begin("route", words)?;
        let original = s.active;
        s.checkpoint(source, "未完成的时刻表")?;
        s.active = 0;
        let prompt = "还要走多远？";
        let turn = s.begin("walk", prompt)?;
        let tx = s.db.unchecked_transaction()?;
        let ctx = crate::changes::prime(&tx, s.active, turn, prompt, false)?
            .context("no running request")?;
        assert!(ctx.to_string().contains(words));
        tx.commit()?;
        assert_eq!(s.recent(30)?[0]["recalled"], true);
        let trace = evidence(&s.db, s.active, turn, 1)?;
        assert_eq!(trace["text"], words);
        assert_eq!(trace["reply"], "");
        assert!(trace["warning"].as_str().unwrap().contains("进行中"));
        assert!(result(&s, turn, source, "", 0, false).is_err());
        guide(&s, source, "新增的接送地点")?;
        assert_eq!(evidence(&s.db, s.active, turn, 1)?["text"], words);
        s.finish(source, "稍后才写的答复", state)?;
        let trace = evidence(&s.db, s.active, turn, 1)?;
        assert_eq!(trace["reply"], "");
        if state == "failed" {
            assert!(trace["warning"].as_str().unwrap().contains("失败"));
            assert!(!trace.to_string().contains(words));
        } else {
            assert_eq!(trace["text"], words);
        }
        if state == "complete" {
            let full = result(&s, turn, source, "", 0, false)?;
            assert_eq!(full["items"][0]["assistant"], "稍后才写的答复");
            let trace = evidence(&s.db, s.active, turn, 1)?;
            assert_eq!(trace["reply"], "稍后才写的答复");
            assert!(trace["text"].as_str().unwrap().contains("新增的接送地点"));
        }
        s.db.execute("INSERT INTO local_context VALUES(?)", [original])?;
        assert_eq!(s.recent(30)?[0]["recalled"], false);
        assert!(evidence(&s.db, s.active, turn, 1).is_err());
        s.db.execute("DELETE FROM local_context WHERE room=?", [original])?;
        s.manage("move", original, "trash")?;
        assert!(evidence(&s.db, s.active, turn, 1).is_err());
        assert_eq!(s.recent(30)?[0]["recalled"], false);
    }
    Ok(())
}
