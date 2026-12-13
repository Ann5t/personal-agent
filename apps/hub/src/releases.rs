//! On-demand checks against the project's public releases. GitHub provides
//! discovery and delivery, never the trust root for an executable.
use agent_domain::Invalid;
use anyhow::{Context, Result, ensure};
use reqwest::{Client, Url, redirect::Policy};
use serde_json::Value;
use std::time::Duration;

const PROJECT: &str = "Ann5t/personal-agent";
const UNAVAILABLE: Invalid = Invalid("无法读取 GitHub 发布页，请检查网络或手动下载安装包。");
#[cfg(not(target_os = "android"))]
const LIMIT: usize = 160 * 1024 * 1024;
const APK_LIMIT: usize = 32 * 1024 * 1024;
#[cfg(target_os = "android")]
const LIMIT: usize = APK_LIMIT;

#[derive(Debug, serde::Serialize)]
pub(crate) struct Release {
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    android: Option<AndroidPackage>,
}
#[derive(Debug, serde::Serialize)]
struct AndroidPackage {
    version: String,
    size: usize,
    digest: String,
}

pub(super) fn numeric(version: &str) -> Option<[u32; 3]> {
    let mut nums = [0; 3];
    let mut parts = version.split('.');
    for dest in &mut nums {
        let part = parts.next()?;
        if part.len() > 9
            || part.len() > 1 && part.starts_with('0')
            || !part.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        *dest = part.parse().ok()?;
    }
    parts.next().is_none().then_some(nums)
}
#[cfg(not(target_os = "android"))]
fn arch() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x64"
    }
}

fn official(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port_or_known_default() == Some(443)
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(
            url.host_str(),
            Some(
                "github.com"
                    | "api.github.com"
                    | "release-assets.githubusercontent.com"
                    | "objects.githubusercontent.com"
                    | "github-releases.githubusercontent.com"
            )
        )
}

fn client(timeout_secs: u64) -> Result<Client> {
    Client::builder()
        .https_only(true)
        .user_agent(concat!("personal-agent/", env!("CARGO_PKG_VERSION")))
        .redirect(Policy::custom(|attempt| {
            if attempt.previous().len() >= 4 || !official(attempt.url()) {
                attempt.stop()
            } else {
                attempt.follow()
            }
        }))
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .context(UNAVAILABLE)
}

async fn read(url: String, limit: usize) -> Result<Vec<u8>> {
    let timeout = if limit == LIMIT { 160 } else { 22 };
    let mut response = client(timeout)?
        .get(url)
        .send()
        .await
        .context(UNAVAILABLE)?;
    ensure!(response.status() == reqwest::StatusCode::OK, UNAVAILABLE);
    const LARGE: Invalid = Invalid("更新文件超出大小限制。");
    let length = response.content_length().unwrap_or_default();
    ensure!(length <= limit as u64, LARGE);
    let mut data = Vec::with_capacity(length as usize);
    while let Some(chunk) = response.chunk().await.context(UNAVAILABLE)? {
        ensure!(data.len() + chunk.len() <= limit, LARGE);
        data.extend_from_slice(&chunk);
    }
    ensure!(
        !data.is_empty() && (length == 0 || data.len() == length as usize),
        UNAVAILABLE
    );
    Ok(data)
}

