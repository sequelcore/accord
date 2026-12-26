//! A definition's identity is its meaning, not its names. Each function is
//! normalized before any obligation is generated: parameters become `p0`,
//! `p1`, ..., the functions it calls `f0`, `f1`, ... in order of first call,
//! the enums it uses become `E0`, `E1`, ... in order of first use, and their
//! variants `v0`, `v1`, ... by position. Obligations come from the normalized
//! function, so a rename changes no script, and a script declares only the
//! enums its function and its callees' contracts use.
//!
//! A caller relies on its callees' contracts. Changing a body alone preserves
//! a caller's proof unless it changes whether calls can reach the runtime
//! and therefore need separate evaluation numbers.
//!
//! What the solvers say about a normalized function is translated back to
//! source names only for people to read.

mod normalize;
mod source;

use normalize::{Renamer, canonical, enum_shape, record_shape};
use sha2::{Digest, Sha256};

use crate::syntax::{Body, Enum, Expr, Function, Program, Record};

/// One function, normalized, with what's needed to read results back.
pub(crate) struct Unit<'a> {
    /// The normalized function first, then every function it calls, directly
    /// or not, as `f0`, `f1`, ...; its direct callees come first among them.
    /// Its enums are those the function and its direct callees' contracts
    /// use, the only ones a script declares. After the callees comes the
    /// `until` of each `fold` it holds, as a function of its own
    /// ([`Renamer::stop`]): the function's obligations read it.
    pub program: Program,
    /// The function as written.
    pub source: &'a Function,
    /// A single call number cannot distinguish successive iterations.
    pub repeated_effect: bool,
    /// Each normalized enum's source declaration, by index, including those
    /// only a callee's body uses.
    enums: Vec<&'a Enum>,
    /// Each normalized record's source declaration, by index.
    records: Vec<&'a Record>,
    /// The source name of each normalized callee, by index.
    pub callees: Vec<String>,
    /// The hash of every callee's body, directly called or not, which a
    /// replayed model depends on; empty when it calls nothing.
    pub callee_bodies: String,
    /// The hash of the normalized function, its direct callees' contracts and
    /// what its `fold`s pass their steps and stop at: its definition's
    /// identity.
    pub hash: String,
}

/// SHA-256 of `text`, in hex.
pub(crate) fn hash(text: &str) -> String {
    hash_bytes(text.as_bytes())
}

/// SHA-256 of `bytes`, in hex.
pub(crate) fn hash_bytes(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Every function of a checked program, normalized, in source order.
pub(crate) fn units(program: &Program) -> Vec<Unit<'_>> {
    program
        .functions
        .iter()
        .filter(|source| !source.is_runtime() && source.generic.instance.is_none())
        .map(|source| unit(program, source))
        .collect()
}

