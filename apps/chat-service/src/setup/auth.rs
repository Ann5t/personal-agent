//! Short-lived App Server used only for the interactive sign-in. Its stdio
//! pipes are private. Never forward arbitrary replies, URLs or errors to logs.
use super::*;
use std::{
    process::Child,
    sync::mpsc::{self, Receiver, RecvTimeoutError},
};

const READY: Duration = Duration::from_secs(15);
const START: Duration = Duration::from_secs(55);
const LOGIN: Duration = Duration::from_secs(15 * 60);

struct Session {
    child: Child,
    events: Receiver<Value>,
}
impl Drop for Session {
    fn drop(&mut self) {
        self.child.stdin.take();
        for _ in 0..10 {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Session {
    fn open(home: &Home, c: &Config) -> Result<Self> {
        let mut cmd = hidden(&c.codex);
        home.apply(c, &mut cmd)?;
        let child = cmd
            .current_dir(home.model_dir()?)
            .args(model_args(&c.codex))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let (tx, events) = mpsc::sync_channel(8);
        let mut session = Self { child, events };
        let stdout = session.child.stdout.take().context("登录窗口无法连接。")?;
        thread::Builder::new().spawn(move || {
            let mut stream = io::BufReader::new(stdout);
            loop {
                let mut buf = Vec::new();
                if stream
                    .by_ref()
                    .take(1 << 20)
                    .read_until(b'\n', &mut buf)
                    .is_err()
                    || buf.last() != Some(&b'\n')
                {
                    break;
                }
                let Ok(v) = serde_json::from_slice(&buf) else {
                    break;
                };
                if tx.send(v).is_err() {
                    break;
                }
            }
        })?;
        session.call(1,"initialize", json!({"capabilities":{"experimentalApi":true},"clientInfo":{"name":"personal_agent_chat","version":VERSION}}))?;
        session.reply(1, READY, None)?.context("初始化已取消。")?;
        session.send(json!({"method":"initialized"}))?;
        Ok(session)
    }
    fn send(&mut self, msg: Value) -> Result<()> {
        let stream = self.child.stdin.as_mut().context("登录已结束。")?;
        writeln!(stream, "{msg}")?;
        Ok(stream.flush()?)
    }
    fn call(&mut self, id: u32, method: &str, params: Value) -> Result<()> {
        self.send(json!({"id":id,"method":method,"params":params}))
    }
    fn next(&self, until: Instant, ui: Option<&Ui>) -> Result<Option<Value>> {
        while Instant::now() < until {
            if ui.is_some_and(Ui::cancelled) {
                return Ok(None);
            }
            match self.events.recv_timeout(Duration::from_millis(100)) {
                Ok(v) => return Ok(Some(v)),
                Err(RecvTimeoutError::Timeout) => continue,
                Err(_) => bail!("登录已结束。"),
            }
        }
        bail!("等待登录超时。")
    }
    fn reply(&self, id: u32, timeout: Duration, ui: Option<&Ui>) -> Result<Option<Value>> {
        let until = Instant::now() + timeout;
        while let Some(mut v) = self.next(until, ui)? {
            if v["id"] == id && v.get("method").is_none() {
                ensure!(
                    v.get("result").is_some() && v.get("error").is_none(),
                    "无法完成登录。"
                );
                return Ok(Some(v["result"].take()));
            }
        }
        Ok(None)
    }
    fn active(&mut self) -> Result<bool> {
        self.call(2, "account/read", json!({"refreshToken":false}))?;
        Ok(self
            .reply(2, READY, None)?
            .is_some_and(|v| v["account"]["type"] == "chatgpt"))
    }
}
pub fn signed_in(home: &Home, c: &Config) -> bool {
    Session::open(home, c)
        .and_then(|mut s| s.active())
        .unwrap_or(false)
}
fn login_url(url: &str) -> Result<&str> {
    ensure!(
        url.len() <= 8192
            && url.is_ascii()
            && !url
                .bytes()
                .any(|b| b.is_ascii_control() || b.is_ascii_whitespace() || b == b'\\'),
        "登录地址无效。"
    );
    let u = reqwest::Url::parse(url)?;
    ensure!(
        u.scheme() == "https"
            && matches!(u.host_str(), Some("auth.openai.com" | "chatgpt.com"))
            && u.username().is_empty()
            && u.password().is_none()
            && u.port().is_none(),
        "登录地址无效。"
    );
    Ok(url)
}
fn present(start: &Value, device: bool, graphical: bool) -> Result<Value> {
    let mut browser = None;
    let body = if device {
        let url = login_url(
            start["verificationUrl"]
                .as_str()
                .context("缺少验证地址。")?,
        )?;
        let code = start["userCode"].as_str().context("没有收到验证码。")?;
        ensure!(
            (4..=32).contains(&code.len())
                && code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
            "验证码无效。"
        );
        format!(
            "请用手机或另一台电脑打开\n{url}\n\n输入一次性验证码  {code}\n只在上面的网站输入，不要把验证码发给别人。"
        )
    } else {
        let url = login_url(start["authUrl"].as_str().context("没有收到登录地址。")?)?;
        if graphical {
            browser = Some(url);
            "请在本机浏览器中完成登录，然后回到这里。若浏览器没有打开，可取消后改用手机登录。"
                .to_owned()
        } else {
            format!(
                "在运行主服务的电脑上打开下面的地址完成登录。请勿转发。\n{url}\n\n如果你正在远程连接服务器，请取消后改用手机登录。"
            )
        }
    };
    Ok(json!({"kind":"login","title":"登录 ChatGPT","body":body,"open":browser,"cancel":true}))
}
fn completed(msg: &Value, id: &str) -> Option<bool> {
    (msg["method"] == "account/login/completed" && msg["params"]["loginId"] == id)
        .then(|| msg["params"]["success"] == true)
}
pub fn sign_in(home: &Home, ui: &mut Ui, c: &Config, device: bool) -> Result<Option<bool>> {
    ui.note("正在打开登录窗口…")?;
    let mut session = Session::open(home, c)?;
    let kind = if device {
        "chatgptDeviceCode"
    } else {
        "chatgpt"
    };
    session.call(3, "account/login/start", json!({"type":kind}))?;
    if ui.graphical {
        ui.event(
            json!({"kind":"login","title":"登录 ChatGPT","body":"正在连接登录服务…","cancel":true}),
        )?;
    } else {
        println!("正在连接登录服务。按回车可取消。\n");
    }
    let Some(start) = session.reply(3, START, Some(ui))? else {
        return Ok(None);
    };
    ensure!(start["type"] == kind, "登录方式不匹配。");
    let id = start["loginId"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 128)
        .context("登录请求无效。")?;
    let msg = present(&start, device, ui.graphical)?;
    if ui.graphical {
        ui.event(msg)?;
    } else {
        println!(
            "{}\n\n等待登录，按回车可取消。",
            msg["body"].as_str().unwrap_or_default()
        );
    }
    let until = Instant::now() + LOGIN;
    loop {
        let received = session.next(until, Some(ui));
        match received {
            Ok(Some(event)) => {
                if let Some(success) = completed(&event, id) {
                    return Ok(Some(success && session.active()?));
                }
            }
            other => {
                let _ = session.call(4, "account/login/cancel", json!({"loginId":id}));
                return other.map(|_| None);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_requested_login_can_complete() {
        let event =
            json!({"method":"account/login/completed","params":{"loginId":"other","success":true}});
        assert_eq!(completed(&event, "this"), None);
        assert_eq!(completed(&event, "other"), Some(true));
        assert_eq!(
            completed(
                &json!({"method":"account/updated","params":{"loginId":"this","success":true}}),
                "this"
            ),
            None
        );
        assert_eq!(
            completed(
                &json!({"method":"account/login/completed","params":{"loginId":"this","success":false}}),
                "this"
            ),
            Some(false)
        );
    }
    #[test]
    fn login_instructions_are_bounded_and_trusted() {
        for url in [
            "http://auth.openai.com/login",
            "https://auth.openai.com:8080/",
            "https://fake.chatgpt.com/",
            "https://chatgpt.com@invalid.local/",
            "https://chatgpt.com/\n",
            "file://auth.openai.com/x",
            "https://auth.openai.com.evil.example/",
        ] {
            assert!(login_url(url).is_err());
        }
        let mut v = json!({"verificationUrl":"https://auth.openai.com/codex/device","userCode":"DEMO-1234","authUrl":"https://chatgpt.com/oauth?state=abc","sensitive":"opaque"});
        let device = present(&v, true, true).unwrap();
        assert!(device["open"].is_null());
        assert!(!device.to_string().contains("opaque"));
        assert!(!device.to_string().contains("state="));
        let web = present(&v, false, true).unwrap();
        assert_eq!(web["open"], v["authUrl"]);
        assert!(!web["body"].as_str().unwrap().contains("state="));
        v["userCode"] = json!("aaaa\u{001b}[31m");
        assert!(present(&v, true, false).is_err());
    }
}
