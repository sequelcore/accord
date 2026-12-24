//! Exact arbitrary-precision rationals (`Rat`), shared by the Accord
//! interpreter and native executables.
//!
//! Layout for native code: [`RawRat`] is a 16-byte tagged value `{ a: i64, b: u64 }`:
//! - `b != 0`: inline canonical rational `a / b` with symmetric
//!   `-(2^63 - 1) <= a <= +(2^63 - 1)`, `1 <= b <= u64::MAX`, `gcd(|a|, b) == 1`,
//!   and zero uniquely `{ a: 0, b: 1 }`.
//! - `b == 0`: `a` is an RC heap pointer to a single contiguous [`Header`]-prefixed
//!   `BigRat` (`Header.length` packs `(sign << 63) | (num_len << 32) | den_len`,
//!   followed inline by `[u64; num_len]` and `[u64; den_len]`), or `0` for an
//!   unset variant field.

use std::cmp::Ordering;
use std::sync::atomic::Ordering as AtomicOrdering;

use crate::{ALIVE, Header, accord_alloc, accord_stop, borrowed, free, malloc, owned};

const POW10_U64: [u64; 20] = [
    1,
    10,
    100,
    1_000,
    10_000,
    100_000,
    1_000_000,
    10_000_000,
    100_000_000,
    1_000_000_000,
    10_000_000_000,
    100_000_000_000,
    1_000_000_000_000,
    10_000_000_000_000,
    100_000_000_000_000,
    1_000_000_000_000_000,
    10_000_000_000_000_000,
    100_000_000_000_000_000,
    1_000_000_000_000_000_000,
    10_000_000_000_000_000_000,
];

/// Möller–Granlund Algorithm 4 reciprocal: `floor((2^128 - 1) / d) - 2^64`.
/// Requires `d >= 1 << 63`.
#[inline]
fn reciprocal_2by1(d: u64) -> u64 {
    debug_assert!(d >= (1u64 << 63));
    let num: u128 = (((u64::MAX - d) as u128) << 64) | (u64::MAX as u128);
    (num / (d as u128)) as u64
}

/// Möller–Granlund Algorithm 4 (`div_rem_2by1`): divides `(u1 * 2^64 + u0)` by
/// normalized `d >= 1 << 63` with precomputed reciprocal `v`. Requires `u1 < d`.
#[inline]
fn div_rem_2by1(u1: u64, u0: u64, d: u64, v: u64) -> (u64, u64) {
    debug_assert!(d >= (1u64 << 63) && u1 < d);
    let q_pair = (v as u128) * (u1 as u128) + (((u1 as u128) << 64) | (u0 as u128));
    let mut q1 = ((q_pair >> 64) as u64).wrapping_add(1);
    let q0 = q_pair as u64;
    let mut r = u0.wrapping_sub(q1.wrapping_mul(d));
    if r > q0 {
        q1 = q1.wrapping_sub(1);
        r = r.wrapping_add(d);
    }
    if r >= d {
        q1 = q1.wrapping_add(1);
        r -= d;
    }
    (q1, r)
}

/// Branchless `ctz(diff)` Binary GCD (Stein's algorithm) for `u64`.
#[inline]
pub fn gcd_u64(mut a: u64, mut b: u64) -> u64 {
    if a == 0 {
        return b;
    }
    if b == 0 {
        return a;
    }
    if a == 1 || b == 1 {
        return 1;
    }
    let shift = (a | b).trailing_zeros();
    a >>= a.trailing_zeros();
    b >>= b.trailing_zeros();
    while a != b {
        let diff = b.wrapping_sub(a);
        let min = a.min(b);
        let tz = diff.trailing_zeros();
        let abs_diff = if b > a { diff } else { a - b };
        a = min;
        b = abs_diff >> tz;
    }
    a << shift
}

/// Unsigned arbitrary-precision integer in base `2^64` (little-endian limbs,
/// no trailing zero limbs).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Nat(Vec<u64>);

impl Nat {
    #[inline]
    fn trim(&mut self) {
        while self.0.last() == Some(&0) {
            self.0.pop();
        }
    }

    #[inline]
    pub fn zero() -> Self {
        Self(Vec::new())
    }

    #[inline]
    pub fn from_u64(v: u64) -> Self {
        if v == 0 {
            Self(Vec::new())
        } else {
            Self(vec![v])
        }
    }

    #[inline]
    pub fn from_u128(v: u128) -> Self {
        if v == 0 {
            Self(Vec::new())
        } else if v <= u64::MAX as u128 {
            Self(vec![v as u64])
        } else {
            Self(vec![v as u64, (v >> 64) as u64])
        }
    }

    #[inline]
    pub fn is_zero(&self) -> bool {
        self.0.is_empty()
    }

    #[inline]
    pub fn is_one(&self) -> bool {
        self.0.as_slice() == [1]
    }

    #[inline]
    pub fn is_odd(&self) -> bool {
        self.0.first().is_some_and(|&d| d & 1 == 1)
    }

    #[inline]
    pub fn as_u64(&self) -> Option<u64> {
        match self.0.as_slice() {
            [] => Some(0),
            [x] => Some(*x),
            _ => None,
        }
    }

    #[inline]
    pub fn bit_len(&self) -> usize {
        match self.0.last() {
            None => 0,
            Some(&top) => self.0.len() * 64 - top.leading_zeros() as usize,
        }
    }

    #[inline]
    pub fn trailing_zeros(&self) -> usize {
        for (i, &limb) in self.0.iter().enumerate() {
            if limb != 0 {
                return i * 64 + limb.trailing_zeros() as usize;
            }
        }
        0
    }

    /// Top 63 significant bits in `[2^62, 2^63 - 1]` plus conservative error
    /// `0` if exact (`bit_len <= 63`) or `1` if lower bits were truncated.
    #[inline]
    fn top63(&self) -> (u64, u64) {
        let bl = self.bit_len();
        debug_assert!(bl > 0);
        if bl <= 63 {
            let v = self.0[0];
            return (v << (63 - bl), 0);
        }
        let top_idx = self.0.len() - 1;
        let top = self.0[top_idx];
        let lz = top.leading_zeros();
        // Shift so bit 62 is the MSB (63 significant bits in bits 0..63).
        let hi = if lz == 0 {
            top >> 1
        } else if lz == 1 {
            top
        } else {
            let sh = lz - 1;
            let next = if top_idx > 0 { self.0[top_idx - 1] } else { 0 };
            (top << sh) | (next >> (64 - sh))
        };
        (hi, 1)
    }

    pub fn cmp_nat(&self, other: &Self) -> Ordering {
        self.0
            .len()
            .cmp(&other.0.len())
            .then_with(|| self.0.iter().rev().cmp(other.0.iter().rev()))
    }

    pub fn add_u64(&mut self, v: u64) {
        if v == 0 {
            return;
        }
        let mut carry = v;
        for limb in &mut self.0 {
            let (sum, ovf) = limb.overflowing_add(carry);
            *limb = sum;
            if !ovf {
                return;
            }
            carry = 1;
        }
        self.0.push(carry);
    }

