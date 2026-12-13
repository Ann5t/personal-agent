//! Optional prefetch after a notice is delivered. It has no access to login
//! cookies, account tokens, proxy credentials or the user's browser session.
use super::App;
use agent_domain::inbox::documents::{attachments, public_page, valid_pdf};
use agent_protocol::inbox::MAX_PDF;
use agent_storage::NoticeDownload;
use reqwest::{Client, header, redirect};
use std::{net::IpAddr, time::Duration};
use tokio::{net::lookup_host, time::timeout};
use url::Url;

enum Content {
    Pdf(Vec<u8>),
    Page(String),
}
const MAX_HTML: usize = 768 * 1024;

fn global(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let [a, b, c, d] = v.octets();
            !v.is_private()
                && !v.is_loopback()
                && !v.is_link_local()
                && !v.is_documentation()
                && a != 0
                && a < 224
                && !matches!(
                    (a, b, c, d),
                    (100, 64..=127, _, _)
                        | (192, 0, 0, _)
                        | (192, 88, 99, _)
                        | (198, 18..=19, _, _)
                        | (168, 63, 129, 16)
                )
        }
        IpAddr::V6(v) => {
            let [a, b, ..] = v.segments();
            (0x2000..=0x3fff).contains(&a)
                && !matches!(
                    (a, b),
                    (0x2001, 0..=0x01ff | 0x0db8) | (0x2002, _) | (0x3fff, 0..=0x0fff)
                )
        }
    }
}

fn content_type(mime: &str) -> Option<bool> {
    match mime.split(';').next()?.trim().to_ascii_lowercase().as_str() {
        "text/html" | "application/xhtml+xml" => Some(false),
        "application/pdf" | "application/octet-stream" | "application/x-pdf" => Some(true),
        _ => None,
    }
}

async fn get(url: &Url) -> Option<Content> {
    let target = public_page(url.as_str())?;
    let host = target.domain()?;
    let addresses = timeout(Duration::from_secs(4), lookup_host((host, 443)))
        .await
        .ok()?
        .ok()?
        .collect::<Vec<_>>();
    // Reject mixed answers. Pin every possible connection to validated addresses
    // without replacing the hostname used for SNI or certificate verification.
    if addresses.is_empty()
        || addresses.len() > 64
        || !addresses.iter().all(|addr| global(addr.ip()))
    {
        return None;
    }
    let agent = Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(redirect::Policy::none())
        .retry(reqwest::retry::never())
        .referer(false)
        .resolve_to_addrs(host, &addresses)
        .timeout(Duration::from_secs(9))
        .connect_timeout(Duration::from_secs(5))
        .build()
        .ok()?;
    let mut res = agent
        .get(target)
        .header(header::ACCEPT, "application/pdf, text/html;q=0.9")
        .header(header::ACCEPT_ENCODING, "identity")
        .send()
        .await
        .ok()?;
    if res.status() != reqwest::StatusCode::OK || !addresses.contains(&res.remote_addr()?) {
        return None;
    }
    let pdf = content_type(res.headers().get(header::CONTENT_TYPE)?.to_str().ok()?)?;
    let cap = if pdf { MAX_PDF } else { MAX_HTML };
    if res.content_length().is_some_and(|n| n > cap as u64) {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = res.chunk().await.ok()? {
        if bytes.len() + chunk.len() > cap {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    if pdf {
        valid_pdf(&bytes).then_some(Content::Pdf(bytes))
    } else {
        String::from_utf8(bytes).ok().map(Content::Page)
    }
}

impl App {
    pub(super) fn start_notice_download(&self, item: NoticeDownload) {
        if !self.db.can_download_notice(&item).unwrap_or(false) {
            return;
        }
        let app = self.clone();
        tokio::spawn(async move {
            let _ = timeout(Duration::from_secs(25), app.download_notice(&item, get)).await;
        });
    }
    async fn wants_pdf(&self, item: &NoticeDownload) -> bool {
        !self.links.lock().await.has_remote() && self.db.can_download_notice(item).unwrap_or(false)
    }
    async fn download_notice(
        &self,
        item: &NoticeDownload,
        fetch: impl AsyncFn(&Url) -> Option<Content>,
    ) {
        let Some(page) = public_page(item.url()) else {
            return;
        };
        if !self.wants_pdf(item).await {
            return;
        }
        let Some(payload) = fetch(&page).await else {
            return;
        };
        let store = |url: &Url, name: &str, data: &[u8]| {
            if self
                .db
                .cache_notice_pdf(item, name, url.as_str(), data)
                .unwrap_or(false)
            {
                self.changed();
            }
        };
        match payload {
            Content::Pdf(data) => {
                if self.wants_pdf(item).await {
                    store(&page, item.title(), &data);
                }
            }
            Content::Page(text) => {
                let Ok(files) =
                    tokio::task::spawn_blocking(move || attachments(&page, &text)).await
                else {
                    return;
                };
                for (url, name) in files {
                    if !self.wants_pdf(item).await {
                        return;
                    }
                    if let Some(Content::Pdf(data)) = fetch(&url).await
                        && self.wants_pdf(item).await
                    {
                        store(&url, &name, &data);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
            ..Policy::initial()
        };
        assert!(db.configure_inbox(&policy, 0, false).is_err());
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
        let calls = RefCell::new(Vec::new());
        let data = b"%PDF-1.7\nsample\n%%EOF";
        app.download_notice(&item, async |url: &Url| {
            calls.borrow_mut().push(url.to_string());
            match url.path() {
                "/news" => Some(Content::Page(
                    r#"<a href="http://127.0.0.1/a.pdf">Bad</a>
                   <a href="/a.pdf">报名附件</a><a href="/b.pdf">另一个</a>"#
                        .into(),
                )),
                "/a.pdf" => Some(Content::Pdf(data.to_vec())),
                "/b.pdf" => Some(Content::Pdf(b"<html>error page</html>".to_vec())),
                _ => panic!("unexpected destination"),
            }
        })
        .await;
        assert_eq!(calls.borrow().len(), 3);
        let notices = db.inbox(false, None)?.notices;
        let pdfs = &notices[0].pdfs;
        assert_eq!(pdfs.len(), 1);
        assert_eq!(pdfs[0].name, "报名附件.pdf");
        let id = &pdfs[0].id;
        assert_eq!(db.notice_pdf(item.id(), id)?, data);
        assert!(db.notice_pdf(&new_id(), id).is_err());
        assert!(!db.cache_notice_pdf(
            &item,
            "不同站点",
            "https://other.example.org/xx.pdf",
            data
        )?);
        assert!(!db.cache_notice_pdf(&item, "重复", "https://contest.example.org/xx.pdf", data)?);
        policy.offline_pdf = false;
        db.set_inbox(&policy, 1)?;
        assert!(!db.can_download_notice(&item)?);
        assert!(db.notice_pdf(item.id(), id).is_err());
        assert!(db.inbox(false, None)?.notices[0].pdfs.is_empty());
        app.download_notice(&item, async |_: &Url| panic!("lost consent"))
            .await;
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
