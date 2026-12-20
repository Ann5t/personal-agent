//! Local Linux worker for the server. Only a fixed executable and approved
//! readonly input copies are mounted. There is no host shell fallback.
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, File},
    io::{Read, Seek, Write},
    os::unix::process::CommandExt,
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tempfile::tempfile;

#[derive(Debug)]
pub struct Output {
    pub stream: File,
    pub ok: bool,
}
fn filter() -> Result<File> {
    // Classic BPF on struct seccomp_data. Fail closed on alternate ABIs.
    #[cfg(target_arch = "x86_64")]
    const ARCH: u32 = 0xc000_003e;
    #[cfg(target_arch = "aarch64")]
    const ARCH: u32 = 0xc000_00b7;
    let mut file = tempfile()?;
    let mut ins = |code: u16, jt: u8, jf: u8, k: u32| -> Result<()> {
        file.write_all(&code.to_ne_bytes())?;
        file.write_all(&[jt, jf])?;
        file.write_all(&k.to_ne_bytes())?;
        Ok(())
    };
    ins(0x20, 0, 0, 4)?; // architecture
    ins(0x15, 1, 0, ARCH)?;
    ins(0x06, 0, 0, libc::SECCOMP_RET_KILL_PROCESS)?;
    ins(0x20, 0, 0, 0)?; // syscall number
    macro_rules! allow {
        ($($sys:ident),+) => { $(
            ins(0x15,0,1,libc::$sys as u32)?;
            ins(0x06,0,0,libc::SECCOMP_RET_ALLOW)?;
        )+ };
    }
    // CPython sets the close-on-exec flag on the script descriptor.
    ins(0x15, 0, 4, libc::SYS_ioctl as u32)?;
    ins(0x20, 0, 0, 24)?; // low word of args[1] on little-endian targets
    ins(0x15, 0, 1, libc::FIOCLEX as u32)?;
    ins(0x06, 0, 0, libc::SECCOMP_RET_ALLOW)?;
    ins(0x06, 0, 0, libc::SECCOMP_RET_ERRNO | libc::EPERM as u32)?;
    // No socket, process creation, ptrace, namespace, mount or kernel-control
    // calls. execve starts Python in a namespace containing no other utilities.
    allow!(
        SYS_wait4,
        SYS_execve,
        SYS_exit,
        SYS_exit_group,
        SYS_read,
        SYS_pread64,
        SYS_readv,
        SYS_write,
        SYS_writev,
        SYS_close,
        SYS_fstat,
        SYS_newfstatat,
        SYS_statx,
        SYS_faccessat,
        SYS_faccessat2,
        SYS_lseek,
        SYS_openat,
        SYS_readlinkat,
        SYS_getdents64,
        SYS_getcwd,
        SYS_mmap,
        SYS_munmap,
        SYS_mprotect,
        SYS_madvise,
        SYS_mremap,
        SYS_brk,
        SYS_futex,
        SYS_set_tid_address,
        SYS_set_robust_list,
        SYS_rseq,
        SYS_rt_sigaction,
        SYS_rt_sigreturn,
        SYS_rt_sigprocmask,
        SYS_sigaltstack,
        SYS_getrandom,
        SYS_getuid,
        SYS_geteuid,
        SYS_getgid,
        SYS_getegid,
        SYS_uname,
        SYS_getpid,
        SYS_gettid,
        SYS_clock_gettime,
        SYS_gettimeofday,
        SYS_clock_nanosleep,
        SYS_nanosleep,
        SYS_prlimit64,
        SYS_fcntl,
        SYS_dup,
        SYS_dup3,
        SYS_getrusage,
        SYS_sched_getaffinity,
        SYS_ftruncate,
        SYS_mkdirat,
        SYS_unlinkat,
        SYS_renameat,
        SYS_renameat2,
        SYS_fsync
    );
    #[cfg(target_arch = "x86_64")]
    allow!(
        SYS_arch_prctl,
        SYS_access,
        SYS_stat,
        SYS_lstat,
        SYS_readlink,
        SYS_mkdir,
        SYS_unlink,
        SYS_rename,
        SYS_dup2,
        SYS_getrlimit,
        SYS_time
    );
    ins(0x06, 0, 0, libc::SECCOMP_RET_ERRNO | libc::EPERM as u32)?;
    file.rewind()?;
    Ok(file)
}

