//! A text's length in SMT-LIB: `str.len` is unbounded, but every text holds
//! at most `MAX_TEXT_LENGTH` code points, as a JavaScript string does. That
//! limit is trusted. Each script states it for every length it takes, so
//! arithmetic on a length can be proved to stay within `i64`
//! (docs/design/measurements/2026-11-18-text-length-limit).
//!
//! The limit is stated of each `(str.len X)` an assertion holds, under the
//! quantifiers and `let`s around it, never of a definition's parameter: a
//! limit on every string is one the theory of strings contradicts, and with
//! it every claim would be proved. So each use of a `define-fun` is expanded
//! first, and a length inside a quantifier whose guard isn't the familiar
//! shape gets no limit at all.
//!
//! Nor is it stated of a join, `str.++`: two texts within the limit can join
//! into one beyond it, which is what a join's own obligation is about. The
//! limit is stated of each text the join is made of instead.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};

use crate::syntax::{Body, Expr, Function};

/// The most code points a text holds, which every script assumes.
pub(crate) const MAX_TEXT_LENGTH: u64 = 9_007_199_254_740_991;

/// Whether the body assumes the trusted length of a decimal.
pub(crate) fn decimal_in_body(function: &Function) -> bool {
    fn decimal(expr: &Expr) -> bool {
        matches!(expr, Expr::Decimal(..)) || expr.children().into_iter().any(decimal)
    }
    body(function).into_iter().any(decimal)
}

/// The expressions `function`'s body holds at its top.
fn body(function: &Function) -> Vec<&Expr> {
    match &function.body {
        Body::Runtime | Body::Fold(_) => Vec::new(),
        Body::Expr(expr) => vec![expr],
        Body::Decide(rows, _) => rows
            .iter()
            .flat_map(|row| row.condition.iter().chain([&row.result]))
            .collect(),
    }
}

/// The contract and, when read by a proof, the body.
pub(crate) fn measures(function: &Function, include_body: bool) -> bool {
    fn measured(expr: &Expr) -> bool {
        matches!(expr, Expr::TextLength(..) | Expr::Concat(..))
            || expr.children().into_iter().any(measured)
    }
    function.clauses.iter().any(|c| measured(&c.expr))
        || include_body && body(function).into_iter().any(measured)
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Sexp<'a> {
    Atom(Cow<'a, str>),
    List(Vec<Sexp<'a>>),
}

impl<'a> Sexp<'a> {
    pub(super) fn show(&self) -> String {
        let mut out = String::new();
        self.write_to(&mut out);
        out
    }

    fn write_to(&self, out: &mut String) {
        match self {
            Sexp::Atom(atom) => out.push_str(atom),
            Sexp::List(items) => {
                out.push('(');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(' ');
                    }
                    item.write_to(out);
                }
                out.push(')');
            }
        }
    }

    fn mentions(&self, test: &impl Fn(&str) -> bool) -> bool {
        match self {
            Sexp::Atom(atom) => test(atom),
            Sexp::List(items) => items.iter().any(|i| i.mentions(test)),
        }
    }

    pub(super) fn head(&self) -> Option<&str> {
        match self {
            Sexp::List(items) => match items.first() {
                Some(Sexp::Atom(atom)) => Some(atom),
                _ => None,
            },
            Sexp::Atom(_) => None,
        }
    }

    pub(super) fn items(&self) -> &[Sexp<'a>] {
        match self {
            Sexp::List(items) => items,
            Sexp::Atom(_) => &[],
        }
    }
}

