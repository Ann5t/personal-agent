//! Local, bounded hints for short queries. Calendar and location questions
//! often share no words with the answer, even in a single language.
pub(super) fn stop_word(t: &str) -> bool {
    matches!(
        t,
        "the"
            | "this"
            | "that"
            | "these"
            | "those"
            | "what"
            | "is"
            | "are"
            | "we"
            | "it"
            | "can"
            | "please"
            | "do"
            | "does"
            | "did"
            | "to"
            | "of"
            | "in"
            | "my"
            | "our"
            | "you"
            | "on"
            | "for"
            | "at"
            | "how"
            | "when"
            | "where"
            | "which"
            | "and"
    )
}
fn has(text: &str, words: &[&str]) -> bool {
    words.iter().any(|w| text.contains(w))
}
fn has_time(text: &str) -> bool {
    has(
        text,
        &[
            "星期",
            "礼拜",
            "周一",
            "周二",
            "周三",
            "周四",
            "周五",
            "周六",
            "周日",
            "周天",
            "上午",
            "下午",
            "今晚",
            "早上",
            "晚上",
            "凌晨",
            "中午",
            "截止时间",
            "开场时间",
            "出发时间",
            "monday",
            "tuesday",
            "wednesday",
            "thursday",
            "friday",
            "saturday",
            "sunday",
            "morning",
            "evening",
            "afternoon",
            "deadline",
            "noon",
            "midnight",
        ],
    ) || text.as_bytes().windows(4).any(|v| {
        v[0].is_ascii_digit() && v[1] == b':' && v[2].is_ascii_digit() && v[3].is_ascii_digit()
    }) || text
        .as_bytes()
        .windows(3)
        .any(|v| v[0].is_ascii_digit() && matches!(&v[1..], b"pm" | b"am"))
        || text
            .as_bytes()
            .windows(4)
            .any(|v| v[0].is_ascii_digit() && matches!(&v[1..], b" pm" | b" am"))
}
pub(super) fn hints(question: &str, name: &str, text: &str) -> usize {
    let words = question
        .split(|ch: char| !ch.is_ascii_alphabetic())
        .filter(|s| !s.is_empty())
        .take(64)
        .collect::<Vec<_>>();
    let time = has(
        question,
        &[
            "何时",
            "几点",
            "哪天",
            "什么时候",
            "几号",
            "哪一天",
            "几月",
            "日程",
            "哪一日",
            "周几",
            "星期几",
            "what time",
            "what day",
            "what date",
            "which day",
        ],
    ) || words
        .iter()
        .any(|t| matches!(*t, "when" | "schedule" | "deadline" | "timetable"));
    let location = has(
        question,
        &[
            "哪里",
            "在那儿",
            "在哪",
            "哪儿",
            "地址",
            "地点",
            "什么地方",
            "何处",
        ],
    ) || words
        .iter()
        .any(|t| matches!(*t, "where" | "venue" | "location" | "address"));
    let matches = |body: &str| {
        (time && has_time(body))
            || (location
                && has(
                    body,
                    &[
                        "地址", "地点", "位于", "会场", "校区", "场地", "场馆", "教室", "venue",
                        "location", "address", "room ", "hall ",
                    ],
                ))
    };
    if matches(name) {
        5
    } else if matches(text) {
        2
    } else {
        0
    }
}
#[cfg(test)]
mod tests {
    use crate::relevance;
    #[test]
    fn ordinary_cross_language_questions_can_find_a_time_or_location() {
        assert!(relevance("When do we meet?", "通知.txt", "下周四上午九点开场") > 0);
        assert!(relevance("什么时候到？", "notice", "Arrive after 18:30.") > 0);
        assert!(relevance("Where is it?", "安排", "地点在报告厅。") > 0);
        assert_eq!(
            relevance("When do we meet?", "notes", "The office has a new door."),
            0
        );
        assert_eq!(
            relevance("时间复杂度怎么算？", "安排", "下周四上午九点开场"),
            0
        );
        assert_eq!(
            relevance("How does this work?", "预算", "下周四上午九点开场"),
            0
        );
    }
}
