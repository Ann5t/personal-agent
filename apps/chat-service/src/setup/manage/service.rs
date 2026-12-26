//! Take a snapshot before handing a running server to the user manager.
//! A login preference, an enabled unit and a running process are independent.
use super::*;
use std::io::Write;

struct Unit {
    name: String,
    path: PathBuf,
}

impl Unit {
    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = hidden("systemctl");
        cmd.arg("--user").args(args);
        if args != ["daemon-reload"] {
            cmd.arg(&self.name);
        }
        cmd
    }

    fn run(&self, args: &[&str]) -> Result<()> {
        ensure!(
            self.command(args).status()?.success(),
            "设置后台服务失败，请检查 systemd 用户服务。"
        );
        Ok(())
    }

    fn start(&self, action: &str, managed: Option<&Home>) -> Result<()> {
        self.run(&[action])?;
        // Standalone installs have no setup-owned listener to verify.
        let Some(home) = managed else { return Ok(()) };

        // Type=simple acknowledges the job before the server can answer.
        // Bound the whole wait, including a stalled status request.
        let data = home.data();
        let until = Instant::now() + Duration::from_secs(8);
        let (ready, result) = std::sync::mpsc::sync_channel(1);
        thread::Builder::new().spawn(move || {
            while Instant::now() < until {
                if crate::transport::inspect(&data)
                    .and_then(|state| host::address(&state))
                    .is_ok()
                {
                    let _ = ready.send(());
                    return;
                }
                thread::sleep(Duration::from_millis(120));
            }
        })?;
        ensure!(
            result
                .recv_timeout(until.saturating_duration_since(Instant::now()))
                .is_ok(),
            "等待本次安装的主服务就绪超时。请用 pa status 检查状态。"
        );
        Ok(())
    }

    fn check_loaded(&self, exists: bool) -> Result<()> {
        let out = self
            .command(&["show", "-p", "FragmentPath", "--value"])
            .output()?;
        let path = std::str::from_utf8(&out.stdout)?.trim_end_matches('\n');
        ensure!(
            out.status.success()
                && if exists {
                    Path::new(path) == self.path
                } else {
                    path.is_empty()
                },
            "无法确认同名服务属于这次安装，已停止操作。"
        );
        Ok(())
    }

    fn state(&self, query: &str) -> Result<bool> {
        let out = self.command(&[query]).output()?;
        match (
            query,
            std::str::from_utf8(&out.stdout)?.trim(),
            out.status.success(),
        ) {
            ("is-enabled", "enabled", true) | ("is-active", "active", true) => Ok(true),
            ("is-enabled", "disabled", false) | ("is-active", "inactive" | "failed", false) => {
                Ok(false)
            }
            _ => bail!("无法确认后台服务的原状态，请先检查 systemd 用户服务。"),
        }
    }

    fn write(&self, bytes: &[u8], mode: Option<fs::Permissions>, replace: bool) -> Result<()> {
        let mut tmp = tempfile::NamedTempFile::new_in(self.path.parent().unwrap())?;
        tmp.write_all(bytes)?;
        if let Some(mode) = mode {
            tmp.as_file().set_permissions(mode)?;
        }
        if replace {
            tmp.persist(&self.path)?;
        } else {
            tmp.persist_noclobber(&self.path)?;
        }
        Ok(())
    }
}