/// The script's top-level commands, each with the byte offset it starts at,
/// or `None` if the script doesn't parse.
pub(super) fn parse(script: &str) -> Option<Vec<(usize, Sexp<'_>)>> {
    let bytes = script.as_bytes();
    let mut commands = Vec::new();
    let mut stack: Vec<(usize, Vec<Sexp>)> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        let atom = match bytes[i] {
            b' ' | b'\t' | b'\r' | b'\n' => {
                i += 1;
                continue;
            }
            b';' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'(' => {
                stack.push((start, Vec::new()));
                i += 1;
                continue;
            }
            b')' => {
                let (opened, items) = stack.pop()?;
                let list = Sexp::List(items);
                match stack.last_mut() {
                    Some((_, outer)) => outer.push(list),
                    None => commands.push((opened, list)),
                }
                i += 1;
                continue;
            }
            b'"' => {
                i += 1;
                loop {
                    match bytes.get(i)? {
                        b'"' if bytes.get(i + 1) == Some(&b'"') => i += 2,
                        b'"' => break,
                        _ => i += 1,
                    }
                }
                i += 1;
                &script[start..i]
            }
            b'|' => {
                i += 1 + script[i + 1..].find('|')? + 1;
                &script[start..i]
            }
            _ => {
                while i < bytes.len() && !b" \t\r\n()".contains(&bytes[i]) {
                    i += 1;
                }
                &script[start..i]
            }
        };
        stack.last_mut()?.1.push(Sexp::Atom(Cow::Borrowed(atom)));
    }
    stack.is_empty().then_some(commands)
}

/// `define-fun`s by name: their parameters and body.
pub(super) type Definitions<'a> = BTreeMap<String, (Vec<String>, &'a Sexp<'a>)>;

/// `expr` with every use of a definition replaced by its body, each name the
/// body binds renamed so that no argument is captured.
pub(super) fn expand<'a>(
    expr: &Sexp<'a>,
    definitions: &Definitions<'a>,
    fresh: &mut usize,
) -> Sexp<'a> {
    match expr {
        Sexp::Atom(name) => match definitions.get(name.as_ref()) {
            Some((params, body)) if params.is_empty() => expand(body, definitions, fresh),
            _ => expr.clone(),
        },
        Sexp::List(items) => {
            let items: Vec<Sexp> = items
                .iter()
                .map(|i| expand(i, definitions, fresh))
                .collect();
            if let Some(Sexp::Atom(name)) = items.first()
                && let Some((params, body)) = definitions.get(name.as_ref())
                && !params.is_empty()
            {
                let env: BTreeMap<String, Sexp> = params
                    .iter()
                    .cloned()
                    .zip(items[1..].iter().cloned())
                    .collect();
                return expand(&substitute(body, &env, fresh), definitions, fresh);
            }
            Sexp::List(items)
        }
    }
}

/// `expr` with each name in `env` replaced, renaming what `expr` binds.
pub(super) fn substitute<'a>(
    expr: &Sexp<'a>,
    env: &BTreeMap<String, Sexp<'a>>,
    fresh: &mut usize,
) -> Sexp<'a> {
    let items = match expr {
        Sexp::Atom(name) => {
            return env
                .get(name.as_ref())
                .cloned()
                .unwrap_or_else(|| expr.clone());
        }
        Sexp::List(items) => items,
    };
    let mut rename =
        |bindings: &Sexp<'a>, env: &mut BTreeMap<String, Sexp<'a>>| -> Vec<(String, Sexp<'a>)> {
            bindings
                .items()
                .iter()
                .filter_map(|binding| {
                    let Some(Sexp::Atom(name)) = binding.items().first() else {
                        return None;
                    };
                    *fresh += 1;
                    let renamed = format!("{name}!x{fresh}");
                    env.insert(name.to_string(), Sexp::Atom(renamed.clone().into()));
                    Some((renamed, binding.items().get(1)?.clone()))
                })
                .collect()
        };
    match (expr.head(), items.get(1), items.get(2)) {
        (Some("forall" | "exists"), Some(bindings), Some(body)) => {
            let mut inner = env.clone();
            let renamed = rename(bindings, &mut inner);
            let bindings = renamed
                .into_iter()
                .map(|(name, sort)| Sexp::List(vec![Sexp::Atom(name.into()), sort]))
                .collect();
            Sexp::List(vec![
                items[0].clone(),
                Sexp::List(bindings),
                substitute(body, &inner, fresh),
            ])
        }
        (Some("let"), Some(bindings), Some(body)) => {
            let mut inner = env.clone();
            let renamed = rename(bindings, &mut inner);
            let bindings = renamed
                .into_iter()
                .map(|(name, value)| {
                    Sexp::List(vec![
                        Sexp::Atom(name.into()),
                        substitute(&value, env, fresh),
                    ])
                })
                .collect();
            Sexp::List(vec![
                items[0].clone(),
                Sexp::List(bindings),
                substitute(body, &inner, fresh),
            ])
        }
        _ => Sexp::List(items.iter().map(|i| substitute(i, env, fresh)).collect()),
    }
}

