//! Only an attached owner can move an experiment from proposal to queue.
//! The live progress revision is separate from a user's control revision:
//! a completed round must not make a just-clicked Pause miss its target.
use super::*;
use crate::{discovery, execution, projects};

// Return a receipt for the exact proposal and control revision. Adapter
// and executor authorizations stay on the server, including for auto routing.
fn review_receipt(id: i64, revision: i64, plan: &Value) -> String {
    key(&format!("review/{id}/{revision}/{plan}"))
}

fn expired(db: &Connection, id: i64) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM trials WHERE experiment=? AND state='unavailable')",
        [id],
        |r| r.get(0),
    )?)
}

fn allow_background(db: &Connection, project: i64, snapshot: &Value, enabled: bool) -> Result<()> {
    let old = grant(db, project)?;
    ensure!(
        old["revision"] == snapshot["grant"] && old["enabled"] != enabled,
        "stale"
    );
    if enabled {
        ensure!(
            old["eligible"] == true && old["scope_revision"] == snapshot["scope_revision"],
            "needs_scope"
        );
    }
    db.execute(
        "INSERT INTO lab_access(project,allowed,revision) VALUES(?,?,1) ON CONFLICT(project)
        DO UPDATE SET allowed=excluded.allowed,revision=revision+1",
        params![project, enabled],
    )?;
    // Invalidate a decision taken before the grant changed (including off/on).
    db.execute(
        "UPDATE follows SET revision=revision+1 WHERE project=?",
        [project],
    )?;
    Ok(())
}

fn set_workers(db: &Connection, project: i64, v: &Value, enable: bool) -> Result<()> {
    let before = grant(db, project)?;
    ensure!(
        before["enabled"] == true && v["grant"] == before["revision"],
        "stale"
    );
    db.execute("DELETE FROM lab_pool WHERE project=?", [project])?;
    if enable {
        ensure!(
            v["pool_revision"] == before["pool_revision"]
                && v["scope_revision"] == before["scope_revision"],
            "stale"
        );
        ensure!(
            db.execute(
                "INSERT INTO lab_pool SELECT ?,ticket FROM automatic_workers",
                [project]
            )? > 0,
            "stale"
        );
    }
    db.execute(
        "UPDATE lab_access SET revision=revision+1 WHERE project=?",
        [project],
    )?;
    db.execute(
        "UPDATE follows SET revision=revision+1 WHERE project=?",
        [project],
    )?;
    Ok(())
}

fn grant(db: &Connection, project: i64) -> Result<Value> {
    let (enabled, rev) = db
        .query_row(
            "SELECT allowed,revision FROM lab_access WHERE project=?",
            [project],
            |r| Ok((r.get::<_, bool>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()?
        .unwrap_or_default();
    let scope = db
        .query_row(
            "SELECT revision FROM follows WHERE project=? AND allowed=1",
            [project],
            |r| r.get::<_, i64>(0),
        )
        .optional()?;
    let why = if std::env::var_os("PA_DISCOVERY_WORKER").is_none() {
        "主服务尚未配置主动助手"
    } else if !execution::available() {
        "主服务没有可用的隔离计算环境"
    } else if scope.is_none() {
        "先到「助手 → 跟进范围」选中这里"
    } else {
        ""
    };
    let mut q = db.prepare_cached(
        "SELECT w.ticket,coalesce(n.label,w.device),p.ticket IS NOT NULL
        FROM automatic_workers w LEFT JOIN enrolled n ON n.id=w.device
        LEFT JOIN lab_pool p ON p.ticket=w.ticket AND p.project=? ORDER BY w.ticket",
    )?;
    let seats = q
        .query_map([project], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, bool>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let linked = seats.iter().any(|s| s.2);
    let labels = seats
        .iter()
        .filter(|s| !linked || s.2)
        .map(|s| s.1.clone())
        .collect::<Vec<_>>();
    Ok(
        json!({"enabled":enabled && scope.is_some(),"revision":rev,"scope_revision":scope,
              "workers":labels,"pool":linked,"pool_revision":key(&serde_json::to_string(&seats)?),
              "why":why,"eligible":why.is_empty()}),
    )
}

pub(super) fn source_ok(db: &Connection, exp: i64) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM experiments e WHERE e.id=? AND NOT EXISTS(
            SELECT 1 FROM lab_sources s WHERE s.experiment=e.id AND NOT EXISTS(
               SELECT 1 FROM history_turns h JOIN rooms r ON r.id=h.room WHERE h.seq=s.turn
               AND h.state='complete' AND NOT h.stale AND r.folder='inbox'
               AND (h.project=e.project OR EXISTS(
                SELECT 1 FROM research_inputs a WHERE a.experiment=e.id AND a.turn=s.turn)
               OR EXISTS(
                SELECT 1 FROM work_probes p JOIN work_visible w ON w.id=p.item
                WHERE p.experiment=e.id AND w.project=e.project AND w.room=h.room
                AND (w.source=h.seq OR EXISTS(SELECT 1 FROM follows WHERE project=h.project AND allowed))))
               AND (e.turn>0 OR NOT EXISTS(SELECT 1 FROM local_context WHERE room=h.room))))
           AND (e.turn=0 OR EXISTS(
          SELECT 1 FROM turns t JOIN rooms r ON t.room=r.id AND t.seq=e.turn
          WHERE t.state='complete' AND r.folder='inbox' AND r.project=e.project)))",
        [exp],
        |r| r.get(0),
    )?)
}

