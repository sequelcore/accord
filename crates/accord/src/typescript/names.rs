//! Every name a module declares. No Accord name holds a `$`, so names that
//! hold one are the writer's, and where the `$` is says whose they are:
//!
//! | Written | What it names |
//! | --- | --- |
//! | `timedOut`, `x_1` | a parameter, a `let` or a pattern's name ([`local`]) |
//! | `$class` | the same, where TypeScript can't spell the name |
//! | `checked$x` | the checked copy of the parameter `x` ([`checked`]) |
//! | `fn$double` | a function's body ([`body`]) |
//! | `Window$in` | a type as the body holds it ([`inside`]) |
//! | `geo$Point`, `Fed$M` | a type the checker named ([`type_name`]) |
//! | `text$length`, `where$`, `ratLess$` | the writer's helpers and variables, and what it imports from the runtime |
//!
//! `fn` and `in` are keywords, so no package has either name and a
//! package's type is never one of the others. [`local`] and [`body`] give
//! two names one spelling only when they are the same name.
//!
//! What a caller sees, an exported function or a field, keeps its plain
//! `camelCase` name ([`declared`], [`super::camel`]).

use crate::syntax::{Body, Expr, Function, Ordered, Owner, Program, Type, UNTIL};

/// The words no module may declare a variable or a function as: those
/// ECMAScript reserves in a module, and the globals TypeScript doesn't let a
/// declaration hide.
fn reserved(word: &str) -> bool {
    matches!(
        word,
        "arguments"
            | "await"
            | "break"
            | "case"
            | "catch"
            | "class"
            | "const"
            | "continue"
            | "debugger"
            | "default"
            | "delete"
            | "do"
            | "else"
            | "enum"
            | "eval"
            | "export"
            | "extends"
            | "false"
            | "finally"
            | "for"
            | "function"
            | "globalThis"
            | "if"
            | "implements"
            | "import"
            | "in"
            | "instanceof"
            | "interface"
            | "let"
            | "new"
            | "null"
            | "package"
            | "private"
            | "protected"
            | "public"
            | "return"
            | "static"
            | "super"
            | "switch"
            | "this"
            | "throw"
            | "true"
            | "try"
            | "typeof"
            | "undefined"
            | "var"
            | "void"
            | "while"
            | "with"
            | "yield"
    )
}

/// Whether TypeScript lets no type be declared as `name`.
pub(super) fn reserved_type(name: &str) -> bool {
    reserved(name)
        || matches!(
            name,
            "any"
                | "bigint"
                | "boolean"
                | "never"
                | "number"
                | "object"
                | "string"
                | "symbol"
                | "unknown"
        )
}

/// The variable for a name of the program's: `camelCase`, with the `_`
/// before a digit kept, so `x_1` and `x1` stay two. A name that isn't
/// `snake_case` or that is reserved is written after a `$`. A name that
/// holds a `$` is the writer's own already.
pub(super) fn local(name: &str) -> String {
    if name.contains('$') {
        return name.to_string();
    }
    let snake = name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && name.split('_').all(|part| !part.is_empty());
    if snake {
        let mut out = String::new();
        for (index, part) in name.split('_').enumerate() {
            let (first, rest) = part.split_at(1);
            if index == 0 {
                out.push_str(first);
            } else if first.starts_with(|c: char| c.is_ascii_digit()) {
                out.push('_');
                out.push_str(first);
            } else {
                out.push_str(&first.to_ascii_uppercase());
            }
            out.push_str(rest);
        }
        if !reserved(&out) {
            return out;
        }
    }
    format!("${}", spelled_out(name))
}

/// `name` in the characters of an identifier: a letter beyond ASCII as its
/// code point, and what the checker puts between names, as in
/// `fold(Chunks, Counter.start, take)`, as one `$`.
fn spelled_out(name: &str) -> String {
    let mut out = String::new();
    let mut between = false;
    for c in name.chars() {
        if !(c.is_alphanumeric() || c == '_') {
            between = true;
            continue;
        }
        if between {
            out.push('$');
            between = false;
        }
        if c.is_ascii() {
            out.push(c);
        } else {
            out += &format!("$u{:x}$", u32::from(c));
        }
    }
    out
}

