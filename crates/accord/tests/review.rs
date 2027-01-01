//! The review view must describe the contract without requiring the body.
use accord::{Solvers, receipt, verify};

#[test]
fn review_contains_the_domain_contract_evidence_and_limits_without_the_body() {
    let source = "enum Decision { Deny, Allow }
fn allowed(n: i64) -> Decision
    intent \"Allow positive counts.\"
    requires n >= 0
    ensures result == Allow implies n > 0
    ensures n > 0 implies result == Allow
{ if n > 0 { Allow } else { Deny } }
example allowed(0) == Deny
";
    let solvers = Solvers::from_env().expect("solvers").with_mutation();
    let report = verify(source, &solvers).expect("checked");
    let json: serde_json::Value =
        serde_json::from_str(&receipt::json(&report, "review.accord")).expect("JSON");
    let d = &json["definitions"][0];
    assert_eq!(d["signature"], "fn allowed(n: i64) -> Decision");
    assert_eq!(d["specification"][0]["text"], "requires n >= 0");
    assert_eq!(d["specification"].as_array().unwrap().len(), 3);
    assert_eq!(
        d["types"][0]["variants"],
        serde_json::json!(["Deny", "Allow"])
    );
    assert_eq!(d["review_hash"].as_str().map(str::len), Some(64));
    assert!(d.get("body").is_none());
    assert!(
        d["not_proved"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["kind"] == "intent_alignment")
    );
    let text = receipt::text(&report);
    for expected in [
        "fn allowed(n: i64) -> Decision",
        "enum Decision { Deny, Allow }",
        "requires n >= 0",
        "example allowed(0) == Deny",
        "not_proved",
        "intent_alignment",
    ] {
        assert!(text.contains(expected), "missing {expected}: {text}");
    }
    assert!(!text.contains("if n > 0 { Allow } else { Deny }"));
}

