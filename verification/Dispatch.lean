/- One turn, starting before its first calculation. A key is the service's
   logical request identifier, not a network message number. We count one
   admission at most per key. Only admitted remote jobs enter this projection.
   A commit is an already checked successful result at the main service. -/
namespace Dispatch

structure State where
  admitted : List Nat := []
  lost : List Nat := []
  confirmed : List Nat := []
  deriving DecidableEq

inductive Event where
  | submit (key : Nat)
  | lose (key : Nat)
  | commit (key : Nat)
  | sent (key : Nat)  -- executor-side observation alone
  | reconnect
  | reply
  deriving DecidableEq

abbrev Pending (s : State) (k : Nat) : Prop :=
  k ∈ s.admitted ∧ k ∉ s.lost ∧ k ∉ s.confirmed

def step (s : State) : Event → State
  | .submit k =>
    if k ∈ s.admitted ∨ s.lost ≠ [] then s
    else { s with admitted := k :: s.admitted }
  | .lose k =>
    if Pending s k then { s with lost := k :: s.lost } else s
  | .commit k =>
    if Pending s k then { s with confirmed := k :: s.confirmed } else s
  | .sent _ | .reply | .reconnect => s

def run (s : State) : List Event → State
  | [] => s
  | e :: es => run (step s e) es

theorem once (s : State) (es : List Event) (h : s.admitted.Nodup) :
    (run s es).admitted.Nodup := by
  induction es generalizing s with
  | nil => exact h
  | cons e es ih =>
    apply ih (step s e)
    cases e <;> simp only [step] <;> try exact h
    · split
      · exact h
      · rename_i gate
        exact List.nodup_cons.mpr ⟨fun hk => gate (.inl hk), h⟩
    · split <;> exact h
    · split <;> exact h

-- Changing the call ID or reconnecting cannot start a new job in this turn.
-- A different job admitted earlier is still allowed to finish.
theorem sealedTurn (s : State) (es : List Event) (k : Nat) (lost : k ∈ s.lost) :
    (run s es).admitted = s.admitted ∧ k ∈ (run s es).lost ∧
    (k ∈ (run s es).confirmed ↔ k ∈ s.confirmed) := by
  induction es generalizing s with
  | nil => exact ⟨rfl, lost, Iff.rfl⟩
  | cons e es ih =>
    have one : (step s e).admitted = s.admitted ∧ k ∈ (step s e).lost ∧
        (k ∈ (step s e).confirmed ↔ k ∈ s.confirmed) := by
      cases e with
      | submit j => simp [step, List.ne_nil_of_mem lost, lost]
      | lose j => simp only [step]; split <;> simp [lost]
      | commit j =>
        simp only [step]
        split
        · rename_i pending
          have ne : k ≠ j := by intro eq; subst j; exact pending.2.1 lost
          simp [ne, lost]
        · exact ⟨rfl, lost, Iff.rfl⟩
      | _ => exact ⟨rfl, lost, Iff.rfl⟩
    obtain ⟨same, still, result⟩ := ih (step s e) one.2.1
    exact ⟨same.trans one.1, still, result.trans one.2.2⟩

theorem commitGuard (s : State) (k : Nat) (notYet : k ∉ s.confirmed) :
    k ∈ (step s (.commit k)).confirmed ↔ Pending s k := by
  simp only [step]
  split
  · exact iff_of_true (.head _) ‹_›
  · exact iff_of_false notYet ‹_›

theorem needsReceipt (s : State) (es : List Event) (k : Nat)
    (h : k ∈ (run s es).confirmed) : k ∈ s.confirmed ∨ .commit k ∈ es := by
  induction es generalizing s with
  | nil => exact .inl h
  | cons e es ih =>
    rcases ih (step s e) h with seen | later
    · cases e with
      | submit j | lose j =>
        simp only [step] at seen
        split at seen <;> exact .inl seen
      | commit j =>
        simp only [step] at seen
        split at seen
        · rcases List.mem_cons.mp seen with eq | earlier
          · subst j; exact .inr (.head _)
          · exact .inl earlier
        · exact .inl seen
      | _ => exact .inl seen
    · exact .inr (.tail _ later)

private def interrupted := run {} [.submit 1, .lose 1, .reconnect, .submit 1, .submit 2, .commit 1]
theorem noRetry : interrupted = ⟨[1], [1], []⟩ := by decide
theorem withoutReceipt :
    run {} [.submit 1, .sent 1, .reply] = ⟨[1], [], []⟩ := by decide
theorem replay :
    run {} [.submit 1, .submit 1, .commit 1, .submit 1, .lose 1] = ⟨[1], [], [1]⟩ := by decide
theorem differentJob :
    run {} [.submit 1, .submit 2, .lose 1, .commit 2] = ⟨[2, 1], [1], [2]⟩ := by decide
theorem freshTurn :
    run {} [.commit 1, .submit 1, .commit 1, .reply] = ⟨[1], [], [1]⟩ := by decide

end Dispatch
