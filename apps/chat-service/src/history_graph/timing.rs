//! Event time is immutable. A time phrase is a reading aid, never a date
//! invented from insertion order, a verdict about history, or a new grant.
use super::*;

pub(crate) fn frame(text: &str, recorded: Option<i64>) -> Value {
    let (kind, effective) = hint(text.trim());
    json!({"kind":kind,"effective":effective,"recorded_at":recorded,"interpretation":"tentative"})
}

// Only describe one clear assertion. Leave narrative, examples, negation
// and multiple competing time anchors to the reader of the original.
fn hint(text: &str) -> (&'static str, Option<&str>) {
    let unknown = ("unknown", None);
    let has = |words: &[&str]| words.iter().any(|w| text.contains(w));
    if text.len() > 540
        || text.contains(['?', '？', '“', '”', '「', '」', '"', '\n'])
        || has(&[
            "如果",
            "假设",
            "可能",
            "假如",
            "比如",
            "听说",
            "要是",
            "猜测",
            "不确定",
            "不是听错",
            "没听错",
            "不是记错",
            "没卖",
            "没换",
            "没改",
            "打算",
            "是否",
            "准备",
            "要不要",
        ])
    {
        return unknown;
    }
    if has(&[
        "听错了",
        "认错了",
        "说错了",
        "误识别",
        "识别错",
        "记错了",
        "当时就不对",
        "一直没有",
        "从来没有",
        "从来没",
        "从未有过",
    ]) {
        return ("mistake", None);
    }
    let mut anchors = text
        .split(['，', ',', '。', '；', ';', '！', '!'])
        .filter_map(|piece| {
            if ["告诉你", "通知你", "才知道", "才听说"]
                .iter()
                .any(|w| piece.contains(w))
            {
                return None;
            }
            let list = [
                "上个星期",
                "上星期",
                "上周",
                "上个月",
                "上月",
                "去年",
                "前天",
                "昨天",
                "今天",
                "本周",
                "这周",
                "刚才",
                "现在",
                "目前",
                "如今",
                "从此",
                "以后",
            ];
            let mut found = list.iter().filter(|w| piece.contains(**w));
            let anchor = found.next()?;
            if found.next().is_some() {
                return Some(("", piece));
            }
            Some((*anchor, piece))
        });
    let first = anchors.next();
    if anchors.next().is_some() || matches!(first, Some(("", _))) {
        return unknown;
    }
    let (when, clause) = first.map_or((None, text), |(x, t)| (Some(x), t));
    if [
        "卖掉",
        "售出",
        "转手",
        "改用",
        "改成",
        "换成",
        "换了",
        "搬走",
        "到期了",
        "拆掉",
        "归还",
        "取消了",
        "更换",
        "已停用",
        "丢了",
        "坏了",
        "买了",
        "到货了",
        "收到过",
        "不再有",
    ]
    .iter()
    .any(|w| clause.contains(w))
    {
        return ("change", when);
    }
    if matches!(when, Some("现在" | "目前" | "如今")) {
        return ("current_only", when);
    }
    unknown
}

// Resolve only after the caller has authorized the turn. Never use a
// shortened excerpt, or borrow a clock from the latest review.
pub(crate) fn source(db: &Connection, seq: i64) -> Result<Value> {
    Ok(db
        .prepare_cached(
            "SELECT e.created,CASE WHEN length(t.prompt)<=180 THEN t.prompt ELSE '' END
        FROM history_events e JOIN turns t ON t.seq=e.turn
        WHERE e.turn=?1 AND e.kind='user' AND e.ref=?1",
        )?
        .query_row([seq], |r| Ok(frame(r.get_ref(1)?.as_str()?, r.get(0)?)))
        .optional()?
        .unwrap_or(Value::Null))
}
