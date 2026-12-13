//! Count real model calls, including coordination. Model text cannot grant
//! extra calls, time, a different service or access to a device.
use crate::{Invalid, Result};
use agent_protocol::goals::{Goal, Limits, Progress, Role, State, Step, StepState};
use agent_protocol::{Choice, Service, goals::Worker};
use serde_json::Value;
use std::collections::BTreeSet;

pub const MAX_TOTAL: u8 = 40;
pub const MAX_GROUP: usize = 3;
pub const PART_SIZE: usize = 3200;
pub const TIMEOUT: &str = "已到本轮时限。保留已完成的结果，确认后才能继续。";
pub const REPEAT: &str = "重复了已经完成的工作，没有新的依据，已暂停。";
pub const BUDGET: &str = "剩余调用次数不足，已保留进度。";
pub const NO_PLAN: &str = "模型没有给出可用的回答或下一步，已暂停。";
pub const RESTART: &str = "主服务曾中断。在途调用可能已计费，未自动重发。";
pub const STALE: Invalid = Invalid("这项工作的要求或状态已变化，请查看最新进度。");

pub fn contributor(
    service: &Service,
    primary: &Choice,
    selected: Option<&Worker>,
    with_images: bool,
) -> Result<Choice> {
    let Some(worker) = selected else {
        return Ok(primary.clone());
    };
    if worker.service != primary.service || service.id != worker.service {
        return Err(Invalid("分工模型必须来自本次对话的同一服务，请重新选择。"));
    }
    let model = service
        .models
        .iter()
        .find(|model| model.id == worker.model)
        .ok_or(Invalid("分工模型不可用，请在持续推进里重新选择。"))?;
    if with_images && !model.images {
        return Err(Invalid("本条带有图片，请为分工选择能看图的模型。"));
    }
    // A different model has its own default effort. Never copy incompatible
    // thinking settings, enabled search tools, or independent source IDs.
    Ok(Choice {
        service: worker.service.clone(),
        model: worker.model.clone(),
        ..Choice::default()
    })
}

pub fn validate(limits: Limits) -> Result<()> {
    if !matches!(limits.calls, 3 | 6 | 10 | 16) || !matches!(limits.minutes, 5 | 15 | 30 | 60) {
        return Err(Invalid("请重新选择本轮的调用上限和时间。"));
    }
    Ok(())
}
pub fn begin(limits: Limits, now: i64, sources: usize) -> Result<Progress> {
    validate(limits)?;
    Ok(Progress {
        worker: None,
        revision: 1,
        state: State::Working,
        label: if sources > 0 {
            "正在查找资料"
        } else {
            "正在安排工作"
        }
        .into(),
        used: 0,
        limits,
        deadline: now + i64::from(limits.minutes) * 60_000,
        changed: now,
        latest_guidance: String::new(),
        sources,
    })
}
pub fn reserve(p: &Progress, count: usize, now: i64) -> std::result::Result<(), &'static str> {
    if now >= p.deadline {
        return Err(TIMEOUT);
    }
    let left = p.limits.calls.saturating_sub(p.used);
    if count == 0 || count > MAX_GROUP || count > left as usize {
        return Err(BUDGET);
    }
    Ok(())
}
pub fn extend(p: &mut Progress, extra: u8, now: i64) -> Result<()> {
    if !matches!(extra, 0 | 3 | 6 | 10) || p.limits.calls.saturating_add(extra) > MAX_TOTAL {
        return Err(Invalid("本条消息最多累计调用 40 次。"));
    }
    if p.used >= p.limits.calls && extra == 0 {
        return Err(Invalid("已到调用上限，请选择是否增加次数。"));
    }
    p.limits.calls += extra;
    p.deadline = now + i64::from(p.limits.minutes) * 60_000;
    Ok(())
}
pub fn clip(text: &str, n: usize) -> String {
    if text.chars().nth(n).is_none() {
        return text.trim().into();
    }
    let mut short = text.chars().take(n.saturating_sub(1)).collect::<String>();
    short.push('…');
    short
}
fn canonical(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}
#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    Answer(String),
    Ask(String),
    Divide(Vec<String>),
    Blocked(&'static str),
}

