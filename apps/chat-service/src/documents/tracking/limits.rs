//! Recognize *constraints*, never authority. A notice can narrow an
//! existing assignment. It cannot convert a study guide into an assignment
//! to prepare a new document, publish to a group or take an exam.
use super::*;
use inputs::{Input, Task};

fn plain(raw: &str) -> String {
    raw.to_lowercase()
        .replace("ａ４", "a4")
        .replace('１', "1")
        .split_whitespace()
        .collect()
}

// Some(0) means that the source mentions paper but is not specific enough
// to apply. No side count is inferred from "one sheet".
pub(super) fn pages(raw: &str) -> Option<i64> {
    let s = plain(raw);
    if !s.contains("a4") && !any(&s, &["一张纸", "1张纸", "一页纸", "资料纸", "开卷纸"])
    {
        return None;
    }
    if !any(
        &s,
        &[
            "一张",
            "1张",
            "一页",
            "1页",
            "单张",
            "一面",
            "双面",
            "正反",
            "资料纸",
            "携带",
            "限带",
        ],
    ) {
        return None;
    }
    if !any(&s, &["一张", "1张", "一页", "1页", "单张"])
        || !s.contains("a4")
        || any(
            &s,
            &[
                "十一张",
                "11张",
                "21张",
                "11页",
                "两张",
                "2张",
                "禁止",
                "不允许",
                "不能带",
                "不准",
                "不得",
                "取消",
                "不限制",
                "不限",
                "不再",
                "不可",
                "手写",
                "手抄",
                "样张",
                "原来",
                "之前",
            ],
        )
    {
        return Some(0);
    }
    if unresolved_sides(&s) {
        return Some(0);
    }
    let both = any(&s, &["双面", "正反面", "正反两面", "两面打印"])
        || ["正反都", "两面都"].iter().any(|prefix| {
            s.match_indices(prefix).any(|(i, _)| {
                let tail = &s[i + prefix.len()..];
                let allowed = tail
                    .strip_prefix("可以")
                    .or_else(|| tail.strip_prefix("能"))
                    .or_else(|| tail.strip_prefix('可'))
                    .unwrap_or(tail);
                allowed.starts_with('印') || allowed.starts_with("打印")
            })
        });
    let one = any(
        &s,
        &[
            "单面",
            "仅正面",
            "只准正面",
            "只用一面",
            "只能用一面",
            "一页",
            "1页",
        ],
    );
    Some(match (both, one) {
        (true, false) => 2,
        (false, true) => 1,
        _ => 0,
    })
}

fn unresolved_sides(s: &str) -> bool {
    // A mention of "双面" in a refusal or a question is not permission to
    // print on both sides. Do not infer permission for the reverse rule
    // either. Keep unrelated clauses (e.g. no calculators) independent.
    let mut after_side = false;
    for clause in s
        .split(['，', ',', '。', '；', ';', '！', '!'])
        .filter(|s| !s.is_empty())
    {
        let mentions_side = any(
            clause,
            &["双面", "单面", "正反", "两面", "一面", "正面", "反面"],
        );
        if mentions_side
            && (clause.ends_with(['么', '吧', '呢'])
                || any(
                    clause,
                    &[
                        "不",
                        "没",
                        "别印",
                        "未定",
                        "待定",
                        "能否",
                        "是否",
                        "可否",
                        "吗",
                        "？",
                        "?",
                        "还得问",
                        "还要问",
                        "再问问",
                    ],
                ))
        {
            return true;
        }
        // A pause can come before the qualification ("双面这事，老师还没定").
        // Only carry it over to a continuation, not to a new subject.
        if after_side {
            let mut rest = clause;
            for prefix in ["不过", "但是", "这个", "这事", "老师", "我", "说", "还"] {
                rest = rest.strip_prefix(prefix).unwrap_or(rest);
            }
            if [
                "没定",
                "没说",
                "没确认",
                "待定",
                "不行",
                "不让",
                "不清楚",
                "得问",
                "要问",
                "再问问",
            ]
            .iter()
            .any(|v| rest.starts_with(v))
            {
                return true;
            }
        }
        after_side = mentions_side;
    }
    false
}

