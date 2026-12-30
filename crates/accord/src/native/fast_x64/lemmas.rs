//! Offline bit-vector checks. Decode the emitter's actual instruction
//! bytes independently of Decoder. Decoder checks operands, stop payloads,
//! displacements and boundaries. Here the oracle is the Flow operation.
//! Instruction semantics: Intel SDM vol. 2, ADD/SUB/IMUL, CMP, TEST,
//! MOVSXD, SETcc and Jcc. The CPU and this model remain trusted.
use super::{Arith, Flow, Image, Instruction, Op, Width, compile, fixture, validate};
use crate::Solvers;

fn template(source: &str) -> (Vec<Flow>, Image) {
    let (_, fs) = fixture(source);
    let image = compile(&fs).unwrap();
    validate(&fs, &image).unwrap();
    (fs, image)
}

// The first definition loads RAX and RCX from RBP-relative homes, then
// writes RAX back. Its computation is between those memory operations.
fn binary(image: &Image) -> &[u8] {
    &image.bytes[image.ends[0] + 14..image.ends[1] - 7]
}

fn arithmetic(bytes: &[u8], expected: Arith, width: Width) -> String {
    let (op, flags, rest) = match bytes {
        [0x48, 0x01, 0xc8, rest @ ..] => ("bvadd", "(and (= sx sy) (distinct sx sr))", rest),
        [0x48, 0x29, 0xc8, rest @ ..] => ("bvsub", "(and (distinct sx sy) (distinct sx sr))", rest),
        [0x48, 0x0f, 0xaf, 0xc1, rest @ ..] => {
            ("bvmul", "(distinct full ((_ sign_extend 64) r))", rest)
        }
        _ => panic!("unexpected arithmetic"),
    };
    let [0x71, 24, rest @ ..] = rest else {
        panic!("missing JNO")
    };
    let narrow = match &rest[24..] {
        [] => "true",
        [0x48, 0x63, 0xd0, 0x48, 0x39, 0xd0, 0x74, 24, stop @ ..] if stop.len() == 24 => {
            "(= r ((_ sign_extend 32) ((_ extract 31 0) r)))"
        }
        [0x48, 0x3d, 255, 0, 0, 0, 0x76, 24, stop @ ..] if stop.len() == 24 => {
            "(bvule r (_ bv255 64))"
        }
        _ => panic!("unexpected range check"),
    };
    let spec = match expected {
        Arith::Add => "bvadd",
        Arith::Sub => "bvsub",
        Arith::Mul => "bvmul",
        Arith::Div => panic!(),
    };
    let (bits, ext) = match width {
        Width::U8 => (8, "zero_extend"),
        Width::I32 => (32, "sign_extend"),
        Width::I64 => (64, "sign_extend"),
    };
    let high = bits - 1;
    let pad = 64 - bits;
    let wide = 128 - bits;
    // The signed 128-bit operation is exact for any two machine inputs.
    // Flow succeeds iff truncation followed by extension recovers it.
    format!(
        "(set-logic QF_BV)
(declare-const a (_ BitVec {bits}))
(declare-const b (_ BitVec {bits}))
(define-fun x () (_ BitVec 64) ((_ {ext} {pad}) a))
(define-fun y () (_ BitVec 64) ((_ {ext} {pad}) b))
(define-fun full () (_ BitVec 128) ({op} ((_ sign_extend 64) x) ((_ sign_extend 64) y)))
(define-fun r () (_ BitVec 64) ((_ extract 63 0) full))
(define-fun sx () (_ BitVec 1) ((_ extract 63 63) x))
(define-fun sy () (_ BitVec 1) ((_ extract 63 63) y))
(define-fun sr () (_ BitVec 1) ((_ extract 63 63) r))
(define-fun ok () Bool (and (not {flags}) {narrow}))
(define-fun exact () (_ BitVec 128) ({spec} ((_ {ext} {wide}) a) ((_ {ext} {wide}) b)))
(define-fun fits () Bool (= exact ((_ {ext} {wide}) ((_ extract {high} 0) exact))))
(assert (or (distinct ok fits) (and ok (distinct ((_ sign_extend 64) r) exact))))
(check-sat)\n"
    )
}

