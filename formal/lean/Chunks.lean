/-!
`round_to_chunks` in `src/lazy/source.rs`: the range a `ChunkedSource` asks
for is a gap widened to whole chunks and cut off at the end of the file.

Proved (for `chunk > 0`): the result contains the gap, stays inside the file,
starts on a chunk boundary and adds less than one chunk on each side.
`lean --run Chunks.lean` prints the cases the Rust test
`chunk_rounding_matches_the_lean_model` checks.
-/

def roundLo (chunk at_ : Nat) : Nat := at_ / chunk * chunk

def roundHi (chunk len gapEnd : Nat) : Nat :=
  min ((gapEnd + chunk - 1) / chunk * chunk) len

theorem lo_le (chunk at_ : Nat) : roundLo chunk at_ ≤ at_ :=
  Nat.div_mul_le_self at_ chunk

theorem lo_close (chunk at_ : Nat) (h : 0 < chunk) :
    at_ < roundLo chunk at_ + chunk := by
  have h1 := Nat.div_add_mod at_ chunk
  have h2 := Nat.mod_lt at_ h
  rw [Nat.mul_comm] at h1
  unfold roundLo
  omega

theorem lo_aligned (chunk at_ : Nat) : roundLo chunk at_ % chunk = 0 :=
  Nat.mul_mod_left _ _

theorem hi_le_len (chunk len gapEnd : Nat) : roundHi chunk len gapEnd ≤ len :=
  Nat.min_le_right _ _

theorem gap_le_hi (chunk len gapEnd : Nat) (h : 0 < chunk)
    (hlen : gapEnd ≤ len) : gapEnd ≤ roundHi chunk len gapEnd := by
  have h1 := Nat.div_add_mod (gapEnd + chunk - 1) chunk
  have h2 := Nat.mod_lt (gapEnd + chunk - 1) h
  rw [Nat.mul_comm] at h1
  unfold roundHi
  omega

theorem hi_close (chunk len gapEnd : Nat) (h : 0 < chunk) :
    roundHi chunk len gapEnd < gapEnd + chunk := by
  have h1 := Nat.div_mul_le_self (gapEnd + chunk - 1) chunk
  unfold roundHi
  omega

#print axioms lo_le
#print axioms lo_close
#print axioms lo_aligned
#print axioms hi_le_len
#print axioms gap_le_hi
#print axioms hi_close

/-! ## Cases for the Rust test -/

def next (s : Nat) : Nat := (s * 1103515245 + 12345) % 2147483648

def main : IO Unit := do
  for i in [0:200] do
    let a := next (i + 7)
    let b := next a
    let c := next b
    let d := next c
    let chunk := 1 + a / 65536 % 16
    let at_ := b / 65536 % 200
    let gapEnd := at_ + 1 + c / 65536 % 40
    let len := gapEnd + d / 65536 % 20
    IO.println s!"{at_} {gapEnd} {chunk} {len} {roundLo chunk at_} {roundHi chunk len gapEnd}"