/// `source` normalized, with the functions of `program` it calls. `source`
/// needn't be among them: a machine's function is analysed with its
/// invariants, and called without them.
pub(crate) fn unit<'a>(program: &'a Program, source: &'a Function) -> Unit<'a> {
    let mut renamer = Renamer {
        program,
        enums: Vec::new(),
        records: Vec::new(),
        functions: Vec::new(),
    };
    let mut function = renamer.contract(source);
    let mut numbered = 0;
    let mut repeated_effect = number_effectful_calls(program, &mut function, &mut numbered);
    renamer.body(&mut function, &source.params);
    // A function that calls itself takes the name its calls give it, so
    // they name it rather than a copy of its contract.
    if let Some(index) = renamer
        .functions
        .iter()
        .position(|f| std::ptr::eq(*f, source))
    {
        function.name = format!("f{index}");
    }
    // The direct callees' contracts, then every callee's body: the
    // enums found before the bodies are the ones a script declares.
    let direct = renamer.functions.len();
    let mut callees: Vec<Function> = (0..direct)
        .map(|index| {
            let callee = renamer.functions[index];
            let mut normalized = renamer.contract(callee);
            normalized.name = format!("f{index}");
            normalized
        })
        .collect();
    let folds = renamer.clone().folds(direct);
    let mut stops = Vec::new();
    for (index, callee) in callees.iter_mut().enumerate() {
        let traversal = renamer.functions[index];
        let taken = source.params.len();
        if let Some((stop, repeated)) = renamer.stop(traversal, callee, taken, numbered) {
            repeated_effect |= repeated;
            stops.push(stop);
        }
    }
    // A script that reads an `until` declares its step and what it calls, so
    // the types their contracts use are declared too.
    if !stops.is_empty() {
        while callees.len() < renamer.functions.len() {
            let index = callees.len();
            let mut normalized = renamer.contract(renamer.functions[index]);
            normalized.name = format!("f{index}");
            callees.push(normalized);
        }
    }
    let visible = renamer.enums.len();
    let visible_records = renamer.records.len();
    let mut index = 0;
    while index < renamer.functions.len() {
        let callee = renamer.functions[index];
        if index >= callees.len() {
            let mut normalized = renamer.contract(callee);
            normalized.name = format!("f{index}");
            callees.push(normalized);
        }
        number_effectful_calls(program, &mut callees[index], &mut 0);
        renamer.body(&mut callees[index], &callee.params);
        // A `fold` rests on its step and on what its `until` calls.
        if matches!(callee.body, Body::Fold(_)) {
            for name in crate::check::body_callees(callee) {
                renamer.function_index(&name);
            }
        }
        index += 1;
    }
    let enums: Vec<Enum> = (0..visible).map(|i| renamer.enumeration(i)).collect();
    let records: Vec<Record> = (0..visible_records).map(|i| renamer.record(i)).collect();
    let mut text = String::from("(fn");
    text.extend(enums.iter().map(enum_shape));
    text.extend(records.iter().map(record_shape));
    text += &canonical(&function, true);
    for callee in &callees[..direct] {
        text += &format!(" (callee {}{})", callee.name, canonical(callee, false));
    }
    // What its names past the direct callees mean is written with it.
    if !folds.is_empty() {
        text += &format!(" (folds{folds})");
    }
    // A spec function is its own definition: whatever calls it, directly
    // or through another, is proved through its body.
    for callee in callees.iter().filter(|c| c.spec) {
        text += &format!(" (spec {}{})", callee.name, canonical(callee, true));
    }
    let hash = hash(&(text + ")"));
    let callee_names = renamer
        .functions
        .iter()
        .map(|f| f.origin().to_owned())
        .collect();
    let callee_bodies = if callees.is_empty() {
        String::new()
    } else {
        self::hash(
            &callees
                .iter()
                .map(|c| format!("(callee {}{})", c.name, canonical(c, true)))
                .collect::<String>(),
        )
    };
    let mut functions = vec![function];
    functions.extend(callees);
    functions.extend(stops);
    Unit {
        program: Program {
            runtime_types: program.runtime_types.clone(),
            enums,
            records,
            functions,
            machines: Vec::new(),
            examples: Vec::new(),
            machine_examples: Vec::new(),
        },
        source,
        repeated_effect,
        enums: renamer.enums,
        records: renamer.records,
        callees: callee_names,
        callee_bodies,
        hash,
    }
}

/// Even a runtime declaration without effects promises only its result type.
/// Follow wrappers of such declarations too, including recursive functions.
pub(crate) fn may_vary(program: &Program, function: &Function) -> bool {
    let mut pending = vec![function];
    let mut seen = std::collections::HashSet::new();
    while let Some(f) = pending.pop() {
        if f.is_runtime() || !f.effects.is_empty() {
            return true;
        }
        if seen.insert(&f.name) {
            for name in crate::check::body_callees(f) {
                if let Some(callee) = program.functions.iter().find(|c| c.name == name) {
                    pending.push(callee);
                }
            }
        }
    }
    false
}

/// Number before inlining so copies of a binding share one evaluation,
/// from `next`, which becomes the number after the last.
/// Detect repeated calls here too: a binding outside a quantifier can be
/// read inside it without repeating the call.
fn number_effectful_calls(program: &Program, function: &mut Function, next: &mut usize) -> bool {
    fn number(program: &Program, expr: &mut Expr, next: &mut usize, repeated: &mut bool) {
        if let Expr::Quantified(_, _, range, condition, _) = expr {
            number(program, range.list_mut(), next, repeated);
            let before = *next;
            number(program, condition, next, repeated);
            *repeated |= *next != before;
            return;
        }
        if let Expr::Call(name, _, site) = expr
            && program
                .functions
                .iter()
                .any(|f| f.name == *name && may_vary(program, f))
        {
            site.call = Some(*next);
            *next += 1;
        }
        for child in expr.children_mut() {
            number(program, child, next, repeated);
        }
    }
    let mut repeated = false;
    let mut visit = |expr: &mut Expr| number(program, expr, next, &mut repeated);
    match &mut function.body {
        Body::Runtime | Body::Fold(_) => {}
        Body::Expr(body) => visit(body),
        Body::Decide(rows, _) => {
            for row in rows {
                if let Some(condition) = &mut row.condition {
                    visit(condition);
                }
                visit(&mut row.result);
            }
        }
    }
    repeated
}