    pub fn add_assign(&mut self, other: &Self) {
        if other.is_zero() {
            return;
        }
        if self.0.len() < other.0.len() {
            self.0.resize(other.0.len(), 0);
        }
        let mut carry = false;
        for i in 0..other.0.len() {
            let (sum, c) = self.0[i].carrying_add(other.0[i], carry);
            self.0[i] = sum;
            carry = c;
        }
        for limb in &mut self.0[other.0.len()..] {
            if !carry {
                return;
            }
            let (sum, c) = limb.carrying_add(0, true);
            *limb = sum;
            carry = c;
        }
        if carry {
            self.0.push(1);
        }
    }

    pub fn sub_assign(&mut self, other: &Self) {
        debug_assert!(!self.cmp_nat(other).is_lt());
        let mut borrow = false;
        for i in 0..other.0.len() {
            let (diff, b) = self.0[i].borrowing_sub(other.0[i], borrow);
            self.0[i] = diff;
            borrow = b;
        }
        for limb in &mut self.0[other.0.len()..] {
            if !borrow {
                break;
            }
            let (diff, b) = limb.borrowing_sub(0, true);
            *limb = diff;
            borrow = b;
        }
        debug_assert!(!borrow);
        self.trim();
    }

    pub fn mul_add_u64(&mut self, factor: u64, add: u64) {
        if self.is_zero() {
            if add != 0 {
                self.0.push(add);
            }
            return;
        }
        if factor == 0 {
            self.0.clear();
            if add != 0 {
                self.0.push(add);
            }
            return;
        }
        let mut carry = add;
        for limb in &mut self.0 {
            let (lo, hi) = limb.carrying_mul(factor, carry);
            *limb = lo;
            carry = hi;
        }
        if carry != 0 {
            self.0.push(carry);
        }
    }

    pub fn mul(&self, other: &Self) -> Self {
        if self.is_zero() || other.is_zero() {
            return Self::zero();
        }
        let mut out = vec![0u64; self.0.len() + other.0.len()];
        for (i, &x) in self.0.iter().enumerate() {
            if x == 0 {
                continue;
            }
            let mut carry = 0u64;
            for (j, &y) in other.0.iter().enumerate() {
                let prod = (x as u128) * (y as u128) + (out[i + j] as u128) + (carry as u128);
                out[i + j] = prod as u64;
                carry = (prod >> 64) as u64;
            }
            out[i + other.0.len()] = carry;
        }
        let mut nat = Self(out);
        nat.trim();
        nat
    }

    pub fn shl_bits(&self, bits: usize) -> Self {
        if self.is_zero() || bits == 0 {
            return self.clone();
        }
        let word_shift = bits / 64;
        let bit_shift = (bits % 64) as u32;
        let mut out = vec![0u64; word_shift + self.0.len() + usize::from(bit_shift > 0)];
        if bit_shift == 0 {
            out[word_shift..word_shift + self.0.len()].copy_from_slice(&self.0);
        } else {
            let mut carry = 0u64;
            for (i, &limb) in self.0.iter().enumerate() {
                out[word_shift + i] = (limb << bit_shift) | carry;
                carry = limb >> (64 - bit_shift);
            }
            out[word_shift + self.0.len()] = carry;
        }
        let mut nat = Self(out);
        nat.trim();
        nat
    }

    pub fn shr_bits_assign(&mut self, bits: usize) {
        if self.is_zero() || bits == 0 {
            return;
        }
        let word_shift = bits / 64;
        if word_shift >= self.0.len() {
            self.0.clear();
            return;
        }
        if word_shift > 0 {
            self.0.drain(0..word_shift);
        }
        let bit_shift = (bits % 64) as u32;
        if bit_shift > 0 {
            let mut carry = 0u64;
            for limb in self.0.iter_mut().rev() {
                let next_carry = *limb << (64 - bit_shift);
                *limb = (*limb >> bit_shift) | carry;
                carry = next_carry;
            }
        }
        self.trim();
    }

    /// Single-limb division using Möller–Granlund 2-by-1.
    pub fn div_rem_u64(&self, d: u64) -> (Self, u64) {
        assert!(d != 0);
        if self.is_zero() {
            return (Self::zero(), 0);
        }
        if self.0.len() == 1 {
            let x = self.0[0];
            return (Self::from_u64(x / d), x % d);
        }
        let s = d.leading_zeros();
        let dn = d << s;
        let inv = reciprocal_2by1(dn);
        let mut q = vec![0u64; self.0.len()];
        let mut rem = 0u64;
        if s == 0 {
            for i in (0..self.0.len()).rev() {
                let (qi, ri) = div_rem_2by1(rem, self.0[i], dn, inv);
                q[i] = qi;
                rem = ri;
            }
        } else {
            // Shift `self` left by `s` on the fly.
            let mut top = self.0[self.0.len() - 1] >> (64 - s);
            for i in (0..self.0.len()).rev() {
                let lo = (self.0[i] << s) | if i > 0 { self.0[i - 1] >> (64 - s) } else { 0 };
                let (qi, ri) = div_rem_2by1(top, lo, dn, inv);
                q[i] = qi;
                top = ri;
            }
            rem = top >> s;
        }
        let mut nat = Self(q);
        nat.trim();
        (nat, rem)
    }

    /// Multi-limb division: shift-normalized Knuth Algorithm D backed by
    /// Möller–Granlund 2-by-1 reciprocal division.
    pub fn div_rem(&self, v: &Self) -> (Self, Self) {
        assert!(!v.is_zero());
        if self.cmp_nat(v).is_lt() {
            return (Self::zero(), self.clone());
        }
        let n = v.0.len();
        if n == 1 {
            let (q, r) = self.div_rem_u64(v.0[0]);
            return (q, Self::from_u64(r));
        }
        let m = self.0.len() - n;
        // D1: normalize by power-of-two shift so `vn[n - 1] >= 1 << 63`.
        let s = v.0[n - 1].leading_zeros();
        let mut vn = vec![0u64; n];
        let mut un = vec![0u64; self.0.len() + 1];
        if s > 0 {
            for i in (1..n).rev() {
                vn[i] = (v.0[i] << s) | (v.0[i - 1] >> (64 - s));
            }
            vn[0] = v.0[0] << s;
            un[self.0.len()] = self.0[self.0.len() - 1] >> (64 - s);
            for i in (1..self.0.len()).rev() {
                un[i] = (self.0[i] << s) | (self.0[i - 1] >> (64 - s));
            }
            un[0] = self.0[0] << s;
        } else {
            vn.copy_from_slice(&v.0);
            un[..self.0.len()].copy_from_slice(&self.0);
        }
        let inv = reciprocal_2by1(vn[n - 1]);
        let mut q = vec![0u64; m + 1];

        // D2..D7: main quotient loop.
        for j in (0..=m).rev() {
            // D3: trial quotient `qhat` and remainder `rhat`.
            let (mut qhat, mut rhat, mut rhat_ovf) = if un[j + n] == vn[n - 1] {
                let (r, ovf) = un[j + n - 1].overflowing_add(vn[n - 1]);
                (u64::MAX, r, ovf)
            } else {
                let (qh, rh) = div_rem_2by1(un[j + n], un[j + n - 1], vn[n - 1], inv);
                (qh, rh, false)
            };
            while !rhat_ovf
                && (qhat as u128) * (vn[n - 2] as u128)
                    > ((rhat as u128) << 64) | (un[j + n - 2] as u128)
            {
                qhat -= 1;
                let (nr, ovf) = rhat.overflowing_add(vn[n - 1]);
                rhat = nr;
                rhat_ovf = ovf;
            }

            // D4: overflow-free multiply-and-subtract.
            let mut borrow = 0u64;
            for i in 0..n {
                let p = (qhat as u128) * (vn[i] as u128) + (borrow as u128);
                let (diff, sub_b) = un[j + i].overflowing_sub(p as u64);
                un[j + i] = diff;
                borrow = (p >> 64) as u64 + u64::from(sub_b);
            }
            let (top, final_borrow) = un[j + n].overflowing_sub(borrow);
            un[j + n] = top;

            // D5 & D6: rare add-back (probability <= 2 / 2^64).
            q[j] = qhat;
            if final_borrow {
                q[j] -= 1;
                let mut carry = false;
                for i in 0..n {
                    let (sum, c) = un[j + i].carrying_add(vn[i], carry);
                    un[j + i] = sum;
                    carry = c;
                }
                un[j + n] = un[j + n].wrapping_add(u64::from(carry));
            }
        }

        // D8: unnormalize remainder.
        let mut r = vec![0u64; n];
        if s > 0 {
            for i in 0..(n - 1) {
                r[i] = (un[i] >> s) | (un[i + 1] << (64 - s));
            }
            r[n - 1] = un[n - 1] >> s;
        } else {
            r.copy_from_slice(&un[..n]);
        }
        let mut q = Self(q);
        let mut r = Self(r);
        q.trim();
        r.trim();
        (q, r)
    }

