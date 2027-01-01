//! Capabilities, their providers and the bindings that choose one: what a
//! provider must prove, what a caller's evidence depends on, and what is
//! rejected. The outcomes were written before the compiler code.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

use accord::{
    Definition, Outcome, Package, Report, Run, Solvers, Sources, Standing, receipt, verify,
};
use serde_json::Value;

const CRYPTO: &str = "capability Crypto {
    fn sha256(bytes: Bytes) -> Text
        ensures length(result) == 64
}

provider Zeros for Crypto {
    fn sha256(bytes: Bytes) -> Text {
        \"0000000000000000000000000000000000000000000000000000000000000000\"
    }
}

provider Ones for Crypto {
    fn sha256(bytes: Bytes) -> Text {
        \"1111111111111111111111111111111111111111111111111111111111111111\"
    }
}

fn receipt_id(body: Bytes) -> Text / { Crypto }
    ensures length(result) == 64
{
    sha256(bytes: body)
}

fn long(body: Bytes) -> Bool / { Crypto }
    ensures result
{
    length(receipt_id(body)) + length(Crypto.sha256(body)) == 128
}
";

const CLOCK: &str = "capability Clock {
    fn now_ms() -> i64
        ensures result >= 0
}

record Ticks { now: i64 }

provider Ticking(s: Ticks) for Clock {
    fn now_ms() -> Reply<Ticks, i64> {
        let now = if s.now < 0 { 0 } else { s.now }
        let next = if now < 1000000000 { now + 1000 } else { now }
        Reply { state: Ticks { now: next }, value: now }
    }
}

fn elapsed() -> i64 / { Clock } {
    let start = now_ms()
    let end = now_ms()
    end - start
}
";

const NEEDS: &str = "capability Seed {
    fn seed() -> i64
        ensures result >= 0 and result <= 100
}

capability Ids {
    fn next_id() -> i64
        ensures result >= 1
}

provider Seven for Seed {
    fn seed() -> i64 {
        7
    }
}

provider FromSeed for Ids needs { Seed } {
    fn next_id() -> i64 {
        seed() + 1
    }
}

fn id() -> i64 / { Ids } {
    next_id()
}
";

fn solvers() -> Solvers {
    Solvers::from_env().expect("Z3 and cvc5 are available (see conformance/README.md)")
}

fn checked(source: &str) -> Report {
    verify(source, &solvers()).unwrap_or_else(|d| panic!("{}: {}\n{source}", d.line, d.message))
}

/// What a source is rejected with, before any obligation.
fn rejection(source: &str) -> String {
    verify(source, &solvers())
        .err()
        .unwrap_or_else(|| panic!("accepted:\n{source}"))
        .message
}

fn assert_rejected(source: &str, parts: &[&str]) {
    let message = rejection(source);
    for part in parts {
        assert!(message.contains(part), "`{part}` isn't in: {message}");
    }
}

fn standing(report: &Report, name: &str) -> Standing {
    let mut definitions = report.definitions.iter();
    definitions.find(|d| d.name == name).expect(name).standing
}

/// Whether both solvers prove every obligation of `name`, of which it has one
/// or more.
fn proved(report: &Report, name: &str) -> bool {
    let mut own = report.verdicts.iter().filter(|v| v.function == name);
    own.clone().next().is_some() && own.all(|v| matches!(v.outcome, Outcome::Proved { .. }))
}

fn refuted(report: &Report, name: &str) -> bool {
    let mut own = report.verdicts.iter().filter(|v| v.function == name);
    own.any(|v| matches!(v.outcome, Outcome::Refuted { .. }))
}

fn runs(report: &Report) -> Vec<&Run> {
    report.examples.iter().map(|e| &e.run).collect()
}

/// A folder of its own, removed when the test ends.
struct Fixture(PathBuf);

