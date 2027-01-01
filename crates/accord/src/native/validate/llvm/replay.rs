//! Replay the fixed witnesses against real code. This path doesn't call the
//! LLVM reader. Only the names of functions and message constants change so
//! clang can compile all the original and faulty bodies in one module.
use crate::interpret::{self, Value};
use crate::native::ir::{Code, Helper, Module, lower};
use crate::native::{Clang, Scratch, compile, ir};
use crate::syntax::{Program, Type};
use std::process::Command;

#[derive(Default)]
pub(super) struct Witnesses {
    functions: String,
    dispatch: String,
    cases: String,
    outcomes: Vec<(&'static str, bool)>,
    guard: Option<Guard>,
}

struct Guard {
    module: String,
    release: String,
    low_bits: String,
    verdicts: String,
}

impl Witnesses {
    pub(super) fn add(
        &mut self,
        program: &Program,
        index: usize,
        inputs: &[i128],
        module: &str,
        bodies: [&str; 2],
        fault: &'static str,
    ) {
        let f = &program.functions[index];
        let given = f
            .params
            .iter()
            .zip(inputs)
            .map(|((name, t), &n)| {
                let v = match t {
                    Type::Bool if matches!(n, 0 | 1) => Value::Bool(n == 1),
                    Type::Int(w) if (w.min()..=w.max()).contains(&n) => Value::Int(n),
                    _ => panic!("out-of-domain witness for {fault}"),
                };
                (name.clone(), v)
            })
            .collect::<Vec<_>>();
        let expected = match interpret::execute(f, &given, &program.functions, None) {
            Ok(Value::Int(v)) => Some(v),
            Err(message) if message.contains(" overflows ") => None,
            other => panic!("{fault}: unexpected interpreter result {other:?}"),
        };
        let ty = |t| lower(t, program).unwrap().llvm();
        let ret = ty(&f.ret);
        let args = f
            .params
            .iter()
            .zip(inputs)
            .map(|((_, t), n)| format!("{} {n}", ty(t)))
            .collect::<Vec<_>>()
            .join(", ");
        let symbol = Code::Function(index).symbol();
        let rename = |s: &str| s.replace("@accord.message.", &format!("@msg.{}.", &fault[1..]));
        for line in module.lines().filter(|l| l.starts_with("@accord.message.")) {
            self.functions.push_str(&format!("{}\n", rename(line)));
        }
        for (version, body) in bodies.into_iter().enumerate() {
            let k = self.outcomes.len() + 1;
            let name = format!("@probe.{k}");
            self.functions
                .push_str(&rename(&body.replacen(&symbol, &name, 1)));
            self.functions.push('\n');
            self.dispatch
                .push_str(&format!("i64 {k}, label %probe.{k}\n"));
            self.cases.push_str(&format!(
                "probe.{k}:\n  %v.{k} = call {ret} {name}({args})\n"
            ));
            match expected {
                Some(n) => self.cases.push_str(&format!(
                    "  %diff.{k} = icmp ne {ret} %v.{k}, {n}\n  %exit.{k} = zext i1 %diff.{k} to i32\n  ret i32 %exit.{k}\n"
                )),
                None => self.cases.push_str("  ret i32 1\n"),
            }
            self.outcomes
                .push((fault, version == 0 && expected.is_none()));
        }
    }

