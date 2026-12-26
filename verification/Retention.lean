/- Owner-facing entries for one saved manuscript. The inputs are eligible
   links and same-scope citations, after the service's conflict checks.
   An ordinary purge never targets the fresh, isolated retention room. -/
namespace Retention

structure Manuscript where
  id : Nat
  current : Nat
  versions : List (List (String × Bool))  -- ordered parts with keep flags
  editions : List (Nat × String)          -- version and exact print HTML
  printed : List Nat                      -- versions marked on paper
  deriving DecidableEq

structure State where
  book : Manuscript
  inProject : Bool
  editors : List Nat
  citations : List Nat
  deriving DecidableEq

inductive Entry where
  | old (room : Nat)
  | retained  -- fresh local_context room, disjoint from every old room
  deriving DecidableEq

inductive Role where
  | denied | read | edit
  deriving DecidableEq

def role (s : State) : Entry → Role
  | .retained => if s.editors = [] then .edit else .denied
  | .old r => if s.editors = [] then .denied else
      if r ∈ s.editors then .edit else if r ∈ s.citations then .read else .denied

inductive Action where
  | purge (room : Nat)
  | dissolve
  | blocked  -- transaction refused, e.g. a moved or isolated editing link
  deriving DecidableEq

def step (s : State) : Action → State
  | .blocked => s
  | .dissolve => { s with inProject := false }
  | .purge r =>
    let remaining := s.editors.filter (· != r)
    { s with
      editors := remaining
      citations := if remaining = [] then [] else s.citations.filter (· != r)
      inProject := if remaining = [] then false else s.inProject }

def run (s : State) : List Action → State
  | [] => s
  | a :: rest => run (step s a) rest

theorem saved (s : State) (xs : List Action) : (run s xs).book = s.book := by
  induction xs generalizing s with
  | nil => rfl
  | cons a xs ih =>
    rw [run, ih]
    cases a <;> rfl

theorem editorsAfter (s : State) (xs : List Action) (r : Nat) :
    r ∈ (run s xs).editors ↔ r ∈ s.editors ∧ .purge r ∉ xs := by
  induction xs generalizing s with
  | nil => simp [run]
  | cons a xs ih =>
    rw [run, ih]
    cases a <;> simp only [step] <;> simp [and_assoc]

theorem oldRoles (s : State) (xs : List Action) (r : Nat) :
    role (run s xs) (.old r) =
    if (run s xs).editors = [] ∨ .purge r ∈ xs then .denied else role s (.old r) := by
  induction xs generalizing s with
  | nil => by_cases h : s.editors = [] <;> simp [run, role, h]
  | cons a xs ih =>
    rw [run, ih]
    by_cases lost : (run (step s a) xs).editors = []
    · simp [lost]
    have live : (step s a).editors ≠ [] := by
      obtain ⟨e, he⟩ := List.exists_mem_of_ne_nil _ lost
      exact List.ne_nil_of_mem ((editorsAfter _ _ _).mp he).1
    simp only [lost, false_or, List.mem_cons]
    cases a with
    | purge q =>
      simp only [step] at live ⊢
      have ne : s.editors ≠ [] := by intro h; simp [h] at live
      by_cases same : r = q <;> simp [role, live, ne, same]
    | _ => simp [role, step]

theorem lastEditor (s : State) (xs : List Action) :
    (run s xs).editors = [] ↔ ∀ r ∈ s.editors, Action.purge r ∈ xs := by
  constructor
  · intro lost r editor
    apply Decidable.byContradiction
    intro survives
    exact List.ne_nil_of_mem ((editorsAfter s xs r).mpr ⟨editor, survives⟩) lost
  · intro lost
    apply Decidable.byContradiction
    intro live
    obtain ⟨r, h⟩ := List.exists_mem_of_ne_nil _ live
    obtain ⟨editor, survives⟩ := (editorsAfter s xs r).mp h
    exact survives (lost r editor)

