//! Stable records shared by the local UI, the hub and paired devices.
pub mod goals;
pub mod inbox;
pub mod preview;
pub mod runs;
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

pub const PROTOCOL: u32 = 1;
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const MAX_SOURCE_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_TURN_BYTES: usize = 24 * 1024 * 1024;

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SpaceKind {
    Project,
    Chat,
}

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WebMode {
    #[default]
    Off,
    Model,
    Multiple,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Choice {
    pub service: String,
    pub model: String,
    pub effort: String,
    pub web: WebMode,
    pub sources: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Api {
    Chat,
    Responses,
    Chatgpt,
    Deepseek,
    DeepseekSearch,
    Brave,
    Searxng,
    Duckduckgo,
    Tavily,
    Perplexity,
    Exa,
    Bocha,
    YouCom,
    Firecrawl,
    CustomSearch,
}

impl Api {
    /// A DeepSeek connection can call its standalone endpoint without a chat request.
    pub fn independent_search(self) -> bool {
        !self.is_model() || self == Self::Deepseek
    }
    pub fn is_model(self) -> bool {
        matches!(
            self,
            Self::Chat | Self::Responses | Self::Deepseek | Self::Chatgpt
        )
    }
    pub fn responses(self) -> bool {
        matches!(self, Self::Responses | Self::Chatgpt)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Model {
    pub id: String,
    pub name: String,
    pub effort: Vec<String>,
    pub native_search: bool,
    pub images: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Service {
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub endpoint: String,
    pub api: Api,
    #[serde(default)]
    pub models: Vec<Model>,
    #[serde(default)]
    pub has_key: bool,
}

/// Never derive Debug or Serialize for an object containing an access key.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceInput {
    pub service: Service,
    pub key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Space {
    pub id: String,
    pub kind: SpaceKind,
    pub title: String,
    pub parent: Option<String>,
    pub archived: bool,
    pub defaults: Choice,
    pub created: i64,
    pub updated: i64,
    pub revision: i64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    User,
    Assistant,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Pending,
    Running,
    Complete,
    Stopped,
    Failed,
    Interrupted,
}

impl Phase {
    pub fn active(self) -> bool {
        matches!(self, Self::Pending | Self::Running)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(default)]
pub struct Citation {
    pub id: String,
    pub title: String,
    pub version: i64,
    pub page: Option<usize>,
    pub url: String,
    pub via: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub excerpt: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub anchors: Vec<usize>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchCheck {
    pub source: String,
    pub name: String,
    pub native: bool,
    pub checked: i64,
    pub count: usize,
    pub error: String,
    pub attempt: u32,
    pub retry_until: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuoteOrigin {
    pub space: String,
    pub message: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Details {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<goals::Progress>,
    pub public_query: String,
    pub checks: Vec<SearchCheck>,
    pub choice: Choice,
    pub service_name: String,
    pub files: Vec<Citation>,
    pub citations: Vec<Citation>,
    pub quote: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quote_from: Option<QuoteOrigin>,
    pub reply_to: Option<String>,
    pub error: String,
    pub known: bool,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub id: String,
    pub space: String,
    pub role: Role,
    pub body: String,
    pub phase: Phase,
    pub created: i64,
    pub details: Details,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Document {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_from: Option<String>,
    pub id: String,
    pub space: String,
    pub name: String,
    pub mime: String,
    pub size: i64,
    pub shared: bool,
    pub version: i64,
    pub updated: i64,
    pub summary: String,
    pub digest: String,
    pub source: String,
}

#[derive(Serialize, Deserialize)]
pub struct RemovedFile {
    pub id: String,
    pub space: String,
    pub name: String,
    pub version: i64,
    pub removed: i64,
    pub can_purge: bool,
}

impl Document {
    pub fn citation(&self) -> Citation {
        Citation {
            id: self.id.clone(),
            title: self.name.clone(),
            version: self.version,
            ..Citation::default()
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Upload {
    pub name: String,
    pub mime: String,
    pub data: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pages: Vec<String>,
    #[serde(default)]
    pub shared: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Send {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<goals::Worker>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<goals::Limits>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub public_query: String,
    pub request: String,
    pub space: Option<String>,
    pub text: String,
    pub choice: Choice,
    #[serde(default)]
    pub uploads: Vec<Upload>,
    #[serde(default)]
    pub quote: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote_from: Option<QuoteOrigin>,
    #[serde(default)]
    pub reference: Option<Citation>,
    #[serde(default)]
    pub allow_service: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Sent {
    pub space: String,
    pub user: String,
    pub answer: String,
}

#[derive(Serialize, Deserialize)]
pub struct Overview {
    #[serde(default)]
    pub shared_reading: bool,
    #[serde(default)]
    pub page_preview: bool,
    #[serde(default)]
    pub project_notes: bool,
    #[serde(default)]
    pub extended_search: bool,
    #[serde(default)]
    pub chatgpt: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trash: Option<std::collections::BTreeMap<String, i64>>,
    #[serde(default)]
    pub data_runs: bool,
    #[serde(default)]
    pub continuous: bool,
    #[serde(default)]
    pub inbox: inbox::Badge,
    pub version: String,
    pub protocol: u32,
    pub platform: String,
    pub architecture: String,
    pub revision: i64,
    pub spaces: Vec<Space>,
    pub defaults: Choice,
    pub services: Vec<Service>,
    pub busy: Vec<String>,
    pub attention: Vec<String>,
}

#[derive(Serialize, Deserialize)]
pub struct Thread {
    pub space: Space,
    pub messages: Vec<Message>,
    pub runs: Vec<runs::Run>,
    pub files: Vec<Document>,
    pub revision: i64,
    pub has_earlier: bool,
}

#[derive(Serialize, Deserialize)]
pub struct Hit {
    pub target: String,
    pub space: String,
    pub title: String,
    pub excerpt: String,
    pub kind: String,
    pub page: Option<usize>,
    pub version: Option<i64>,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Reading {
    pub anchor: String,
    pub offset: i32,
    pub page: usize,
    pub bottom: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paragraph: Option<Paragraph>,
}

/// Numbered within one message, never a document-wide pixel position.
#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Paragraph {
    pub index: usize,
    pub height: i32,
    pub offset: i32,
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Cursor {
    pub revision: i64,
    pub position: Option<Reading>,
}

#[derive(Serialize)]
pub struct CursorUpdate {
    pub revision: i64,
    pub accepted: bool,
}

/// Only this bounded, prepared context goes into the model adapter.
#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Prompt {
    #[serde(skip)]
    pub instructions: String,
    pub native_search: bool,
    pub external_notes: String,
    pub targets: Vec<runs::Target>,
    pub history: Vec<(Role, String)>,
    pub question: String,
    pub references: Vec<(Citation, String)>,
    #[serde(skip)]
    pub images: Vec<(String, Vec<u8>)>,
}

/// Text and references survive a process restart. Unsent file handles stay on the device.
#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Draft {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worker: Option<goals::Worker>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub goal: Option<goals::Limits>,
    pub request: String,
    pub text: String,
    pub quote: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quote_from: Option<QuoteOrigin>,
    pub reference: Option<Citation>,
    pub choice: Option<Choice>,
}
