use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc::{Receiver, sync_channel},
    thread,
    time::{Duration, Instant},
};

const MODEL: &str = "gpt-6.3-astra";
const LIMIT: u64 = 4 * 1024 * 1024;
struct Bridge {
    child: Child,
    rx: Receiver<Vec<u8>>,
    seq: u64,
    until: Instant,
}
impl Drop for Bridge {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        for _ in 0..40 {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Bridge {
    fn open(dir: &Path, fresh: bool) -> Result<Self> {
        let mut cmd = Command::new("codex");
        cmd.args(["app-server", "--stdio"])
            .current_dir(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for name in ["OPENAI_API_KEY", "CODEX_API_KEY", "CODEX_ACCESS_TOKEN"] {
            cmd.env_remove(name);
        }
        if fresh {
            cmd.env("CODEX_HOME", dir);
        }
        let mut child = cmd.spawn().context("start Codex CLI")?;
        let mut reader = BufReader::new(child.stdout.take().context("stdout")?);
        let (tx, rx) = sync_channel(16);
        thread::spawn(move || {
            loop {
                let mut line = Vec::new();
                if reader
                    .by_ref()
                    .take(LIMIT)
                    .read_until(b'\n', &mut line)
                    .is_err()
                    || !line.ends_with(b"\n")
                    || tx.send(line).is_err()
                {
                    break;
                }
            }
        });
        let mut b = Self {
            child,
            rx,
            seq: 0,
            until: Instant::now() + Duration::from_secs(90),
        };
        b.call(
            "initialize",
            json!({"clientInfo":{"name":"pa_service_check","version":"0.1"}}),
        )?;
        b.send(json!({"method":"initialized"}))?;
        let a = b.call("account/read", json!({"refreshToken":false}))?;
        if fresh {
            ensure!(a.get("account") == Some(&Value::Null), "unexpected account");
        } else {
            ensure!(a["account"]["type"] == "chatgpt", "ChatGPT sign-in needed");
        }
        Ok(b)
    }
    fn send(&mut self, v: Value) -> Result<()> {
        let input = self.child.stdin.as_mut().context("stdin")?;
        writeln!(input, "{v}")?;
        input.flush()?;
        Ok(())
    }
    fn receive(&mut self) -> Result<Value> {
        let wait = self
            .until
            .checked_duration_since(Instant::now())
            .context("deadline")?;
        let line = self
            .rx
            .recv_timeout(wait)
            .context("app-server closed stdout, exceeded frame limit or timed out")?;
        let m: Value = serde_json::from_slice(&line)?;
        if m.get("method").is_some() && m.get("id").is_some() {
            self.send(json!({"id":m["id"],"error":{"code":-32601,"message":"unsupported"}}))?;
            bail!("unexpected request from server");
        }
        Ok(m)
    }
    fn request(&mut self, method: &str, params: Value) -> Result<u64> {
        self.seq += 1;
        self.send(json!({"method":method,"params":params,"id":self.seq}))?;
        Ok(self.seq)
    }
    fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.request(method, params)?;
        loop {
            let mut msg = self
                .receive()
                .with_context(|| format!("{method}: response unavailable"))?;
            if msg["id"] == id {
                ensure!(msg.get("error").is_none(), "{method} failed");
                return Ok(msg["result"].take());
            }
        }
    }
    fn thread(&mut self, dir: &Path, resume: Option<&str>, temporary: bool) -> Result<String> {
        let mut opts = json!({"cwd":dir,"model":MODEL,"approvalPolicy":"never","sandbox":"read-only","config":{"web_search":"disabled"}});
        let method = if let Some(id) = resume {
            opts["threadId"] = json!(id);
            "thread/resume"
        } else {
            opts["ephemeral"] = json!(temporary);
            "thread/start"
        };
        let result = self.call(method, opts)?;
        ensure!(result["model"] == MODEL, "unexpected model");
        let id = result["thread"]["id"].as_str().context("no thread")?;
        ensure!(resume.is_none_or(|r| r == id), "thread mismatch");
        Ok(id.into())
    }
    fn turn(&mut self, id: &str, text: &str, expected: Option<&str>) -> Result<()> {
        let r = self.call(
            "turn/start",
            json!({"threadId":id,"effort":"low","input":[{"type":"text","text":text}]}),
        )?;
        let turn = r["turn"]["id"].as_str().context("no turn")?;
        let stop = if expected.is_none() {
            Some(self.request("turn/interrupt", json!({"threadId":id,"turnId":turn}))?)
        } else {
            None
        };
        let mut state = TurnState::default();
        while !state.finished(stop) {
            state.observe(&self.receive()?, id, turn, stop)?;
        }
        if let Some(want) = expected {
            ensure!(state.answer.trim() == want, "wrong synthetic reply");
            println!("stream OK, usage event={}", state.usage);
        } else {
            println!("interrupt acknowledged and stopped");
        }
        Ok(())
    }
}
fn main() -> Result<()> {
    let dir = tempfile::Builder::new().prefix("pa-check-").tempdir()?;
    let path = dir.path();
    let mode = std::env::args().nth(1);
    match mode.as_deref() {
        None | Some("--device") => {
            let mut b = Bridge::open(path, true)?;
            let kind = if mode.is_none() {
                "chatgpt"
            } else {
                "chatgptDeviceCode"
            };
            let l = b.call("account/login/start", json!({"type":kind}))?;
            ensure!(
                l["type"] == kind && l["loginId"].is_string(),
                "missing login"
            );
            let cancel = b.call("account/login/cancel", json!({"loginId":l["loginId"]}))?;
            ensure!(cancel["status"] == "canceled", "cancel failed");
            let state = b.call("account/read", json!({"refreshToken":false}))?;
            ensure!(
                state.get("account") == Some(&Value::Null),
                "unexpected sign-in"
            );
            println!("clean profile, {kind} start/cancel OK");
        }
        Some("--live") => {
            let mut b = Bridge::open(path, false)?;
            let id = b.thread(path, None, true)?;
            b.turn(&id, "No tools. Write a paragraph about apples.", None)?;
            b.turn(&id, "No tools. Reply only PA_OK.", Some("PA_OK"))?;
        }
        Some("--resume") => {
            let marker = format!("PA_{}", std::process::id());
            let mut b = Bridge::open(path, false)?;
            let id = b.thread(path, None, false)?;
            b.turn(
                &id,
                &format!(
                    "No tools. Remember {marker} in this conversation only. Reply exactly OK."
                ),
                Some("OK"),
            )?;
            drop(b);
            let mut b = Bridge::open(path, false)?;
            b.thread(path, Some(&id), false)?;
            let result = b.turn(
                &id,
                "No tools. Reply only with the marker from my last message.",
                Some(&marker),
            );
            b.call("thread/archive", json!({"threadId":id}))?;
            result?;
            println!("restart/resume and archive OK");
        }
        _ => bail!("expected no args, --device, --live or --resume"),
    }
    Ok(())
}

#[derive(Default)]
struct TurnState {
    ack: bool,
    done: bool,
    usage: bool,
    answer: String,
}
impl TurnState {
    fn finished(&self, stop: Option<u64>) -> bool {
        self.done && (stop.is_none() || self.ack)
    }
    fn observe(&mut self, m: &Value, id: &str, turn: &str, stop: Option<u64>) -> Result<()> {
        if stop.is_some_and(|n| m["id"] == n) {
            ensure!(m.get("error").is_none(), "interrupt rejected");
            self.ack = true;
            return Ok(());
        }
        let p = &m["params"];
        if p["threadId"] != id {
            return Ok(());
        }
        match m["method"].as_str() {
            Some("item/agentMessage/delta") if p["turnId"] == turn => {
                self.answer.push_str(p["delta"].as_str().context("delta")?)
            }
            Some("thread/tokenUsage/updated") if p["turnId"] == turn => self.usage = true,
            Some("turn/completed") if p["turn"]["id"] == turn => {
                ensure!(
                    p["turn"]["status"]
                        == if stop.is_none() {
                            "completed"
                        } else {
                            "interrupted"
                        },
                    "unexpected turn status"
                );
                self.done = true;
            }
            _ => {}
        }

        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stop_needs_both_events_in_either_order() -> Result<()> {
        let ack = json!({"id":7,"result":{}});
        let done = json!({"method":"turn/completed","params":{"threadId":"a","turn":{"id":"b","status":"interrupted"}}});
        for events in [[&ack, &done], [&done, &ack]] {
            let mut state = TurnState::default();
            state.observe(events[0], "a", "b", Some(7))?;
            assert!(!state.finished(Some(7)));
            state.observe(events[1], "a", "b", Some(7))?;
            assert!(state.finished(Some(7)));
        }
        Ok(())
    }
    #[test]
    fn unrelated_events_do_not_contribute() -> Result<()> {
        let mut state = TurnState::default();
        for (t, r) in [("other", "b"), ("a", "old"), ("a", "b")] {
            state.observe(&json!({"method":"item/agentMessage/delta","params":{"threadId":t,"turnId":r,"delta":"x"}}),"a","b",None)?;
        }
        assert_eq!(state.answer, "x");
        assert!(!state.usage);
        assert!(!state.finished(None));
        Ok(())
    }
    #[test]
    fn failed_turn_cannot_pass_as_completed() {
        assert!(TurnState::default().observe(&json!({"method":"turn/completed","params":{"threadId":"a","turn":{"id":"b","status":"failed"}}}),"a","b",None).is_err());
    }
}