pub(crate) fn change_service(home: &Home, enable: bool) -> Result<()> {
    let id = env::args().nth(3).context("缺少服务名称。")?;
    ensure!(
        id.starts_with(|c: char| c.is_ascii_alphanumeric())
            && id
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_'),
        "服务名称无效。"
    );
    let dir = PathBuf::from(env::var_os("HOME").context("找不到用户主目录。")?)
        .join(".config/systemd/user");
    let name = format!("{id}.service");
    let unit = Unit {
        path: dir.join(&name),
        name,
    };
    // Serialize competing installs of the same name, including two first enables.
    let lock = fs::File::open(&dir)?;
    lock.try_lock().context("另一个窗口正在设置后台服务。")?;
    ensure!(home.installed()?, "请先安装主服务。");
    let expected = format!("ExecStart=\"{}/bin/pa\" start", home.base.display());
    let owned = |text: &str| {
        text.lines()
            .any(|line| line == "# Personal Agent managed unit")
            && text
                .lines()
                .filter(|line| line.starts_with("ExecStart="))
                .eq([expected.as_str()])
    };
    let original = if unit.path.try_exists()? {
        ensure!(
            !unit.path.is_symlink() && unit.path.is_file(),
            "服务名称已被占用。"
        );
        let text = fs::read_to_string(&unit.path)?;
        ensure!(owned(&text), "同名服务属于其他安装，未替换。");
        Some((text, unit.path.metadata()?.permissions()))
    } else {
        ensure!(
            enable && !unit.path.is_symlink(),
            "没有找到属于这次安装的后台服务。"
        );
        None
    };
    let mut template = String::new();
    if enable {
        io::stdin().read_to_string(&mut template)?;
        ensure!(owned(&template), "后台服务配置与安装目录不符。");
    }
    unit.check_loaded(original.is_some())?;
    let enabled = original.is_some() && unit.state("is-enabled")?;
    let active = unit.state("is-active")?;
    ensure!(!active || original.is_some(), "同名服务正在运行，未接管。");
    let previous = home.read()?;
    let managed = previous.as_ref().map(|_| home);
    let live = managed.is_some() && home.running().is_some();
    ensure!(
        !active || previous.is_none() || live,
        "后台服务正在运行，但主服务还没有响应。请稍后再试。"
    );
    if live {
        home.stop()?; // A busy host can veto the change before we touch the unit.
    }

    let mut replaced = false;
    let mut changed_enabled = false;
    let mut restarting = false;
    let result = (|| -> Result<()> {
        if let Some(mut next) = previous.clone() {
            next.automatic = enable;
            home.save(&next)?;
        }
        if enable {
            unit.write(template.as_bytes(), None, original.is_some())?;
            replaced = true;
            unit.run(&["daemon-reload"])?;
            unit.check_loaded(true)?;
            if !enabled {
                changed_enabled = true;
                unit.run(&["enable"])?;
            }
            restarting = true;
            unit.start("restart", managed)?;
        } else {
            changed_enabled = enabled;
            unit.run(&["disable", "--now"])?;
            fs::remove_file(&unit.path)?;
            replaced = true;
            unit.run(&["daemon-reload"])?;
        }
        Ok(())
    })();
    let Err(error) = result else { return Ok(()) };

    // Undo changes in dependency order. A failed restart may have left a
    // pending restart job. Never start a second copy beside the managed one.
    let mut failed = Vec::new();
    if restarting && unit.run(&["stop"]).is_err() {
        failed.push("停止新服务");
    }
    if changed_enabled && enable && unit.run(&["disable"]).is_err() {
        failed.push("取消自启");
    }
    if replaced {
        let restore = match original {
            Some((text, mode)) => unit.write(text.as_bytes(), Some(mode), enable),
            None => fs::remove_file(&unit.path).map_err(Into::into),
        };
        if restore.is_err() || unit.run(&["daemon-reload"]).is_err() {
            failed.push("服务文件");
        }
    }
    if let Some(c) = &previous
        && home.save(c).is_err()
    {
        failed.push("主服务设置");
    }
    if changed_enabled && !enable && unit.run(&["enable"]).is_err() {
        failed.push("恢复自启");
    }
    if active {
        if unit.check_loaded(true).is_err() || unit.start("start", managed).is_err() {
            failed.push("恢复后台服务");
        }
    } else if live
        && let Some(c) = previous.as_ref()
        && home
            .start(c)
            .and_then(|state| host::address(&state))
            .is_err()
    {
        failed.push("恢复原进程");
    }
    ensure!(
        failed.is_empty(),
        "{error} 以下步骤未完成，请检查：{}",
        failed.join("、")
    );
    Err(error)
}