#[cfg(test)]
mod tests {
    use super::{hash, units};
    use crate::{check, obligation, syntax};

    /// Each function's name, its definition hash and its obligations' keys.
    fn identities(source: &str) -> Vec<(String, String, Vec<String>)> {
        let mut program = syntax::parse(source).expect("parses");
        check::check(&mut program, &[]).expect("checks");
        units(&program)
            .iter()
            .map(|unit| {
                let keys = obligation::unit_obligations(&unit.program)
                    .iter()
                    .map(|o| hash(&o.script))
                    .collect();
                (unit.source.name.clone(), unit.hash.clone(), keys)
            })
            .collect()
    }

    fn without_names(source: &str) -> Vec<(String, Vec<String>)> {
        identities(source)
            .into_iter()
            .map(|(_, hash, keys)| (hash, keys))
            .collect()
    }

    const ORIGINAL: &str = "enum Light { Red, Amber, Green }

fn next(light: Light) -> Light
    ensures result != light
decide {
    | light == Red   => Green
    | light == Green => Amber
    | otherwise      => Red
}

fn add(a: i32, b: i32) -> i32
    requires a + b < 100 and a + b > 0
    ensures result == a + b
{
    a + b
}
";

    #[test]
    fn no_rename_changes_any_identity() {
        let renamed = "// Every name differs; nothing it means does.
enum Signal { Stop, Wait, Go }

fn advance(s: Signal) -> Signal
    intent \"Moves to the next signal.\"
    ensures result != s
decide {
    | s == Stop => Go
    | s == Go   => Wait
    | otherwise => Stop
}

fn sum(x: i32, y: i32) -> i32
    requires x + y < 100 and x + y > 0
    ensures result == x + y
{
    x + y
}
";
        assert_eq!(without_names(ORIGINAL), without_names(renamed));
    }

    const CALLS: &str = "fn successor(n: i32) -> i32
    requires n < 100
    ensures result == n + 1
{
    n + 1
}

fn twice(n: i32) -> i32
    requires n >= 0 and n < 50
    ensures result == n + 2
{
    successor(successor(n))
}
";

    #[test]
    fn a_callee_body_change_leaves_its_callers_identity() {
        let changed = CALLS.replace("    n + 1\n}", "    1 + n\n}");
        let (before, after) = (identities(CALLS), identities(&changed));
        assert_ne!(before[0].1, after[0].1, "`successor`'s definition changed");
        assert_eq!(before[1], after[1], "`twice` relies only on its contract");
        let bodies = |source: &str| {
            let mut program = syntax::parse(source).expect("parses");
            check::check(&mut program, &[]).expect("checks");
            units(&program)[1].callee_bodies.clone()
        };
        assert_ne!(
            bodies(CALLS),
            bodies(&changed),
            "what a replayed model depends on did change"
        );
    }

    #[test]
    fn a_callee_contract_change_changes_its_callers_identity() {
        let weaker = CALLS.replace("ensures result == n + 1", "ensures result > n");
        let (before, after) = (identities(CALLS), identities(&weaker));
        assert_ne!(before[1].1, after[1].1);
        assert_ne!(before[1].2, after[1].2);
    }

    #[test]
    fn renaming_a_callee_changes_no_identity() {
        let renamed = CALLS.replace("successor", "next");
        assert_eq!(without_names(CALLS), without_names(&renamed));
    }

    const RECURSIVE: &str = "fn steps(n: i32) -> i32
    requires n >= 0
    decreases n
    ensures result == n
{
    if n == 0 { 0 } else { steps(n - 1) + 1 }
}

fn twice(n: i32) -> i32
    requires n >= 0 and n < 1000
    ensures result == n
{
    steps(n)
}
";