    pub fn gcd(a: &Self, b: &Self) -> Self {
        if a.is_zero() {
            return b.clone();
        }
        if b.is_zero() {
            return a.clone();
        }
        if a.is_one() || b.is_one() {
            return Self::from_u64(1);
        }
        if let Some(bv) = b.as_u64() {
            let rem = a.div_rem_u64(bv).1;
            return Self::from_u64(gcd_u64(rem, bv));
        }
        if let Some(av) = a.as_u64() {
            let rem = b.div_rem_u64(av).1;
            return Self::from_u64(gcd_u64(av, rem));
        }
        let mut u = a.clone();
        let mut v = b.clone();
        let shift = u.trailing_zeros().min(v.trailing_zeros());
        u.shr_bits_assign(u.trailing_zeros());
        v.shr_bits_assign(v.trailing_zeros());
        while u != v {
            if u.cmp_nat(&v).is_lt() {
                std::mem::swap(&mut u, &mut v);
            }
            u.sub_assign(&v);
            let tz = u.trailing_zeros();
            u.shr_bits_assign(tz);
        }
        u.shl_bits(shift)
    }

    fn pow5(mut exp: usize) -> Self {
        let mut result = Self::from_u64(1);
        let mut base = Self::from_u64(5);
        while exp > 0 {
            if exp & 1 == 1 {
                result = result.mul(&base);
            }
            exp >>= 1;
            if exp > 0 {
                base = base.mul(&base);
            }
        }
        result
    }

    fn parse_digits(s: &str) -> Option<Self> {
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let mut out = Self::zero();
        let bytes = s.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            let end = (i + 19).min(bytes.len());
            let mut chunk = 0u64;
            for &b in &bytes[i..end] {
                chunk = chunk * 10 + u64::from(b - b'0');
            }
            out.mul_add_u64(POW10_U64[end - i], chunk);
            i = end;
        }
        Some(out)
    }

    pub fn to_decimal(&self) -> String {
        if self.is_zero() {
            return "0".to_string();
        }
        if let Some(v) = self.as_u64() {
            return v.to_string();
        }
        const CHUNK: u64 = 10_000_000_000_000_000_000; // 10^19
        let mut chunks = Vec::new();
        let mut cur = self.clone();
        while !cur.is_zero() {
            let (q, r) = cur.div_rem_u64(CHUNK);
            chunks.push(r);
            cur = q;
        }
        let mut out = chunks.pop().expect("non-empty").to_string();
        for c in chunks.into_iter().rev() {
            use std::fmt::Write;
            let _ = write!(out, "{c:019}");
        }
        out
    }
}

/// Canonical exact rational number with symmetric inline small path
/// (`-(2^63 - 1) <= a <= +(2^63 - 1)`, `1 <= b <= u64::MAX`) and strict
/// demotion from `Big`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Rat {
    Small(i64, u64),
    Big { neg: bool, num: Nat, den: Nat },
}

impl Rat {
    pub fn is_canonical(&self) -> bool {
        match self {
            Rat::Small(a, b) => {
                *b > 0
                    && *a != i64::MIN
                    && (*a != 0 || *b == 1)
                    && gcd_u64(a.unsigned_abs(), *b) == 1
            }
            Rat::Big { neg: _, num, den } => {
                let fits_inline =
                    num.as_u64().is_some_and(|n| n <= i64::MAX as u64) && den.as_u64().is_some();
                !num.is_zero() && !den.is_zero() && Nat::gcd(num, den).is_one() && !fits_inline
            }
        }
    }

    fn from_reduced(neg: bool, num: Nat, den: Nat) -> Self {
        if num.is_zero() {
            return Rat::Small(0, 1);
        }
        if let (Some(n), Some(d)) = (num.as_u64(), den.as_u64())
            && n <= i64::MAX as u64
        {
            let a = if neg { -(n as i64) } else { n as i64 };
            let r = Rat::Small(a, d);
            debug_assert!(r.is_canonical());
            return r;
        }
        let r = Rat::Big { neg, num, den };
        debug_assert!(r.is_canonical());
        r
    }

    fn from_parts(neg: bool, num: Nat, den: Nat) -> Option<Self> {
        if den.is_zero() {
            return None;
        }
        if num.is_zero() {
            return Some(Rat::Small(0, 1));
        }
        let g = Nat::gcd(&num, &den);
        let (n, d) = if g.is_one() {
            (num, den)
        } else {
            (num.div_rem(&g).0, den.div_rem(&g).0)
        };
        Some(Self::from_reduced(neg, n, d))
    }

    #[inline]
    pub fn from_i64(n: i64) -> Self {
        if n == i64::MIN {
            Rat::Big {
                neg: true,
                num: Nat::from_u64(n.unsigned_abs()),
                den: Nat::from_u64(1),
            }
        } else {
            Rat::Small(n, 1)
        }
    }

    pub fn from_i128(n: i128) -> Self {
        let neg = n < 0;
        let mag = n.unsigned_abs();
        if mag <= i64::MAX as u128 {
            let a = if neg { -(mag as i64) } else { mag as i64 };
            Rat::Small(a, 1)
        } else {
            Rat::Big {
                neg,
                num: Nat::from_u128(mag),
                den: Nat::from_u64(1),
            }
        }
    }

