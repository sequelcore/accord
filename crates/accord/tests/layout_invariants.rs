//! Layout changes no verdict: where a line wraps and how an expression is
//! spaced leave the obligations, the definition hashes and the receipt's
//! clause text as they are.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

use serde_json::Value;

/// A program in its own temporary folder, removed when dropped.
struct Source {
    dir: PathBuf,
    file: PathBuf,
}

impl Source {
    fn new(name: &str, source: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("accord-layout-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("a temporary folder");
        let file = dir.join("main.accord");
        fs::write(&file, source).expect("a writable program");
        Self { dir, file }
    }

    fn accord(&self, command: &str, flags: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_accord"))
            .arg(command)
            .arg(&self.file)
            .args(flags)
            .output()
            .expect("the accord binary runs")
    }

    /// The exit code of `check --json` and its receipt.
    fn check(&self) -> (Option<i32>, Value) {
        let output = self.accord("check", &["--json"]);
        let receipt = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "no receipt ({error}): {}",
                String::from_utf8_lossy(&output.stderr)
            )
        });
        (output.status.code(), receipt)
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn definition<'a>(receipt: &'a Value, name: &str) -> &'a Value {
    receipt["definitions"]
        .as_array()
        .expect("definitions")
        .iter()
        .find(|definition| definition["name"] == name)
        .unwrap_or_else(|| panic!("no definition `{name}` in {receipt}"))
}

fn obligations<'a>(receipt: &'a Value, name: &str) -> &'a [Value] {
    definition(receipt, name)["obligations"]
        .as_array()
        .expect("obligations")
}

/// The string at `field` of each item.
fn strings<'a>(items: &'a [Value], field: &str) -> Vec<&'a str> {
    items
        .iter()
        .map(|item| item[field].as_str().expect("a string"))
        .collect()
}

const WRAPPED_REQUIRES: &str =
    include_str!("../../../conformance/cases/fold-wrapped-requires-fault.accord");

#[test]
fn a_wrapped_requires_is_never_dropped() {
    let source = WRAPPED_REQUIRES.replace("\r\n", "\n");
    let one_line_source = source.replace("\n        and ", " and ");
    assert_ne!(one_line_source, source);
    let one_line = Source::new("requires-one-line", &one_line_source);
    let wrapped = Source::new("requires-wrapped", &source);

    let (one_line_code, one_line_receipt) = one_line.check();
    let (wrapped_code, wrapped_receipt) = wrapped.check();
    assert_eq!(one_line_code, Some(1), "{one_line_receipt}");
    assert_eq!(wrapped_code, Some(1), "{wrapped_receipt}");

    for name in ["counted", "main"] {
        let expected = obligations(&one_line_receipt, name);
        let got = obligations(&wrapped_receipt, name);
        assert_eq!(
            strings(got, "outcome"),
            strings(expected, "outcome"),
            "{name}"
        );
        assert_eq!(
            strings(got, "clause"),
            strings(expected, "clause"),
            "{name}"
        );
    }

    // With no input, `run` would exit 0 if the second clause were lost.
    let expected = one_line.accord("run", &[]);
    let got = wrapped.accord("run", &[]);
    assert_ne!(expected.status.code(), Some(0));
    assert_eq!(
        got.status.code(),
        expected.status.code(),
        "{}",
        String::from_utf8_lossy(&got.stderr)
    );
}

const FOLD_DECLARATIONS: &str = "runtime type Chunks
runtime type Items

runtime fn stdin_chunks() -> Chunks / { stdin }
runtime fn items(chunks: Chunks, separator: u8, limit: i64) -> Items

record Tally {
    n: i64,
}

fn counted(r: Tally, name: Text) -> Tally
    requires 0 <= r.n and r.n < 1000
{
    Tally { n: if r.n < 999 { r.n + 1 } else { r.n } }
}
";

