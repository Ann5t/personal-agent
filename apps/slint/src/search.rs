//! Search results use the same text layout and fonts as the transcript.
use crate::{Message, message, rich};
use pulldown_cmark::{Event, Parser};

// A preview can begin in the middle of a paragraph. Only simplify complete
// inline markup. Keep a literal query (including code or a URL) findable.
pub fn excerpt(raw: &str, query: &str, reply: bool) -> String {
    if !reply || !raw.contains(['*', '_', '`', '[']) {
        return raw.to_owned();
    }
    let mut visible = String::new();
    for event in Parser::new(raw) {
        match event {
            Event::Text(s) | Event::Code(s) | Event::Html(s) | Event::InlineHtml(s) => {
                visible.push_str(&s)
            }
            Event::HardBreak | Event::SoftBreak => visible.push(' '),
            _ => {}
        }
    }
    let lower = visible.to_lowercase();
    if visible.trim().is_empty()
        || query.split_whitespace().any(|t| {
            let term = t.to_lowercase();
            !lower.contains(&term) && raw.to_lowercase().contains(&term)
        })
    {
        return raw.to_owned();
    }
    visible
}

pub fn highlighted(value: &str, query: &str) -> Message {
    let text = value.replace(rich::TOKENS, "");
    let mut msg = message(false, &text);
    // Work in original UTF-8 offsets even if case folding expands a character.
    let mut lower = String::new();
    let mut offsets = Vec::new();
    for (start, c) in text.char_indices() {
        lower.extend(c.to_lowercase());
        offsets.resize(lower.len(), (start, start + c.len_utf8()));
    }
    let mut spans = Vec::new();
    for term in query.split_whitespace() {
        let term = term.to_lowercase();
        for (start, _) in lower.match_indices(&term) {
            spans.push((offsets[start].0, offsets[start + term.len() - 1].1));
        }
    }
    spans.sort_unstable();
    let mut piece = String::new();
    let mut last = 0;
    let mut active = false;
    for (start, end) in spans {
        if end <= last {
            continue;
        }
        if !active || start > last {
            if active {
                piece.push(rich::TOKENS[1]);
            }
            piece.push_str(&text[last..start]);
            piece.push(rich::TOKENS[0]);
            active = true;
        }
        piece.push_str(&text[start.max(last)..end]);
        last = end;
    }
    if active {
        piece.push(rich::TOKENS[1]);
    }
    piece.push_str(&text[last..]);
    msg.marked = piece.into();
    msg
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_keeps_typed_markers_and_matched_links() {
        let text = "去**集市**，把 `照片` 保存到 [相册](album/1)";
        assert_eq!(
            excerpt(text, "集市 照片", true),
            "去集市，把 照片 保存到 相册"
        );
        assert_eq!(excerpt(text, "集市", false), text);
        assert_eq!(excerpt(text, "album/1", true), text);
        assert_eq!(excerpt(text, "**", true), text);
        assert_eq!(
            excerpt("#include <chrono>", "chrono", true),
            "#include <chrono>"
        );
    }

    #[test]
    fn multiword_highlights_preserve_the_displayed_text() {
        let text = "İce 🍎 过桥时，去集市看集市";
        let row = highlighted(text, "İce 过桥 桥时 集市");
        assert_eq!(highlighted(text, "ice").marked.as_str(), text);
        assert_eq!(row.body.as_str(), text);
        assert_eq!(row.marked.replace(rich::TOKENS, ""), text);
        assert_eq!(row.marked.matches(rich::TOKENS[0]).count(), 4);
        assert_eq!(row.marked.matches(rich::TOKENS[1]).count(), 4);
    }
}
