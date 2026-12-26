//! Keep the document editor, selected range and drafts independent of chat.
use super::{json_i32 as integer, json_text as text};
use crate::{
    Change, Chat, MarginCard, Native, Notebook, Pick, Reply, Services, direct_mode, write,
};
use serde_json::{Value, json};
use slint::{ComponentHandle, Model, SharedString, VecModel};
use std::{io::Write, path::Path, rc::Rc};

fn changed(old: &str, new: &str) -> Change {
    let left = old
        .chars()
        .zip(new.chars())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum::<usize>();
    let tail = old[left..]
        .chars()
        .rev()
        .zip(new[left..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum::<usize>();
    Change {
        old: old[left..old.len() - tail].into(),
        new_text: new[left..new.len() - tail].into(),
    }
}

// Slint's offsets, the wire request and the immutable server revision all
// use UTF-8. When there is no selection, only the active paragraph changes.
fn segment(s: &str, first: i32, last: i32) -> Option<(usize, usize)> {
    let a = usize::try_from(first.min(last)).ok()?;
    let b = usize::try_from(first.max(last)).ok()?;
    s.get(a..b)?;
    if a != b || s.is_empty() {
        return Some((a, b));
    }
    let start = s[..a].rfind('\n').map_or(0, |n| n + 1);
    let end = s[a..].find('\n').map_or(s.len(), |n| a + n);
    let line = &s[start..end];
    let offset = line.len() - line.trim_start().len();
    (!line.trim().is_empty()).then(|| (start + offset, start + line.trim_end().len()))
}

fn file(room: i32, id: i32) -> String {
    format!("margin-{room}-{id}")
}
pub fn purge(root: &Path, room: i64) {
    let prefix = format!("margin-{room}-");
    if let Ok(paths) = std::fs::read_dir(root) {
        for p in paths.flatten() {
            if p.file_name()
                .to_str()
                .and_then(|name| name.strip_prefix(&prefix))
                .is_some_and(|id| !id.is_empty() && id.bytes().all(|c| c.is_ascii_digit()))
            {
                let _ = std::fs::remove_file(p.path());
            }
        }
    }
}
fn remember(ui: &Chat) {
    let n = ui.global::<Notebook>();
    if !direct_mode() || n.get_current() <= 0 || ui.get_active() <= 0 {
        return;
    }
    let name = file(ui.get_active(), n.get_current());
    let dirty = n.get_dirty();
    let question = n.get_question();
    let failed = if dirty || !question.is_empty() {
        crate::persist(&name,&json!({"base":n.get_base(),"question":question.as_str(),
            "body":dirty.then(||n.get_body().to_string()),"saved":dirty.then(||n.get_saved().to_string()),
            "from":n.get_from(),"to":n.get_to(),"selection":n.get_selected().as_str()})).is_err()
    } else {
        std::fs::remove_file(crate::snapshot(&name))
            .is_err_and(|e| e.kind() != std::io::ErrorKind::NotFound)
    };
    n.set_failed_save(failed);
}
fn clear_selection(n: &Notebook) {
    n.set_from(0);
    n.set_to(0);
    n.set_selected("".into());
    n.set_expand_quote(false);
}
fn empty(n: &Notebook) {
    n.set_confirm_delete(false);
    n.set_confirm_reload(false);
    n.set_conflict(false);
    n.set_notice("".into());
    n.set_current(0);
    n.set_base(0);
    n.set_revision(0);
    n.set_body("".into());
    n.set_saved("".into());
    n.set_quote("".into());
    n.set_old_body("".into());
    n.set_difference(Default::default());
    n.set_anchor("".into());
    n.set_question("".into());
    n.set_posts(Default::default());
    n.set_running(0);
    n.set_busy(false);
    n.set_failed_save(false);
    n.set_before(0);
    n.set_next(0);
    clear_selection(n);
}
pub fn reset(ui: &Chat) {
    let n = ui.global::<Notebook>();
    n.invoke_close();
    empty(&n);
    n.set_ticket("".into());
    n.set_cards(Default::default());
}
pub fn offline(ui: &Chat) {
    let n = ui.global::<Notebook>();
    if n.get_waiting() {
        n.set_notice("操作未确认，请核对后再试。".into());
        n.set_ticket("".into());
    }
}
fn request(ui: &Chat, action: &str, arg: i32, mode: &Rc<std::cell::RefCell<String>>) {
    let n = ui.global::<Notebook>();
    if action == "list" {
        if n.get_failed_save() {
            n.set_notice("请先复制未保存的输入。".into());
            return;
        }
        n.set_tab(0);
        n.set_notice("".into());
        return;
    }
    if matches!(action, "export" | "export-answer") {
        let (title, content) = if action == "export-answer" {
            let Some(post) = n.get_posts().iter().find(|p| {
                p.id == arg && p.state == "complete" && !p.answer.is_empty() && !p.can_apply
            }) else {
                return;
            };
            (format!("旁问-{}-{arg}.md", n.get_current()), post.answer)
        } else {
            (
                format!("文档-{}-v{}.md", n.get_current(), n.get_base()),
                n.get_body(),
            )
        };
        let Some((path, mut tmp)) = Native::destination(ui, &title) else {
            return;
        };
        let done = tmp
            .write_all(content.as_bytes())
            .and_then(|_| tmp.flush())
            .is_ok()
            && Native::publish(path, tmp);
        n.set_notice(
            if !done {
                "导出失败，请检查存储空间。"
            } else if ui.get_touch_mode() {
                // ChatActivity reports completion, cancellation or failure.
                ""
            } else {
                "已导出"
            }
            .into(),
        );
        return;
    }
    if !ui.get_connected() || ui.get_active() <= 0 || n.get_waiting() {
        return;
    }
    let key = uuid::Uuid::new_v4().simple().to_string();
    let mut cmd = json!({"op":"margin","ticket":key,"action":action,"id":ui.get_active(),
        "project":ui.get_project(),"margin":n.get_current(),"base":n.get_base()});
    match action {
        "blank" | "document" | "quote" => {
            let p = ui.global::<Pick>();
            cmd["action"] = json!("create");
            cmd["document"] = json!(action != "quote");
            if action != "blank" {
                cmd["anchor"] = json!(p.get_source().as_str());
                cmd["text"] = json!(p.get_snippet().as_str());
            }
            n.set_tab(0);
        }
        "version" | "open" | "page" | "refresh" | "reload" => {
            cmd["action"] = json!("read");
            if action == "open" {
                cmd["margin"] = json!(arg);
                n.set_tab(0);
            }
            if action == "version" {
                cmd["revision"] = json!(arg);
            }
            if action == "page" {
                cmd["before"] = json!(arg);
            }
            if action == "refresh" {
                cmd["before"] = json!(n.get_before());
            }
        }
        "save" => cmd["text"] = json!(n.get_body().as_str()),
        "restore" => cmd["revision"] = json!(arg),
        "stop" | "adopt" => cmd["post"] = json!(arg),
        "ask" | "rewrite" => {
            if n.get_dirty() || n.get_busy() || n.get_conflict() {
                return;
            }
            cmd["text"] = json!(n.get_question().as_str());
            if action == "rewrite" {
                cmd["start"] = json!(n.get_from());
                cmd["end"] = json!(n.get_to());
                cmd["selection"] = json!(n.get_selected().as_str());
            }
        }
        "delete" => {
            let Some(card) = n.get_cards().iter().find(|c| c.id == n.get_current()) else {
                return;
            };
            cmd["count"] = json!(card.count);
        }
        _ => return,
    }
    if write(cmd) {
        *mode.borrow_mut() = action.into();
        n.set_ticket(key.into());
        if action != "refresh" {
            n.set_notice("".into());
        }
    } else {
        n.set_notice("尚未连接，输入已保留。".into());
    }
}
// Plain, editable questions. The quotation stays in its own untrusted field.
fn learning_question(action: &str, draft: &str) -> Option<&'static str> {
    if !draft.is_empty() {
        return None;
    }
    Some(match action {
        "term" => "这是什么意思啊？能举个例子吗？",
        "step" => "这一步怎么推出来的？中间那几步能展开讲讲吗？",
        "background" => "要看懂这段，我得先弄明白什么？",
        "article" => "能写篇短文讲讲这个吗？最好不看原文也能懂。",
        "exercise" => "换道题考考我，先别给答案。等我说完思路再帮我看看。",
        _ => return None,
    })
}

pub fn install(ui: &Chat) -> Rc<std::cell::RefCell<String>> {
    let n = ui.global::<Notebook>();
    let weak = ui.as_weak();
    n.on_learn(move |kind| {
        let Some(ui) = weak.upgrade() else { return };
        let n = ui.global::<Notebook>();
        if n.get_tab() == 1
            && !n.get_waiting()
            && !n.get_busy()
            && n.get_selected().is_empty()
            && !n.get_dirty()
            && !n.get_conflict()
            && let Some(question) = learning_question(&kind, &n.get_question())
        {
            n.set_question(question.into());
            n.invoke_edited();
        }
    });
    let weak = ui.as_weak();
    n.on_edited(move || {
        if let Some(ui) = weak.upgrade() {
            let n = ui.global::<Notebook>();
            n.set_notice("".into());
            if n.get_tab() == 2 {
                clear_selection(&n);
            }
            remember(&ui);
        }
    });
    let weak = ui.as_weak();
    let mode = Rc::new(std::cell::RefCell::new(String::new()));
    let pending = mode.clone();
    n.on_action(move |action, arg| {
        if let Some(ui) = weak.upgrade() {
            request(&ui, &action, arg, &pending)
        }
    });
    n.on_label(|cards, id| {
        if id < 0 {
            return "查看旁问和文档".into();
        }
        match cards.iter().find(|c| c.id == id) {
            Some(c) if c.busy => "正在回复…".into(),
            Some(c) if c.document => "打开文档".into(),
            _ => "查看旁问".into(),
        }
    });
    n.on_at(|cards, anchor| {
        if anchor.is_empty() {
            return 0;
        }
        let mut found = 0;
        for card in cards.iter().filter(|c| c.anchor == anchor) {
            if found > 0 {
                return -1;
            }
            found = card.id;
        }
        found
    });
    let weak = ui.as_weak();
    n.on_choose(move |a, b| {
        let Some(ui) = weak.upgrade() else { return };
        let n = ui.global::<Notebook>();
        n.set_notice("".into());
        clear_selection(&n);
        if a >= 0 && b >= 0 {
            let body = n.get_body();
            let Some((from, to)) = segment(&body, a, b) else {
                n.set_notice("请点在要改的段落里，或先选中文字。".into());
                return;
            };
            n.set_selected(body[from..to].into());
            n.set_from(from as i32);
            n.set_to(to as i32);
        }
        n.set_tab(1);
        remember(&ui);
    });
    mode
}

pub fn update(ui: &Chat, rows: &Value, changed: i32) {
    let n = ui.global::<Notebook>();
    let items = rows
        .as_array()
        .into_iter()
        .flatten()
        .map(|o| {
            let label = text(&o["label"])
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            MarginCard {
                id: integer(&o["id"]),
                anchor: text(&o["anchor"]).into(),
                document: integer(&o["revision"]) > 0,
                label: if label.is_empty() {
                    "未命名文档".into()
                } else {
                    label.into()
                },
                count: integer(&o["count"]),
                busy: o["busy"] == true,
            }
        })
        .collect::<Vec<_>>();
    if direct_mode() && ui.get_active() > 0 {
        for old in n
            .get_cards()
            .iter()
            .filter(|old| !items.iter().any(|c| c.id == old.id))
        {
            let _ = std::fs::remove_file(crate::snapshot(&file(ui.get_active(), old.id)));
        }
    }
    let current = n.get_current();
    let exists = items.iter().any(|card| card.id == current);
    n.set_cards(Rc::new(VecModel::from(items)).into());
    if current <= 0 || !n.get_opened() {
        return;
    }
    if !exists {
        empty(&n);
        n.set_tab(0);
        n.set_notice("已在其他设备删除。".into());
    } else if (changed == current || changed < 0)
        && !n.get_waiting()
        && n.get_tab() > 0
        && ui.get_connected()
    {
        n.invoke_action("refresh".into(), 0);
    }
}
fn reply(o: &Value, doc: &str, revision: i32) -> Reply {
    let state = text(&o["state"]);
    let v = integer(&o["revision"]);
    let mut action = false;
    let mut range = String::new();
    let status = match state {
        "running" => "正在回复…".into(),
        "failed" => "回复失败，输入可以填回重试。".into(),
        "interrupted" => "回复已中断。".into(),
        _ if o["applied"].is_i64() => format!("已采用 · v{}", integer(&o["applied"])),
        "complete" if o["start"].is_i64() && v != revision => {
            format!("基于 v{v} 的建议，文档已有新版。")
        }
        "complete" if o["start"].is_i64() => {
            if let Some(original) =
                doc.get(integer(&o["start"]) as usize..integer(&o["end"]) as usize)
            {
                action = true;
                if !original.is_empty() {
                    range = format!("原文 · {original}");
                }
            }
            String::from("改写建议")
        }
        _ => String::new(),
    };
    let answer = text(&o["answer"]);
    // Render finished discussions like chat, but keep the actual bytes for copy,
    // export and edits. A quote cannot grant access to a chat attachment.
    let mut blocks = Vec::new();
    if state == "complete" && !o["start"].is_i64() && !answer.is_empty() {
        blocks = crate::transcript::styled_blocks(answer, false);
        if blocks.iter().any(|m| m.asset > 0) {
            blocks.clear();
        }
    }
    Reply {
        id: integer(&o["id"]),
        question: text(&o["question"]).into(),
        answer: answer.into(),
        blocks: Rc::new(VecModel::from(blocks)).into(),
        state: state.into(),
        range: range.into(),
        can_apply: action,
        status: status.into(),
    }
}
fn hydrate(n: &Notebook, local: &Value, doc: &str, rev: i32) {
    let local_doc = local["body"].as_str().filter(|value| *value != doc);
    let base = if local_doc.is_some() {
        integer(&local["base"])
    } else {
        rev
    };
    n.set_conflict(base != rev);
    n.set_base(base);
    n.set_saved(
        if local_doc.is_some() {
            text(&local["saved"])
        } else {
            doc
        }
        .into(),
    );
    n.set_body(local_doc.unwrap_or(doc).into());
    n.set_question(text(&local["question"]).into());
    let a = integer(&local["from"]);
    let b = integer(&local["to"]);
    if integer(&local["base"]) == rev
        && a != b
        && doc.get(a as usize..b as usize) == local["selection"].as_str()
    {
        n.set_selected(text(&local["selection"]).into());
        n.set_from(a);
        n.set_to(b);
    }
}
pub fn receive(ui: &Chat, v: &Value, mode: &str) {
    let n = ui.global::<Notebook>();
    if n.get_ticket().is_empty() || v["ticket"] != n.get_ticket().as_str() {
        return;
    }
    n.set_ticket("".into());
    if let Some(reason) = v["failure"].as_str() {
        n.set_notice(reason.into());
        if reason.contains("另一台设备") {
            n.set_conflict(true);
        }
        return;
    }
    if mode == "delete" {
        if direct_mode() {
            let _ = std::fs::remove_file(crate::snapshot(&file(ui.get_active(), n.get_current())));
        }
        empty(&n);
        if n.get_opened() {
            n.set_tab(0);
        }
        return;
    }
    let data = &v["page"];
    let id = integer(&data["id"]);
    if id <= 0 || data["room"] != ui.get_active() {
        return;
    }
    let rev = integer(&data["revision"]);
    let doc = text(&data["body"]);
    let shown = integer(&data["shown"]);
    let queued = matches!(mode, "ask" | "rewrite");
    let enter = matches!(mode, "open" | "document" | "quote" | "blank");
    let visible = n.get_opened();
    if mode == "version" {
        n.set_difference(changed(text(&data["previous"]), doc));
        n.set_old_body(doc.into());
        n.set_shown(shown);
        n.set_author(
            match text(&data["origin"]) {
                "assistant" => "采用建议",
                "user" => "手动修改",
                "restore" => "恢复旧版",
                _ => "初稿",
            }
            .into(),
        );
        if n.get_base() != rev {
            n.set_conflict(true);
        }
        n.set_revision(rev);
        if visible {
            n.set_tab(3);
        }
        return;
    }
    if enter {
        empty(&n);
        n.set_current(id);
        let local = if direct_mode() {
            crate::cached(&file(ui.get_active(), id)).unwrap_or_default()
        } else {
            Value::Null
        };
        hydrate(&n, &local, doc, rev);
        n.set_anchor(text(&data["anchor"]).into());
        n.set_quote(text(&data["quote"]).into());
        if visible {
            n.set_tab(if rev > 0 && n.get_question().is_empty() {
                2
            } else {
                1
            });
        }
    } else if id != n.get_current() {
        return;
    } else if matches!(mode, "adopt" | "restore" | "save" | "reload") {
        n.set_base(rev);
        n.set_conflict(false);
        n.set_body(doc.into());
        n.set_saved(doc.into());
        clear_selection(&n);
        if visible {
            n.set_tab(2);
        }
        n.set_notice(
            match mode {
                "restore" => "旧稿已恢复为新版本",
                "adopt" => "已采用，原稿可在版本里查看",
                "save" => "已保存",
                _ => "已载入新版",
            }
            .into(),
        );
    } else if rev != n.get_base() {
        if n.get_dirty()
            || !n.get_question().is_empty()
            || !n.get_selected().is_empty()
            || n.get_tab() == 3
        {
            n.set_conflict(true);
        } else {
            n.set_base(rev);
            n.set_body(doc.into());
            n.set_saved(doc.into());
            clear_selection(&n);
            n.set_notice("已同步其他设备的改动。".into());
        }
    }
    if queued {
        n.set_question(SharedString::new());
    }
    n.set_revision(rev);
    n.set_next(integer(&data["next"]));
    n.set_before(integer(&data["before"]));
    n.set_busy(data["busy"] == true);
    let posts = data["posts"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|o| reply(o, doc, rev))
        .collect::<Vec<_>>();
    n.set_running(
        posts
            .iter()
            .find(|post| post.state == "running")
            .map_or(0, |post| post.id),
    );
    n.set_posts(Rc::new(VecModel::from(posts)).into());
    remember(ui);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shortcuts_offer_a_draft_only_and_preserve_pending_questions() {
        for (kind, check) in [
            ("term", "举个例子"),
            ("step", "怎么推"),
            ("background", "先弄明白什么"),
            ("article", "不看原文"),
            ("exercise", "先别给答案"),
        ] {
            let question = learning_question(kind, "").unwrap();
            assert!(question.contains(check));
            assert!(!question.contains("先问我"));
            assert!(learning_question(kind, "我的想法").is_none());
            assert!(learning_question(kind, " ").is_none());
        }
        assert!(learning_question("rewrite", "").is_none());
    }
    #[test]
    fn range_respects_utf8_reverse_drag_and_paragraphs() {
        let s = "  甲乙\n   🍵茶🌿   \n结束";
        let (a, b) = segment(s, 12, 12).unwrap();
        assert_eq!(&s[a..b], "🍵茶🌿");
        assert_eq!(segment(s, b as i32, a as i32), Some((a, b)));
        assert_eq!(segment(s, 13, 14), None);
        assert_eq!(segment("", 0, 0), Some((0, 0)));
        assert_eq!(segment("abc\n\nnext", 4, 4), None);
        let diff = changed("🍵茶🌿", "🍵绿茶🌿");
        assert_eq!(diff.old, "");
        assert_eq!(diff.new_text, "绿");
    }
    #[test]
    fn discussion_formats_examples_but_copies_source_and_never_formats_edits() {
        let source = "**两次**\n\n- 第一组 `1.0`\n- 第二组 2.0";
        let mut item = json!({"id":3,"answer":source,"revision":2,"state":"complete"});
        let post = reply(&item, "", 2);
        assert_eq!(post.answer, source);
        assert!(post.blocks.row_count() >= 2);
        assert_eq!(post.blocks.row_data(0).unwrap().body, "两次");
        item["start"] = json!(0);
        item["end"] = json!(3);
        for rev in [2, 3] {
            let edit = reply(&item, "旧", rev);
            assert_eq!(edit.blocks.row_count(), 0);
            assert_eq!(edit.answer, source);
            assert_eq!(edit.can_apply, rev == 2);
        }
        let quoted = reply(&json!({"state":"complete","answer":"[讲义](pa:12:8)"}), "", 0);
        assert_eq!(quoted.blocks.row_count(), 0);
        assert_eq!(quoted.answer, "[讲义](pa:12:8)");
    }
    #[test]
    fn obsolete_or_incomplete_suggestions_are_readable_but_never_applicable() {
        let mut item =
            json!({"id":3,"start":0,"end":3,"answer":"改","revision":2,"state":"complete"});
        assert!(!reply(&item, "旧", 3).can_apply);
        assert!(reply(&item, "旧", 2).can_apply);
        item["state"] = json!("interrupted");
        assert!(!reply(&item, "旧", 2).can_apply);
    }
    #[test]
    fn local_delete_is_limited_to_the_removed_conversation() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["margin-2-1", "margin-22-1", "margin-2-1.md", "draft-0-2"] {
            std::fs::write(dir.path().join(name), "text").unwrap();
        }
        purge(dir.path(), 2);
        assert!(!dir.path().join("margin-2-1").exists());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3);
    }
}