    /// The symbolic comparison refuses calls and enum tags. Both remaining
    /// functions have small, finite domains we can execute exhaustively.
    pub(super) fn finite_cases(&mut self, program: &Program, index: usize) {
        let f = &program.functions[index];
        for n in 0..=255 {
            let given = [(f.params[0].0.clone(), Value::Int(n))];
            assert_eq!(
                interpret::execute(f, &given, &program.functions, None),
                Ok(Value::Int(n & 127)),
                "low_bits({n})"
            );
        }
        let mut module = Module::new(program);
        let low_bits = module.function(index).expect("the guard builds");
        let blocked = program
            .functions
            .iter()
            .position(|f| f.name == "verdict.is_blocked")
            .unwrap();
        let test = module.function(blocked).expect("the guard builds");
        let f = &program.functions[blocked];
        let [(arg, Type::Enum(owner))] = f.params.as_slice() else {
            panic!("expected one verdict");
        };
        let tags = &program
            .enums
            .iter()
            .find(|e| &e.name == owner)
            .unwrap()
            .variants;
        assert_eq!(tags.len(), 14);
        let mut verdicts = String::new();
        for (tag, variant) in tags.iter().enumerate() {
            let v = Value::Variant(owner.clone(), variant.clone(), vec![]);
            let want = variant != "Allow";
            assert_eq!(
                interpret::execute(f, &[(arg.clone(), v)], &program.functions, None),
                Ok(Value::Bool(want)),
                "{variant}"
            );
            verdicts.push_str(&format!(
                "  %blocked.{tag} = call i1 {test}(i32 {tag})\n  %right.{tag} = icmp eq i1 %blocked.{tag}, {want}\n  br i1 %right.{tag}, label %next.{tag}, label %bad\nnext.{tag}:\n"
            ));
        }
        let args = lower(&Type::List(Box::new(Type::Text)), program).unwrap();
        let release = module.helper(Helper::Release, &args);
        self.guard = Some(Guard {
            module: module.finish(),
            release,
            low_bits,
            verdicts,
        });
    }

    pub(super) fn run(self) {
        assert_eq!(self.outcomes.len(), 20);
        let clang = Clang::from_env().expect("native witness replay needs clang");
        let dir = Scratch::runtime(&std::env::temp_dir()).unwrap();
        let Guard {
            module,
            release,
            low_bits,
            verdicts,
        } = self.guard.expect("missing guard cases");
        let functions = format!(
            "{}\n{}\ndefine internal i32 @replay(ptr %args) {{
entry:
  %at = getelementptr {{ i64, i64 }}, ptr %args, i64 0, i32 1
  %count = load i64, ptr %at
  call void {release}(ptr %args)
  switch i64 %count, label %bad [ i64 0, label %sweep
{} ]
sweep:
  %n = phi i8 [ 0, %entry ], [ %next, %advance ]
  %got = call i64 {low_bits}(i8 %n)
  %masked = and i8 %n, 127
  %expected = zext i8 %masked to i64
  %ok = icmp eq i64 %got, %expected
  br i1 %ok, label %advance, label %bad
advance:
  %next = add i8 %n, 1
  %done = icmp eq i8 %next, 0
  br i1 %done, label %passed, label %sweep
passed:
{verdicts}  ret i32 0
bad:
  ret i32 99
{}}}\n",
            module, self.functions, self.dispatch, self.cases,
        );
        let source = dir.0.join("challenge.ll");
        std::fs::write(&source, ir("challenge", &functions, "@replay")).unwrap();
        let exe = dir
            .0
            .join(format!("replay{}", std::env::consts::EXE_SUFFIX));
        compile(&clang, &source, &exe, &["-O0"]).unwrap();
        let sweep = Command::new(&exe).output().unwrap();
        assert!(
            sweep.status.success() && sweep.stderr.is_empty() && sweep.stdout.is_empty(),
            "command guard sweep: {sweep:?}"
        );
        for (i, (fault, stops)) in self.outcomes.into_iter().enumerate() {
            let run = Command::new(&exe)
                .args(std::iter::repeat_n("x", i + 1))
                .output()
                .unwrap();
            let status = if stops { 4 } else { (i % 2) as i32 };
            assert_eq!(run.status.code(), Some(status), "{fault} case {i}: {run:?}");
            assert!(run.stdout.is_empty(), "{fault}: {run:?}");
            let error = String::from_utf8(run.stderr).unwrap();
            if stops {
                assert!(error.contains(" overflows "), "{fault}: {error}");
            } else {
                assert!(error.is_empty(), "{fault}: {error}");
            }
        }
    }
}
