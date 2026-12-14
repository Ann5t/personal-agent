//! Read-only inputs to a disposable OS sandbox. No host path or executable
//! is accepted from an agent. The only output channel is bounded stdout.
//! Never walk a post-execution directory or follow agent-created links.
use super::{Outcome, execute};
use agent_domain::workfiles::portable;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read},
};
use tempfile::TempDir;

pub(super) const BOOT: &str = include_str!("laboratory.py");
const PRINT: usize = 48 * 1024;
// Per-execution budgets only, independent of file storage and uploads.
const DATA: u64 = 128 * 1024 * 1024;
const OUT: usize = agent_protocol::runs::ARTIFACT_BYTES;
pub(super) const BUFFER: usize = OUT.div_ceil(3) * 4 + PRINT + 8192;

pub struct Lab {
    directory: TempDir,
    bytes: u64,
    inputs: Vec<String>,
    wheels: Vec<String>,
}

#[derive(Debug)]
pub struct Run {
    pub outcome: Outcome,
    pub output: String,
    pub files: BTreeMap<String, Vec<u8>>,
}

impl Lab {
    pub fn new() -> Result<Self> {
        let directory = tempfile::Builder::new().prefix("pa-lab-").tempdir()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700))?;
        }
        Ok(Self {
            directory,
            bytes: 0,
            inputs: Vec::new(),
            wheels: Vec::new(),
        })
    }

    pub fn add(&mut self, name: &str, data: impl Read, size: u64) -> Result<()> {
        ensure!(
            portable(name) && !self.inputs.iter().any(|p| p.eq_ignore_ascii_case(name)),
            "副本名称无效或重名。请选择不同的相对路径。"
        );
        ensure!(
            self.inputs.len() < 500 && size <= DATA - self.bytes,
            "单次隔离验证可处理 128 MiB 输入和 500 份副本。可选择需要的文件或分段读取。"
        );
        let path = self.directory.path().join(name);
        fs::create_dir_all(path.parent().context("无效子目录。")?)
            .context("副本的文件与目录重名。")?;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .context("无法创建只读副本。请检查文件和目录是否重名。")?;
        ensure!(
            io::copy(&mut data.take(size + 1), &mut file)? == size,
            "读取副本时文件长度发生变化。"
        );
        self.bytes += size;
        self.inputs.push(name.to_owned());
        Ok(())
    }

    pub fn dependency(&mut self, filename: &str, bytes: &[u8]) -> Result<()> {
        ensure!(
            !filename.contains('/') && filename.ends_with(".whl"),
            "依赖名称无效。"
        );
        let path = format!(".pa-dependencies/{filename}");
        self.add(&path, bytes, bytes.len() as u64)?;
        self.wheels.push(path);
        Ok(())
    }

    /// Must only be called for a locally verified runtime with a live grant.
    pub fn run(self, script: &str, mut live: impl FnMut() -> bool) -> Result<Run> {
        ensure!(live(), "已停止。");
        ensure!(
            !script.trim().is_empty() && script.len() <= 22 * 1024 && !script.contains('\0'),
            "请输入 22 KiB 以内的验证代码。较长代码可放入工作文件，在这里导入。"
        );
        let deps = if self.wheels.is_empty() {
            String::new()
        } else {
            format!("prepare_wheels(*{})", serde_json::to_string(&self.wheels)?)
        };
        let input = format!(
            "{BOOT}\n{deps}\nexec(compile(base64.b64decode('{}').decode('utf-8'), '<check>', 'exec'), {{'__name__':'__main__','emit':emit,'install_wheel':install_wheel}})\n",
            STANDARD.encode(script)
        );
        self.checked(&input, None, &mut live)
    }

    pub fn run_javascript(
        self,
        cache: &std::path::Path,
        code: &str,
        mut live: impl FnMut() -> bool,
    ) -> Result<Run> {
        ensure!(live(), "已停止。");
        ensure!(
            self.wheels.is_empty()
                && !code.trim().is_empty()
                && code.len() <= 22 * 1024
                && !code.contains('\0'),
            "请输入 22 KiB 以内的 JavaScript 代码。较长代码可在工作文件中维护。"
        );
        let runtime = super::javascript::stage(cache)?;
        let script = format!(
            r#"const emit = (name, value) => {{
  if (typeof name !== 'string' || (typeof value !== 'string' && !(value instanceof Uint8Array))) throw Error('emit(name, string or bytes)');
  process.stdout.write('\n!pa.output:' + JSON.stringify([name, Buffer.from(value).toString('base64')]) + '\n');
}};
(async () => {{
{code}
}})().catch(error => {{console.error(error); process.exitCode = 1}});"#
        );
        ensure!(live(), "已停止。");
        self.checked(&script, Some(&runtime.path().join("node.exe")), &mut live)
    }

    fn checked(
        self,
        input: &str,
        node: Option<&std::path::Path>,
        live: &mut impl FnMut() -> bool,
    ) -> Result<Run> {
        let work = self.directory.path();
        let report = execute(input, Some(work), node, BUFFER, |_| live())?;
        ensure!(live(), "已停止。");
        let (mut output, files) = parse(&report.output, report.outcome == Outcome::Complete)?;
        output = output.replace(work.to_string_lossy().as_ref(), "<workspace>");
        if let Some(root) = node.and_then(|path| path.parent()) {
            output = output.replace(root.to_string_lossy().as_ref(), "<node>");
        }
        // Trim host paths from tracebacks for the bundled Python runtime too.
        #[cfg(windows)]
        {
            if let Ok(runtime) = super::windows::runtime() {
                output = output.replace(runtime.to_string_lossy().as_ref(), "<python>");
            }
        }
        Ok(Run {
            outcome: report.outcome,
            output,
            files,
        })
    }
}

