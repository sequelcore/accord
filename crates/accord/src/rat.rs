//! Exact fractions for the interpreter, backed by [`accord_runtime::rat::Rat`]
//! so the interpreter and native executables share one canonical implementation.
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

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Rat(accord_runtime::rat::Rat);

impl Rat {
    pub(crate) fn integer(n: i128) -> Self {
        Self(accord_runtime::rat::Rat::from_i128(n))
    }

    pub(crate) fn parse(s: &str) -> Option<Self> {
        accord_runtime::rat::Rat::parse(s).map(Self)
    }

    pub(crate) fn parts(&self) -> (String, String) {
        self.0.parts()
    }

    pub(crate) fn zero(&self) -> bool {
        self.0.is_zero()
    }

    pub(crate) fn neg(self) -> Self {
        Self(self.0.neg())
    }

    pub(crate) fn cmp(&self, b: &Self) -> Ordering {
        self.0.cmp_rat(&b.0)
    }

    pub(crate) fn calc(&self, op: Arith, b: &Self) -> Result<Self, String> {
        match op {
            Arith::Add => Ok(Self(self.0.add(&b.0))),
            Arith::Sub => Ok(Self(self.0.sub(&b.0))),
            Arith::Mul => Ok(Self(self.0.mul(&b.0))),
            Arith::Div => self
                .0
                .div(&b.0)
                .map(Self)
                .ok_or_else(|| "division by zero".into()),
        }
    }

    pub(crate) fn format(&self, places: i128) -> Result<String, String> {
        self.0.format(places)
    }

    #[cfg(test)]
    pub(crate) fn inner(&self) -> &accord_runtime::rat::Rat {
        &self.0
    }
}
