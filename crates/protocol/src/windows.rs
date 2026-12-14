//! Dedicated browser / VM sessions. A local configuration is never a remote
//! command. Only bounded display actions can traverse a paired channel.
use serde::{Deserialize, Serialize};

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Browser,
    Desktop,
}
impl Kind {
    pub fn title(self) -> &'static str {
        match self {
            Self::Browser => "独立浏览器",
            Self::Desktop => "虚拟桌面",
        }
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Operation {
    Refresh,
    Open {
        url: String,
    },
    Back,
    Reload,
    Click {
        x: u16,
        y: u16,
        #[serde(default)]
        double: bool,
        #[serde(default)]
        right: bool,
    },
    Move {
        x: u16,
        y: u16,
    },
    Drag {
        x: u16,
        y: u16,
        to_x: u16,
        to_y: u16,
    },
    Scroll {
        x: u16,
        y: u16,
        dy: i16,
    },
    Key {
        key: String,
    },
    Type {
        text: String,
    },
    Size {
        wide: bool,
    },
    Power,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Frame {
    pub width: u16,
    pub height: u16,
    pub image: String,
    /// The browser supplies a sanitized origin, never a URL path or query.
    pub site: String,
    /// Block sharing even when an operator has unlocked the input lease.
    pub private: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}
pub const MAX_FRAME: usize = 1_300_000;
pub const KEYS: &[&str] = &[
    "Enter",
    "Escape",
    "Tab",
    "Backspace",
    "ArrowUp",
    "ArrowDown",
    "ArrowLeft",
    "ArrowRight",
    "PageUp",
    "PageDown",
    "Home",
    "End",
    "Delete",
    "Space",
    "SelectAll",
];
impl Frame {
    pub fn valid(&self, kind: Kind) -> bool {
        self.width >= 64
            && self.height >= 64
            && self.width <= 1600
            && self.height <= 1200
            && self.image.len() <= MAX_FRAME
            && self.image.starts_with("/9j/")
            && self
                .image
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/+=".contains(&b))
            && self.note.chars().count() <= 200
            && !self.note.chars().any(char::is_control)
            && (self.site.is_empty()
                || (kind == Kind::Browser
                    && self.site.len() <= 254
                    && self
                        .site
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'.')))
    }
    pub fn allows(&self, kind: Kind, op: &Operation) -> bool {
        let page = kind == Kind::Browser;
        let inside = |x, y| x < self.width && y < self.height;
        match op {
            Operation::Open { url } => {
                page && url.starts_with("https://")
                    && url.len() <= 2048
                    && !url.chars().any(char::is_control)
            }
            Operation::Back | Operation::Reload | Operation::Size { .. } => page,
            Operation::Power => !page,
            Operation::Key { key } => KEYS.contains(&key.as_str()),
            Operation::Type { text } => {
                !text.is_empty()
                    && text.len() <= 2048
                    && !text.chars().any(char::is_control)
                    && (page || (text.is_ascii() && text.len() <= 256))
            }
            Operation::Move { x, y } => inside(*x, *y),
            Operation::Click {
                x,
                y,
                double,
                right,
            } => inside(*x, *y) && !(*double && *right),
            Operation::Drag { x, y, to_x, to_y } => inside(*x, *y) && inside(*to_x, *to_y),
            Operation::Scroll { x, y, dy } => {
                inside(*x, *y) && *dy != 0 && dy.unsigned_abs() <= 1000
            }
            Operation::Refresh => false,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub session: String,
    pub sequence: u64,
    pub operation: Operation,
    /// An assistant action must still match the *actual* frame at the worker.
    /// A user input never carries a reusable assistant approval.
    pub expected: Option<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub session: String,
    pub sequence: u64,
    pub frame: Option<Frame>,
    pub hash: String,
    pub skipped: bool,
    pub failure: bool,
}
