use crate::{Invalid, Result, relevance};

pub fn pdf_text(pages: &[String]) -> Result<String> {
    if pages.len() > 240 || pages.iter().map(|s| s.chars().count()).sum::<usize>() > 400_000 {
        return Err(Invalid("PDF 的文字索引过长，请减少页数。"));
    }
    let value = pages
        .iter()
        .map(|s| s.replace(['\0', '\x0C'], " "))
        .collect::<Vec<_>>()
        .join("\x0C");
    Ok(if value.trim().is_empty() {
        String::new()
    } else {
        value
    })
}

/// Return the pages explicitly requested, in reading order. Never substitute
/// page one when a reader asks for a page outside the local text index.
pub fn page_requests(question: &str) -> Vec<usize> {
    use std::sync::LazyLock;
    static PAGES: LazyLock<regex_lite::Regex> = LazyLock::new(|| {
        regex_lite::Regex::new(
        r"(?i)(?:第?\s*([0-9零〇一二两三四五六七八九十百千]{1,7})(?:\s*[-~—–至到]\s*第?\s*([0-9零〇一二两三四五六七八九十百千]{1,7}))?\s*页|\b(?:p(?:ages?|p)?\.?)\s*([0-9]{1,7})(?:\s*[-–]\s*([0-9]{1,7}))?)").unwrap()
    });
    let mut result = vec![];
    for m in PAGES.captures_iter(question) {
        // “下一页” and “这一页” are relative references. The numeral here
        // counts pages, it does not name page one.
        if let Some(number) = m.get(1) {
            let before = question[..number.start()].trim_end();
            if before.ends_with([
                '上', '下', '前', '后', '这', '那', '每', '哪', '几', '过', '翻', '隔', '看', '读',
                '共', '另', '有', '了', '面',
            ]) && !number.as_str().starts_with(|c: char| c.is_ascii_digit())
                && m.get(2).is_none()
            {
                continue;
            }
        }
        let parse = |n| m.get(n).and_then(|v| page_number(v.as_str()));
        let Some(first) = parse(1).or_else(|| parse(3)) else {
            continue;
        };
        let end = parse(2).or_else(|| parse(4)).unwrap_or(first).max(first);
        for page in first..=end {
            if !result.contains(&page) {
                result.push(page)
            }
            if result.len() == 6 {
                return result;
            }
        }
    }
    result
}

fn page_number(s: &str) -> Option<usize> {
    if let Ok(n) = s.parse() {
        return (n > 0).then_some(n);
    }
    let (mut value, mut digit) = (0, 0);
    for ch in s.chars() {
        match ch {
            '十' | '百' | '千' => {
                value += digit.max(1)
                    * match ch {
                        '千' => 1000,
                        '百' => 100,
                        _ => 10,
                    };
                digit = 0;
            }
            '两' => digit = 2,
            '〇' => digit = 0,
            _ => digit = digit * 10 + "零一二三四五六七八九".chars().position(|d| d == ch)?,
        }
    }
    (value + digit > 0).then_some(value + digit)
}

fn best_window(text: &str, question: &str, limit: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= limit {
        return text.to_owned();
    }
    let width = limit.clamp(1, 1200);
    let mut best = (0, 0);
    for (index, chunk) in chars.chunks(width).enumerate() {
        let score = relevance(question, "", &chunk.iter().collect::<String>());
        if score > best.1 {
            best = (index * width, score);
        }
    }
    let start = best
        .0
        .saturating_sub((limit - width) / 2)
        .min(chars.len() - limit);
    format!(
        "（节选）\n{}",
        chars[start..start + limit].iter().collect::<String>()
    )
}

/// Replying with an exact passage is a request to verify a fact. The extracted
/// passage belongs next to the answer even if a small model paraphrases it.
pub fn wants_passage(question: &str) -> bool {
    let lower = question.to_lowercase();
    if [
        "不用引用",
        "不要引用",
        "不必引用",
        "不需要原文",
        "不要原文",
        "don't quote",
        "do not quote",
    ]
    .iter()
    .any(|s| lower.contains(s))
    {
        return false;
    }
    [
        "引用原文",
        "引用原句",
        "原句",
        "原话",
        "逐字",
        "原文是",
        "原文怎么",
        "原文哪里",
        "怎么写的",
        "原文摘录",
        "给我原文",
        "贴出原文",
        "完整原文",
        "original sentence",
        "exact wording",
        "quote the",
        "verbatim",
    ]
    .iter()
    .any(|s| lower.contains(s))
        || (lower.contains("原文") && (lower.contains("引用") || lower.contains("给出")))
}

