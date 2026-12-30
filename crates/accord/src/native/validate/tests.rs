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
    assert!(super::gate(&p, Code::Function(0), &f, &solvers).is_err());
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
    assert_eq!(
        check(&p, Code::Function(0), &f, &exhausted),
        Verdict::Rejected
    );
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
