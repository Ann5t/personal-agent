//! Local diagnostics: only compile-time event labels, counters and one-way request tags.
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};
static LOG: OnceLock<Mutex<PathBuf>> = OnceLock::new();
pub fn init(dir: &Path) {
    LOG.get_or_init(|| Mutex::new(dir.join("events.jsonl")));
    record("startup", None, None, None, None);
}
pub fn record(
    event: &'static str,
    key: Option<&str>,
    seq: Option<i64>,
    ms: Option<u64>,
    tokens: Option<u64>,
) {
    tagged(event, key.map(trace_id).as_deref(), seq, ms, tokens);
}

pub fn trace_id(key: &str) -> String {
    Sha256::digest(key.as_bytes())[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

// The opaque correlation tag is the only string accepted from another
// component. Never use a room, invitation, file or device name as a label.
pub fn valid_tag(value: &str) -> bool {
    value.len() == 16
        && value
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

fn resident_kib() -> Option<u64> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let status = fs::read_to_string("/proc/self/status").ok()?;
        status
            .lines()
            .find_map(|line| line.strip_prefix("VmRSS:"))?
            .split_whitespace()
            .next()?
            .parse()
            .ok()
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        None
    }
}

pub fn tagged(
    event: &'static str,
    trace: Option<&str>,
    seq: Option<i64>,
    ms: Option<u64>,
    tokens: Option<u64>,
) {
    let Some(log) = LOG.get() else { return };
    let Ok(path) = log.lock() else { return };
    let _ = append(&path, &entry(event, trace, seq, ms, tokens));
}

fn entry(
    event: &'static str,
    trace: Option<&str>,
    seq: Option<i64>,
    ms: Option<u64>,
    tokens: Option<u64>,
) -> serde_json::Value {
    serde_json::json!({
        "time":SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis(),
        "component":env!("CARGO_PKG_NAME"),"version":env!("CARGO_PKG_VERSION"),"os":std::env::consts::OS,
        "event":event,"trace":trace.filter(|s|valid_tag(s)), "process_rss_kib":resident_kib(),
        "turn":seq,"ms":ms,"tokens":tokens
    })
}
fn append(path: &Path, value: &serde_json::Value) -> std::io::Result<()> {
    if path.metadata().is_ok_and(|m| m.len() >= 1024 * 1024) {
        fs::rename(path, path.with_extension("previous"))?;
    }
    let mut opts = fs::OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    writeln!(opts.open(path)?, "{value}")
}
#[cfg(test)]
#[test]
fn rotates_without_raw_identifiers() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("events.jsonl");
    fs::File::create(&path)
        .unwrap()
        .set_len(1024 * 1024)
        .unwrap();
    append(
        &path,
        &entry(
            "send",
            Some(&trace_id("private-test-sentinel")),
            Some(1),
            None,
            None,
        ),
    )
    .unwrap();
    let line = fs::read_to_string(&path).unwrap();
    append(
        &path,
        &entry("accepted", Some("private-test-sentinel"), None, None, None),
    )
    .unwrap();
    assert!(
        !fs::read_to_string(&path)
            .unwrap()
            .contains("private-test-sentinel")
    );
    assert!(valid_tag(&trace_id("private-test-sentinel")));
    assert!(!valid_tag("12345678901234\na"));
    assert!(path.with_extension("previous").exists());
    assert!(!line.contains("private-test-sentinel"));
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&line).unwrap()["trace"]
            .as_str()
            .unwrap()
            .len(),
        16
    );
}
