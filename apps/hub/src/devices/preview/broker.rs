//! One ephemeral preview per personal workspace. Each offer is tied to the
//! authenticated device and its current process, each start to a one-time
//! review of the exact source. Never store an input command for reconnection.
use super::{Receipt, Request, Work};
use agent_domain::Invalid;
use agent_protocol::{
    new_id,
    preview::{Action, Frame},
};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

const EXPIRED: Invalid = Invalid("预览已断开或结束。请重新打开，不会重放操作。");
const STALE: Invalid = Invalid("预览状态已变化。请查看最新画面后再试。");
const MISSING: Invalid = Invalid("电脑已断开或设置有变动。请刷新后再选择。");
const LEASE: Duration = Duration::from_secs(8);
const IDLE: Duration = Duration::from_secs(45);
const MAX_AGE: Duration = Duration::from_secs(600);
const START_WAIT: Duration = Duration::from_secs(18);
const CONTACT: Duration = Duration::from_secs(7);

struct Offer {
    instance: String,
    code: String,
    name: String,
    platform: String,
    at: Instant,
}
struct Consent {
    caller: String,
    key: String,
    at: Instant,
    choices: Vec<String>,
}
struct Lease {
    caller: String,
    viewer: String,
    at: Instant,
}
struct Flight {
    seq: u64,
    update: bool,
    at: Instant,
}
struct Session {
    id: String,
    title: String,
    key: String,
    owner: String,
    actor: String,
    instance: String,
    name: String,
    created: Instant,
    seen: Instant,
    lease: Option<Lease>,
    revision: u64,
    next: Option<Action>,
    flight: Option<Flight>,
    serial: u64,
    frame: Option<Frame>,
    frame_number: u64,
}
impl Session {
    fn timed_out(&self, now: Instant) -> bool {
        now.duration_since(self.created) > MAX_AGE
            || now.duration_since(self.seen) > IDLE
            || self.flight.as_ref().is_some_and(|f| {
                now.duration_since(f.at)
                    > if self.frame.is_none() {
                        START_WAIT
                    } else {
                        CONTACT
                    }
            })
    }
    fn busy(&self) -> bool {
        self.next.is_some() || self.flight.as_ref().is_some_and(|f| f.update)
    }
    fn holds(&self, caller: &str, viewer: &str) -> bool {
        self.lease
            .as_ref()
            .is_some_and(|l| l.caller == caller && l.viewer == viewer)
    }
    fn release(&mut self) {
        if self.lease.take().is_some() {
            // Discard queued input on loss of control. In-flight input may
            // already have happened. Require a new snapshot before takeover.
            self.next = Some(Action::Watch);
            self.revision += 1;
        }
    }
    fn view(&mut self, caller: &str, viewer: &str, known: u64, now: Instant) -> Value {
        self.seen = now;
        let mine = self.holds(caller, viewer);
        if mine && let Some(lease) = &mut self.lease {
            lease.at = now
        }
        let frame = self.frame.as_ref().filter(|_| known != self.frame_number);
        json!({"id":self.id,"revision":self.revision,"name":self.name,"title":self.title,
            "mine":mine,"held":self.lease.is_some(),"busy":self.busy(),"frame":frame,
            "number":self.frame_number})
    }
    fn acknowledge(&mut self, receipt: Receipt) -> bool {
        let Some(flight) = self.flight.take() else {
            return false;
        };
        if receipt.id != self.id || receipt.seq != flight.seq || receipt.failed {
            return false;
        }
        if let Some(frame) = receipt.frame {
            if !frame.valid() {
                return false;
            }
            self.frame = Some(frame);
            self.frame_number = flight.seq;
        }
        if flight.update {
            self.revision += 1;
        }
        self.frame.is_some()
    }
    fn issue(&mut self, now: Instant) -> Work {
        let update = self.next.is_some();
        let action = self.next.take().unwrap_or(Action::Watch);
        self.serial += 1;
        self.flight = Some(Flight {
            seq: self.serial,
            update,
            at: now,
        });
        Work {
            id: self.id.clone(),
            seq: self.serial,
            action,
        }
    }
}

