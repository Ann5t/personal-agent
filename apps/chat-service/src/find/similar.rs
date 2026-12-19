//! Optional second pass over the same visible rows. No model calls or secondary
//! index. Return text from the message itself so the client can locate the hit.
use std::ops::Range;

pub(super) struct Query(Vec<Part>);
enum Part {
    Literal(String),
    Word(String),
    Han(Vec<char>),
}

fn han(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{20000}'..='\u{323af}')
}

impl Query {
    pub(super) fn new(terms: &[String]) -> Option<Self> {
        // Longer pasted text still has the full literal search.
        if terms.len() > 12 || terms.iter().map(String::len).sum::<usize>() > 384 {
            return None;
        }
        let mut parts = Vec::new();
        let mut flexible = false;
        for term in terms {
            let trimmed = term.trim_end_matches(['？', '?', '。']);
            if !trimmed.is_empty() && trimmed.chars().all(han) {
                let core = ["上次说的", "之前说的", "之前聊的", "上次聊的"]
                    .iter()
                    .find_map(|p| trimmed.strip_prefix(p))
                    .unwrap_or(trimmed);
                let core = ["来着", "吗", "呢"]
                    .iter()
                    .find_map(|p| core.strip_suffix(p))
                    .unwrap_or(core);
                let core = ["在哪里", "在哪儿", "是什么", "什么时候", "几点"]
                    .iter()
                    .find_map(|p| core.strip_suffix(p))
                    .unwrap_or(core);
                let chars: Vec<_> = ["几点", "什么时候", "在哪儿", "在哪里", "怎么"]
                    .iter()
                    .find_map(|p| core.split_once(p))
                    .filter(|(a, b)| a.chars().count() >= 2 && b.chars().count() >= 2)
                    .map(|(a, b)| a.chars().chain(b.chars()).collect())
                    .unwrap_or_else(|| core.chars().collect());
                if (4..=32).contains(&chars.len()) {
                    flexible = true;
                    parts.push(Part::Han(chars));
                    continue;
                }
                if core.chars().count() >= 2 && core != term {
                    flexible = true;
                    parts.push(Part::Literal(core.to_string()));
                    continue;
                }
            } else if (5..=48).contains(&term.len())
                && term.bytes().all(|b| b.is_ascii_alphabetic())
            {
                flexible = true;
                parts.push(Part::Word(term.clone()));
                continue;
            }
            parts.push(Part::Literal(term.clone()));
        }
        flexible.then_some(Self(parts))
    }

    pub(super) fn anchor(&self, text: &str) -> Option<String> {
        let lower = text.to_lowercase();
        let mut spans = Vec::new();
        for part in &self.0 {
            let span = match part {
                Part::Literal(needle) => {
                    let i = lower.find(needle)?;
                    i..i + needle.len()
                }
                Part::Word(needle) => lower
                    .match_indices(needle)
                    .next()
                    .map(|(i, s)| i..i + s.len())
                    .or_else(|| differing_word(&lower, needle))?,
                Part::Han(chars) => chinese(&lower, chars)?,
            };
            spans.push(span);
        }
        let first = spans.into_iter().min_by_key(|s| s.start)?;
        Some(lower[first].to_owned())
    }
}

fn differing_word(text: &str, query: &str) -> Option<Range<usize>> {
    let mut at = 0;
    for word in text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
        if word.len().abs_diff(query.len()) <= 1
            && word.bytes().all(|b| b.is_ascii_alphabetic())
            && near(word.as_bytes(), query.as_bytes())
        {
            return Some(at..at + word.len());
        }
        at += word.len();
        // Separators can be multibyte.
        if let Some(c) = text[at..].chars().next() {
            at += c.len_utf8();
        }
    }
    None
}