fn android_asset(item: &Value, version: &str) -> Option<AndroidPackage> {
    let name = format!("personal-agent-{version}-android.apk");
    let entry = item["assets"]
        .as_array()?
        .iter()
        .find(|a| a["name"] == name && a["state"] == "uploaded")?;
    let size = entry["size"].as_u64()?;
    let digest = entry["digest"].as_str()?.strip_prefix("sha256:")?;
    if !(1..=APK_LIMIT as u64).contains(&size)
        || digest.len() != 64
        || !digest
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return None;
    }
    Some(AndroidPackage {
        version: version.to_string(),
        size: size as usize,
        digest: digest.to_string(),
    })
}
fn select_version(bytes: &[u8]) -> Result<Release> {
    let items: Vec<Value> = serde_json::from_slice(bytes).context(UNAVAILABLE)?;
    let (_, version, item) = items
        .iter()
        .filter(|it| it["draft"] == false)
        .filter_map(|item| {
            let version = item["tag_name"].as_str()?.strip_prefix('v')?;
            Some((numeric(version)?, version, item))
        })
        .max_by_key(|x| x.0)
        .context(UNAVAILABLE)?;
    Ok(Release {
        version: version.to_owned(),
        android: android_asset(item, version),
    })
}
// The public Atom feed remains available when devices sharing an IP have used
// up the anonymous API allowance. Only accept this project's release links.
// Never follow a URL from a feed entry, its title, or its HTML description.
fn feed_version(bytes: &[u8]) -> Result<String> {
    const ATOM: &str = "http://www.w3.org/2005/Atom";
    let root = roxmltree::Document::parse_with_options(
        std::str::from_utf8(bytes).context(UNAVAILABLE)?,
        roxmltree::ParsingOptions {
            nodes_limit: 4096,
            ..Default::default()
        },
    )
    .context(UNAVAILABLE)?;
    let feed = root.root_element();
    ensure!(feed.has_tag_name((ATOM, "feed")), UNAVAILABLE);
    let prefix = format!("https://github.com/{PROJECT}/releases/tag/v");
    feed.children()
        .filter(|node| node.has_tag_name((ATOM, "entry")))
        .flat_map(|entry| entry.children())
        .filter(|node| {
            node.has_tag_name((ATOM, "link")) && node.attribute("rel") == Some("alternate")
        })
        .filter_map(|node| {
            let v = node.attribute("href")?.strip_prefix(&prefix)?;
            Some((numeric(v)?, v))
        })
        .max_by_key(|item| item.0)
        .map(|(_, v)| v.to_owned())
        .context(UNAVAILABLE)
}

pub(crate) async fn latest() -> Result<Release> {
    const INDEX_LIMIT: usize = 2 * 1024 * 1024;
    let api = format!("https://api.github.com/repos/{PROJECT}/releases?per_page=12");
    if let Ok(bytes) = read(api, INDEX_LIMIT).await
        && let Ok(release) = select_version(&bytes)
    {
        return Ok(release);
    }
    let feed = format!("https://github.com/{PROJECT}/releases.atom");
    let version = feed_version(&read(feed, INDEX_LIMIT).await?)?;
    #[cfg(target_os = "android")]
    let android = if numeric(&version) > numeric(agent_protocol::VERSION) {
        // Keep the manual release link available if metadata is incomplete.
        feed_apk(&version).await.ok()
    } else {
        None
    };
    #[cfg(not(target_os = "android"))]
    let android = None;
    Ok(Release { version, android })
}

fn asset_url(version: &str, name: &str) -> String {
    format!("https://github.com/{PROJECT}/releases/download/v{version}/{name}")
}

async fn asset(version: &str, name: &str, limit: usize) -> Result<Vec<u8>> {
    read(asset_url(version, name), limit).await
}

#[cfg(any(windows, target_os = "android", test))]
async fn signed_digest(version: &str, name: &str) -> Result<String> {
    let (body, signature) = tokio::try_join!(
        asset(version, "SHA256SUMS.txt", 64 * 1024),
        asset(version, "SHA256SUMS.sig", 180)
    )?;
    verify_manifest(name, &body, &signature)
}

// Atom has no asset metadata. A check must never download the whole APK or
// ask Android for install permission. Verify the bytes again at install time.
#[cfg(any(target_os = "android", test))]
async fn feed_apk(version: &str) -> Result<AndroidPackage> {
    let name = format!("personal-agent-{version}-android.apk");
    let digest = signed_digest(version, &name).await?;
    let response = client(22)?
        .head(asset_url(version, &name))
        .send()
        .await
        .context(UNAVAILABLE)?;
    ensure!(response.status() == reqwest::StatusCode::OK, UNAVAILABLE);
    let size = response
        .headers()
        .get(reqwest::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|v| (1..=APK_LIMIT).contains(v))
        .context(UNAVAILABLE)?;
    Ok(AndroidPackage {
        version: version.to_owned(),
        size,
        digest,
    })
}