#[derive(Default)]
pub(super) struct Broker {
    retired: HashMap<String, (String, Instant)>,
    offers: HashMap<String, Offer>,
    reviewed: HashMap<String, Consent>,
    session: Option<Session>,
}
impl Broker {
    pub(super) fn available(&self, id: &str) -> bool {
        self.offers
            .get(id)
            .is_some_and(|o| o.at.elapsed() < CONTACT)
    }

    pub(super) fn retire(&mut self, actor: &str, instance: String, now: Instant) {
        if self
            .offers
            .get(actor)
            .is_some_and(|o| o.instance == instance)
        {
            self.offers.remove(actor);
        }
        if self
            .session
            .as_ref()
            .is_some_and(|s| s.actor == actor && s.instance == instance)
        {
            self.session = None;
        }
        self.retired.insert(actor.to_owned(), (instance, now));
    }
    pub(super) fn revoke(&mut self, actor: &str) {
        self.retired.remove(actor);
        self.offers.remove(actor);
        self.reviewed.retain(|_, r| r.caller != actor);
        if let Some(session) = &mut self.session {
            if session.actor == actor || session.owner == actor {
                self.session = None;
            } else if session.lease.as_ref().is_some_and(|l| l.caller == actor) {
                session.release();
            }
        }
    }
    pub(super) fn expire(&mut self, now: Instant) {
        self.retired
            .retain(|_, (_, at)| now.duration_since(*at) < Duration::from_secs(30));
        self.reviewed
            .retain(|_, r| now.duration_since(r.at) < Duration::from_secs(120));
        self.offers
            .retain(|_, o| now.duration_since(o.at) < CONTACT);
        if let Some(session) = &mut self.session {
            let waiting = session.flight.is_none() && !self.offers.contains_key(&session.actor);
            if session.timed_out(now) || waiting {
                self.session = None;
            } else if session
                .lease
                .as_ref()
                .is_some_and(|l| now.duration_since(l.at) >= LEASE)
            {
                session.release()
            }
        }
    }
    fn session(&mut self, id: &str) -> Result<&mut Session> {
        self.session
            .as_mut()
            .filter(|s| s.id == id)
            .ok_or_else(|| EXPIRED.into())
    }
    pub(super) fn report(
        &mut self,
        actor: &str,
        device: (String, String),
        instance: String,
        receipt: Option<Receipt>,
        now: Instant,
    ) -> Result<Value> {
        ensure!(
            instance.len() == 36 && instance.bytes().all(|c| c == b'-' || c.is_ascii_hexdigit()),
            MISSING
        );
        ensure!(
            !self
                .retired
                .get(actor)
                .is_some_and(|(old, _)| old == &instance),
            MISSING
        );
        if self
            .offers
            .get(actor)
            .is_some_and(|o| o.instance != instance)
        {
            self.offers.remove(actor);
        }
        let offer = self
            .offers
            .entry(actor.to_owned())
            .or_insert_with(|| Offer {
                instance: instance.clone(),
                code: new_id(),
                name: device.0,
                platform: device.1,
                at: now,
            });
        offer.at = now;
        let Some(s) = self.session.as_mut().filter(|s| s.actor == actor) else {
            return Ok(Value::Null);
        };
        if s.instance != instance {
            self.session = None;
            return Ok(Value::Null);
        }
        if let Some(r) = receipt {
            // A late frame for another session can never start the next one.
            if r.id != s.id {
                return Ok(Value::Null);
            }
            if !s.acknowledge(r) {
                self.session = None;
                return Ok(Value::Null);
            }
        } else if s.flight.is_some() {
            // We expected a receipt. The request or reply might have been
            // lost. Invalidate the session instead of issuing the input again.
            self.session = None;
            return Ok(Value::Null);
        }
        Ok(serde_json::to_value(s.issue(now))?)
    }
    pub(super) fn options(
        &mut self,
        caller: &str,
        title: String,
        key: String,
        now: Instant,
    ) -> Value {
        if let Some(s) = &self.session {
            if s.key == key {
                return json!({"active":s.id});
            }
            return json!({"other":{"id":s.id,"title":s.title,"name":s.name}});
        }
        let mut targets = self
            .offers
            .values()
            .map(|o| json!({"code":o.code,"name":o.name,"platform":o.platform}))
            .collect::<Vec<_>>();
        targets.sort_by_key(|d| (d["name"].to_string(), d["code"].to_string()));
        let ticket = new_id();
        if self.reviewed.len() >= 64
            && let Some(old) = self
                .reviewed
                .iter()
                .min_by_key(|(_, c)| c.at)
                .map(|(k, _)| k.clone())
        {
            self.reviewed.remove(&old);
        }
        self.reviewed.insert(
            ticket.clone(),
            Consent {
                caller: caller.to_owned(),
                key,
                at: now,
                choices: self.offers.values().map(|o| o.code.clone()).collect(),
            },
        );
        json!({"title":title,"ticket":ticket,"targets":targets})
    }
    pub(super) fn begin(
        &mut self,
        caller: &str,
        review: (&str, &str),
        source: (String, String, agent_protocol::preview::Page),
        now: Instant,
    ) -> Result<Value> {
        let (ticket, code) = review;
        let (title, key, page) = source;
        let consent = self.reviewed.remove(ticket).ok_or(MISSING)?;
        ensure!(
            self.session.is_none()
                && consent.caller == caller
                && consent.key == key
                && consent.choices.iter().any(|t| t == code),
            MISSING
        );
        let (actor, offer) = self
            .offers
            .iter()
            .find(|(_, o)| o.code == code)
            .ok_or(MISSING)?;
        let id = new_id();
        self.session = Some(Session {
            id: id.clone(),
            title,
            key,
            owner: caller.to_owned(),
            actor: actor.clone(),
            instance: offer.instance.clone(),
            name: offer.name.clone(),
            created: now,
            seen: now,
            lease: None,
            revision: 1,
            next: Some(Action::Start { page }),
            flight: None,
            serial: 0,
            frame: None,
            frame_number: 0,
        });
        self.reviewed.clear();
        Ok(json!({"active":id}))
    }

