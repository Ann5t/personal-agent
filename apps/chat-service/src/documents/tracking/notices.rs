//! Resolve a *possible* connection for an older question. Only an explicit
//! request in document_tasks can reach the revision worker.
use super::*;

pub(crate) fn refresh(db: &Connection) -> Result<Vec<i64>> {
    if !db.query_row("SELECT EXISTS(SELECT 1 FROM exam_refresh)", [], |r| {
        r.get::<_, bool>(0)
    })? {
        return Ok(vec![]);
    }
    let rows = db
        .prepare_cached("DELETE FROM exam_refresh RETURNING room")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<_>>>();
    match rows {
        Ok(v) => Ok(v),
        Err(err) if err.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy) => {
            Ok(vec![])
        }
        Err(err) => Err(err.into()),
    }
}

fn similar(previous: &str, source: &str) -> bool {
    if limits::class(previous) != limits::class(source) {
        return false;
    }
    // Never use generic evidence such as "开卷考试" by itself.
    let mut previous = fold(previous);
    if let Some(id) = limits::class(&previous) {
        let class = id.chars().rev().collect::<String>() + "班";
        previous = previous.replace(&class, " ");
    }
    for filler in [
        "开卷",
        "闭卷",
        "资料",
        "考试",
        "帮我",
        "老师",
        "期末",
        "携带",
        "可以",
        "考场",
        "怎么",
        "准备",
        "本次",
        "允许",
        "通知",
        "复习",
        "整理",
        "一张",
        "双面",
        "只能",
        "课程",
        "打印",
        "要求",
        "正式",
        "班级",
        "这次",
        "今年",
        "看看",
        "是不是",
        "是什么",
    ] {
        previous = previous.replace(filler, " ");
    }
    let source = fold(source);
    previous
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| s.chars().count() >= 3)
        .any(|s| {
            s.chars()
                .collect::<Vec<_>>()
                .windows(3)
                .any(|window| source.contains(&window.iter().collect::<String>()))
        })
}

pub(in crate::documents) fn decorate(
    db: &Connection,
    room: i64,
    turns: &mut [Value],
) -> Result<()> {
    if !db.query_row("SELECT EXISTS(SELECT 1 FROM rooms r JOIN paper_notices n ON r.project=n.project WHERE r.id=? AND r.folder='inbox')",
        [room],|r|r.get::<_,bool>(0))?{return Ok(())}
    let mut q=db.prepare_cached("SELECT a.seq,a.prompt,n.turn,n.asset,n.part,b.room,
        CASE WHEN n.asset=0 THEN b.prompt ELSE p.body END,
        date('now','localtime'),coalesce(w.request,''),f.name
       FROM exam_topics x JOIN exam_messages a ON x.turn=a.seq AND a.room=x.room AND a.project=x.project
       JOIN paper_notices n ON n.project=a.project
       LEFT JOIN exam_messages b ON b.seq=n.turn AND b.project=n.project
       LEFT JOIN assets f ON f.id=n.asset AND f.project=n.project AND f.kind='text'
       LEFT JOIN passages p ON p.asset=f.id AND p.part=n.part
       LEFT JOIN document_tasks w ON w.id=(SELECT max(id) FROM document_tasks WHERE origin=a.seq AND kind='use')
       WHERE x.room=?1 AND (b.room IS NOT NULL AND b.seq>a.seq AND (n.project>0 OR b.room=?1)
       OR n.turn=0 AND f.room IS NULL AND n.project>0 AND EXISTS(
          SELECT 1 FROM document_ready d JOIN request_files k ON k.turn=a.seq AND d.signal>k.through WHERE d.asset=n.asset))
       AND (n.asset=0 OR p.body IS NOT NULL)
       AND (w.id IS NULL OR w.state IN ('open','running','check') AND w.deadline>unixepoch())
       ORDER BY n.id DESC,a.seq DESC LIMIT 56")?;
    let mut rows = q.query([room])?;
    let mut matched = HashSet::new();
    while let Some(row) = rows.next()? {
        let seq: i64 = row.get(0)?;
        let prompt: String = row.get(1)?;
        let turn: i64 = row.get(2)?;
        let asset: i64 = row.get(3)?;
        let text: String = row.get(6)?;
        if matched.contains(&(turn, asset))
            || limits::pages(&prompt).is_some()
            || limits::historical(&text, &row.get::<_, String>(7)?[..4])
            || !similar(&prompt, &text)
            || text.trim_end().ends_with(['?', '？'])
            || any(
                &text,
                &["如果", "假设", "模拟", "举例", "比如", "以往", "样例"],
            )
        {
            continue;
        }
        let Some(n) = limits::pages(&text) else {
            continue;
        };
        if asset > 0 && crate::versions::excludes_asset(db, room, asset)? {
            continue;
        }
        matched.insert((turn, asset));
        let request: String = row.get(8)?;
        let sure = limits::authority(&text)
            && n > 0
            && !any(
                &text,
                &["可能", "同学猜", "听说", "猜测", "网上说", "不确定", "传闻"],
            );
        if sure && limits::for_exam(&request) {
            continue;
        }
        let Some(item) = turns
            .iter_mut()
            .find(|v| v["seq"] == seq && v["document_notice"].is_null())
        else {
            continue;
        };
        let face = if n == 2 { "双面" } else { "单面" };
        let mut hint = if sure {
            format!("有一条相关通知，考场只可带一张 A4 纸（{face}）。")
        } else {
            "有人提到考场用纸的限制，来源或要求还需核实。".to_owned()
        };
        if !request.is_empty() && !limits::for_exam(&request) {
            hint.push_str("复习稿保持不变。")
        }
        if turn > 0 {
            item["notice_link"] = json!({"room":row.get::<_,i64>(5)?,"turn":turn});
        } else {
            let file: String = row.get(9)?;
            hint.push_str(&format!("\n《{file}》"));
            item["notice_link"] = json!({"asset":asset,"part":row.get::<_,i64>(4)?});
        }
        item["document_notice"] = json!(hint);
    }
    Ok(())
}