-- Initially a linked manuscript, or an already isolated one.
theorem isolated (s : State) (xs : List Action)
    (start : s.editors = [] → s.citations = [] ∧ s.inProject = false)
    (last : (run s xs).editors = []) :
    role (run s xs) .retained = .edit ∧
    (run s xs).citations = [] ∧ (run s xs).inProject = false := by
  refine ⟨by simp [role, last], ?_⟩
  induction xs generalizing s with
  | nil => exact start last
  | cons a xs ih =>
    apply ih (step s a) _ last
    cases a with
    | blocked => exact start
    | dissolve => exact fun h => ⟨(start h).1, rfl⟩
    | purge r =>
      intro h
      simp only [step] at h ⊢
      simp only [h, if_true, and_self]

-- Other lifecycle checks have passed. A refused selection leaves the book intact.
def discard (s : State) (target : Entry) (answer : Option (Nat × Nat)) : Option State :=
  if target = .retained ∧ s.editors = [] ∧ answer = some (s.book.id, s.book.current)
  then none else some s

theorem discardExactly (s : State) (xs : List Action) (target : Entry)
    (answer : Option (Nat × Nat)) :
    discard (run s xs) target answer = none ↔
      target = .retained ∧ (∀ r ∈ s.editors, Action.purge r ∈ xs) ∧
      answer = some (s.book.id, s.book.current) := by
  rw [← lastEditor s xs]
  unfold discard
  rw [saved]
  split
  · exact iff_of_true rfl ‹_›
  · exact iff_of_false (by simp) ‹_›

-- Two editors, one read-only citation and an unrelated room 4.
-- v2 merges a contribution. v3 also contains an independent, kept manual edit.
private def v1 := [("原前言", false), ("f=12", false)]
private def v2 := [("原前言", false), ("f=12 mm", false)]
private def v3 := [("我自己修改的前言", true), ("f=12 mm", false)]
private def sample : State :=
  ⟨⟨1, 3, [v1, v2, v3], [(3, "<p>我自己修改的前言</p><p>f=12 mm</p>")], [3]⟩,
    true, [1, 2], [3]⟩
private def moved := run sample [.purge 1, .dissolve]
private def lone := run moved [.purge 2]

theorem contributor :
    step sample (.purge 2) = { sample with editors := [1] } := by decide

theorem dissolved :
    step sample .dissolve = { sample with inProject := false } := by decide

theorem transferred :
    role moved (.old 1) = .denied ∧ role moved (.old 2) = .edit ∧
    role moved (.old 3) = .read ∧ role moved (.old 4) = .denied ∧
    role moved .retained = .denied := by decide

theorem privateCopy :
    lone = ⟨sample.book, false, [], []⟩ ∧ role lone .retained = .edit ∧
    role lone (.old 3) = .denied ∧ run sample [.purge 2, .purge 1] = lone := by decide

theorem blocked : step sample .blocked = sample := by decide

theorem refused :
    discard lone .retained none = some lone ∧
    discard lone .retained (some (2, 3)) = some lone ∧
    discard lone .retained (some (1, 2)) = some lone ∧
    discard lone (.old 1) (some (1, 3)) = some lone ∧
    discard moved .retained (some (1, 3)) = some moved := by decide

theorem confirmed : discard lone .retained (some (1, 3)) = none := by decide

-- Witnesses against the old rewind and an over-broad project fallback.
theorem rewindV1 :
    let wrong : Manuscript := ⟨1, 1, [v1], [], []⟩
    wrong ≠ (step sample (.purge 2)).book := by decide

theorem widerAccess :
    let wrong := { sample with inProject := false, editors := [1, 2, 3, 4] }
    role wrong (.old 3) ≠ role (step sample .dissolve) (.old 3) ∧
    role wrong (.old 4) ≠ role (step sample .dissolve) (.old 4) := by decide

end Retention
