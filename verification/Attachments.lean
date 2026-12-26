/- A projection onto one never-reused asset id and one connection.
   An input atom represents a complete chunk. The first component of each
   pair is ghost provenance, not a device credential stored in a backup. -/
import Init

namespace Attachments

structure Key where
  asset : Nat
  room : Nat
  owner : Nat
  expected : List Nat

structure Ticket where
  asset : Nat
  room : Nat
  device : Nat
  epoch : Nat

inductive Phase where
  | loading | draft | queued | sent | gone
  deriving DecidableEq

structure State where
  phase : Phase
  parts : List (Nat × Nat)
  epoch : Nat
  peer : Option Nat
  enabled : Bool

def initial (k : Key) : State := ⟨.loading, [], 0, some k.owner, true⟩

abbrev Current (k : Key) (s : State) (t : Ticket) : Prop :=
  t.asset = k.asset ∧ t.room = k.room ∧ t.epoch = s.epoch ∧
  s.peer = some t.device ∧ s.enabled = true

abbrev MayRead (k : Key) (s : State) (t : Ticket) : Prop :=
  Current k s t ∧ (s.phase = .sent ∨ (s.phase = .draft ∧ t.device = k.owner))

abbrev Writable (k : Key) (s : State) (t : Ticket) : Prop :=
  Current k s t ∧ t.device = k.owner ∧ s.phase = .loading

abbrev Accepts (k : Key) (s : State) (t : Ticket) (offset : Nat) : Prop :=
  Writable k s t ∧ offset = s.parts.length

abbrev Durable (s : State) : Prop := s.phase = .queued ∨ s.phase = .sent

def erase (s : State) : State := { s with phase := .gone, parts := [] }

def disconnect (s : State) : State := { s with peer := none, epoch := s.epoch + 1 }

def disable (s : State) : State := { disconnect s with enabled := false }

/-- Restore the sanitized copy of the current cut. Backups made earlier
    are independent. A fresh pairing is outside this connection's lifetime. -/
def copy (s : State) : State :=
  if Durable s then disable s else disable (erase s)

inductive Event where
  | chunk (t : Ticket) (offset data : Nat)
  | commit (t : Ticket)
  | send (t : Ticket) (queue : Bool)
  | purge
  | drop
  | reconnect (authenticated : Nat)
  | revoke
  | restore

def step (k : Key) (s : State) : Event → State
  | .chunk t n b =>
    if Accepts k s t n then { s with parts := s.parts ++ [(t.device, b)] } else s
  | .commit t =>
    if Writable k s t ∧ s.parts.map Prod.snd = k.expected then
      { s with phase := .draft }
    else s
  | .send t queue =>
    if MayRead k s t ∧ s.phase = .draft then
      { s with phase := if queue then .queued else .sent }
    else s
  | .purge => erase s
  | .drop => disconnect s
  | .reconnect d =>
    if s.enabled then { s with peer := some d, epoch := s.epoch + 1 } else s
  | .revoke => disable s
  | .restore => copy s

def run (k : Key) (s : State) (es : List Event) := es.foldl (step k) s

/-- Closed over every finite trace, including invalid inputs and retries. -/
def Valid (k : Key) (s : State) : Prop :=
  (∀ p ∈ s.parts, p.1 = k.owner) ∧
  (s.phase = .gone → s.parts = []) ∧
  (s.phase = .draft ∨ Durable s → s.parts.map Prod.snd = k.expected) ∧
  (s.enabled = false → s.peer = none)

theorem validStep (k : Key) (s : State) (e : Event) (ok : Valid k s) :
    Valid k (step k s e) := by
  obtain ⟨owner, gone, complete, disabled⟩ := ok
  cases e with
  | chunk t n b =>
    simp only [step]
    split
    · next h =>
      refine ⟨?_, ?_, ?_, disabled⟩
      · intro p hp
        simp only [List.mem_append, List.mem_singleton] at hp
        rcases hp with old | rfl
        · exact owner _ old
        · exact h.1.2.1
      · simp [h.1.2.2]
      · simp [Durable, h.1.2.2]
    · exact ⟨owner, gone, complete, disabled⟩
  | commit t =>
    simp only [step]
    split
    · next h => exact ⟨owner, by simp, fun _ => h.2, disabled⟩
    · exact ⟨owner, gone, complete, disabled⟩
  | send t q =>
    simp only [step]
    split
    · next h =>
      exact ⟨owner, by cases q <;> simp, fun _ => complete (.inl h.2), disabled⟩
    · exact ⟨owner, gone, complete, disabled⟩
  | purge => exact ⟨by simp [step, erase], fun _ => rfl, by simp [step, Durable, erase], disabled⟩
  | drop => exact ⟨owner, gone, complete, fun _ => rfl⟩
  | revoke => exact ⟨owner, gone, complete, fun _ => rfl⟩
  | reconnect d =>
    simp only [step]
    split
    · next h => exact ⟨owner, gone, complete, by simp [h]⟩
    · exact ⟨owner, gone, complete, disabled⟩
  | restore =>
    simp only [step, copy]
    split
    · exact ⟨owner, gone, complete, fun _ => rfl⟩
    · simp [Valid, Durable, disable, disconnect, erase]

