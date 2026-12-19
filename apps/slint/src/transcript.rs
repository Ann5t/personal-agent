use crate::{Message, Turn, flow, message, render, rich};
use slint::{Model, VecModel};
use std::rc::Rc;
pub fn styled_blocks(src: &str, fixture_roles: bool) -> Vec<Message> {
    styled_links(src, fixture_roles, false)
}
pub fn styled_links(src:&str,fixture_roles:bool,external:bool)->Vec<Message>{
    let safe = !src.contains(rich::TOKENS);
    let (prepared, eqs, originals) = flow::prepare(src);
    let mut rows = if safe {
        render::blocks_with_links(&rich::marked(&prepared), originals,external)
    } else {
        render::blocks(src)
    };
    let mut mine = false;
    for r in &mut rows {
        r.bullet = r.body.starts_with("• ")
            || r.body
                .split_once(". ")
                .is_some_and(|(n, _)| n.parse::<usize>().is_ok() && r.kind.is_empty());
        if let Some(q) = r.body.strip_prefix("│ ") {
            r.quote = true;
            r.body = q.into();
        }
        if r.asset > 0 {
            r.marked = "".into();
            continue;
        }
        r.marked = r.body.clone();
        if r.body.contains(flow::is_slot) {
            r.equations = eqs.clone();
        }
        if fixture_roles
            && r.kind == "heading"
            && matches!(r.body.as_str(), "你" | "Personal Agent")
        {
            mine = r.body == "你";
            r.kind = "role".into();
        }
        r.mine = mine;
        if safe {
            rich::style(r);
        } else {
            r.rich = slint::StyledText::from_plain_text(&r.body);
        }
    }
    rows
}

pub fn turn(first: Message, rest: Vec<Message>) -> Turn {
    let mut preview = first.clone();
    let mixed = !rest.is_empty();
    let complex =
        |m: &Message| matches!(m.kind.as_str(), "math" | "code") || m.cells.row_count() > 0;
    let force = first.mine
        && (rest.len() >= 3
            || mixed
                && std::iter::once(&first).chain(&rest).any(|m| {
                    complex(m)
                        && (m.kind != "math"
                            || m.body
                                .lines()
                                .filter(|l| !matches!(l.trim(), "" | "$$" | r"\[" | r"\]"))
                                .count()
                                > 6)
                }));
    if first.mine && complex(&first) {
        let caption = if first.kind == "math" {
            "数学公式"
        } else if first.kind == "code" {
            "代码"
        } else {
            "表格"
        };
        preview = message(true, caption);
        preview.marked = preview.body.clone();
        if let Some(text) = rest
            .iter()
            .find(|m| !complex(m) && !m.marked.trim().is_empty())
        {
            preview = text.clone();
        }
    } else if first.mine {
        for r in &rest {
            if complex(r) {
                break;
            }
            preview.marked.push_str("\n");
            preview.marked.push_str(&r.marked);
            if r.equations.row_count() > 0 {
                preview.equations = r.equations.clone();
            }
        }
    }
    if first.mine && mixed {
        preview.kind = "".into();
        preview.cells = Default::default();
    }
    let force = force || (first.mine && first.kind == "code" && first.body.lines().count() > 6);
    Turn {
        first,
        rest: Rc::new(VecModel::from(rest)).into(),
        preview,
        force,
        short_task: 0,
    }
}

#[test]
fn folded_preview_keeps_question_after_formula_or_code() {
    for kind in ["math", "code"] {
        let mut start = message(true, "x");
        start.kind = kind.into();
        let mut question = message(true, "为什么？");
        question.marked = question.body.clone();
        let row = turn(start, vec![question]);
        assert_eq!(row.force, kind == "code");
        assert_eq!(row.preview.marked, "为什么？");
    }
}
