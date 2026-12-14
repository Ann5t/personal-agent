//! Derive short public queries locally, after separate consent. Never use AI
//! output, document content, profile data, links or open-ended text as a query.
use crate::web;
use std::collections::BTreeSet;

const EVENT: &str = "报名 通知";
const JOB: &str = "实习 招聘";
const OFFER: &str = "优惠 活动";

pub(super) fn sensitive(input: &str) -> bool {
    let s = input.to_lowercase();
    s.chars().count() > 4096
        || s.contains(['@', '\\', '/', '=', '_', '#', '\u{60}', '{', '}', ':', '：'])
        || s.split(|c: char| !c.is_ascii_digit()).any(|n| n.len() >= 6)
        || [
            "隐私",
            "私人",
            "保密",
            "内部",
            "学号",
            "身份证",
            "账号",
            "密码",
            "地址",
            "住址",
            "联系方式",
            "姓名",
            "电话",
            "邮箱",
            "密钥",
            "邀请码",
            "验证码",
            "手机号",
            "不要",
            "不联网",
            "别查",
            "别搜",
            "别推荐",
            "别提醒",
            "别跟进",
            "不再",
            "不想",
            "不需要",
            "不感兴趣",
            "不参加",
            "不关心",
            "不关注",
            "不用",
            "屏蔽",
            "退出",
            "取消",
            "忽略",
            "token",
            "secret",
            "sk-",
            "bearer",
            "password",
        ]
        .iter()
        .any(|part| s.contains(part))
}

fn name_before(mut name: &str) -> &str {
    for marker in [
        "提到",
        "提过",
        "问过",
        "聊过",
        "这个",
        "那个",
        "一下",
        "请问",
        "看看",
        "了解",
        "打算",
        "计划",
        "打听",
        "感兴趣的",
        "参加",
        "报名",
        "准备",
        "关注",
        "关心",
        "在意",
        "听说",
        "还有",
        "考虑",
        "如何看",
        "说说",
        "记得",
        "今年",
        "明年",
        "关于",
        "有关",
        "最近",
        "发布",
        "打算去",
        "应聘",
        "投递",
        "考虑买",
        "想买",
        "换成",
        "想换",
        "有没有",
        "什么",
        "然后",
        "顺便",
        "顺手",
        "请查",
        "去",
        "买",
        "找",
        "查",
        "问",
        "聊",
        "想",
        "看",
        "说",
        "的",
        "和",
        "或",
        "是",
        "有",
        "个",
    ] {
        if let Some((_, tail)) = name.rsplit_once(marker)
            && !tail.trim().is_empty()
        {
            name = tail
        }
    }
    name.trim()
}

pub(super) fn add(found: &mut BTreeSet<String>, name: &str, intent: &str) {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if !(2..=22).contains(&name.chars().filter(|c| c.is_alphabetic()).count())
        || name.chars().count() > 26
        || !name.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || ('\u{4e00}'..='\u{9fff}').contains(&c)
                || matches!(c, ' ' | '+' | '-')
        })
        || name
            .split(|c: char| !c.is_ascii_digit())
            .any(|p| p.len() > 4)
        || name
            .split(|c: char| !c.is_ascii_alphabetic())
            .any(|p| p.len() > 16)
        || [
            "你",
            "我",
            "他",
            "她",
            "同学",
            "先生",
            "老师",
            "公司里",
            "咱们",
            "没有",
            "知道",
            "之前",
            "这边",
            "想法",
            "一场",
            "那个",
            "这次",
            "怎么",
            "报名",
            "名字",
            "不懂",
            "随便",
            "安排",
            "试试",
            "抽空",
            "准备",
            "顺手",
            "能否",
            "要不要",
            "比较",
            "保温杯",
            "玻璃杯",
            "陶瓷杯",
            "喝水杯",
            "咖啡杯",
            "马克杯",
            "奖杯",
        ]
        .iter()
        .any(|s| name.contains(s))
    {
        return;
    }
    let terms = format!("{name} {intent}");
    if web::public_terms(&terms).is_ok() {
        found.insert(terms);
    }
}

