use super::{Code, Function, Op, Program, Solvers, Verdict, check};
use crate::native::{
    counts,
    flow::{Instruction, Terminator},
    lower,
};
use crate::syntax::Arith;

fn fixture(source: &str) -> (Program, Function<Op>) {
    let sources = crate::Sources::files(vec![("main.accord".into(), source.into())]);
    let p = crate::package::program_of(&sources).unwrap().0;
    let f = counts::insert(lower::function(&p, Code::Function(0)).unwrap());
    (p, f)
}

#[test]
fn files_read_owns_handles_even_when_the_body_is_scalar() {
    let (p, f) = fixture(
        "fn size(x: i64) -> i64 / { files_read } { x }
        fn main(args: List<Text>) -> i32 / { files_read } { if size(1) == 1 { 0 } else { 1 } }",
    );
    let solvers = Solvers::from_env().unwrap();
    assert_eq!(
        check(&p, Code::Function(0), &f, &solvers),
        Verdict::Unsupported
    );
    super::gate(&p, Code::Function(0), &f, &solvers).unwrap();
}

#[test]
fn byte_counting_events_with_work_before_count_never_reject() {
    let solvers = Solvers::from_env().unwrap();
    let cases = [
        ("not on", Verdict::Validated),
        ("length(chunk) > 0", Verdict::Validated),
        ("if on { false } else { true }", Verdict::Unsupported),
    ];
    for (on_expr, expected) in cases {
        let source = format!(
            "runtime type Chunks
            runtime fn stdin_chunks() -> Chunks / {{ stdin }}
            machine Counter {{
                state {{ on: Bool, lines: i64, bytes: i64 }}
                init start() {{ next {{ on: true, lines: 0, bytes: 0 }} }}
                event feed(chunk: Bytes)
                    requires bytes + length(chunk) <= 9223372036854775807
                {{
                    next {{
                        on: {on_expr},
                        lines: lines + (count k in indices(chunk): chunk[k] == 10),
                        bytes: bytes + length(chunk)
                    }}
                }}
            }}
            fn lines() -> i64 / {{ stdin }} {{
                let fed = fold chunk in stdin_chunks() from Counter.start(): feed(chunk: chunk)
                match fed {{
                    | Ended(c) => c.lines
                    | Interrupted(state: c, message: _) => c.lines
                }}
            }}"
        );
        let sources = crate::Sources::files(vec![("main.accord".into(), source)]);
        let p = crate::package::program_of(&sources).unwrap().0;
        let code = Code::Member {
            machine: 0,
            member: 1,
        };
        let f = counts::insert(lower::function(&p, code).unwrap());
        assert_eq!(check(&p, code, &f, &solvers), expected, "{on_expr}");
        super::gate(&p, code, &f, &solvers).unwrap();
    }
}

#[test]
fn width_tree_fits_the_default_budgets() {
    let (p, f) = fixture(include_str!(
        "../../../../../conformance/packages/wc-data/widths/widths.accord"
    ));
    assert_eq!(f.name, "display_width");
    assert_eq!(
        check(&p, Code::Function(0), &f, &Solvers::from_env().unwrap()),
        Verdict::Validated
    );
}

#[test]
fn merged_return_keeps_the_branch_direction() {
    let (p, mut f) =
        fixture("fn classify(x:i64)->i64 { if x < 0 { 1 } else if x == 0 { 2 } else { 3 } }");
    let solvers = Solvers::from_env().unwrap();
    assert_eq!(
        check(&p, Code::Function(0), &f, &solvers),
        Verdict::Validated
    );
    let Terminator::Branch {
        then, otherwise, ..
    } = &mut f.blocks[0].end
    else {
        panic!()
    };
    std::mem::swap(then, otherwise);
    assert_eq!(
        check(&p, Code::Function(0), &f, &solvers),
        Verdict::Rejected
    );
}

