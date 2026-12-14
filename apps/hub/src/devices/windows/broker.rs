//! Input leases and worker receipts are per dedicated environment. A single
//! worker request can consume one command. Lost input is never redelivered.
use super::*;

const OFFLINE: u64 = 10;
const FREEZE: u64 = 12;

#[derive(Default)]
pub(super) struct Broker {
    slots: Vec<Slot>,
}
struct Slot {
    worker: String,
    device: String,
    offer: String,
    name: String,
    platform: String,
    kind: Kind,
    instance: String,
    at: Instant,
    session: Option<Session>,
    failed: bool,
}
#[derive(PartialEq, Eq)]
struct Reader {
    actor: String,
    viewer: String,
}
impl Reader {
    fn new(actor: &str, viewer: String) -> Result<Self> {
        ensure!(
            viewer.len() == 32 && viewer.bytes().all(|b| b.is_ascii_hexdigit()),
            STALE
        );
        Ok(Self {
            actor: actor.to_owned(),
            viewer,
        })
    }
}
struct Lease {
    reader: Reader,
    at: Instant,
}
struct Queued {
    operation: Operation,
    expected: Option<String>,
}
struct Flight {
    input: bool,
    at: Instant,
    revision: u64,
}
pub(super) struct Plan {
    pub working: bool,
    pub nonce: String,
    pub reason: String,
    pub action: Option<Operation>,
    pub expected: String,
    pub at: Instant,
}
struct Session {
    id: String,
    holder: Option<Lease>,
    // A disconnected owner must take control again. No other viewers,
    // including models, receive frames during a private lease.
    locked: bool,
    seen: Instant,
    revision: u64,
    issued: u64,
    next: Option<Queued>,
    flight: Option<Flight>,
    image: Option<Frame>,
    hash: String,
    number: u64,
    plan: Option<Plan>,
    note: String,
    fresh: bool,
    count: u64,
    last: Option<i64>,
}
impl Session {
    fn new(reader: Reader, now: Instant) -> Self {
        Self {
            id: new_id(),
            holder: Some(Lease { reader, at: now }),
            locked: true,
            seen: now,
            revision: 1,
            issued: 0,
            next: None,
            flight: None,
            image: None,
            hash: String::new(),
            number: 0,
            plan: None,
            note: String::new(),
            fresh: false,
            count: 0,
            last: None,
        }
    }
    fn mine(&self, r: &Reader) -> bool {
        self.holder.as_ref().is_some_and(|l| l.reader == *r)
    }
    fn pending(&self) -> bool {
        self.next.is_some() || self.flight.as_ref().is_some_and(|f| f.input)
    }
    fn cancel(&mut self) {
        self.plan = None;
        self.next = None;
        self.fresh = false;
        self.revision += 1;
    }
    fn expire(&mut self, now: Instant) {
        if self
            .holder
            .as_ref()
            .is_some_and(|l| now.duration_since(l.at).as_secs() >= FREEZE)
        {
            self.holder = None;
            self.locked = true;
            self.cancel();
            self.note = "上次接管已中断。请重新接管，核对画面。".into();
        }
        if self.plan.as_ref().is_some_and(|p| {
            now.duration_since(p.at).as_secs() > 90
                || now.duration_since(self.seen).as_secs() > FREEZE
        }) {
            self.plan = None;
            self.revision += 1;
            self.note = "上次建议已过期。".into();
        }
    }
    fn screen(&mut self, r: &Reader, known: u64, now: Instant) -> Value {
        self.seen = now;
        let mine = self.mine(r);
        if mine && let Some(l) = self.holder.as_mut() {
            l.at = now
        }
        let private = self.image.as_ref().is_some_and(|f| f.private);
        let hide = !mine && (self.locked || private || !self.fresh);
        let frame = (!hide && (self.number != known || known == 0)).then_some(&self.image);
        let plan = self.plan.as_ref().filter(|_| !hide).map(
            |p| json!({"nonce":p.nonce,"reason":p.reason,"action":p.action,"working":p.working,"matches":p.expected == self.hash}),
        );
        json!({"session":self.id,"revision":self.revision,"frame":frame,
            "number":if hide{0}else{self.number},"hidden":hide,"private":private,
            "mine":mine,"held":self.holder.is_some(),"busy":self.pending(),"fresh":self.fresh,
            "plan":plan,"note":self.note,"count":self.count,"last":self.last})
    }
    fn control(&mut self, reader: Reader, kind: Kind, change: Change, now: Instant) -> Result<()> {
        self.seen = now;
        match change {
            Change::Take => {
                ensure!(
                    self.holder.is_none() && !self.flight.as_ref().is_some_and(|f| f.input),
                    STALE
                );
                self.cancel();
                self.locked = true;
                self.note.clear();
                self.holder = Some(Lease { reader, at: now });
            }
            Change::Give => {
                ensure!(self.mine(&reader) && !self.pending() && self.fresh, STALE);
                ensure!(self.image.as_ref().is_some_and(|f| !f.private), PRIVATE);
                self.cancel();
                self.holder = None;
                self.locked = false;
                self.note.clear();
            }
            Change::Input { operation } => {
                ensure!(self.mine(&reader) && !self.pending() && self.fresh, STALE);
                let frame = self.image.as_ref().ok_or(STALE)?;
                ensure!(
                    valid_input(frame, kind, &operation),
                    Invalid("请核对坐标、按键或公开 HTTPS 网址。")
                );
                self.next = Some(Queued {
                    operation,
                    expected: None,
                });
                self.revision += 1;
                self.note.clear();
            }
            Change::Decline { nonce } => {
                ensure!(self.plan.as_ref().is_some_and(|p| p.nonce == nonce), STALE);
                self.plan = None;
                self.revision += 1;
                self.note = "已跳过，未执行。".into();
            }
            Change::Allow { nonce } => {
                ensure!(!self.pending() && self.fresh && !self.locked, PRIVATE);
                let proposed = self
                    .plan
                    .as_ref()
                    .filter(|p| p.nonce == nonce && p.expected == self.hash)
                    .ok_or(STALE)?;
                let op = proposed.action.as_ref().ok_or(STALE)?;
                let frame = self.image.as_ref().ok_or(STALE)?;
                ensure!(
                    !frame.private
                        && valid_input(frame, kind, op)
                        && !matches!(op, Operation::Power),
                    PRIVATE
                );
                self.next = Some(Queued {
                    operation: op.clone(),
                    expected: Some(self.hash.clone()),
                });
                self.plan = None;
                self.revision += 1;
                self.note.clear();
            }
            Change::End => anyhow::bail!(STALE),
        }
        Ok(())
    }

