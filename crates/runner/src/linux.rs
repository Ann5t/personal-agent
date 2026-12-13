use anyhow::{Context, Result, ensure};
use std::{fs, path::Path, process::Command};

/// No shell, host environment, home directory or network namespace is inherited.
/// Expose just a Python interpreter, runtime libraries and a bounded scratch tmpfs.
pub(super) fn command() -> Result<Command> {
    let executable = fs::canonicalize("/usr/bin/python3").context("请先安装系统 Python 3。")?;
    ensure!(
        executable.parent() == Some(Path::new("/usr/bin")),
        "请使用发行版提供的系统 Python 3。"
    );
    for tool in ["/usr/bin/bwrap", "/usr/bin/setpriv", "/usr/bin/prlimit"] {
        ensure!(
            Path::new(tool).is_file(),
            "需要 bubblewrap 和 util-linux，安装后请重试。"
        );
    }
    let mut cmd = Command::new("/usr/bin/setpriv");
    cmd.env_clear().current_dir("/").args([
        "--no-new-privs",
        "--",
        "/usr/bin/prlimit",
        "--cpu=20:20",
        "--as=268435456:268435456",
        "--nofile=64:64",
        "--fsize=8388608:8388608",
        "--core=0:0",
        "--",
        "/usr/bin/bwrap",
        "--die-with-parent",
        "--new-session",
        "--unshare-user",
        "--unshare-pid",
        "--unshare-net",
        "--unshare-uts",
        "--unshare-ipc",
        "--disable-userns",
        "--uid",
        "65534",
        "--gid",
        "65534",
        "--cap-drop",
        "ALL",
        "--ro-bind",
        "/usr/lib",
        "/usr/lib",
        "--symlink",
        "usr/lib",
        "/lib",
    ]);
    if Path::new("/usr/lib64").is_dir() {
        cmd.args([
            "--ro-bind",
            "/usr/lib64",
            "/usr/lib64",
            "--symlink",
            "usr/lib64",
            "/lib64",
        ]);
    }
    cmd.arg("--ro-bind").arg(executable).args([
        "/usr/bin/python3",
        "--ro-bind",
        "/usr/bin/prlimit",
        "/usr/bin/prlimit",
        "--dir",
        "/dev",
        "--dev-bind",
        "/dev/null",
        "/dev/null",
        "--dev-bind",
        "/dev/urandom",
        "/dev/urandom",
        "--size",
        "12582912",
        "--tmpfs",
        "/tmp",
        "--remount-ro",
        "/",
        "--clearenv",
        "--setenv",
        "HOME",
        "/tmp",
        "--setenv",
        "PATH",
        "/usr/bin",
        "--chdir",
        "/tmp",
        "--",
        // RLIMIT_NPROC also counts the user's existing threads. Set the
        // unchanged hard cap after bwrap has created its helper processes
        // and before it execs the interpreter. A failure cannot run the task.
        "/usr/bin/prlimit",
        "--nproc=5:5",
        "--",
        "/usr/bin/python3",
        "-I",
        "-S",
        "-B",
        "-X",
        "utf8",
        "-u",
        "-",
    ]);
    Ok(cmd)
}