impl Fixture {
    fn new(label: &str) -> Self {
        let name = format!("accord-capabilities-{}-{label}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn accord(&self, command: &str, source: &str, args: &[&str]) -> Output {
        let path = self.0.join("case.accord");
        fs::write(&path, source).unwrap();
        Command::new(env!("CARGO_BIN_EXE_accord"))
            .arg(command)
            .arg(path)
            .args(args)
            .env("ACCORD_PROFILE", "1")
            .env("ACCORD_LEDGER_DIR", &self.0)
            .env_remove("ACCORD_LEDGER")
            .env_remove("ACCORD_EXAMPLE_CACHE")
            .env_remove("ACCORD_BACKEND")
            .output()
            .unwrap()
    }

    /// Runs `source` with `input` as its standard input.
    fn run_with_input(&self, source: &str, input: &[u8]) -> Output {
        let path = self.0.join("main.accord");
        fs::write(&path, source).unwrap();
        let given = self.0.join("input");
        fs::write(&given, input).unwrap();
        Command::new(env!("CARGO_BIN_EXE_accord"))
            .arg("run")
            .arg(path)
            .env("ACCORD_LEDGER_DIR", &self.0)
            .stdin(fs::File::open(given).unwrap())
            .output()
            .unwrap()
    }

    /// Checks `source`: how many examples ran, and the receipt without what
    /// it says of reuse.
    fn check(&self, source: &str) -> (usize, Value) {
        let output = self.accord("check", source, &["--json"]);
        let stderr = String::from_utf8(output.stderr).unwrap();
        let executions = stderr
            .lines()
            .find_map(|line| line.strip_prefix("accord profile: example executions="))
            .unwrap_or_else(|| panic!("no count of executions: {stderr}"))
            .parse()
            .unwrap();
        let mut receipt = serde_json::from_slice(&output.stdout).unwrap();
        forget_reuse(&mut receipt);
        (executions, receipt)
    }
}

/// Removes every `reused`, the one thing a warm receipt says differently.
fn forget_reuse(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            fields.remove("reused");
            fields.values_mut().for_each(forget_reuse);
        }
        Value::Array(items) => items.iter_mut().for_each(forget_reuse),
        _ => {}
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// ---- What a caller's evidence depends on ----

/// Each definition of `source` that is no provider's, with its hash and the
/// key of every query its obligations ask, and its entry in the receipt.
fn callers(source: &str) -> BTreeMap<String, (String, Vec<String>)> {
    let report = checked(source);
    let caller = |name: &str| !name.contains('.');
    let definitions = report.definitions.iter().filter(|d| caller(&d.name));
    definitions
        .map(|d| {
            let own = report.verdicts.iter().filter(|v| v.function == d.name);
            let keys = own
                .map(|v| {
                    assert!(matches!(v.outcome, Outcome::Proved { .. }), "{v:?}");
                    format!("{:?} {} {} {}", v.kind, v.clause, v.key, v.definition)
                })
                .collect();
            (d.name.clone(), (d.hash.clone(), keys))
        })
        .collect()
}

#[test]
fn changing_the_bound_provider_changes_nothing_a_caller_proves() {
    let program = |bound: &str| {
        format!(
            "{CRYPTO}
fn main(args: List<Text>) -> i32 / {{ Crypto }}
    ensures result == 0
{{
    if long([1, 2]) {{ 0 }} else {{ 1 }}
}}

bundle Production {{ Crypto = {bound} }}

bind main with Production
"
        )
    };
    let zeros = callers(&program("Zeros"));
    let names: Vec<&str> = zeros.keys().map(String::as_str).collect();
    assert_eq!(names, ["long", "main", "receipt_id"]);
    assert!(zeros.values().all(|(_, keys)| !keys.is_empty()));
    assert_eq!(zeros, callers(&program("Ones")));
    // Nor does a provider's own body, or whether anything is bound at all.
    assert_eq!(
        zeros,
        callers(&program("Zeros").replace("\"0000", "\"abcd"))
    );
    let unbound = program("Zeros").replace("bind main with Production", "");
    assert_eq!(zeros, callers(&unbound));
    // What the capability promises does.
    let weaker = program("Zeros").replacen("length(result) == 64", "length(result) >= 64", 1);
    let report = checked(&weaker);
    assert!(!proved(&report, "receipt_id"));
    let hash = |name: &str| {
        let mut definitions = report.definitions.iter();
        definitions.find(|d| d.name == name).unwrap().hash.clone()
    };
    assert_ne!(zeros["receipt_id"].0, hash("receipt_id"));
}

#[test]
fn two_calls_with_equal_arguments_are_two_values() {
    let report = checked(&format!(
        "{CRYPTO}
fn repeats(body: Bytes) -> Bool / {{ Crypto }}
    ensures result
{{
    sha256(bytes: body) == sha256(bytes: body)
}}
"
    ));
    assert!(refuted(&report, "repeats"));
}

#[test]
fn a_warm_check_gives_the_same_receipts() {
    let fixture = Fixture::new("receipts");
    let solvers = solvers().with_ledger(&fixture.0);
    let source = format!(
        "{CRYPTO}\n{NEEDS}\n{CLOCK}\nexample elapsed() with {{ Clock = Ticking(Ticks {{ now: 0 }}) }} == 1000\n"
    );
    let receipts = |mut report: Report| {
        report.verdicts.iter_mut().for_each(|v| v.reused = false);
        (
            receipt::json(&report, "case.accord"),
            receipt::text(&report),
        )
    };
    let cold = verify(&source, &solvers).unwrap();
    let warm = verify(&source, &solvers).unwrap();
    assert!(warm.verdicts.iter().all(|v| v.reused));
    assert_eq!(receipts(warm), receipts(cold));
}

// ---- What a provider proves ----

#[test]
fn every_provider_proves_its_capabilitys_promise() {
    let report = checked(CRYPTO);
    for provider in ["Zeros.sha256", "Ones.sha256"] {
        assert!(proved(&report, provider));
        assert_eq!(standing(&report, provider), Standing::Verified);
    }
    // Its contract is the capability's, so its open cases aren't searched,
    // and the receipt doesn't say that it has no `ensures`.
    let json = receipt::json(&report, "case.accord").to_string();
    assert!(json.contains("openness_not_searched"));
    assert!(!json.contains("no_postcondition"));
    assert!(proved(&checked(CLOCK), "Ticking.now_ms"));
}

/// What a receipt says of a clause doesn't depend on how it is spaced.
#[test]
fn a_clause_without_a_space_is_one_in_the_receipt() {
    let source = "capability C {
    fn c(n: i64) -> i64
        requires(n > 0)
        ensures(result == 1)
}

provider P for C {
    fn c(n: i64) -> i64 {
        1
    }
}
";
    for source in [source.to_string(), source.replace("s(", "s (")] {
        let report = checked(&source);
        assert!(proved(&report, "P.c"));
        let json = receipt::json(&report, "case.accord").to_string();
        assert!(json.contains("openness_not_searched"));
        assert!(json.contains("admitted_domain"));
        assert!(!json.contains("no_postcondition"));
        assert!(!receipt::text(&report).contains("(no ensures)"));
    }
}

#[test]
fn a_provider_that_breaks_a_promise_is_refuted() {
    let report = checked(&CRYPTO.replacen("\"0000", "\"000", 1));
    assert!(refuted(&report, "Zeros.sha256"));
    assert!(proved(&report, "Ones.sha256"));
    assert_eq!(report.standing, Standing::Failed);
    // The promise is about the value of a `Reply`, not its state.
    let report = checked(&CLOCK.replace("value: now }", "value: s.now }"));
    assert!(refuted(&report, "Ticking.now_ms"));
}