fn select_id(v: &Value) -> Result<i64> {
    v["experiment"].as_i64().filter(|id| *id > 0).context("id")
}

fn change(db: &Connection, project: i64, v: &Value, action: &str) -> Result<()> {
    let exp = select_id(v)?;
    let control = v["control"].as_i64().context("revision")?;
    let (state, background, busy) = db
        .query_row(
            "SELECT state,background,EXISTS(
        SELECT 1 FROM trials WHERE experiment=e.id AND state='running')
        FROM experiments e WHERE id=? AND project=? AND control=?",
            [exp, project, control],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, bool>(1)?,
                    r.get::<_, bool>(2)?,
                ))
            },
        )
        .optional()?
        .context("stale")?;
    if matches!(action, "start" | "resume" | "take") {
        let raw: String = db.query_row("SELECT plan FROM experiments WHERE id=?", [exp], |r| {
            r.get(0)
        })?;
        let plan: Value = serde_json::from_str(&raw)?;
        let source = db.query_row("SELECT turn FROM experiments WHERE id=?", [exp], |r| {
            r.get::<_, i64>(0)
        })?;
        ensure!(
            crate::changes::check(db, source, plan["bench"]["tool"] == "serial")?,
            "changed"
        );
        if let Some(b) = plan.get("bench") {
            // Older clients cannot approve an engineering action using their
            // generic experiment button. A second tap must carry a new revision.
            ensure!(
                !background
                    && b["ticket"].is_string()
                    && v["review"] == review_receipt(exp, control, &plan),
                "review"
            );
            ensure!(!expired(db, exp)?, "expired");
            if b["tool"] == "serial" {
                ensure!(!db.query_row("SELECT EXISTS(SELECT 1 FROM trials WHERE experiment=? AND state!='unavailable')",
                     [exp],|r|r.get::<_,bool>(0))?,"spent");
            }
        }
    }
    let runnable = matches!(state.as_str(), "running" | "queued");
    if action == "return" && !background && (runnable || state == "paused" && !busy) {
        let (raw, turn): (String, i64) =
            db.query_row("SELECT plan,turn FROM experiments WHERE id=?", [exp], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
        let plan: Value = serde_json::from_str(&raw)?;
        // Idle checks cannot inherit an approved machine, files or a bench.
        let eligible = plan::validate(&plan, true).is_ok() && Target::for_turn(db, turn)?.is_none();
        let (next, reason) = if !eligible {
            ("paused", "已保存进度。这个计划超出空闲实验权限，需重新交办")
        } else if !active(db, project) || !source_ok(db, exp)? {
            (
                "paused",
                "已交回并保存进度。请核对跟进范围和主动实验权限后再继续",
            )
        } else if state == "running" {
            ("running", "已交回，等待在途结果")
        } else {
            ("queued", "已交回，等待空闲")
        };
        db.execute("UPDATE experiments SET control=control+1,rev=rev+1,state=?,background=?,reason=?,touched=unixepoch()
            WHERE id=?",params![next,eligible,reason,exp])?;
        return Ok(());
    }
    let next = match action {
        "delete" if !runnable && !busy => {
            db.execute("DELETE FROM experiments WHERE id=?", [exp])?;
            return Ok(());
        }
        "pause" if runnable => "paused",
        "start" if state == "proposal" && !background => "queued",
        "resume" if state == "paused" && !busy => {
            ensure!(!background || active(db, project), "needs_scope");
            "queued"
        }
        "take" if background && (runnable || state == "paused" && !busy) => {
            if runnable {
                &state
            } else {
                "queued"
            }
        }
        _ => anyhow::bail!("stale"),
    };
    if next != "paused" {
        ensure!(source_ok(db, exp)?, "source");
    }
    db.execute("UPDATE experiments SET control=control+1,rev=rev+1,state=?,background=?,reason=?,touched=unixepoch() WHERE id=?",
        params![next,background && action!="take",if action=="pause"{"你已暂停实验，已完成的轮次会保留"}else{""},exp])?;
    Ok(())
}

fn list(db: &Connection, project: i64, v: &Value) -> Result<Value> {
    let offset = v["offset"].as_i64().unwrap_or_default().max(0);
    let count: i64 = db.query_row(
        "SELECT count(*) FROM experiments WHERE project=?",
        [project],
        |r| r.get(0),
    )?;
    let offset = offset.min((count - 1).max(0) / 20 * 20);
    let mut q = db.prepare(
        "SELECT id,plan,state,completed,best,background,reason FROM experiments
        WHERE project=? ORDER BY id DESC LIMIT 20 OFFSET ?",
    )?;
    let mut rows = q.query([project, offset])?;
    let mut items = vec![];
    while let Some(r) = rows.next()? {
        let plan: Value = serde_json::from_str(r.get_ref(1)?.as_str()?)?;
        items.push(json!({"id":r.get::<_,i64>(0)?,"title":plan["title"],"state":r.get::<_,String>(2)?,
            "target":plan["target"],"direction":plan["direction"],
            "instrument":plan["bench"]["label"],"rounds":plan["rounds"],"metric":plan["metric"],"completed":r.get::<_,i64>(3)?,
            "best":r.get::<_,Option<f64>>(4)?,"background":r.get::<_,bool>(5)?,"reason":r.get::<_,String>(6)?}));
    }
    Ok(json!({"items":items,"count":count,"offset":offset,"access":grant(db,project)?}))
}

fn trial(db: &Connection, exp: i64, v: &Value) -> Result<Value> {
    // A trial ID is scoped to its experiment. Zero follows the latest attempt.
    let id = v["trial"].as_i64().unwrap_or_default();
    let chosen = match v["direction"].as_str() {
        Some("earlier") => db.query_row(
            "SELECT max(id) FROM trials WHERE experiment=? AND id<?",
            [exp, id],
            |r| r.get(0),
        )?,
        Some("later") => db.query_row(
            "SELECT min(id) FROM trials WHERE experiment=? AND id>?",
            [exp, id],
            |r| r.get(0),
        )?,
        Some("best") => db.query_row(
            "SELECT max(t.id) FROM trials t JOIN experiments e ON t.experiment=e.id
            WHERE t.experiment=? AND t.state='ok' AND t.step=e.best_step",
            [exp],
            |r| r.get(0),
        )?,
        _ if id > 0 => Some(id),
        _ => db.query_row(
            "SELECT max(id) FROM trials WHERE experiment=?",
            [exp],
            |r| r.get::<_, Option<i64>>(0),
        )?,
    };
    let Some(chosen) = chosen else {
        return Ok(Value::Null);
    };
    let mut result=db.query_row("SELECT id,step,state,elapsed,score,note,machine,resources,
            EXISTS(SELECT 1 FROM trials WHERE experiment=?1 AND id<?2),
            EXISTS(SELECT 1 FROM trials WHERE experiment=?1 AND id>?2),
            artifact!='',start,substr(artifact,1,300),strftime('%Y-%m-%d %H:%M:%S UTC',start,'unixepoch')
            FROM trials WHERE experiment=?1 AND id=?2",[exp,chosen],|r|Ok(json!({
                 "id":chosen,"step":r.get::<_,i64>(1)?,"state":r.get::<_,String>(2)?,
                 "elapsed":r.get::<_,i64>(3)?,"score":r.get::<_,Option<f64>>(4)?,"note":r.get::<_,String>(5)?,
                 "machine":r.get::<_,String>(6)?,"resources":r.get::<_,String>(7)?,
                 "earlier":r.get::<_,bool>(8)?,"later":r.get::<_,bool>(9)?,"artifact":r.get::<_,bool>(10)?,
                 "start":r.get::<_,i64>(11)?,"preview":r.get::<_,String>(12)?,"started_at":r.get::<_,Option<String>>(13)?
            }))).optional()?.context("stale")?;
    result["evidence"] = super::evidence::summary(db, chosen)?;
    if v["action"] == "raw" {
        result["raw"] = json!(super::evidence::raw(db, chosen)?);
    }
    if v["action"] == "artifact" {
        result["content"] = json!(db.query_row(
            "SELECT artifact FROM trials WHERE experiment=? AND id=? AND state='ok'",
            [exp, chosen],
            |r| r.get::<_, String>(0)
        )?);
    }
    Ok(result)
}

