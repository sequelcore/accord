//! Reading a solver's reply: whether its assertions can hold, and the values
//! `get-value` gives, in Accord source.

use crate::syntax::quoted;

pub(super) const RESOURCE_LIMIT: &str = "the solver reached its resource limit";
pub(super) const NO_ANSWER: &str = "the solver gave no answer";
pub(super) const TIMEOUT: &str = "the solver ran out of time";
#[cfg(not(target_arch = "wasm32"))]
pub(super) const MEMORY: &str = "the solver ran out of memory";

/// What one solver said about one obligation.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Answer {
    /// The script's assertions can hold, with the parameters' values.
    Sat(Vec<(String, String)>),
    /// They can't.
    Unsat,
    /// No answer, with the reason.
    Unknown(String),
    /// No answer, with the reason, but with the values the solver was
    /// trying: an input the interpreter may replay, though the solver
    /// claims nothing of it.
    Guess(String, Vec<(String, String)>),
}

/// Reads a solver's reply: its first line, then the `get-value` list on `sat`.
pub(crate) fn parse_answer(output: &str, params: &[String]) -> Answer {
    let mut lines = output.lines();
    match lines.next().map(str::trim) {
        Some("unsat") => Answer::Unsat,
        Some("sat") => {
            let rest: String = lines.collect::<Vec<_>>().join(" ");
            match values(&rest, params) {
                Some(values) => Answer::Sat(values),
                None => Answer::Unknown("sat, but the counterexample couldn't be read".to_string()),
            }
        }
        Some("unknown") => {
            let rest: String = lines.collect::<Vec<_>>().join(" ");
            let reason = rest
                .split_once("(:reason-unknown ")
                .and_then(|(_, r)| r.split(')').next())
                .map(|r| r.trim().trim_matches('"'));
            let reason = match reason {
                Some("timeout") => TIMEOUT.to_string(),
                Some("canceled" | "push canceled" | "resourceout") => RESOURCE_LIMIT.to_string(),
                Some(reason) if !reason.is_empty() => {
                    format!("the solver answered unknown ({reason})")
                }
                _ => "the solver answered unknown".to_string(),
            };
            // `get-value` precedes the reason; a solver without a model
            // prints an error there instead.
            let model = rest.split("(:reason-unknown ").next().unwrap_or_default();
            match values(model, params).filter(|_| !params.is_empty()) {
                Some(values) => Answer::Guess(reason, values),
                None => Answer::Unknown(reason),
            }
        }
        Some("timeout") => Answer::Unknown(TIMEOUT.to_string()),
        _ => Answer::Unknown(NO_ANSWER.to_string()),
    }
}

/// What the solvers print where a script asks an `unsat` for values, or a
/// `sat` or `unsat` why it is unknown, as every obligation's does. Neither
/// disturbs the solver. Any other wording only costs the process.
#[cfg(not(target_arch = "wasm32"))]
const EXPECTED_ERRORS: [&str; 3] = [
    "model is not available\")",
    "(error \"cannot get value unless after a SAT or UNKNOWN response.\")",
    "(error \"Can't get-info :reason-unknown when the last result wasn't unknown!\")",
];

/// Whether the solver finished the script behind `output`, which reads as
/// `answer`: with `sat` or `unsat`, and with no error but the expected ones.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn is_clean(output: &str, answer: &Answer) -> bool {
    matches!(answer, Answer::Sat(_) | Answer::Unsat)
        && output
            .lines()
            .map(str::trim)
            .filter(|line| line.starts_with("(error"))
            .all(|line| EXPECTED_ERRORS.iter().any(|end| line.ends_with(end)))
}

/// Whether cvc5, having ended before its reply did, says that it was refused
/// memory.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn out_of_memory(output: &str) -> bool {
    output
        .lines()
        .any(|line| line.trim() == "(error \"std::bad_alloc\")")
}

/// The value of every one of `params` in `text`, or `None` if one is
/// missing.
fn values(text: &str, params: &[String]) -> Option<Vec<(String, String)>> {
    params
        .iter()
        .map(|name| value_of(text, name).map(|value| (name.clone(), value)))
        .collect()
}