    fn accept(&mut self, mut receipt: Receipt, kind: Kind) -> Result<()> {
        let step = self.flight.take().ok_or(STALE)?;
        ensure!(
            receipt.session == self.id && receipt.sequence == self.issued && !receipt.failure,
            STALE
        );
        if let Some(mut image) = receipt.frame.take() {
            ensure!(image.valid(kind) && hash(&image) == receipt.hash, STALE);
            if self.hash != receipt.hash {
                self.number += 1;
                // An animation or blinking cursor must not discard a read-only
                // explanation of a frame the user has already shared. Approvals
                // are valid only on the exact image and revision shown.
                if image.private
                    || self.image.as_ref().is_some_and(|old| {
                        old.site != image.site
                            || old.width != image.width
                            || old.height != image.height
                    })
                {
                    if self.plan.take().is_some() {
                        self.revision += 1;
                        self.note = "已切换画面，旧建议已取消。".into();
                    }
                } else if self
                    .plan
                    .as_ref()
                    .is_some_and(|p| p.expected == self.hash || p.expected == receipt.hash)
                {
                    self.revision += 1;
                }
                if self.next.as_ref().is_some_and(|q| q.expected.is_some()) {
                    self.next = None;
                    self.revision += 1;
                    self.note = "画面已变化，已取消操作。".into();
                }
            }
            if !image.note.is_empty() {
                self.note = std::mem::take(&mut image.note)
            }
            self.hash = receipt.hash;
            self.image = Some(image);
        } else {
            ensure!(self.image.is_some() && receipt.hash == self.hash, STALE);
        }
        // A model suggestion also advances the revision, but does not end
        // an existing viewing lease. A takeover explicitly resets freshness.
        self.fresh |= step.revision == self.revision;
        if step.input {
            self.revision += 1;
            if receipt.skipped {
                self.note = "执行前画面发生变化，本次未操作。".into();
            } else {
                self.count += 1;
                self.last = Some(agent_protocol::now_ms());
            }
        }
        Ok(())
    }
    fn issue(&mut self, now: Instant) -> Response {
        if now.duration_since(self.seen).as_secs() > FREEZE {
            self.next = None;
            self.fresh = false;
            return Response::Hold;
        }
        let queued = self.next.take();
        let input = queued.is_some();
        let Queued {
            operation,
            expected,
        } = queued.unwrap_or(Queued {
            operation: Operation::Refresh,
            expected: None,
        });
        self.issued += 1;
        self.flight = Some(Flight {
            input,
            at: now,
            revision: self.revision,
        });
        Response::Work {
            step: Step {
                session: self.id.clone(),
                sequence: self.issued,
                operation,
                expected,
            },
        }
    }
}