#[test]
fn a_provider_may_assume_only_what_the_operation_requires() {
    let source = |requires: &str| {
        format!(
            "capability Next {{
    fn next(n: i64) -> i64
        {requires}
        ensures result > n
}}

provider Adds for Next {{
    fn next(n: i64) -> i64 {{
        n + 1
    }}
}}
"
        )
    };
    assert!(proved(&checked(&source("requires n < 1000")), "Adds.next"));
    assert!(refuted(&checked(&source("")), "Adds.next"));
}

#[test]
fn a_providers_proof_uses_what_it_needs_by_contract() {
    let report = checked(NEEDS);
    assert!(proved(&report, "FromSeed.next_id"));
    // `Seven` gives 7, so 8 is what runs, but no proof can know it.
    let report = checked(&NEEDS.replace("ensures result >= 1\n", "ensures result == 8\n"));
    assert!(refuted(&report, "FromSeed.next_id"));
}

// ---- Impossible promises ----

#[test]
fn a_promise_no_provider_proves_is_rejected() {
    let promise = "capability Never {\n    fn never() -> i64\n        ensures false\n}\n";
    assert_rejected(
        promise,
        &["`Never` promises `ensures false`", "no provider"],
    );
    let caller = "
fn anything() -> i64 / { Never }
    ensures result == 1
{
    never()
}
";
    let tries = "\nprovider Tries for Never {\n    fn never() -> i64 {\n        1\n    }\n}\n";
    let report = checked(&format!("{promise}{caller}{tries}"));
    assert!(refuted(&report, "Tries.never"));
    assert_eq!(report.standing, Standing::Failed);
    // The caller's own obligation follows from the impossible promise.
    assert_ne!(standing(&report, "anything"), Standing::Verified);
}

#[test]
fn providers_that_need_each_other_witness_no_promise() {
    let source = "capability Egg {
    fn egg() -> i64
        ensures false
}

capability Hen {
    fn hen() -> i64
        ensures false
}

provider Laid for Egg needs { Hen } {
    fn egg() -> i64 {
        hen()
    }
}

provider Hatched for Hen needs { Egg } {
    fn hen() -> i64 {
        egg()
    }
}
";
    let report = checked(source);
    for name in ["Laid.egg", "Hatched.hen"] {
        assert!(proved(&report, name));
        assert_eq!(standing(&report, name), Standing::Incomplete);
    }
    let mut definitions = report.definitions.iter();
    let laid = definitions.find(|d| d.name == "Laid.egg").unwrap();
    assert_eq!(laid.unverified_callees, ["Hen.hen"]);
}

/// A provider's declared needs count, not only those its bodies call: they
/// are what a `bind` follows, so no program could bind either of these.
#[test]
fn a_declared_need_is_enough_for_a_circular_witness() {
    let source = "capability A {
    fn a() -> i64
        ensures result == 1
}

capability B {
    fn b() -> i64
        ensures result == 1
}

provider P for A needs { B } {
    fn a() -> i64 {
        b()
    }
}

provider Q for B needs { A } {
    fn b() -> i64 {
        1
    }
}

fn caller() -> i64 / { B }
    ensures result == 1
{
    b()
}
";
    let report = checked(source);
    for (name, callee) in [("P.a", "B.b"), ("caller", "B.b")] {
        assert!(proved(&report, name));
        assert_eq!(standing(&report, name), Standing::Incomplete, "{name}");
        let definition = report.definitions.iter().find(|d| d.name == name).unwrap();
        assert_eq!(definition.unverified_callees, [callee]);
    }
    // Without the need that closes the cycle, `Q` shows `B`, and then `P`
    // shows `A`.
    let report = checked(&source.replace(" needs { A }", ""));
    for name in ["P.a", "Q.b", "caller"] {
        assert_eq!(standing(&report, name), Standing::Verified, "{name}");
    }
    // A cycle through a capability that promises nothing is one too.
    let silent = "capability A {
    fn a() -> i64
        ensures result == 1
}

capability B {
    fn b() -> i64
}

provider P for A needs { B } {
    fn a() -> i64 {
        if b() == 1 { 1 } else { 1 }
    }
}

provider Q for B needs { A } {
    fn b() -> i64 {
        a()
    }
}

fn caller() -> i64 / { A }
    ensures result == 1
{
    a()
}
";
    let report = checked(silent);
    for (name, callee) in [("P.a", "B.b"), ("Q.b", "A.a"), ("caller", "A.a")] {
        assert_ne!(standing(&report, name), Standing::Verified, "{name}");
        let definition = report.definitions.iter().find(|d| d.name == name).unwrap();
        assert_eq!(definition.unverified_callees, [callee]);
    }
    // One with no provider closes no cycle.
    let alone = "capability Log {
    fn log() -> Bool
}

capability A {
    fn a() -> i64
        ensures result == 1
}

provider P for A needs { Log } {
    fn a() -> i64 {
        if log() { 1 } else { 1 }
    }
}
";
    assert_eq!(standing(&checked(alone), "P.a"), Standing::Verified);
    // A need no body calls must be shown too, and is once it can be.
    let unused = source
        .replace(" needs { A }", "")
        .replace("        b()\n", "        1\n");
    let unused = format!("{unused}\nfn first() -> i64 / {{ A }} {{\n    a()\n}}\n");
    let report = checked(&unused);
    let first = report.definitions.iter().find(|d| d.name == "first");
    assert!(first.unwrap().unverified_callees.is_empty());
}

// ---- Examples ----

#[test]
fn a_stateful_provider_answers_from_its_next_state() {
    let report = checked(&format!(
        "{CLOCK}
fn three() -> List<i64> / {{ Clock }} {{
    [now_ms(), now_ms(), now_ms()]
}}

bundle Fixed {{ Clock = Ticking(Ticks {{ now: 0 }}) }}

example elapsed() with Fixed == 1000
example three() with Fixed == [0, 1000, 2000]
example three() with {{ Clock = Ticking(Ticks {{ now: 5000 }}) }} == [5000, 6000, 7000]
example elapsed() with Fixed == 999
"
    ));
    let [first, second, third, fourth] = runs(&report)[..] else {
        panic!("four examples")
    };
    assert_eq!([first, second, third], [&Run::Passed; 3]);
    let Run::Failed { reason } = fourth else {
        panic!("999 isn't what it gives")
    };
    assert_eq!(reason, "it gives 1000, not 999");
}

