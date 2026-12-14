//! Device-local registration. A peer and a model can only request a tool
//! by the revision advertised by this execution device.
use super::*;
#[cfg(not(target_os = "android"))]
use agent_protocol::runs::TOOLS_ONLY;
use agent_protocol::runs::Tool;
#[cfg(not(target_os = "android"))]
use agent_runner::native::Entry;
#[cfg(not(target_os = "android"))]
use anyhow::ensure;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Registration {
    pub tool: Tool,
    pub(super) path: std::path::PathBuf,
    pub(super) digest: String,
}

#[cfg(not(target_os = "android"))]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Spec {
    mcp: Option<agent_protocol::runs::McpTool>,
    path: std::path::PathBuf,
    title: String,
    impact: String,
    seconds: u32,
    input: bool,
}

#[cfg(not(target_os = "android"))]
impl Registration {
    fn create(spec: Spec) -> Result<Self> {
        let tool = Tool {
            mcp: spec.mcp,
            // Re-registering the same program must invalidate old approvals.
            key: agent_domain::digest(new_id().as_bytes()),
            title: spec.title.trim().into(),
            impact: spec.impact.trim().into(),
            seconds: spec.seconds,
            input: spec.input,
        };
        ensure!(
            agent_domain::runs::valid_tool(&tool),
            Invalid("请填写工具名称、实际影响和 1 至 86400 秒的时限。")
        );
        if let Some(mcp) = &tool.mcp {
            let source = super::mcp::Source::load(&spec.path)?;
            source.validate(mcp)?;
            return Ok(Self {
                tool,
                path: source.path(),
                digest: source.digest(),
            });
        }
        let entry = Entry::inspect(&spec.path).map_err(|_| {
            Invalid("请使用这台设备上完整、可读的程序路径。支持本机可执行程序和 Python 3 脚本。")
        })?;
        Ok(Self {
            tool,
            path: entry.path().to_owned(),
            digest: entry.digest().to_owned(),
        })
    }
    pub async fn check(self) -> Result<Entry> {
        tokio::task::spawn_blocking(move || {
            let e = Entry::inspect(&self.path)?;
            ensure!(
                e.digest() == self.digest && e.path() == self.path,
                "已登记程序的内容发生变化"
            );
            Ok(e)
        })
        .await?
    }
}

impl Config {
    pub(super) fn tools(&self) -> Vec<Tool> {
        self.programs.iter().map(|p| p.tool.clone()).collect()
    }
}

#[cfg(not(target_os = "android"))]
impl App {
    pub(super) async fn register_program(
        &self,
        workspace: String,
        add: Option<Spec>,
        remove: Option<String>,
    ) -> Result<Value> {
        let candidate = if let Some(spec) = add {
            Some(tokio::task::spawn_blocking(|| Registration::create(spec)).await??)
        } else {
            None
        };
        let mut links = self.links.lock().await;
        ensure!(
            links.workspace_id().unwrap_or_default() == workspace
                && (links.config.selected
                    || links.config.local_workspace
                    || links.config.host.is_some()),
            Invalid("请先在这台设备上进入自己的工作空间。")
        );
        let mut next = links.config.clone();
        if let Some(item) = candidate {
            ensure!(
                next.programs.len() < 12,
                Invalid("这台设备上已登记 12 个工具。请先移除不用的工具。")
            );
            ensure!(
                !next
                    .programs
                    .iter()
                    .any(|p| p.tool.title == item.tool.title),
                Invalid("已有同名工具，请换一个名称。")
            );
            next.programs.push(item);
        } else {
            let key = remove.ok_or(Invalid("请指定要移除的工具。"))?;
            next.programs.retain(|p| p.tool.key != key);
        }
        links.workers.revision = links.workers.revision.wrapping_add(1);
        let tools = next.tools();
        if let Some(binding) = &mut next.executor {
            binding.target.tools = tools.clone();
            if tools.is_empty() && binding.target.runtime == TOOLS_ONLY {
                next.executor = None
            }
        }
        links.commit(&self.db, next)?;
        if let Some(binding) = links.workers.verified.as_mut() {
            binding.target.tools = tools;
            let current = binding.target.clone();
            if !links.config.selected {
                self.db.withdraw_tools(&current)?;
            }
        }
        self.changed();
        Ok(links.snapshot())
    }
}