    #[test]
    fn renaming_a_function_that_calls_itself_changes_no_identity() {
        let renamed = RECURSIVE.replace("steps", "walk");
        assert_eq!(without_names(RECURSIVE), without_names(&renamed));
    }

    #[test]
    fn a_measure_change_leaves_its_callers_identity() {
        let other = RECURSIVE.replace("decreases n\n", "decreases n + 1\n");
        let (before, after) = (identities(RECURSIVE), identities(&other));
        assert_ne!(before[0].1, after[0].1);
        assert_ne!(before[0].2, after[0].2);
        assert_eq!(before[1].1, after[1].1);
        assert_eq!(before[1].2, after[1].2);
    }

    const SPEC: &str = "spec fn first_true(xs: List<Bool>, k: i64) -> i64
    decreases length(xs) - k
{
    if k < 0 or k >= length(xs) { k } else if xs[k] { k } else { first_true(xs: xs, k: k + 1) }
}

spec fn found(xs: List<Bool>, k: i64) -> Bool
{
    first_true(xs: xs, k: k) < length(xs)
}

fn find(xs: List<Bool>, k: i64) -> i64
    requires 0 <= k and k <= length(xs)
    decreases length(xs) - k
    ensures result == first_true(xs: xs, k: k)
    ensures found(xs: xs, k: k) implies result < length(xs)
{
    if k == length(xs) { k } else if xs[k] { k } else { find(xs: xs, k: k + 1) }
}
";

    #[test]
    fn renaming_a_spec_function_changes_no_identity() {
        let renamed = SPEC.replace("first_true", "first_set");
        assert_eq!(without_names(SPEC), without_names(&renamed));
    }

    #[test]
    fn a_spec_function_body_change_changes_its_callers_identity() {
        // `found` calls `first_true`, so `find` reaches it twice.
        let other = SPEC.replace("else if xs[k] { k }", "else if xs[k] { k + 1 }");
        let (before, after) = (identities(SPEC), identities(&other));
        for index in 0..3 {
            assert_ne!(before[index].1, after[index].1, "{}", before[index].0);
        }
        let changed_found = SPEC.replace("< length(xs)\n}", "<= length(xs)\n}");
        let after = identities(&changed_found);
        assert_eq!(before[0].1, after[0].1);
        assert_ne!(before[1].1, after[1].1);
        assert_ne!(before[2].1, after[2].1);
    }

    #[test]
    fn a_spec_function_differs_from_a_function_with_its_body() {
        let source = "spec fn step(n: i64) -> i64
{
    n + 1
}
";
        let code = "fn step(n: i64) -> i64
{
    n + 1
}
";
        assert_ne!(identities(source)[0].1, identities(code)[0].1);
    }

    const STRUCTURED: &str = "enum Bound { Open, Below(limit: i64), Between(low: i64, high: i64) }

record Window {
    bound: Bound,
    size: i64,
    note: Bool,
}

fn admits(w: Window, n: i64) -> Bool
    ensures w.bound == Open implies result
{
    match w.bound {
        | Open                     => true
        | Below(limit)             => n < limit and n < w.size
        | Between(low: a, high: b) => a <= n and n <= b
    }
}
";

    #[test]
    fn renaming_a_record_its_fields_or_a_match_binding_changes_no_identity() {
        let renamed = STRUCTURED
            .replace("Window", "Frame")
            .replace("bound", "edge")
            .replace("size", "width")
            .replace("limit", "most")
            .replace("low: a", "low: least")
            .replace("a <=", "least <=")
            .replace("Bound", "Range");
        assert_eq!(without_names(STRUCTURED), without_names(&renamed));
    }

    #[test]
    fn a_field_type_or_order_is_part_of_the_meaning() {
        let other = STRUCTURED.replace("note: Bool", "note: Text");
        assert_ne!(identities(STRUCTURED)[0].1, identities(&other)[0].1);
        let reordered = STRUCTURED.replace(
            "    bound: Bound,\n    size: i64,",
            "    size: i64,\n    bound: Bound,",
        );
        assert_ne!(identities(STRUCTURED)[0].1, identities(&reordered)[0].1);
    }

