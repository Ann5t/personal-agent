//! A conversation overview and a separate choice of the owner's actual words.
//! Joining two stages leaves the model's previous account of them intact.
use super::*;

// Start at the newest owner message. Validate each node through the
// current view, including the project and corrections, before the limit.
pub(super) const CHOICES: &str = "SELECT c.seq,c.room,c.node,e.created
    FROM history_events e INDEXED BY history_user_order CROSS JOIN history_current c ON c.node=e.id
    WHERE e.kind='user' AND e.id<=?3 AND ?1>0 AND c.project=?2 AND c.kind='user'
    AND c.split=0 AND c.correction=0 ORDER BY e.turn DESC,e.id DESC LIMIT ?4 OFFSET ?5";

impl Scope {
    pub(super) fn writable(&self, db: &Connection, seq: i64) -> Result<bool> {
        Ok(db
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM history_turns t JOIN rooms r ON t.room=r.id
            WHERE t.seq=?1 AND t.project=?2 AND r.folder='inbox' AND (t.origin=?2 OR t.room=?3)
            AND NOT t.stale AND t.state='complete')",
            )?
            .query_row([seq, self.project, self.room], |r| r.get(0))?)
    }
    pub(super) fn relate(&mut self, db: &Connection, action: &str, v: &Value) -> Result<()> {
        let source = v["source"].as_i64().context("source")?;
        let target = if self.node == 0 {
            self.seq
        } else {
            self.resolve(db)?.0
        };
        ensure!(
            target != source && self.writable(db, target)?,
            "invalid link"
        );
        let visible: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM history_current
            WHERE seq=? AND project=? AND kind='user' AND split=0 AND correction=0)",
            [source, self.project],
            |r| r.get(0),
        )?;
        let linked:bool=db.query_row("SELECT coalesce((SELECT kind='branch' FROM history_events
            WHERE turn=? AND via=? AND ref=? AND kind IN ('branch','unlink') ORDER BY id DESC LIMIT 1),0)",
            [target,source,self.project],|r|r.get(0))?;
        let kind = if action == "link" {
            ensure!(!linked && visible, "not linkable");
            "branch"
        } else {
            ensure!(linked, "not connected");
            "unlink"
        };
        db.execute("INSERT INTO history_events(turn,kind,ref,via,version,created) VALUES(?,?,?,?,?,unixepoch())",
            params![target,kind,self.project,source,self.latest+1])?;
        self.latest = db.last_insert_rowid();
        self.at = self.latest;
        Ok(())
    }

    pub(super) fn browse(&self, db: &Connection, mode: &str, after: i64) -> Result<Value> {
        const PAGE: i64 = 12;
        let timeline = mode == "timeline";
        let focus = if self.node == 0 {
            self.seq
        } else {
            self.resolve(db)?.0
        };
        let mut q = if timeline {
            db.prepare_cached("SELECT t.seq,t.room,min(n.node),min(n.created) FROM history_turns t
                JOIN history_nodes n ON n.seq=t.seq WHERE t.room=?1 AND t.project=?2
                AND t.state='complete' AND n.node<=?3 AND n.kind IN ('user','assistant','result','finding')
                GROUP BY t.seq ORDER BY t.seq DESC LIMIT ?4 OFFSET ?5")?
        } else {
            ensure!(self.at == self.latest, "old source chooser");
            db.prepare_cached(CHOICES)?
        };
        let mut rows = q.query([self.room, self.project, self.at, PAGE + 1, after])?;
        let mut items = vec![];
        let mut next = 0;
        while let Some(row) = rows.next()? {
            if items.len() == PAGE as usize {
                next = after + PAGE;
                break;
            }
            let seq: i64 = row.get(0)?;
            let room: i64 = row.get(1)?;
            let node: i64 = row.get(2)?;
            let (label, excerpt) = if timeline {
                ("阶段记录", detail::summary(db, seq, self.at)?.0)
            } else {
                (
                    "你的原话",
                    db.prepare_cached("SELECT substr(prompt,1,192) FROM turns WHERE seq=?")?
                        .query_row([seq], |r| r.get::<_, String>(0))?,
                )
            };
            let title: String = db
                .prepare_cached("SELECT substr(title,1,48) FROM rooms WHERE id=?")?
                .query_row([room], |r| r.get(0))?;
            items.push(json!({"seq":seq,"room":room,"node":node,"kind":if timeline{"stage"}else{"user"},
                "label":label,"excerpt":excerpt,"relation":title,"created":row.get::<_,Option<i64>>(3)?}));
        }
        let summary = if timeline {
            "按对话顺序从新到旧，点开一轮查看原话、分支和后续记录。"
        } else {
            "只列出当前范围内可以引用的原话。"
        };
        Ok(
            json!({"event":"history_graph","mode":mode,"ok":true,"room":self.room,"seq":self.seq,
            "node":self.node,"focus":focus,"as_of":self.at,"revision":self.latest,
            "summary":summary,"items":items,"next":next}),
        )
    }
}