    pub fn from_ratio(num: i64, den: i64) -> Option<Self> {
        if den == 0 {
            return None;
        }
        if num == 0 {
            return Some(Rat::Small(0, 1));
        }
        let neg = (num < 0) != (den < 0);
        let (n, d) = (num.unsigned_abs(), den.unsigned_abs());
        let g = gcd_u64(n, d);
        let (n, d) = (n / g, d / g);
        if n <= i64::MAX as u64 {
            let a = if neg { -(n as i64) } else { n as i64 };
            Some(Rat::Small(a, d))
        } else {
            Some(Rat::Big {
                neg,
                num: Nat::from_u64(n),
                den: Nat::from_u64(d),
            })
        }
    }

    #[inline]
    pub fn is_zero(&self) -> bool {
        matches!(self, Rat::Small(0, _))
    }

    /// Packed `(Header.length, limbs)` for emitting a static zero-count
    /// literal `BigRat` in LLVM IR, or `None` for inline `Small`.
    pub fn big_literal(&self) -> Option<(i64, Vec<u64>)> {
        match self {
            Rat::Small(..) => None,
            Rat::Big { neg, num, den } => {
                let mut limbs = Vec::with_capacity(num.0.len() + den.0.len());
                limbs.extend_from_slice(&num.0);
                limbs.extend_from_slice(&den.0);
                Some((pack_meta(*neg, num.0.len(), den.0.len()), limbs))
            }
        }
    }

    #[inline]
    pub fn neg(&self) -> Self {
        match self {
            Rat::Small(a, b) => Rat::Small(-*a, *b),
            Rat::Big { neg, num, den } => Rat::Big {
                neg: !*neg,
                num: num.clone(),
                den: den.clone(),
            },
        }
    }

    fn as_parts(&self) -> (bool, Nat, Nat) {
        match self {
            Rat::Small(a, b) => (*a < 0, Nat::from_u64(a.unsigned_abs()), Nat::from_u64(*b)),
            Rat::Big { neg, num, den } => (*neg, num.clone(), den.clone()),
        }
    }

    pub fn parts(&self) -> (String, String) {
        match self {
            Rat::Small(a, b) => (a.to_string(), b.to_string()),
            Rat::Big { neg, num, den } => (
                format!("{}{}", if *neg { "-" } else { "" }, num.to_decimal()),
                den.to_decimal(),
            ),
        }
    }

    /// Exact parsing: integer (`-42`), decimal (`1.25`), or fraction (`-3/4`).
    /// Decimals canonicalize via `2^k * 5^k` without general GCD.
    pub fn parse(s: &str) -> Option<Self> {
        let neg = s.starts_with('-');
        let s = s.strip_prefix('-').unwrap_or(s);
        if let Some((a, b)) = s.split_once('/') {
            return Self::from_parts(neg, Nat::parse_digits(a)?, Nat::parse_digits(b)?);
        }
        if let Some((int_part, frac_part)) = s.split_once('.') {
            if int_part.is_empty()
                || frac_part.is_empty()
                || !int_part.bytes().all(|b| b.is_ascii_digit())
                || !frac_part.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            let frac = frac_part.trim_end_matches('0');
            let k = frac.len();
            let mut combined = String::with_capacity(int_part.len() + k);
            combined.push_str(int_part);
            combined.push_str(frac);
            let mut num = Nat::parse_digits(&combined)?;
            if num.is_zero() {
                return Some(Rat::Small(0, 1));
            }
            if k == 0 {
                return Some(Self::from_reduced(neg, num, Nat::from_u64(1)));
            }
            let last = frac.as_bytes()[k - 1];
            let (e2, e5) = match last {
                b'1' | b'3' | b'7' | b'9' => (k, k),
                b'2' | b'4' | b'6' | b'8' => {
                    let c2 = num.trailing_zeros().min(k);
                    num.shr_bits_assign(c2);
                    (k - c2, k)
                }
                b'5' => {
                    let mut e5 = k;
                    while e5 > 0 {
                        let (q, r) = num.div_rem_u64(5);
                        if r != 0 {
                            break;
                        }
                        num = q;
                        e5 -= 1;
                    }
                    (k, e5)
                }
                _ => unreachable!("trailing zeros stripped"),
            };
            let den = Nat::pow5(e5).shl_bits(e2);
            return Some(Self::from_reduced(neg, num, den));
        }
        let num = Nat::parse_digits(s)?;
        Some(Self::from_reduced(neg, num, Nat::from_u64(1)))
    }

    /// Exact comparison: branchless `i128` cross-multiply for inline pairs,
    /// and 6-tier zero-allocation short-circuit cascade for big/mixed pairs.
    pub fn cmp_rat(&self, other: &Self) -> Ordering {
        if let (Rat::Small(a1, b1), Rat::Small(a2, b2)) = (self, other) {
            return ((i128::from(*a1)) * (i128::from(*b2)))
                .cmp(&((i128::from(*a2)) * (i128::from(*b1))));
        }
        // Tier 0: sign & zero.
        let s1 = self.sign();
        let s2 = other.sign();
        if s1 != s2 {
            return s1.cmp(&s2);
        }
        if s1 == 0 {
            return Ordering::Equal;
        }
        let (a_ref, b_ref, c_ref, d_ref) =
            if s1 < 0 { (other, self) } else { (self, other) }.into_positive_parts();

        // Tier 1: equal denominator or equal numerator.
        if b_ref == d_ref {
            return a_ref.cmp_nat(&c_ref);
        }
        if a_ref == c_ref {
            return d_ref.cmp_nat(&b_ref);
        }

        // Tier 2: dominance and comparison against 1.
        let ac = a_ref.cmp_nat(&c_ref);
        let db = d_ref.cmp_nat(&b_ref);
        if !ac.is_lt() && !db.is_lt() {
            return Ordering::Greater;
        }
        if !ac.is_gt() && !db.is_gt() {
            return Ordering::Less;
        }
        let ab = a_ref.cmp_nat(&b_ref);
        let cd = c_ref.cmp_nat(&d_ref);
        if !ab.is_lt() && cd.is_lt() {
            return Ordering::Greater;
        }
        if ab.is_lt() && !cd.is_lt() {
            return Ordering::Less;
        }

        // Tier 3: limb-count gap >= 2.
        let la_ld = (a_ref.0.len() + d_ref.0.len()) as isize;
        let lc_lb = (c_ref.0.len() + b_ref.0.len()) as isize;
        if la_ld - lc_lb >= 2 {
            return Ordering::Greater;
        }
        if lc_lb - la_ld >= 2 {
            return Ordering::Less;
        }

        // Tier 4: exact bit-length gap >= 2 (NEVER >= 1).
        let ba_bd = (a_ref.bit_len() + d_ref.bit_len()) as isize;
        let bc_bb = (c_ref.bit_len() + b_ref.bit_len()) as isize;
        let diff = ba_bd - bc_bb;
        if diff >= 2 {
            return Ordering::Greater;
        }
        if diff <= -2 {
            return Ordering::Less;
        }

        // Tier 5: top-63-bit normalized u128 interval bound (zero allocation).
        let (ha, ea) = a_ref.top63();
        let (hd, ed) = d_ref.top63();
        let (hc, ec) = c_ref.top63();
        let (hb, eb) = b_ref.top63();
        let mut lo1 = (ha as u128) * (hd as u128);
        let mut hi1 = ((ha + ea) as u128) * ((hd + ed) as u128);
        let mut lo2 = (hc as u128) * (hb as u128);
        let mut hi2 = ((hc + ec) as u128) * ((hb + eb) as u128);
        if diff == 1 {
            lo1 <<= 1;
            hi1 <<= 1;
        } else if diff == -1 {
            lo2 <<= 1;
            hi2 <<= 1;
        }
        if lo1 > hi2 {
            return Ordering::Greater;
        }
        if hi1 < lo2 {
            return Ordering::Less;
        }

        // Tier 6: full cross-multiplication.
        a_ref.mul(&d_ref).cmp_nat(&c_ref.mul(&b_ref))
    }

