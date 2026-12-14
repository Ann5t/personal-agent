use serde::{Deserialize, Serialize};

/// A repeatable, explicit permission. Snapshots include no keys, tokens or
/// private chat contents. A provider change invalidates the schedule.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Brief {
    pub service: crate::Service,
    pub model: String,
    pub native: bool,
    pub sources: Vec<crate::Service>,
    pub terms: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub model: String,
    pub links: Vec<crate::Citation>,
    pub checks: Vec<crate::SearchCheck>,
    pub failed: bool,
    pub usage: crate::usage::Usage,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Repeat {
    Once,
    Daily,
    Weekdays,
    Weekly,
    Monthly,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Timing {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brief: Option<Box<Brief>>,
    pub title: String,
    pub due: i64,
    pub repeat: Repeat,
    pub offset_minutes: i32,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Reminder {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub running: bool,
    pub id: String,
    pub anchor: String,
    pub space: String,
    pub timing: Timing,
    pub day: u8,
    pub revision: i64,
    pub paused: bool,
    pub done: bool,
}
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    Add {
        request: String,
        space: Option<String>,
        anchor: Option<String>,
        timing: Timing,
    },
    Edit {
        id: String,
        revision: i64,
        timing: Timing,
    },
    Pause {
        id: String,
        revision: i64,
    },
    Remove {
        id: String,
        revision: i64,
    },
}
