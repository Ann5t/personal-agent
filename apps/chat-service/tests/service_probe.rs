//! Drive the same setup prompts the desktop consumes. No account or model.
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::Duration,
};

const SERVICE: &str = env!("CARGO_BIN_EXE_agent-chat-service");
const VERSION: &str = env!("CARGO_PKG_VERSION");

fn menu(home: &Path, choices: &[u8]) -> Result<Vec<Value>> {
    let mut child = Command::new(SERVICE)
        .args(["--setup", "settings"])
        .env("PA_SERVER_HOME", home)
        .env("CODEX_HOME", home.join("unused"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    child.stdin.take().unwrap().write_all(choices)?;
    let out = child.wait_with_output()?;
    assert!(out.status.success());
    Ok(String::from_utf8(out.stdout)?
        .lines()
        .map(serde_json::from_str)
        .collect::<serde_json::Result<_>>()?)
}

#[test]
fn timeout_offers_recheck_without_starting_or_reconfiguring_the_owner() -> Result<()> {
    let root = tempfile::tempdir()?;
    let home = root.path().join("host");
    let data = home.join("data");
    let bin = home.join("bin");
    fs::create_dir_all(&bin)?;
    let owner = format!("{VERSION}:{}", "a".repeat(32));
    fs::write(bin.join("instance"), &owner)?;
    fs::write(bin.join("preview-version"), VERSION)?;
    let config = json!({"owner":owner,"automatic":false,"network":"direct",
        "codex":home.join("absent"),"python":home.join("absent"),
        "access":{"listen":["127.0.0.1:38126"],"external":[]}})
    .to_string();
    fs::write(home.join("host.json"), &config)?;
    let check = Command::new(SERVICE)
        .arg("--check-store")
        .arg(&data)
        .output()?;
    assert!(
        check.status.success(),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );
    let stopped = menu(&home, b"0\n")?;
    assert!(
        stopped[0]["body"]
            .as_str()
            .context("menu")?
            .contains("已暂停")
    );
    assert_eq!(stopped[0]["choices"][0], "启动主服务");

    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let port = listener.local_addr()?.port();
    fs::write(
        data.join("owner.addr"),
        format!("{port} {VERSION} {}", "b".repeat(32)),
    )?;
    let owner = thread::spawn(move || -> Result<()> {
        // The first connection completes its handshake but stalls the reply.
        // Keep it open until we see a fresh probe, without relying on sleeps.
        let mut held = None;
        for attempt in 0..2 {
            let (mut s, _) = listener.accept()?;
            s.set_read_timeout(Some(Duration::from_secs(8)))?;
            let mut key = [0; 32];
            s.read_exact(&mut key)?;
            assert_eq!(&key, &[b'b'; 32]);
            s.write_all(&[1])?;
            let mut line = String::new();
            BufReader::new(&s).read_line(&mut line)?;
            assert_eq!(serde_json::from_str::<Value>(&line)?["op"], "--status");
            if attempt == 0 {
                held = Some(s);
            } else {
                writeln!(
                    s,
                    "{}",
                    json!({"event":"service_state","version":VERSION,
                    "address":"127.0.0.1:38126","model":"online"})
                )?;
            }
        }
        drop(held);
        Ok(())
    });
    let result = menu(&home, b"1\n0\n")?;
    let body = result[0]["body"].as_str().context("probe")?;
    assert!(!body.contains("已暂停"), "{body}");
    assert!(body.contains("未响应"), "{body}");
    assert_eq!(result[0]["choices"], json!(["重新检查"]));
    assert_eq!(result[1]["choices"][0], "暂停主服务");
    assert_eq!(fs::read_to_string(home.join("host.json"))?, config);
    owner.join().unwrap()
}
