//! Read-only, one-run input. The transport writes directly to an anonymous
//! working directory. Never mount a path chosen by a model or the source name.
use super::{
    MAX_OUTPUT, MAX_SCRIPT, Outcome, Report, execute,
    laboratory::{self, BOOT, BUFFER},
};
use agent_domain::runs::{emits_files, uses_bytes, uses_input};
use agent_protocol::runs::Artifact;
use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::io::{self, Write};
use tempfile::TempDir;

pub struct Copy {
    sink: std::fs::File,
    path: TempDir,
}
impl Copy {
    pub(super) fn seal(self) -> TempDir {
        drop(self.sink);
        self.path
    }
    pub fn create() -> Result<Self> {
        let path = tempfile::Builder::new().prefix("pa-job-").tempdir()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path.path(), std::fs::Permissions::from_mode(0o700))?;
        }
        let sink = std::fs::File::create_new(path.path().join("input.bin"))?;
        Ok(Self { sink, path })
    }
    pub fn append(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.sink.write_all(bytes)
    }
}
pub fn run(
    script: &str,
    copy: Option<Copy>,
    mut update: impl FnMut(&str) -> bool,
) -> Result<(Report, Vec<Artifact>)> {
    ensure!(
        script.len() <= MAX_SCRIPT && !script.trim().is_empty() && !script.contains('\0'),
        "代码无效。"
    );
    ensure!(copy.is_some() == uses_input(script), "未经确认的数据文件。");
    let emit = emits_files(script);
    if !emit && copy.is_none() {
        return Ok((super::run(script, update)?, vec![]));
    }
    let work = copy.map(Copy::seal);
    let mut program = if emit {
        BOOT.to_owned()
    } else {
        "import base64\n".into()
    };
    program.push_str("env={'__name__':'__main__'}\n");
    if emit {
        program.push_str("env['emit']=emit\n");
    }
    if work.is_some() {
        program.push_str("env['input_file']=open('input.bin','rb')\n");
        if uses_bytes(script) {
            program.push_str(
                "env['input_data']=env['input_file'].read()\nenv['input_file'].seek(0)\n",
            );
        }
    }
    program += &format!(
        "exec(compile(base64.b64decode('{}').decode('utf-8'),'<task>','exec'),env)\n",
        STANDARD.encode(script)
    );
    let mut report = execute(
        &program,
        work.as_ref().map(|w| w.path()),
        None,
        if emit { BUFFER } else { MAX_OUTPUT },
        |text| {
            // Never send the internal binary envelope as progress text.
            update(if emit {
                text.split("!pa.output:")
                    .next()
                    .unwrap_or_default()
                    .trim_end()
            } else {
                text
            })
        },
    )?;
    let mut files = vec![];
    if emit {
        let (text, result) =
            laboratory::parse(&report.output, report.outcome == Outcome::Complete)?;
        report.output = text;
        files = result
            .into_iter()
            .map(|(name, bytes)| Artifact {
                name,
                data: STANDARD.encode(bytes),
            })
            .collect();
    }
    if let Some(work) = work {
        report.output = report
            .output
            .replace(work.path().to_string_lossy().as_ref(), "<workspace>");
    }
    #[cfg(windows)]
    if let Ok(runtime) = super::windows::runtime() {
        report.output = report
            .output
            .replace(runtime.to_string_lossy().as_ref(), "<python>");
    }
    if report.output.contains("MemoryError")
        && uses_bytes(script)
        && report.outcome == Outcome::Failed
    {
        report.output = "数据超出隔离运行内存。请使用 input_file 分段读取，或选取一段数据。".into();
    }
    Ok((report, files))
}
