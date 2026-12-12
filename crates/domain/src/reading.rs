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

fn page_in(question: &str) -> Option<usize> {
    for (_, rest) in question
        .match_indices('第')
        .map(|(i, ch)| (ch, &question[i + ch.len()..]))
    {
        let rest = rest.trim_start();
        let number: String = rest
            .chars()
            .take_while(char::is_ascii_digit)
            .take(6)
            .collect();
        if rest[number.len()..].trim_start().starts_with('页')
            && let Ok(n) = number.parse()
        {
            return Some(n);
        }
    }
    None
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
    let explicit = page_in(question).or(preferred);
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
        assert_eq!(excerpt("x\ny", "第300页", 10, true, None).1, Some(1));
    }
}