    pub(super) fn control(&mut self, caller: &str, input: Request, now: Instant) -> Result<Value> {
        use super::Change;
        match input {
            Request::View { id, viewer, known } => {
                ensure!(viewer.len() >= 16 && viewer.len() <= 64, STALE);
                Ok(self.session(&id)?.view(caller, &viewer, known, now))
            }
            Request::Leave { id, viewer } => {
                let s = self.session(&id)?;
                if s.holds(caller, &viewer) {
                    s.release()
                }
                Ok(Value::Null)
            }
            Request::End { id } => {
                self.session(&id)?;
                self.session = None;
                Ok(Value::Null)
            }
            Request::Control {
                id,
                viewer,
                revision,
                change,
            } => {
                let s = self.session(&id)?;
                ensure!(
                    viewer.len() >= 16 && viewer.len() <= 64 && revision == s.revision,
                    STALE
                );
                match change {
                    Change::Take => {
                        ensure!(s.lease.is_none() && !s.busy() && s.frame.is_some(), STALE);
                        s.lease = Some(Lease {
                            caller: caller.to_owned(),
                            viewer: viewer.clone(),
                            at: now,
                        });
                        s.revision += 1;
                    }
                    Change::Give => {
                        ensure!(s.holds(caller, &viewer), STALE);
                        s.release()
                    }
                    Change::Input { operation } => {
                        ensure!(
                            s.holds(caller, &viewer)
                                && !s.busy()
                                && s.frame.as_ref().is_some_and(|f| f.accepts(&operation)),
                            STALE
                        );
                        s.next = Some(operation);
                        s.revision += 1;
                    }
                }
                Ok(s.view(caller, &viewer, 0, now))
            }
            _ => bail!(STALE),
        }
    }
}