pub(super) fn free_bytes() -> Result<u64> {
    let available = fs::read_to_string("/proc/meminfo")?
        .lines()
        .find_map(|l| {
            l.strip_prefix("MemAvailable:")
                .and_then(|s| s.split_whitespace().next()?.parse::<u64>().ok())
        })
        .context("missing memory metrics")?
        * 1024;
    let cgroup = fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
    let mut free = available;
    for l in cgroup.lines().filter_map(|l| l.strip_prefix("0::/")) {
        let base = Path::new("/sys/fs/cgroup");
        let here = base.join(l);
        for dir in here.ancestors().take_while(|a| a.starts_with(base)) {
            let bytes = |n: &str| {
                fs::read_to_string(dir.join(n))
                    .ok()?
                    .trim()
                    .parse::<u64>()
                    .ok()
            };
            if let (Some(cap), Some(used)) = (bytes("memory.max"), bytes("memory.current")) {
                free = free.min(cap.saturating_sub(used));
            }
        }
    }
    Ok(free)
}
pub(super) fn free_disk() -> Result<u64> {
    space(&std::env::temp_dir()).map(|(free, _)| free)
}
pub(super) fn space(dir: &Path) -> Result<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(dir.as_os_str().as_bytes())?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: the kernel fills the structure on success. No pointers escape.
    ensure!(
        unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) } == 0,
        "statvfs"
    );
    let info = unsafe { stat.assume_init() };
    Ok((
        info.f_bavail.saturating_mul(info.f_frsize),
        info.f_blocks.saturating_mul(info.f_frsize),
    ))
}

// Create the session *before* bwrap forks. This retains terminal isolation
// and keeps the launcher, namespace init and worker in one private group,
// including the brief interval before --die-with-parent takes effect.
fn launch(cmd: &mut Command) -> std::io::Result<Child> {
    // SAFETY: setsid is async-signal-safe. Do not allocate or lock after fork.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    cmd.spawn()
}

fn stop(child: &mut Child) -> std::io::Result<()> {
    let group = child.id() as libc::pid_t;
    // SAFETY: only called for an unreaped direct child of launch(). Its
    // session id cannot be reassigned until we release the child below.
    let result = unsafe { libc::killpg(group, libc::SIGKILL) };
    if result == -1 {
        let err = std::io::Error::last_os_error();
        let _ = child.kill();
        let _ = child.wait();
        if err.raw_os_error() != Some(libc::ESRCH) {
            return Err(err);
        }
        return Ok(());
    }
    child.wait().map(|_| ())
}

