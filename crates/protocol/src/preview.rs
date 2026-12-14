//! No URLs, script evaluation, text injection, desktop control, or filesystem
//! paths. A signed-in peer can ask for a single page to be rendered and share
//! screenshots. Input coordinates always refer to that webpage's own viewport.
use serde::{Deserialize, Serialize};

pub const PAGE_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_ASSETS: usize = 512;
pub const RESOURCE_BYTES: usize = 12 * 1024 * 1024;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    pub html: String,
    pub assets: std::collections::BTreeMap<String, Asset>,
}
impl From<&str> for Page {
    fn from(html: &str) -> Self {
        Self {
            html: html.to_owned(),
            ..Self::default()
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Asset {
    pub mime: String,
    pub data: String,
}
pub const MAX_IMAGE: usize = 920_000;

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Source {
    Bundle {
        id: String,
        version: i64,
        entry: String,
    },
    Document {
        id: String,
        version: i64,
    },
    Answer {
        message: String,
        html: String,
    },
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Start { page: Page },
    Watch,
    Text { value: String },
    Key { key: String },
    Tap { x: u16, y: u16 },
    Scroll { x: u16, y: u16, dy: i16 },
    Size { wide: bool },
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Frame {
    pub width: u16,
    pub height: u16,
    pub image: String,
    pub overflow: bool,
    pub issues: u16,
}
impl Frame {
    pub fn valid(&self) -> bool {
        matches!((self.width, self.height), (360, 560) | (1100, 700))
            && self.image.starts_with("/9j/")
            && self.image.len() <= MAX_IMAGE
            && self
                .image
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"/+=".contains(&c))
    }
    pub fn accepts(&self, action: &Action) -> bool {
        match *action {
            Action::Tap { x, y } => x < self.width && y < self.height,
            Action::Scroll { x, y, dy } => {
                x < self.width && y < self.height && dy.unsigned_abs() <= 700 && dy != 0
            }
            Action::Text { ref value } => {
                !value.is_empty()
                    && value.chars().count() <= 512
                    && !value.chars().any(char::is_control)
            }
            Action::Key { ref key } => {
                matches!(key.as_str(), "Enter" | "Tab" | "Backspace" | "Escape")
            }
            Action::Size { .. } => true,
            Action::Start { .. } | Action::Watch => false,
        }
    }
}