// A substitution, insertion, omission or adjacent swap. Linear, no edit matrix.
fn near<T: Eq>(a: &[T], b: &[T]) -> bool {
    let (a, b) = if a.len() >= b.len() { (a, b) } else { (b, a) };
    if a.len() - b.len() > 1 {
        return false;
    }
    let i = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    if i == b.len() {
        return true;
    }
    if a.len() > b.len() {
        return a[i + 1..] == b[i..];
    }
    a[i + 1..] == b[i + 1..]
        || (i + 1 < b.len() && a[i] == b[i + 1] && a[i + 1] == b[i] && a[i + 2..] == b[i + 2..])
}

fn chinese(text: &str, needle: &[char]) -> Option<Range<usize>> {
    let n = needle.len();
    let phrase: String = needle.iter().collect();
    if let Some(i) = text.find(&phrase) {
        return Some(i..i + phrase.len());
    }
    // One edit leaves at least one of the first two characters as a possible
    // start. Check whole spans, never edit across punctuation or identifiers.
    let mut slice = Vec::with_capacity(n + 1);
    for (start, c) in text.char_indices() {
        if c != needle[0] && c != needle[1] {
            continue;
        }
        slice.clear();
        slice.extend(text[start..].chars().take(n + 1).take_while(|&c| han(c)));
        for size in [n, n + 1, n - 1] {
            if let Some(part) = slice.get(..size)
                && near(part, needle)
            {
                return Some(start..start + part.iter().map(|c| c.len_utf8()).sum::<usize>());
            }
        }
    }
    // Two fragments can change order in a question. They must both occur
    // close together in one message; a repeated single bigram isn't evidence.
    for split in 2..=n - 2 {
        let left: String = needle[..split].iter().collect();
        let right: String = needle[split..].iter().collect();
        if left == right {
            continue;
        }
        for (i, _) in text.match_indices(&left) {
            let lo = text.ceil_char_boundary(i.saturating_sub(128 + right.len()));
            let hi = text.floor_char_boundary((i + left.len() + 128 + right.len()).min(text.len()));
            if text[lo..i].contains(&right) || text[i + left.len()..hi].contains(&right) {
                return Some(i..i + left.len());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    fn anchor(phrase: &str, text: &str) -> Option<String> {
        Query::new(
            &phrase
                .split_whitespace()
                .map(str::to_lowercase)
                .collect::<Vec<_>>(),
        )?
        .anchor(text)
    }
    #[test]
    fn finds_question_fragments_and_one_typo_on_actual_text() {
        assert_eq!(
            anchor("上次说的蓝桥集合几点来着？", "集合地点定在蓝桥南口。").as_deref(),
            Some("蓝桥")
        );
        assert_eq!(
            anchor("春游安徘", "周日春游安排已定").as_deref(),
            Some("春游安排")
        );
        assert_eq!(
            anchor("蓝桥集和地点", "周日蓝桥集合地点").as_deref(),
            Some("蓝桥集合地点")
        );
        assert_eq!(anchor("春游成行计划", "春游行程计划"), None);
        assert_eq!(
            anchor("春游行计划", "周日春游行程计划").as_deref(),
            Some("春游行程计划")
        );
        assert_eq!(
            anchor("PhoNez 18", "换了📱Phone 18 保护膜").as_deref(),
            Some("phone")
        );
        assert_eq!(anchor("phnoe", "📱Phone 已送达").as_deref(), Some("phone"));
    }
    #[test]
    fn protects_short_terms_ids_and_scope_of_a_question() {
        for (q, row) in [
            ("周日", "周一"),
            ("2026", "2025"),
            ("1.2.3", "1.2.4"),
            ("phone2", "phone3"),
            ("phnoe 17", "phone 18"),
            ("phnoe", "phone9"),
            ("codex", "code_9"),
            ("上次说的蓝桥集合几点来着？", "上次说的白塔时间没有变"),
            ("蓝桥集合", &format!("蓝桥{}集合", "哦".repeat(80))),
        ] {
            assert_eq!(anchor(q, row), None, "{q}");
        }
    }
}