fn detail(db: &Connection, project: i64, v: &Value) -> Result<Value> {
    let id = select_id(v)?;
    let mut result=db.query_row("SELECT rev,control,turn,plan,origin,background,state,completed,best,best_step,reason,
        EXISTS(SELECT 1 FROM trials WHERE experiment=e.id AND state='running')
        FROM experiments e WHERE id=? AND project=?",[id,project],|r|Ok(json!({
            "id":id,"rev":r.get::<_,i64>(0)?,"control":r.get::<_,i64>(1)?,"turn":r.get::<_,i64>(2)?,
            "plan":r.get::<_,String>(3)?,"origin":r.get::<_,String>(4)?,"background":r.get::<_,bool>(5)?,
            "state":r.get::<_,String>(6)?,"completed":r.get::<_,i64>(7)?,"best":r.get::<_,Option<f64>>(8)?,
            "best_step":r.get::<_,i64>(9)?,"reason":r.get::<_,String>(10)?,"busy":r.get::<_,bool>(11)?
        }))).optional()?.context("stale")?;
    if v["action"] == "poll" && result["rev"] == v["rev"] && result["busy"] == v["busy"] {
        return Ok(json!({"unchanged":true}));
    }
    let turn = result["turn"].as_i64().context("source")?;
    result["plan"] = serde_json::from_str(result["plan"].as_str().context("plan")?)?;
    result["device"] = json!(
        Target::for_turn(db, turn)?
            .map(|t| t.caption())
            .unwrap_or_else(|| "主服务".to_owned())
    );
    result["available"] = json!(source_ok(db, id)?);
    result["protocol"] = super::evidence::protocol(&result["plan"]);
    if let Some(b) = result["plan"].get("bench") {
        let caption = format!(
            "{} · Linux {}",
            b["machine"].as_str().unwrap_or_default(),
            b["arch"].as_str().unwrap_or_default()
        );
        let spent = b["tool"] == "serial"
            && db.query_row(
                "SELECT EXISTS(SELECT 1 FROM trials WHERE experiment=? AND state!='unavailable')",
                [id],
                |r| r.get::<_, bool>(0),
            )?;
        let receipt = review_receipt(
            id,
            result["control"].as_i64().context("revision")?,
            &result["plan"],
        );
        result["plan"]["bench"] = json!({"tool": b["tool"],"label":b["label"],"ticket":receipt});
        result["expired"] = json!(expired(db, id)?);
        result["device"] = json!(caption);
        result["spent"] = json!(spent);
    }
    result["allowed"] = json!(active(db, project));
    let inputs = db
        .prepare(
            "SELECT asset,title,bytes,digest FROM lab_inputs WHERE experiment=? ORDER BY asset",
        )?
        .query_map([id], |r| {
            Ok(
                json!({"id":r.get::<_,i64>(0)?,"title":r.get::<_,String>(1)?,
        "bytes":r.get::<_,i64>(2)?,"digest":r.get::<_,String>(3)?}),
            )
        })?
        .collect::<rusqlite::Result<Vec<Value>>>()?;
    result["inputs"] = json!(inputs);
    let mut info = trial(db, id, v)?;
    if v["action"] == "program" {
        // An unstarted plan can be previewed. A trial can only show the exact
        // program recorded when it started, even if the plan has since changed.
        let source = if let Some(trial) = info["id"].as_i64() {
            super::evidence::program(db, trial)?
        } else {
            ensure!(
                !db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM trials WHERE experiment=?)",
                    [id],
                    |r| r.get::<_, bool>(0)
                )?,
                "stale"
            );
            plan::program(&result["plan"], 1, &Value::Null, None)?
        };
        info["source"] = json!(source);
    }
    result["trial"] = info;
    Ok(result)
}