pub(crate) async fn download(version: &str) -> Result<Vec<u8>> {
    let next = numeric(version).context(Invalid("更新版本号无效。"))?;
    ensure!(
        next > numeric(agent_protocol::VERSION).context(UNAVAILABLE)?,
        Invalid("没有更高的版本。")
    );
    #[cfg(windows)]
    let name = format!("personal-agent-{version}-windows-{}-setup.exe", arch());
    #[cfg(target_os = "linux")]
    let name = format!("personal-agent-{version}-linux-{}.run", arch());
    #[cfg(target_os = "android")]
    let name = format!("personal-agent-{version}-android.apk");
    #[cfg(any(windows, target_os = "android"))]
    let expected = signed_digest(version, &name).await?;
    let data = asset(version, &name, LIMIT).await?;
    #[cfg(any(windows, target_os = "android"))]
    ensure!(
        data.starts_with(if cfg!(windows) { b"MZ" } else { b"PK" })
            && agent_domain::digest(&data) == expected,
        Invalid("安装包校验未通过，当前版本没有改变。")
    );
    // Linux checks the .run's embedded signature before handing it to sh.
    Ok(data)
}
#[cfg(any(windows, target_os = "android", test))]
fn verify_manifest(name: &str, body: &[u8], signature: &[u8]) -> Result<String> {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
    use ring::signature::{ED25519, UnparsedPublicKey};
    const KEY: &str = include_str!("../../../tools/release-key.txt");
    const BAD: Invalid = Invalid("发布签名或文件摘要不匹配，未安装。");
    let signature = B64
        .decode(std::str::from_utf8(signature).context(BAD)?.trim())
        .context(BAD)?;
    let key = UnparsedPublicKey::new(&ED25519, B64.decode(KEY.trim()).context(BAD)?);
    let message = [b"personal-agent-sums-v1\n".as_slice(), body].concat();
    ensure!(key.verify(&message, &signature).is_ok(), BAD);
    let mut lines = std::str::from_utf8(body)
        .context(BAD)?
        .lines()
        .filter_map(|line| line.split_once("  "))
        .filter(|(_, entry)| *entry == name);
    let (hash, _) = lines.next().context(BAD)?;
    ensure!(
        lines.next().is_none() && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
        BAD
    );
    Ok(hash.to_owned())
}