/// What a length is inside: a quantifier, with the guard that keeps its
/// index in range, or a `let`.
#[derive(Clone)]
enum Frame<'a> {
    Quantifier { bindings: Sexp<'a>, guard: Sexp<'a> },
    Let(Sexp<'a>),
}

/// Each `(str.len X)` in `expr`, with the frames around it, outermost first.
fn sites<'a>(
    expr: &Sexp<'a>,
    frames: &mut Vec<Frame<'a>>,
    found: &mut Vec<(Sexp<'a>, Vec<Frame<'a>>)>,
) {
    let items = expr.items();
    match (expr.head(), items.get(1), items.get(2)) {
        (Some("str.len"), Some(text), None) => {
            measured(text, frames, found);
            sites(text, frames, found);
        }
        (Some("forall" | "exists"), Some(bindings), Some(body)) => {
            // A quantifier over an index guards it as `(=> in-range ...)` or
            // `(and in-range ...)`. Any other shape gets no limit, nor does a
            // quantifier over anything but integers: limiting the lengths of
            // every text it ranges over would limit texts in general.
            let indices = bindings
                .items()
                .iter()
                .all(|b| matches!(b.items(), [_, Sexp::Atom(sort)] if sort == "Int"));
            if let (true, Some("=>" | "and"), [_, guard, inner]) =
                (indices, body.head(), body.items())
            {
                frames.push(Frame::Quantifier {
                    bindings: bindings.clone(),
                    guard: guard.clone(),
                });
                sites(guard, frames, found);
                sites(inner, frames, found);
                frames.pop();
            }
        }
        (Some("let"), Some(bindings), Some(body)) => {
            for binding in bindings.items() {
                binding
                    .items()
                    .iter()
                    .skip(1)
                    .for_each(|v| sites(v, frames, found));
            }
            frames.push(Frame::Let(bindings.clone()));
            sites(body, frames, found);
            frames.pop();
        }
        _ => items.iter().for_each(|i| sites(i, frames, found)),
    }
}

/// Each length of `text` the limit can be stated of, with the frames around
/// it: `text`'s own, or where it is a join, a choice between texts or a name
/// a `let` binds to one of those, the lengths of the texts it is made of. A
/// join anywhere else inside `text`, such as in a field read of a record
/// built from one, leaves its length unlimited.
fn measured<'a>(
    text: &Sexp<'a>,
    frames: &[Frame<'a>],
    found: &mut Vec<(Sexp<'a>, Vec<Frame<'a>>)>,
) {
    let items = text.items();
    if let Some((at, value)) = bound(text, frames)
        && (value.head() == Some("rat.format") || joins(value, &frames[..at]))
    {
        return measured(value, &frames[..at], found);
    }
    match text.head() {
        _ if !joins(text, frames) => found.push((text.clone(), frames.to_vec())),
        Some("str.++") => items
            .iter()
            .skip(1)
            .for_each(|part| measured(part, frames, found)),
        Some("ite") if items.len() == 4 => items
            .iter()
            .skip(2)
            .for_each(|branch| measured(branch, frames, found)),
        _ => {}
    }
}

