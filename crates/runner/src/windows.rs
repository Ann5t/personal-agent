use anyhow::{Context, Result, ensure};
use mxc_sdk::v1::{
    self, ContainerRequest, FilesystemPolicy, WaitResult,
    policy::{Containment, NetworkPolicy, UiPolicy},
};
use std::{
    env,
    io::{self, Read, Write},
    mem::size_of,
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::PathBuf,
    process::{Child, Command},
    ptr,
};
use windows_sys::Win32::System::{JobObjects::*, Threading::CREATE_NO_WINDOW};

pub(super) fn runtime() -> Result<PathBuf> {
    let dir = env::current_exe()?
        .parent()
        .context("找不到安装位置。")?
        .join("runtime");
    ensure!(
        dir.join("python.exe").is_file()
            && dir.join("python315.zip").is_file()
            && dir.join("python315._pth").is_file(),
        "这个版本没有附带隔离运行环境。请安装 Windows 完整版。"
    );
    Ok(dir)
}

pub(super) fn command(work: &std::path::Path, node: Option<&std::path::Path>) -> Result<Command> {
    let mut cmd = Command::new(env::current_exe()?);
    cmd.current_dir(work).creation_flags(CREATE_NO_WINDOW);
    if let Some(path) = node {
        cmd.arg("--node-container").arg(path);
    } else {
        runtime()?;
        cmd.arg("--python-container");
    }
    Ok(cmd)
}

/// The helper blocks on stdin before starting MXC. Only send input after the Job is in effect.
pub(super) fn limit(child: &Child) -> io::Result<OwnedHandle> {
    limit_job(child, 3, 256)
}
pub(super) fn limit_job(
    child: &Child,
    processes: u32,
    megabytes: usize,
) -> io::Result<OwnedHandle> {
    scoped_job(
        child.as_raw_handle(),
        processes,
        megabytes,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    )
}

pub(super) fn decoder_job() -> io::Result<OwnedHandle> {
    // SAFETY: this pseudo-handle identifies only the helper itself; it must not be closed.
    let process = unsafe { windows_sys::Win32::System::Threading::GetCurrentProcess() };
    scoped_job(process, 1, 512, 0)
}

fn scoped_job(
    process: std::os::windows::io::RawHandle,
    processes: u32,
    megabytes: usize,
    flags: u32,
) -> io::Result<OwnedHandle> {
    // SAFETY: unnamed job, no security descriptor. The non-null handle is owned exactly once.
    let raw = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    let job = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    info.BasicLimitInformation.LimitFlags =
        JOB_OBJECT_LIMIT_ACTIVE_PROCESS | JOB_OBJECT_LIMIT_JOB_MEMORY | flags;
    info.BasicLimitInformation.ActiveProcessLimit = processes;
    info.JobMemoryLimit = megabytes * 1024 * 1024;
    // SAFETY: the job and process handles are valid for both calls, and the buffer matches the indicated class.
    unsafe {
        if SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        ) == 0
            || AssignProcessToJobObject(job.as_raw_handle(), process) == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(job)
}

/// Run in a separate, resource-limited process. No model data goes into a command line.
pub fn helper() -> Result<i32> {
    let mut bytes = Vec::new();
    io::stdin()
        .take((super::MAX_ENVELOPE + 1) as u64)
        .read_to_end(&mut bytes)?;
    let node = env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--node-container"));
    let header = if node {
        super::JS_HEADER
    } else {
        super::HEADER
    };
    ensure!(
        bytes.starts_with(header.as_bytes()) && bytes.len() <= super::MAX_ENVELOPE,
        "输入无效。"
    );
    let (runtime, arguments, _lock) = if node {
        use std::os::windows::fs::OpenOptionsExt;
        let path = PathBuf::from(env::args_os().nth(2).context("缺少运行环境。")?);
        ensure!(
            path.is_absolute()
                && path.file_name() == Some(std::ffi::OsStr::new("node.exe"))
                && !path.to_string_lossy().contains('"'),
            "运行环境路径无效。"
        );
        // Never trust a command-line path. Keep the checked file open without
        // sharing write/delete access until the entire process tree is gone.
        let mut locked = std::fs::File::options()
            .read(true)
            .share_mode(1)
            .open(&path)?;
        super::javascript::current()?.verify(&mut locked)?;
        let directory = path.parent().context("运行环境路径无效。")?.to_owned();
        (
            directory,
            format!(
                r#""{}" {}"#,
                path.display(),
                super::javascript::FLAGS.join(" ")
            ),
            Some(locked),
        )
    } else {
        let dir = runtime()?;
        let python = dir.join("python.exe");
        (
            dir,
            format!(r#""{}" -I -S -B -X utf8 -u -"#, python.display()),
            None,
        )
    };
    let root = env::var("SystemRoot")?;
    let work = env::current_dir()?.display().to_string();
    let mut request = ContainerRequest::new(arguments);
    request.containment = Containment::ProcessContainer(Default::default());
    request.timeout_ms = Some(super::LIMIT.as_millis() as u32);
    request.network = Some(NetworkPolicy::default());
    // Node imports USER32 when starting on Windows. Keep the native MXC
    // container isolation, with no host handles, clipboard or input injection.
    // Python does not need USER32 and keeps the complete Win32k restriction.
    request.ui = Some(UiPolicy {
        disable: !node,
        ..Default::default()
    });
    request.filesystem = Some(FilesystemPolicy {
        readonly_paths: vec![runtime.display().to_string(), work.clone()],
        ..Default::default()
    });
    request.working_directory = Some(work.clone());
    request.environment = Some(vec![
        ("SystemRoot".into(), root.clone()),
        ("windir".into(), root),
        ("LOCALAPPDATA".into(), work.clone()),
        ("TEMP".into(), work.clone()),
        ("TMP".into(), work),
    ]);
    // Probe the actual policy, never select another backend if ProcessContainer is missing.
    let facts = v1::probe(Some(&request))?;
    ensure!(
        facts.tier == Some("base-container") && facts.needs_dacl_augmentation != Some(true),
        "Windows 尚未提供所需隔离能力。"
    );
    let mut job = v1::spawn(request, Default::default())?;
    let mut stdout = job.take_stdout().context("缺少标准输出")?;
    let mut stderr = job.take_stderr().context("缺少诊断输出")?;
    let out = std::thread::spawn(move || io::copy(&mut stdout, &mut io::stdout().lock()));
    let err = std::thread::spawn(move || io::copy(&mut stderr, &mut io::stderr().lock()));
    job.take_stdin()
        .context("缺少隔离输入")?
        .write_all(&bytes)?;
    let outcome = job.wait()?;
    let _ = out.join();
    let _ = err.join();
    Ok(match outcome {
        WaitResult::Exited(0) => 0,
        WaitResult::TimedOut => 124,
        WaitResult::Exited(code) => {
            if node {
                eprintln!("Node.js 隔离进程已退出，系统状态 0x{code:08X}。");
            }
            1
        }
    })
}
