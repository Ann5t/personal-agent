//! The human approves an immutable script, on one device, with an expiry.
//! Worker messages never contain model credentials or the rest of the conversation.
use serde::{Deserialize, Serialize};

pub const SCRIPT_LIMIT: usize = 32 * 1024;
pub const OUTPUT_LIMIT: usize = 48 * 1024;
pub const MOBILE_WINDOW: usize = crate::FILE_PART_BYTES;
pub const ARTIFACT_BYTES: usize = 8 * 1024 * 1024;
pub const MOBILE_RUNTIME: &str = "Python 3 subset Monty 1.7";

/// The workspace keeps the bytes. Only the authorized executor can fetch
/// this immutable revision through the work protocol.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<Window>,
    pub id: String,
    pub version: i64,
    pub name: String,
    pub size: i64,
    pub digest: String,
}

/// Byte window chosen by the user. The hub computes its digest before
/// handing the ticket to a worker. Size and digest on Input pin the original.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Window {
    pub offset: i64,
    pub length: usize,
    #[serde(default)]
    pub digest: String,
}

impl Input {
    pub fn size_to_send(&self) -> i64 {
        self.window.as_ref().map_or(self.size, |w| w.length as i64)
    }
    pub fn expected_digest(&self) -> &str {
        self.window.as_ref().map_or(&self.digest, |w| &w.digest)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    pub name: String,
    pub data: String,
}

pub const TOOLS_ONLY: &str = "Local tools";

/// No address, local path, launch arguments or authentication material are
/// sent to a model. Only this selected action and its reviewed schema travel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpTool {
    pub name: String,
    pub schema: serde_json::Value,
    pub fingerprint: String,
    pub origin: String,
}

/// The local registration and executable path never leave their device.
/// This public description and opaque revision form part of user consent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tool {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp: Option<McpTool>,
    pub key: String,
    pub title: String,
    pub impact: String,
    pub seconds: u32,
    pub input: bool,
}

/// Original decimal strings keep significant digits intact in the readout.
#[derive(Debug, Serialize, Deserialize)]
pub struct Table {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<Tool>,
    pub id: String,
    pub name: String,
    pub platform: String,
    pub architecture: String,
    pub runtime: String,
}

impl Target {
    /// An approval carries just the selected tool. Changes to an unrelated
    /// registered action cannot invalidate another operation in progress.
    pub fn satisfies(&self, requested: &Self) -> bool {
        self.same_runner(requested) && requested.tools.iter().all(|tool| self.tools.contains(tool))
    }
    pub fn python(&self) -> bool {
        self.runtime != TOOLS_ONLY
    }

    /// A rename doesn't change the device, its runtime or any signed ticket.
    pub fn same_runner(&self, other: &Self) -> bool {
        self.id == other.id
            && self.platform == other.platform
            && self.architecture == other.architecture
            && self.runtime == other.runtime
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    pub target: Target,
    pub title: String,
    pub code: String,
}
impl Proposal {
    pub fn local_tool(&self) -> Option<&Tool> {
        self.target
            .tools
            .iter()
            .find(|t| Some(&t.key) == self.tool.as_ref())
    }
    pub fn timeout(&self) -> u32 {
        self.local_tool().map_or(20, |t| t.seconds)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ticket {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<Input>,
    pub id: String,
    pub message: String,
    pub proposal: Proposal,
    pub expires: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Waiting,
    Approved,
    Received,
    Granted,
    Running,
    Stopping,
    Completed,
    Rejected,
    Expired,
    Stopped,
    Failed,
    Uncertain,
}

impl Stage {
    pub fn active(self) -> bool {
        matches!(
            self,
            Self::Waiting
                | Self::Approved
                | Self::Received
                | Self::Granted
                | Self::Running
                | Self::Stopping
        )
    }
    pub fn issued(self) -> bool {
        matches!(self, Self::Granted | Self::Running | Self::Stopping)
    }
    pub fn reportable(self) -> bool {
        matches!(
            self,
            Self::Running | Self::Completed | Self::Failed | Self::Stopped | Self::Uncertain
        )
    }
}

/// Additional use of a result is granted by a person, never by a proposal.
/// This stays at the host. The executor only needs its immutable ticket.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReturnAccess {
    ReadFiles,
    Explain,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Readout {
    pub phase: crate::Phase,
    pub body: String,
    #[serde(default, skip_serializing_if = "crate::usage::empty")]
    pub usage: crate::usage::Usage,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Run {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub input_removed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub readout: Option<Readout>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<ReturnAccess>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<crate::Citation>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub files_digest: String,
    pub ticket: Ticket,
    pub fingerprint: String,
    pub stage: Stage,
    pub created: i64,
    pub updated: i64,
    pub approved: Option<i64>,
    pub received: Option<i64>,
    pub granted: Option<i64>,
    pub started: Option<i64>,
    pub stop_requested: Option<i64>,
    pub sequence: u32,
    pub output: String,
    pub note: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Allow,
    Skip,
    Stop,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Event {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<Artifact>,
    pub id: String,
    pub fingerprint: String,
    pub sequence: u32,
    pub stage: Stage,
    pub output: String,
    pub note: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Response {
    Continue,
    Stop,
    Recorded,
}
