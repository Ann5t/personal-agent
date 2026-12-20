//! Nonblocking account snapshots on the same signed-in connection as chat.
//! Never spend credits, sign in, or request a quota reset from this path.
use super::*;

#[derive(Default)]
pub(crate) struct Monitor {
    connected: bool,
    epoch: i64,
    pending: Option<u64>,
    requested: i64,
    next: i64,
    checked: i64,
    beat: i64,
    busy: Option<bool>,
    online: bool,
}
impl Monitor {
    pub(crate) fn connected() -> Self {
        Self {
            connected: true,
            ..Self::default()
        }
    }
}
impl Session {
    fn invalidate_budget(&mut self, reason: &str, at: i64, delay: i64) -> Result<()> {
        self.budget.pending = None;
        self.budget.next = at + delay;
        self.budget.epoch = 0;
        self.db.db.execute(
            "UPDATE quota_runtime SET book='{}',reason=?,scope='',refresh=0 WHERE id=1",
            [reason],
        )?;
        self.budget_notice()
    }
    pub(crate) fn budget_tick(&mut self, busy: bool) -> Result<()> {
        if !self.budget.connected {
            return Ok(());
        }
        let at = now();
        let online = self.online && !self.model_closed;
        if self.budget.online != online {
            self.budget.online = online;
            if !online {
                return self.invalidate_budget("模型连接不可用，暂缓跟进", at, 0);
            }
            self.budget.next = 0;
        }
        if !online {
            return Ok(());
        }
        if self.budget.busy != Some(busy) || !(0..10).contains(&(at - self.budget.beat)) {
            self.budget.busy = Some(busy);
            self.budget.beat = at;
            self.db.db.execute(
                "UPDATE quota_runtime SET beat=?,busy=?,resource_ok=?",
                params![at, busy, !busy && execution::spare_ready(&self.db.db)],
            )?;
        }
        if self.budget.checked == at {
            return Ok(());
        }
        self.budget.checked = at;
        if self.budget.pending.is_some() {
            if !(0..20).contains(&(at - self.budget.requested)) {
                self.invalidate_budget("本次读取余量超时", at, 60)?;
            }
            return Ok(());
        }
        let db = &self.db.db;
        let (manual, interest, spent, blocked): (bool, bool, bool, i64) = db
            .prepare_cached(
                "SELECT refresh,
            EXISTS(SELECT 1 FROM follows WHERE allowed=1),
            EXISTS(SELECT 1 FROM quota_calls WHERE account=json_extract(book,'$.account')
                AND state IN ('spent','unknown') AND closed<=?),blocked FROM quota_runtime",
            )?
            .query_row([at - SETTLE], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?;
        let settle = spent || (blocked > 0 && blocked <= at);
        if !manual
            && !(settle && at >= self.budget.requested + SETTLE)
            && (!interest || at < self.budget.next)
        {
            return Ok(());
        }
        let Ok(id) = self.request(
            "account/rateLimits/read",
            json!({"excludeResetCreditDetails":true}),
        ) else {
            return self.invalidate_budget("本次未读到套餐余量", at, 60);
        };
        self.budget.pending = Some(id);
        self.budget.epoch = id as i64;
        self.budget.requested = at;
        let mut b = current(&self.db.db)?;
        b.begin(self.budget.epoch, at);
        self.db.db.execute(
            "UPDATE quota_runtime SET book=?,reason='',refresh=0",
            [b.snapshot().to_string()],
        )?;
        Ok(())
    }

    pub(crate) fn budget_event(&mut self, m: &Value) -> Result<bool> {
        if !self.budget.connected {
            return Ok(false);
        }
        let at = now();
        let method = m["method"].as_str();
        if method == Some("account/updated") {
            self.invalidate_budget("账号信息已变化，重新核对中", at, 1)?;
            return Ok(false);
        }
        let full = method.is_none()
            && self.budget.pending.is_some()
            && self.budget.pending == m["id"].as_u64();
        if !full && method != Some("account/rateLimits/updated") {
            return Ok(false);
        }
        if self.budget.epoch == 0 {
            return Ok(true);
        }
        let old = current(&self.db.db)?;
        let mut b = old.clone();
        if full {
            self.budget.pending = None;
            if !b.full(&m["result"], self.budget.epoch, at) {
                self.budget.next = at + 3;
                return Ok(true);
            }
            self.budget.next = if b.conflict {
                at + 2
            } else if b.eligible(at, AGE).is_err() {
                at + 90
            } else {
                b.windows
                    .iter()
                    .map(|w| w.reset)
                    .min()
                    .unwrap_or(at + AGE)
                    .min(at + AGE - 30)
            };
        } else {
            b.update(&m["params"], self.budget.epoch, at);
            if self.budget.pending.take().is_some() || b.eligible(at, AGE).is_err() {
                self.budget.next = at + 5;
            }
        }
        publish_book(&self.db.db, &old, &b, at, full)?;
        self.budget_notice()?;
        Ok(true)
    }
    pub(crate) fn budget_notice(&mut self) -> Result<()> {
        if !self.views.is_empty() {
            let line = json!({"event":"budget","budget":details(&self.db.db)?}).to_string();
            for v in self.views.values_mut().filter(|v| !v.device.is_empty()) {
                v.deliver(line.clone())
            }
        }
        Ok(())
    }
    pub(crate) fn budget_request(&mut self, v: &Value) -> Result<()> {
        if v["op"] == "quota_refresh" {
            if self.model_closed || !self.online {
                self.notify(json!({"event":"notice","text":"尚未连接模型，暂时无法读取余量"}))?;
            } else if self.budget.pending.is_none() && now() - self.budget.requested >= 5 {
                self.db
                    .db
                    .execute("UPDATE quota_runtime SET refresh=1", [])?;
                self.budget.checked = 0;
            }
        } else if !preference(&self.db.db, v)? {
            self.notify(json!({"event":"notice","text":"账号或设置已变化，请核对后重选"}))?;
        }
        self.budget_notice()
    }
}
