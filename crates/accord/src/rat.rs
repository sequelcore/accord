//! Exact fractions. Magnitudes use little-endian decimal digits, with no
//! high zeros. Long division therefore takes at most nine subtractions per digit.
use crate::syntax::{Arith, Type, Width};
use std::cmp::Ordering;

pub(crate) const BUILT_INS: [&str; 4] = ["rat", "ratio", "parse_rat", "format_rat"];

pub(crate) fn signature(name: &str) -> (Vec<(&'static str, Type)>, Type) {
    let int = Type::Int(Width::I64);
    match name {
        "rat" => (vec![("n", int)], Type::Rat),
        "ratio" => (vec![("num", int.clone()), ("den", int)], Type::Rat),
        "parse_rat" => (vec![("text", Type::Text)], Type::List(Box::new(Type::Rat))),
        "format_rat" => (vec![("value", Type::Rat), ("places", int)], Type::Text),
        _ => unreachable!("checked rational operation"),
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct Nat(Vec<u8>);
impl Nat {
    fn trim(&mut self) {
        while self.0.last() == Some(&0) {
            self.0.pop();
        }
    }
    fn parse(s: &str) -> Option<Self> {
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let mut n = Self(s.bytes().rev().map(|b| b - b'0').collect());
        n.trim();
        Some(n)
    }
    fn digits(&self) -> String {
        if self.zero() {
            return "0".into();
        }
        self.0.iter().rev().map(|d| char::from(b'0' + d)).collect()
    }
    fn zero(&self) -> bool {
        self.0.is_empty()
    }
    fn cmp(&self, b: &Self) -> Ordering {
        self.0
            .len()
            .cmp(&b.0.len())
            .then_with(|| self.0.iter().rev().cmp(b.0.iter().rev()))
    }
    fn add(&mut self, b: &Self) {
        self.0.resize(self.0.len().max(b.0.len()), 0);
        let mut carry = 0;
        for (i, d) in self.0.iter_mut().enumerate() {
            let t = *d + b.0.get(i).copied().unwrap_or(0) + carry;
            *d = t % 10;
            carry = t / 10;
        }
        if carry != 0 {
            self.0.push(carry)
        }
    }
    fn sub(&mut self, b: &Self) {
        debug_assert!(!self.cmp(b).is_lt());
        let mut borrow = 0;
        for (i, d) in self.0.iter_mut().enumerate() {
            let t = 10 + *d - b.0.get(i).copied().unwrap_or(0) - borrow;
            *d = t % 10;
            borrow = u8::from(t < 10);
        }
        self.trim()
    }
    fn mul(&self, b: &Self) -> Self {
        let mut out = Self(vec![0; self.0.len() + b.0.len()]);
        for (i, x) in self.0.iter().enumerate() {
            let mut carry = 0;
            for (j, y) in b.0.iter().enumerate() {
                let t = x * y + carry + out.0[i + j];
                out.0[i + j] = t % 10;
                carry = t / 10;
            }
            out.0[i + b.0.len()] = carry;
        }
        out.trim();
        out
    }
    fn div(&self, b: &Self) -> (Self, Self) {
        assert!(!b.zero());
        let mut q = Self(vec![0; self.0.len()]);
        let mut rem = Self::default();
        for (i, &digit) in self.0.iter().enumerate().rev() {
            rem.0.insert(0, digit);
            rem.trim();
            while !rem.cmp(b).is_lt() {
                rem.sub(b);
                q.0[i] += 1;
            }
        }
        q.trim();
        (q, rem)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Rat {
    negative: bool,
    n: Nat,
    d: Nat,
}
impl Rat {
    fn new(negative: bool, n: Nat, d: Nat) -> Option<Self> {
        if d.zero() {
            return None;
        }
        let (mut a, mut b) = (n.clone(), d.clone());
        while !b.zero() {
            let rem = a.div(&b).1;
            a = b;
            b = rem;
        }
        Some(Self {
            negative: negative && !n.zero(),
            n: n.div(&a).0,
            d: d.div(&a).0,
        })
    }
    pub(crate) fn integer(n: i128) -> Self {
        Self {
            negative: n < 0,
            n: Nat(n
                .unsigned_abs()
                .to_string()
                .trim_start_matches('0')
                .bytes()
                .rev()
                .map(|d| d - b'0')
                .collect()),
            d: Nat(vec![1]),
        }
    }
    pub(crate) fn parse(s: &str) -> Option<Self> {
        let neg = s.starts_with('-');
        let s = s.strip_prefix('-').unwrap_or(s);
        if let Some((a, b)) = s.split_once('/') {
            return Self::new(neg, Nat::parse(a)?, Nat::parse(b)?);
        }
        if let Some((a, b)) = s.split_once('.') {
            if a.is_empty() || b.is_empty() {
                return None;
            }
            return Self::new(
                neg,
                Nat::parse(&format!("{a}{b}"))?,
                Nat::parse(&format!("1{}", "0".repeat(b.len())))?,
            );
        }
        Self::new(neg, Nat::parse(s)?, Nat(vec![1]))
    }
    pub(crate) fn parts(&self) -> (String, String) {
        (
            format!(
                "{}{}",
                if self.negative { "-" } else { "" },
                self.n.digits()
            ),
            self.d.digits(),
        )
    }
    pub(crate) fn zero(&self) -> bool {
        self.n.zero()
    }
    pub(crate) fn neg(mut self) -> Self {
        self.negative ^= !self.zero();
        self
    }
    pub(crate) fn cmp(&self, b: &Self) -> Ordering {
        let cmp = self.n.mul(&b.d).cmp(&b.n.mul(&self.d));
        b.negative
            .cmp(&self.negative)
            .then(if self.negative { cmp.reverse() } else { cmp })
    }
    pub(crate) fn calc(&self, op: Arith, b: &Self) -> Result<Self, String> {
        let sign = self.negative != b.negative;
        match op {
            Arith::Mul => Self::new(sign, self.n.mul(&b.n), self.d.mul(&b.d)),
            Arith::Div => Self::new(sign, self.n.mul(&b.d), self.d.mul(&b.n)),
            Arith::Add | Arith::Sub => {
                let (mut x, mut y) = (self.n.mul(&b.d), b.n.mul(&self.d));
                let mut neg = self.negative;
                if sign == (op == Arith::Sub) {
                    x.add(&y)
                } else if x.cmp(&y).is_lt() {
                    y.sub(&x);
                    x = y;
                    neg = !neg
                } else {
                    x.sub(&y)
                }
                Self::new(neg, x, self.d.mul(&b.d))
            }
        }
        .ok_or_else(|| "division by zero".into())
    }
    pub(crate) fn format(&self, places: i128) -> Result<String, String> {
        if !(0..=1000).contains(&places) {
            return Err("places must be between 0 and 1000".into());
        }
        let p = places as usize;
        let mut scaled = self.n.clone();
        scaled.0.splice(..0, std::iter::repeat_n(0, p));
        let (mut q, r) = scaled.div(&self.d);
        let half = r.mul(&Nat(vec![2])).cmp(&self.d);
        if half.is_gt() || half.is_eq() && q.0.first().is_some_and(|d| d % 2 == 1) {
            q.add(&Nat(vec![1]))
        }
        let mut s = format!("{:0>width$}", q.digits(), width = p + 1);
        if p > 0 {
            s.insert(s.len() - p, '.')
        }
        if self.negative && !q.zero() {
            s.insert(0, '-')
        }
        Ok(s)
    }
}