/// A function's body, which no module exports.
pub(super) fn body(name: &str) -> String {
    if name.chars().all(|c| c.is_alphanumeric() || c == '_') {
        format!("fn${}", local(name))
    } else if let Some((fold, until)) = name.split_once(UNTIL) {
        // Two conditions can differ in an operator alone, so each character
        // an identifier can't hold is written as its code point.
        let mut out = format!("fn${}$until$", spelled_out(fold));
        for c in until.chars() {
            if c.is_ascii_alphanumeric() || c == '_' {
                out.push(c);
            } else {
                out += &format!("$u{:x}$", u32::from(c));
            }
        }
        out
    } else {
        format!("fn${}", spelled_out(name))
    }
}

/// The checked copy of a parameter, which the body and `requires` read.
pub(super) fn checked(name: &str) -> String {
    format!("checked${}", local(name))
}

/// What a message calls a parameter.
pub(super) fn label(name: &str) -> String {
    let local = local(name);
    if local.contains('$') {
        name.to_string()
    } else {
        local
    }
}

/// A field in a destructuring or an object of variables, each variable
/// named by [`local`].
pub(super) fn bound(field: &str) -> String {
    let (property, variable) = (super::camel(field), local(field));
    if property == variable {
        property
    } else {
        format!("{property}: {variable}")
    }
}

/// A type as a module's bodies hold it, when that differs from what a
/// caller sees.
pub(super) fn inside(ty: &str) -> String {
    format!("{ty}$in")
}

/// How a module declares the function it exports as [`wrapper_name`]: what
/// comes before `function`, the name after it, and what follows the
/// declaration. A name a declaration can't have, or that would hide a
/// global the module reads, is given in an `export` of its own.
pub(super) fn declared(name: &str) -> (&'static str, String, String) {
    let public = wrapper_name(name);
    if public.starts_with(|c: char| c.is_ascii_lowercase()) && !reserved(&public) {
        return ("export ", public, String::new());
    }
    let own = format!("export${public}");
    let export = format!("export {{ {own} as {public} }};\n");
    ("", own, export)
}

/// A checked wrapper keeps its local name. Its private body keeps the
/// package qualifier wherever the writer copies it.
pub(super) fn wrapper_name(name: &str) -> String {
    super::camel(name.rsplit('.').next().unwrap_or(name))
}

/// Write `geo.Point` as `geo$Point` and `Fed<M>` as `Fed$M`.
pub(super) fn type_name(name: &str) -> String {
    match name.strip_prefix("Fed<").and_then(|n| n.strip_suffix('>')) {
        Some(machine) => format!("Fed${}", type_name(machine)),
        None => name
            .replace('.', "$")
            .replace('<', "$of$")
            .replace(", ", "$and$")
            .replace('>', "$end$"),
    }
}

/// `program` with every type the checker named as TypeScript spells it.
pub(super) fn spelled(program: &Program) -> Program {
    let mut program = program.clone();
    program
        .functions
        .retain(|f| !f.generic.abstract_definition());
    program.enums.retain(|e| !e.generic.abstract_definition());
    program.records.retain(|r| !r.generic.abstract_definition());
    for e in &mut program.enums {
        e.name = type_name(&e.name);
        e.fields.iter_mut().flatten().for_each(|(_, t)| ty(t));
    }
    for r in &mut program.records {
        r.name = type_name(&r.name);
        r.fields.iter_mut().for_each(|(_, t)| ty(t));
    }
    program.functions.iter_mut().for_each(function);
    for machine in &mut program.machines {
        machine.name = type_name(&machine.name);
        machine.state.iter_mut().for_each(|(_, t)| ty(t));
        machine
            .inits
            .iter_mut()
            .chain(&mut machine.events)
            .chain(&mut machine.observers)
            .for_each(function);
        machine
            .invariants
            .iter_mut()
            .for_each(|c| expr(&mut c.expr));
    }
    program
}

fn function(f: &mut Function) {
    f.params.iter_mut().for_each(|(_, t)| ty(t));
    ty(&mut f.ret);
    f.clauses.iter_mut().for_each(|c| expr(&mut c.expr));
    match &mut f.body {
        Body::Expr(body) => expr(body),
        Body::Decide(rows, _) => {
            for row in rows {
                row.condition.iter_mut().for_each(expr);
                expr(&mut row.result);
            }
        }
        Body::Runtime | Body::Fold(_) => {}
    }
}

fn ty(t: &mut Type) {
    match t {
        Type::Enum(name) | Type::Record(name) => *name = type_name(name),
        Type::List(element) | Type::Set(element) => ty(element),
        Type::Map(key, value) => {
            ty(key);
            ty(value);
        }
        _ => {}
    }
}