/// One SMT-LIB value as `get-value` prints it.
enum Sexp {
    Atom(String),
    /// A string literal's characters, decoded.
    Str(String),
    List(Vec<Sexp>),
}

type Chars<'a> = std::iter::Peekable<std::str::Chars<'a>>;

fn parse_sexp(chars: &mut Chars) -> Option<Sexp> {
    while chars.peek()?.is_whitespace() {
        chars.next();
    }
    match chars.next()? {
        '(' => {
            let mut items = Vec::new();
            loop {
                while chars.peek()?.is_whitespace() {
                    chars.next();
                }
                if chars.peek() == Some(&')') {
                    chars.next();
                    return Some(Sexp::List(items));
                }
                items.push(parse_sexp(chars)?);
            }
        }
        '"' => read_string(chars).map(Sexp::Str),
        first => {
            let mut atom = String::from(first);
            while let Some(&c) = chars.peek() {
                if c.is_whitespace() || c == '(' || c == ')' {
                    break;
                }
                atom.push(c);
                chars.next();
            }
            Some(Sexp::Atom(atom))
        }
    }
}

/// An SMT-LIB string literal's characters, after its opening quote: `""` is
/// a quote, and `\u{...}` or `\uXXXX` a character. Z3 prints a backslash
/// raw, so a text that itself contains `\u{...}` reads back as the character
/// it spells; the interpreter's replay then rejects the model, and the
/// obligation is undecided, never wrongly decided.
fn read_string(chars: &mut Chars) -> Option<String> {
    let mut out = String::new();
    loop {
        match chars.next()? {
            '"' if chars.peek() == Some(&'"') => {
                chars.next();
                out.push('"');
            }
            '"' => return Some(out),
            '\\' if chars.peek() == Some(&'u') => {
                chars.next();
                let hex: String = if chars.peek() == Some(&'{') {
                    chars.next();
                    chars.by_ref().take_while(|c| *c != '}').collect()
                } else {
                    chars.by_ref().take(4).collect()
                };
                out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
            }
            c => out.push(c),
        }
    }
}

/// A sequence value's elements, in Accord source: `(seq.unit x)`,
/// `(seq.++ ...)` and `(as seq.empty ...)`.
fn elements(value: &Sexp) -> Option<Vec<String>> {
    let Sexp::List(items) = value else {
        return None;
    };
    match items.as_slice() {
        [Sexp::Atom(f), x] if f == "seq.unit" => Some(vec![source(x)?]),
        [Sexp::Atom(f), parts @ ..] if f == "seq.++" => {
            let mut out = Vec::new();
            for part in parts {
                out.extend(elements(part)?);
            }
            Some(out)
        }
        [Sexp::Atom(a), Sexp::Atom(e), _] if a == "as" && e == "seq.empty" => Some(Vec::new()),
        _ => None,
    }
}