pub(super) fn parse(raw: &str, success: bool) -> Result<(String, BTreeMap<String, Vec<u8>>)> {
    let mut output = String::new();
    let mut files = BTreeMap::<String, Vec<u8>>::new();
    let mut bytes = 0;
    for line in raw.lines() {
        if let Some(frame) = line.strip_prefix("!pa.output:") {
            if !success {
                continue;
            }
            let (name, payload): (String, String) =
                serde_json::from_str(frame).context("隔离环境输出格式无效。")?;
            ensure!(
                !name.contains('/')
                    && portable(&name)
                    && files.len() < 12
                    && !files.keys().any(|p| p.eq_ignore_ascii_case(&name)),
                "emit 需要使用安全、不重名的单个文件名，单次至多输出 12 份。"
            );
            let data = STANDARD.decode(payload).context("输出文件损坏。")?;
            bytes += data.len();
            ensure!(bytes <= OUT, "本次生成的文件过大，请分次输出或减少数据量。");
            files.insert(name, data);
        } else if output.len() < PRINT {
            let mut cap = line.len().min(PRINT - output.len());
            while !line.is_char_boundary(cap) {
                cap -= 1
            }
            output.push_str(&line[..cap]);
            output.push('\n');
            if output.len() >= PRINT {
                output.push_str("（输出较长，这里只展示开头。）");
            }
        }
    }
    Ok((output.trim().to_owned(), files))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_framed_complete_files_are_accepted() {
        let data = "hello\n!pa.output:[\"a.csv\",\"eCx5Cg==\"]\nsummary";
        let (text, files) = parse(data, true).unwrap();
        assert_eq!(text, "hello\nsummary");
        assert_eq!(&files["a.csv"], b"x,y\n");
        assert!(parse(data, false).unwrap().1.is_empty());
        for name in ["../bad", "sub/ok.txt", "a:null", "CON.txt"] {
            assert!(parse(&data.replace("a.csv", name), true).is_err());
        }
        assert!(parse(&format!("{data}\n{data}"), true).is_err());
    }
    #[test]
    fn staging_never_overwrites_or_follows_file_names() {
        let mut lab = Lab::new().unwrap();
        lab.add("a/test.py", &b"pass"[..], 4).unwrap();
        for bad in [
            "a/test.py",
            "../test",
            "a/./test.py",
            "a/test.py/x",
            "a/TEST.py",
            "a",
        ] {
            assert!(lab.add(bad, &b""[..], 0).is_err())
        }
        assert!(lab.add("x", &b""[..], DATA + 1).is_err());
    }
}