pub(super) fn for_exam(request: &str) -> bool {
    let s = plain(request);
    any(
        &s,
        &[
            "考场",
            "开卷资料",
            "开卷考试资料",
            "考试速查",
            "考试携带",
            "带去考",
            "带到考",
            "考试时用",
            "考试用的",
            "考试用资料",
            "考试可带",
            "进考场",
            "允许携带",
            "考试小抄",
        ],
    ) && !any(
        &s,
        &[
            "只供复习",
            "平时复习",
            "不要考场",
            "不带",
            "不用带",
            "不进考场",
            "不做考场",
            "不用考场",
            "不用于",
            "只要长稿",
            "仅复习",
            "只在考前",
            "不是考场",
        ],
    )
}

pub(super) fn authority(s: &str) -> bool {
    any(
        s,
        &[
            "正式通知",
            "教务处",
            "学院通知",
            "任课老师",
            "老师通知",
            "老师刚说",
            "老师说",
            "老师确认",
            "老师发",
            "老师要求",
            "考务通知",
            "正式要求",
            "监考通知",
            "official notice",
        ],
    ) && !any(
        s,
        &[
            "伪造",
            "模仿",
            "拟一份",
            "不是通知",
            "不是正式",
            "非正式",
            "未经证实",
            "好像",
            "据说",
            "转述一下猜测",
            "不一定",
            "未确认",
            "道听途说",
            "小道消息",
            "开玩笑",
            "演示",
            "假通知",
            "仿写",
        ],
    )
}
pub(super) fn historical(raw: &str, end: &str) -> bool {
    if any(
        raw,
        &[
            "往年",
            "前几年",
            "上次",
            "去年",
            "前年",
            "历年",
            "上学期",
            "上届",
            "旧通知",
            "早期通知",
            "已作废",
            "过期",
            "往届",
        ],
    ) {
        return true;
    }
    let Some(year) = end.get(..4).and_then(|v| v.parse::<i32>().ok()) else {
        return false;
    };
    let raw = plain(raw);
    for (idx, _) in raw.match_indices("20") {
        let Some(y) = raw.get(idx..idx + 4).and_then(|s| s.parse::<i32>().ok()) else {
            continue;
        };
        let tail = &raw[idx + 4..];
        if tail.starts_with(['年', '届', '-', '/']) && y != year {
            // A school year can straddle January. Require a separate check
            // instead of inferring applicability from either end of it.
            return true;
        }
        if let Some(d) = raw.get(idx..idx + 10)
            && d.is_ascii()
            && d.as_bytes()[4] == b'-'
            && d.as_bytes()[7] == b'-'
            && d[8..].bytes().all(|b| b.is_ascii_digit())
            && end.len() == 10
            && d != end
        {
            return true;
        }
    }
    false
}

pub(super) fn class(raw: &str) -> Option<String> {
    for (i, _) in raw.match_indices('班') {
        let digits = raw[..i]
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_digit() || "一二三四五六七八九十零〇两".contains(*c))
            .collect::<String>();
        if !digits.is_empty() {
            return Some(digits);
        }
    }
    None
}

pub(super) fn applicable(raw: &str, t: &Task) -> Option<i64> {
    if !schedule::notice(raw, t)
        || historical(raw, &t.end)
        || class(&t.request).is_some_and(|id| class(raw).as_ref() != Some(&id))
    {
        return None;
    }
    match pages(raw) {
        None => Some(0),
        Some(0) => None,
        Some(n)
            if authority(raw)
                && for_exam(&t.request)
                && any(raw, &["考", "限带", "携带", "开卷"]) =>
        {
            Some(n)
        }
        _ => None,
    }
}

// A file can have a cover, a class list and a rule on separate pages.
// Search the indexed text and give the actual rule to the reader. Do not
// hand it the cover and assume a later passage contains the restriction.
pub(super) fn file(db: &Connection, a: &Input, t: &Task) -> Result<Option<(i64, i64)>> {
    let mut q=db.prepare_cached("SELECT part,body FROM passages WHERE asset=?1 AND
        (part=1 OR part BETWEEN ?2-1 AND ?2+1 OR instr(lower(body),'a4') OR instr(body,'Ａ４') OR instr(body,'张纸')) ORDER BY part LIMIT 12")?;
    let mut rows = q.query([a.asset, a.part])?;
    let mut combined = String::new();
    let mut proof = None;
    while let Some(row) = rows.next()? {
        let body: String = row.get(1)?;
        if pages(&body).is_some_and(|n| n > 0) {
            proof = Some(row.get(0)?)
        }
        combined.push_str(&body);
        combined.push('\n');
    }
    Ok(match applicable(&combined, t) {
        Some(0) => Some((a.part, 0)),
        Some(n) => proof.map(|part| (part, n)),
        _ => None,
    })
}
