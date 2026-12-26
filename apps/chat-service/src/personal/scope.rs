//! A project-specific statement stays in the original conversation. The model
//! cannot make it portable by quoting a different sentence from the same turn.

// A retraction discards earlier candidates without opting out of a replacement.
pub(super) fn withdraws(text: &str) -> bool {
    let text = text.trim_start();
    [
        "撤回刚才",
        "撤回上一",
        "刚才那句作废",
        "上一句作废",
        "刚才说错了",
        "我刚才说错了",
        "取消刚才的更正",
        "刚才的更正作废",
        "算了不改了",
    ]
    .iter()
    .any(|prefix| text.starts_with(prefix))
}

pub(super) fn restricted(text: &str) -> bool {
    let text = text
        .chars()
        .filter(|c| {
            !c.is_whitespace()
                && !matches!(c, '\'' | '’' | '\u{200b}' | '*' | '_' | '“' | '”' | '-')
        })
        .flat_map(char::to_lowercase)
        .collect::<String>();
    const OPT_OUT: &[&str] = &[
        "别记",
        "不要记",
        "不需要记",
        "不用记",
        "不要保存",
        "别保存",
        "不存入",
        "不入记忆",
        "请勿记",
        "不许记",
        "不要跨",
        "别跨",
        "不跨项目",
        "不要用于其他",
        "仅限本次",
        "仅限当前",
        "仅限这次",
        "只限这次",
        "这次例外",
        "勿沿用",
        "不要沿用",
        "不要带到",
        "不要带去",
        "不适用于其他",
        "不代表我的偏好",
        "不是长期偏好",
        "dontremember",
        "donotremember",
        "dontsave",
        "donotsave",
        "privateonly",
        "donotstore",
        "dontstore",
        "keepthisprivate",
        "notageneralpreference",
        "dontcarry",
        "dontreuse",
        "donotreuse",
        "notinotherprojects",
        "notforotherprojects",
        "onlythistime",
        "thistimeonly",
        "justthistime",
        "onceonly",
        "onlyhere",
    ];
    if OPT_OUT.iter().any(|s| text.contains(s)) {
        return true;
    }
    // Require both a restriction and a scope. Merely mentioning a project or
    // saying "I only drink tea" does not make a statement local.
    text.split(['。', '！', '？', '!', '?', '.', ';', '；'])
        .any(|part| {
            let has = |words: &[&str]| words.iter().any(|word| part.contains(word));
            (has(&[
                "仅",
                "只限",
                "局限",
                "只在",
                "只对",
                "只适用",
                "只用于",
                "只用在",
                "只针对",
                "只放在",
                "只算",
                "只有",
                "专属",
                "特有",
                "特殊要求",
                "only",
                "justfor",
                "specificto",
                "scopedto",
                "limitedto",
            ]) && has(&[
                "项目",
                "工程",
                "任务",
                "课程",
                "门课",
                "作业",
                "课题",
                "报告",
                "客户",
                "对话",
                "聊天",
                "会话",
                "本次",
                "这次",
                "这轮",
                "当前",
                "本轮",
                "这里",
                "这份",
                "这个",
                "project",
                "task",
                "course",
                "assignment",
                "client",
                "report",
                "conversation",
                "thischat",
                "session",
                "thread",
                "thisone",
                "thisturn",
            ])) || (has(&[
                "其他项目",
                "别的项目",
                "其它项目",
                "其他对话",
                "以后",
                "其他地方",
            ]) && has(&[
                "别用",
                "别再用",
                "不要用",
                "不再用",
                "不适用",
                "不要照搬",
                "不沿用",
                "别沿用",
            ]))
        })
}
