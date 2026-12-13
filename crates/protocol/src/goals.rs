//! Visible deliverables and controls only. Private model reasoning and credentials
//! never enter these records. A revision refers to this one answer.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    pub calls: u8,
    pub minutes: u16,
}

/// An optional model on the *same* configured service. The service ID is
/// explicit so a stale draft cannot silently switch providers.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Worker {
    pub service: String,
    pub model: String,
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

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Progress {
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
    Resume { extra: u8 },
    Guide { text: String },
}
