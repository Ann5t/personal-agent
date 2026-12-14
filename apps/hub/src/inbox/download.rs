//! Optional prefetch after a notice is delivered. It has no access to login
//! cookies, account tokens, proxy credentials or the user's browser session.
use super::App;
use crate::public;
use agent_domain::inbox::documents::{attachments, public_page};
use agent_protocol::inbox::PublicDns;
use agent_storage::NoticeDownload;
use reqwest::header;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::time::timeout;
use url::Url;

enum Content {
    File(std::fs::File),
    Page(String),
}
const MAX_HTML: usize = 768 * 1024;

fn content_type(mime: &str) -> Option<bool> {
    match mime.split(';').next()?.trim().to_ascii_lowercase().as_str() {
        "text/html" | "application/xhtml+xml" => Some(false),
        "application/pdf"
        | "application/octet-stream"
        | "application/x-pdf"
        | "application/zip"
        | "application/x-zip-compressed"
        | "application/msword"
        | "image/jpeg"
        | "image/png"
        | "image/gif"
        | "image/webp" => Some(true),
        s if s.starts_with("application/vnd.") => Some(true),
        _ => None,
    }
}

const OVER: &str = "附件超出剩余缓存空间，可在助手设置中调整。";
const STORAGE: &str = "附件暂时无法保存，请检查主设备可用空间。";
const INVALID: &str = "网站返回的内容无法识别，请打开网站原件。";
type Fetch<T> = Result<T, &'static str>;

async fn get(url: &Url, budget: i64, dns: PublicDns) -> Fetch<Content> {
    let mut res = public::read(url, dns).await?;
    let file = content_type(
        res.headers()
            .get(header::CONTENT_TYPE)
            .and_then(|h| h.to_str().ok())
            .ok_or(INVALID)?,
    )
    .ok_or(INVALID)?;
    let cap = if file { budget as u64 } else { MAX_HTML as u64 };
    let limit = if file {
        OVER
    } else {
        "网页较大，请打开原文查看附件。"
    };
    if res.content_length().is_some_and(|n| n > cap) {
        return Err(limit);
    }
    let mut written = 0u64;
    let mut html = Vec::new();
    let mut temp = if file {
        Some(tokio::fs::File::from_std(
            tempfile::tempfile().map_err(|_| STORAGE)?,
        ))
    } else {
        None
    };
    while let Some(chunk) = res.chunk().await.map_err(|_| public::NETWORK)? {
        written = written.checked_add(chunk.len() as u64).ok_or(limit)?;
        if written > cap {
            return Err(limit);
        }
        if let Some(file) = temp.as_mut() {
            file.write_all(&chunk).await.map_err(|_| STORAGE)?;
        } else {
            html.extend_from_slice(&chunk);
        }
    }
    if let Some(mut f) = temp {
        f.flush().await.map_err(|_| STORAGE)?;
        Ok(Content::File(f.into_std().await))
    } else {
        let mime = res
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|h| h.to_str().ok())
            .unwrap_or("");
        agent_domain::web::markup(&html, mime)
            .map(Content::Page)
            .map_err(|_| INVALID)
    }
}

