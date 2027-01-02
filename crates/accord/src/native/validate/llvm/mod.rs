//! Compare the checked AST with the actual LLVM text before optimization.
//! No IR produced by the reader is used to compile programs.
mod reader;
mod replay;

use super::{Code, Kind, Program, Query, Solvers, Source, Trace, number, source};
use crate::{native, syntax::ClauseKind};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, path::Path};

const CASES: &str = include_str!("cases.txt");

fn corpus() -> &'static Path {
    let root = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../conformance"));
    let mut files = include_str!("corpus.txt").lines();
    let expected = files.next().unwrap();
    let mut h = Sha256::new();
    h.update(CASES.replace("\r\n", "\n"));
    for file in files {
        h.update(file);
        h.update([0]);
        h.update(
            std::fs::read_to_string(root.join(file))
                .unwrap()
                .replace("\r\n", "\n"),
        );
        h.update([0]);
    }
    assert_eq!(
        format!("{:x}", h.finalize()),
        expected,
        "review the cases and inputs before updating the pinned digest"
    );
    root
}

// Account for scalar code that calls another function or takes a tag, too.
// A new eligible signature should force a coverage decision.
fn guard_inventory(p: &Program) {
    let scalar = |ty: &crate::syntax::Type| {
        super::scalar(ty).is_some()
            || matches!(ty, crate::syntax::Type::Enum(name)
            if p.enums.iter().any(|e| &e.name == name && e.fields.iter().all(Vec::is_empty)))
    };
    let actual: BTreeSet<_> = p
        .functions
        .iter()
        .filter(|f| !f.spec && scalar(&f.ret) && f.params.iter().all(|(_, ty)| scalar(ty)))
        .map(|f| f.name.as_str())
        .collect();
    assert_eq!(
        actual,
        BTreeSet::from(["bit", "hook.exit_code", "low_bits", "verdict.is_blocked"])
    );
}

#[test]
fn the_review_fixture_keeps_the_boundary_at_ten() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/design/measurements/2027-01-01-executable-review");
    let files = crate::load(&path).unwrap();
    let native = native::program(&files).unwrap();
    let p = &native.program;
    let index = p
        .functions
        .iter()
        .position(|f| f.name == "threshold")
        .unwrap();
    let solvers = Solvers::from_env().unwrap();
    // Match the program name embedded by the measurement build, including its extension.
    let module = native::build(&native, &solvers, "main.accord")
        .unwrap()
        .ir
        .unwrap();
    let (_, symbol) = native::written(p, &native.names, index, None, None).unwrap();
    let body = reader::function(&module, &symbol).unwrap();
    let check = |text: &str, inputs: &[i128]| {
        validate(
            p,
            index,
            &module,
            text,
            "(and (<= 0 p0) (<= p0 255))",
            inputs,
            &solvers,
        )
    };
    assert_eq!(check(body, &[]), Ok(true), "{body}");
    let altered = body.replacen("icmp sge", "icmp sgt", 1);
    assert_ne!(body, altered, "{body}");
    assert_eq!(check(&altered, &[]), Ok(false));
    assert_eq!(check(&altered, &[10]), Ok(false));
    assert_eq!(check(&altered, &[11]), Ok(true));
    println!("threshold module sha256 {:x}", Sha256::digest(&module));
}