    #[inline]
    fn sign(&self) -> i8 {
        match self {
            Rat::Small(0, _) => 0,
            Rat::Small(a, _) if *a < 0 => -1,
            Rat::Small(..) => 1,
            Rat::Big { neg: true, .. } => -1,
            Rat::Big { neg: false, .. } => 1,
        }
    }

    /// Henrici-reduced addition.
    pub fn add(&self, other: &Self) -> Self {
        if self.is_zero() {
            return other.clone();
        }
        if other.is_zero() {
            return self.clone();
        }
        if let (Rat::Small(p, q), Rat::Small(r, s)) = (self, other) {
            let (p, q, r, s) = (*p, *q, *r, *s);
            if q == s {
                let t = i128::from(p) + i128::from(r);
                if t == 0 {
                    return Rat::Small(0, 1);
                }
                let neg = t < 0;
                let mag = t.unsigned_abs();
                if mag <= u64::MAX as u128 {
                    let m = mag as u64;
                    let g = gcd_u64(m, q);
                    let (nm, nd) = (m / g, q / g);
                    if nm <= i64::MAX as u64 {
                        return Rat::Small(if neg { -(nm as i64) } else { nm as i64 }, nd);
                    }
                    return Rat::from_reduced(neg, Nat::from_u64(nm), Nat::from_u64(nd));
                }
                return Self::from_parts(neg, Nat::from_u128(mag), Nat::from_u64(q))
                    .expect("q > 0");
            }
            let g = gcd_u64(q, s);
            if g == 1 {
                let num = i128::from(p) * i128::from(s) + i128::from(r) * i128::from(q);
                let den = u128::from(q) * u128::from(s);
                return Self::from_reduced(
                    num < 0,
                    Nat::from_u128(num.unsigned_abs()),
                    Nat::from_u128(den),
                );
            }
            let (q1, s1) = (q / g, s / g);
            let t = i128::from(p) * i128::from(s1) + i128::from(r) * i128::from(q1);
            if t == 0 {
                return Rat::Small(0, 1);
            }
            let neg = t < 0;
            let mag = t.unsigned_abs();
            let h = gcd_u64((mag % u128::from(g)) as u64, g);
            let num = mag / u128::from(h);
            let den = u128::from(q1) * u128::from(s / h);
            return Self::from_reduced(neg, Nat::from_u128(num), Nat::from_u128(den));
        }
        // General multi-limb Henrici addition.
        let (neg1, p, q) = self.as_parts();
        let (neg2, r, s) = other.as_parts();
        let g = Nat::gcd(&q, &s);
        let (q1, s1) = if g.is_one() {
            (q.clone(), s.clone())
        } else {
            (q.div_rem(&g).0, s.div_rem(&g).0)
        };
        let mut x = p.mul(&s1);
        let mut y = r.mul(&q1);
        let (neg, t) = if neg1 == neg2 {
            x.add_assign(&y);
            (neg1, x)
        } else if x.cmp_nat(&y).is_lt() {
            y.sub_assign(&x);
            (neg2, y)
        } else {
            x.sub_assign(&y);
            (neg1, x)
        };
        if t.is_zero() {
            return Rat::Small(0, 1);
        }
        if g.is_one() {
            return Self::from_reduced(neg, t, q1.mul(&s1));
        }
        let rem = t.div_rem(&g).1;
        let h = Nat::gcd(&rem, &g);
        if h.is_one() {
            Self::from_reduced(neg, t, q1.mul(&s))
        } else {
            Self::from_reduced(neg, t.div_rem(&h).0, q1.mul(&s.div_rem(&h).0))
        }
    }

    pub fn sub(&self, other: &Self) -> Self {
        self.add(&other.neg())
    }

    /// Henrici-reduced multiplication.
    pub fn mul(&self, other: &Self) -> Self {
        if self.is_zero() || other.is_zero() {
            return Rat::Small(0, 1);
        }
        if let (Rat::Small(p, q), Rat::Small(r, s)) = (self, other) {
            let neg = (*p < 0) != (*r < 0);
            let (pu, ru) = (p.unsigned_abs(), r.unsigned_abs());
            let (q, s) = (*q, *s);
            let g1 = gcd_u64(pu, s);
            let g2 = gcd_u64(q, ru);
            let num = u128::from(pu / g1) * u128::from(ru / g2);
            let den = u128::from(q / g2) * u128::from(s / g1);
            return Self::from_reduced(neg, Nat::from_u128(num), Nat::from_u128(den));
        }
        let (neg1, p, q) = self.as_parts();
        let (neg2, r, s) = other.as_parts();
        let g1 = Nat::gcd(&p, &s);
        let g2 = Nat::gcd(&q, &r);
        let p1 = if g1.is_one() { p } else { p.div_rem(&g1).0 };
        let s1 = if g1.is_one() { s } else { s.div_rem(&g1).0 };
        let q1 = if g2.is_one() { q } else { q.div_rem(&g2).0 };
        let r1 = if g2.is_one() { r } else { r.div_rem(&g2).0 };
        Self::from_reduced(neg1 != neg2, p1.mul(&r1), q1.mul(&s1))
    }

    pub fn div(&self, other: &Self) -> Option<Self> {
        if other.is_zero() {
            return None;
        }
        if self.is_zero() {
            return Some(Rat::Small(0, 1));
        }
        // Reciprocal of `other`, then Henrici multiply.
        let recip = match other {
            Rat::Small(a, b) => {
                let neg = *a < 0;
                let au = a.unsigned_abs();
                if *b <= i64::MAX as u64 {
                    Rat::Small(if neg { -(*b as i64) } else { *b as i64 }, au)
                } else {
                    Rat::Big {
                        neg,
                        num: Nat::from_u64(*b),
                        den: Nat::from_u64(au),
                    }
                }
            }
            Rat::Big { neg, num, den } => Self::from_reduced(*neg, den.clone(), num.clone()),
        };
        Some(self.mul(&recip))
    }