fn request(db: &Connection, project: i64, paired: bool, v: &Value) -> Result<Value> {
    ensure!(paired && v["project"] == project, "scope");
    let action = v["action"].as_str().context("action")?;
    let tx = db.unchecked_transaction()?;
    ensure!(projects::active(&tx, project)?, "scope");
    if matches!(
        action,
        "start" | "resume" | "take" | "return" | "detail" | "poll"
    ) && let Ok(id) = select_id(v)
        && tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM experiments WHERE id=? AND project=? AND turn=0)",
            [id, project],
            |r| r.get::<_, bool>(0),
        )?
        && !crate::changes::automatic_ok(&tx, id, true)?
        && !matches!(action, "detail" | "poll")
    {
        tx.commit()?;
        anyhow::bail!("stale")
    }
    let mut data = match action {
        "list" => list(&tx, project, v)?,
        "pool" | "host" => {
            set_workers(&tx, project, v, action == "pool")?;
            list(&tx, project, v)?
        }
        "on" | "off" => {
            allow_background(&tx, project, v, action == "on")?;
            list(&tx, project, v)?
        }
        "detail" | "poll" | "artifact" | "raw" | "program" => detail(&tx, project, v)?,
        "start" | "resume" | "pause" | "delete" | "take" | "return" => {
            change(&tx, project, v, action)?;
            if action == "delete" {
                list(&tx, project, v)?
            } else {
                detail(&tx, project, v)?
            }
        }
        _ => anyhow::bail!("action"),
    };
    data["project"] = json!(project);
    tx.commit()?;
    Ok(data)
}