fn events(phrase: &str, found: &mut BTreeSet<String>) {
    for suffix in [
        "杯",
        "竞赛",
        "大赛",
        "挑战赛",
        "锦标赛",
        "马拉松",
        "博览会",
        "展览会",
        "研讨会",
        "交流会",
        "峰会",
        "学术会议",
        "音乐节",
        "艺术节",
    ] {
        for (at, _) in phrase.match_indices(suffix) {
            let name = name_before(&phrase[..at + suffix.len()]);
            let stem = name.trim_end_matches(suffix);
            if stem.chars().filter(|c| c.is_alphabetic()).count() >= 2
                && !matches!(
                    stem,
                    "大学生"
                        | "专业"
                        | "全国"
                        | "大型"
                        | "学校"
                        | "参加"
                        | "物理"
                        | "数学"
                        | "学科"
                        | "一个"
                        | "一种"
                )
                && (suffix != "杯"
                    || !phrase[at + suffix.len()..]
                        .starts_with(['子', '水', '茶', '酒', '咖', '饮', '牛', '奶', '垫']))
            {
                add(found, name, EVENT);
            }
        }
    }
    if ["参赛", "参加", "报名"].iter().any(|w| phrase.contains(w))
        && let Some((prefix, _)) = phrase.split_once('赛')
    {
        let name = name_before(&phrase[..prefix.len() + '赛'.len_utf8()]);
        if name.chars().count() >= 3
            && !["比赛", "竞赛", "大赛", "决赛", "初赛", "复赛"]
                .iter()
                .any(|s| name.ends_with(s))
        {
            add(found, name, EVENT)
        }
    }
}

pub fn extract(text: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    if sensitive(text) {
        return found;
    }
    let job = ["实习", "招聘", "校招", "暑期岗位"]
        .iter()
        .any(|s| text.contains(s));
    let sale = ["买", "降价", "优惠", "促销", "比价", "补贴"]
        .iter()
        .any(|s| text.contains(s));
    for phrase in text.split([
        '，', '。', '；', ',', '.', ';', '\n', '！', '!', '？', '?', '、', '（', '）', '(', ')',
        '“', '”', '「', '」', '《', '》', '"',
    ]) {
        if phrase.is_empty() {
            continue;
        }
        events(phrase, &mut found);
        if job {
            for suffix in [
                "科技",
                "集团",
                "银行",
                "大学",
                "研究所",
                "股份有限公司",
                "实验室",
            ] {
                if let Some((prefix, _)) = phrase.split_once(suffix) {
                    let name = name_before(&phrase[..prefix.len() + suffix.len()]);
                    if name.trim_end_matches(suffix).chars().count() >= 2 {
                        add(&mut found, name, JOB)
                    }
                }
            }
        }
        if sale {
            let mut candidate = phrase;
            for end in [
                "优惠",
                "降价",
                "价格",
                "促销",
                "补贴",
                "怎么样",
                "多少钱",
                "啥时候",
                "有没有",
                "比价",
                "值得",
                "手机",
                "电脑",
                "吗",
                "呢",
            ] {
                if let Some((prefix, _)) = candidate.split_once(end)
                    && !prefix.is_empty()
                {
                    candidate = prefix
                }
            }
            let name = name_before(candidate).trim_end_matches(['的', '有', '了', '吗']);
            if name.chars().any(|c| c.is_ascii_digit())
                && name.chars().filter(|c| !c.is_ascii()).count() <= 6
                && !name.starts_with(|c: char| c.is_ascii_digit())
                && !name.contains(['元', '年'])
                && !name.contains("预算")
                && !name.ends_with(['号', '款', '件', '个', '折', '天', '日', '月', '杯'])
            {
                add(&mut found, name, OFFER);
            }
        }
    }
    if found.len() > 3 {
        found.clear();
    }
    found
}