impl Broker {
    pub(super) fn begin(
        &mut self,
        actor: &str,
        request: &assist::Suggestion,
        now: Instant,
    ) -> Result<(String, Frame)> {
        let _ = Reader::new(actor, request.viewer.clone())?;
        let slot = self.slot(&request.session)?;
        ensure!(now.duration_since(slot.at).as_secs() < OFFLINE, GONE);
        let s = slot.session.as_mut().ok_or(GONE)?;
        ensure!(
            !s.locked && s.holder.is_none() && !s.pending() && s.fresh && s.plan.is_none(),
            PRIVATE
        );
        ensure!(
            s.revision == request.revision && s.number == request.number,
            STALE
        );
        let image = s
            .image
            .as_ref()
            .filter(|f| !f.private)
            .ok_or(PRIVATE)?
            .clone();
        let nonce = new_id();
        s.plan = Some(Plan {
            working: true,
            nonce: nonce.clone(),
            reason: String::new(),
            action: None,
            expected: s.hash.clone(),
            at: now,
        });
        s.seen = now;
        s.revision += 1;
        s.note.clear();
        Ok((nonce, image))
    }

    pub(super) fn active(&mut self, id: &str, nonce: &str, before_send: bool) -> bool {
        self.expire(Instant::now());
        self.slot(id).is_ok_and(|v| {
            v.at.elapsed().as_secs() < OFFLINE
                && v.session.as_ref().is_some_and(|s| {
                    s.fresh
                        && !s.locked
                        && s.plan.as_ref().is_some_and(|p| {
                            p.working && p.nonce == nonce && (!before_send || p.expected == s.hash)
                        })
                })
        })
    }

    pub(super) fn finish(
        &mut self,
        id: &str,
        nonce: &str,
        reply: Result<(String, Option<Operation>), String>,
    ) {
        if !self.active(id, nonce, false) {
            return;
        }
        let Ok(slot) = self.slot(id) else { return };
        let Some(s) = slot.session.as_mut() else {
            return;
        };
        s.revision += 1;
        match reply {
            Ok((reason, action))
                if action.as_ref().is_none_or(|op| {
                    s.image
                        .as_ref()
                        .is_some_and(|image| !image.private && valid_input(image, slot.kind, op))
                }) =>
            {
                if let Some(p) = &mut s.plan {
                    p.reason = reason;
                    p.action = action;
                    p.working = false;
                    p.at = Instant::now();
                }
            }
            other => {
                s.plan = None;
                s.note = other
                    .err()
                    .unwrap_or_else(|| "建议不适用于当前画面。没有执行任何操作。".into());
            }
        }
    }

