/-
  A bound on a fixed-point rendering. Only Lean's Init is used.
  n / d is the absolute value and q the magnitude rounded at scale p.
  Even rounding up by a full unit of the last place meets the bound.
-/
set_option autoImplicit false

namespace FormatLength

theorem scaled_bound {n d q k p : Nat}
    (positive : 0 < d)
    (bounded : n ≤ 10 ^ k * d)
    (rounded : q * d ≤ n * 10 ^ p + d) :
    q < 10 ^ (k + p + 1) := by
  have h : q ≤ 10 ^ (k + p) + 1 := by
    apply Nat.le_of_mul_le_mul_right _ positive
    calc
      q * d ≤ n * 10 ^ p + d := rounded
      _ ≤ 10 ^ k * d * 10 ^ p + d :=
        Nat.add_le_add_right (Nat.mul_le_mul_right _ bounded) _
      _ = (10 ^ (k + p) + 1) * d := by
        rw [Nat.pow_add, Nat.add_mul, Nat.one_mul, Nat.mul_right_comm]
  have hpos : 0 < 10 ^ (k + p) := Nat.pow_pos (by decide)
  rw [Nat.pow_succ]
  omega

/-- Apart from zero, a numeral with t digits is at least 10^(t-1).
    A fixed-point renderer pads to at least p+1 digits, then adds at
    most a sign and a decimal point. -/
theorem rendered_bound {n d q k p t : Nat}
    (positive : 0 < d)
    (bounded : n ≤ 10 ^ k * d)
    (rounded : q * d ≤ n * 10 ^ p + d)
    (digits : t = 1 ∨ 10 ^ (t - 1) ≤ q) :
    max t (p + 1) + 2 ≤ k + p + 3 := by
  have h := scaled_bound positive bounded rounded
  rcases digits with one | lower
  · omega
  · by_cases enough : t ≤ k + p + 1
    · omega
    · have large : 10 ^ (k + p + 1) ≤ 10 ^ (t - 1) :=
        Nat.pow_le_pow_right (by decide) (by omega)
      omega

#print axioms rendered_bound
end FormatLength