#[test]
fn one_instance_answers_every_provider_that_needs_it() {
    let report = checked(&format!(
        "{CLOCK}
capability Stamps {{
    fn stamp() -> i64
}}

provider Later for Stamps needs {{ Clock }} {{
    fn stamp() -> i64 {{
        now_ms()
    }}
}}

fn both() -> List<i64> / {{ Clock, Stamps }} {{
    [now_ms(), stamp(), now_ms()]
}}

example both() with {{ Clock = Ticking(Ticks {{ now: 0 }}), Stamps = Later }} == [0, 1000, 2000]
"
    ));
    assert_eq!(runs(&report), [&Run::Passed]);
}

#[test]
fn a_reply_is_told_from_a_type_of_that_name() {
    let example = "\nexample elapsed() with { Clock = Ticking(Ticks { now: 0 }) } == 1000\n";
    let own = format!("enum Reply {{ Answered(text: Text), Refused }}\n{CLOCK}{example}");
    assert_eq!(runs(&checked(&own)), [&Run::Passed]);
    let record = format!("record Reply {{ state: i64 }}\n{CLOCK}");
    assert_rejected(&record, &["`Ticking`", "declares another `Reply`"]);
}

#[test]
fn an_example_binds_only_providers_closed_to_the_host() {
    let source = |authority: &str, declared: &str, call: &str| {
        format!(
            "{declared}
capability Log {{
    fn log(line: Text) -> Bool
}}

provider Host for Log{authority} {{
    fn log(line: Text) -> Bool {{
        {call}
    }}
}}

fn greet() -> Bool / {{ Log }} {{
    log(\"hi\")
}}

example greet() with {{ Log = Host }} == true
"
        )
    };
    let write = "runtime fn write_stdout(text: Text) -> Bool / { stdout }";
    let source_of_stdout = source(" / { stdout }", write, "write_stdout(line)");
    assert_rejected(&source_of_stdout, &["`Host` has `stdout`", "example"]);
    // `sha256` has no effect, and is still the runtime's.
    let hash = "runtime fn sha256(bytes: Bytes) -> Text";
    let hashes = source("", hash, "length(sha256([1])) == 64");
    assert_rejected(
        &hashes,
        &["`Host` reaches `sha256`", "the runtime provides"],
    );
    // An effect is no more hidden in a provider than in a function.
    let hidden = source("", write, "write_stdout(line)");
    let hidden = hidden.split("\nexample").next().unwrap();
    assert_rejected(hidden, &["`stdout`"]);
}

#[test]
fn a_pass_is_reused_until_a_bound_provider_changes() {
    let fixture = Fixture::new("cache");
    let source = format!(
        "{NEEDS}
{CLOCK}
bundle Fixed {{ Ids = FromSeed, Seed = Seven, Clock = Ticking(Ticks {{ now: 0 }}) }}

example id() with Fixed >= 0
example elapsed() with Fixed == 1000
"
    )
    .replace("Fixed >= 0", "Fixed == 8");
    let (cold, receipt) = fixture.check(&source);
    assert_eq!(cold, 2);
    assert_eq!(fixture.check(&source), (0, receipt.clone()));
    // Each edit runs the example that reaches it again, and only that one.
    // One in a provider only needed by the bound one counts.
    let needed = source.replace("        7\n", "        3 + 4\n");
    assert_eq!(fixture.check(&needed).0, 1);
    let direct = source.replace("seed() + 1", "1 + seed()");
    assert_eq!(fixture.check(&direct).0, 1);
    let stateful = source.replace("now + 1000 }", "1000 + now }");
    assert_eq!(fixture.check(&stateful).0, 1);
    let first = source.replace("Ticks { now: 0 }) }", "Ticks { now: 10 }) }");
    assert_eq!(fixture.check(&first).0, 1);
    assert_eq!(fixture.check(&source).0, 0);
    // A wrong body isn't hidden by the stored pass.
    let (ran, receipt) = fixture.check(&source.replace("        7\n", "        9\n"));
    assert_eq!(ran, 1);
    assert_eq!(receipt["standing"], "failed");
}

// ---- The graph of bindings ----

#[test]
fn every_capability_reached_is_bound_once() {
    let example = |with: &str| format!("{NEEDS}\nexample id() with {with} == 8\n");
    assert_eq!(
        runs(&checked(&example("{ Ids = FromSeed, Seed = Seven }"))),
        [&Run::Passed]
    );
    assert_rejected(
        &example("{ Seed = Seven }"),
        &["`id` reaches `Ids`", "nothing here binds it"],
    );
    assert_rejected(
        &example("{ Ids = FromSeed }"),
        &["`id` reaches `Seed`", "`Ids` (`FromSeed`) needs `Seed`"],
    );
    assert_rejected(
        &example("{ Ids = FromSeed, Seed = Seven, Seed = Seven }"),
        &["`Seed` is bound twice"],
    );
    let bundles =
        "\nbundle First { Ids = FromSeed, Seed = Seven }\n\nbundle Second { Seed = Seven }\n";
    let twice = example("First, Second") + bundles;
    assert_rejected(&twice, &["`Seed` is bound twice", "`First`", "`Second`"]);
    let split = twice.replace("Ids = FromSeed, Seed = Seven", "Ids = FromSeed");
    assert_eq!(runs(&checked(&split)), [&Run::Passed]);
    let none = format!("{NEEDS}\nexample id() == 8\n");
    assert_rejected(&none, &["`id` uses `Ids`", "with"]);
    assert_rejected(&example("Missing"), &["unknown bundle `Missing`"]);
    assert_rejected(
        &example("{ Ids = Seven, Seed = Seven }"),
        &["`Seven` provides `Seed`, not `Ids`"],
    );
}

#[test]
fn a_cycle_of_needs_is_rejected_with_its_path() {
    let source = "capability A {
    fn a() -> i64
}

capability B {
    fn b() -> i64
}

capability C {
    fn c() -> i64
}

provider AfromB for A needs { B } {
    fn a() -> i64 {
        b()
    }
}

provider BfromC for B needs { C } {
    fn b() -> i64 {
        c()
    }
}

provider CfromA for C needs { A } {
    fn c() -> i64 {
        a()
    }
}

fn start() -> i64 / { A } {
    a()
}
";
    let path = "`A` (`AfromB`) needs `B` (`BfromC`) needs `C` (`CfromA`) needs `A` (`AfromB`)";
    let all = "{ A = AfromB, B = BfromC, C = CfromA }";
    assert_rejected(&format!("{source}\nbundle Loop {all}\n"), &["`Loop`", path]);
    let example = format!("{source}\nexample start() with {all} == 1\n");
    assert_rejected(&example, &["`start`", path]);
    // Two bundles, neither with a cycle of its own, close one together.
    let bundles = "\nbundle Two { A = AfromB, B = BfromC }\n\nbundle One { C = CfromA }\n";
    let bound = format!(
        "{source}{bundles}
fn main(args: List<Text>) -> i32 / {{ A }} {{
    if a() == 1 {{ 0 }} else {{ 1 }}
}}

bind main with Two, One
"
    );
    assert_rejected(&bound, &["`main`", path]);
    let own = source.replace("for A needs { B }", "for A needs { A }");
    assert_rejected(&own, &["`AfromB` needs `A`, the capability it provides"]);
}

