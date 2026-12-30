/-!
`multiply_ctm` and `apply_ctm` in `src/extract/matrix.rs`: the 2-D affine
transforms that place text and images on a page.

Proved over the integers, so about the formulas and not about `f32` rounding:
composing then applying equals applying one after the other, composition is
associative and `[1 0 0 1 0 0]` is its identity. `lean --run Matrix.lean` prints
the cases the Rust test `matrices_match_the_lean_model` checks.
-/

/-- The PDF matrix `[a b c d e f]`. -/
structure Ctm where
  a : Int
  b : Int
  c : Int
  d : Int
  e : Int
  f : Int

def Ctm.one : Ctm := ⟨1, 0, 0, 1, 0, 0⟩

def mul (m n : Ctm) : Ctm :=
  ⟨m.a * n.a + m.c * n.b,
   m.b * n.a + m.d * n.b,
   m.a * n.c + m.c * n.d,
   m.b * n.c + m.d * n.d,
   m.a * n.e + m.c * n.f + m.e,
   m.b * n.e + m.d * n.f + m.f⟩

def apply (m : Ctm) (p : Int × Int) : Int × Int :=
  (m.a * p.1 + m.c * p.2 + m.e, m.b * p.1 + m.d * p.2 + m.f)

theorem apply_mul (m n : Ctm) (p : Int × Int) :
    apply (mul m n) p = apply m (apply n p) := by
  simp only [apply, mul, Prod.mk.injEq]
  constructor <;> grind

theorem mul_assoc (l m n : Ctm) : mul (mul l m) n = mul l (mul m n) := by
  simp only [mul, Ctm.mk.injEq]
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_⟩ <;> grind

theorem one_mul (m : Ctm) : mul Ctm.one m = m := by
  cases m; simp [mul, Ctm.one]

theorem mul_one (m : Ctm) : mul m Ctm.one = m := by
  cases m; simp [mul, Ctm.one]

#print axioms apply_mul
#print axioms mul_assoc
#print axioms one_mul
#print axioms mul_one

/-! ## Cases for the Rust test -/

def next (s : Nat) : Nat := (s * 1103515245 + 12345) % 2147483648

/-- `n` small integers, small enough for `f32` to compute exactly. -/
def nums : Nat → Nat → List Int
  | 0, _ => []
  | n + 1, s =>
    let s' := next s
    (Int.ofNat (s' / 65536 % 41) - 20) :: nums n s'

def ctm : List Int → Ctm
  | [a, b, c, d, e, f] => ⟨a, b, c, d, e, f⟩
  | _ => Ctm.one

def Ctm.toList (m : Ctm) : List Int := [m.a, m.b, m.c, m.d, m.e, m.f]

def main : IO Unit := do
  for i in [0:200] do
    let v := nums 14 (next (i + 11))
    let m := ctm (v.take 6)
    let n := ctm ((v.drop 6).take 6)
    let x := v.getD 12 0
    let y := v.getD 13 0
    let q := apply m (x, y)
    let out := m.toList ++ n.toList ++ (mul m n).toList ++ [x, y, q.1, q.2]
    IO.println (" ".intercalate (out.map toString))
