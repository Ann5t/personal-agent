//! A live reader can temporarily be looking at an older page than a second
//! device. Only a deliberate scroll changes the shared position.
use crate::Store;
use anyhow::Result;
use rusqlite::{OptionalExtension, params};
use serde_json::Value;

#[derive(PartialEq)]
pub(super) struct Position {
    pub offset: f64,
    pub anchor: String,
    pub ratio: f64,
}

impl Position {
    fn parse(p: &Value) -> Option<Self> {
        let offset = p["bookmark"].as_f64()?;
        let anchor = p["anchor"].as_str()?;
        let ratio = p["ratio"].as_f64()?;
        if !(-1.0..=f32::MAX as f64).contains(&offset)
            || !(0.0..=1.0).contains(&ratio)
            || anchor.len() > 128
            || (offset < 0. && (offset != -1. || !anchor.is_empty()))
        {
            return None;
        }
        Some(Self {
            offset,
            anchor: anchor.to_owned(),
            ratio,
        })
    }
}

impl Store {
    pub(super) fn save_position(&self, p: &Position, depth: i64) -> Result<()> {
        self.db.execute(
            "INSERT OR REPLACE INTO reading VALUES(?1,?2,?3,?4,?5)",
            params![self.active, p.offset, depth, p.anchor, p.ratio],
        )?;
        Ok(())
    }

    pub(super) fn reading_position(&self, resume: Option<&Value>) -> Result<Position> {
        let shared = self
            .db
            .query_row(
                "SELECT offset,anchor,ratio FROM reading WHERE room=?",
                [self.active],
                |r| {
                    Ok(Position {
                        offset: r.get(0)?,
                        anchor: r.get(1)?,
                        ratio: r.get(2)?,
                    })
                },
            )
            .optional()?
            .unwrap_or(Position {
                offset: -1.,
                anchor: String::new(),
                ratio: 0.,
            });
        let Some(hint) = resume else {
            return Ok(shared);
        };
        let Some(local) = Position::parse(hint) else {
            return Ok(shared);
        };
        if local.offset >= 0. {
            let Some(turn) = local.anchor.split_once('/').and_then(|(id, part)| {
                if part.is_empty() {
                    None
                } else {
                    id.parse::<i64>().ok()
                }
            }) else {
                return Ok(shared);
            };
            let belongs: bool = self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM turns WHERE room=? AND seq=?)",
                params![self.active, turn],
                |r| r.get(0),
            )?;
            if !belongs {
                return Ok(shared);
            }
        }
        // Only offline edits carry the original position. The service serializes
        // view commands, so no other reader can move between this check and save.
        if local != shared && Position::parse(&hint["base"]).as_ref() == Some(&shared) {
            self.save_position(&local, 30)?;
        }
        Ok(local)
    }
}
