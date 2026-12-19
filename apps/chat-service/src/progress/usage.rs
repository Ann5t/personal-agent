//! Per-task observations from matching app-server events. A cumulative snapshot
//! belongs to a thread. Only its increment belongs to the current task.
use super::*;

#[derive(Default, Clone, Copy, PartialEq, Debug)]
struct Count {
    high: Option<i64>,
    tokens: Option<i64>,
    partial: bool,
}

fn load(db: &Connection, seq: i64) -> Result<Option<Count>> {
    Ok(db
        .query_row(
            "SELECT high,tokens,partial FROM task_usage WHERE turn=?",
            [seq],
            |r| {
                Ok(Count {
                    high: r.get(0)?,
                    tokens: r.get(1)?,
                    partial: r.get(2)?,
                })
            },
        )
        .optional()?)
}

impl Count {
    fn update(&mut self, total: Option<i64>, last: Option<i64>) {
        let Some(total) = total else {
            // Replayed last-only events cannot be distinguished from new calls.
            if self.high.is_none() && self.tokens.is_none() {
                self.tokens = last;
            }
            self.partial = true;
            return;
        };
        let increment = match self.high {
            Some(high) if total < high => {
                // Ignore stale observations. Do not charge the rise back to high again.
                self.partial = true;
                return;
            }
            Some(high) if total == high => return,
            Some(high) => Some(total - high),
            None if self.tokens.is_some() => None,
            // For a resumed thread the first total may include unrelated past work.
            None => last.filter(|n| *n <= total),
        };
        self.high = Some(total);
        if let Some(delta) = increment
            && let Some(sum) = self.tokens.unwrap_or(0).checked_add(delta)
        {
            self.tokens = Some(sum);
        } else {
            self.partial = true;
        }
    }
}

pub fn record(db: &Connection, room: i64, seq: i64, thread: &str, usage: &Value) -> Result<()> {
    let read = |key: &str| usage[key]["totalTokens"].as_i64().filter(|n| *n >= 0);
    let scope = crate::diagnostics::trace_id(thread);
    let old = load(db, seq)?;
    let mut sample = old.unwrap_or_default();
    let total = read("total");
    let last = read("last");
    if old.is_none() {
        // Only an adjacent turn of this exact thread can supply a baseline. Do not
        // cross a missing report or a context rebuild.
        let previous = db
            .query_row(
                "SELECT high FROM task_usage WHERE scope=? AND high IS NOT NULL AND turn=(
              SELECT max(seq) FROM turns WHERE room=? AND seq<?)",
                params![scope, room, seq],
                |r| r.get::<_, i64>(0),
            )
            .optional()?;
        if let (Some(prev), Some(now)) = (previous, total) {
            if now < prev {
                sample.partial = true;
            } else {
                sample.high = Some(prev);
            }
        }
    }
    sample.update(total, last);
    if old == Some(sample) {
        return Ok(());
    }
    db.execute("INSERT INTO task_usage(turn,scope,high,tokens,partial) VALUES(?,?,?,?,?)
                ON CONFLICT(turn) DO UPDATE SET high=excluded.high,tokens=excluded.tokens,partial=excluded.partial",
                params![seq,scope,sample.high,sample.tokens,sample.partial])?;
    crate::diagnostics::tagged(
        if sample.partial {
            "task_usage_partial"
        } else {
            "task_usage"
        },
        trace(db, seq).as_deref(),
        Some(seq),
        None,
        sample.tokens.map(|n| n as u64),
    );
    Ok(())
}

pub fn summary(db: &Connection, seq: i64) -> Result<Value> {
    Ok(load(db, seq)?.map_or(
        Value::Null,
        |sample| json!({"tokens":sample.tokens,"partial":sample.partial}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn separate_tasks_deduplicate_snapshots_and_survive_reopen() -> Result<()> {
        let d = tempfile::tempdir()?;
        let mut s = crate::store::Store::open(d.path())?;
        let first = s.begin("old", "first")?;
        let room = s.active;
        let report = |total: i64, last: i64| json!({"total":{"totalTokens":total},"last":{"totalTokens":last}});
        for v in [report(1230, 130), report(1230, 130), report(1410, 180)] {
            record(&s.db, room, first, "old", &v)?;
        }
        s.finish(first, "ok", "complete")?;
        drop(s);
        let mut s = crate::store::Store::open(d.path())?;
        assert_eq!(
            page(&s.db, room, first, 0, None)?["usage"],
            json!({"tokens":310,"partial":false})
        );
        let second = s.begin("old", "second")?;
        record(&s.db, room, second, "old", &report(1410, 180))?;
        assert_eq!(summary(&s.db, second)?["tokens"], Value::Null);
        // A missed intermediate update is recovered from the thread total.
        record(&s.db, room, second, "old", &report(1500, 31))?;
        assert_eq!(summary(&s.db, second)?["tokens"], 90);
        s.finish(second, "", "interrupted")?;
        let third = s.begin("old", "third")?;
        assert_eq!(summary(&s.db, third)?, Value::Null);
        record(&s.db, room, third, "rebuilt", &report(2010, 10))?;
        record(&s.db, room, third, "rebuilt", &report(1990, 7))?;
        record(&s.db, room, third, "rebuilt", &report(2025, 15))?;
        assert_eq!(summary(&s.db, third)?, json!({"tokens":25,"partial":true}));
        s.db.execute("DELETE FROM turns WHERE seq=?", [first])?;
        assert!(load(&s.db, first)?.is_none());
        Ok(())
    }

    #[test]
    fn incomplete_data_cannot_turn_into_a_fabricated_total() {
        let mut c = Count::default();
        c.update(Some(7540), None);
        assert_eq!(c.tokens, None);
        c.update(Some(7550), None);
        assert_eq!(c.tokens, Some(10));
        assert!(c.partial);
        let mut c = Count::default();
        c.update(None, Some(42));
        c.update(None, Some(42));
        c.update(Some(8042), Some(42));
        c.update(Some(8060), Some(18));
        assert_eq!(c.tokens, Some(60));
        assert!(c.partial);
        let mut c = Count::default();
        c.update(Some(0), Some(0));
        assert_eq!(c.tokens, Some(0));
        assert!(!c.partial);
    }
}