pub fn run(code: &str, inputs: &Path, cancel: &AtomicBool) -> Result<Output> {
    ensure!(!cancel.load(Ordering::Acquire), "cancelled");
    #[cfg(target_arch = "x86_64")]
    let libs = "/usr/lib/x86_64-linux-gnu";
    #[cfg(target_arch = "aarch64")]
    let libs = "/usr/lib/aarch64-linux-gnu";
    let python = fs::canonicalize("/usr/bin/python3")?;
    let version = python
        .file_name()
        .and_then(|s| s.to_str())
        .context("python")?;
    ensure!(
        version.starts_with("python3.") && python.parent() == Some(Path::new("/usr/bin")),
        "system runtime required"
    );
    let stdlib = Path::new("/usr/lib").join(version);
    let root = tempfile::tempdir()?;
    let script = root.path().join("main.py");
    fs::write(&script, code.as_bytes())?;
    let mut out = tempfile()?;
    let mut err = tempfile()?;
    let available = free_bytes()?;
    let disk = free_disk()?;
    // Protect the host from accidental allocations and unbounded writes. No
    // task time limit or truncation of output. Failure is an explicit error.
    let memory = available / 3;
    let output = (disk / 8).min(available / 4);
    ensure!(memory > 0 && output > 0, "no resources");
    let mut cmd = Command::new("/usr/bin/prlimit");
    cmd.env_clear()
        .current_dir("/")
        .args([format!("--as={memory}"), format!("--fsize={output}")])
        .args([
            "--core=0",
            "--",
            "/usr/bin/bwrap",
            "--unshare-all",
            "--unshare-user",
            "--unshare-net",
            "--unshare-pid",
            "--disable-userns",
            "--assert-userns-disabled",
            "--die-with-parent",
            "--uid",
            "65534",
            "--gid",
            "65534",
            "--cap-drop",
            "ALL",
            "--clearenv",
            "--setenv",
            "LC_ALL",
            "C.UTF-8",
            "--dir",
            "/usr",
            "--ro-bind",
        ])
        .arg(python)
        .arg("/usr/bin/python3")
        .arg("--ro-bind")
        .arg(&stdlib)
        .arg(&stdlib)
        .args(["--ro-bind", libs, libs, "--symlink", "usr/lib", "/lib"]);
    #[cfg(target_arch = "x86_64")]
    cmd.args([
        "--symlink",
        "usr/lib64",
        "/lib64",
        "--ro-bind",
        "/usr/lib64",
        "/usr/lib64",
    ]);
    cmd.arg("--ro-bind")
        .arg(inputs)
        .arg("/input")
        .arg("--ro-bind")
        .arg(&script)
        .arg("/main.py")
        .arg("--size")
        .arg((memory / 3).to_string())
        .args([
            "--tmpfs",
            "/tmp",
            "--remount-ro",
            "/",
            "--chdir",
            "/tmp",
            "--seccomp",
            "0",
            "--",
            "/usr/bin/python3",
            "-ISB",
            "/main.py",
        ])
        .stdin(Stdio::from(filter()?))
        .stdout(Stdio::from(out.try_clone()?))
        .stderr(Stdio::from(err.try_clone()?));
    let mut child = launch(&mut cmd)?;
    let status = loop {
        if cancel.load(Ordering::Acquire) {
            stop(&mut child)?;
            anyhow::bail!("cancelled");
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => std::thread::sleep(Duration::from_millis(35)),
            Err(e) if e.raw_os_error() == Some(libc::ECHILD) => return Err(e.into()),
            Err(e) => {
                stop(&mut child)?;
                return Err(e.into());
            }
        }
    };
    ensure!(
        out.metadata()?.len() < output && err.metadata()?.len() < output,
        "result reached available storage"
    );
    out.rewind()?;
    err.rewind()?;
    if !status.success() {
        // Host errors can contain sensitive paths. Only show a Python exception
        // when it was produced inside the isolated computation.
        let mut head = [0; 64];
        let count = err.read(&mut head)?;
        err.rewind()?;
        ensure!(
            head[..count].starts_with(b"Traceback")
                || head[..count].starts_with(b"  File \"/main.py\""),
            "isolated runtime could not complete"
        );
    }
    Ok(Output {
        stream: if status.success() { out } else { err },
        ok: status.success(),
    })
}
pub fn available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        let probe = || -> Result<bool> {
            let input = tempfile::tempdir()?;
            let mut result = run(
                r#"import os, socket, csv, json, math, statistics
assert os.getuid() != 0 and not os.path.exists('/proc') and not os.path.exists('/home')
try: socket.socket()
except PermissionError: pass
else: raise AssertionError()
print(42)
"#,
                input.path(),
                &AtomicBool::new(false),
            )?;
            let mut text = String::new();
            result.stream.read_to_string(&mut text)?;
            Ok(result.ok && text == "42\n")
        };
        probe().unwrap_or(false)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stop_covers_worker_before_parent_death_handler_is_ready() -> Result<()> {
        // A short-lived stand-in for the interval between fork and setting
        // the parent-death signal. The last stdout writer must disappear.
        use std::os::fd::AsRawFd;
        let mut cmd = Command::new("/usr/bin/python3");
        cmd.env_clear()
            .args([
                "-ISB",
                "-c",
                "import os,time\nif not os.fork(): os.write(1,b'x')\ntime.sleep(5)",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped());
        let mut child = launch(&mut cmd)?;
        let mut reader = child.stdout.take().unwrap();
        let mut ready = [0];
        let signal = reader.read_exact(&mut ready);
        stop(&mut child)?;
        signal?;
        assert_eq!(ready, *b"x");
        let mut pipe = libc::pollfd {
            fd: reader.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: reader and the single pollfd stay live for the call.
        let events = unsafe { libc::poll(&mut pipe, 1, 1500) };
        assert_eq!(events, 1, "calculation child still owns stdout after stop");
        assert_ne!(pipe.revents & libc::POLLHUP, 0);
        Ok(())
    }

    #[test]
    fn isolated_python_with_cancellation() -> Result<()> {
        if std::env::var_os("PA_TEST_SANDBOX").is_none() {
            return Ok(());
        }
        let input = tempfile::tempdir()?;
        fs::write(input.path().join("7"), "1,2,3")?;
        let source = r#"import os, math, csv, statistics, socket
assert os.getuid()!=0 and not os.path.exists("/etc/passwd")
assert not os.path.exists("/mnt") and not os.path.exists("/home") and not os.path.exists("/proc")
assert not os.getenv('HOME')
with open("/tmp/temp", "w") as f: f.write('ok')
assert not os.access("/",os.W_OK)
try: open("/input/7","w")
except OSError: pass
else: raise AssertionError()
try: socket.socket()
except PermissionError: pass
else: raise AssertionError()
with open("/input/7") as f: print(statistics.mean(float(x) for x in f.read().split(',')))
"#;
        let mut r = run(source, input.path(), &AtomicBool::new(false))?;
        let mut text = String::new();
        r.stream.read_to_string(&mut text)?;
        assert_eq!(text, "2.0\n");
        assert!(available());
        let stopped = std::sync::Arc::new(AtomicBool::new(false));
        let token = stopped.clone();
        let start = std::time::Instant::now();
        let result = std::thread::spawn(move || {
            run(
                "import time\nend=time.monotonic()+8\nwhile time.monotonic()<end: pass",
                input.path(),
                &token,
            )
        });
        std::thread::sleep(Duration::from_millis(340));
        stopped.store(true, Ordering::Release);
        assert!(result.join().unwrap().is_err());
        assert!(start.elapsed() < Duration::from_secs(6));
        Ok(())
    }
}
