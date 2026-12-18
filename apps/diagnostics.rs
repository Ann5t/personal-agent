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
    let Some(log) = LOG.get() else { return };
    let Ok(path) = log.lock() else { return };
    let value = serde_json::json!({
        "time":SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis(),
        "component":env!("CARGO_PKG_NAME"),"version":env!("CARGO_PKG_VERSION"),"os":std::env::consts::OS,
        "event":event,"trace":key.map(|k|Sha256::digest(k.as_bytes())[..8].iter().map(|v|format!("{v:02x}")).collect::<String>()),
        "turn":seq,"ms":ms,"tokens":tokens
    });
    let _ = append(&path, &value);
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
    init(dir.path());
    let path = dir.path().join("events.jsonl");
    fs::File::create(&path)
        .unwrap()
        .set_len(1024 * 1024)
        .unwrap();
    record("send", Some("private-test-sentinel"), Some(1), None, None);
    let line = fs::read_to_string(&path).unwrap();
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
