//! Only an account/rateLimits/read result can authorize ordinary usage.
//! Rolling notifications can reduce headroom, never restore it. Times are Unix seconds.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

#[cfg(test)]
mod tests;

const UNKNOWN: &str = "套餐余量待确认";
const INCOMPLETE: &str = "额度窗口不完整，等待重新读取";
const ACCOUNT: &str = "套餐账号待确认";
const SPENDING: &str = "消费限制待确认，暂不使用额外权益";
const DENIED: &str = "套餐暂不允许普通使用";
const STALE: &str = "额度信息已过期，等待重新读取";
const LABELS: [&str; 2] = ["primary", "secondary"];

#[derive(Clone, Debug, Default)]
pub(super) struct Book {
    pub account: String,
    pub windows: Vec<Window>,
    pub observed: i64,
    pub conflict: bool,
    epoch: i64,
    requested: i64,
    pending: bool,
    wait: Option<&'static str>,
}

#[derive(Clone, Debug)]
pub(super) struct Window {
    pub limit: String,
    pub label: String,
    pub minutes: i64,
    pub reset: i64,
    pub used: f64,
    pub observed: i64,
}

fn name(v: &Value) -> Option<&str> {
    v.as_str()
        .filter(|s| !s.is_empty() && s.trim() == *s && !s.contains(char::is_control))
}

fn account(id: &str) -> String {
    Sha256::digest(id.as_bytes())
        .iter()
        .map(|v| format!("{v:02x}"))
        .collect()
}

fn percent(v: &Value) -> Option<f64> {
    v.as_f64().filter(|p| (0.0..=100.0).contains(p))
}

fn restriction(group: &Value, partial: bool) -> Option<&'static str> {
    let spend = &group["spendControlReached"];
    let cap = &group["individualLimit"];
    let permitted = spend.as_bool() == Some(false) || partial && spend.is_null();
    if !permitted || !cap.is_null() && cap["limit"] != "unlimited" {
        // A finite money or credits cap cannot be compared to a percentage-point estimate.
        Some(SPENDING)
    } else if !group["rateLimitReachedType"].is_null() {
        Some(DENIED)
    } else {
        None
    }
}

fn parse(raw: &Value, id: &str, at: i64, now: i64) -> Option<(Vec<Window>, Option<&'static str>)> {
    let mut windows = Vec::new();
    let mut wait = match raw["ordinaryUsageAllowed"].as_bool() {
        Some(true) => None,
        Some(false) => Some(DENIED),
        None => Some(UNKNOWN),
    };
    let mut add = |limit: &str, group: &Value| {
        if limit.is_empty()
            || limit.trim() != limit
            || limit.contains(char::is_control)
            || limit == id
            || !(group["limitId"].is_null() || group["limitId"] == limit)
        {
            return None;
        }
        wait = wait.or_else(|| restriction(group, false));
        let before = windows.len();
        for label in LABELS {
            let w = group.get(label)?;
            if !w.is_null() {
                windows.push(Window {
                    limit: limit.into(),
                    label: label.into(),
                    minutes: w["windowDurationMins"].as_i64().filter(|n| *n > 0)?,
                    reset: w["resetsAt"].as_i64().filter(|n| *n > now)?,
                    used: percent(&w["usedPercent"])?,
                    observed: at,
                });
            }
        }
        (windows.len() > before).then_some(())
    };
    if raw["rateLimitsByLimitId"].is_null() {
        let group = &raw["rateLimits"];
        add(name(&group["limitId"])?, group)?;
    } else {
        for (limit, group) in raw["rateLimitsByLimitId"].as_object()? {
            add(limit, group)?;
        }
    }
    (!windows.is_empty()).then_some((windows, wait))
}

impl Book {
    /// Start a monotonically numbered read, including on reconnect. The preceding
    /// grant is no longer usable even if this read times out.
    pub fn begin(&mut self, epoch: i64, requested: i64) {
        if epoch > self.epoch {
            self.epoch = epoch;
            self.requested = requested;
            self.pending = true;
        }
    }

    /// True means the response belonged to the outstanding request, not that it granted usage.
    pub fn full(&mut self, raw: &Value, epoch: i64, now: i64) -> bool {
        if !self.pending || epoch != self.epoch {
            return false;
        }
        self.pending = false;
        let Some(id) = name(&raw["accountId"]) else {
            self.wait = Some(ACCOUNT);
            return true;
        };
        let key = account(id);
        self.conflict = !self.account.is_empty() && key != self.account;
        if self.conflict {
            self.windows.clear();
            self.observed = 0;
        }
        self.account = key;
        let at = self.requested;
        let crossed = self
            .windows
            .iter()
            .any(|w| w.observed > at || (at < w.reset && w.reset <= now));
        if at <= 0 || at < self.observed || now < at || crossed {
            self.wait = Some(STALE);
            return true;
        }
        let Some((mut windows, wait)) = parse(raw, id, at, now) else {
            self.wait = Some(INCOMPLETE);
            return true;
        };
        for w in &mut windows {
            if let Some(old) = self
                .windows
                .iter()
                .find(|o| o.limit == w.limit && o.label == w.label && o.reset == w.reset)
            {
                w.used = w.used.max(old.used);
            }
        }
        self.wait = wait;
        self.windows = windows;
        // Date evidence from request start. Time in flight cannot make it fresher.
        self.observed = at;
        true
    }

