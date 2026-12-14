use super::*;

fn check_scope(db: &Connection, id: &str) -> Result<()> {
    ensure!(db.query_row("SELECT EXISTS(SELECT 1 FROM messages m JOIN spaces s ON m.space=s.id
        LEFT JOIN spaces p ON s.parent=p.id WHERE m.id=?1 AND s.removed IS NULL AND p.removed IS NULL AND s.archived=0 AND coalesce(p.archived,0)=0)",
        [id],|r|r.get::<_,bool>(0))?,Invalid("请先恢复对应项目或对话。"));
    Ok(())
}
fn prepared(db: &Connection, id: &str) -> Result<Prepared> {
    let data: Prepared = db
        .query_row(
            "SELECT prepared FROM goals WHERE message=?1 AND prepared IS NOT NULL",
            [id],
            |r| decode(r.get(0)?),
        )
        .optional()?
        .ok_or(STALE)?;
    ensure!(
        settings::service_at(db, &data.service.id)?.is_some_and(|(s, _)| s == data.service),
        Invalid("所选模型服务已变化。为避免把内容发给其他服务，请重新提问。")
    );
    if let Some(ref worker) = data.worker_service {
        ensure!(
            settings::service_at(db, &worker.id)?.is_some_and(|(s, _)| &s == worker),
            Invalid("分工模型服务已变化。请重新选择并确认。")
        );
    }
    Ok(data)
}

impl Store {
    pub fn goal(&self, id: &str) -> Result<Goal> {
        let db = self.lock()?;
        view(&db, id)
    }

    /// Exactly one driver may claim a generation, including after two simultaneous
    /// taps on the same button. Updating requirements invalidates all old writes.
    pub fn drive_goal(&self, id: &str, rev: i64) -> Result<bool> {
        self.write(|db| {
            let mut r = Record::load(db, id)?;
            if r.goal.progress.revision != rev || r.phase != "pending" || r.timed_out(db, id)? {
                return Ok(false);
            }
            r.phase = "running".into();
            r.save(db, id)?;
            Ok(true)
        })
    }

    pub fn goal_inputs(&self, id: &str, rev: i64) -> Result<Option<Inputs>> {
        let db = self.lock()?;
        let r = Record::load(&db, id)?;
        if !r.active(rev) {
            return Ok(None);
        }
        let Prepared {
            service,
            worker_service,
            mut prompt,
            images,
            workspace,
            amendments,
        } = prepared(&db, id)?;
        for i in images {
            let (item, _) = prompt.references.get(i).ok_or(STALE)?;
            let body = crate::documents::fetch(&db, &item.id, Some(item.version))?;
            prompt.images.push((body.document.mime, body.data));
        }
        prompt.references.extend(
            agent_domain::web::usable_sources(&r.details).map(|c| (c.clone(), c.excerpt.clone())),
        );
        if r.details.checks.is_empty() && r.goal.progress.sources > 0 {
            prompt
                .external_notes
                .push_str("独立搜索中断，不得假定已经获得检索结果。");
        }
        let sent = agent_protocol::Sent {
            answer: id.into(),
            user: r.details.reply_to.clone().ok_or(STALE)?,
            space: db.query_row("SELECT space FROM messages WHERE id=?1", [id], |r| r.get(0))?,
        };
        crate::memory::resolve(&db, &sent.space, &mut prompt)?;
        Ok(Some(Inputs {
            sent,
            workspace,
            amended: r.goal.guidance.len() != amendments,
            service,
            worker_service,
            prompt,
            details: r.details,
        }))
    }

    pub fn goal_snapshot(&self, id: &str, rev: i64) -> Result<Option<Snapshot>> {
        let db = self.lock()?;
        let goal = view(&db, id)?;
        if goal.progress.revision != rev || !goal.progress.state.active() {
            return Ok(None);
        }
        Ok(Some(Snapshot {
            view: goal,
            runs: runs_for(&db, id)?,
        }))
    }

    pub fn goal_live(&self, id: &str, rev: i64) -> Result<bool> {
        let db = self.lock()?;
        Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM messages WHERE id=?1 AND phase='running'
                    AND json_extract(details,'$.progress.revision')=?2 AND json_extract(details,'$.progress.deadline')>?3)",
                    params![id,rev,now_ms()],|r|r.get(0))?)
    }

    pub fn adjust_goal(&self, id: &str, rev: i64, action: Change) -> Result<Option<i64>> {
        self.write(|db| {
            let mut r = Record::load(db, id)?;
            let p = &r.goal.progress;
            ensure!(p.revision == rev && !p.state.closed(), STALE);
            match action {
                Change::Pause => {
                    ensure!(p.state.active(), STALE);
                    r.interrupt(db, id, State::Paused, "已暂停，已发出的请求可能产生费用。")?;
                }
                Change::Stop => r.interrupt(db, id, State::Stopped, "已停止后续工作")?,
                Change::Guide { text } => {
                    let text = text.trim();
                    ensure!(
                        !text.is_empty() && text.chars().count() <= 1800,
                        Invalid("请把补充要求控制在 1800 字以内。")
                    );
                    ensure!(
                        r.goal.guidance.len() < 24,
                        Invalid("本条补充次数已满，请另发一条消息。")
                    );
                    check_scope(db, id)?;
                    let keep = p.state.active() && p.deadline > now_ms() && rules::remaining(p) > 0;
                    if keep {
                        prepared(db, id)?;
                        r.interrupt(db, id, State::Working, "正在按新要求调整")?;
                    } else {
                        r.interrupt(db, id, State::Paused, "已记下补充要求，继续后生效。")?;
                    }
                    r.goal.guidance.push(Guidance {
                        text: text.to_owned(),
                        at: now_ms(),
                        revision: r.goal.progress.revision,
                    });
                }
                Change::Resume { extra, add_budget } => {
                    ensure!(p.state == State::Paused, STALE);
                    check_scope(db, id)?;
                    prepared(db, id)?;
                    rules::increase_budget(&mut r.goal.progress, add_budget)?;
                    rules::extend(&mut r.goal.progress, extra, now_ms())?;
                    r.interrupt(db, id, State::Working, "正在核对已有进展")?;
                }
            }
            let live = r
                .goal
                .progress
                .state
                .active()
                .then_some(r.goal.progress.revision);
            r.save(db, id)?;
            Ok(live)
        })
    }

    pub fn pause_goal(&self, id: &str, rev: i64, reason: &str) -> Result<bool> {
        self.write(|db| {
            let mut r = Record::load(db, id)?;
            if !r.active(rev) {
                return Ok(false);
            }
            r.interrupt(db, id, State::Paused, reason)?;
            r.save(db, id)?;
            Ok(true)
        })
    }
}
