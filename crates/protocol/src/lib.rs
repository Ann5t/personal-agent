//! Stable records shared by the local UI, the hub and paired devices.
pub mod goals;
pub mod inbox;
pub mod preview;
pub mod reminders;
pub mod runs;
pub mod usage;
pub mod windows;
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

pub const PROTOCOL: u32 = 1;
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Transfer unit, independent of the size of the original document.
pub const FILE_PART_BYTES: usize = 1024 * 1024;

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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team: Option<goals::Team>,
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
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub persistent: bool,
    pub effort: Vec<String>,
    pub native_search: bool,
    pub images: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_functions: bool,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub access: Vec<String>,
    #[serde(default)]
    pub instructions: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed: Option<i64>,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub second: Option<u32>,
    /// Source pages actually rendered into the model request, with original numbering.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub page_images: Vec<usize>,
    pub url: String,
    /// Source-supplied page date, never the date of retrieval.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub page_date: String,
    /// Only present if this host retrieved and decoded the original.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opened_at: Option<i64>,
    pub via: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub excerpt: String,
    /// This is a verbatim passage from the requested revision and page.
    /// Tool descriptions and model text are never marked for inline display.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub show_passage: bool,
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

/// A calendar-day lookup is pinned to the sending device's time zone, including retries.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SearchDay {
    pub date: String,
    pub offset_minutes: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuoteOrigin {
    pub space: String,
    pub message: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ToolRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<CheckRecord>,
    pub action: String,
    pub label: String,
    pub at: i64,
    pub success: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckRecord {
    pub runtime: String,
    pub code: String,
    pub inputs: Vec<String>,
    pub output: String,
    pub status: String,
    pub accepted: bool,
    pub duration_ms: u64,
    pub created: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Recall {
    pub message: String,
    pub role: Role,
    pub excerpt: String,
    pub created: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Details {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reviews: Vec<goals::Review>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skill: Option<SkillKey>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub local_note: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub private: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub recalled: Vec<Recall>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub memories: Vec<MemoryKey>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revises: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<Change>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub activity: Vec<ToolRecord>,
    pub model_calls: u32,
    #[serde(skip_serializing_if = "usage::empty")]
    pub usage: usage::Usage,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<goals::Progress>,
    pub public_query: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub requested_links: Vec<String>,
    pub native_search: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub search_day: Option<SearchDay>,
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
pub struct Change {
    pub original: Citation,
    pub candidate: Citation,
    pub reason: String,
    pub accepted: Option<i64>,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileOrigin {
    Upload,
    Attachment,
    Note,
    Answer,
    Device,
    Notice,
    Saved,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Document {
    pub origin: FileOrigin,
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
pub struct StagedFile {
    pub id: String,
    pub size: i64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Upload {
    pub name: String,
    pub mime: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged: Option<StagedFile>,
    #[serde(default)]
    pub data: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pages: Vec<String>,
    #[serde(default)]
    pub shared: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Send {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub solo: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_ref: Option<SkillPick>,
    /// Commit a new revision and interrupt only this ordinary answer atomically.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redirect: Option<String>,
    /// The client selected a local-material turn inside a web-enabled conversation.
    /// Preserve the conversation setting, while disabling both kinds of search for this turn.
    #[serde(default)]
    pub no_search: bool,
    /// One-turn expansion for an explicit "check several sources" request.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub more_sources: Vec<String>,
    /// The actual links must occur in this user's message, never in a tool response.
    #[serde(default)]
    pub read_links: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset_minutes: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<goals::Worker>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_access: Option<goals::WorkerGrant>,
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
    pub references: Vec<Citation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revises: Option<String>,
    #[serde(default)]
    pub allow_service: bool,
    /// A remembered grant is bound to the revision visible at confirmation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remember_service: Option<i64>,
    /// Opt out of prior context, automatic project material and device discovery.
    #[serde(default)]
    pub message_only: bool,
    /// Explicit indices in this request only. Never carried by a draft,
    /// regeneration, later message, history, goal restart or backup.
    #[serde(default)]
    pub parse_originals: Option<Originals>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Originals {
    pub service: String,
    pub model: String,
    pub endpoint: String,
    pub uploads: Vec<usize>,
    pub references: Vec<usize>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Sent {
    pub space: String,
    pub user: String,
    pub answer: String,
}

#[derive(Serialize, Deserialize)]
pub struct Overview {
    pub skills: u32,
    pub public_dns: inbox::PublicDns,
    pub removed_spaces: Vec<Space>,
    pub trash: std::collections::BTreeMap<String, i64>,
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
    /// Active requests outside the visible page and watched completions.
    /// Kept separate so they never advance the history cursor.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub background: Vec<Message>,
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

/// Do not store another copy of a memory in a goal or an answer.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemoryKey {
    pub message: String,
    pub revision: i64,
}

/// Only this bounded, prepared context goes into the model adapter.
/// Capabilities pinned by the hub before any background requests start.
/// Never contains instructions, resources, executable paths or credentials.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SkillPick {
    pub id: String,
    pub revision: i64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SkillKey {
    pub id: String,
    pub revision: i64,
    pub name: String,
    pub explicit: bool,
}

#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Prompt {
    /// Internal request option. Only the driver can enable a long model call.
    #[serde(skip)]
    pub persistent: bool,
    /// Optional enclosing project, pinned when this request was sent. Only
    /// shared materials are eligible. Rechecked before provider calls.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_project: Option<String>,
    #[serde(default)]
    pub focused_only: bool,
    #[serde(default)]
    pub message_only: bool,
    #[serde(default)]
    pub instructions: String,
    pub native_search: bool,
    pub external_notes: String,
    pub targets: Vec<runs::Target>,
    pub history: Vec<(Role, String)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub memories: Vec<MemoryKey>,
    #[serde(skip)]
    pub remembered: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<SkillKey>,
    pub question: String,
    pub references: Vec<(Citation, String)>,
    /// Same-goal device deliveries permitted at approval, not a history grant.
    #[serde(skip)]
    pub returned_files: Vec<Citation>,
    /// Positions in references and source pages to render, pinned to revisions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub visuals: Vec<(usize, Vec<usize>)>,
    /// Missing text outside a client's preview index is read from the host's
    /// immutable original. Never assume the last indexed page is the last page.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub text_pages: Vec<(usize, usize, usize)>,
    #[serde(skip)]
    pub images: Vec<(String, Vec<u8>)>,
    #[serde(skip)]
    pub originals: Vec<Document>,
    /// Only a live generation may use temporary file handles.
    #[serde(skip)]
    pub file_ids: Vec<String>,
}

/// Text and references survive a process restart. Unsent file handles stay on the device.
#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Draft {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub solo: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_ref: Option<SkillPick>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worker: Option<goals::Worker>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub goal: Option<goals::Limits>,
    pub request: String,
    pub text: String,
    pub quote: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quote_from: Option<QuoteOrigin>,
    pub references: Vec<Citation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revises: Option<String>,
    pub choice: Option<Choice>,
}
