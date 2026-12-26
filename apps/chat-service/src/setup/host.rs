use super::*;
use network::Network;
use sha2::{Digest, Sha256};
use std::io::BufReader;
use std::net::SocketAddr;
use uuid::Uuid;

pub struct Home {
    pub base: PathBuf,
    pub cache: PathBuf,
    pub bundle: PathBuf,
}
pub(super) fn user_base() -> Result<PathBuf> {
    if let Some(base) = env::var_os("PA_SERVER_HOME") {
        return Ok(base.into());
    }
    #[cfg(windows)]
    let path = PathBuf::from(env::var_os("LOCALAPPDATA").context("找不到本机用户目录。")?)
        .join("PersonalAgent/host");
    #[cfg(not(windows))]
    let path = PathBuf::from(env::var_os("HOME").context("找不到用户主目录。")?)
        .join(".local/share/personal-agent");
    Ok(path.join(VERSION))
}
pub fn private(dir: &Path) -> Result<()> {
    ensure!(
        dir.is_absolute() && !dir.is_symlink(),
        "安装位置必须是本机的独立目录。"
    );
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = dir.metadata()?;
        ensure!(
            m.mode() & 0o077 == 0,
            "目录对其他用户开放。请先收紧该目录的访问权限。"
        );
    }
    Ok(())
}
pub(super) fn atomic(path: &Path, value: &[u8]) -> Result<()> {
    ensure!(!path.is_symlink(), "设置文件位置已经被占用。");
    let mut file = tempfile::NamedTempFile::new_in(path.parent().context("无效目录")?)?;
    file.write_all(value)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}