/// The value the innermost `let` of `frames` binds `name` to, if any, with
/// the number of frames outside that `let`.
fn bound<'a, 's>(name: &Sexp, frames: &'s [Frame<'a>]) -> Option<(usize, &'s Sexp<'a>)> {
    let Sexp::Atom(name) = name else {
        return None;
    };
    frames.iter().enumerate().rev().find_map(|(at, frame)| {
        let Frame::Let(bindings) = frame else {
            return None;
        };
        bindings.items().iter().find_map(|b| match b.items() {
            [Sexp::Atom(n), value] if n == name => Some((at, value)),
            _ => None,
        })
    })
}

/// Whether `expr` joins texts anywhere inside it, through the names the
/// `let`s of `frames` bind.
fn joins(expr: &Sexp, frames: &[Frame]) -> bool {
    if let Some((at, value)) = bound(expr, frames) {
        return joins(value, &frames[..at]);
    }
    expr.head() == Some("str.++") || expr.items().iter().any(|e| joins(e, frames))
}

/// A fixed-point result can carry into one extra digit. Allow that digit,
/// a minus sign and a decimal point in addition to the requested places.
/// The numerical bound and its premises are checked separately in
/// docs/design/measurements/2027-01-01-rational-text/FormatLength.lean.
fn ceiling<'a>(text: &Sexp<'a>) -> Sexp<'a> {
    use Sexp::{Atom, List};
    let ordinary = Atom(MAX_TEXT_LENGTH.to_string().into());
    let [Atom(name), value, places] = text.items() else {
        return ordinary;
    };
    if name != "rat.format" {
        return ordinary;
    }
    // Give the integer part the same digit budget as the fractional part.
    // A Rat itself can be arbitrarily large, so guard both signs.
    let magnitude = Atom(format!("1{}", "0".repeat(1000)).into());
    let atom = |s: &'static str| Atom(s.into());
    let le = |a, b| List(vec![atom("<="), a, b]);
    let bounded = List(vec![
        atom("and"),
        le(atom("0"), places.clone()),
        le(places.clone(), atom("1000")),
        le(List(vec![atom("-"), magnitude.clone()]), value.clone()),
        le(value.clone(), magnitude),
    ]);
    List(vec![
        atom("ite"),
        bounded,
        List(vec![atom("+"), places.clone(), atom("1003")]),
        ordinary,
    ])
}