#[test]
fn a_program_binds_once_and_without_a_state() {
    let main = "
fn main(args: List<Text>) -> i32 / { Clock } {
    if now_ms() == 0 { 0 } else { 1 }
}

bundle Fixed { Clock = Ticking(Ticks { now: 0 }) }

bind main with Fixed
";
    assert_rejected(
        &format!("{CLOCK}{main}"),
        &["`Ticking` keeps a state", "only an example"],
    );
    let twice = format!(
        "{CRYPTO}\nbundle P {{ Crypto = Zeros }}\n\nfn main(args: List<Text>) -> i32 / {{ Crypto }} {{\n    if long([]) {{ 0 }} else {{ 1 }}\n}}\n\nbind main with P\n"
    );
    assert!(checked(&twice).standing != Standing::Failed);
    assert_rejected(
        &format!("{twice}\nbind main with P\n"),
        &["one `bind main`"],
    );
    let nothing = format!("{CRYPTO}\nbundle P {{ Crypto = Zeros }}\n\nbind main with P\n");
    assert_rejected(&nothing, &["`bind` names `main`"]);
}

#[test]
fn a_state_is_given_exactly_where_one_is_kept() {
    let with =
        |bound: &str| format!("{CLOCK}\nexample elapsed() with {{ Clock = {bound} }} == 1000\n");
    assert_rejected(&with("Ticking"), &["`Ticking` keeps a `Ticks`"]);
    assert_rejected(&with("Ticking(5)"), &["a `Ticks` is needed here"]);
    let zeros = format!("{CRYPTO}\nbundle P {{ Crypto = Zeros(1) }}\n");
    assert_rejected(&zeros, &["`Zeros` keeps no state"]);
}

// ---- Callers and signatures ----

/// A choice nothing reaches is allowed, and must still be a valid one, in
/// place as in a bundle.
#[test]
fn a_choice_nothing_reaches_is_checked() {
    let source = |with: &str| {
        format!(
            "capability C {{
    fn c() -> i64
}}

capability D {{
    fn d() -> i64
}}

provider P(s: i64) for C {{
    fn c() -> Reply<i64, i64> {{
        Reply {{ state: s, value: s }}
    }}
}}

provider Q for C needs {{ D }} {{
    fn c() -> i64 {{
        d()
    }}
}}

provider R for D needs {{ C }} {{
    fn d() -> i64 {{
        c()
    }}
}}

fn f() -> i64 {{
    2
}}

example f() with {{ {with} }} == 2
"
        )
    };
    let report = checked(&source("C = P(1)"));
    assert_eq!(runs(&report), [&Run::Passed]);
    assert_rejected(&source("C = P(\"bad\")"), &["`P` keeps a `i64`"]);
    assert_rejected(&source("C = P"), &["`P` keeps a `i64`"]);
    assert_rejected(&source("C = Q, D = R"), &["need each other"]);
    // Two bundles are one set of choices.
    let split = |choice: &str| {
        let base = source("C = P(1)");
        let base = base.split("\nexample").next().unwrap().to_string();
        format!(
            "{base}
bundle X {{ C = Q }}

bundle Y {{ D = R }}

fn main(args: List<Text>) -> i32 {{
    0
}}

{choice}
"
        )
    };
    checked(&split(""));
    for choice in ["bind main with X, Y", "example f() with X, Y == 2"] {
        assert_rejected(
            &split(choice),
            &["need each other", "`C` (`Q`) needs `D` (`R`) needs `C`"],
        );
    }
}