pub(super) fn compact(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// A search engine's ranking alone is insufficient to notify the user.
pub fn matches(terms: &str, title: &str, excerpt: &str, now: i64) -> bool {
    let Some(name) = [EVENT, JOB, OFFER]
        .into_iter()
        .find_map(|intent| terms.strip_suffix(intent)?.strip_suffix(' '))
    else {
        return super::suggestions::matches(terms, title, excerpt, now);
    };
    let body = format!("{title} {excerpt}");
    let evidence: &[&str] = if terms.ends_with(EVENT) {
        &[
            "参赛",
            "赛程",
            "通知",
            "报名",
            "指南",
            "章程",
            "公告",
            "入围",
            "名单",
            "赛题",
            "赛区",
            "日程",
            "征集",
            "邀请函",
            "时间安排",
            "获奖",
            "开幕",
        ]
    } else if terms.ends_with(JOB) {
        &["招聘", "实习生", "校招", "岗位", "招募"]
    } else {
        &["降价", "优惠", "满减", "促销", "补贴", "立减", "特价"]
    };
    if !super::viable(title, excerpt)
        || !compact(title).contains(&compact(name))
        || !evidence.iter().any(|w| body.contains(w))
        || [
            "活动回顾",
            "往届回顾",
            "历史回顾",
            "历年真题",
            "出售账号",
            "代报名",
            "培训广告",
            "内部渠道",
            "优惠码推广",
        ]
        .iter()
        .any(|w| body.contains(w))
    {
        return false;
    }
    let Ok(at) = time::OffsetDateTime::from_unix_timestamp(now.div_euclid(1000)) else {
        return false;
    };
    let year = body
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| s.len() == 4 && s.starts_with("20"))
        .filter_map(|s| s.parse::<i32>().ok())
        .filter(|y| *y <= at.year() + 2)
        .max();
    year.is_none_or(|y| y >= at.year())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn only(text: &str) -> Vec<String> {
        extract(text).into_iter().collect()
    }
    #[test]
    fn incidental_public_names_not_phrases() {
        assert_eq!(
            only("我在准备光学实验，顺手问过宇瞳杯怎么报名。"),
            ["宇瞳杯 报名 通知"]
        );
        assert_eq!(
            only("我可能要参加光电赛，顺便问一下语图杯。"),
            ["光电赛 报名 通知", "语图杯 报名 通知"]
        );
        assert_eq!(only("想去青鸟科技找暑期实习"), ["青鸟科技 实习 招聘"]);
        assert_eq!(
            only("想买 Nova 80 Pro，有优惠吗？"),
            ["Nova 80 Pro 优惠 活动"]
        );
        assert_eq!(
            only("我要参加星辰挑战赛，怎么报名"),
            ["星辰挑战赛 报名 通知"]
        );
        for s in [
            "换个保温杯",
            "我想找实习",
            "随口问问",
            "不要关注星河杯",
            "星河杯电话 12345678",
            "内部星河杯",
            "星河杯 https://demo.example",
            "给我倒一杯茶",
            "我的密码是星河杯",
            "宇瞳杯 13812345678",
            "我和同学的私人讨论",
            "大学生竞赛",
            "我的邀请码ABC123是星河杯",
        ] {
            assert!(extract(s).is_empty(), "{s}");
        }
    }
    #[test]
    fn timely_named_results() {
        let now = 1_797_120_000_000;
        assert!(matches(
            "宇瞳杯 报名 通知",
            "2026 年「宇瞳杯」参赛通知",
            "",
            now
        ));
        assert!(matches("宇瞳杯 报名 通知", "关于宇瞳杯的通知", "", now));
        assert!(!matches(
            "宇瞳杯 报名 通知",
            "2020年宇瞳杯报名通知",
            "",
            now
        ));
        assert!(!matches(
            "宇瞳杯 报名 通知",
            "别的项目报名通知",
            "提到了宇瞳杯",
            now
        ));
        assert!(!matches("宇瞳杯 报名 通知", "宇瞳杯新手介绍", "", now));
        assert!(!matches("宇瞳杯 报名 通知", "宇瞳杯报名已结束", "", now));
    }
}