/// That `text` fits its limit, under `frames`.
fn limit<'a>(text: Sexp<'a>, frames: &[Frame<'a>]) -> Sexp<'a> {
    let atom = |s: &'static str| Sexp::Atom(s.into());
    let maximum = ceiling(&text);
    let fact = Sexp::List(vec![
        atom("<="),
        Sexp::List(vec![atom("str.len"), text]),
        maximum,
    ]);
    frames.iter().rev().fold(fact, |fact, frame| match frame {
        Frame::Let(bindings) => Sexp::List(vec![atom("let"), bindings.clone(), fact]),
        Frame::Quantifier { bindings, guard } => Sexp::List(vec![
            atom("forall"),
            bindings.clone(),
            Sexp::List(vec![atom("=>"), guard.clone(), fact]),
        ]),
    })
}

/// `script` with the length limit asserted, before its first `check-sat`,
/// for every text length its assertions take. A script that doesn't parse,
/// or takes no length, is returned as it is.
pub(crate) fn limit_lengths(script: &str) -> String {
    if !script.contains("str.len") {
        return script.to_string();
    }
    let Some(commands) = parse(script) else {
        return script.to_string();
    };
    let mut definitions = Definitions::new();
    let mut facts = String::new();
    let mut seen = HashSet::new();
    let mut fresh = 0;
    let mut check = None;
    for (start, command) in &commands {
        let items = command.items();
        match (command.head(), items) {
            (Some("define-fun"), [_, Sexp::Atom(name), params, _, body]) => {
                let names = params
                    .items()
                    .iter()
                    .filter_map(|p| match p.items().first() {
                        Some(Sexp::Atom(n)) => Some(n.to_string()),
                        _ => None,
                    })
                    .collect();
                definitions.insert(name.to_string(), (names, body));
            }
            (Some("assert"), [_, claim]) => {
                let mut found = Vec::new();
                // Even a definition without lengths can consume fresh names
                // or wrap a length in its argument. Skip expansion only when
                // there is no definition to substitute, including constants.
                let expanded;
                let claim = if !definitions.is_empty()
                    && claim.mentions(&|name| definitions.contains_key(name))
                {
                    expanded = expand(claim, &definitions, &mut fresh);
                    &expanded
                } else if claim.mentions(&|name| name == "str.len") {
                    claim
                } else {
                    continue;
                };
                sites(claim, &mut Vec::new(), &mut found);
                for (text, frames) in found {
                    let fact = format!("(assert {})\n", limit(text, &frames).show());
                    if seen.insert(fact.clone()) {
                        facts.push_str(&fact);
                    }
                }
            }
            (Some("check-sat"), _) => {
                check = Some(*start);
                break;
            }
            _ => {}
        }
    }
    match check {
        Some(at) if !facts.is_empty() => {
            format!("{}{facts}{}", &script[..at], &script[at..])
        }
        _ => script.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::limit_lengths;

    const LIMIT: &str = "9007199254740991";

    #[test]
    fn preserves_renaming_across_assertions_and_first_seen_order() {
        let script = "(define-fun skip ((n Int)) Bool (let ((k n)) (> k 0)))
(define-fun size ((t String)) Int (let ((w t)) (str.len w)))
(define-fun positive ((s String)) Bool (> (size s) 0))
(assert (skip 1))
(assert (positive a))
(assert (= (str.len b) (str.len a)))
(assert (> (str.len b) 0))
";
        let facts = "(assert (let ((w!x2 a)) (<= (str.len w!x2) 9007199254740991)))
(assert (<= (str.len b) 9007199254740991))
(assert (<= (str.len a) 9007199254740991))
";
        assert_eq!(
            limit_lengths(&format!("{script}(check-sat)\n")),
            format!("{script}{facts}(check-sat)\n")
        );
    }

    #[test]
    fn a_rounded_number_gets_a_conditional_limit_inside_its_scope() {
        let script = "(assert (forall ((p Int)) (=> (>= p 0) (let ((w (rat.format x p))) (> (str.len w) 10)))))\n(check-sat)\n";
        let limited = limit_lengths(script);
        let magnitude = format!("1{}", "0".repeat(1000));
        let guard = format!("(and (<= 0 p) (<= p 1000) (<= (- {magnitude}) x) (<= x {magnitude}))");
        let bound = format!("(ite {guard} (+ p 1003) {LIMIT})");
        let fact = format!(
            "(assert (forall ((p Int)) (=> (>= p 0) (<= (str.len (rat.format x p)) {bound}))))"
        );
        assert!(limited.contains(&fact), "{limited}");
    }

    #[test]
    fn limits_a_ground_length_before_check_sat() {
        let script =
            "(declare-const w String)\n(assert (not (<= (+ (str.len w) 1) 10)))\n(check-sat)\n";
        let limited = limit_lengths(script);
        let fact = format!("(assert (<= (str.len w) {LIMIT}))\n(check-sat)");
        assert!(limited.contains(&fact), "{limited}");
    }

    #[test]
    fn limits_a_length_inside_a_quantifier_under_its_guard() {
        let script = "(declare-const xs (Seq String))\n(assert (forall ((k Int)) (=> (and (<= 0 k) (< k (seq.len xs))) (let ((w (seq.nth xs k))) (> (str.len w) 0)))))\n(check-sat)\n";
        let limited = limit_lengths(script);
        let fact = format!(
            "(assert (forall ((k Int)) (=> (and (<= 0 k) (< k (seq.len xs))) (let ((w (seq.nth xs k))) (<= (str.len w) {LIMIT})))))"
        );
        assert!(limited.contains(&fact), "{limited}");
    }

    #[test]
    fn never_limits_a_definition_parameter_only_its_uses() {
        let script = "(declare-const a String)\n(define-fun e ((t String) (r Int)) Bool (= r (str.len t)))\n(declare-const r Int)\n(assert (e a r))\n(check-sat)\n";
        let limited = limit_lengths(script);
        assert!(
            limited.contains(&format!("(assert (<= (str.len a) {LIMIT}))")),
            "{limited}"
        );
        assert!(!limited.contains("(str.len t)) 9"), "{limited}");
        assert!(!limited.contains("(forall ((t String))"), "{limited}");
    }

    #[test]
    fn expanding_a_definition_never_captures_an_argument() {
        // `e`'s own `w` must not capture the caller's `w` passed as `t`.
        let script = "(declare-const xs (Seq String))\n(declare-const w String)\n(define-fun e ((t String)) Bool (forall ((k Int)) (=> (< k 1) (let ((w (seq.nth xs k))) (= (str.len t) (str.len w))))))\n(assert (e w))\n(check-sat)\n";
        let limited = limit_lengths(script);
        let facts: Vec<&str> = limited
            .lines()
            .filter(|l| l.starts_with("(assert (forall"))
            .collect();
        assert!(
            facts
                .iter()
                .any(|f| f.contains(&format!("(<= (str.len w) {LIMIT})"))),
            "{limited}"
        );
        assert!(facts.iter().all(|f| !f.contains("(let ((w (")), "{limited}");
    }

    #[test]
    fn leaves_a_quantifier_of_another_shape_unlimited() {
        let script = "(declare-const xs (Seq String))\n(assert (forall ((k Int)) (> (str.len (seq.nth xs k)) 0)))\n(check-sat)\n";
        assert_eq!(limit_lengths(script), script);
    }

    #[test]
    fn leaves_a_quantifier_over_texts_unlimited() {
        let script = "(assert (forall ((s String)) (=> (> (str.len s) 3) (> (str.len s) 2))))\n(check-sat)\n";
        assert_eq!(limit_lengths(script), script);
    }

    #[test]
    fn limits_the_texts_a_join_is_made_of_never_the_join() {
        let script = "(declare-const a String)
(declare-const b String)
(assert (not (<= (str.len (str.++ a b)) 9007199254740991)))
(check-sat)
";
        let limited = limit_lengths(script);
        assert!(
            limited.contains(&format!("(assert (<= (str.len a) {LIMIT}))")),
            "{limited}"
        );
        assert!(
            limited.contains(&format!("(assert (<= (str.len b) {LIMIT}))")),
            "{limited}"
        );
        assert!(
            !limited.contains(&format!(
                "(<= (str.len (str.++ a b)) {LIMIT}))
(check"
            )),
            "{limited}"
        );
    }

    #[test]
    fn limits_a_name_bound_to_a_join_by_its_parts() {
        let script = "(declare-const a String)
(assert (let ((w (str.++ a \"-\"))) (> (str.len (ite (= a \"\") w a)) 0)))
(check-sat)
";
        let limited = limit_lengths(script);
        let facts: Vec<&str> = limited.lines().filter(|l| l.contains(LIMIT)).collect();
        assert!(
            facts.contains(&format!("(assert (<= (str.len a) {LIMIT}))").as_str()),
            "{limited}"
        );
        assert!(
            facts
                .iter()
                .all(|f| ["(str.len w)", "(str.len (ite", "(str.len (str.++"]
                    .iter()
                    .all(|joined| !f.contains(joined))),
            "{limited}"
        );
    }

    #[test]
    fn leaves_a_join_inside_another_term_unlimited() {
        let script = "(declare-const a String)
(assert (> (str.len (str.substr (str.++ a a) 0 1)) 0))
(check-sat)
";
        assert_eq!(limit_lengths(script), script);
    }

    #[test]
    fn reads_a_text_literal_as_one_atom() {
        let script = "(declare-const w String)\n(assert (= w \"(check-sat) \"\")\"))\n(assert (> (str.len w) 0))\n(check-sat)\n";
        let limited = limit_lengths(script);
        let fact = format!("(assert (<= (str.len w) {LIMIT}))\n(check-sat)\n");
        assert!(limited.ends_with(&fact), "{limited}");
    }
}