#[test]
fn checked_templates() {
    let solvers = Solvers::from_env().unwrap();
    for ty in ["u8", "i32", "i64"] {
        for operator in ["+", "-", "*"] {
            let (fs, mut image) = template(&format!(
                "fn calc(a:{ty},b:{ty})->{ty} {{ a {operator} b }}"
            ));
            let Instruction::Define {
                op: Op::Checked { arith, width, .. },
                ..
            } = fs[0].blocks[0].instructions[0]
            else {
                panic!()
            };
            let script = arithmetic(binary(&image), arith, width);
            assert!(
                solvers.validates_translation(&script).unwrap(),
                "{ty} {operator}: {script}"
            );
            if operator == "+" && ty == "i64" {
                image.bytes[image.ends[0] + 15] = 0x29; // SUB in place of ADD
                assert!(validate(&fs, &image).is_err());
                assert_eq!(
                    solvers.validates_translation(&arithmetic(binary(&image), arith, width)),
                    Ok(false)
                );
            }
        }
    }
}

fn comparison(bytes: &[u8], predicate: &str) -> String {
    let [0x48, 0x39, 0xc8, 0x0f, cc, 0xc0, 0x0f, 0xb6, 0xc0] = bytes else {
        panic!("CMP, SETcc, MOVZX")
    };
    let test = match cc {
        0x94 => "zf",
        0x95 => "(not zf)",
        0x92 => "cf",
        0x93 => "(not cf)",
        0x96 => "(or cf zf)",
        0x97 => "(not (or cf zf))",
        0x9c => "lt",
        0x9d => "(not lt)",
        0x9e => "(or lt zf)",
        0x9f => "(not (or lt zf))",
        _ => panic!("condition code"),
    };
    let relation = match predicate {
        "eq" => "=".into(),
        "ne" => "distinct".into(),
        p => format!("bv{p}"),
    };
    format!("(set-logic QF_BV)
(declare-const a (_ BitVec 64))
(declare-const b (_ BitVec 64))
(define-fun d () (_ BitVec 64) (bvsub a b))
(define-fun zf () Bool (= d (_ bv0 64)))
(define-fun cf () Bool (= ((_ extract 64 64) (bvsub ((_ zero_extend 1) a) ((_ zero_extend 1) b))) #b1))
(define-fun sf () Bool (= ((_ extract 63 63) d) #b1))
(define-fun oflow () Bool (= ((_ extract 63 63) (bvand (bvxor a b) (bvxor a d))) #b1))
(define-fun lt () Bool (xor sf oflow))
(assert (distinct {test} ({relation} a b)))
(check-sat)\n")
}

#[test]
fn comparison_and_branch_templates() {
    let solvers = Solvers::from_env().unwrap();
    for ty in ["i64", "u8"] {
        for op in ["==", "!=", "<", "<=", ">", ">="] {
            let (fs, image) = template(&format!("fn cmp(a:{ty},b:{ty})->Bool {{ a {op} b }}"));
            let Instruction::Define {
                op: Op::Compare(pred),
                ..
            } = fs[0].blocks[0].instructions[0]
            else {
                panic!()
            };
            let script = comparison(binary(&image), pred);
            assert!(solvers.validates_translation(&script).unwrap(), "{script}");
        }
    }
    let (_, image) = template("fn choose(b:Bool)->i64 { if b { 42 } else { 7 } }");
    let branch = &image.bytes[image.ends[0] + 7..image.ends[1]];
    let [0x48, 0x85, 0xc0, 0x0f, cc, _, _, _, _, 0xe9, _, _, _, _] = branch else {
        panic!("TEST, Jcc, JMP")
    };
    let taken = match cc {
        0x85 => "(not zf)",
        0x84 => "zf",
        _ => panic!(),
    };
    assert!(
        solvers
            .validates_translation(&format!(
                "(set-logic QF_BV)
(declare-const b (_ BitVec 1))
(define-fun r () (_ BitVec 64) ((_ zero_extend 63) b))
(define-fun zf () Bool (= (bvand r r) (_ bv0 64)))
(assert (distinct {taken} (= b #b1)))
(check-sat)\n"
            ))
            .unwrap()
    );
}