#[test]
fn emitted_integers_preserve_returns_and_stops() {
    let root = corpus();
    let solvers = Solvers::from_env().unwrap();
    let mut seen = BTreeSet::new();
    let mut faults = BTreeSet::new();
    let mut witnesses = replay::Witnesses::default();
    for line in CASES
        .lines()
        .filter(|s| s.starts_with("native/") || s.starts_with("programs/"))
    {
        let mut columns = line.split_whitespace();
        let dir = columns.next().unwrap();
        let files = crate::load(&root.join(dir)).unwrap();
        let (p, names) = crate::package::program_of(&files).unwrap();
        let guard = dir == "programs/safety-net";
        if guard {
            guard_inventory(&p);
        }
        for name in columns.chain(guard.then_some("low_bits")) {
            assert!(seen.insert(name));
            let index = p
                .functions
                .iter()
                .position(|f| f.name == name)
                .unwrap_or_else(|| panic!("missing {name} in {dir}"));
            // Include negative fixtures whose unchecked overflow the compiler
            // must preserve as a stop. No build is authorized by this test.
            let (module, symbol) = native::written(&p, &names, index, None, None).unwrap();
            let body = reader::function(&module, &symbol).unwrap();
            let check = |text: &str, domain: &str, inputs: &[i128]| {
                validate(&p, index, &module, text, domain, inputs, &solvers)
            };
            if name != "low_bits" {
                assert_eq!(check(body, domain(name), &[]), Ok(true), "{name}\n{body}");
            } else {
                witnesses.finite_cases(&p, index);
            }
            for fault in CASES.lines().filter(|s| s.starts_with(['!', '?'])) {
                let mut parts = fault.split_whitespace();
                let id = parts.next().unwrap();
                if parts.next() != Some(name) {
                    continue;
                }
                assert!(faults.insert(id));
                let args: Vec<i128> = parts.map(|x| x.parse().unwrap()).collect();
                match id {
                    "?empty-domain" => {
                        assert_eq!(check(body, "false", &[]), Err("empty domain".into()))
                    }
                    "?narrow-domain" => assert_eq!(
                        check(body, "(< p0 2147483647)", &[]),
                        Err("different domain".into())
                    ),
                    "?unmodelled-call" => assert_eq!(
                        check(body, "true", &[]),
                        Err("unsupported source call".into())
                    ),
                    _ => {
                        let changed = plant(body, id);
                        assert_ne!(changed, body, "{id} no longer changes {name}\n{body}");
                        if id.starts_with('!') {
                            assert_eq!(
                                check(&changed, domain(name), &[]),
                                Ok(false),
                                "{id}\n{changed}"
                            );
                            assert_eq!(
                                check(&changed, domain(name), &args),
                                Ok(false),
                                "{id} witness {args:?}"
                            );
                            witnesses.add(&p, index, &args, &module, [body, &changed], id);
                        } else {
                            assert!(
                                matches!(check(&changed, domain(name), &[]), Err(ref why) if why.starts_with("LLVM:")),
                                "{id} escaped the reader"
                            );
                        }
                    }
                }
            }
        }
    }
    assert_eq!(seen.len(), 19);
    assert_eq!(faults.len(), 19);
    witnesses.run();
}

fn domain(name: &str) -> &'static str {
    match name {
        "top_u8" => "(< p0 255)",
        "bottom_i32" => "(> p0 (- 2147483648))",
        "top_i64" => "(< p0 9223372036854775807)",
        "least_i64" => "(> p0 (- 9223372036854775808))",
        "product" => "(and (= p0 3037000499) (= p1 3037000499))",
        "spread" => "(and (< (- 1000) p0 1000) (< (- 1000) p1 1000))",
        "plus" => "(and (<= 0 p0) (<= 0 p1))",
        _ => "true",
    }
}