fn ordered(o: &mut Ordered) {
    ty(&mut o.ty);
    for (name, _) in &mut o.ranks {
        *name = type_name(name);
    }
}

fn expr(e: &mut Expr) {
    match e {
        Expr::Variant(owner, ..) | Expr::Construct(owner, ..) | Expr::Is(_, owner, _) => {
            *owner = type_name(owner);
        }
        Expr::Record(name, ..) => *name = type_name(name),
        Expr::Field(_, Some(Owner::Variant(owner, _) | Owner::Record(owner)), ..) => {
            *owner = type_name(owner);
        }
        Expr::List(_, Some(t), _) | Expr::Let(_, Some(t), ..) => ty(t),
        Expr::Order(_, _, _, o) => ordered(o),
        Expr::Keyed(_, _, o, _) => ordered(o),
        Expr::Build(build) => {
            if let Some(t) = &mut build.element {
                ty(t);
            }
            if let Some(t) = &mut build.body_type {
                ty(t);
            }
            if let Some(o) = &mut build.order {
                ordered(o);
            }
        }
        _ => {}
    }
    for child in e.children_mut() {
        expr(child);
    }
}

#[cfg(test)]
mod tests {
    use super::{body, bound, checked, declared, label, local};

    #[test]
    fn two_names_never_share_a_variable() {
        let names = [
            "x",
            "x1",
            "x_1",
            "x_1_",
            "_x_1",
            "x__1",
            "x_a",
            "xa",
            "xA",
            "x_A",
            "X",
            "_",
            "__",
            "_x",
            "x_",
            "class",
            "Class",
            "é",
            "ñ",
            "ue9",
            "é_x",
            "BigInt",
            "undefined",
            "global_this",
            "match!1",
            "match_1",
        ];
        for (index, a) in names.iter().enumerate() {
            for b in &names[..index] {
                assert_ne!(local(a), local(b), "{a} and {b}");
                assert_ne!(body(a), body(b), "{a} and {b}");
            }
            // The writer's variables end in a `$` or hold one inside.
            let variable = local(a);
            assert!(!variable.trim_start_matches('$').is_empty(), "{a}");
            assert!(variable.starts_with('$') || !variable.contains('$'), "{a}");
        }
    }

    #[test]
    fn two_folds_over_one_step_have_two_bodies() {
        let names = [
            "fold(Items, r = seen(a: r, x: item))",
            "fold(Items, r = seen(b: r, x: item))",
            "fold(Items, r = seen(a: r, y: item))",
            "fold(Items, r = seen(a: r, x: item) until r.n < 3)",
            "fold(Items, r = seen(a: r, x: item) until r.n > 3)",
            "fold(Items, r = seen(a: r, x: item) until (r.n + 1) * 2 == 3)",
            "fold(Items, r = seen(a: r, x: item) until r.n + (1 * 2) == 3)",
            "fold(Items, r = seen(a: r, x: item) until r.t == \"\u{e9}\")",
            "fold(Items, r = seen(a: r, x: item) until r.t == \"ue9\")",
        ];
        for (index, a) in names.iter().enumerate() {
            for b in &names[..index] {
                assert_ne!(body(a), body(b), "{a} and {b}");
            }
        }
    }

    #[test]
    fn a_plain_name_stays_camel_case() {
        assert_eq!(local("timed_out"), "timedOut");
        assert_eq!(local("sha256"), "sha256");
        assert_eq!(local("x_1"), "x_1");
        assert_eq!(body("timed_out"), "fn$timedOut");
        assert_eq!(body("geo.double"), "fn$geo$double");
        assert_eq!(
            body("fold(Chunks, Counter.start, take)"),
            "fn$fold$Chunks$Counter$start$take"
        );
        assert_eq!(
            body("fold(Items, r = seen(r: r, name: item))"),
            "fn$fold$Items$r$seen$r$r$name$item"
        );
        assert_eq!(checked("half"), "checked$half");
    }

    #[test]
    fn a_reserved_word_is_a_variable_and_an_export_and_stays_itself_in_messages() {
        assert_eq!(local("class"), "$class");
        assert_eq!(label("class"), "class");
        assert_eq!(bound("class"), "class: $class");
        assert_eq!(bound("timed_out"), "timedOut");
        assert_eq!(bound("x_1"), "x1: x_1");
        assert_eq!(
            declared("delete"),
            (
                "",
                "export$delete".to_string(),
                "export { export$delete as delete };\n".to_string()
            )
        );
        assert_eq!(declared("geo.round_2").1, "round2");
    }
}
