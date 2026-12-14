//! Inbox entries are derived records, never instructions to a tool or a new
//! conversation. The first explicit reply is a separate, idempotent Send.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PublicDns {
    #[default]
    System,
    Cloudflare,
    Google,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Policy {
    pub local: bool,
    pub web: bool,
    pub history: bool,
    /// A separate, explicit opt-in. Empty means no topics from chat may leave this device.
    pub discovery_source: String,
    /// May only review short text already sent to this same service.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub topic_model: Option<crate::goals::Worker>,
    pub model_daily: u8,
    pub discovery_history: bool,
    pub offline_pdf: bool,
    pub offline_extra: bool,
    #[serde(default = "cache_default")]
    pub cache_mib: u32,
    pub offset_minutes: i32,
    pub daily: u8,
    pub quiet_start: u8,
    pub quiet_end: u8,
}
fn cache_default() -> u32 {
    40
}
impl Policy {
    pub fn cache_bytes(&self) -> i64 {
        i64::from(self.cache_mib.max(1)) * 1_048_576
    }
    pub fn discovery(&self) -> bool {
        !self.discovery_source.is_empty()
    }
    pub fn network(&self) -> bool {
        self.web || self.discovery()
    }
    pub fn initial() -> Self {
        Self {
            daily: 3,
            model_daily: 2,
            cache_mib: 128,
            quiet_start: 22,
            quiet_end: 8,
            ..Self::default()
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Origin {
    pub space: String,
    pub message: String,
    pub title: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NoticeAttachment {
    pub mime: String,
    pub id: String,
    pub name: String,
    pub url: String,
    pub size: usize,
    pub digest: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Notice {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brief: Option<crate::reminders::Report>,
    pub id: String,
    pub created: i64,
    pub topic: String,
    pub title: String,
    pub summary: String,
    pub url: String,
    pub via: String,
    pub from_chat: bool,
    pub files: Vec<NoticeAttachment>,
    pub download_issue: String,
    pub downloading: bool,
    pub sources: Vec<Origin>,
    pub seen: bool,
    pub archived: bool,
    pub muted: bool,
    pub reply: Option<String>,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Badge {
    pub unread: usize,
    pub latest: Option<String>,
    pub quiet: bool,
    pub enabled: bool,
    pub excluded: Vec<String>,
}
#[derive(Serialize, Deserialize)]
pub struct Inbox {
    pub policy: Policy,
    pub generation: i64,
    pub topics: usize,
    pub upcoming: Vec<String>,
    pub calls: usize,
    pub model_calls: usize,
    pub model_failed: usize,
    pub notices: Vec<Notice>,
    pub before: Option<(i64, String)>,
    pub failed: usize,
    pub last: Option<i64>,
    pub muted: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NoticeAction {
    Read,
    Archive,
    Restore,
    Mute,
    Resume,
}