private theorem invariant (k : Key) (P : State → Prop)
    (preserve : ∀ s e, P s → P (step k s e)) (es : List Event) (s : State) (h : P s) :
    P (run k s es) := by
  induction es generalizing s with
  | nil => exact h
  | cons e es ih => exact ih _ (preserve s e h)

theorem allTraces (k : Key) (es : List Event) : Valid k (run k (initial k) es) :=
  invariant k (Valid k) (validStep k) es _ (by simp [Valid, initial, Durable])

theorem purgeFinal (k : Key) (s : State) (es : List Event) :
    let out := run k (step k s .purge) es
    out.phase = .gone ∧ out.parts = [] := by
  apply invariant k (fun x => x.phase = .gone ∧ x.parts = []) _ es (erase s) ⟨rfl, rfl⟩
  intro x e h
  cases e <;>
    simp [step, copy, disable, disconnect, erase, Accepts, Writable, MayRead, Durable, h.1, h.2]
  split <;> simp [h.1, h.2]

theorem rejectLate (k : Key) (s : State) (t : Ticket) (n b : Nat)
    (h : s.phase = .gone) :
    ¬ Accepts k s t n ∧ step k s (.chunk t n b) = s ∧ ¬ MayRead k s t := by
  simp [step, Accepts, Writable, MayRead, h]

theorem privateDraft (k : Key) (s : State) (t : Ticket)
    (h : s.phase = .draft) (read : MayRead k s t) : t.device = k.owner := by
  simpa [h] using read.2

theorem oldTicket (k : Key) (s : State) (t : Ticket) (d : Nat) (h : Current k s t) :
    let next := step k (step k s .drop) (.reconnect d)
    ¬ Current k next t ∧ ¬ MayRead k next t ∧ ¬ Writable k next t := by
  have diff : s.epoch ≠ s.epoch + 1 + 1 := by omega
  simp [step, disconnect, h.2.2.2.2, Current, MayRead, Writable, h.2.2.1, diff]

private theorem disabledTrace (k : Key) (s : State) (es : List Event)
    (off : s.enabled = false) : (run k s es).enabled = false := by
  apply invariant k (fun x => x.enabled = false) _ es s off
  intro x e h
  cases e <;> simp [step, copy, disable, disconnect, erase, h] <;> split <;> simp [h]

theorem revokedStaysClosed (k : Key) (s : State) (es : List Event) :
    (run k (step k s .revoke) es).enabled = false :=
  disabledTrace k _ es rfl

theorem rejectWrongSession (k : Key) (s : State) (t : Ticket) (n b : Nat)
    (bad : ¬ Current k s t) :
    ¬ MayRead k s t ∧ step k s (.chunk t n b) = s ∧ step k s (.commit t) = s ∧
    ∀ q, step k s (.send t q) = s := by
  simp [step, Accepts, Writable, MayRead, bad]

theorem copyPolicy (s : State) :
    (copy s).enabled = false ∧ (copy s).peer = none ∧
    (Durable s → (copy s).parts = s.parts ∧ (copy s).phase = s.phase) ∧
    (¬ Durable s → (copy s).parts = [] ∧ (copy s).phase = .gone) := by
  by_cases h : Durable s <;> simp [copy, h, disable, disconnect, erase]

theorem restoreNoAuthority (k : Key) (s : State) (es : List Event) (t : Ticket) :
    let out := run k (step k s .restore) es
    ¬ Current k out t ∧ ¬ MayRead k out t ∧ ¬ Writable k out t := by
  have off := disabledTrace k (step k s .restore) es (copyPolicy s).1
  simp [Current, MayRead, Writable, off]

theorem liveUpload (k : Key) (s : State) (t : Ticket) (n b : Nat) (ok : Accepts k s t n) :
    (step k s (.chunk t n b)).parts = s.parts ++ [(k.owner, b)] := by
  simp only [step, if_pos ok, ok.1.2.1]

end Attachments
