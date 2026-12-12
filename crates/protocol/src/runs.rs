//! The human approves an immutable script, on one device, with an expiry.
//! Worker messages never contain model credentials or the rest of the conversation.
use serde::{Deserialize, Serialize};

pub const SCRIPT_LIMIT: usize = 32 * 1024;
pub const OUTPUT_LIMIT: usize = 48 * 1024;
pub const INPUT_LIMIT: usize = 1024 * 1024;

/// The workspace keeps the bytes. Only the authorized executor can fetch
/// this immutable revision through the work protocol.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub id: String,
    pub version: i64,
    pub name: String,
    pub size: i64,
    pub digest: String,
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
    pub id: String,
    pub name: String,
    pub platform: String,
    pub architecture: String,
    pub runtime: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    pub target: Target,
    pub title: String,
    pub code: String,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Run {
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
