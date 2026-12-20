//! A user-initiated paste, never a clipboard listener. The host name is a
//! label supplied by the clipboard, not an authenticated origin or a URL.
use crate::{Chat, PageClip, files};
use i_slint_core::{platform::Clipboard, window::WindowInner};
use slint::ComponentHandle;

const PREFIX: &str = "个人助手 · 网页摘录";
const INVALID: &str = "摘录内容不完整。请在浏览器里重新复制。";
const LONG: &str = "摘录太长。请在网页上选中需要的几段再复制。";

fn parse(raw: &str) -> Option<Result<(String, String), &'static str>> {
    let content = raw.strip_prefix(PREFIX)?;
    if !content.starts_with(['\r', '\n']) {
        return None;
    }
    if content.len() > 200_000 {
        return Some(Err(LONG));
    }
    let normalized = content.replace("\r\n", "\n");
    let Some((host, body)) = normalized[1..].split_once("\n\n") else {
        return Some(Err(INVALID));
    };
    if host.is_empty()
        || host.len() > 255
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-:[]_".contains(&b))
        || body.trim().is_empty()
        || body
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        return Some(Err(INVALID));
    }
    if body.encode_utf16().count() > 48_000 {
        return Some(Err(LONG));
    }
    Some(Ok((host.to_owned(), body.to_owned())))
}

pub fn install(ui: &Chat, uploads: files::Upload) {
    let weak = ui.as_weak();
    ui.global::<PageClip>().on_paste(move || {
        let Some(ui) = weak.upgrade() else {
            return false;
        };
        let Some(raw) = WindowInner::from_pub(ui.window())
            .context()
            .platform()
            .clipboard_text(Clipboard::DefaultClipboard)
        else {
            return false;
        };
        let Some(result) = parse(&raw) else {
            return false;
        };
        let sheet = ui.global::<PageClip>();
        sheet.invoke_clear();
        sheet.set_room(ui.get_active());
        sheet.set_project(ui.get_project());
        match result {
            Ok((host, body)) => {
                sheet.set_source(host.into());
                sheet.set_body(body.into());
            }
            Err(problem) => sheet.set_problem(problem.into()),
        }
        true
    });

    let weak = ui.as_weak();
    ui.global::<PageClip>().on_attach(move || {
        let Some(ui) = weak.upgrade() else { return };
        let sheet = ui.global::<PageClip>();
        if sheet.get_room() != ui.get_active()
            || sheet.get_project() != ui.get_project()
            || !ui.get_connected()
            || !ui.get_writable()
        {
            sheet.invoke_clear();
            return;
        }
        if !ui.get_ready()
            || ui.get_busy()
            || uploads.borrow().is_some()
            || sheet.get_body().is_empty()
            || sheet.get_source().is_empty()
        {
            return;
        }
        let bytes =
            format!("网页摘录 · {}\n\n{}", sheet.get_source(), sheet.get_body()).into_bytes();
        sheet.invoke_clear();
        files::attach_excerpt(&ui, &uploads, bytes);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_text_is_not_intercepted() {
        for raw in [
            "",
            "选中的文字",
            PREFIX,
            "个人助手 · 网页摘录的用法",
            "网址\n\n正文",
        ] {
            assert!(parse(raw).is_none());
        }
    }

    #[test]
    fn preserve_lines_but_do_not_trust_paths_or_empty_clips() {
        let raw = format!("{PREFIX}\r\nbooks.example\r\n\r\n甲\r\n乙");
        assert_eq!(
            parse(&raw),
            Some(Ok(("books.example".into(), "甲\n乙".into())))
        );
        for bad in [
            "\n\n内容",
            "a/b\n\n正文",
            "site?x=9\n\n正文",
            "a\n\n ",
            "a\n\n正文\0",
            "a\nbad\n\n正文",
        ] {
            assert_eq!(parse(&format!("{PREFIX}\n{bad}")), Some(Err(INVALID)));
        }
        let text = format!("{PREFIX}\na.example\n\n{}", "🌿".repeat(24_000));
        assert!(matches!(parse(&text), Some(Ok(_))));
        assert_eq!(parse(&(text + "1")), Some(Err(LONG)));
    }
}