    /// Fixed-point decimal formatting (`0 <= places <= 1000`), round-half-to-even,
    /// suppressing `-0.00`.
    pub fn format(&self, places: i128) -> Result<String, String> {
        if !(0..=1000).contains(&places) {
            return Err("places must be between 0 and 1000".to_string());
        }
        let p = places as usize;
        // Fast path for zero.
        if self.is_zero() {
            if p == 0 {
                return Ok("0".to_string());
            }
            let mut s = String::with_capacity(p + 2);
            s.push_str("0.");
            for _ in 0..p {
                s.push('0');
            }
            return Ok(s);
        }
        // Zero-alloc u128 fast path for inline small rationals with places <= 19.
        if let Rat::Small(a, b) = *self
            && p <= 19
        {
            let neg = a < 0;
            let abs_a = a.unsigned_abs();
            if b == 1 {
                let mut s = if neg {
                    format!("-{abs_a}")
                } else {
                    abs_a.to_string()
                };
                if p > 0 {
                    s.push('.');
                    for _ in 0..p {
                        s.push('0');
                    }
                }
                return Ok(s);
            }
            let scaled = u128::from(abs_a) * u128::from(POW10_U64[p]);
            let (mut q, r) = div_rem_u128_by_u64(scaled, b);
            let twice_r = u128::from(r) << 1;
            let den = u128::from(b);
            if twice_r > den || (twice_r == den && (q & 1) == 1) {
                q += 1;
            }
            return Ok(finish_decimal(neg, q == 0, q.to_string(), p));
        }

        // General multi-limb path.
        let (neg, num, den) = self.as_parts();
        if den.is_one() {
            let mut s = if neg {
                format!("-{}", num.to_decimal())
            } else {
                num.to_decimal()
            };
            if p > 0 {
                s.push('.');
                for _ in 0..p {
                    s.push('0');
                }
            }
            return Ok(s);
        }
        let scaled = if p == 0 {
            num
        } else {
            num.mul(&Nat::pow5(p)).shl_bits(p)
        };
        let (mut q, r) = scaled.div_rem(&den);
        let twice_r = r.shl_bits(1);
        let half = twice_r.cmp_nat(&den);
        if half.is_gt() || (half.is_eq() && q.is_odd()) {
            q.add_u64(1);
        }
        Ok(finish_decimal(neg, q.is_zero(), q.to_decimal(), p))
    }
}

trait PositivePair {
    fn into_positive_parts(self) -> (Nat, Nat, Nat, Nat);
}

impl PositivePair for (&Rat, &Rat) {
    fn into_positive_parts(self) -> (Nat, Nat, Nat, Nat) {
        let (_, a, b) = self.0.as_parts();
        let (_, c, d) = self.1.as_parts();
        (a, b, c, d)
    }
}

/// Divides `u: u128` by `d: u64` (`d >= 2`) via Möller–Granlund 2-by-1 with
/// zero `__udivti3` libcalls.
#[inline]
fn div_rem_u128_by_u64(u: u128, d: u64) -> (u128, u64) {
    debug_assert!(d >= 2);
    let s = d.leading_zeros();
    let dn = d << s;
    let inv = reciprocal_2by1(dn);
    let (u2, u1, u0) = if s == 0 {
        (0u64, (u >> 64) as u64, u as u64)
    } else {
        let lo = u as u64;
        let hi = (u >> 64) as u64;
        (hi >> (64 - s), (hi << s) | (lo >> (64 - s)), lo << s)
    };
    let (q1, r1) = div_rem_2by1(u2, u1, dn, inv);
    let (q0, r0) = div_rem_2by1(r1, u0, dn, inv);
    (((u128::from(q1)) << 64) | u128::from(q0), r0 >> s)
}

fn finish_decimal(neg: bool, zero: bool, digits: String, places: usize) -> String {
    let mut s = if digits.len() <= places {
        let mut padded = String::with_capacity(places + 2);
        for _ in 0..(places + 1 - digits.len()) {
            padded.push('0');
        }
        padded.push_str(&digits);
        padded
    } else {
        digits
    };
    if places > 0 {
        s.insert(s.len() - places, '.');
    }
    if neg && !zero {
        s.insert(0, '-');
    }
    s
}

// ---------------------------------------------------------------------------
// Native C-ABI bridge (`RawRat` + contiguous RC `BigRat` + `RatSum`)
// ---------------------------------------------------------------------------

/// Native 16-byte tagged rational layout. Passed across `extern "C"` ONLY via
/// unpacked `(a, b)` scalars and `*mut RawRat` out-pointers for Win64 ABI safety.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct RawRat {
    pub a: i64,
    pub b: u64,
}

fn pack_meta(neg: bool, num_len: usize, den_len: usize) -> i64 {
    debug_assert!(num_len < (1 << 31) && den_len <= u32::MAX as usize);
    let bits = (u64::from(neg) << 63) | ((num_len as u64) << 32) | (den_len as u64);
    bits as i64
}

fn unpack_meta(length: i64) -> (bool, usize, usize) {
    let bits = length as u64;
    let neg = (bits >> 63) != 0;
    let num_len = ((bits >> 32) & 0x7FFF_FFFF) as usize;
    let den_len = (bits & 0xFFFF_FFFF) as usize;
    (neg, num_len, den_len)
}

/// Decodes a native `(a, b)` pair into a [`Rat`], borrowing any `BigRat` heap node.
unsafe fn decode_raw(a: i64, b: u64) -> Rat {
    if b != 0 {
        return Rat::Small(a, b);
    }
    let ptr = a as usize as *const Header;
    debug_assert!(!ptr.is_null(), "null BigRat passed to arithmetic");
    // SAFETY: `ptr` is a valid `BigRat` allocated by `encode_raw`.
    let (neg, num_len, den_len) = unpack_meta(unsafe { (*ptr).length });
    // SAFETY: `num_len + den_len` `u64` limbs follow `Header`.
    let limbs = unsafe { std::slice::from_raw_parts(ptr.add(1).cast::<u64>(), num_len + den_len) };
    Rat::Big {
        neg,
        num: Nat(limbs[..num_len].to_vec()),
        den: Nat(limbs[num_len..].to_vec()),
    }
}

/// Encodes a [`Rat`] into a [`RawRat`], allocating a single contiguous RC
/// `BigRat` behind [`Header`] when needed.
fn encode_raw(rat: Rat) -> RawRat {
    match rat {
        Rat::Small(a, b) => RawRat { a, b },
        Rat::Big { neg, num, den } => {
            let total = num.0.len() + den.0.len();
            let hdr = accord_alloc(total as i64, size_of::<u64>() as i64);
            // SAFETY: `accord_alloc` allocated `Header` + `total * 8` bytes.
            unsafe {
                (*hdr).length = pack_meta(neg, num.0.len(), den.0.len());
                let dst = hdr.add(1).cast::<u64>();
                std::ptr::copy_nonoverlapping(num.0.as_ptr(), dst, num.0.len());
                std::ptr::copy_nonoverlapping(den.0.as_ptr(), dst.add(num.0.len()), den.0.len());
            }
            RawRat {
                a: hdr as usize as i64,
                b: 0,
            }
        }
    }
}

/// `rat(n: i64) -> Rat`.
///
/// # Safety
///
/// `out` must be a valid writable pointer to [`RawRat`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_rat_from_i64(n: i64, out: *mut RawRat) {
    // SAFETY: caller provides valid `out`.
    unsafe { out.write(encode_raw(Rat::from_i64(n))) };
}

/// `ratio(num: i64, den: i64) -> Rat`; stops on `den == 0`.
///
/// # Safety
///
/// `out` must be a valid writable pointer to [`RawRat`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_rat_ratio(num: i64, den: i64, out: *mut RawRat) {
    match Rat::from_ratio(num, den) {
        Some(r) => unsafe { out.write(encode_raw(r)) },
        None => {
            let msg = "division by zero";
            unsafe { accord_stop(msg.as_ptr(), msg.len()) };
        }
    }
}

