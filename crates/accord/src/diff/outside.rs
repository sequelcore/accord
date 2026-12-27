//! The names code outside Accord reads in a function's values. A proof reads
//! variants and fields by position, so the solvers can't tell a swapped name
//! from a harmless one: these are compared as written.

use crate::syntax::{Function, Program, Type};

/// The outside names of one type a signature reaches.
struct Names {
    /// Whether the type is `pub`: no other type is read outside.
    public: bool,
    /// Each variant's value and its fields, or a record's fields, in order.
    names: Vec<String>,
}

/// Whether `new` gives a value another name outside than `old` did. Both
/// signatures must have the same shape, so their types pair by position.
pub(super) fn renamed(old: (&Program, &Function), new: (&Program, &Function)) -> bool {
    signature(old)
        .iter()
        .zip(&signature(new))
        .any(|(a, b)| a.public && a.names != b.names)
}

/// The types `function` takes and gives, each once, in order of first use.
fn signature((program, function): (&Program, &Function)) -> Vec<Names> {
    let (mut seen, mut out) = (Vec::new(), Vec::new());
    for (_, ty) in &function.params {
        reach(ty, program, &mut seen, &mut out);
    }
    reach(&function.ret, program, &mut seen, &mut out);
    out
}

fn reach<'a>(ty: &'a Type, program: &'a Program, seen: &mut Vec<&'a Type>, out: &mut Vec<Names>) {
    match ty {
        Type::List(item) | Type::Set(item) => reach(item, program, seen, out),
        Type::Map(key, value) => {
            reach(key, program, seen, out);
            reach(value, program, seen, out);
        }
        Type::Enum(name) if !seen.contains(&ty) => {
            seen.push(ty);
            let Some(e) = program.enums.iter().find(|e| e.name == *name) else {
                return;
            };
            let mut names = Vec::new();
            for (variant, fields) in e.variants.iter().zip(&e.fields) {
                names.push(e.text(variant));
                names.extend(fields.iter().map(|(field, _)| field.clone()));
            }
            out.push(Names {
                public: e.public,
                names,
            });
            for (_, field) in e.fields.iter().flatten() {
                reach(field, program, seen, out);
            }
        }
        Type::Record(name) if !seen.contains(&ty) => {
            seen.push(ty);
            let Some(r) = program.records.iter().find(|r| r.name == *name) else {
                return;
            };
            out.push(Names {
                public: r.public,
                names: r.fields.iter().map(|(field, _)| field.clone()).collect(),
            });
            for (_, field) in &r.fields {
                reach(field, program, seen, out);
            }
        }
        _ => {}
    }
}