fn plant(body: &str, id: &str) -> String {
    let (from, to) = match id {
        "!unsigned-add" => ("@llvm.sadd.", "@llvm.uadd."),
        "!wrong-operand" => (", i32 1)", ", i32 2)"),
        "!unsigned-sub" => ("@llvm.usub.", "@llvm.ssub."),
        "!wrong-sign" => ("icmp sge", "icmp uge"),
        "!negation" => ("(i64 0, i64 ", "(i64 1, i64 "),
        "!product" => (", i64 %v.1)", ", i64 0)"),
        "!deny-exit" => ("ret i32 2", "ret i32 0"),
        "!phi-order" => {
            return body
                .replacen("[ 1, %", "[ swap, %", 1)
                .replacen("[ 0, %", "[ 1, %", 1)
                .replacen("[ swap, %", "[ 0, %", 1);
        }
        "!reverse-branch" | "!drop-stop" => {
            let line = body.lines().find(|l| l.contains("br i1 ")).unwrap();
            let mut parts = line.split(", ");
            let (condition, yes, no) = (
                parts.next().unwrap(),
                parts.next().unwrap(),
                parts.next().unwrap(),
            );
            let new = if id == "!reverse-branch" {
                format!("{condition}, {no}, {yes}")
            } else {
                format!("  br i1 false, {yes}, {no}")
            };
            return body.replacen(line, &new, 1);
        }
        "?message-length" => {
            let line = body
                .lines()
                .find(|l| l.contains("call void @accord_stop("))
                .unwrap();
            let (prefix, _) = line.rsplit_once("i64 ").unwrap();
            return body.replacen(line, &format!("{prefix}i64 300)"), 1);
        }
        "?partial-store" => (
            "entry:\n",
            "entry:\n  %slot = alloca i32\n  store i8 1, ptr %slot\n",
        ),
        "?partial-load" => (
            "entry:\n",
            "entry:\n  %slot = alloca i32\n  store i32 1, ptr %slot\n  %part = load i8, ptr %slot\n",
        ),
        "?poison" => (", i32 1)", ", i32 poison)"),
        "?unknown-instruction" => ("entry:\n", "entry:\n  %new = freeze i32 %arg.0\n"),
        "?missing-incoming" => {
            let line = body
                .lines()
                .find(|l| l.contains(" = phi ") && l.contains("], ["))
                .unwrap();
            return body.replacen(line, line.split_once(", [").unwrap().0, 1);
        }
        _ => panic!("unknown fault: {id}"),
    };
    body.replacen(from, to, 1)
}

// Compare independently specified input bounds with the actual requires,
// then keep the latter. Neither the reader nor a replay may restrict them.
fn validate(
    p: &Program,
    index: usize,
    module: &str,
    body: &str,
    declared: &str,
    inputs: &[i128],
    solvers: &Solvers,
) -> Result<bool, String> {
    let code = Code::Function(index);
    let f = &p.functions[index];
    let mut q = Query {
        script: "(set-logic QF_NIA)\n".into(),
        ..Default::default()
    };
    let (mut expected, params, ret, _) = source(p, code, &mut q).ok_or("unsupported source")?;
    if !expected.calls.is_empty() {
        return Err("unsupported source call".into());
    }
    let mut src = Source {
        p,
        code,
        names: f
            .params
            .iter()
            .enumerate()
            .map(|(i, (n, _))| (n.clone(), format!("p{i}")))
            .collect(),
        trace: Trace {
            live: "true".into(),
            ..Default::default()
        },
        bytes: None,
        counted: false,
        branched: false,
        inline: None,
    };
    q.math = true;
    let mut requires = String::from("true");
    for clause in f.clauses.iter().filter(|c| c.kind == ClauseKind::Requires) {
        let term = src
            .value(&mut q, &clause.expr, false)
            .ok_or("unsupported requires")?;
        requires = q.guard(format!("(and {requires} (= {term} 1))"));
    }
    if !src.trace.calls.is_empty() || !src.trace.exits.is_empty() {
        return Err("unsupported requires".into());
    }
    let unsat = |condition: &str| {
        solvers.validates_translation(&format!("{}(assert {condition})\n(check-sat)\n", q.script))
    };
    if unsat(declared)? || unsat(&requires)? {
        return Err("empty domain".into());
    }
    if !unsat(&format!("(distinct {declared} {requires})"))? {
        return Err("different domain".into());
    }
    q.script += &format!("(assert {requires})\n");
    if !inputs.is_empty() {
        assert_eq!(inputs.len(), params.len());
        for (i, value) in inputs.iter().enumerate() {
            q.script += &format!("(assert (= p{i} {}))\n", number(*value));
        }
    }
    // The property concerns the stop itself, not the wording of its message.
    for event in &mut expected.exits {
        match event.kind {
            Kind::Return => (),
            Kind::Stop(..) => event.kind = Kind::Stop(String::new(), 0),
            _ => return Err("unsupported source exit".into()),
        }
    }
    let actual = reader::read(module, body, &code.symbol(), &params, &ret, &mut q)
        .map_err(|e| format!("LLVM: {e}"))?;
    q.compare(&expected, &actual).ok_or("incomparable traces")?;
    q.script += &format!("(assert (or {}))\n(check-sat)\n", q.differences.join(" "));
    solvers.validates_translation(&q.script)
}
