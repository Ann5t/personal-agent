//! Delay only unfinished standalone math. Final answers always render the original.
use crate::{Message, parse};
use pulldown_cmark::{Event, Parser, Tag};

fn open_display(text: &str) -> Option<usize> {
    if !text.contains("$$") && !text.contains(r"\[") {
        return None;
    }
    let mut code = Parser::new(text)
        .into_offset_iter()
        .filter_map(|(e, r)| match e {
            Event::Start(Tag::CodeBlock(_)) | Event::Code(_) => Some(r),
            _ => None,
        })
        .peekable();
    let mut pending = None;
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        let pos = at;
        at += line.len();
        let trimmed = line.trim();
        if !matches!(trimmed, "$$" | r"\[" | r"\]") {
            continue;
        }
        let marker = pos + line.len() - line.trim_start().len();
        while code.peek().is_some_and(|r| r.end <= marker) {
            code.next();
        }
        if code.peek().is_some_and(|r| r.contains(&marker)) {
            continue;
        }
        match pending {
            Some((_, end)) if end == trimmed => pending = None,
            None if trimmed == "$$" => pending = Some((pos, "$$")),
            None if trimmed == r"\[" => pending = Some((pos, r"\]")),
            _ => {}
        }
    }
    pending.map(|(start, _)| start)
}

pub fn preview(text: &str) -> Vec<Message> {
    let Some(start) = open_display(text) else {
        return parse(text);
    };
    let mut rows = parse(&text[..start]);
    rows.extend(parse("正在排版公式…"));
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_pending_math_is_deferred() {
        assert_eq!(open_display("正文\n$$\n\\frac{"), Some("正文\n".len()));
        assert_eq!(open_display("\\[\na+b\n\\]\n说明"), None);
        assert_eq!(open_display("$$\nx\n$$\n"), None);
        assert_eq!(open_display("~~~tex\n$$\nx"), None);
        assert_eq!(open_display("~~~\n$$\n~~~\n正文"), None);
        assert_eq!(open_display("项目成本 $$ 仅作演示"), None);
        assert_eq!(preview("正文\n$$\nx")[0].body, "正文");
    }
}