/// A clause, an example and a row are shown whole, on however many lines they
/// are written and whatever their texts hold; only comments are left out.
#[test]
fn a_clause_is_shown_whole_however_it_is_laid_out() {
    let solvers = Solvers::from_env().expect("solvers");
    let source = "fn local(url: Text) -> Bool
    requires length(url) > 0 // never empty
        and length(url) < 90
    ensures result == (url == \"http://localhost\"
        // or nothing
        or url == \"file://\")
decide {
    | url == \"http://localhost\" => true
    | otherwise                 => url == \"file://\"
}
example local(\"http://other\") == false
";
    let report = verify(source, &solvers).expect("checked");
    let json: serde_json::Value =
        serde_json::from_str(&receipt::json(&report, "rule")).expect("JSON");
    let d = &json["definitions"][0];
    let clause = "ensures result == (url == \"http://localhost\" or url == \"file://\")";
    assert_eq!(
        d["specification"][0]["text"],
        "requires length(url) > 0 and length(url) < 90"
    );
    assert_eq!(d["specification"][1]["text"], clause);
    assert_eq!(d["obligations"][0]["clause"], clause);
    assert_eq!(
        d["obligations"][2]["clause"],
        "| url == \"http://localhost\" => true"
    );
    assert_eq!(
        d["examples"][0]["text"],
        "example local(\"http://other\") == false"
    );
    assert!(receipt::text(&report).contains(clause));
}

#[test]
fn row_reachability_is_existential_evidence_without_printing_the_body() {
    let solvers = Solvers::from_env().expect("solvers");
    let source = "fn identity(a: Bool) -> Bool\n    ensures result == a\ndecide {\n | a => true\n | otherwise => false\n}\n";
    let report = verify(source, &solvers).expect("checked");
    let j: serde_json::Value = serde_json::from_str(&receipt::json(&report, "rule")).unwrap();
    let row = &j["definitions"][0]["obligations"][2];
    assert_eq!(row["kind"], "row_reachability");
    assert_eq!(row["polarity"], "existential");
    assert_eq!(row["witness"][0]["value"], true);
    assert!(!receipt::text(&report).contains("| a => true"));
}

#[test]
fn a_measure_is_a_termination_obligation_with_a_counterexample() {
    let solvers = Solvers::from_env().expect("solvers");
    let source = "fn steps(n: i32) -> i32\n    requires n >= 0\n    decreases 10 - n\n{\n    if n == 0 { 0 } else { steps(n - 1) }\n}\n";
    let report = verify(source, &solvers).expect("checked");
    let j: serde_json::Value = serde_json::from_str(&receipt::json(&report, "rule")).unwrap();
    let d = &j["definitions"][0];
    assert_eq!(d["specification"][1]["text"], "decreases 10 - n");
    let termination = d["obligations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["kind"] == "termination")
        .expect("a termination obligation");
    assert_eq!(termination["polarity"], "universal");
    assert_eq!(
        termination["clause"],
        "`steps(n - 1)` meets `decreases 10 - n`"
    );
    assert_eq!(termination["outcome"], "refuted");
    assert!(termination["counterexample"].is_array());
}

#[test]
fn review_identity_changes_with_intent_but_not_cache_reuse() {
    let solvers = Solvers::from_env().unwrap();
    let source = "fn flag() -> Bool\n intent \"Original purpose.\"\n ensures result\n{ true }\nexample flag() == true";
    let first = verify(source, &solvers).unwrap();
    let read = |report: &accord::Report| -> serde_json::Value {
        serde_json::from_str(&receipt::json(report, "rule")).unwrap()
    };
    let a = read(&first);
    let mut reused = first;
    for v in &mut reused.verdicts {
        v.reused = true;
    }
    assert_eq!(
        a["definitions"][0]["review_hash"],
        read(&reused)["definitions"][0]["review_hash"]
    );
    let edited = verify(
        &source.replace("Original purpose.", "Changed purpose."),
        &solvers,
    )
    .unwrap();
    let b = read(&edited);
    assert_eq!(a["definitions"][0]["hash"], b["definitions"][0]["hash"]);
    assert_ne!(
        a["definitions"][0]["review_hash"],
        b["definitions"][0]["review_hash"]
    );
    let examples = verify(
        &source.replace("example flag() == true", "example flag() == false"),
        &solvers,
    )
    .unwrap();
    assert_ne!(
        a["definitions"][0]["review_hash"],
        read(&examples)["definitions"][0]["review_hash"]
    );
}

#[test]
fn review_identity_changes_with_the_values_variants_have_outside() {
    let solvers = Solvers::from_env().unwrap();
    let hashes = |declaration: &str| {
        let source =
            format!("{declaration}\nfn first() -> Verdict ensures result == Allow {{ Allow }}\n");
        let report = verify(&source, &solvers).unwrap();
        let json: serde_json::Value =
            serde_json::from_str(&receipt::json(&report, "rule")).unwrap();
        let of = |key: &str| json["definitions"][0][key].as_str().unwrap().to_owned();
        (of("hash"), of("review_hash"))
    };
    let plain = hashes("enum Verdict { Allow, Block }");
    let same = hashes("enum Verdict { Allow = \"allow\", Block = \"block\" }");
    let swapped = hashes("enum Verdict { Allow = \"block\", Block = \"allow\" }");
    assert_eq!(plain, same, "writing out the default changes nothing");
    assert_ne!(
        plain.0, swapped.0,
        "wire values belong to the representation"
    );
    assert_ne!(plain.1, swapped.1, "a reviewer's packet does");
}

#[test]
fn contract_strength_is_not_claimed_for_a_refuted_baseline() {
    let solvers = Solvers::from_env().unwrap().with_mutation();
    let source = "fn wrong(a: Bool) -> Bool\n ensures result == a\n{ not a }";
    let report = verify(source, &solvers).unwrap();
    assert_eq!(report.standing, accord::Standing::Failed);
    assert!(
        report.strength.is_empty(),
        "fixing a bad body is not evidence of a weak contract"
    );
    let j: serde_json::Value = serde_json::from_str(&receipt::json(&report, "rule")).unwrap();
    assert!(j["definitions"][0]["strength"].is_null());
    assert!(receipt::text(&report).contains("mutation_not_run"));
}

#[test]
fn enum_list_counterexamples_use_source_variants_in_typed_values() {
    let solvers = Solvers::from_env().unwrap();
    let source = "enum Verdict { Accept, Retry }\nfn wrong(items: List<Verdict>) -> Bool\n ensures not result\n{ Verdict.Retry in items }";
    let report = verify(source, &solvers).unwrap();
    let j: serde_json::Value = serde_json::from_str(&receipt::json(&report, "rule")).unwrap();
    let input = &j["definitions"][0]["obligations"][0]["counterexample"][0];
    assert_eq!(input["valid"], true, "{input}");
    assert!(
        input["value"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("Retry"))
    );
    assert!(input["source"].as_str().unwrap().contains("Verdict.Retry"));
}

#[test]
fn record_and_variant_counterexamples_decode_their_fields() {
    let solvers = Solvers::from_env().unwrap();
    let source = "enum Step { Stay, Add(amount: i32) }
record Pair {
    left: Step,
    total: i64,
}
fn wrong(pair: Pair) -> Bool
    ensures not result
{ pair.left != Stay and pair.total > 0 }";
    let report = verify(source, &solvers).unwrap();
    let j: serde_json::Value = serde_json::from_str(&receipt::json(&report, "rule")).unwrap();
    let input = &j["definitions"][0]["obligations"][0]["counterexample"][0];
    assert_eq!(input["valid"], true, "{input}");
    assert_eq!(
        input["type"],
        serde_json::json!({"kind": "record", "name": "Pair"})
    );
    assert_eq!(input["value"]["left"]["variant"], "Add", "{input}");
    assert!(input["value"]["left"]["fields"]["amount"].is_string());
    assert!(input["value"]["total"].is_string());
    let written = input["source"].as_str().unwrap();
    assert!(
        written.starts_with("Pair { left: Step.Add(amount: "),
        "{written}"
    );
}

/// A definition's `field` in the receipt `json`, by its name.
fn field_of(json: &serde_json::Value, name: &str, field: &str) -> serde_json::Value {
    json["definitions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["name"] == name)
        .unwrap()[field]
        .clone()
}

/// Whether the definition `name` lists the limit `kind` under `not_proved`.
fn limited(json: &serde_json::Value, name: &str, kind: &str) -> bool {
    field_of(json, name, "not_proved")
        .as_array()
        .unwrap()
        .iter()
        .any(|x| x["kind"] == kind)
}

#[test]
fn runtime_dependencies_name_each_operation_its_reach_and_what_it_is_trusted_for() {
    let source = "enum FileSize { Regular(bytes: i64), Other, Unknown }
runtime fn file_size(path: Text) -> FileSize / { files_read }
runtime fn write_stdout(text: Text) -> Bool / { stdout }
fn known(path: Text) -> Bool / { files_read }
    ensures result or not result
{
    match file_size(path: path) {
        | Regular(bytes) => bytes >= 0
        | Other => false
        | Unknown => false
    }
}
fn told(path: Text) -> Bool / { files_read, stdout }
    ensures result or not result
{
    if known(path: path) { write_stdout(text: \"yes\") } else { false }
}
fn pure(n: i64) -> i64 ensures result == n { n }
";
    let solvers = Solvers::from_env().expect("solvers");
    let report = verify(source, &solvers).expect("checked");
    let json: serde_json::Value =
        serde_json::from_str(&receipt::json(&report, "trust.accord")).expect("JSON");
    let trusted = serde_json::json!(["returns", "respects_effects", "valid_values"]);
    let file_size = |reach: &str| {
        serde_json::json!({
            "name": "file_size",
            "reach": reach,
            "result_type": {"kind": "enum", "name": "FileSize"},
            "effects": ["files_read"],
            "assumptions": trusted,
        })
    };
    assert_eq!(
        field_of(&json, "known", "runtime_dependencies"),
        serde_json::json!([file_size("direct")])
    );
    assert_eq!(
        field_of(&json, "told", "runtime_dependencies"),
        serde_json::json!([
            {
                "name": "write_stdout",
                "reach": "direct",
                "result_type": {"kind": "bool"},
                "effects": ["stdout"],
                "assumptions": trusted,
            },
            file_size("transitive"),
        ])
    );
    assert_eq!(
        field_of(&json, "pure", "runtime_dependencies"),
        serde_json::json!([])
    );
    assert!(limited(&json, "told", "runtime_trusted"));
    assert!(!limited(&json, "pure", "runtime_trusted"));
    let text = receipt::text(&report);
    for line in [
        "trusted      runtime fn file_size -> FileSize / { files_read }, direct: returns, respects_effects, valid_values",
        "trusted      runtime fn write_stdout -> Bool / { stdout }, direct: returns, respects_effects, valid_values",
        "trusted      runtime fn file_size -> FileSize / { files_read }, transitive: returns, respects_effects, valid_values",
    ] {
        assert!(text.contains(line), "missing {line}: {text}");
    }
}

#[test]
fn an_ord_bound_lists_the_built_in_order_laws_one_solver_alone_proves() {
    let source = "fn least<T: Ord>(a: T, b: T) -> T
    ensures result <= a and result <= b
{ if a < b { a } else { b } }
fn same<T: Eq>(a: T, b: T) -> Bool ensures result == (a == b) { a == b }
fn small(a: i64, b: i64) -> i64 ensures result <= a { if a < b { a } else { b } }
";
    let solvers = Solvers::from_env().expect("solvers");
    let report = verify(source, &solvers).expect("checked");
    let json: serde_json::Value =
        serde_json::from_str(&receipt::json(&report, "order.accord")).expect("JSON");
    let law = |law: &str, statement: &str| {
        serde_json::json!({
            "kind": "order_law",
            "parameter": "T",
            "law": law,
            "statement": statement,
            "type": {"kind": "text"},
            "assurance": "z3_only",
        })
    };
    assert_eq!(
        field_of(&json, "least", "trusted_axioms"),
        serde_json::json!([
            law("transitive", "(x < y and y < z) implies x < z"),
            law("total", "x < y or x == y or y < x"),
        ])
    );
    assert!(limited(&json, "least", "order_axioms"));
    let text = receipt::text(&report);
    for line in [
        "trusted      order law of T, transitive on Text: (x < y and y < z) implies x < z, z3_only",
        "trusted      order law of T, total on Text: x < y or x == y or y < x, z3_only",
    ] {
        assert!(text.contains(line), "missing {line}: {text}");
    }
    for name in ["same", "small"] {
        assert_eq!(
            field_of(&json, name, "trusted_axioms"),
            serde_json::json!([])
        );
        assert!(!limited(&json, name, "order_axioms"));
    }
}

/// Every input of every counterexample in `report`, as the receipt gives it.
fn counterexample_inputs(report: &accord::Report) -> Vec<serde_json::Value> {
    let j: serde_json::Value = serde_json::from_str(&receipt::json(report, "rule")).unwrap();
    j["definitions"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|d| d["obligations"].as_array().unwrap())
        .filter_map(|o| o["counterexample"].as_array())
        .flatten()
        .cloned()
        .collect()
}

#[test]
fn a_runtime_calls_value_is_typed_in_a_counterexample() {
    let solvers = Solvers::from_env().unwrap();
    let source = "enum Reading { Low, High(level: u8) }
runtime fn read() -> Reading / { stdin }
fn low(name: Text) -> Bool / { stdin }
    ensures result
{ read() == Low }";
    let inputs = counterexample_inputs(&verify(source, &solvers).unwrap());
    let [name, read] = &inputs[..] else {
        panic!("the parameter, then the call's value: {inputs:?}");
    };
    assert_eq!(name["name"], "name");
    assert_eq!(name["valid"], true, "{name}");
    assert_eq!(read["name"], "read() #1");
    assert_eq!(read["valid"], true, "{read}");
    assert_eq!(
        read["type"],
        serde_json::json!({"kind": "enum", "name": "Reading"})
    );
    assert_eq!(read["value"]["variant"], "High", "{read}");
}

/// Cases whose counterexample names a runtime call, a `fold` or its item.
#[test]
fn every_value_a_runtime_counterexample_names_is_typed() {
    let solvers = Solvers::from_env().unwrap();
    for (case, source) in [
        (
            "runtime-fresh-fault",
            include_str!("../../../conformance/cases/runtime-fresh-fault.accord"),
        ),
        (
            "fold-fault",
            include_str!("../../../conformance/cases/fold-fault.accord"),
        ),
        (
            "fold-step-taken-fault",
            include_str!("../../../conformance/cases/fold-step-taken-fault.accord"),
        ),
        (
            "fold-until-fault",
            include_str!("../../../conformance/cases/fold-until-fault.accord"),
        ),
    ] {
        let inputs = counterexample_inputs(&verify(source, &solvers).unwrap());
        assert!(!inputs.is_empty(), "{case} has a counterexample");
        for input in inputs {
            assert_eq!(input["valid"], true, "{case}: {input}");
            assert!(!input["type"].is_null(), "{case}: {input}");
        }
    }
}

#[test]
fn a_folds_result_is_decoded_as_a_parameter() {
    let solvers = Solvers::from_env().unwrap();
    let source = "machine Tally {
    state {
        n: i64,
    }

    init start() {
        next { n: 0 }
    }
}

fn report(fed: Fed<Tally>) -> i64
    ensures result == 0
{
    match fed {
        | Ended(t)                          => t.n
        | Interrupted(state: t, message: _) => t.n
    }
}";
    let inputs = counterexample_inputs(&verify(source, &solvers).unwrap());
    let [fed] = &inputs[..] else {
        panic!("one parameter: {inputs:?}");
    };
    assert_eq!(fed["valid"], true, "{fed}");
    assert_eq!(fed["type"]["name"], "Fed<Tally>");
    assert!(fed["value"]["fields"]["state"]["n"].is_string(), "{fed}");
}

#[test]
fn an_imported_type_is_decoded() {
    let solvers = Solvers::from_env().unwrap();
    let package = |name: &str, dependencies: &[&str], source: &str| accord::Package {
        name: name.to_string(),
        dependencies: dependencies.iter().map(|d| (*d).to_string()).collect(),
        files: vec![(format!("{name}.accord"), source.to_string())],
    };
    let sources = accord::Sources {
        packages: vec![
            package(
                "app",
                &["geo"],
                "import geo

fn wrong(p: geo.Point, s: geo.Side) -> Bool
    ensures not result
{ p.x > 0 }",
            ),
            package(
                "geo",
                &[],
                "pub record Point { x: i64, }

pub enum Side { Left, Right(at: Point) }",
            ),
        ],
    };
    let report = accord::verify_program(&sources, None, &solvers).unwrap();
    let inputs = counterexample_inputs(&report);
    assert_eq!(inputs.len(), 2, "{inputs:?}");
    for (input, name) in inputs.iter().zip(["geo.Point", "geo.Side"]) {
        assert_eq!(input["valid"], true, "{input}");
        assert_eq!(input["type"]["name"], name);
    }
}