    #[test]
    fn a_body_change_changes_only_its_own_function() {
        let changed = ORIGINAL.replace("    a + b\n}", "    b + a\n}");
        let (before, after) = (identities(ORIGINAL), identities(&changed));
        assert_eq!(before[0], after[0], "`next` is untouched");
        assert_ne!(before[1].1, after[1].1, "`add`'s definition changed");
        assert_ne!(before[1].2, after[1].2, "and so did its evidence keys");
    }

    #[test]
    fn an_enum_change_reaches_only_the_functions_that_use_it() {
        let wider = ORIGINAL.replace("Green }", "Green, Off }");
        let (before, after) = (identities(ORIGINAL), identities(&wider));
        assert_ne!(before[0].1, after[0].1, "`next` uses `Light`");
        assert_eq!(before[1], after[1], "`add` doesn't");
        let unrelated = format!("enum Unused {{ A, B }}\n{ORIGINAL}");
        assert_eq!(
            identities(&unrelated),
            before,
            "an unused enum changes nothing"
        );
    }

    #[test]
    fn variant_order_is_part_of_the_meaning() {
        let reordered = ORIGINAL.replace("{ Red, Amber, Green }", "{ Amber, Red, Green }");
        assert_ne!(identities(ORIGINAL)[0].1, identities(&reordered)[0].1);
    }