/// No headers, neighbouring PDF pages, OCR warnings, reflow or ellipses are
/// admissible as quotes. Match against both the source and the delivered text.
pub fn source_passage(
    question: &str,
    page: Option<usize>,
    original: &str,
    delivered: &str,
) -> (String, bool) {
    let text = if delivered.contains(original) {
        original
    } else if original.contains(delivered) {
        delivered
    } else {
        let local = if let Some(n) = page {
            delivered
                .strip_prefix(&format!("第 {n} 页\n"))
                .unwrap_or("")
        } else {
            delivered
        };
        local
            .strip_prefix("（节选）\n")
            .filter(|part| original.contains(*part))
            .unwrap_or("")
    }
    .trim();
    if text.is_empty() {
        return (String::new(), false);
    }
    let asked = wants_passage(question);
    let limit = if asked { 220 } else { 112 };
    if text.chars().count() <= limit {
        return (text.to_owned(), asked);
    }
    // Shortlist the requested paragraph before comparing sentences. Cap work
    // even for an index made of thousands of very short fragments.
    let nearby = best_window(text, question, 1800);
    let nearby = nearby.strip_prefix("（节选）\n").unwrap_or(&nearby);
    let best = nearby
        .split_inclusive(['。', '！', '？', '\n', '\x0c'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .enumerate()
        .map(|(i, s)| (relevance(question, "", s), std::cmp::Reverse(i), s))
        .max();
    let Some((score, _, best)) = best else {
        return (String::new(), false);
    };
    let chosen = if score > 0 && best.chars().count() <= limit {
        best.to_owned()
    } else {
        best_window(nearby, question, limit)
    };
    let fragment = chosen.strip_prefix("（节选）\n").unwrap_or(&chosen).trim();
    (
        fragment.to_owned(),
        asked && score > 0 && !fragment.is_empty(),
    )
}

/// Keep page order even when a late page matched. Never synthesize absent pages.
pub fn excerpt(
    text: &str,
    question: &str,
    limit: usize,
    pdf: bool,
    preferred: Option<usize>,
) -> (String, Option<usize>) {
    if limit == 0 {
        return (String::new(), None);
    }
    if !pdf {
        return (best_window(text, question, limit), None);
    }
    let pages: Vec<_> = text.split('\x0C').collect();
    let explicit = page_requests(question).first().copied().or(preferred);
    if let Some(n) = explicit.filter(|n| *n > pages.len()) {
        return (
            format!("本地已有的文字索引不含第 {n} 页，勿根据其他页推断此页。"),
            Some(n),
        );
    }
    let best = if let Some(n) = explicit.filter(|n| *n > 0 && *n <= pages.len()) {
        n - 1
    } else {
        pages
            .iter()
            .enumerate()
            .max_by_key(|(i, part)| {
                (
                    relevance(question, "", part),
                    !part.trim().is_empty(),
                    std::cmp::Reverse(*i),
                )
            })
            .map_or(0, |(i, _)| i)
    };
    let label = |i: usize, body: &str| format!("第 {} 页\n{}", i + 1, body);
    let whole = text.chars().count() + pages.len() * 10 <= limit;
    let result = if whole {
        pages
            .iter()
            .enumerate()
            .map(|(i, s)| label(i, s))
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        let mut used = 10;
        let mut first = best;
        let mut last = best;
        used += pages[best].chars().count();
        if used > limit {
            label(
                best,
                &best_window(pages[best], question, limit.saturating_sub(10).max(1)),
            )
        } else {
            loop {
                let mut advanced = false;
                if first > 0 && used + pages[first - 1].chars().count() + 10 <= limit {
                    first -= 1;
                    used += pages[first].chars().count() + 10;
                    advanced = true;
                }
                if last + 1 < pages.len() && used + pages[last + 1].chars().count() + 10 <= limit {
                    last += 1;
                    used += pages[last].chars().count() + 10;
                    advanced = true;
                }
                if !advanced {
                    break;
                }
            }
            format!(
                "（节选）\n{}",
                (first..=last)
                    .map(|i| label(i, pages[i]))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        }
    };
    (result, Some(best + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_target_page_can_supply_the_inline_passage() {
        let q = "请引用第二页讲集合时间的完整原文";
        let source = "集合时间在上午九点。";
        let pages = format!("第 1 页\n集合时间早已作废。\n第 2 页\n{source}");
        assert_eq!(
            source_passage(q, Some(2), source, &pages),
            (source.into(), true)
        );
        assert_eq!(
            source_passage(q, Some(2), "", &pages),
            (String::new(), false)
        );
        assert_eq!(
            source_passage(q, Some(3), source, "未取得页面文字"),
            (String::new(), false)
        );
        assert!(!source_passage("不要引用原文", Some(2), source, &pages).1);
        let full = "开场。".repeat(170) + source + &"结束。".repeat(160);
        let excerpt = format!(
            "第 2 页\n（节选）\n{}",
            full.chars().skip(200).take(650).collect::<String>()
        );
        assert_eq!(
            source_passage(q, Some(2), &full, &excerpt),
            (source.into(), true)
        );
    }

    #[test]
    fn selects_requested_pages_including_scans_and_chinese_numbers() {
        assert_eq!(
            page_requests("比较第42页、第 43 至 45 页和第二百零六页"),
            [42, 43, 44, 45, 206]
        );
        assert_eq!(page_requests("pages 17-20"), [17, 18, 19, 20]);
        assert!(page_requests("2026-12-14 光学实验").is_empty());
        assert!(page_requests("下一页呢，上一页和这一页的区别").is_empty());
        assert_eq!(page_requests("下一页和第一百零一页"), [101]);
        assert_eq!(excerpt("第一页", "第 85 页", 900, true, None).1, Some(85));
    }
    #[test]
    fn long_documents_use_the_matching_passage() {
        let body = "文档开头".repeat(12000) + "最终约定的时间";
        assert!(
            excerpt(&body, "最终约定", 1300, false, None)
                .0
                .contains("最终约定")
        );
        let pdf = pdf_text(&["第一页".repeat(7000), "火车票时间".into(), "结论".into()]).unwrap();
        let (data, page) = excerpt(&pdf, "火车票", 500, true, None);
        assert!(data.contains("第 2 页"));
        assert_eq!(page, Some(2));
        assert_eq!(excerpt(&pdf, "看第 3 页", 500, true, Some(1)).1, Some(3));
    }
    #[test]
    fn only_pdf_breaks_defining_a_page_survive() {
        assert_eq!(pdf_text(&["\x0C".into(), "\0".into()]).unwrap(), "");
        assert!(pdf_text(&vec![String::new(); 241]).is_err());
        assert_eq!(excerpt("x\ny", "第300页", 10, true, None).1, Some(300));
    }
}