/// `parse_rat(text: Text) -> List<Rat>` (length 0 or 1).
///
/// # Safety
///
/// `text` must be a valid `Text` header pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_rat_parse(text: *const Header) -> *mut Header {
    // SAFETY: `text` is a valid `Text`.
    let s = unsafe { borrowed(text) };
    match Rat::parse(&s) {
        None => accord_alloc(0, size_of::<RawRat>() as i64),
        Some(r) => {
            let raw = encode_raw(r);
            let list = accord_alloc(1, size_of::<RawRat>() as i64);
            // SAFETY: `accord_alloc` allocated room for 1 `RawRat` after `Header`.
            unsafe { list.add(1).cast::<RawRat>().write(raw) };
            list
        }
    }
}

/// `format_rat(value: Rat, places: i64) -> Text`; stops if `places` is outside `0..=1000`.
///
/// # Safety
///
/// `(a, b)` must be a valid [`RawRat`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_rat_format(a: i64, b: u64, places: i64) -> *mut Header {
    // SAFETY: caller passes a valid `RawRat`.
    let r = unsafe { decode_raw(a, b) };
    match r.format(i128::from(places)) {
        Ok(s) => owned(&s),
        Err(msg) => unsafe { accord_stop(msg.as_ptr(), msg.len()) },
    }
}

/// Unary negation for `BigRat` (inline negation runs directly in LLVM IR).
///
/// # Safety
///
/// `(a, b)` must be a valid [`RawRat`] and `out` writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_rat_neg(a: i64, b: u64, out: *mut RawRat) {
    let r = unsafe { decode_raw(a, b) };
    unsafe { out.write(encode_raw(r.neg())) };
}

/// Exact rational addition.
///
/// # Safety
///
/// Both operands must be valid [`RawRat`]s and `out` writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_rat_add(a1: i64, b1: u64, a2: i64, b2: u64, out: *mut RawRat) {
    let (x, y) = unsafe { (decode_raw(a1, b1), decode_raw(a2, b2)) };
    unsafe { out.write(encode_raw(x.add(&y))) };
}

/// Exact rational subtraction.
///
/// # Safety
///
/// Both operands must be valid [`RawRat`]s and `out` writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_rat_sub(a1: i64, b1: u64, a2: i64, b2: u64, out: *mut RawRat) {
    let (x, y) = unsafe { (decode_raw(a1, b1), decode_raw(a2, b2)) };
    unsafe { out.write(encode_raw(x.sub(&y))) };
}

/// Exact rational multiplication.
///
/// # Safety
///
/// Both operands must be valid [`RawRat`]s and `out` writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_rat_mul(a1: i64, b1: u64, a2: i64, b2: u64, out: *mut RawRat) {
    let (x, y) = unsafe { (decode_raw(a1, b1), decode_raw(a2, b2)) };
    unsafe { out.write(encode_raw(x.mul(&y))) };
}

/// Exact rational division; stops on division by zero.
///
/// # Safety
///
/// Both operands must be valid [`RawRat`]s and `out` writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_rat_div(a1: i64, b1: u64, a2: i64, b2: u64, out: *mut RawRat) {
    let (x, y) = unsafe { (decode_raw(a1, b1), decode_raw(a2, b2)) };
    match x.div(&y) {
        Some(r) => unsafe { out.write(encode_raw(r)) },
        None => {
            let msg = "division by zero";
            unsafe { accord_stop(msg.as_ptr(), msg.len()) };
        }
    }
}

/// Exact rational comparison (`-1`, `0`, `1`), used as the slow path when
/// either operand is a `BigRat`.
///
/// # Safety
///
/// Both operands must be valid [`RawRat`]s (or both null `0/0` for unset variant fields).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_rat_cmp(a1: i64, b1: u64, a2: i64, b2: u64) -> i32 {
    if b1 == 0 && b2 == 0 && a1 == a2 {
        return 0;
    }
    let (x, y) = unsafe { (decode_raw(a1, b1), decode_raw(a2, b2)) };
    match x.cmp_rat(&y) {
        Ordering::Less => -1,
        Ordering::Equal => 0,
        Ordering::Greater => 1,
    }
}

// ---------------------------------------------------------------------------
// Run-length equal-denominator coalesced online binary splitting (`RatSum`)
// ---------------------------------------------------------------------------

/// Linear accumulator for `sum x in xs [where pred]: expr` over `Rat`.
pub struct RatSum {
    /// Run-length coalescing buffer for consecutive equal inline denominators.
    run_den: u64,
    run_num: i128,
    run_single: Option<Rat>,
    dirty: bool,
    /// 64-slot Henrici-reduced binary-splitting stack (`slots[k]` holds `2^k` items).
    slots: [Option<Rat>; 64],
}

impl RatSum {
    pub fn new() -> Self {
        Self {
            run_den: 0,
            run_num: 0,
            run_single: None,
            dirty: false,
            slots: std::array::from_fn(|_| None),
        }
    }

    fn push_slot(&mut self, mut cur: Rat) {
        for slot in &mut self.slots {
            match slot.take() {
                None => {
                    *slot = Some(cur);
                    return;
                }
                Some(prev) => cur = prev.add(&cur),
            }
        }
    }

    fn flush_run(&mut self) {
        if self.run_den == 0 {
            return;
        }
        if !self.dirty {
            if let Some(single) = self.run_single.take() {
                self.run_den = 0;
                self.push_slot(single);
            }
            return;
        }
        let den = self.run_den;
        let num = self.run_num;
        self.run_den = 0;
        self.run_num = 0;
        self.run_single = None;
        self.dirty = false;
        if num != 0 {
            let neg = num < 0;
            let r = Rat::from_parts(neg, Nat::from_u128(num.unsigned_abs()), Nat::from_u64(den))
                .expect("den > 0");
            self.push_slot(r);
        }
    }

    pub fn push(&mut self, r: Rat) {
        if r.is_zero() {
            return;
        }
        if let Rat::Small(a, b) = r {
            if self.run_den == b
                && let Some(next) = self.run_num.checked_add(i128::from(a))
            {
                self.run_num = next;
                self.run_single = None;
                self.dirty = true;
                return;
            }
            self.flush_run();
            self.run_den = b;
            self.run_num = i128::from(a);
            self.run_single = Some(r);
            self.dirty = false;
        } else {
            self.flush_run();
            self.push_slot(r);
        }
    }

    pub fn finish(mut self) -> Rat {
        self.flush_run();
        let mut total = Rat::Small(0, 1);
        for slot in self.slots.into_iter().flatten() {
            total = total.add(&slot);
        }
        total
    }
}

impl Default for RatSum {
    fn default() -> Self {
        Self::new()
    }
}

/// Allocates a new linear [`RatSum`] accumulator.
#[unsafe(no_mangle)]
pub extern "C" fn accord_rat_sum_new() -> *mut RatSum {
    let ptr = unsafe { malloc(size_of::<RatSum>()) }.cast::<RatSum>();
    if ptr.is_null() {
        crate::halt("out of memory allocating rational sum accumulator");
    }
    unsafe { ptr.write(RatSum::new()) };
    ALIVE.fetch_add(1, AtomicOrdering::Relaxed);
    ptr
}

