/-!
`merge_ranges` in `src/lazy/mod.rs`: the byte ranges a `LazyDocument` still
lacks are sorted by start and merged before they are reported.

Proved: merging covers exactly the same bytes, and the result is in order with
a gap between neighbours. `lean --run Ranges.lean` prints the cases the Rust
test `merged_ranges_match_the_lean_model` checks.
-/

/-- A half-open range `[lo, hi)`. -/
structure Range where
  lo : Nat
  hi : Nat

def Range.has (r : Range) (x : Nat) : Prop := r.lo ≤ x ∧ x < r.hi

def covers (l : List Range) (x : Nat) : Prop := ∃ r ∈ l, r.has x

/-- `cur` is the range being built; the list holds the ones still to come. -/
def mergeFrom (cur : Range) : List Range → List Range
  | [] => [cur]
  | r :: rest =>
    if cur.hi ≥ r.lo then mergeFrom ⟨cur.lo, max cur.hi r.hi⟩ rest
    else cur :: mergeFrom r rest

def merge : List Range → List Range
  | [] => []
  | r :: rest => mergeFrom r rest

/-- Ordered by start, as `sort_by_key` leaves them. -/
def Sorted (l : List Range) : Prop := l.Pairwise (fun a b => a.lo ≤ b.lo)

theorem covers_cons (r : Range) (l : List Range) (x : Nat) :
    covers (r :: l) x ↔ r.has x ∨ covers l x := by
  simp [covers]

theorem covers_mergeFrom (x : Nat) :
    ∀ (l : List Range) (cur : Range), Sorted (cur :: l) →
      (covers (mergeFrom cur l) x ↔ covers (cur :: l) x)
  | [], _, _ => by simp [mergeFrom]
  | r :: rest, cur, h => by
    have h' := List.pairwise_cons.mp h
    have hr := List.pairwise_cons.mp h'.2
    have hle : cur.lo ≤ r.lo := h'.1 r (by simp)
    unfold mergeFrom
    split
    · rename_i htouch
      have hs : Sorted (⟨cur.lo, max cur.hi r.hi⟩ :: rest) :=
        List.pairwise_cons.mpr ⟨fun b hb => h'.1 b (by simp [hb]), hr.2⟩
      rw [covers_mergeFrom x rest _ hs, covers_cons, covers_cons, covers_cons,
        ← or_assoc]
      have : Range.has ⟨cur.lo, max cur.hi r.hi⟩ x ↔ cur.has x ∨ r.has x := by
        simp only [Range.has]; omega
      rw [this]
    · rw [covers_cons, covers_mergeFrom x rest r h'.2, ← covers_cons]

/-- Merging loses no byte and invents none. -/
theorem covers_merge (l : List Range) (h : Sorted l) (x : Nat) :
    covers (merge l) x ↔ covers l x := by
  cases l with
  | nil => simp [merge]
  | cons r rest => exact covers_mergeFrom x rest r h

/-- Every range starts where `cur` does or later. -/
theorem lo_le_of_mem_mergeFrom :
    ∀ (l : List Range) (cur : Range), Sorted (cur :: l) →
      ∀ s ∈ mergeFrom cur l, cur.lo ≤ s.lo
  | [], cur, _, s, hs => by
    simp [mergeFrom] at hs; subst hs; exact Nat.le_refl _
  | r :: rest, cur, h, s, hs => by
    have h' := List.pairwise_cons.mp h
    have hr := List.pairwise_cons.mp h'.2
    have hle : cur.lo ≤ r.lo := h'.1 r (by simp)
    unfold mergeFrom at hs
    split at hs
    · have hsorted : Sorted (⟨cur.lo, max cur.hi r.hi⟩ :: rest) :=
        List.pairwise_cons.mpr ⟨fun b hb => h'.1 b (by simp [hb]), hr.2⟩
      exact lo_le_of_mem_mergeFrom rest _ hsorted s hs
    · rcases List.mem_cons.mp hs with rfl | hs
      · exact Nat.le_refl _
      · exact Nat.le_trans hle (lo_le_of_mem_mergeFrom rest r h'.2 s hs)

/-- In order, and no two neighbours overlap or touch. -/
theorem separated_mergeFrom :
    ∀ (l : List Range) (cur : Range), Sorted (cur :: l) →
      (∀ r ∈ cur :: l, r.lo ≤ r.hi) →
      (mergeFrom cur l).Pairwise (fun a b => a.hi < b.lo)
  | [], _, _, _ => by simp [mergeFrom]
  | r :: rest, cur, h, hv => by
    have h' := List.pairwise_cons.mp h
    have hr := List.pairwise_cons.mp h'.2
    have hcur : cur.lo ≤ cur.hi := hv cur (by simp)
    unfold mergeFrom
    split
    · have hsorted : Sorted (⟨cur.lo, max cur.hi r.hi⟩ :: rest) :=
        List.pairwise_cons.mpr ⟨fun b hb => h'.1 b (by simp [hb]), hr.2⟩
      refine separated_mergeFrom rest _ hsorted (fun b hb => ?_)
      rcases List.mem_cons.mp hb with rfl | hb
      · show cur.lo ≤ max cur.hi r.hi
        omega
      · exact hv b (by simp [hb])
    · rename_i hgap
      refine List.pairwise_cons.mpr ⟨fun s hs => ?_, ?_⟩
      · have := lo_le_of_mem_mergeFrom rest r h'.2 s hs
        omega
      · exact separated_mergeFrom rest r h'.2 (fun b hb => hv b (by
          rcases List.mem_cons.mp hb with rfl | hb <;> simp [*]))

theorem separated_merge (l : List Range) (h : Sorted l)
    (hv : ∀ r ∈ l, r.lo ≤ r.hi) :
    (merge l).Pairwise (fun a b => a.hi < b.lo) := by
  cases l with
  | nil => simp [merge]
  | cons r rest => exact separated_mergeFrom rest r h hv

#print axioms covers_merge
#print axioms separated_merge

/-! ## Cases for the Rust test -/

/-- A small linear congruential generator, for repeatable inputs. -/
def next (s : Nat) : Nat := (s * 1103515245 + 12345) % 2147483648

def ranges : Nat → Nat → Nat → List Range
  | 0, _, _ => []
  | n + 1, s, lo =>
    let a := next s
    let b := next a
    let lo' := lo + a / 65536 % 8
    ⟨lo', lo' + b / 65536 % 10⟩ :: ranges n b lo'

def show_ (l : List Range) : String :=
  " ".intercalate (l.map fun r => s!"{r.lo} {r.hi}")

def main : IO Unit := do
  for i in [0:200] do
    let input := ranges (1 + i % 7) (next i) 0
    IO.println s!"{input.length} {show_ input} {show_ (merge input)}"