pub(crate) fn command(db: &Connection, project: i64, paired: bool, v: &Value) -> Value {
    let ticket = &v["ticket"];
    match request(db, project, paired, v) {
        Ok(result) => json!({"event":"lab","ticket":ticket,"page":result}),
        Err(err) => {
            let reason = match err.to_string().as_str() {
                "bad receipt" => "保存内容与本轮摘要不一致，请从原设备核对，暂勿据此复现。",
                "no output" => "本轮未留存完整输出。请核对执行状态和已有结果。",
                "scope" => "当前设备或项目已切换，请重新打开实验。",
                "changed" => "实验依据有变动。请回原对话核对，再决定是否继续。",
                "review" => "请更新客户端，核对工具和设备后再批准。",
                "expired" => "原设备或工具不可用。请核对后重新提出实验。",
                "spent" => "该串口采集已使用过一次授权。需要再次采集时请重新提出。",
                "needs_scope" => "权限已变更，请重新检查主动助手和实验授权。",
                "source" => "原对话未完成或已移出当前项目。",
                "stale" => "记录已更新，请刷新后再试。",
                _ => "未能完成操作，请检查连接后刷新。",
            };
            json!({"event":"lab","ticket":ticket,"failure":reason})
        }
    }
}

// Repeated measurements need not be an optimization. A failed attempt
// followed by a retry must not contribute another value to the range.
fn observations(db: &Connection, exp: i64, metric: &str, done: i64) -> Result<String> {
    let (count, low, high): (i64, Option<f64>, Option<f64>) = db.query_row(
        "SELECT count(score),min(score),max(score) FROM trials WHERE experiment=? AND state='ok'",
        [exp],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let Some((low, high)) = low.zip(high).filter(|_| count == done) else {
        return Ok("各轮记录不完整，请打开实验核对。".into());
    };
    let show = crate::measurement::summary;
    Ok(if low == high {
        format!("{metric}为 {}。", show(low))
    } else if show(low) == show(high) {
        format!("{metric}均为 {}，各轮的细微差异请看原始记录。", show(low))
    } else {
        format!("{metric}在 {} 到 {} 之间。", show(low), show(high))
    })
}

pub(super) fn completed(
    db: &Connection,
    project: i64,
    exp: i64,
    background: bool,
    outcome: &str,
) -> Result<bool> {
    // A watched experiment returns to its existing item, including when
    // it disproves a hypothesis. Only the follow-up can decide to notify.
    if background
        && (outcome != "target"
            || db.query_row(
                "SELECT EXISTS(SELECT 1 FROM work_probes WHERE experiment=?)",
                [exp],
                |r| r.get::<_, bool>(0),
            )?)
    {
        return Ok(false);
    }
    let reason = match outcome {
        "target" => "达到设定目标",
        "flat" => "连续多轮没有改善",
        "ended" => "程序提前结束",
        _ => "已到轮数上限",
    };
    let (plan, best, step, done) = db.query_row(
        "SELECT plan,best,best_step,completed FROM experiments WHERE id=?",
        [exp],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, f64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
            ))
        },
    )?;
    let plan: Value = serde_json::from_str(&plan)?;
    let title = plan["title"].as_str().context("title")?;
    let metric = plan["metric"].as_str().context("metric")?;
    let scope = if project == 0 {
        "普通对话".to_string()
    } else {
        db.query_row("SELECT name FROM projects WHERE id=?", [project], |r| {
            r.get(0)
        })?
    };
    let conclusion = if outcome == "target" {
        "仅代表本次程序记录的结果。"
    } else if plan["target"]
        .as_f64()
        .is_some_and(|n| crate::measurement::close_to_limit(best, n))
    {
        "摘要显示的是近似值。按原始记录仍未达到目标。"
    } else {
        "本次没有确认达到目标。"
    };
    let best = crate::measurement::summary(best);
    let body = if let Some(b) = plan.get("bench") {
        let note = match b["tool"].as_str() {
            Some("serial") => "已取得串口读数",
            Some("serial-demo") => "已生成虚拟串口样例，未连接实物",
            _ => "仿真已结束，结果不能替代实物验证",
        };
        format!("「{title}」{note}。在「{scope}」的侧栏打开「实验」，可查看设备和输出。")
    } else if plan["target"].is_null() {
        let values = observations(db, exp, metric, done)?;
        let end = match outcome {
            "flat" => "连续多轮没有刷新记录，已按计划停止。",
            "ended" => "程序提前结束。",
            _ => "",
        };
        format!(
            "实验「{title}」完成了 {done} 轮。{end}{values}\n\n在「{scope}」的侧栏打开「实验」，可查看每轮结果和程序。"
        )
    } else {
        format!(
            "实验「{title}」{reason}。共完成 {done} 轮，{metric}的最佳值为 {best}，出现在第 {step} 轮。{conclusion}\n\n在「{scope}」的侧栏打开「实验」，可查看程序、每轮记录和产物。"
        )
    };
    let key = format!("lab/{exp}");
    if let Some(room) = db
        .query_row(
            "SELECT d.room FROM experiments e JOIN turns t ON t.seq=e.turn
         JOIN discoveries d ON d.room=t.room WHERE e.id=?",
            [exp],
            |r| r.get::<_, i64>(0),
        )
        .optional()?
    {
        return discovery::results::publish(db, room, &key, &body);
    }
    let Some(room) = discovery::deliver(db, project, &key, "实验结果", &body)? else {
        return Ok(false);
    };
    if let Some(path) = db
        .query_row(
            "SELECT id FROM research_paths WHERE experiment=?",
            [exp],
            |r| r.get(0),
        )
        .optional()?
    {
        discovery::branches::connect(db, path, room)?;
    }
    Ok(true)
}
