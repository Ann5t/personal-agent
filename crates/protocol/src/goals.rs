//! Visible deliverables and controls only. Private model reasoning and credentials
//! never enter these records. A revision refers to this one answer.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    pub calls: u8,
    pub minutes: u16,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fixed_effort: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<Budget>,
}

/// User-selected estimates in millionths of a currency unit. These rates
/// describe a reservation before sending a request, never a provider invoice.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Budget {
    pub currency: Currency,
    pub total: u64,
    pub call: u64,
    pub search: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Currency {
    Cny,
    Usd,
}

/// A draft can persist this selection. Consent to transfer data is always
/// separate and lives only in the authenticated send request.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Worker {
    pub service: String,
    pub model: String,
}

/// Specialty preferences are model IDs at the selected service only.
/// They cannot add a recipient or grant any extra permissions.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Team {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub research: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
}

impl Team {
    pub fn models(&self) -> impl Iterator<Item = &str> {
        [
            self.code.as_deref(),
            self.research.as_deref(),
            self.check.as_deref(),
        ]
        .into_iter()
        .flatten()
    }
}

/// One read-only subtask in an ordinary message. Only the visible summary,
/// not provider internals, is retained. Absent result means no reply arrived.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Review {
    pub title: String,
    pub service: String,
    pub model: String,
    pub calls: u8,
    pub result: Option<String>,
    pub failed: bool,
}

/// Snapshot of the destination shown for this goal, with no key material.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerGrant {
    pub service: crate::Service,
    pub model: String,
    pub message_only: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Working,
    Waiting,
    Paused,
    Done,
    Stopped,
}
impl State {
    pub fn active(self) -> bool {
        matches!(self, Self::Working | Self::Waiting)
    }
    pub fn closed(self) -> bool {
        matches!(self, Self::Done | Self::Stopped)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Engine {
    Requesting,
    Confirmed,
    Unconfirmed,
    Fallback,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Progress {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<Engine>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<Worker>,
    pub revision: i64,
    pub state: State,
    pub label: String,
    pub used: u8,
    pub limits: Limits,
    pub deadline: i64,
    pub changed: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub latest_guidance: String,
    pub sources: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepState {
    Active,
    Returned,
    Failed,
    Interrupted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Coordinator,
    Contributor,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Step {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub calls: u8,
    pub role: Role,
    pub title: String,
    pub revision: i64,
    pub started: i64,
    pub ended: Option<i64>,
    pub state: StepState,
    pub result: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Guidance {
    pub text: String,
    pub at: i64,
    pub revision: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Goal {
    pub title: String,
    pub progress: Progress,
    pub guidance: Vec<Guidance>,
    pub steps: Vec<Step>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields, tag = "action", rename_all = "snake_case")]
pub enum Change {
    Pause,
    Stop,
    Resume {
        extra: u8,
        #[serde(default)]
        add_budget: u64,
    },
    Guide {
        text: String,
    },
}