/// Pushes one borrowed [`RawRat`] into `acc`.
///
/// # Safety
///
/// `acc` must come from [`accord_rat_sum_new`] and `(a, b)` must be a valid [`RawRat`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_rat_sum_push(acc: *mut RatSum, a: i64, b: u64) -> *mut RatSum {
    let r = unsafe { decode_raw(a, b) };
    unsafe { (*acc).push(r) };
    acc
}

/// Consumes `acc`, writes the exact total to `out`, and frees `acc`.
///
/// # Safety
///
/// `acc` must come from [`accord_rat_sum_new`] and not be used afterward; `out` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_rat_sum_finish(acc: *mut RatSum, out: *mut RawRat) {
    let sum = unsafe { acc.read() };
    if ALIVE.fetch_sub(1, AtomicOrdering::Relaxed) <= 0 {
        crate::halt("a value was freed more often than allocated");
    }
    unsafe { free(acc.cast()) };
    unsafe { out.write(encode_raw(sum.finish())) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knuth_algorithm_d_adversarial_vectors() {
        let b_half = 1u64 << 63;
        let b_max = u64::MAX;
        // 1. Minimal D6 add-back trigger (d3=0, d6=1).
        let v1 = Nat(vec![1, 0, b_half]);
        let u1 = Nat(vec![0, 0, b_half, b_half - 1]);
        let (q1, r1) = u1.div_rem(&v1);
        assert_eq!(q1, Nat(vec![b_max - 1]));
        let mut check1 = q1.mul(&v1);
        check1.add_assign(&r1);
        assert_eq!(check1, u1);
        assert!(r1.cmp_nat(&v1).is_lt());

        // 2. Combined D3 + D6 trigger.
        let v2 = Nat(vec![b_max, b_max, b_half]);
        let u2 = Nat(vec![0, b_max, b_half - 2, b_half]);
        let (q2, r2) = u2.div_rem(&v2);
        assert_eq!(q2, Nat(vec![b_max - 1]));
        let mut check2 = q2.mul(&v2);
        check2.add_assign(&r2);
        assert_eq!(check2, u2);
        assert!(r2.cmp_nat(&v2).is_lt());

        // 3. Unclamped qhat == B + 1 vector (2 D3 steps).
        let v3 = Nat(vec![0, b_max, b_half]);
        let u3 = Nat(vec![0, 0, b_max - 1, b_half]);
        let (q3, r3) = u3.div_rem(&v3);
        assert_eq!(q3, Nat(vec![b_max]));
        let mut check3 = q3.mul(&v3);
        check3.add_assign(&r3);
        assert_eq!(check3, u3);
        assert!(r3.cmp_nat(&v3).is_lt());

        // 4. Kolja's v_{n-2} vector.
        let v4 = Nat(vec![1, 0, b_half]);
        let u4 = Nat(vec![0, 0, 0, b_half]);
        let (q4, r4) = u4.div_rem(&v4);
        let mut check4 = q4.mul(&v4);
        check4.add_assign(&r4);
        assert_eq!(check4, u4);
        assert!(r4.cmp_nat(&v4).is_lt());

        // 5. Shift == 0 and shift == 63 normalization.
        for v in [Nat(vec![7, 1u64 << 63]), Nat(vec![7, 1])] {
            let u = Nat(vec![123, 456, 789, 1011]);
            let (q, r) = u.div_rem(&v);
            let mut check = q.mul(&v);
            check.add_assign(&r);
            assert_eq!(check, u);
            assert!(r.cmp_nat(&v).is_lt());
        }
    }

    #[test]
    fn cmp_bit_length_gap_one_counterexample() {
        // 2^130 / (3*2^128 + 1) vs (7*2^128 - 1) / 2^130:
        // bit-length sums are 262 vs 261 (gap +1), yet left < right!
        let a = Rat::from_parts(false, Nat(vec![0, 0, 4]), Nat(vec![1, 0, 3])).unwrap();
        let b =
            Rat::from_parts(false, Nat(vec![u64::MAX, u64::MAX, 6]), Nat(vec![0, 0, 4])).unwrap();
        assert_eq!(a.cmp_rat(&b), Ordering::Less);
        assert_eq!(b.cmp_rat(&a), Ordering::Greater);
    }

    #[test]
    fn format_round_half_to_even_and_negative_zero() {
        assert_eq!(Rat::from_ratio(1, 8).unwrap().format(2).unwrap(), "0.12");
        assert_eq!(Rat::from_ratio(3, 8).unwrap().format(2).unwrap(), "0.38");
        assert_eq!(
            Rat::from_ratio(-1, 1000).unwrap().format(2).unwrap(),
            "0.00"
        );
        assert_eq!(Rat::from_ratio(-1, 200).unwrap().format(2).unwrap(), "0.00");
        assert_eq!(
            Rat::from_ratio(-3, 200).unwrap().format(2).unwrap(),
            "-0.02"
        );
        assert_eq!(Rat::from_ratio(-1, 2).unwrap().format(0).unwrap(), "0");
        assert_eq!(
            Rat::from_ratio(999_995, 1000).unwrap().format(2).unwrap(),
            "1000.00"
        );
        assert_eq!(
            Rat::from_i64(i64::MIN).format(2).unwrap(),
            "-9223372036854775808.00"
        );
        // High-precision places = 1000 tie-to-even at -1 / (2 * 10^1000) -> 0.000...0
        let den = Nat::pow5(1000).shl_bits(1001);
        let tiny = Rat::from_parts(true, Nat::from_u64(1), den).unwrap();
        let formatted = tiny.format(1000).unwrap();
        assert!(formatted.starts_with("0."));
        assert_eq!(formatted.len(), 1002);
        assert!(!formatted.starts_with('-'));
    }

    #[test]
    fn parse_decimals_and_strict_demotion() {
        assert_eq!(Rat::parse("-0.00"), Some(Rat::Small(0, 1)));
        assert_eq!(Rat::parse("1.2500"), Some(Rat::Small(5, 4)));
        assert_eq!(Rat::parse("-3/6"), Some(Rat::Small(-1, 2)));
        assert_eq!(Rat::parse("1/0"), None);
        assert_eq!(Rat::parse("1."), None);
        // Promote beyond 64-bit, then cancel back to inline.
        let big = Rat::from_i64(i64::MAX);
        let sq = big.mul(&big);
        assert!(matches!(sq, Rat::Big { .. }));
        let back = sq.div(&big).unwrap();
        assert_eq!(back, Rat::Small(i64::MAX, 1));
    }

    #[test]
    fn coalesced_binary_splitting_matches_sequential_sum() {
        let mut items = Vec::new();
        // Shared prime denominator run + mixed + harmonic.
        for i in 1..=50 {
            items.push(Rat::from_ratio(i, 997).unwrap());
        }
        for i in 1..=40 {
            items.push(Rat::from_ratio(1, i).unwrap());
        }
        let seq = items.iter().fold(Rat::Small(0, 1), |acc, x| acc.add(x));
        let mut bs = RatSum::new();
        for x in items {
            bs.push(x);
        }
        assert_eq!(bs.finish(), seq);
    }
}