#[derive(Clone)]
pub struct Config {
    pub network: Network,
    pub codex: PathBuf,
    pub python: PathBuf,
    pub access: Access,
    pub automatic: bool,
}
impl Home {
    pub fn open() -> Result<Self> {
        let base = user_base()?;
        ensure!(
            base.is_absolute() && !base.is_symlink(),
            "请指定独立、绝对的服务目录。"
        );
        let leaf = base
            .file_name()
            .context("不能使用根目录。")?
            .to_str()
            .context("路径无效。")?;
        let cache = base.with_file_name(format!(".{leaf}-support-{VERSION}"));
        #[cfg(windows)]
        let base = active::selected(&base)?;
        let bundle = env::current_exe()?
            .parent()
            .context("缺少安装目录。")?
            .to_owned();
        Ok(Self {
            base,
            cache,
            bundle,
        })
    }
    pub fn lock(&self) -> Result<fs::File> {
        private(&self.cache)?;
        let marker = self.cache.join(".owner");
        if self.cache.read_dir()?.next().is_none() {
            fs::File::create_new(&marker)?.write_all(VERSION.as_bytes())?;
        }
        ensure!(
            !marker.is_symlink() && fs::read_to_string(&marker).is_ok_and(|v| v == VERSION),
            "安装目录被其他文件占用。"
        );
        let lock = fs::File::open(marker)?;
        lock.try_lock().context("另一个安装或管理窗口还没关闭。")?;
        Ok(lock)
    }
    fn owner(&self) -> PathBuf {
        self.base.join("bin/instance")
    }
    pub fn installed(&self) -> Result<bool> {
        if !self.base.exists() {
            return Ok(false);
        }
        ensure!(
            !self.base.is_symlink() && self.base.is_dir(),
            "安装目录被占用。"
        );
        if self.base.read_dir()?.next().is_none() {
            return Ok(false);
        }
        let mark = self.owner();
        let previous = "这里已有其他数据。预览版只使用本版目录，原文件已保留。";
        if !mark.exists()
            && !cfg!(windows)
            && self.base.join("data").is_dir()
            && self.base.read_dir()?.count() == 1
        {
            return Ok(false);
        }
        ensure!(
            !self.base.join("bin").is_symlink() && !mark.is_symlink(),
            previous
        );
        let id = fs::read_to_string(mark).context(previous)?;
        ensure!(
            id.split_once(':').is_some_and(|(v, s)| v == VERSION
                && s.len() == 32
                && s.bytes().all(|b| b.is_ascii_hexdigit())),
            previous
        );
        for sub in ["data", "codex"] {
            ensure!(!self.base.join(sub).is_symlink(), previous);
        }
        if !cfg!(windows) {
            ensure!(
                fs::read_to_string(self.base.join("bin/preview-version"))?.trim() == VERSION,
                previous
            );
        }
        Ok(true)
    }
    pub fn install(&self, python: &Path) -> Result<()> {
        if !self.installed()? {
            if cfg!(windows) {
                private(&self.base)?;
                private(&self.base.join("bin"))?;
                fs::File::create_new(self.owner())?
                    .write_all(format!("{VERSION}:{}", Uuid::new_v4().simple()).as_bytes())?;
                private(&self.data())?;
            } else {
                let script = self.bundle.join("pa_maintenance.py");
                ensure!(
                    fs::read_to_string(self.bundle.join("preview-version"))?.trim() == VERSION,
                    "安装文件版本不一致，请重新下载。"
                );
                let out = hidden(python)
                    .args(["-IB"])
                    .arg(&script)
                    .arg("install")
                    .arg(&self.base)
                    .arg(env::current_exe()?)
                    .arg("package")
                    .output()
                    .context("无法运行服务安装程序。")?;
                ensure!(
                    out.status.success(),
                    "主服务安装未完成。请检查用户目录权限和剩余空间。已有数据未更改。"
                );
            }
        }
        ensure!(self.installed()?, "这份安装未完成，请重新打开安装包。");
        self.model_dir()?;
        Ok(())
    }
    pub fn model_dir(&self) -> Result<PathBuf> {
        let path = self.base.join("codex");
        private(&path)?;
        let owner = fs::read(self.owner())?;
        let marker = path.join(".pa-service");
        if path.read_dir()?.next().is_none() {
            fs::File::create_new(&marker)?.write_all(&owner)?;
        }
        ensure!(
            !marker.is_symlink() && fs::read(marker).is_ok_and(|v| v == owner),
            "模型目录属于另一份安装，请检查主服务目录。"
        );
        Ok(path)
    }
    pub fn data(&self) -> PathBuf {
        self.base.join("data")
    }
    fn settings(&self) -> PathBuf {
        self.base.join("host.json")
    }
    pub fn read(&self) -> Result<Option<Config>> {
        if !self.installed()? {
            return Ok(None);
        }
        let path = self.settings();
        ensure!(!path.is_symlink(), "主服务设置文件位置已被占用。");
        if !path.exists() {
            return Ok(None);
        }
        let v: Value = serde_json::from_slice(&fs::read(&path)?)?;
        ensure!(
            v["owner"] == fs::read_to_string(self.owner())?,
            "设置不属于本版主服务。"
        );
        let path = |s: &str| -> Result<PathBuf> {
            let p = PathBuf::from(v[s].as_str().context("缺少运行组件路径。")?);
            ensure!(p.is_absolute(), "组件路径需要是绝对路径。");
            Ok(p)
        };
        Ok(Some(Config {
            network: Network::parse(v["network"].as_str().context("请检查代理设置。")?)?,
            codex: runtime::registered_cli(path("codex")?),
            python: path("python")?,
            access: Access::parse(&v["access"])?,
            automatic: v["automatic"] == true,
        }))
    }
    pub fn save(&self, c: &Config) -> Result<()> {
        ensure!(self.installed()?, "请先安装主服务。");
        let v = json!({"owner":fs::read_to_string(self.owner())?,"network":c.network.encode(),"codex":c.codex,"python":c.python,"access":c.access.encode(),"automatic":c.automatic});
        atomic(&self.settings(), &serde_json::to_vec_pretty(&v)?)
    }
    pub fn binary(&self) -> PathBuf {
        if cfg!(windows) {
            self.bundle.join("agent-chat-service.exe")
        } else {
            self.base.join("bin/agent-chat-service")
        }
    }
    pub fn apply(&self, conf: &Config, cmd: &mut Command) -> Result<()> {
        runtime::clean(cmd);
        let mut dirs = vec![
            conf.codex.parent().context("CLI 目录无效。")?.to_owned(),
            conf.python
                .parent()
                .context("Python 目录无效。")?
                .to_owned(),
        ];
        dirs.extend(
            env::split_paths(&env::var_os("PATH").unwrap_or_default()).filter(|v| v.is_absolute()),
        );
        cmd.env("PATH", env::join_paths(dirs)?)
            .env("CODEX_HOME", self.model_dir()?)
            .env("PA_MODEL_CLI", &conf.codex)
            .env("PA_SERVER_HOME", &self.base);
        conf.network.apply(cmd);
        Ok(())
    }
    pub fn server(&self, c: &Config) -> Result<Command> {
        let bin = self.binary();
        let dir = bin.parent().context("服务目录无效。")?;
        ensure!(
            c.codex.is_file() && c.python.is_file(),
            "所需组件已移动。请在主服务管理中选择「检查与修复」。"
        );
        let mut cmd = hidden(&bin);
        self.apply(c, &mut cmd)?;
        cmd.current_dir(dir)
            .arg("--listen")
            .arg(self.data())
            .arg("--configured");
        for (key, name) in [
            ("PA_DISCOVERY_WORKER", "discovery_job.py"),
            ("PA_BENCH_WORKER", "bench_job.py"),
            ("PA_MEDIA_WORKER", "media_job.py"),
            ("PA_WINDOW_WORKER", "window_job.py"),
        ] {
            let script = dir.join(name);
            if script.is_file() {
                cmd.env(key, script);
            }
        }
        let media = self.base.join("media/bin/python");
        cmd.env("PA_DISCOVERY_PYTHON", &c.python).env(
            "PA_MEDIA_PYTHON",
            if media.is_file() { &media } else { &c.python },
        );
        Ok(cmd)
    }
    #[cfg(windows)]
    fn store_idle(&self) -> bool {
        fs::File::open(self.data().join(format!("chat-{VERSION}.lock")))
            .is_ok_and(|guard| guard.try_lock().is_ok())
    }
    fn endpoint_closed(error: &anyhow::Error) -> bool {
        match error.downcast_ref::<io::Error>().map(io::Error::kind) {
            Some(io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused) => true,
            // Windows may time out connecting to the old port after a clean stop.
            #[cfg(windows)]
            Some(io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) => {
                error.is::<crate::transport::ConnectingOwner>()
            }
            _ => false,
        }
    }
    // A missing endpoint or a closed listener is distinct from an owner that
    // accepted the probe but hasn't replied. Never start a second owner on timeout.
    pub fn probe(&self) -> Result<Option<Value>> {
        let dir = self.data();
        if !dir.try_exists()? || !crate::store::current_directory(&dir)? {
            return Ok(None);
        }
        match crate::transport::inspect(&dir) {
            Ok(state) => Ok(Some(state)),
            Err(e) if Self::endpoint_closed(&e) => {
                #[cfg(windows)]
                ensure!(
                    self.store_idle(),
                    "主服务尚未释放数据目录，请稍后重新检查。"
                );
                Ok(None)
            }
            Err(e) => match e.downcast_ref::<io::Error>().map(io::Error::kind) {
                Some(io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) => {
                    Err(e.context("主服务暂未响应，无法确认运行状态。请稍后重新检查。"))
                }
                _ => Err(e.context("无法确认主服务状态。请检查本版服务目录和连接后重试。")),
            },
        }
    }
    pub fn running(&self) -> Option<Value> {
        self.probe().ok().flatten()
    }
    pub fn start(&self, c: &Config) -> Result<Value> {
        if let Some(state) = self.probe()? {
            return Ok(state);
        }
        // Fail early with the specific address if any port is occupied.
        drop(c.access.bind()?);
        let mut cmd = self.server(c)?;
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        let mut child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("主服务启动失败，请检查安装。")?;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(45) {
            thread::sleep(Duration::from_millis(120));
            if let Some(state) = self.running() {
                return Ok(state);
            }
            if child.try_wait()?.is_some() {
                break;
            }
        }
        bail!("暂时无法连接本机主服务。请在管理菜单检查状态、登录与地址。")
    }
    pub fn stop(&self) -> Result<()> {
        if self.probe()?.is_none() {
            return Ok(());
        }
        let mut conn = crate::transport::dial(&self.data())?;
        conn.set_read_timeout(Some(Duration::from_secs(10)))?;
        writeln!(conn, "{}", json!({"op":"--stop-owner"}))?;
        let mut line = String::new();
        // The Windows owner may exit before its writer delivers the final
        // line. A lost receipt alone is never evidence of a successful stop.
        match BufReader::new(conn).read_line(&mut line) {
            #[cfg(windows)]
            Ok(0) => (),
            #[cfg(windows)]
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::ConnectionReset
                        | io::ErrorKind::ConnectionAborted
                        | io::ErrorKind::BrokenPipe
                ) =>
            {
                // Fall through to both the store and endpoint checks below.
            }
            Err(e) => return Err(e.into()),
            Ok(_) => {
                let ack: Value = serde_json::from_str(&line)?;
                ensure!(
                    ack["event"] == "stopping",
                    "工作还在运行。请稍后再试，或先在对话中停止。"
                );
            }
        }
        let until = Instant::now() + Duration::from_secs(5);
        while Instant::now() < until {
            #[cfg(windows)]
            if !self.store_idle() {
                thread::sleep(Duration::from_millis(100));
                continue;
            }
            if crate::transport::dial(&self.data()).is_err_and(|e| Self::endpoint_closed(&e)) {
                thread::sleep(Duration::from_millis(200));
                return Ok(());
            }
            thread::sleep(Duration::from_millis(100));
        }
        bail!("主服务仍在退出，请稍后再试。")
    }
    pub fn matches(&self, pin: &str) -> bool {
        let Ok(cert) = fs::read(self.data().join("server.der")) else {
            return false;
        };
        let digest = Sha256::digest(cert)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        pin == digest
    }
}
pub fn address(state: &Value) -> Result<SocketAddr> {
    state["address"]
        .as_str()
        .context("现有本机服务未开启设备连接。")?
        .parse()
        .context("请检查服务地址。")
}
pub fn brief(state: &Value) -> String {
    let text = match state["model"].as_str() {
        Some("online") => "模型已连接",
        Some("isolation") => "当前 Codex 无法隔离工具，请先修复组件",
        Some("closed") => "未连接模型，请检查运行组件",
        _ => "需要登录 ChatGPT",
    };
    let mut info = format!(
        "{} · {text}",
        state["address"].as_str().unwrap_or("仅开发模式")
    );
    if let Some(list) = state["addresses"].as_array().filter(|l| l.len() > 1) {
        info += &format!(
            "\n配对地址  {}",
            list.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("、")
        );
    }
    if let Some(missing) = state["missing"].as_array().filter(|l| !l.is_empty()) {
        info += &format!(
            "\n这些本机地址已不在网卡上  {}。请重新选择。",
            missing
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("、")
        );
    }
    info
}
