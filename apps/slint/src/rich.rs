//! Attach spans after the shared block parser. Preserve the source text if
//! the styled-text parser would change any visible character.
use crate::Message;
use i_slint_core::styled_text::get_raw_text;
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use slint::StyledText;
pub const TOKENS: [char; 4] = ['\u{e000}', '\u{e001}', '\u{e002}', '\u{e003}'];

pub fn marked(src: &str) -> String {
    let mut marks = vec![];
    let mut table = false;
    for (e, r) in
        Parser::new_ext(src, Options::ENABLE_MATH | Options::ENABLE_TABLES).into_offset_iter()
    {
        match e {
            Event::Start(Tag::Table(_)) => table = true,
            Event::End(TagEnd::Table) => table = false,
            Event::Start(Tag::Strong) if !table => {
                marks.push((r.start + 2, TOKENS[0]));
                marks.push((r.end - 2, TOKENS[1]));
            }
            Event::Code(_) if !table => {
                marks.push((r.start, TOKENS[2]));
                marks.push((r.end, TOKENS[3]));
            }
            _ => (),
        }
    }
    marks.sort_by_key(|m| m.0);
    let mut out = String::new();
    let mut n = 0;
    for (i, t) in marks {
        out.push_str(&src[n..i]);
        out.push(t);
        n = i;
    }
    out.push_str(&src[n..]);
    out
}
pub fn style(row: &mut Message) {
    let plain = row.body.replace(TOKENS, "");
    let bold = matches!(row.kind.as_str(), "heading" | "role");
    let mut md = String::new();
    if bold {
        md.push_str("**");
    }
    // Slint's inline code face may have no CJK glyphs on Android. Use the
    // regular embedded face for the entire marked run when it needs fallback.
    let mut code = false;
    for (offset, ch) in row.body.char_indices() {
        match TOKENS.iter().position(|c| *c == ch) {
            Some(0 | 1) => {
                if !bold {
                    md.push_str("**")
                }
            }
            Some(2) => {
                let rest = &row.body.as_str()[offset + ch.len_utf8()..];
                let contents = rest.split(TOKENS[3]).next().unwrap_or_default();
                code = contents.chars().all(|c| c.is_ascii() || c == crate::flow::JOIN);
                if code {
                    md.push('`');
                }
            }
            Some(3) => {
                if code {
                    md.push('`');
                }
                code = false;
            }
            _ => {
                if !code && ch.is_ascii_punctuation() {
                    md.push('\\');
                }
                md.push(ch);
            }
        }
    }
    if bold {
        md.push_str("**");
    }
    row.rich = if row.kind == "code" {
        StyledText::from_plain_text(plain.strip_suffix('\n').unwrap_or(&plain))
    } else if row.kind == "math" {
        StyledText::from_plain_text(&plain)
    } else {
        StyledText::from_markdown(&md)
            .ok()
            .filter(|s| get_raw_text(s) == plain)
            .unwrap_or_else(|| StyledText::from_plain_text(&plain))
    };
    row.body = plain.into();
}