#[cfg(windows)]
pub(crate) async fn install(version: &str) -> Result<()> {
    static BUSY: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _lock = BUSY.try_lock().map_err(|_| Invalid("正在处理这次下载。"))?;
    const PORTABLE: Invalid = Invalid("当前是便携版，请在发布页下载并运行安装程序。");
    let root = dirs::data_local_dir()
        .context(PORTABLE)?
        .join("Programs")
        .join("PersonalAgent")
        .join("app");
    let binary = std::env::current_exe().context(PORTABLE)?;
    ensure!(
        root.join("install.ini").is_file()
            && root
                .join("personal-agent.exe")
                .canonicalize()
                .context(PORTABLE)?
                == binary.canonicalize().context(PORTABLE)?,
        PORTABLE
    );
    let data = download(version).await?;
    let version = version.to_string();
    tokio::task::spawn_blocking(move || launch(&version, data)).await?
}
#[cfg(windows)]
fn launch(version: &str, data: Vec<u8>) -> Result<()> {
    use std::{
        fs::OpenOptions,
        io::{Read, Write},
        process::Command,
    };
    let dir = dirs::cache_dir()
        .context(UNAVAILABLE)?
        .join("PersonalAgent")
        .join("Updates");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!(
        "personal-agent-{version}-{}.exe",
        agent_protocol::new_id()
    ));
    let start = || -> Result<()> {
        use std::os::windows::fs::OpenOptionsExt;
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(&path)?;
        out.write_all(&data)?;
        out.sync_all()?;
        drop(out);
        let mut locked = OpenOptions::new().read(true).share_mode(1).open(&path)?;
        let mut bytes = vec![];
        (&mut locked)
            .take(LIMIT as u64 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(bytes == data, Invalid("写入的安装包未通过校验。"));
        Command::new(&path)
            .arg("/FROMAPP")
            .spawn()
            .context(Invalid("未能打开安装程序。请检查系统提示。"))?;
        Ok(())
    };
    let result = start();
    if result.is_err() {
        let _ = std::fs::remove_file(path);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn never_use_a_draft_or_non_numeric_tag() {
        assert_eq!(
            select_version(
                br#"[{"tag_name":"v1.2.11","draft":false},{"tag_name":"v1.2.9","draft":false},
            {"tag_name":"v9.0.0","draft":true},{"tag_name":"v12.0.0/foo","draft":false}]"#
            )
            .unwrap()
            .version,
            "1.2.11"
        );
        for v in ["", "1.2", "01.2.3", "-1.2.3", "1.2.3.4", "1.2.+3", "1.2.3/"] {
            assert!(numeric(v).is_none());
        }
    }
    #[test]
    fn only_actual_release_links_from_the_project_feed_count() {
        let feed = br#"<feed xmlns="http://www.w3.org/2005/Atom">
          <entry><title>v9.9.9</title>
            <link rel="alternate" href="https://github.com/Ann5t/personal-agent/releases/tag/v1.1.11"/>
            <content><link rel="alternate" href="https://github.com/Ann5t/personal-agent/releases/tag/v5.0.0"/></content>
          </entry>
          <entry><link rel="alternate" href="https://github.com/Ann5t/personal-agent/releases/tag/v1.1.9"/></entry>
          <entry><link rel="alternate" href="https://github.com/other/personal-agent/releases/tag/v6.0.0"/></entry>
          <entry><link rel="alternate" href="https://github.com/Ann5t/personal-agent/releases/tag/v7.0.0/foo"/></entry>
          <entry><link rel="self" href="https://github.com/Ann5t/personal-agent/releases/tag/v8.0.0"/></entry>
        </feed>"#;
        assert_eq!(feed_version(feed).unwrap(), "1.1.11");
        for bad in [
            "<feed/>",
            "<html>503</html>",
            "<feed>",
            "<!DOCTYPE root [<!ENTITY t 'a'>]><root/>",
        ] {
            assert!(feed_version(bad.as_bytes()).is_err());
        }
    }

    #[tokio::test]
    #[ignore = "online release check against a published PA_TEST_PUBLIC version"]
    async fn published_feed_apk_matches_local_file() {
        let dir = std::path::PathBuf::from(std::env::var_os("PA_TEST_PUBLIC").unwrap());
        let feed = format!("https://github.com/{PROJECT}/releases.atom");
        let v = feed_version(&read(feed, 2 * 1024 * 1024).await.unwrap()).unwrap();
        let apk = feed_apk(&v).await.unwrap();
        let bytes = std::fs::read(dir.join(format!("personal-agent-{v}-android.apk"))).unwrap();
        assert_eq!(apk.size, bytes.len());
        assert_eq!(apk.digest, agent_domain::digest(&bytes));
    }

    #[test]
    fn reject_untrusted_redirect_and_use_only_the_expected_apk() {
        for link in [
            "http://github.com/a",
            "https://github.com.example.org/",
            "https://github.com:9530/",
            "https://example.org@github.com/",
            "https://127.0.0.1/",
        ] {
            assert!(!official(&Url::parse(link).unwrap()));
        }
        assert!(official(
            &Url::parse("https://release-assets.githubusercontent.com/a").unwrap()
        ));
        let item = serde_json::json!({"assets":[{"name":"personal-agent-1.2.3-android.apk","state":"uploaded","size":89,"digest":format!("sha256:{}", "f".repeat(64))}]});
        assert_eq!(android_asset(&item, "1.2.3").unwrap().size, 89);
        assert!(android_asset(&item, "1.2.4").is_none());
        assert!(android_asset(&serde_json::json!({}), "1.2.4").is_none());
    }
    #[test]
    fn no_unsigned_file() {
        assert!(verify_manifest("setup.exe", b"fake", b"BAD").is_err());
    }

    #[test]
    #[ignore = "run after packaging with PA_TEST_RELEASE pointing to a signed release"]
    fn packaged_manifest() {
        let folder = std::path::PathBuf::from(std::env::var_os("PA_TEST_RELEASE").unwrap());
        let body = std::fs::read(folder.join("SHA256SUMS.txt")).unwrap();
        let signature = std::fs::read(folder.join("SHA256SUMS.sig")).unwrap();
        let mut changed = body.clone();
        changed[0] ^= 1;
        for suffix in [
            "android.apk",
            "windows-x64-setup.exe",
            "windows-arm64-setup.exe",
            "linux-x64.run",
            "linux-arm64.run",
        ] {
            let name = format!("personal-agent-{}-{suffix}", agent_protocol::VERSION);
            let bytes = std::fs::read(folder.join(&name)).unwrap();
            assert_eq!(
                verify_manifest(&name, &body, &signature).unwrap(),
                agent_domain::digest(&bytes)
            );
            assert!(verify_manifest(&name, &changed, &signature).is_err());
        }
        assert!(verify_manifest("missing.exe", &body, &signature).is_err());
    }
}