impl App {
    pub(super) fn start_notice_download(&self, item: NoticeDownload) -> anyhow::Result<()> {
        if !self.db.start_notice_fetch(&item)? {
            return Ok(());
        }
        self.changed();
        let app = self.clone();
        tokio::spawn(async move {
            app.refresh_attachments(&item).await;
        });
        Ok(())
    }
    pub(crate) fn retry_notice_download(&self, id: &str) -> anyhow::Result<()> {
        let item = self.db.retry_notice(id)?;
        self.start_notice_download(item)
    }
    async fn refresh_attachments(&self, item: &NoticeDownload) {
        let result = timeout(Duration::from_secs(140), self.download_notice(item, get))
            .await
            .unwrap_or(Err("附件下载超时。"));
        if self
            .db
            .notice_issue(item, result.err().unwrap_or(""))
            .is_ok()
        {
            self.changed();
        }
    }
    async fn allowance(&self, item: &NoticeDownload) -> Option<(bool, i64)> {
        if self.links.lock().await.has_remote() {
            return None;
        }
        self.db.notice_budget(item).ok().flatten()
    }
    async fn keep_public(
        &self,
        item: &NoticeDownload,
        url: &Url,
        name: &str,
        file: std::fs::File,
    ) -> Fetch<()> {
        if self.allowance(item).await.is_none() {
            return Ok(());
        }
        let (db, item, url, name) = (
            self.db.clone(),
            item.clone(),
            url.to_string(),
            name.to_owned(),
        );
        let changed =
            tokio::task::spawn_blocking(move || db.cache_notice_file(&item, &name, &url, file))
                .await
                .map_err(|_| STORAGE)?
                .map_err(|e| {
                    if e.is::<agent_domain::Invalid>() {
                        INVALID
                    } else {
                        STORAGE
                    }
                })?;
        if changed {
            self.changed();
        }
        Ok(())
    }
    async fn download_notice(
        &self,
        item: &NoticeDownload,
        fetch: impl AsyncFn(&Url, i64, PublicDns) -> Fetch<Content>,
    ) -> Fetch<()> {
        let Some((extra, mut remaining)) = self.allowance(item).await else {
            return Ok(());
        };
        let page = public_page(item.url()).ok_or("此网站不支持自动下载，请打开原文。")?;
        let dns = self.db.public_dns().map_err(|_| STORAGE)?;
        match fetch(&page, remaining, dns).await? {
            Content::File(f) => self.keep_public(item, &page, item.title(), f).await,
            Content::Page(text) => {
                let files = tokio::task::spawn_blocking(move || attachments(&page, &text, extra))
                    .await
                    .map_err(|_| INVALID)?;
                let mut result = Ok(());
                for (url, name) in files {
                    if remaining <= 0 {
                        return Err(OVER);
                    }
                    if self.allowance(item).await.is_none() {
                        return Ok(());
                    }
                    if self.db.public_dns().ok() != Some(dns) {
                        return Err("解析方式已更新，请重试。");
                    }
                    match fetch(&url, remaining, dns).await {
                        Ok(Content::File(f)) => {
                            remaining = remaining
                                .saturating_sub(f.metadata().map_or(remaining, |m| m.len() as i64));
                            if let Err(e) = self.keep_public(item, &url, &name, f).await {
                                result = Err(e);
                            }
                        }
                        Ok(Content::Page(_)) => result = Err("部分附件需要在原网站打开。"),
                        Err(e) => result = Err(e),
                    }
                }
                result
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::public::global;
    use std::io::{Cursor, Write};
    fn fixture(bytes: &[u8]) -> Fetch<Content> {
        let mut file = tempfile::tempfile().map_err(|_| STORAGE)?;
        file.write_all(bytes).map_err(|_| STORAGE)?;
        Ok(Content::File(file))
    }
    #[tokio::test]
    async fn one_click_document_is_subordinate_to_the_notice() -> anyhow::Result<()> {
        use agent_domain::web::citation;
        use agent_protocol::{
            Api, Model, Send, Service, ServiceInput, SpaceKind, inbox::Policy, new_id, now_ms,
        };
        use std::cell::RefCell;
        let dir = tempfile::tempdir()?;
        let app = App::open(dir.path(), None)?;
        let db = &app.db;
        let configure = |api, models| {
            db.configure(ServiceInput {
                service: Service {
                    id: String::new(),
                    name: format!("{api:?}"),
                    endpoint: "http://127.0.0.1:9000".into(),
                    api,
                    models,
                    has_key: false,
                },
                key: None,
            })
        };
        configure(
            Api::Chat,
            vec![Model {
                id: "mock".into(),
                ..Model::default()
            }],
        )?;
        let source = configure(Api::Searxng, vec![])?.id;
        let mut policy = Policy {
            discovery_source: source,
            offline_pdf: true,
            offline_extra: true,
            ..Policy::initial()
        };
        assert!(db.set_inbox(&policy, 1).is_err());
        db.set_inbox(&policy, 0)?;
        let project = db.create_space(SpaceKind::Project, "实验记录")?;
        let message: Send = serde_json::from_value(serde_json::json!({
            "request":new_id(),"choice":db.overview()?.defaults,"text":"想参加山海杯","space":project.id
        }))?;
        db.begin(&message)?;
        let job = db.reserve_inbox(now_ms() + 1, true)?.pop().unwrap();
        let hit = citation(
            "https://contest.example.org/news",
            "山海杯报名通知",
            "组委会已发布日程",
        )
        .unwrap();
        let item = db.deliver_follow(&job, Ok(vec![hit]))?.unwrap();
        assert!(db.start_notice_fetch(&item)?);
        assert!(!db.start_notice_fetch(&item)?);
        assert!(db.inbox(false, None)?.notices[0].downloading);
        let calls = RefCell::new(Vec::new());
        let data = b"%PDF-1.7\nsample\n%%EOF";
        let mut workbook = vec![0u8; 17 * 1024 * 1024 + 13];
        workbook[..4].copy_from_slice(b"PK\x03\x04");
        let tail = workbook.len() - 4;
        workbook[tail..].copy_from_slice(b"PK\x05\x06");
        app.download_notice(&item, async |url: &Url, _budget: i64, _: PublicDns| {
            calls.borrow_mut().push(url.to_string());
            match url.path() {
                "/news" => Ok(Content::Page(
                    r#"<a href="http://127.0.0.1/a.pdf">Bad</a>
                   <a href="/a.pdf">报名附件</a><a href="/b.pdf">另一个</a>
                   <a href="/form.xlsx">报名表</a><a href="/tool.exe">免安装</a>"#
                        .into(),
                )),
                "/a.pdf" => fixture(data),
                "/b.pdf" => fixture(b"<html>error page</html>"),
                "/form.xlsx" => fixture(&workbook),
                _ => panic!("unexpected destination"),
            }
        })
        .await
        .expect_err("The second link returned a disguised HTML error page");
        db.notice_issue(&item, INVALID)?;
        assert!(!db.inbox(false, None)?.notices[0].downloading);
        assert_eq!(db.inbox(false, None)?.notices[0].download_issue, INVALID);
        let again = db.retry_notice(item.id())?;
        assert!(db.start_notice_fetch(&again)?);
        db.notice_issue(&again, "")?;
        assert_eq!(calls.borrow().len(), 4);
        let notices = db.inbox(false, None)?.notices;
        let files = &notices[0].files;
        assert_eq!(files.len(), 2);
        let pdf = files.iter().find(|f| f.name == "报名附件.pdf").unwrap();
        let sheet = files.iter().find(|f| f.name == "报名表.xlsx").unwrap();
        let id = &pdf.id;
        assert_eq!(db.download_part(id, 1, 0, data.len())?, data);
        assert!(db.open_notice_file(&new_id(), id, None).is_err());
        assert!(db.document_header(id, 1).is_err());
        assert!(!db.cache_notice_file(
            &item,
            "不同站点",
            "https://other.example.org/xx.pdf",
            Cursor::new(data)
        )?);
        assert!(!db.cache_notice_file(
            &item,
            "重复",
            "https://contest.example.org/xx.pdf",
            Cursor::new(data)
        )?);
        assert_eq!(
            db.download_header(&sheet.id, 1)?.size,
            workbook.len() as i64
        );
        assert_eq!(
            db.download_part(&sheet.id, 1, tail as i64, 4)?,
            &workbook[tail..]
        );
        assert!(db.search("报名表", None)?.is_empty());
        let (saved, _) = db.open_notice_file(item.id(), &sheet.id, Some(&project.id))?;
        assert_eq!(saved.digest, sheet.digest);
        assert!(saved.shared);
        policy.offline_extra = false;
        db.set_inbox(&policy, 1)?;
        assert!(db.download_header(&sheet.id, 1).is_err());
        assert_eq!(
            db.document_part(&saved.id, 1, tail as i64, 4)?,
            &workbook[tail..]
        );
        assert_eq!(db.inbox(false, None)?.notices[0].files.len(), 1);
        policy.offline_pdf = false;
        db.set_inbox(&policy, 2)?;
        assert!(db.notice_budget(&item)?.is_none());
        assert!(db.download_part(id, 1, 0, data.len()).is_err());
        assert!(db.inbox(false, None)?.notices[0].files.is_empty());
        app.download_notice(&item, async |_: &Url, _: i64, _: PublicDns| {
            panic!("lost consent")
        })
        .await
        .unwrap();
        Ok(())
    }
    #[tokio::test]
    #[ignore = "fetches public W3C and Microsoft example files, requires internet"]
    async fn public_document_transport() -> anyhow::Result<()> {
        use std::io::{Read, Seek};
        let samples = [
            (
                "https://www.w3.org/WAI/ER/tests/xhtml/testfiles/resources/pdf/dummy.pdf",
                "sample.pdf",
            ),
            (
                "https://download.microsoft.com/download/1/4/E/14EDED28-6C58-4055-A65C-23B4DA81C4DE/Financial%20Sample.xlsx",
                "sample.xlsx",
            ),
        ];
        let mut count = 0;
        for (link, name) in samples {
            let url = Url::parse(link)?;
            if let Ok(Content::File(mut f)) =
                get(&url, 12 * 1024 * 1024, PublicDns::Cloudflare).await
            {
                f.rewind()?;
                let mut b = vec![];
                f.read_to_end(&mut b)?;
                assert_eq!(
                    agent_domain::inbox::documents::verified_name(&url, "sample", &b, &b, true)
                        .as_deref(),
                    Some(name)
                );
                println!("{name} • {} bytes", b.len());
                count += 1;
            } else {
                eprintln!("Could not reach {name}");
            }
        }
        assert_eq!(count, samples.len());
        Ok(())
    }

    #[test]
    fn public_only() {
        for ip in [
            "127.0.0.1",
            "0.0.0.0",
            "10.0.0.1",
            "169.254.169.254",
            "100.100.100.200",
            "192.168.0.1",
            "172.31.0.1",
            "198.18.0.1",
            "192.0.0.9",
            "168.63.129.16",
            "233.1.1.1",
            "255.255.255.255",
            "::1",
            "::ffff:127.0.0.1",
            "64:ff9b::1",
            "fc00::1",
            "fe80::1",
            "ff00::1",
            "2001::1",
            "2001:db8::1",
            "2002:7f00:1::",
            "3fff:123::1",
        ] {
            assert!(!global(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["1.1.1.1", "114.114.114.114", "2606:4700:4700::1111"] {
            assert!(global(ip.parse().unwrap()));
        }
        assert_eq!(content_type("application/pdf; charset=binary"), Some(true));
        assert_eq!(content_type("text/html; charset=UTF-8"), Some(false));
        assert_eq!(content_type("application/javascript"), None);
    }
}