#[test]
fn semantic_faults() {
    let solvers = Solvers::from_env().unwrap();
    let (p, f) = fixture("fn diff(x:i64,y:i64)->i64 { if x < y { x + y } else { x - y } }");
    let verdict = |f| check(&p, Code::Function(0), f, &solvers);
    assert_eq!(verdict(&f), Verdict::Validated);
    let mut bad = f.clone();
    let Terminator::Branch {
        then, otherwise, ..
    } = &mut bad.blocks[0].end
    else {
        panic!()
    };
    std::mem::swap(then, otherwise);
    assert_eq!(verdict(&bad), Verdict::Rejected);
    let mut bad = f.clone();
    let Instruction::Define {
        op: Op::Checked { arith, .. },
        ..
    } = &mut bad.blocks[1].instructions[0]
    else {
        panic!()
    };
    *arith = Arith::Sub;
    assert_eq!(verdict(&bad), Verdict::Rejected);
    let mut bad = f.clone();
    let Instruction::Define {
        op: Op::Checked { message, .. },
        ..
    } = &mut bad.blocks[1].instructions[0]
    else {
        panic!()
    };
    *message = "wrong stop".into();
    assert_eq!(verdict(&bad), Verdict::Rejected);
    // Even a dead sum can stop the program.
    let (p, mut f) = fixture("fn keep(x:i32,y:i32)->i32 { let z = x + y x }");
    assert_eq!(
        check(&p, Code::Function(0), &f, &solvers),
        Verdict::Validated
    );
    f.blocks[0].instructions.clear();
    assert_eq!(
        check(&p, Code::Function(0), &f, &solvers),
        Verdict::Rejected
    );
    let (p, mut f) = fixture(
        "fn both(x:i64)->Bool / { stdout } { first(x) and second(x) }
        fn first(x:i64)->Bool / { stdout } { x == 0 }
        fn second(x:i64)->Bool / { stdout } { x == 1 }",
    );
    assert_eq!(
        check(&p, Code::Function(0), &f, &solvers),
        Verdict::Validated
    );
    f.blocks[0].instructions.swap(0, 1);
    assert_eq!(
        check(&p, Code::Function(0), &f, &solvers),
        Verdict::Rejected
    );
}

#[test]
fn calls_match_arguments_even_when_the_result_is_dead() {
    let solvers = Solvers::from_env().unwrap();
    let (p, mut f) = fixture(
        "fn use_first(x:i64,y:i64)->i64 / { stdout } { let a = log(x) y }
        fn log(n:i64)->Bool / { stdout } { n == 0 }",
    );
    assert_eq!(
        check(&p, Code::Function(0), &f, &solvers),
        Verdict::Validated
    );
    let y = f.blocks[0].params[1];
    let Instruction::Define { operands, .. } = &mut f.blocks[0].instructions[0] else {
        panic!()
    };
    operands[0] = y;
    assert_eq!(
        check(&p, Code::Function(0), &f, &solvers),
        Verdict::Rejected
    );
}

#[test]
#[should_panic(expected = "compiler fault: sum: lowered flow fails translation validation")]
fn confirmed_mismatch_is_a_compiler_fault() {
    let (p, mut f) = fixture("fn sum(x:i64,y:i64)->i64 { x + y }");
    let Instruction::Define {
        op: Op::Checked { arith, .. },
        ..
    } = &mut f.blocks[0].instructions[0]
    else {
        panic!()
    };
    *arith = Arith::Sub;
    let _ = super::gate(&p, Code::Function(0), &f, &Solvers::from_env().unwrap());
}

#[test]
#[should_panic(expected = "compiler fault: sum: lowered flow fails translation validation")]
fn malformed_flow_is_a_compiler_fault() {
    let (p, mut f) = fixture("fn sum(x:i64,y:i64)->i64 { x + y }");
    f.blocks.clear();
    let _ = super::gate(&p, Code::Function(0), &f, &Solvers::from_env().unwrap());
}