/// An example binds nothing that reaches the host, even where the function it
/// calls doesn't use it.
#[test]
fn a_choice_nothing_reaches_is_closed_to_the_host() {
    let source = |with: &str| {
        format!(
            "runtime fn write_stdout(text: Text) -> Bool / {{ stdout }}

capability Log {{
    fn log() -> Bool
}}

provider Host for Log / {{ stdout }} {{
    fn log() -> Bool {{
        write_stdout(\"x\")
    }}
}}

bundle Production {{ Log = Host }}

fn f() -> i64 {{
    2
}}

example f() with {with} == 2
"
        )
    };
    for with in ["{ Log = Host }", "Production"] {
        assert_rejected(&source(with), &["`Host` has `stdout`", "example"]);
    }
}

/// `Definition` is public, so another crate can build one from another.
#[test]
fn a_definition_is_built_outside_the_crate() {
    let report = checked(CRYPTO);
    let d = report.definitions[0].clone();
    let hash = d.hash.clone();
    let alias = Definition {
        name: "alias".into(),
        ..d
    };
    assert_eq!((alias.name.as_str(), alias.hash), ("alias", hash));
}

#[test]
fn a_caller_lists_each_capability_it_uses() {
    let effects = "receipt_id(body: Bytes) -> Text / { Crypto }";
    let unlisted = CRYPTO.replace(effects, "receipt_id(body: Bytes) -> Text");
    let asks = "`receipt_id` calls `sha256`, which uses `Crypto`: add it to `receipt_id`'s effects";
    assert_rejected(&unlisted, &[asks]);
    let qualified = unlisted.replacen("    sha256(bytes: body)", "    Crypto.sha256(body)", 1);
    assert_rejected(&qualified, &["which uses `Crypto`"]);
    // Through another function too.
    let long = CRYPTO.replace(
        "long(body: Bytes) -> Bool / { Crypto }",
        "long(body: Bytes) -> Bool",
    );
    assert_rejected(&long, &["`long`", "which uses `Crypto`"]);
    let provider = NEEDS.replace(" needs { Seed }", "");
    assert_rejected(
        &provider,
        &["`FromSeed.next_id` calls `seed`, which uses `Seed`"],
    );
    let unknown = CRYPTO.replace(effects, "receipt_id(body: Bytes) -> Text / { Crypt }");
    assert_rejected(&unknown, &["`Crypt` isn't an effect or a capability"]);
}

/// A `fold` calls its step once per item, so the step's list is part of what
/// its caller must list.
#[test]
fn a_folds_step_is_a_call_of_it() {
    let source = |step: &str, lists: &str, gives: &str, bind: &str| {
        format!(
            "runtime type Chunks

runtime fn stdin_chunks() -> Chunks / {{ stdin }}

runtime fn write_stdout(text: Text) -> Bool / {{ stdout }}

capability C {{
    fn get() -> i64
}}

provider P for C {{
    fn get() -> i64 {{
        1
    }}
}}

record R {{ n: i64 }}

fn step(r: R, c: Bytes) -> R / {{ {step} }} {{
    R {{ n: {gives} }}
}}

fn main(args: List<Text>) -> i32 / {{ {lists} }} {{
    match fold c in stdin_chunks() from r = R {{ n: 0 }}: step(r: r, c: c) {{
        | Ended(s) => if s.n == 1 {{ 0 }} else {{ 1 }}
        | Interrupted(state: _, message: _) => 2
    }}
}}
{bind}"
        )
    };
    let bind = "\nbind main with P1\n\nbundle P1 { C = P }\n";
    let unlisted = source("C", "stdin", "get()", "");
    assert_rejected(&unlisted, &["`main` calls `step`, which uses `C`"]);
    // Binding it doesn't stand in for listing it.
    let bound = source("C", "stdin", "get()", bind);
    assert_rejected(&bound, &["`main` calls `step`, which uses `C`"]);
    // An effect is held to the same rule.
    let writes = "if write_stdout(\"x\") { 1 } else { 0 }";
    let effect = source("stdout", "stdin", writes, "");
    assert_rejected(&effect, &["`main` calls `step`, which uses `stdout`"]);

    let fixture = Fixture::new("fold-step");
    let listed = source("C", "stdin, C", "get()", "");
    let refused = fixture.run_with_input(&listed, b"x");
    assert_eq!(refused.status.code(), Some(4));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("bind main"));
    let runs = fixture.run_with_input(&source("C", "stdin, C", "get()", bind), b"x");
    assert_eq!(runs.status.code(), Some(0), "{runs:?}");
}

#[test]
fn an_operation_two_capabilities_have_is_qualified() {
    let source = |call: &str, extra: &str| {
        format!(
            "capability Left {{
    fn read() -> i64
}}

capability Right {{
    fn read() -> i64
}}
{extra}
fn both() -> i64 / {{ Left, Right }} {{
    {call}
}}
"
        )
    };
    assert_rejected(
        &source("read()", ""),
        &["ambiguous", "`Left.read`", "`Right.read`"],
    );
    checked(&source("Right.read()", ""));
    assert_rejected(
        &source("Right.write()", ""),
        &["`Right` has no operation `write`"],
    );
    let function = "\nfn read() -> i64 {\n    1\n}\n";
    assert_rejected(
        &source("read()", function),
        &["ambiguous", "the function `read`"],
    );
}

#[test]
fn a_provider_has_its_capabilitys_signatures() {
    let provider = |operations: &str| {
        format!(
            "capability Next {{\n    fn next(n: i64) -> i64\n    fn last() -> i64\n}}\n\nprovider P for Next {{\n{operations}}}\n"
        )
    };
    let last = "    fn last() -> i64 {\n        1\n    }\n";
    let next = "    fn next(n: i64) -> i64 {\n        n\n    }\n";
    checked(&provider(&format!("{last}{next}")));
    assert_rejected(&provider(last), &["`P` doesn't provide `next`"]);
    for wrong in [
        "next(m: i64) -> i64",
        "next(n: i32) -> i64",
        "next(n: i64) -> Bool",
    ] {
        let next = next.replace("next(n: i64) -> i64", wrong);
        assert_rejected(
            &provider(&format!("{last}{next}")),
            &["its operation is `fn next(n: i64) -> i64`"],
        );
    }
    let extra = format!("{last}{next}    fn more() -> i64 {{\n        1\n    }}\n");
    assert_rejected(&provider(&extra), &["`Next` has no operation `more`"]);
    let bare = CLOCK.replace("-> Reply<Ticks, i64>", "-> i64");
    assert_rejected(
        &bare,
        &["its operation is `fn now_ms() -> Reply<Ticks, i64>`"],
    );
}