/// A value in Accord source: a symbol or number as printed, `(- n)` as `-n`,
/// a string in quotes, a sequence as a list literal, and a constructor with
/// fields as a variant's or a record's value. Scripts are written from
/// normalized programs, whose fields are `x0`, `x1`, ... by position, and
/// whose variants, unlike records, have a `.` in their constructor's name.
fn source(value: &Sexp) -> Option<String> {
    if let Some(text) = text(value) {
        return Some(quoted(&text));
    }
    match value {
        Sexp::Atom(atom) => Some(atom.clone()),
        Sexp::Str(text) => Some(quoted(text)),
        Sexp::List(items) => match items.as_slice() {
            [Sexp::Atom(op), a, b] if op == "/" => {
                let integer = |x: &Sexp| {
                    let n = source(x)?;
                    Some(n.strip_suffix(".0").unwrap_or(&n).to_string())
                };
                let fraction = format!("{}/{}", integer(a)?, integer(b)?);
                crate::rat::Rat::parse(&fraction)?;
                Some(fraction)
            }
            [Sexp::Atom(op), x @ Sexp::List(_)] if op == "-" => Some(format!("-{}", source(x)?)),
            [Sexp::Atom(minus), Sexp::Atom(n)] if minus == "-" => Some(format!("-{n}")),
            // A runtime type's value, which cvc5 writes with its sort.
            [Sexp::Atom(a), Sexp::Atom(value), Sexp::Atom(sort)]
                if a == "as" && sort.starts_with("rt.") =>
            {
                Some(value.clone())
            }
            [Sexp::Atom(f), ..] if f.starts_with("seq.") || f == "as" => {
                elements(value).map(|items| format!("[{}]", items.join(", ")))
            }
            [Sexp::Atom(constructor), fields @ ..] if !fields.is_empty() => {
                let fields = fields
                    .iter()
                    .enumerate()
                    .map(|(index, field)| Some(format!("x{index}: {}", source(field)?)))
                    .collect::<Option<Vec<_>>>()?
                    .join(", ");
                Some(if constructor.contains('.') {
                    format!("{constructor}({fields})")
                } else {
                    format!("{constructor} {{ {fields} }}")
                })
            }
            _ => None,
        },
    }
}

/// The longest witness text read, in characters. A text may hold up to
/// 2^53 − 1 code points, and the solvers give counterexamples that long to
/// the obligation that it does, which no replay could build. Texts as long as
/// a program's own bounds, such as `wc`'s 131,072, are read.
const LONGEST_WITNESS: usize = 1 << 20;

/// A text value's characters: a literal, a `str.++` of texts, or the
/// `witness` cvc5 prints for a text longer than its
/// `--strings-model-max-len`, which states only the text's length. That one
/// reads as that many `A`, as cvc5 fills a free place when it prints the
/// text; the interpreter's replay judges the input, as for any model. A
/// witness longer than [`LONGEST_WITNESS`] isn't read.
fn text(value: &Sexp) -> Option<String> {
    match value {
        Sexp::Str(text) => Some(text.clone()),
        Sexp::List(items) => match items.as_slice() {
            [Sexp::Atom(f), parts @ ..] if f == "str.++" => parts.iter().map(text).collect(),
            [Sexp::Atom(w), Sexp::List(bound), Sexp::List(body)] if w == "witness" => {
                let [Sexp::List(variable)] = bound.as_slice() else {
                    return None;
                };
                let [Sexp::Atom(name), Sexp::Atom(sort)] = variable.as_slice() else {
                    return None;
                };
                let [Sexp::Atom(bang), Sexp::List(equation), ..] = body.as_slice() else {
                    return None;
                };
                let [Sexp::Atom(eq), Sexp::List(length), Sexp::Atom(n)] = equation.as_slice()
                else {
                    return None;
                };
                let [Sexp::Atom(len), Sexp::Atom(of)] = length.as_slice() else {
                    return None;
                };
                (sort == "String" && bang == "!" && eq == "=" && len == "str.len" && of == name)
                    .then(|| n.parse().ok())
                    .flatten()
                    .filter(|n| *n <= LONGEST_WITNESS)
                    .map(|n| "A".repeat(n))
            }
            _ => None,
        },
        Sexp::Atom(_) => None,
    }
}

/// The value `get-value` gives `name`, in Accord source.
fn value_of(text: &str, name: &str) -> Option<String> {
    let start = text.find(&format!("({name} "))? + name.len() + 2;
    source(&parse_sexp(&mut text[start..].chars().peekable())?)
}

#[cfg(test)]
mod tests {
    use super::{Answer, parse_answer};

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn a_timeout_or_garbage_is_unknown() {
        assert!(matches!(parse_answer("timeout\n", &[]), Answer::Unknown(_)));
        assert!(matches!(parse_answer("unknown\n", &[]), Answer::Unknown(_)));
        assert!(matches!(
            parse_answer("(error \"bad\")\n", &[]),
            Answer::Unknown(_)
        ));
        assert!(matches!(parse_answer("", &[]), Answer::Unknown(_)));
    }