/// A function with two `fold`s over `counted`, each stopping on its own
/// `until`.
fn two_folds(name: &str, untils: [&str; 2]) -> String {
    let folds: String = ["a", "b"]
        .iter()
        .zip(untils)
        .map(|(binding, until)| {
            format!(
                "    let {binding} = match fold name in items(chunks: stdin_chunks(), separator: 0, limit: 65536) from r = first: counted(r: r, name: name) until {until} {{
        | Ended(last)                         => last.n
        | Interrupted(state: last, message: _) => last.n
    }}
"
            )
        })
        .collect();
    format!(
        "\nfn {name}() -> i64 / {{ stdin }} {{\n    let first = Tally {{ n: 0 }}\n{folds}    if a > b {{ a }} else {{ b }}\n}}\n"
    )
}

#[test]
fn spacing_in_until_keeps_the_definition_hash() {
    let source = format!(
        "{FOLD_DECLARATIONS}{}{}",
        two_folds("same", ["r.n > 3", "r.n > 3"]),
        two_folds("mixed", ["r.n>3", "r.n > 3"]),
    );
    let (_, receipt) = Source::new("until", &source).check();
    let same = &definition(&receipt, "same")["hash"];
    assert_eq!(same.as_str().map(str::len), Some(64), "{receipt}");
    assert_eq!(&definition(&receipt, "mixed")["hash"], same);
}

/// `pick` with `body` as its block.
fn pick(body: &str) -> String {
    format!("fn pick(x: i32, c: Bool) -> i32\n    requires x < 100\n{{{body}}}\n")
}

#[test]
fn line_breaks_keep_a_lets_obligations_and_hash() {
    let checked = |name: &str, body: &str| {
        let (code, receipt) = Source::new(name, &pick(body)).check();
        let outcomes: Vec<String> = strings(obligations(&receipt, "pick"), "outcome")
            .into_iter()
            .map(str::to_string)
            .collect();
        (code, outcomes, definition(&receipt, "pick")["hash"].clone())
    };
    let one_line = checked("let-one-line", " let a = x + 1 if c { x + 1 } else { a } ");
    // The `x + 1` written again is no copy of `a`'s value.
    assert_eq!(one_line.1, ["proved", "proved"]);
    for (name, body) in [
        (
            "let-split",
            "\n    let a = x + 1\n    if c {\n        x + 1\n    } else {\n        a\n    }\n",
        ),
        (
            "let-split-value",
            "\n    let a = x +\n        1\n    if c { x + 1 } else { a }\n",
        ),
        (
            "let-split-rewrite",
            "\n    let a = x + 1\n    if c { x\n        + 1 } else { a }\n",
        ),
    ] {
        assert_eq!(checked(name, body), one_line, "{name}");
    }
}

const ONE_LINE_ENSURES: &str = "fn keep(x: i32) -> i32
    ensures result >= x and result <= x
{
    x
}
";

const WRAPPED_ENSURES: &str = "fn keep(x: i32) -> i32
    ensures result >= x
        and result <= x
{
    x
}
";

#[test]
fn a_wrapped_ensures_keeps_its_whole_text() {
    let texts = |name: &str, source: &str| {
        let (code, receipt) = Source::new(name, source).check();
        assert_eq!(code, Some(0), "{receipt}");
        let specification = definition(&receipt, "keep")["specification"]
            .as_array()
            .expect("specification");
        let text: Vec<String> = strings(specification, "text")
            .into_iter()
            .chain(strings(obligations(&receipt, "keep"), "clause"))
            .map(str::to_string)
            .collect();
        text
    };
    let one_line = texts("ensures-one-line", ONE_LINE_ENSURES);
    assert!(
        one_line
            .iter()
            .any(|text| text.contains("result >= x and result <= x")),
        "{one_line:?}"
    );
    assert_eq!(texts("ensures-wrapped", WRAPPED_ENSURES), one_line);
}

#[test]
fn slashes_in_a_string_do_not_cut_an_examples_text() {
    let source = "fn same(url: Text) -> Text {
    url
}

example same(url: \"http://example.com\") == \"http://example.com\" // a comment
";
    let (_, receipt) = Source::new("example-slashes", source).check();
    let examples = definition(&receipt, "same")["examples"]
        .as_array()
        .expect("examples");
    assert_eq!(
        strings(examples, "text"),
        ["example same(url: \"http://example.com\") == \"http://example.com\""],
    );
    assert_eq!(strings(examples, "run"), ["passed"]);
}