// ---- Packages ----

fn package(name: &str, dependencies: &[&str], source: &str) -> Package {
    Package {
        name: name.to_string(),
        dependencies: dependencies.iter().map(|d| d.to_string()).collect(),
        files: vec![("main.accord".to_string(), source.to_string())],
    }
}

fn program(root: &str, clock: &str) -> Result<Report, accord::Diagnostic> {
    let sources = Sources {
        packages: vec![
            package("app", &["clock"], root),
            package("clock", &[], clock),
        ],
    };
    accord::verify_program(&sources, None, &solvers())
}

#[test]
fn an_imported_package_declares_and_only_the_root_binds() {
    let public = CLOCK
        .replace("capability", "pub capability")
        .replace("record", "pub record")
        .replace("provider", "pub provider");
    let clock = format!("{public}\npub bundle Fixed {{ Clock = Ticking(Ticks {{ now: 0 }}) }}\n");
    let root = "import clock

fn twice() -> i64 / { clock.Clock } {
    let first = now_ms()
    let second = clock.Clock.now_ms()
    second - first
}

example twice() with clock.Fixed == 1000
example twice() with { clock.Clock = clock.Ticking(clock.Ticks { now: 7 }) } == 1000
";
    let report = program(root, &clock).unwrap();
    assert_eq!(runs(&report), [&Run::Passed; 2]);
    assert!(proved(&report, "clock.Ticking.now_ms"));
    let hidden = clock.replace("pub capability", "capability");
    let message = program(root, &hidden).unwrap_err().message;
    assert!(message.contains("`Clock`"), "{message}");
    let private = clock.replace("pub record", "record");
    let unnamed = root.split("\nexample").next().unwrap();
    let message = program(unnamed, &private).unwrap_err().message;
    assert!(
        message.contains("`Ticking` is `pub` but names `Ticks`"),
        "{message}"
    );
    // A `bind` belongs to the root, whatever the package holds.
    let main = "\nfn main(args: List<Text>) -> i32 {\n    0\n}\n\nbind main with Fixed\n";
    let rejected = program(root, &format!("{clock}{main}")).unwrap_err();
    assert_eq!(rejected.file.as_deref(), Some("clock/main.accord"));
    assert!(
        rejected
            .message
            .contains("only the program's root package binds")
    );
}

/// The promise of an imported capability is kept by its own package: a
/// provider of the root shows nothing to the package's other users.
#[test]
fn a_witness_is_of_the_capabilitys_package() {
    let clock = "pub capability Clock {\n    fn now_ms() -> i64\n        ensures result >= 0\n}\n";
    let root = "import clock

provider Zero for clock.Clock {
    fn now_ms() -> i64 {
        0
    }
}
";
    let rejected = program(root, clock).unwrap_err();
    assert_eq!(rejected.file.as_deref(), Some("clock/main.accord"));
    assert!(rejected.message.contains("its package has no provider"));
}

/// What the root declares isn't in an imported package's view.
#[test]
fn the_roots_names_change_nothing_in_an_imported_package() {
    let clock = "pub capability Clock {
    fn read() -> i64
}

record Ticks { now: i64 }

provider Ticking(s: Ticks) for Clock {
    fn read() -> Reply<Ticks, i64> {
        Reply { state: s, value: s.now }
    }
}

fn inner() -> i64 / { Clock } {
    read()
}

example inner() with { Clock = Ticking(Ticks { now: 3 }) } == 3
";
    let root = "import clock

fn outer() -> i64 / { clock.Clock } {
    clock.Clock.read()
}
";
    let own = "\nfn read() -> i64 {\n    9\n}\n\nrecord Reply { n: i64 }\n";
    for root in [root.to_string(), format!("{root}{own}")] {
        let report = program(&root, clock).unwrap();
        assert_eq!(runs(&report), [&Run::Passed]);
    }
    // In the root, the short form still has two meanings.
    let short = root.replace("clock.Clock.read()", "read()");
    let message = program(&format!("{short}{own}"), clock)
        .unwrap_err()
        .message;
    assert!(message.contains("ambiguous"), "{message}");
}

/// A capability that promises nothing closes a cycle whatever package its
/// provider is in.
#[test]
fn a_cycle_over_two_packages_witnesses_no_promise() {
    let clock = "pub capability B {
    fn b() -> i64
}
";
    let root = "import clock

capability A {
    fn a() -> i64
        ensures result == 1
}

provider P for A needs { clock.B } {
    fn a() -> i64 {
        if b() == 1 { 1 } else { 1 }
    }
}

provider Q for clock.B needs { A } {
    fn b() -> i64 {
        a()
    }
}

fn caller() -> i64 / { A }
    ensures result == 1
{
    a()
}
";
    let report = program(root, clock).unwrap();
    // `Q.b` has nothing to prove, so it is unverified whatever it calls.
    for (name, callee, want) in [
        ("P.a", "clock.B.b", Standing::Incomplete),
        ("Q.b", "A.a", Standing::Unverified),
        ("caller", "A.a", Standing::Incomplete),
    ] {
        assert_eq!(standing(&report, name), want, "{name}");
        let definition = report.definitions.iter().find(|d| d.name == name).unwrap();
        assert_eq!(definition.unverified_callees, [callee]);
    }
    // Another provider that needs nothing breaks it, and so does having none.
    let grounded = "\nprovider Zero for clock.B {\n    fn b() -> i64 {\n        0\n    }\n}\n";
    let (before, rest) = root.split_once("provider Q").unwrap();
    let (_, after) = rest.split_once("\nfn caller").unwrap();
    let none = format!("{before}fn caller{after}");
    for root in [format!("{root}{grounded}"), none] {
        let report = program(&root, clock).unwrap();
        for name in ["P.a", "caller"] {
            assert_eq!(standing(&report, name), Standing::Verified, "{name}");
        }
    }
}

