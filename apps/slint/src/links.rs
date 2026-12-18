use crate::{Chat, Message, transcript};
use slint::ComponentHandle;
use url::Url;

fn target(text: &str) -> Option<Url> {
    if !text.starts_with("https://") || text.contains(['\\', '\r', '\n', '\t']) {
        return None;
    }
    let url = Url::parse(text).ok()?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    Some(url)
}

pub fn answer(text: &str) -> Vec<Message> {
    let mut blocks = transcript::styled_links(text, false, true);
    for row in &mut blocks {
        // Bare URLs are common in research results. Only a whole paragraph is
        // linkified, never prose, quoted content, code, or a guessed substring.
        if row.kind.is_empty()
            && !row.quote
            && !row.bullet
            && !row.body.contains(char::is_whitespace)
            && target(&row.body).is_some()
        {
            row.kind = "website".into();
            row.location = row.body.clone();
        }
        if row.kind != "website" {
            continue;
        }
        if let Some(url) = target(&row.location) {
            row.label = url[url::Position::BeforeHost..url::Position::AfterPort].into();
            if row.body == row.location || row.body == row.label {
                // A domain can contain several different sources. Preserve its path
                // for recognition without displaying access tokens in the query.
                row.body = url.path().trim_matches('/').into();
            }
            row.location = url.as_str().into();
        } else {
            row.kind = "".into();
            row.location = "".into();
        }
    }
    blocks
}

pub fn install(ui: &Chat) {
    use crate::platform::{Native,Services};
    let weak = ui.as_weak();
    ui.on_website(move |href| {
        let Some(url) = target(&href) else { return };
        if !Native::browse(&url) && let Some(ui) = weak.upgrade() {
            ui.set_file_notice("未能打开系统浏览器".into());
        }
    });
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn standalone_sources_show_the_path_and_keep_the_full_target() {
        let rows = answer("https://docs.example.org/app/\n\nhttps://docs.example.org/read/2?k=v");
        assert_eq!(rows[0].label, "docs.example.org");
        assert_eq!(rows[0].body, "app");
        assert_eq!(rows[1].location, "https://docs.example.org/read/2?k=v");
        assert_eq!(rows[1].body, "read/2");
        for text in [
            "正文 https://example.org",
            "    https://example.org",
            "> https://example.org",
            "https://x@example.org",
        ] {
            assert!(
                answer(text).iter().all(|row| row.kind != "website"),
                "{text}"
            );
        }
    }

    #[test]
    fn web_sources_have_real_origins_and_do_not_break_sentences() {
        let rows = answer(
            "请看[申请入口](https://example.org/a?p=1)的步骤。\n\n[官网](https://example.org) · [手册](https://docs.example.org/book)",
        );
        assert_eq!(rows[0].body, "请看申请入口的步骤。");
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[1].location, "https://example.org/a?p=1");
        assert_eq!(rows[3].label, "docs.example.org");
        assert_eq!(rows[3].body, "手册");
        for invalid in [
            "file:///s",
            "https://abc@private.test/x",
            "javascript:void(0)",
            "https://a\\@host",
            "data:text/plain,hi",
        ] {
            assert!(target(invalid).is_none());
        }
        assert!(
            answer("\x60[a](https://example.org)\x60")
                .iter()
                .all(|x| x.kind != "website")
        );
        assert!(answer("[来源](pa:3:8)").iter().any(|x| x.asset == 3));
    }
}