    const FOLD: &str = "runtime type Chunks
runtime type Items

runtime fn stdin_chunks() -> Chunks / { stdin }
runtime fn items(chunks: Chunks, separator: u8, limit: i64) -> Items

record Tally {
    n: i64,
}

fn step(a: Tally, b: Tally, x: Text, y: Text) -> Tally
{
    a
}

fn small(n: i64) -> Bool
    ensures result == (n < 3)
{
    n < 3
}

fn total(low: Tally) -> Fed<Tally> / { stdin }
{
    fold name in items(chunks: stdin_chunks(), separator: 0, limit: 9) from r = low: step(a: r, b: low, x: name, y: \"\") until small(n: r.n)
}
";

    #[test]
    fn what_a_fold_passes_its_step_and_when_it_stops_are_part_of_the_meaning() {
        let total = |source: &str| identities(source)[2].clone();
        let before = total(FOLD);
        for (from, to) in [
            ("a: r, b: low", "a: low, b: r"),
            ("x: name, y: \"\"", "x: \"\", y: name"),
            (" until small(n: r.n)", ""),
            ("until small(n: r.n)", "until not small(n: r.n)"),
            ("result == (n < 3)", "result implies n < 3"),
        ] {
            let after = total(&FOLD.replace(from, to));
            assert_ne!(before.1, after.1, "{from} became {to}");
        }
        let renamed = FOLD
            .replace("from r = ", "from kept = ")
            .replace("a: r,", "a: kept,")
            .replace("r.n)", "kept.n)")
            .replace("name", "line")
            .replace("small", "little")
            .replace("Tally", "Sum");
        assert_eq!(without_names(FOLD), without_names(&renamed));
    }

    /// `total`'s `until` calls `small`, `shade` and `pair`, and its body calls
    /// `helper`, which calls `small` too.
    const UNTIL: &str = "runtime type Chunks
runtime type Items

runtime fn stdin_chunks() -> Chunks / { stdin }
runtime fn items(chunks: Chunks, separator: u8, limit: i64) -> Items

enum Shade { Light, Dark }

record Pair {
    left: i64,
    right: i64,
}

record Tally {
    n: i64,
}

spec fn under(n: i64) -> Bool
{
    n < 3
}

fn small(n: i64) -> Bool
    ensures result == under(n: n)
{
    n < 3
}

fn big(n: i64) -> Bool
    ensures result == (not under(n: n))
{
    n >= 3
}

fn shade(n: i64) -> Shade
{
    if n < 3 { Light } else { Dark }
}

fn pair(n: i64) -> Pair
{
    Pair { left: n, right: 0 }
}

fn helper(n: i64) -> Bool
{
    small(n: n)
}

fn step(a: Tally, x: Text) -> Tally
    requires length(x) < 9
    ensures result.n == a.n
{
    a
}

fn total(low: Tally) -> Fed<Tally> / { stdin }
{
    let first = if helper(n: low.n) { low } else { Tally { n: 0 } }
    fold name in items(chunks: stdin_chunks(), separator: 0, limit: 8) from r = first: step(a: r, x: name) until small(n: r.n) and shade(n: r.n) == Dark and pair(n: r.n).left == 1
}
";

    /// `total`'s hash in `UNTIL` after every replacement.
    fn total_with(replacements: &[(&str, &str)]) -> String {
        let mut source = UNTIL.to_string();
        for (from, to) in replacements {
            assert!(source.contains(from), "`UNTIL` has no {from}");
            source = source.replace(from, to);
        }
        let total = identities(&source)
            .into_iter()
            .find(|(name, ..)| name == "total");
        total.expect("`total` is a definition").1
    }

    const HELPER: &str = "{\n    small(n: n)\n}";

    #[test]
    fn a_helper_s_body_leaves_the_identity_of_a_caller_that_folds() {
        let with = |body: &str| total_with(&[(HELPER, &format!("{{\n    {body}\n}}"))]);
        let before = with("n < 3");
        for body in ["shade(n: n) == Light", "pair(n: n).right == n"] {
            assert_eq!(before, with(body), "`helper` became {body}");
        }
        assert_eq!(total_with(&[]), with("big(n: n)"));
    }

    #[test]
    fn a_contract_that_until_and_a_helper_both_use_is_part_of_the_meaning() {
        let weaker = ("result == under(n: n)", "result implies under(n: n)");
        assert_ne!(total_with(&[]), total_with(&[weaker]));
    }

    #[test]
    fn until_s_callee_is_part_of_the_meaning_when_a_helper_changes_with_it() {
        let changed = total_with(&[
            (HELPER, "{\n    big(n: n)\n}"),
            ("until small(", "until big("),
        ]);
        assert_ne!(total_with(&[]), changed);
    }

    #[test]
    fn a_spec_function_that_only_until_s_callee_uses_is_part_of_the_meaning() {
        let alone = (HELPER, "{\n    n < 3\n}");
        let body = (
            "under(n: i64) -> Bool\n{\n    n < 3",
            "under(n: i64) -> Bool\n{\n    n < 4",
        );
        assert_ne!(total_with(&[alone]), total_with(&[alone, body]));
    }

    #[test]
    fn a_type_that_only_until_uses_is_part_of_the_meaning() {
        for (from, to) in [
            ("{ Light, Dark }", "{ Light, Dark, Black }"),
            ("    right: i64,", "    right: i32,"),
        ] {
            assert_ne!(total_with(&[]), total_with(&[(from, to)]), "{to}");
        }
    }

    #[test]
    fn a_step_s_contract_is_part_of_the_meaning_and_its_body_is_not() {
        for (from, to) in [
            ("length(x) < 9", "length(x) < 8"),
            ("result.n == a.n", "result.n <= a.n"),
        ] {
            assert_ne!(total_with(&[]), total_with(&[(from, to)]), "{to}");
        }
        let body = ("{\n    a\n}", "{\n    Tally { n: a.n }\n}");
        assert_eq!(total_with(&[]), total_with(&[body]));
    }

    #[test]
    fn renaming_what_until_and_a_step_use_changes_no_identity() {
        let mut renamed = UNTIL.to_string();
        for (from, to) in [
            ("under", "below"),
            ("small", "little"),
            ("shade", "tone"),
            ("Shade", "Tone"),
            ("Dark", "Dim"),
            ("pair", "both"),
            ("Pair", "Both"),
            ("left", "one"),
            ("step", "next"),
        ] {
            renamed = renamed.replace(from, to);
        }
        assert_eq!(without_names(UNTIL), without_names(&renamed));
    }

    #[test]
    fn a_contract_change_changes_the_definition() {
        let weaker = ORIGINAL.replace("ensures result == a + b", "ensures result >= a + b");
        assert_ne!(identities(ORIGINAL)[1].1, identities(&weaker)[1].1);
        // A declared freedom is part of what the specification means.
        let free = ORIGINAL.replace(
            "ensures result == a + b\n",
            "ensures result == a + b\n    open when a > 0\n",
        );
        assert_ne!(identities(ORIGINAL)[1].1, identities(&free)[1].1);
    }
}