// ---- Running and building ----

const HELLO: &str = "runtime fn write_stdout(text: Text) -> Bool / { stdout }

capability Greeting {
    fn greeting(name: Text) -> Text
        ensures length(result) > 0
}

capability Mark {
    fn mark() -> Text
}

provider Hello for Greeting needs { Mark } {
    fn greeting(name: Text) -> Text {
        \"hello \" + name + mark()
    }
}

provider Bye for Greeting needs { Mark } {
    fn greeting(name: Text) -> Text {
        \"bye \" + name + mark()
    }
}

provider Dot for Mark {
    fn mark() -> Text {
        \".\"
    }
}

fn main(args: List<Text>) -> i32 / { Greeting, stdout } {
    let wrote = if length(args) == 1 { write_stdout(greeting(args[0])) } else { false }
    if wrote { 0 } else { 2 }
}

bundle Production { Greeting = Hello, Mark = Dot }

bind main with Production
";

#[test]
fn a_program_runs_with_the_providers_it_binds() {
    let fixture = Fixture::new("run");
    let ran = |source: &str| {
        let output = fixture.accord("run", source, &["Ana"]);
        let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
        (
            output.status.code(),
            text(output.stdout),
            text(output.stderr),
        )
    };
    // A join's length is assumed to fit only where it is shown to.
    let short = HELLO
        .replace(
            "fn greeting(name: Text) -> Text\n        ensures",
            "fn greeting(name: Text) -> Text\n        requires length(name) < 100\n        ensures",
        )
        .replace(
            "fn mark() -> Text\n}",
            "fn mark() -> Text\n        ensures length(result) < 100\n}",
        )
        .replace(
            "length(args) == 1 {",
            "length(args) == 1 and all a in args: length(a) < 100 {",
        );
    let (code, stdout, stderr) = ran(&short);
    assert_eq!((code, stdout.as_str()), (Some(0), "hello Ana."), "{stderr}");
    let (code, stdout, _) = ran(&short.replace("Greeting = Hello", "Greeting = Bye"));
    assert_eq!((code, stdout.as_str()), (Some(0), "bye Ana."));
    let (code, _, stderr) = ran(&short.replace("bind main with Production\n", ""));
    assert_ne!(code, Some(0));
    assert!(stderr.contains("`main` uses `Greeting`, and nothing chooses its provider"));
}

#[test]
fn a_build_refuses_capabilities() {
    let fixture = Fixture::new("build");
    let out = fixture.0.join("out");
    let out = out.to_str().unwrap();
    for target in ["typescript", "native", "c"] {
        let output = fixture.accord("build", HELLO, &["--target", target, "--out", out]);
        assert_ne!(output.status.code(), Some(0), "{target}");
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(
            stderr.contains("doesn't write capabilities yet"),
            "{target}: {stderr}"
        );
    }
}

// ---- Formatting ----

#[test]
fn formatting_is_stable_and_keeps_every_declaration() {
    let source = "pub capability Crypto{
/// The digest.
fn sha256(bytes:Bytes)->Text intent \"hex\" requires length(bytes)<10 ensures length(result)==64
// Between.
fn other()->i64}
pub record Ticks{now:i64}
pub capability Clock{fn now_ms()->i64}
pub provider Zeros for Crypto needs{Clock,}/{stdin,stdout}{fn sha256(bytes:Bytes)->Text{\"0\"}

fn other()->i64{now_ms()}}
pub provider Ticking(s:Ticks) for Clock{fn now_ms()->Reply<Ticks,i64>{Reply{state:s,value:1}}}
pub bundle Fixed{Crypto=Zeros,Clock=Ticking(Ticks{now:0}),}
bundle Wide{Crypto=AVeryLongProviderNameToFillTheLine,Clock=AnotherVeryLongProviderNameHere(Ticks{now:0})}
bind   main with Fixed,Wide
example f(x:1)with Fixed,Wide==2
example f(x:1)with{Crypto=Zeros,Clock=Ticking(Ticks{now:0})}==2
";
    let want = "pub capability Crypto {
    /// The digest.
    fn sha256(bytes: Bytes) -> Text
        intent \"hex\"
        requires length(bytes) < 10
        ensures length(result) == 64
    // Between.
    fn other() -> i64
}

pub record Ticks { now: i64 }

pub capability Clock {
    fn now_ms() -> i64
}

pub provider Zeros for Crypto needs { Clock } / { stdin, stdout } {
    fn sha256(bytes: Bytes) -> Text
    {
        \"0\"
    }

    fn other() -> i64
    {
        now_ms()
    }
}

pub provider Ticking(s: Ticks) for Clock {
    fn now_ms() -> Reply<Ticks, i64>
    {
        Reply { state: s, value: 1 }
    }
}

pub bundle Fixed { Crypto = Zeros, Clock = Ticking(Ticks { now: 0 }) }

bundle Wide {
    Crypto = AVeryLongProviderNameToFillTheLine,
    Clock = AnotherVeryLongProviderNameHere(Ticks { now: 0 }),
}

bind main with Fixed, Wide

example f(x: 1) with Fixed, Wide == 2
example f(x: 1) with { Crypto = Zeros, Clock = Ticking(Ticks { now: 0 }) } == 2
";
    let formatted = accord::format::format_source(source).unwrap();
    assert_eq!(formatted, want);
    assert_eq!(accord::format::format_source(&formatted).unwrap(), want);
}