    /// Notifications have no provider sequence number. A conflicting reset,
    /// an unknown bucket, or an event racing a read all require a fresh baseline.
    pub fn update(&mut self, params: &Value, epoch: i64, now: i64) {
        if epoch != self.epoch || epoch == 0 {
            return;
        }
        if !params["accountId"].is_null()
            && name(&params["accountId"]).is_none_or(|id| account(id) != self.account)
        {
            self.conflict = true;
        }
        if self.pending || self.conflict || now < self.observed {
            self.pending = false;
            self.wait = Some(STALE);
            return;
        }
        let patch = &params["rateLimits"];
        if !params["ordinaryUsageAllowed"].is_null() && params["ordinaryUsageAllowed"] != true {
            self.wait = Some(DENIED);
        }
        self.wait = self.wait.or_else(|| restriction(patch, true));
        if self.merge(patch, now).is_none() {
            self.wait = Some(INCOMPLETE);
        }
    }

    fn merge(&mut self, patch: &Value, now: i64) -> Option<()> {
        let limit = name(&patch["limitId"])?;
        if !self.windows.iter().any(|w| w.limit == limit) {
            return None;
        }
        for label in LABELS {
            let delta = &patch[label];
            if delta.is_null() {
                continue;
            }
            let w = self
                .windows
                .iter_mut()
                .find(|w| w.limit == limit && w.label == label)?;
            if !delta.is_object()
                || now >= w.reset
                || !delta["resetsAt"].is_null() && delta["resetsAt"] != w.reset
                || !delta["windowDurationMins"].is_null()
                    && delta["windowDurationMins"] != w.minutes
            {
                return None;
            }
            if !delta["usedPercent"].is_null() {
                let used = percent(&delta["usedPercent"])?;
                if used > w.used {
                    w.used = used;
                    w.observed = w.observed.max(now);
                }
            }
        }
        Some(())
    }

    pub fn eligible(&self, now: i64, max_age: i64) -> Result<(), &'static str> {
        if self.conflict {
            return Err("套餐账号已变化，等待重新确认");
        }
        if self.pending {
            return Err("正在确认套餐余量");
        }
        if let Some(reason) = self.wait {
            return Err(reason);
        }
        if self.account.is_empty() || self.windows.is_empty() || self.observed <= 0 {
            return Err(UNKNOWN);
        }
        if max_age <= 0 || now < self.observed || now.saturating_sub(self.observed) > max_age {
            return Err(STALE);
        }
        for w in &self.windows {
            if now < w.observed || now >= w.reset {
                return Err(STALE);
            }
            if w.used >= 100.0 {
                return Err("套餐额度已用完，等待确认恢复");
            }
        }
        Ok(())
    }

    pub fn snapshot(&self) -> Value {
        let windows = self
            .windows
            .iter()
            .map(|w| {
                json!({
                    "limit":w.limit,"label":w.label,"minutes":w.minutes,
                    "reset":w.reset,"used":w.used,"observed":w.observed
                })
            })
            .collect::<Vec<_>>();
        json!({"account":self.account,"windows":windows,"observed":self.observed,"conflict":self.conflict,
            "epoch":self.epoch,"requested":self.requested,"pending":self.pending,"wait":self.wait})
    }

    pub fn load(saved: &Value) -> Self {
        Self::restore(saved).unwrap_or_default()
    }

    fn restore(saved: &Value) -> Option<Self> {
        let account = saved["account"].as_str()?;
        let hashed = account.len() == 64 && account.bytes().all(|c| c.is_ascii_hexdigit());
        if !account.is_empty() && !hashed {
            return None;
        }
        let observed = saved["observed"].as_i64().filter(|n| *n >= 0)?;
        let mut windows = Vec::<Window>::new();
        for row in saved["windows"].as_array()? {
            let limit = name(&row["limit"])?;
            let label = name(&row["label"])?;
            if !LABELS.contains(&label)
                || windows.iter().any(|w| w.limit == limit && w.label == label)
            {
                return None;
            }
            let at = row["observed"].as_i64().filter(|n| *n >= observed)?;
            windows.push(Window {
                limit: limit.into(),
                label: label.into(),
                minutes: row["minutes"].as_i64().filter(|n| *n > 0)?,
                reset: row["reset"].as_i64().filter(|n| *n > at)?,
                used: percent(&row["used"])?,
                observed: at,
            });
        }
        let wait = match saved.get("wait")? {
            Value::Null => None,
            value => Some(
                [UNKNOWN, INCOMPLETE, ACCOUNT, SPENDING, DENIED, STALE]
                    .into_iter()
                    .find(|reason| value.as_str() == Some(*reason))?,
            ),
        };
        Some(Self {
            account: account.into(),
            windows,
            observed,
            conflict: saved["conflict"].as_bool()?,
            epoch: saved["epoch"].as_i64().filter(|n| *n > 0)?,
            requested: saved["requested"].as_i64().filter(|n| *n > 0)?,
            pending: saved["pending"].as_bool()?,
            wait,
        })
    }
}
