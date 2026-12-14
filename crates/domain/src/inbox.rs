//! Local-only scheduling and conservative topic overlap. The local comparison
//! has no provider access. A match is a navigation suggestion, never an upload.
use crate::{Invalid, Result};
use agent_protocol::inbox::Policy;
use std::collections::BTreeSet;

pub mod documents;
pub mod evidence;
pub mod interests;
pub mod suggestions;

pub const DAY: i64 = 86_400_000;
pub const WINDOW: i64 = 30 * DAY;
pub const INTEREST_WINDOW: i64 = 180 * DAY;
pub fn validate(p: &Policy) -> Result<()> {
    if p.offline_pdf && p.cache_mib == 0 {
        return Err(Invalid("请填写助手可使用的缓存空间。"));
    }
    if (p.offline_extra && !p.offline_pdf)
        || (!p.network() && p.offline_pdf)
        || (!p.discovery() && p.discovery_history)
        || p.discovery_source.len() > 96
    {
        return Err(Invalid("请先选择助手可以使用的搜索来源。"));
    }
    if p.topic_model.is_some() && (!p.discovery() || !(1..=12).contains(&p.model_daily)) {
        return Err(Invalid(
            "请选择发现线索用的搜索来源，并设置每天最多调用模型 1 至 12 次。",
        ));
    }
    if !(-720..=840).contains(&p.offset_minutes)
        || !(1..=24).contains(&p.daily)
        || p.quiet_start > 23
        || p.quiet_end > 23
    {
        return Err(Invalid("请检查免打扰时间和每天的搜索次数。"));
    }
    Ok(())
}
pub fn day(p: &Policy, now: i64) -> i64 {
    (now + p.offset_minutes as i64 * 60_000).div_euclid(DAY)
}
pub fn quiet(p: &Policy, now: i64) -> bool {
    let hour = ((now + p.offset_minutes as i64 * 60_000).rem_euclid(DAY) / 3_600_000) as u8;
    let (start, end) = (p.quiet_start, p.quiet_end);
    if start > end {
        hour >= start || hour < end
    } else {
        hour >= start && hour < end
    }
}

/// Avoid surfacing generic requests, contact details, numbers or access keys
/// just because the same values were seen in two unrelated conversations.
pub fn phrases(text: &str) -> BTreeSet<String> {
    let mut pieces = BTreeSet::new();
    let mut compact: String = text.chars().take(420).collect::<String>().to_lowercase();
    if [
        "密钥",
        "账号",
        "身份证",
        "密码",
        "电话",
        "学号",
        "@",
        "http://",
        "https://",
        "sk-",
        "token=",
    ]
    .iter()
    .any(|s| compact.contains(s))
    {
        return pieces;
    }
    for word in [
        "我想",
        "我需要",
        "可不可以",
        "能不能",
        "能否",
        "帮我",
        "请问",
        "请你",
        "我觉得",
        "我们",
        "按照",
        "这个",
        "一下",
        "怎么",
        "需要",
        "问题",
        "应该",
        "可以",
        "给我",
        "还是",
        "一个",
        "有没有",
        "为什么",
        "想知道",
        "麻烦",
        "什么",
        "有没有办法",
        "这样",
        "换一个",
        "根据",
        "的",
        "关于",
        "你的",
        "参考",
        "现在",
        "能帮",
        "比较",
        "详细",
        "继续",
        "设计",
        "看看",
        "解释",
        "当前",
        "具体",
        "之前",
        "再来",
        "可以吗",
        "区别",
        "你好",
        "分析",
        "或者",
        "是否",
        "如何",
        "讨论",
    ] {
        compact = compact.replace(word, " ");
    }
    for word in compact.split(|c: char| !c.is_alphabetic()) {
        if word.is_empty() {
            continue;
        }
        if word.is_ascii() {
            if word.len() >= 8
                && word.len() <= 26
                && !crate::retrieval::stop_word(word)
                && !matches!(
                    word,
                    "something"
                        | "anything"
                        | "previous"
                        | "understand"
                        | "question"
                        | "possible"
                        | "information"
                        | "following"
                        | "computer"
                        | "implement"
                        | "calculate"
                        | "continue"
                        | "application"
                        | "different"
                        | "interesting"
                )
            {
                pieces.insert(word.to_owned());
            }
        } else {
            let chars: Vec<char> = word.chars().collect();
            for width in [10usize, 8, 6, 5] {
                for item in chars.windows(width).take(28) {
                    if item.iter().filter(|c| !c.is_ascii()).count() >= 4 {
                        pieces.insert(item.iter().collect());
                    }
                }
            }
        }
        if pieces.len() > 220 {
            break;
        }
    }
    pieces
}

pub fn overlap(a: &BTreeSet<String>, b: &BTreeSet<String>) -> Option<String> {
    a.intersection(b).max_by_key(|s| s.chars().count()).cloned()
}
pub fn viable(title: &str, excerpt: &str) -> bool {
    let joined = format!("{} {}", title, excerpt).to_lowercase();
    ![
        "已过期",
        "已失效",
        "已关闭申请",
        "已停止申请",
        "已结束",
        "已下架",
        "不再接受申请",
        "已截止",
        "报名截止了",
        "已招满",
        "expired",
        "no longer available",
        "applications are closed",
    ]
    .iter()
    .any(|s| joined.contains(s))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_midnight_and_quiet_hours() {
        let mut p = Policy {
            offset_minutes: 480,
            ..Policy::initial()
        };
        assert!(quiet(&p, 15 * 3_600_000));
        assert_eq!(day(&p, 16 * 3_600_000), 1);
        assert!(!quiet(&p, DAY));
        p.quiet_start = 13;
        p.quiet_end = 14;
        assert!(quiet(&p, 5 * 3_600_000));
        p.quiet_end = 13;
        assert!(!quiet(&p, 5 * 3_600_000));
        p.daily = 0;
        assert!(validate(&p).is_err());
    }
    #[test]
    fn common_phrases_are_not_interests() {
        let first = phrases("我想问一下关于非线性滤波器参数的问题");
        let second = phrases("怎么比较非线性滤波器的两种结构");
        assert_eq!(overlap(&first, &second).as_deref(), Some("非线性滤波器"));
        assert!(phrases("你好，请问你能不能帮我分析一下这个问题").is_empty());
        assert!(phrases("电话 18112345678 光学测试设计").is_empty());
        assert!(!viable("报名已截止", "更多信息"));
    }
}