    pub fn expire(&mut self, now: Instant) {
        self.slots.retain_mut(|v| {
            if let Some(s) = v.session.as_mut() {
                s.expire(now);
                if s.flight
                    .as_ref()
                    .is_some_and(|f| now.duration_since(f.at).as_secs() > 28)
                {
                    v.session = None;
                    v.failed = true;
                }
            }
            now.duration_since(v.at).as_secs() < 90
        });
    }
    pub fn revoke(&mut self, actor: &str) {
        self.slots.retain_mut(|v| {
            if let Some(s) = &mut v.session {
                if s.holder.as_ref().is_some_and(|l| l.reader.actor == actor) {
                    s.holder = None;
                    s.locked = true;
                }
                s.cancel();
            }
            v.worker != actor
        })
    }
    pub fn available(&self, actor: &str) -> bool {
        self.slots
            .iter()
            .any(|v| v.worker == actor && v.at.elapsed().as_secs() < OFFLINE)
    }
    pub fn remove(&mut self, actor: &str, kind: Kind, instance: &str) {
        self.slots
            .retain(|v| v.worker != actor || v.kind != kind || v.instance != instance)
    }
    pub fn list(&self) -> Value {
        Value::Array(
            self.slots
                .iter()
                .filter(|v| {
                    v.at.elapsed().as_secs() < OFFLINE
                        || v.session.is_some() && v.at.elapsed().as_secs() < 25
                })
                .map(|v| {
                    json!({"offer":v.offer,"device":v.device,"name":v.name,"platform":v.platform,"window":v.kind,
            "session":v.session.as_ref().map(|s| &s.id),"failed":v.failed})
                })
                .collect(),
        )
    }
    pub fn start(
        &mut self,
        actor: &str,
        viewer: String,
        offer: String,
        now: Instant,
    ) -> Result<Value> {
        let reader = Reader::new(actor, viewer)?;
        let slot = self
            .slots
            .iter_mut()
            .find(|v| v.offer == offer && now.duration_since(v.at).as_secs() < OFFLINE)
            .ok_or(GONE)?;
        ensure!(slot.session.is_none(), Invalid("窗口已打开，请直接查看。"));
        let s = Session::new(reader, now);
        let value = json!({"session":s.id});
        slot.session = Some(s);
        slot.failed = false;
        slot.offer = new_id();
        Ok(value)
    }
    fn slot(&mut self, id: &str) -> Result<&mut Slot> {
        self.slots
            .iter_mut()
            .find(|v| v.session.as_ref().is_some_and(|s| s.id == id))
            .ok_or_else(|| GONE.into())
    }
    pub fn leave(&mut self, actor: &str, viewer: String, id: &str) {
        let Ok(reader) = Reader::new(actor, viewer) else {
            return;
        };
        if let Ok(slot) = self.slot(id)
            && let Some(s) = slot.session.as_mut()
            && s.mine(&reader)
        {
            s.holder = None;
            s.locked = true;
            s.cancel();
            s.note = "接管已暂停。请接管后查看。".into();
        }
    }
    pub fn view(
        &mut self,
        actor: &str,
        viewer: String,
        id: &str,
        known: u64,
        now: Instant,
    ) -> Result<Value> {
        let reader = Reader::new(actor, viewer)?;
        let slot = self.slot(id)?;
        let s = slot.session.as_mut().ok_or(GONE)?;
        Ok(s.screen(&reader, known, now))
    }
    pub fn control(
        &mut self,
        actor: &str,
        viewer: String,
        id: &str,
        revision: u64,
        change: Change,
        now: Instant,
    ) -> Result<Value> {
        let reader = Reader::new(actor, viewer)?;
        let slot = self.slot(id)?;
        let s = slot.session.as_mut().ok_or(GONE)?;
        ensure!(s.revision == revision, STALE);
        if matches!(change, Change::End) {
            ensure!(
                (s.mine(&reader) || s.holder.is_none()) && !s.pending(),
                STALE
            );
            slot.session = None;
            slot.offer = new_id();
            return Ok(Value::Null);
        }
        s.control(reader, slot.kind, change, now)?;
        Ok(json!({"revision":s.revision}))
    }
    pub fn heartbeat(
        &mut self,
        actor: String,
        kind: Kind,
        instance: String,
        device: (String, String, String),
        receipt: Option<Receipt>,
        now: Instant,
    ) -> Result<Response> {
        self.slots
            .retain(|v| v.worker != actor || v.kind != kind || v.instance == instance);
        let slot = match self
            .slots
            .iter_mut()
            .find(|v| v.worker == actor && v.kind == kind)
        {
            Some(v) => v,
            None => {
                self.slots.push(Slot {
                    worker: actor,
                    device: device.2,
                    instance,
                    offer: new_id(),
                    kind,
                    name: device.0,
                    platform: device.1,
                    at: now,
                    session: None,
                    failed: false,
                });
                return Ok(Response::Idle);
            }
        };
        slot.at = now;
        slot.name = device.0;
        let Some(s) = &mut slot.session else {
            return Ok(Response::Idle);
        };
        if let Some(receipt) = receipt {
            if receipt.session != s.id {
                return Ok(Response::Idle);
            }
            if s.accept(receipt, kind).is_err() {
                slot.failed = true;
                slot.session = None;
                slot.offer = new_id();
                return Ok(Response::Idle);
            }
        } else if s.flight.is_some() {
            // Missing receipt: never resolve ambiguity by trying an action twice.
            slot.failed = true;
            slot.session = None;
            slot.offer = new_id();
            return Ok(Response::Idle);
        }
        Ok(s.issue(now))
    }
}
