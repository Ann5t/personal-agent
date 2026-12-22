use super::*;
use std::{
    io::IsTerminal,
    sync::mpsc::{self, Receiver, TryRecvError},
};

pub struct Ui {
    pub graphical: bool,
    input: Option<Receiver<Result<String>>>,
}
impl Ui {
    pub fn new(graphical: bool) -> Result<Self> {
        ensure!(
            graphical || (io::stdin().is_terminal() && io::stdout().is_terminal()),
            "请在交互终端中打开管理菜单。"
        );
        // Only the desktop has a dedicated input pipe. A terminal must leave
        // stdin to the CLI during interactive login.
        let input = graphical.then(|| {
            let (tx, rx) = mpsc::sync_channel(1);
            thread::spawn(move || {
                loop {
                    let line = Self::line();
                    let finished = line.is_err();
                    if tx.send(line).is_err() || finished {
                        break;
                    }
                }
            });
            rx
        });
        Ok(Self { graphical, input })
    }
    pub fn event(&self, value: Value) -> Result<()> {
        let mut stdout = io::stdout().lock();
        writeln!(stdout, "{value}")?;
        Ok(stdout.flush()?)
    }
    pub fn note(&mut self, text: &str) -> Result<()> {
        if self.graphical {
            return self.event(json!({"kind":"progress","body":text,"cancel":text.starts_with("正在下载") || text.starts_with("网络中断")}));
        }
        if text.starts_with("正在下载") {
            print!("\r{text}    ");
            if text.contains("100%") {
                println!()
            }
        } else {
            println!("{text}")
        }
        Ok(io::stdout().flush()?)
    }
    fn read(&self) -> Result<String> {
        if let Some(input) = &self.input {
            return input.recv().context("已取消。")?;
        }
        Self::line()
    }
    pub fn browser_login(&self, cmd: &mut Command) -> Result<Option<bool>> {
        let input = self.input.as_ref().context("需要桌面登录窗口。")?;
        self.event(json!({"kind":"login","title":"登录 ChatGPT","body":"请在浏览器完成登录，然后回到这里。如果没有打开浏览器，请检查默认浏览器或取消后重试。","cancel":true}))?;
        let Ok(mut login) = cmd.spawn() else {
            return Ok(Some(false));
        };
        loop {
            match login.try_wait() {
                Ok(Some(exit)) => return Ok(Some(exit.success())),
                Ok(None) => (),
                Err(e) => {
                    let _ = login.kill();
                    let _ = login.wait();
                    return Err(e.into());
                }
            }
            match input.try_recv() {
                Err(TryRecvError::Empty) => thread::sleep(Duration::from_millis(100)),
                // A closed window must not leave the browser callback running.
                _ => {
                    let _ = login.kill();
                    let _ = login.wait();
                    return Ok(None);
                }
            }
        }
    }
    fn line() -> Result<String> {
        let mut text = String::new();
        if io::stdin().lock().take(4097).read_line(&mut text)? == 0 {
            bail!("已取消。")
        }
        ensure!(text.len() <= 4096, "输入太长，请重试。");
        Ok(text.trim().to_owned())
    }
    pub fn choose(&mut self, title: &str, body: &str, choices: &[&str]) -> Result<usize> {
        if self.graphical {
            self.event(json!({"kind":"choose","title":title,"body":body,"choices":choices}))?;
        } else {
            println!("\n  {title}\n");
            if !body.is_empty() {
                println!("{body}\n")
            }
            for (i, v) in choices.iter().enumerate() {
                println!("  {}  {v}", i + 1);
            }
            println!("  0  返回");
        }
        loop {
            if !self.graphical {
                print!("\n请选择 > ");
                io::stdout().flush()?;
            }
            let answer = self.read()?;
            if answer.is_empty() || answer == "0" {
                return Ok(0);
            }
            if let Ok(n) = answer.parse::<usize>()
                && n > 0
                && n <= choices.len()
            {
                return Ok(n);
            }
            ensure!(!self.graphical, "选项已经改变，请重新打开。");
            println!("请输入菜单中的数字。");
        }
    }
    pub fn input(&mut self, title: &str, hint: &str) -> Result<String> {
        if self.graphical {
            self.event(json!({"kind":"input","title":title,"body":hint}))?;
        } else {
            print!("\n{title}\n{hint}\n直接回车取消 > ");
            io::stdout().flush()?;
        }
        self.read()
    }
    pub fn network(&mut self, force: bool) -> Result<Option<network::Network>> {
        self.note("正在检查这台电脑的联网方式…")?;
        let found = network::detect();
        if found.is_empty() && !force {
            return Ok(Some(network::Network::direct()));
        }
        let options: Vec<_> = found
            .iter()
            .take(3)
            .map(|(a, name)| format!("使用 {name} · 端口 {}", a.port()))
            .collect();
        let mut labels = options.iter().map(String::as_str).collect::<Vec<_>>();
        labels.extend(["直接连接", "填写其他本机端口"]);
        let picked = self.choose(
            "选择联网方式",
            "下载组件、登录和后台运行都使用这项设置。不会修改系统代理。",
            &labels,
        )?;
        if picked == 0 {
            return Ok(None);
        }
        if picked <= options.len() {
            return Ok(Some(network::Network::selected(found[picked - 1].0)?));
        }
        if picked == options.len() + 1 {
            return Ok(Some(network::Network::direct()));
        }
        let port = self.input("本机代理端口", "填写 HTTP 或混合端口，例如 7890。")?;
        if port.is_empty() || port == "0" {
            return Ok(None);
        }
        let a = network::address(&format!("127.0.0.1:{port}"))
            .context("请填写 1 到 65535 之间的端口号。")?;
        Ok(Some(network::Network::selected(a)?))
    }
}