/// Device proposals go through the separate typed tool adapter.
pub fn next(s: &str, goal: &Goal) -> Next {
    let raw = s.trim();
    if raw.is_empty() {
        return Next::Blocked(NO_PLAN);
    }
    let candidate = raw
        .strip_prefix("```json")
        .or_else(|| raw.strip_prefix("```"))
        .and_then(|s| s.strip_suffix("```"))
        .unwrap_or(raw)
        .trim();
    let Ok(value) = serde_json::from_str::<Value>(candidate) else {
        if candidate.starts_with('{') && candidate.contains("\"action\"") {
            return Next::Blocked(NO_PLAN);
        }
        return Next::Answer(raw.into());
    };
    let Some(action) = value.get("action") else {
        return Next::Answer(raw.into());
    };
    let text = |key: &str| {
        value[key]
            .as_str()
            .map(str::trim)
            .filter(|answer| !answer.is_empty())
    };
    match action.as_str() {
        Some("done") => text("answer").map_or(Next::Blocked(NO_PLAN), |a| Next::Answer(a.into())),
        Some("ask") => text("question").map_or(Next::Blocked(NO_PLAN), |q| Next::Ask(clip(q, 420))),
        Some("divide") => {
            let Some(jobs) = value["jobs"].as_array() else {
                return Next::Blocked(NO_PLAN);
            };
            if jobs.is_empty() || jobs.len() > MAX_GROUP {
                return Next::Blocked(NO_PLAN);
            }
            let mut todo = vec![];
            let mut seen = BTreeSet::new();
            let last = goal.guidance.last().map_or(1, |g| g.revision);
            for job in jobs {
                let Some(job) = job.as_str().map(str::trim) else {
                    return Next::Blocked(NO_PLAN);
                };
                let key = canonical(job);
                if key.is_empty() || job.chars().count() > 350 {
                    return Next::Blocked(NO_PLAN);
                }
                if !seen.insert(key.clone()) {
                    continue;
                }
                if goal.steps.iter().any(|s| {
                    s.role == Role::Contributor
                        && s.revision >= last
                        && s.state == StepState::Returned
                        && canonical(&s.title) == key
                }) {
                    continue;
                }
                todo.push(job.to_owned());
            }
            if todo.is_empty() {
                Next::Blocked(REPEAT)
            } else {
                Next::Divide(todo)
            }
        }
        _ => Next::Blocked(NO_PLAN),
    }
}
pub fn stalled(goal: &Goal, from: usize) -> bool {
    let last = goal.guidance.last().map_or(1, |g| g.revision);
    let reports = |s: &&Step| {
        s.role == Role::Contributor && s.state == StepState::Returned && s.revision >= last
    };
    let previous = goal.steps[..from]
        .iter()
        .filter(reports)
        .map(|s| canonical(&s.result))
        .collect::<BTreeSet<_>>();
    let new = goal.steps[from..]
        .iter()
        .filter(reports)
        .map(|s| canonical(&s.result))
        .collect::<Vec<_>>();
    !new.is_empty() && new.iter().all(|r| previous.contains(r))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn contributor_checks_attachments_and_does_not_copy_incompatible_tools() {
        use agent_protocol::{Api, Model, WebMode};
        let main = Choice {
            service: "one".into(),
            model: "lead".into(),
            web: WebMode::Multiple,
            effort: "high".into(),
            sources: vec!["research".into()],
        };
        let mut service = Service {
            id: main.service.clone(),
            endpoint: "http://127.0.0.1:8090".into(),
            name: "localhost".into(),
            api: Api::Chat,
            models: vec![Model {
                id: "helper".into(),
                ..Model::default()
            }],
            has_key: false,
        };
        let helper = Worker {
            service: main.service.clone(),
            model: "helper".into(),
        };
        assert_eq!(contributor(&service, &main, None, false).unwrap(), main);
        assert!(contributor(&service, &main, Some(&helper), true).is_err());
        service.models[0].images = true;
        let active = contributor(&service, &main, Some(&helper), true).unwrap();
        assert_eq!(
            active,
            Choice {
                service: helper.service.clone(),
                model: helper.model.clone(),
                ..Choice::default()
            }
        );
        service.id = "another".into();
        assert!(contributor(&service, &main, Some(&helper), false).is_err());
    }

    fn goal() -> Goal {
        Goal {
            title: "规划".into(),
            progress: begin(
                Limits {
                    calls: 6,
                    minutes: 5,
                },
                100,
                0,
            )
            .unwrap(),
            guidance: vec![],
            steps: vec![],
        }
    }
    #[test]
    fn devices_and_extra_turns_are_not_controlled_by_model_text() {
        let g = goal();
        assert_eq!(
            next(r#"{"action":"run","code":"ignored"}"#, &g),
            Next::Blocked(NO_PLAN)
        );
        assert_eq!(
            next(r#"{"action":"extend","calls":20}"#, &g),
            Next::Blocked(NO_PLAN)
        );
        assert_eq!(
            next(
                r#"{"action":"divide","jobs":["核对时间","核对费用","核对时间。"]}"#,
                &g
            ),
            Next::Divide(vec!["核对时间".into(), "核对费用".into()])
        );
        assert_eq!(
            next("一段普通回答", &g),
            Next::Answer("一段普通回答".into())
        );
        assert_eq!(
            next(
                "```json\n{\"action\":\"done\",\"answer\":\"完成\"}\n```",
                &g
            ),
            Next::Answer("完成".into())
        );
    }
    #[test]
    fn enforce_aggregate_reservation_and_elapsed_time() {
        let mut p = goal().progress;
        p.used = 5;
        assert_eq!(reserve(&p, 2, 999), Err(BUDGET));
        assert_eq!(reserve(&p, 1, 300_100), Err(TIMEOUT));
        p.used = 6;
        assert!(extend(&mut p, 0, 500_000).is_err());
        assert!(extend(&mut p, 3, 500_000).is_ok());
        assert_eq!(p.used, 6);
        assert_eq!(p.limits.calls, 9);
        assert!(reserve(&p, 3, 500_001).is_ok());
    }
}