#[test]
fn undecided_translation_is_not_an_unsupported_feature() {
    let (p, _) = fixture("fn sum(x:i64,y:i64)->i64 { x + y }");
    let exhausted = Solvers::from_env().unwrap().with_resource_limits(1, 1);
    let error = crate::native::written(&p, &[], 0, Some(&exhausted)).unwrap_err();
    assert_eq!(error.code, crate::DiagnosticCode::ObligationUndecided);
    assert!(
        error.message.contains("sum")
            && error.message.contains("Z3")
            && error.message.contains("cvc5")
    );
    assert!(!error.message.contains("typescript"));
}

#[test]
fn equivalent_rewrite_and_exhausted_budget() {
    let solvers = Solvers::from_env().unwrap();
    let (p, mut f) = fixture("fn sum(x:i64,y:i64)->i64 { x + y }");
    let Instruction::Define { operands, .. } = &mut f.blocks[0].instructions[0] else {
        panic!()
    };
    operands.swap(0, 1);
    assert_eq!(
        check(&p, Code::Function(0), &f, &solvers),
        Verdict::Validated
    );
    let exhausted = solvers.with_resource_limits(1, 1);
    assert!(matches!(
        check(&p, Code::Function(0), &f, &exhausted),
        Verdict::Undecided(_)
    ));
}

#[test]
fn tail_and_unsupported() {
    let solvers = Solvers::from_env().unwrap();
    let (p, mut f) = fixture(
        "fn tally(n:i64,sum:i64)->i64 decreases n { if n <= 0 { sum } else { tally(n:n - 1,sum:sum + n) } }",
    );
    assert_eq!(
        check(&p, Code::Function(0), &f, &solvers),
        Verdict::Validated
    );
    let Terminator::Jump { args, .. } = &mut f.blocks[2].end else {
        panic!()
    };
    args.swap(0, 1);
    assert_eq!(
        check(&p, Code::Function(0), &f, &solvers),
        Verdict::Rejected
    );
    let (p, f) = fixture("fn size(t:Text)->i64 { length(t) }");
    assert_eq!(
        check(&p, Code::Function(0), &f, &solvers),
        Verdict::Unsupported
    );
}

#[test]
fn selected_definitions() {
    let solvers = Solvers::from_env().unwrap();
    let mut hits = 0;
    let mut total = 0;
    for (case, names) in [
        (
            "wc",
            &[
                "ascii_space",
                "two_byte_space",
                "three_byte_space",
                "widened",
                "point",
                "plus",
            ][..],
        ),
        ("safety-net", &["bit", "low_bits"][..]),
    ] {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../conformance/programs")
            .join(case);
        let p = crate::package::program_of(&crate::package::load(&root).unwrap())
            .unwrap()
            .0;
        let mut codes: Vec<_> = names
            .iter()
            .map(|name| {
                Code::Function(
                    p.functions
                        .iter()
                        .position(|f| f.name == *name)
                        .unwrap_or_else(|| panic!("{name}")),
                )
            })
            .collect();
        if case == "wc" {
            let machine = p.machines.iter().position(|m| m.name == "Tally").unwrap();
            codes.extend((0..2).map(|member| Code::Member { machine, member }));
        }
        for code in codes {
            let f = counts::insert(lower::function(&p, code).unwrap());
            let result = check(&p, code, &f, &solvers);
            println!("{case} {} {result:?}", f.name);
            if matches!(code, Code::Member { member: 1, .. }) {
                assert_eq!(result, Verdict::Validated);
                let mut bad = f.clone();
                let instruction = bad
                    .blocks
                    .iter_mut()
                    .flat_map(|b| &mut b.instructions)
                    .find(|ins| matches!(ins,Instruction::Define{op:Op::Constant(n),..} if n=="10"))
                    .unwrap();
                let Instruction::Define { op, .. } = instruction else {
                    panic!()
                };
                *op = Op::Constant("13".into());
                assert_eq!(check(&p, code, &bad, &solvers), Verdict::Rejected);
            }
            hits += usize::from(result == Verdict::Validated);
            total += 1;
        }
    }
    assert_eq!(total, 10);
    println!("validated {hits}/{total}");
    assert!(hits * 5 >= total * 4, "{hits}/{total}");
}