    #[test]
    fn an_unknown_answer_says_when_the_solver_reached_its_resource_limit() {
        // Z3 reports a reached `rlimit` as canceled; cvc5 a reached
        // `--rlimit-per` as resourceout.
        let z3 = "unknown\n(error \"model is not available\")\n(:reason-unknown \"canceled\")\n";
        let cvc5 = "unknown\n(:reason-unknown resourceout)\n";
        let limit = Answer::Unknown("the solver reached its resource limit".to_string());
        assert_eq!(parse_answer(z3, &names(&["a"])), limit);
        let push = z3.replace("canceled", "push canceled");
        assert_eq!(parse_answer(&push, &names(&["a"])), limit);
        assert_eq!(parse_answer(cvc5, &[]), limit);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn only_a_finished_answer_without_a_real_error_is_clean() {
        let clean = |output: &str| super::is_clean(output, &parse_answer(output, &[]));
        for output in [
            "sat\n((a 1))\n",
            "unsat\n(error \"line 5 column 14: model is not available\")\n(:reason-unknown \"\")\n",
            "unsat\n(error \"cannot get value unless after a SAT or UNKNOWN response.\")\n(error \"Can't get-info :reason-unknown when the last result wasn't unknown!\")\n",
        ] {
            assert!(clean(output), "{output}");
        }
        for output in [
            "",
            "timeout\n",
            "unknown\n(:reason-unknown \"canceled\")\n",
            "unknown\n(:reason-unknown resourceout)\n",
            "unknown\n(:reason-unknown incomplete)\n",
            "unsat\n(error \"canceled\")\n",
            "sat\n(error \"line 8 column 10: an invalid model was generated\")\n",
            "(error \"line 1 column 9: unknown constant\")\nunsat\n",
        ] {
            assert!(!clean(output), "{output}");
        }
    }

    #[test]
    fn sat_needs_a_value_for_every_parameter() {
        let both = parse_answer("sat\n((a true)\n (b false))\n", &names(&["a", "b"]));
        assert_eq!(
            both,
            Answer::Sat(vec![
                ("a".to_string(), "true".to_string()),
                ("b".to_string(), "false".to_string())
            ])
        );
        assert!(matches!(
            parse_answer("sat\n((a true))\n", &names(&["a", "b"])),
            Answer::Unknown(_)
        ));
    }

    #[test]
    fn an_unknown_answer_says_when_the_solver_ran_out_of_time() {
        let z3 = "unknown\n(error \"model is not available\")\n(:reason-unknown \"timeout\")\n";
        let cvc5 = "unknown\n((a 0))\n(:reason-unknown timeout)\n";
        let timeout = "the solver ran out of time".to_string();
        assert_eq!(
            parse_answer(z3, &names(&["a"])),
            Answer::Unknown(timeout.clone())
        );
        // cvc5 still prints the values it was trying: a guess to replay.
        assert_eq!(
            parse_answer(cvc5, &names(&["a"])),
            Answer::Guess(timeout, vec![("a".to_string(), "0".to_string())])
        );
        assert_eq!(
            parse_answer("unknown\n(:reason-unknown incomplete)\n", &[]),
            Answer::Unknown("the solver answered unknown (incomplete)".to_string())
        );
    }

    #[test]
    fn text_values_read_as_source() {
        let both = parse_answer(
            "sat\n((a \"caf\\u{e9}\")\n (b \"say \"\"hi\"\"\"))\n",
            &names(&["a", "b"]),
        );
        assert_eq!(
            both,
            Answer::Sat(vec![
                ("a".to_string(), "\"café\"".to_string()),
                ("b".to_string(), r#""say \"hi\"""#.to_string())
            ])
        );
    }

    #[test]
    fn a_raw_backslash_from_z3_reads_as_itself() {
        // Z3 prints a backslash raw where cvc5 writes `\u{5c}`; both read alike.
        for output in ["sat\n((a \"x \\\"))\n", "sat\n((a \"x \\u{5c}\"))\n"] {
            assert_eq!(
                parse_answer(output, &names(&["a"])),
                Answer::Sat(vec![("a".to_string(), r#""x \\""#.to_string())])
            );
        }
    }

    #[test]
    fn sequences_read_as_list_literals() {
        // Both solvers' forms, with a `)` inside a text and an empty list.
        let output = "sat\n((s (seq.++ (seq.unit \"x)\") (seq.unit \"caf\\u{e9}\")))\n (c (seq.unit E0.v1))\n (e (as seq.empty (Seq String))))\n";
        assert_eq!(
            parse_answer(output, &names(&["s", "c", "e"])),
            Answer::Sat(vec![
                ("s".to_string(), "[\"x)\", \"café\"]".to_string()),
                ("c".to_string(), "[E0.v1]".to_string()),
                ("e".to_string(), "[]".to_string())
            ])
        );
    }

    #[test]
    fn variants_and_records_read_as_source() {
        // Z3's form, then cvc5's, with a field that is itself a sequence.
        let output = "sat\n((p0 (R0 4 (seq.++ (seq.unit (E0.v0 \"!0!\")) (seq.unit E0.v2))))\n (p1 (E0.v1 (- 1) 0)))\n";
        assert_eq!(
            parse_answer(output, &names(&["p0", "p1"])),
            Answer::Sat(vec![
                (
                    "p0".to_string(),
                    "R0 { x0: 4, x1: [E0.v0(x0: \"!0!\"), E0.v2] }".to_string()
                ),
                ("p1".to_string(), "E0.v1(x0: -1, x1: 0)".to_string())
            ])
        );
    }

    #[test]
    fn a_text_longer_than_cvc5_prints_reads_as_its_length_in_as() {
        // cvc5 prints a model text longer than `--strings-model-max-len`
        // (65536) as a witness of its length, alone or after characters it
        // did print; given the room, it prints the same text with `A` in
        // every free place.
        let long = |n| {
            format!(
                "(witness ((@var.witness String)) (! (= (str.len @var.witness) {n}) :witness (98 sort_to_term(String) {n} 0)))"
            )
        };
        let output = format!(
            "sat\n((a {})\n (b (str.++ \"AAAAAb\" {}))\n (c (seq.unit {})))\n",
            long(70000),
            long(69994),
            long(3)
        );
        assert_eq!(
            parse_answer(&output, &names(&["a", "b", "c"])),
            Answer::Sat(vec![
                ("a".to_string(), format!("\"{}\"", "A".repeat(70000))),
                ("b".to_string(), format!("\"AAAAAb{}\"", "A".repeat(69994))),
                ("c".to_string(), "[\"AAA\"]".to_string())
            ])
        );
    }

    #[test]
    fn a_witness_longer_than_any_replay_can_build_is_not_read() {
        let n = "9007199254740991";
        let output = format!(
            "sat\n((a (witness ((@var.witness String)) (! (= (str.len @var.witness) {n}) :witness (98 sort_to_term(String) {n} 0)))))\n"
        );
        assert!(matches!(
            parse_answer(&output, &names(&["a"])),
            Answer::Unknown(_)
        ));
    }

    #[test]
    fn rational_models_require_exact_witnesses() {
        use crate::interpret::{Value, read};
        let answer = parse_answer("sat\n((a (- (/ 1.0 3.0))))\n", &names(&["a"]));
        assert_eq!(answer, Answer::Sat(vec![("a".into(), "-1/3".into())]));
        assert!(matches!(
            read("-1/3", &crate::Type::Rat),
            Some(Value::Rat(_))
        ));
        for bad in ["1.414?", "(root-obj (+ (^ x 2) (- 2)) 2)", "1/0", "NaN"] {
            assert!(read(bad, &crate::Type::Rat).is_none());
        }
    }

    #[test]
    fn negative_values_read_as_source() {
        assert_eq!(
            parse_answer("sat\n((a (- 2147483648))\n (b 7))\n", &names(&["a", "b"])),
            Answer::Sat(vec![
                ("a".to_string(), "-2147483648".to_string()),
                ("b".to_string(), "7".to_string())
            ])
        );
    }
}
