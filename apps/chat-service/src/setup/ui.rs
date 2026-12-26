use super::*;
use std::{
    io::IsTerminal,
    sync::mpsc::{self, Receiver, TryRecvError},
};

pub struct Ui {
    pub graphical: bool,
    input: Receiver<Result<String>>,
}
impl Ui {
    pub fn new(graphical: bool) -> Result<Self> {
        ensure!(
            graphical || (io::stdin().is_terminal() && io::stdout().is_terminal()),
            "请在交互终端中打开管理菜单。"
        );
        // The model only sees its own RPC pipe. This receiver handles both
        // normal prompts and cancellation during interactive sign-in.
        let (tx, input) = mpsc::sync_channel(1);
        thread::spawn(move || {
            loop {
                let line = Self::line();
                let finished = line.is_err();
                if tx.send(line).is_err() || finished {
                    break;
                }
            }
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
        self.input.recv().context("已取消。")?
    }
    #[cfg(windows)]
    pub fn folder(&mut self, title: &str) -> Result<Option<PathBuf>> {
        let value = if self.graphical {
            self.event(json!({"kind":"folder","title":title}))?;
            self.read()?
        } else {
            self.input(title, "请输入已有文件夹的完整路径。")?
        };
        if value.is_empty() || value == "0" {
            return Ok(None);
        }
        let dir = PathBuf::from(value.trim_matches('"'));
        ensure!(dir.is_absolute() && dir.is_dir(), "请选择已有的文件夹。");
        Ok(Some(dir))
    }
    pub fn cancelled(&self) -> bool {
        !matches!(self.input.try_recv(), Err(TryRecvError::Empty))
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
