//! LLVM IR written from a lowered function ([`super::lower`]) whose counts
//! the verifier has accepted: a translation that decides nothing about
//! memory. Each function gets its symbol and signature from [`super::ir`],
//! and its runtime calls, stop messages and counting of calls inside one
//! another from the IR. A `fold`'s traversal takes
//! the `fold` as written, and its length, after its own parameters, and
//! the runtime writes why a read or an open failed to a stack slot made on
//! entry.
//!
//! Each value is an SSA value, a constant written where it is used, and
//! each block a label whose parameters are phi nodes. The entry block's
//! parameters take the function's arguments from LLVM's own entry block,
//! which no jump can enter. Checked arithmetic, indexing, joins, slices and
//! calls write their own check, which stops the run through
//! `accord_stop`, in the middle of their block, and `in` writes its own
//! loop over the list. What an operation on a map or a set does is a
//! helper's ([`super::maps`]). A `Text` literal is a constant on the heap whose
//! count is 0, written where it is used; `retain` and `release` leave it
//! as it is. Values on the heap, and records and variants that hold them,
//! are laid out, allocated, counted and compared as [`super::ir`] describes,
//! through the same runtime functions and helpers.

mod ascii;

use super::flow::{Block, Instruction, Terminator, Value};
use super::ir::{Code, Helper, Lines, Module, Refusal, Ty};
use super::lower::{Answer, Op, Runtime};
use super::ownership::VerifiedFlow;
use crate::obligation::MAX_LENGTH;
use crate::syntax::{Arith, Body, MAX_DEPTH, Op as Operator, Width};

/// A normal external `compile_fail` example would fail on module privacy
/// even if `define` accepted raw IR. Type-check this call inside the crate
/// and require the type mismatch at the writer itself.
///
/// ```rust
/// let output = std::process::Command::new(env!("CARGO"))
///     .args(["rustc", "--locked", "--lib", "--profile", "check", "--", "--cfg", "doctest"])
///     .output().unwrap();
/// let errors = String::from_utf8_lossy(&output.stderr);
/// assert!(!output.status.success() && errors.contains("error[E0308]")
///     && errors.contains("define(module, code, raw, plan)")
///     && errors.contains("expected `&VerifiedFlow`"), "{errors}");
/// ```
#[cfg(doctest)]
fn unverified_flow_cannot_be_written(
    module: &mut Module,
    code: Code,
    raw: &super::flow::Function<Op>,
    plan: &super::validate::proofs::Plan,
) {
    let _ = define(module, code, raw, plan);
}

/// The LLVM definition of `function`, the lowered form of `code`.
pub(crate) fn define(
    module: &mut Module,
    code: Code,
    function: &VerifiedFlow,
    plan: &super::validate::proofs::Plan,
) -> Result<String, Refusal> {
    // Constants are written where they are used, which may come before
    // the block that defines them in the text.
    let mut constants = vec![None; function.values.len()];
    for block in &function.blocks {
        for instruction in &block.instructions {
            if let Instruction::Define { value, op, .. } = instruction {
                match op {
                    Op::Constant(constant) => constants[value.0] = Some(constant.clone()),
                    Op::Text(text) => constants[value.0] = Some(module.text(text)),
                    _ => {}
                }
            }
        }
    }
    let mut writer = Writer {
        plan,
        function,
        out: Lines::new(),
        constants,
        label: String::new(),
        allocas: Vec::new(),
    };
    // Each block's lines, and the label its terminator is in.
    let mut bodies = Vec::new();
    // Each block's incoming values: the label it is entered from and the
    // arguments its parameters take there.
    let mut incoming: Vec<Vec<(String, Vec<String>)>> = vec![Vec::new(); function.blocks.len()];
    let entry_args = (0..function.blocks[0].params.len())
        .map(|at| format!("%arg.{at}"))
        .collect();
    incoming[0].push(("entry".to_string(), entry_args));
    for (at, block) in function.blocks.iter().enumerate() {
        writer.label = label(Block(at));
        if at == 0 && plan.fold {
            incoming[0].push(writer.ascii());
        }
        for instruction in &block.instructions {
            writer.instruction(module, instruction)?;
        }
        if let Terminator::Jump { target, args } = &block.end {
            let args = args.iter().map(|a| writer.name(*a)).collect();
            incoming[target.0].push((writer.label.clone(), args));
        }
        writer.end(module, &block.end);
        bodies.push(std::mem::take(&mut writer.out.lines));
    }
    let mut params: Vec<String> = function.blocks[0]
        .params
        .iter()
        .enumerate()
        .map(|(at, p)| format!("{} %arg.{at}", function.values[p.0].ty.llvm()))
        .collect();
    let (declared, _) = code.of(module.program());
    if matches!(declared.body, Body::Fold(_)) {
        params.push(format!("ptr {FOLD}"));
        params.push(format!("i64 {FOLD_LENGTH}"));
    }
    let mut out = format!(
        "; {}\ndefine internal {} {}({}) {{\nentry:\n",
        function.name.replace('\n', " "),
        function.result.llvm(),
        code.symbol(),
        params.join(", "),
    );
    for line in &writer.allocas {
        out.push_str(&format!("  {line}\n"));
    }
    out.push_str(&format!("  br label %{}\n", label(Block(0))));
    for (at, (block, body)) in function.blocks.iter().zip(bodies).enumerate() {
        out.push_str(&format!("{}:\n", label(Block(at))));
        for (place, param) in block.params.iter().enumerate() {
            let sources: Vec<String> = incoming[at]
                .iter()
                .map(|(from, args)| format!("[ {}, %{from} ]", args[place]))
                .collect();
            out.push_str(&format!(
                "  {} = phi {} {}\n",
                writer.name(*param),
                function.values[param.0].ty.llvm(),
                sources.join(", ")
            ));
        }
        for line in body {
            out.push_str(&line);
            out.push('\n');
        }
    }
    out.push_str("}\n");
    Ok(out)
}

fn label(block: Block) -> String {
    format!("b{}", block.0)
}

struct Writer<'f> {
    plan: &'f super::validate::proofs::Plan,
    function: &'f VerifiedFlow,
    out: Lines,
    /// The constant each value defined by [`Op::Constant`] is.
    constants: Vec<Option<String>>,
    /// The label the next line lands in.
    label: String,
    /// Lines of LLVM's entry block, before any other: the stack slots the
    /// runtime writes to.
    allocas: Vec<String>,
}

/// The parameters a traversal takes after its own: the `fold` as written,
/// which a stop inside it names, and its length.
const FOLD: &str = "%arg.fold";
const FOLD_LENGTH: &str = "%arg.fold.length";

impl Writer<'_> {
    /// The value as an LLVM operand.
    fn name(&self, value: Value) -> String {
        match &self.constants[value.0] {
            Some(constant) => constant.clone(),
            None => format!("%v.{}", value.0),
        }
    }

    fn llvm(&self, value: Value) -> String {
        self.function.values[value.0].ty.llvm()
    }

    fn ty(&self, value: Value) -> &Ty {
        &self.function.values[value.0].ty
    }

    /// `value`, an integer, as an `i64`.
    fn widened(&mut self, value: Value) -> String {
        let name = self.name(value);
        let how = match self.ty(value) {
            Ty::Int(Width::I64) => return name,
            Ty::Int(Width::U8) => "zext",
            _ => "sext",
        };
        let wide = self.out.temp();
        let t = self.llvm(value);
        self.out.emit(format!("{wide} = {how} {t} {name} to i64"));
        wide
    }

    fn start(&mut self, label: String) {
        self.out.start(&label);
        self.label = label;
    }

    /// Stops the run with `message`; the `ret` after it is never reached.
    fn stop(&mut self, module: &mut Module, message: &str) {
        let (constant, length) = module.message(message);
        self.out.emit(format!(
            "call void @accord_stop(ptr {constant}, i64 {length})"
        ));
        let ret = &self.function.result;
        self.out.emit(format!("ret {} {}", ret.llvm(), ret.zero()));
    }

    /// Stops with `message` when `failed` holds, and goes on otherwise.
    fn check(&mut self, module: &mut Module, failed: &str, message: &str) {
        let (stop, go) = (self.out.label("stop"), self.out.label("go"));
        self.out
            .emit(format!("br i1 {failed}, label %{stop}, label %{go}"));
        self.start(stop);
        self.stop(module, message);
        self.start(go);
    }

    fn instruction(
        &mut self,
        module: &mut Module,
        instruction: &Instruction<Op>,
    ) -> Result<(), Refusal> {
        let (value, op, operands) = match instruction {
            Instruction::Define {
                value,
                op,
                operands,
            } => (*value, op, operands),
            Instruction::Retain(value) | Instruction::Release(value) => {
                let helper = match instruction {
                    Instruction::Retain(_) => Helper::Retain,
                    _ => Helper::Release,
                };
                let ty = self.function.values[value.0].ty.clone();
                let name = self.name(*value);
                self.out.count(module, helper, &name, &ty);
                return Ok(());
            }
        };
        let out = format!("%v.{}", value.0);
        let names: Vec<String> = operands.iter().map(|v| self.name(*v)).collect();
        match op {
            Op::Constant(_) => {}
            Op::Not => self.out.emit(format!("{out} = xor i1 {}, true", names[0])),
            Op::And => self
                .out
                .emit(format!("{out} = and i1 {}, {}", names[0], names[1])),
            Op::Or => self
                .out
                .emit(format!("{out} = or i1 {}, {}", names[0], names[1])),
            Op::Implies => {
                let not = self.out.temp();
                self.out.emit(format!("{not} = xor i1 {}, true", names[0]));
                self.out.emit(format!("{out} = or i1 {not}, {}", names[1]));
            }
            Op::Compare(predicate) => {
                let t = self.llvm(operands[0]);
                self.out.emit(format!(
                    "{out} = icmp {predicate} {t} {}, {}",
                    names[0], names[1]
                ));
            }
            Op::Checked {
                arith,
                width,
                message,
                origin,
            } => {
                let signed = if *width == Width::U8 { "u" } else { "s" };
                let op = match arith {
                    Arith::Add => "add",
                    Arith::Sub => "sub",
                    Arith::Mul => "mul",
                    Arith::Div => unreachable!("lowering declines division"),
                };
                let t = self.llvm(operands[0]);
                if self.plan.sites.contains(&(*origin, message.clone())) {
                    self.out
                        .emit(format!("{out} = {op} {t} {}, {}", names[0], names[1]));
                    return Ok(());
                }
                let pair = self.out.temp();
                self.out.emit(format!(
                    "{pair} = call {{{t}, i1}} @llvm.{signed}{op}.with.overflow.{t}({t} {}, {t} {})",
                    names[0], names[1]
                ));
                let overflowed = self.out.temp();
                self.out
                    .emit(format!("{overflowed} = extractvalue {{{t}, i1}} {pair}, 1"));
                self.check(module, &overflowed, message);
                self.out
                    .emit(format!("{out} = extractvalue {{{t}, i1}} {pair}, 0"));
            }
            Op::Text(_) => {}
            Op::Concat { message } => {
                let (constant, length) = module.message(message);
                self.out.emit(format!(
                    "{out} = call ptr @accord_text_concat(ptr {}, ptr {}, ptr {constant}, i64 {length})",
                    names[0], names[1]
                ));
            }
            Op::Decimal => {
                let n = self.widened(operands[0]);
                self.out
                    .emit(format!("{out} = call ptr @accord_decimal(i64 {n})"));
            }
            Op::Slice { message, to } => {
                let from = self.widened(operands[1]);
                let (end, one) = if *to {
                    (self.widened(operands[2]), 0)
                } else {
                    ("0".to_string(), 1)
                };
                let (constant, length) = module.message(message);
                self.out.emit(format!(
                    "{out} = call ptr @accord_text_slice(ptr {}, i64 {from}, i64 {end}, i64 {one}, ptr {constant}, i64 {length})",
                    names[0]
                ));
            }
            Op::StartsWith => {
                let answer = self.out.temp();
                self.out.emit(format!(
                    "{answer} = call i8 @accord_text_starts_with(ptr {}, ptr {})",
                    names[0], names[1]
                ));
                self.out.emit(format!("{out} = icmp ne i8 {answer}, 0"));
            }
            Op::Length if matches!(self.ty(operands[0]), Ty::Map(..)) => {
                self.out.emit(format!(
                    "{out} = call i64 @accord.map.size(ptr {})",
                    names[0]
                ));
            }
            Op::Length => {
                let at = self.out.temp();
                self.out.emit(format!(
                    "{at} = getelementptr {{ i64, i64 }}, ptr {}, i64 0, i32 1",
                    names[0]
                ));
                self.out.emit(format!("{out} = load i64, ptr {at}"));
            }
            Op::Index { message, .. } if matches!(self.ty(operands[0]), Ty::Map(..)) => {
                let place = self.find(module, operands[0], operands[1]);
                let message = message.as_ref().expect("a lookup is checked");
                let missing = self.out.temp();
                self.out
                    .emit(format!("{missing} = icmp eq ptr {place}, null"));
                self.check(module, &missing, message);
                self.out
                    .emit(format!("{out} = load {}, ptr {place}", self.llvm(value)));
            }
            Op::Index { message, origin } => {
                let of = self.ty(value).clone();
                let k = self.widened(operands[1]);
                if let Some(message) = message
                    && !(*self.ty(operands[0]) == Ty::Bytes
                        && self.plan.sites.contains(&(*origin, message.clone())))
                {
                    let length = self.out.length(&names[0]);
                    let outside = self.out.temp();
                    self.out
                        .emit(format!("{outside} = icmp uge i64 {k}, {length}"));
                    self.check(module, &outside, message);
                }
                let at = self.out.element(&names[0], &k, &of);
                self.out
                    .emit(format!("{out} = load {}, ptr {at}", of.llvm()));
            }
            Op::List { .. } => {
                let of = self.ty(value).items().expect("a list holds items");
                let size = self.out.temp();
                self.out.emit(format!(
                    "{size} = getelementptr {}, ptr null, i64 1",
                    of.llvm()
                ));
                let bytes = self.out.temp();
                self.out
                    .emit(format!("{bytes} = ptrtoint ptr {size} to i64"));
                self.out.emit(format!(
                    "{out} = call ptr @accord_alloc(i64 {}, i64 {bytes})",
                    names.len()
                ));
                for (k, name) in names.iter().enumerate() {
                    let at = self.out.element(&out, &k.to_string(), &of);
                    self.out
                        .emit(format!("store {} {name}, ptr {at}", of.llvm()));
                }
            }
            Op::Record { .. } => {
                let fields: Vec<(usize, Value)> = operands.iter().copied().enumerate().collect();
                self.build(&out, value, None, &fields);
            }
            Op::Variant { place, offsets } => {
                let fields: Vec<(usize, Value)> = offsets
                    .iter()
                    .copied()
                    .zip(operands.iter().copied())
                    .collect();
                self.build(&out, value, Some(*place), &fields);
            }
            Op::Field(at) => {
                let t = self.llvm(operands[0]);
                self.out
                    .emit(format!("{out} = extractvalue {t} {}, {at}", names[0]));
            }
            Op::Order(op) => {
                let ty = self.ty(operands[0]).clone();
                let (before, equal) = self.out.compare(module, &names[0], &names[1], &ty);
                let line = match op {
                    Operator::Eq => format!("{out} = and i1 {equal}, true"),
                    Operator::Ne => format!("{out} = xor i1 {equal}, true"),
                    Operator::Lt => format!("{out} = and i1 {before}, true"),
                    Operator::Le => format!("{out} = or i1 {before}, {equal}"),
                    Operator::Gt => {
                        let not_after = self.out.temp();
                        self.out
                            .emit(format!("{not_after} = or i1 {before}, {equal}"));
                        format!("{out} = xor i1 {not_after}, true")
                    }
                    Operator::Ge => format!("{out} = xor i1 {before}, true"),
                    Operator::And | Operator::Or | Operator::Implies | Operator::In => {
                        unreachable!("lowering orders only by a relation")
                    }
                };
                self.out.emit(line);
            }
            Op::Insert { message, .. } => {
                let ty = self.ty(value).clone();
                let insert = module.helper(Helper::Insert, &ty);
                let args = self.arguments(operands, &names);
                self.out
                    .emit(format!("{out} = call ptr {insert}({})", args.join(", ")));
                let size = self.out.temp();
                self.out
                    .emit(format!("{size} = call i64 @accord.map.size(ptr {out})"));
                let over = self.out.temp();
                self.out
                    .emit(format!("{over} = icmp ugt i64 {size}, {MAX_LENGTH}"));
                self.check(module, &over, message);
            }
            Op::Keys => {
                let ty = self.ty(operands[0]).clone();
                let keys = module.helper(Helper::Keys, &ty);
                self.out
                    .emit(format!("{out} = call ptr {keys}(ptr {})", names[0]));
            }
            Op::Member if matches!(self.ty(operands[1]), Ty::Map(..)) => {
                let place = self.find(module, operands[1], operands[0]);
                self.out.emit(format!("{out} = icmp ne ptr {place}, null"));
            }
            Op::Member => self.member(module, &out, operands),
            Op::Next => self.out.emit(format!("{out} = add i64 {}, 1", names[0])),
            Op::Tally => {
                let one = self.out.temp();
                self.out
                    .emit(format!("{one} = zext i1 {} to i64", names[1]));
                self.out
                    .emit(format!("{out} = add i64 {}, {one}", names[0]));
            }
            Op::Runtime(Runtime::Select { answer, many }) => {
                // A `Statement` is its two fields, which the runtime takes
                // apart: a struct has no one calling convention.
                let query = self.llvm(operands[1]);
                let (sql, params) = (self.out.temp(), self.out.temp());
                self.out
                    .emit(format!("{sql} = extractvalue {query} {}, 0", names[1]));
                self.out
                    .emit(format!("{params} = extractvalue {query} {}, 1", names[1]));
                let given = format!(
                    "i64 {}, ptr {sql}, ptr {params}, i64 {}",
                    names[0], names[2]
                );
                self.answer(&out, value, "select", &given, "ptr", answer, Some(*many));
            }
            Op::Runtime(runtime) => self.runtime(&out, value, runtime, &names),
            Op::Fold { code, text, .. } => {
                let mut args = self.arguments(operands, &names);
                let (written, length) = module.message(text);
                args.push(format!("ptr {written}"));
                args.push(format!("i64 {length}"));
                let symbol = module.code(*code)?;
                self.out.emit(format!(
                    "{out} = call {} {symbol}({})",
                    self.llvm(value),
                    args.join(", ")
                ));
            }
            Op::Run { code, .. } => {
                let args = self.arguments(operands, &names);
                let symbol = module.code(*code)?;
                self.out.emit(format!(
                    "{out} = call {} {symbol}({})",
                    self.llvm(value),
                    args.join(", ")
                ));
            }
            Op::Enter => {
                self.out.emit(format!(
                    "call void @accord_within(ptr {FOLD}, i64 {FOLD_LENGTH})"
                ));
                self.out
                    .emit(format!("{out} = load i64, ptr @accord.depth"));
                self.out.emit("store i64 0, ptr @accord.depth".to_string());
            }
            // Its value, a `Bool` nothing reads, is never written.
            Op::Leave => {
                self.out
                    .emit(format!("store i64 {}, ptr @accord.depth", names[0]));
                self.out
                    .emit("call void @accord_within(ptr null, i64 0)".to_string());
            }
            Op::Chunk => {
                let slot = self.failure();
                self.out.emit(format!("store ptr null, ptr {slot}"));
                self.out.emit(format!(
                    "{out} = call ptr @accord_chunk(i64 {}, ptr {slot})",
                    names[0]
                ));
            }
            Op::Item => {
                let slot = self.failure();
                self.out.emit(format!("store ptr null, ptr {slot}"));
                self.out.emit(format!(
                    "{out} = call ptr @accord_item(i64 {}, i64 {}, ptr {FOLD}, i64 {FOLD_LENGTH}, ptr {slot})",
                    names[0], names[1]
                ));
            }
            Op::Failure => {
                let slot = self.failure();
                self.out.emit(format!("{out} = load ptr, ptr {slot}"));
            }
            Op::Null => self
                .out
                .emit(format!("{out} = icmp eq ptr {}, null", names[0])),
            Op::Mark(handles) => self.out.emit(format!(
                "{out} = call i64 @accord_{}_mark()",
                handles.name()
            )),
            // Its value, a `Bool` nothing reads, is never written.
            Op::Close(handles) => self.out.emit(format!(
                "call void @accord_{}_release(i64 {})",
                handles.name(),
                names[0]
            )),
            Op::ListNewExact => {
                let Ty::ListBuilder(of) = self.ty(value).clone() else {
                    unreachable!("`ListNewExact` returns a `ListBuilder`")
                };
                let size = self.out.temp();
                self.out.emit(format!(
                    "{size} = getelementptr {}, ptr null, i64 1",
                    of.llvm()
                ));
                let bytes = self.out.temp();
                self.out
                    .emit(format!("{bytes} = ptrtoint ptr {size} to i64"));
                self.out.emit(format!(
                    "{out} = call ptr @accord_alloc(i64 {}, i64 {bytes})",
                    names[0]
                ));
            }
            Op::ListSetExact => {
                let Ty::ListBuilder(of) = self.ty(operands[0]).clone() else {
                    unreachable!("`ListSetExact` takes a `ListBuilder`")
                };
                let at = self.out.element(&names[0], &names[1], &of);
                self.out
                    .emit(format!("store {} {}, ptr {at}", of.llvm(), names[2]));
                self.out
                    .emit(format!("{out} = getelementptr i8, ptr {}, i64 0", names[0]));
            }
            Op::ListFreezeExact => {
                self.out
                    .emit(format!("{out} = getelementptr i8, ptr {}, i64 0", names[0]));
            }
            Op::VecNew => {
                let Ty::VecBuilder(of) = self.ty(value).clone() else {
                    unreachable!("`VecNew` returns a `VecBuilder`")
                };
                let size = self.out.temp();
                self.out.emit(format!(
                    "{size} = getelementptr {}, ptr null, i64 1",
                    of.llvm()
                ));
                let bytes = self.out.temp();
                self.out
                    .emit(format!("{bytes} = ptrtoint ptr {size} to i64"));
                self.out
                    .emit(format!("{out} = call ptr @accord_vec_new(i64 {bytes})"));
            }
            Op::VecPush => {
                let elem_ty = self.llvm(operands[1]);
                let slot = format!("%slot.{}", self.allocas.len());
                self.allocas.push(format!("{slot} = alloca {elem_ty}"));
                self.out
                    .emit(format!("store {elem_ty} {}, ptr {slot}", names[1]));
                self.out.emit(format!(
                    "{out} = call ptr @accord_vec_push(ptr {}, ptr {slot})",
                    names[0]
                ));
            }
            Op::VecFreeze => {
                self.out.emit(format!(
                    "{out} = call ptr @accord_vec_freeze(ptr {})",
                    names[0]
                ));
            }
            Op::PairsNew => {
                let Ty::PairBuilder(key) = self.ty(value).clone() else {
                    unreachable!("`PairsNew` returns a `PairBuilder`")
                };
                let size = self.out.temp();
                self.out.emit(format!(
                    "{size} = getelementptr {}, ptr null, i64 1",
                    key.llvm()
                ));
                let bytes = self.out.temp();
                self.out
                    .emit(format!("{bytes} = ptrtoint ptr {size} to i64"));
                self.out
                    .emit(format!("{out} = call ptr @accord_pairs_new(i64 {bytes})"));
            }
            Op::PairsPush => {
                let key_ty = self.llvm(operands[1]);
                let slot = format!("%slot.{}", self.allocas.len());
                self.allocas.push(format!("{slot} = alloca {key_ty}"));
                self.out
                    .emit(format!("store {key_ty} {}, ptr {slot}", names[1]));
                self.out.emit(format!(
                    "{out} = call ptr @accord_pairs_push(ptr {}, ptr {slot}, i64 {})",
                    names[0], names[2]
                ));
            }
            Op::PairsSort { by_index } => {
                let Ty::PairBuilder(key_ty) = self.ty(operands[0]).clone() else {
                    unreachable!("`PairsSort` takes a `PairBuilder`")
                };
                let Ty::List(elem_ty) = self.ty(value).clone() else {
                    unreachable!("`PairsSort` returns a `List`")
                };
                let elem_desc = module.type_desc(&elem_ty);
                let key_desc = module.type_desc(&key_ty);
                let cmp_key = module.helper(Helper::ComparePtr, &key_ty);
                let xs = if *by_index {
                    "null".to_string()
                } else {
                    names[1].clone()
                };
                self.out.emit(format!(
                    "{out} = call ptr @accord_pairs_sort_gather(ptr {}, ptr {xs}, ptr {elem_desc}, ptr {key_desc}, ptr {cmp_key})",
                    names[0]
                ));
            }
            Op::PairsGroup { by_index } => {
                let Ty::PairBuilder(key_ty) = self.ty(operands[0]).clone() else {
                    unreachable!("`PairsGroup` takes a `PairBuilder`")
                };
                let map_ty = self.ty(value).clone();
                let Ty::Map(_, Some(list_ty)) = &map_ty else {
                    unreachable!("`PairsGroup` returns a `Map`")
                };
                let Ty::List(elem_ty) = list_ty.as_ref() else {
                    unreachable!("`PairsGroup` values are lists")
                };
                let elem_desc = module.type_desc(elem_ty);
                let key_desc = module.type_desc(&key_ty);
                let cmp_key = module.helper(Helper::ComparePtr, &key_ty);
                let make_node = module.helper(Helper::MakeNode, &map_ty);
                let xs = if *by_index {
                    "null".to_string()
                } else {
                    names[1].clone()
                };
                self.out.emit(format!(
                    "{out} = call ptr @accord_pairs_group(ptr {}, ptr {xs}, ptr {elem_desc}, ptr {key_desc}, ptr {cmp_key}, ptr {make_node})",
                    names[0]
                ));
            }
            Op::RatFromInt => {
                let n = &names[0];
                let is_small = self.out.temp();
                self.out
                    .emit(format!("{is_small} = icmp ne i64 {n}, {}", i64::MIN));
                let (small, big, done) = (
                    self.out.label("rat.int.small"),
                    self.out.label("rat.int.big"),
                    self.out.label("rat.int.done"),
                );
                self.out
                    .emit(format!("br i1 {is_small}, label %{small}, label %{big}"));
                self.out.start(&small);
                let s0 = self.out.temp();
                let small_res = self.out.temp();
                self.out.emit(format!(
                    "{s0} = insertvalue {{ i64, i64 }} undef, i64 {n}, 0"
                ));
                self.out.emit(format!(
                    "{small_res} = insertvalue {{ i64, i64 }} {s0}, i64 1, 1"
                ));
                self.out.emit(format!("br label %{done}"));
                self.out.start(&big);
                let slot = format!("%slot.{}", self.allocas.len());
                self.allocas.push(format!("{slot} = alloca {{ i64, i64 }}"));
                self.out.emit(format!(
                    "call void @accord_rat_from_i64(i64 {n}, ptr {slot})"
                ));
                let big_res = self.out.temp();
                self.out
                    .emit(format!("{big_res} = load {{ i64, i64 }}, ptr {slot}"));
                self.out.emit(format!("br label %{done}"));
                self.out.start(&done);
                self.label = done;
                self.out.emit(format!(
                    "{out} = phi {{ i64, i64 }} [ {small_res}, %{small} ], [ {big_res}, %{big} ]"
                ));
            }
            // This and the two checks like it stop here, not in the runtime,
            // whose functions on rationals can't be unwound through.
            Op::RatRatio => {
                let zero = self.out.temp();
                self.out
                    .emit(format!("{zero} = icmp eq i64 {}, 0", names[1]));
                self.check(module, &zero, "division by zero");
                let slot = format!("%slot.{}", self.allocas.len());
                self.allocas.push(format!("{slot} = alloca {{ i64, i64 }}"));
                self.out.emit(format!(
                    "call void @accord_rat_ratio(i64 {}, i64 {}, ptr {slot})",
                    names[0], names[1]
                ));
                self.out
                    .emit(format!("{out} = load {{ i64, i64 }}, ptr {slot}"));
            }
            Op::RatParse => {
                self.out.emit(format!(
                    "{out} = call ptr @accord_rat_parse(ptr {})",
                    names[0]
                ));
            }
            Op::RatFormat => {
                // A negative number is a large one without its sign.
                let outside = self.out.temp();
                self.out
                    .emit(format!("{outside} = icmp ugt i64 {}, 1000", names[1]));
                self.check(module, &outside, "places must be between 0 and 1000");
                let a = self.out.temp();
                let b = self.out.temp();
                self.out
                    .emit(format!("{a} = extractvalue {{ i64, i64 }} {}, 0", names[0]));
                self.out
                    .emit(format!("{b} = extractvalue {{ i64, i64 }} {}, 1", names[0]));
                self.out.emit(format!(
                    "{out} = call ptr @accord_rat_format(i64 {a}, i64 {b}, i64 {})",
                    names[1]
                ));
            }
            Op::RatNeg => {
                let a = self.out.temp();
                let b = self.out.temp();
                self.out
                    .emit(format!("{a} = extractvalue {{ i64, i64 }} {}, 0", names[0]));
                self.out
                    .emit(format!("{b} = extractvalue {{ i64, i64 }} {}, 1", names[0]));
                let is_small = self.out.temp();
                self.out.emit(format!("{is_small} = icmp ne i64 {b}, 0"));
                let (small, big, done) = (
                    self.out.label("rat.neg.small"),
                    self.out.label("rat.neg.big"),
                    self.out.label("rat.neg.done"),
                );
                self.out
                    .emit(format!("br i1 {is_small}, label %{small}, label %{big}"));
                self.out.start(&small);
                let neg_a = self.out.temp();
                self.out.emit(format!("{neg_a} = sub i64 0, {a}"));
                let s0 = self.out.temp();
                let small_res = self.out.temp();
                self.out.emit(format!(
                    "{s0} = insertvalue {{ i64, i64 }} undef, i64 {neg_a}, 0"
                ));
                self.out.emit(format!(
                    "{small_res} = insertvalue {{ i64, i64 }} {s0}, i64 {b}, 1"
                ));
                self.out.emit(format!("br label %{done}"));
                self.out.start(&big);
                let slot = format!("%slot.{}", self.allocas.len());
                self.allocas.push(format!("{slot} = alloca {{ i64, i64 }}"));
                self.out.emit(format!(
                    "call void @accord_rat_neg(i64 {a}, i64 {b}, ptr {slot})"
                ));
                let big_res = self.out.temp();
                self.out
                    .emit(format!("{big_res} = load {{ i64, i64 }}, ptr {slot}"));
                self.out.emit(format!("br label %{done}"));
                self.out.start(&done);
                self.label = done;
                self.out.emit(format!(
                    "{out} = phi {{ i64, i64 }} [ {small_res}, %{small} ], [ {big_res}, %{big} ]"
                ));
            }
            Op::RatArith(arith) => {
                let func = match arith {
                    Arith::Add => "@accord_rat_add",
                    Arith::Sub => "@accord_rat_sub",
                    Arith::Mul => "@accord_rat_mul",
                    Arith::Div => "@accord_rat_div",
                };
                let (a1, b1, a2, b2) = (
                    self.out.temp(),
                    self.out.temp(),
                    self.out.temp(),
                    self.out.temp(),
                );
                self.out.emit(format!(
                    "{a1} = extractvalue {{ i64, i64 }} {}, 0",
                    names[0]
                ));
                self.out.emit(format!(
                    "{b1} = extractvalue {{ i64, i64 }} {}, 1",
                    names[0]
                ));
                self.out.emit(format!(
                    "{a2} = extractvalue {{ i64, i64 }} {}, 0",
                    names[1]
                ));
                self.out.emit(format!(
                    "{b2} = extractvalue {{ i64, i64 }} {}, 1",
                    names[1]
                ));
                let intrinsic = match arith {
                    Arith::Add => Some("@llvm.sadd.with.overflow.i64"),
                    Arith::Sub => Some("@llvm.ssub.with.overflow.i64"),
                    Arith::Mul => Some("@llvm.smul.with.overflow.i64"),
                    Arith::Div => None,
                };
                if let Some(intrinsic) = intrinsic {
                    let (one1, one2, both_int) =
                        (self.out.temp(), self.out.temp(), self.out.temp());
                    self.out.emit(format!("{one1} = icmp eq i64 {b1}, 1"));
                    self.out.emit(format!("{one2} = icmp eq i64 {b2}, 1"));
                    self.out.emit(format!("{both_int} = and i1 {one1}, {one2}"));
                    let (fast, ok, slow, done) = (
                        self.out.label("rat.fast"),
                        self.out.label("rat.ok"),
                        self.out.label("rat.slow"),
                        self.out.label("rat.done"),
                    );
                    self.out
                        .emit(format!("br i1 {both_int}, label %{fast}, label %{slow}"));
                    self.out.start(&fast);
                    let (pair, val, ov, is_min, bad) = (
                        self.out.temp(),
                        self.out.temp(),
                        self.out.temp(),
                        self.out.temp(),
                        self.out.temp(),
                    );
                    self.out.emit(format!(
                        "{pair} = call {{i64, i1}} {intrinsic}(i64 {a1}, i64 {a2})"
                    ));
                    self.out
                        .emit(format!("{val} = extractvalue {{i64, i1}} {pair}, 0"));
                    self.out
                        .emit(format!("{ov} = extractvalue {{i64, i1}} {pair}, 1"));
                    self.out
                        .emit(format!("{is_min} = icmp eq i64 {val}, {}", i64::MIN));
                    self.out.emit(format!("{bad} = or i1 {ov}, {is_min}"));
                    self.out
                        .emit(format!("br i1 {bad}, label %{slow}, label %{ok}"));
                    self.out.start(&ok);
                    let (s0, fast_res) = (self.out.temp(), self.out.temp());
                    self.out.emit(format!(
                        "{s0} = insertvalue {{ i64, i64 }} undef, i64 {val}, 0"
                    ));
                    self.out.emit(format!(
                        "{fast_res} = insertvalue {{ i64, i64 }} {s0}, i64 1, 1"
                    ));
                    self.out.emit(format!("br label %{done}"));
                    self.out.start(&slow);
                    let slot = format!("%slot.{}", self.allocas.len());
                    self.allocas.push(format!("{slot} = alloca {{ i64, i64 }}"));
                    self.out.emit(format!(
                        "call void {func}(i64 {a1}, i64 {b1}, i64 {a2}, i64 {b2}, ptr {slot})"
                    ));
                    let slow_res = self.out.temp();
                    self.out
                        .emit(format!("{slow_res} = load {{ i64, i64 }}, ptr {slot}"));
                    self.out.emit(format!("br label %{done}"));
                    self.out.start(&done);
                    self.label = done;
                    self.out.emit(format!(
                        "{out} = phi {{ i64, i64 }} [ {fast_res}, %{ok} ], [ {slow_res}, %{slow} ]"
                    ));
                } else {
                    // Zero is always 0 over 1; a second half of 0 marks a
                    // numerator that is an address.
                    let zero = self.out.temp();
                    let (none, inline) = (self.out.temp(), self.out.temp());
                    self.out.emit(format!("{none} = icmp eq i64 {a2}, 0"));
                    self.out.emit(format!("{inline} = icmp ne i64 {b2}, 0"));
                    self.out.emit(format!("{zero} = and i1 {none}, {inline}"));
                    self.check(module, &zero, "division by zero");
                    let slot = format!("%slot.{}", self.allocas.len());
                    self.allocas.push(format!("{slot} = alloca {{ i64, i64 }}"));
                    self.out.emit(format!(
                        "call void {func}(i64 {a1}, i64 {b1}, i64 {a2}, i64 {b2}, ptr {slot})"
                    ));
                    self.out
                        .emit(format!("{out} = load {{ i64, i64 }}, ptr {slot}"));
                }
            }
            Op::RatSumNew => {
                self.out
                    .emit(format!("{out} = call ptr @accord_rat_sum_new()"));
            }
            Op::RatSumPush => {
                let a = self.out.temp();
                let b = self.out.temp();
                self.out
                    .emit(format!("{a} = extractvalue {{ i64, i64 }} {}, 0", names[1]));
                self.out
                    .emit(format!("{b} = extractvalue {{ i64, i64 }} {}, 1", names[1]));
                self.out.emit(format!(
                    "{out} = call ptr @accord_rat_sum_push(ptr {}, i64 {a}, i64 {b})",
                    names[0]
                ));
            }
            Op::RatSumFinish => {
                let slot = format!("%slot.{}", self.allocas.len());
                self.allocas.push(format!("{slot} = alloca {{ i64, i64 }}"));
                self.out.emit(format!(
                    "call void @accord_rat_sum_finish(ptr {}, ptr {slot})",
                    names[0]
                ));
                self.out
                    .emit(format!("{out} = load {{ i64, i64 }}, ptr {slot}"));
            }
            Op::Call { code, message, .. } => {
                let args: Vec<String> = operands
                    .iter()
                    .zip(&names)
                    .map(|(v, name)| format!("{} {name}", self.llvm(*v)))
                    .collect();
                let symbol = module.code(*code)?;
                let depth = self.out.temp();
                self.out
                    .emit(format!("{depth} = load i64, ptr @accord.depth"));
                let deeper = self.out.temp();
                self.out.emit(format!("{deeper} = add i64 {depth}, 1"));
                let too_deep = self.out.temp();
                self.out
                    .emit(format!("{too_deep} = icmp uge i64 {deeper}, {MAX_DEPTH}"));
                self.check(module, &too_deep, message);
                self.out
                    .emit(format!("store i64 {deeper}, ptr @accord.depth"));
                self.out.emit(format!(
                    "{out} = call {} {symbol}({})",
                    self.llvm(value),
                    args.join(", ")
                ));
                self.out
                    .emit(format!("store i64 {depth}, ptr @accord.depth"));
            }
        }
        Ok(())
    }

    /// A record, or with `place` a variant of an enum with fields, named
    /// `out`: each field's value at its place in the struct, every place
    /// not given zero.
    fn build(&mut self, out: &str, value: Value, place: Option<usize>, fields: &[(usize, Value)]) {
        let t = self.llvm(value);
        let mut steps: Vec<String> = Vec::new();
        if let Some(place) = place {
            steps.push(format!("i32 {place}, 0"));
        }
        for &(at, field) in fields {
            steps.push(format!("{} {}, {at}", self.llvm(field), self.name(field)));
        }
        if steps.is_empty() {
            self.out.emit(format!(
                "{out} = select i1 true, {t} zeroinitializer, {t} zeroinitializer"
            ));
            return;
        }
        let mut whole = "zeroinitializer".to_string();
        let last = steps.len() - 1;
        for (k, step) in steps.into_iter().enumerate() {
            let next = if k == last {
                out.to_string()
            } else {
                self.out.temp()
            };
            self.out
                .emit(format!("{next} = insertvalue {t} {whole}, {step}"));
            whole = next;
        }
    }

    /// The operands as a call's arguments, each with its type.
    fn arguments(&self, operands: &[Value], names: &[String]) -> Vec<String> {
        operands
            .iter()
            .zip(names)
            .map(|(v, name)| format!("{} {name}", self.llvm(*v)))
            .collect()
    }

    /// The slot the runtime writes why a read failed to, made on entry.
    fn failure(&mut self) -> String {
        let slot = "%failure.slot".to_string();
        if !self.allocas.iter().any(|line| line.contains(&slot)) {
            self.allocas.push(format!("{slot} = alloca ptr"));
            self.allocas.push(format!("store ptr null, ptr {slot}"));
        }
        slot
    }

    /// A value of `value`'s type, an enum with fields, named `out`: the
    /// variant at place `tag`, with each field given at its offset, every
    /// other field zero.
    fn tagged(&mut self, out: &str, value: Value, tag: &str, fields: &[(usize, &str, String)]) {
        let t = self.llvm(value);
        let mut whole = self.out.temp();
        self.out.emit(format!(
            "{whole} = insertvalue {t} zeroinitializer, i32 {tag}, 0"
        ));
        for (k, (at, field_ty, field)) in fields.iter().enumerate() {
            let next = if k + 1 == fields.len() {
                out.to_string()
            } else {
                self.out.temp()
            };
            self.out.emit(format!(
                "{next} = insertvalue {t} {whole}, {field_ty} {field}, {at}"
            ));
            whole = next;
        }
    }

    /// A call of the runtime's `accord_{name}` on `given`, named `out`, an
    /// operation on a database. It gives 0 and writes the value, of type
    /// `held`, to a slot; or -1 when there are too many rows, which `many`
    /// is the variant for; or the place of its `DatabaseError` plus 1.
    #[expect(
        clippy::too_many_arguments,
        reason = "one call of the runtime and the three variants of its result"
    )]
    fn answer(
        &mut self,
        out: &str,
        value: Value,
        name: &str,
        given: &str,
        held: &str,
        answer: &Answer,
        many: Option<usize>,
    ) {
        let slot = format!("%{name}.{}", out.trim_start_matches('%'));
        let zero = if held == "ptr" { "null" } else { "0" };
        self.allocas.push(format!("{slot} = alloca {held}"));
        self.out.emit(format!("store {held} {zero}, ptr {slot}"));
        let status = self.out.temp();
        self.out.emit(format!(
            "{status} = call i32 @accord_{name}({given}, ptr {slot})"
        ));
        let given = self.out.temp();
        self.out.emit(format!("{given} = load {held}, ptr {slot}"));
        let failed = self.out.temp();
        self.out
            .emit(format!("{failed} = icmp sgt i32 {status}, 0"));
        let before = self.out.temp();
        self.out.emit(format!("{before} = sub i32 {status}, 1"));
        let error = self.out.temp();
        self.out
            .emit(format!("{error} = select i1 {failed}, i32 {before}, i32 0"));
        let mut tag = self.out.temp();
        self.out.emit(format!(
            "{tag} = select i1 {failed}, i32 {}, i32 {}",
            answer.failed, answer.given
        ));
        if let Some(many) = many {
            let (over, chosen) = (self.out.temp(), self.out.temp());
            self.out.emit(format!("{over} = icmp slt i32 {status}, 0"));
            self.out.emit(format!(
                "{chosen} = select i1 {over}, i32 {many}, i32 {tag}"
            ));
            tag = chosen;
        }
        let fields = [(answer.value, held, given), (answer.error, "i32", error)];
        self.tagged(out, value, &tag, &fields);
    }

    /// A call of the runtime's function, named `out`, which borrows its
    /// operands and counts no call.
    fn runtime(&mut self, out: &str, value: Value, runtime: &Runtime, names: &[String]) {
        match runtime {
            Runtime::Write(name) => {
                let written = self.out.temp();
                self.out.emit(format!(
                    "{written} = call i8 @accord_{name}(ptr {})",
                    names[0]
                ));
                self.out.emit(format!("{out} = icmp ne i8 {written}, 0"));
            }
            Runtime::StdinChunks => self
                .out
                .emit(format!("{out} = call i64 @accord_stdin_chunks()")),
            Runtime::Items => self.out.emit(format!(
                "{out} = call i64 @accord_items(i64 {}, i8 {}, i64 {})",
                names[0], names[1], names[2]
            )),
            // `Written`, or `WriteFailed(message)` with the reason the
            // runtime gave, which it writes to a slot it is given.
            Runtime::WriteBytes {
                name,
                written,
                failed,
                message: message_at,
            } => {
                let slot = format!("%write.{}", out.trim_start_matches('%'));
                self.allocas.push(format!("{slot} = alloca ptr"));
                self.out.emit(format!("store ptr null, ptr {slot}"));
                let given: String = names.iter().map(|n| format!("ptr {n}, ")).collect();
                let ok = self.out.temp();
                self.out
                    .emit(format!("{ok} = call i8 @accord_{name}({given}ptr {slot})"));
                let message = self.out.temp();
                self.out.emit(format!("{message} = load ptr, ptr {slot}"));
                let cond = self.out.temp();
                self.out.emit(format!("{cond} = icmp ne i8 {ok}, 0"));
                let tag = self.out.temp();
                self.out.emit(format!(
                    "{tag} = select i1 {cond}, i32 {written}, i32 {failed}"
                ));
                self.tagged(out, value, &tag, &[(*message_at, "ptr", message)]);
            }
            Runtime::MakeDir { created, failed } => {
                let ok = self.out.temp();
                self.out
                    .emit(format!("{ok} = call i8 @accord_make_dir(ptr {})", names[0]));
                let cond = self.out.temp();
                self.out.emit(format!("{cond} = icmp ne i8 {ok}, 0"));
                self.out.emit(format!(
                    "{out} = select i1 {cond}, i32 {created}, i32 {failed}"
                ));
            }
            Runtime::RemoveDir { deleted, failed } => {
                let ok = self.out.temp();
                self.out.emit(format!(
                    "{ok} = call i8 @accord_remove_dir(ptr {})",
                    names[0]
                ));
                let cond = self.out.temp();
                self.out.emit(format!("{cond} = icmp ne i8 {ok}, 0"));
                self.out.emit(format!(
                    "{out} = select i1 {cond}, i32 {deleted}, i32 {failed}"
                ));
            }
            Runtime::TempDir {
                ready,
                failed,
                path: at,
            } => {
                let given = self.out.temp();
                self.out.emit(format!(
                    "{given} = call ptr @accord_temp_dir(ptr {})",
                    names[0]
                ));
                let is_null = self.out.temp();
                self.out
                    .emit(format!("{is_null} = icmp eq ptr {given}, null"));
                let tag = self.out.temp();
                self.out.emit(format!(
                    "{tag} = select i1 {is_null}, i32 {failed}, i32 {ready}"
                ));
                self.tagged(out, value, &tag, &[(*at, "ptr", given)]);
            }
            Runtime::ListDir {
                entries,
                missing,
                failed,
                names: names_at,
            } => {
                let slot = format!("%list.{}", out.trim_start_matches('%'));
                self.allocas.push(format!("{slot} = alloca ptr"));
                self.out.emit(format!("store ptr null, ptr {slot}"));
                let status = self.out.temp();
                self.out.emit(format!(
                    "{status} = call i32 @accord_list_dir(ptr {}, ptr {slot})",
                    names[0]
                ));
                let list_ptr = self.out.temp();
                self.out.emit(format!("{list_ptr} = load ptr, ptr {slot}"));
                let is_ok = self.out.temp();
                let is_missing = self.out.temp();
                self.out.emit(format!("{is_ok} = icmp eq i32 {status}, 0"));
                self.out
                    .emit(format!("{is_missing} = icmp eq i32 {status}, 1"));
                let err_tag = self.out.temp();
                let tag = self.out.temp();
                self.out.emit(format!(
                    "{err_tag} = select i1 {is_missing}, i32 {missing}, i32 {failed}"
                ));
                self.out.emit(format!(
                    "{tag} = select i1 {is_ok}, i32 {entries}, i32 {err_tag}"
                ));
                self.tagged(out, value, &tag, &[(*names_at, "ptr", list_ptr)]);
            }
            Runtime::Utf8 => {
                self.out
                    .emit(format!("{out} = call ptr @accord_utf8(ptr {})", names[0]));
            }
            Runtime::Sha256 => {
                self.out
                    .emit(format!("{out} = call ptr @accord_sha256(ptr {})", names[0]));
            }
            Runtime::RunProcess {
                exited,
                launch_failed,
                timed_out,
                decode_failed,
                capture_failed,
                code: code_at,
                output: output_at,
                errors: errors_at,
            } => {
                let id = out.trim_start_matches('%');
                let code_slot = format!("%proc.code.{id}");
                let out_slot = format!("%proc.out.{id}");
                let err_slot = format!("%proc.err.{id}");
                self.allocas.push(format!("{code_slot} = alloca i64"));
                self.allocas.push(format!("{out_slot} = alloca ptr"));
                self.allocas.push(format!("{err_slot} = alloca ptr"));
                let status = self.out.temp();
                self.out.emit(format!(
                    "{status} = call i32 @accord_run_process(ptr {}, ptr {}, ptr {}, i64 {}, ptr {code_slot}, ptr {out_slot}, ptr {err_slot})",
                    names[0], names[1], names[2], names[3]
                ));
                let code_val = self.out.temp();
                let out_val = self.out.temp();
                let err_val = self.out.temp();
                self.out
                    .emit(format!("{code_val} = load i64, ptr {code_slot}"));
                self.out
                    .emit(format!("{out_val} = load ptr, ptr {out_slot}"));
                self.out
                    .emit(format!("{err_val} = load ptr, ptr {err_slot}"));
                let is_0 = self.out.temp();
                let is_1 = self.out.temp();
                let is_2 = self.out.temp();
                let is_3 = self.out.temp();
                self.out.emit(format!("{is_0} = icmp eq i32 {status}, 0"));
                self.out.emit(format!("{is_1} = icmp eq i32 {status}, 1"));
                self.out.emit(format!("{is_2} = icmp eq i32 {status}, 2"));
                self.out.emit(format!("{is_3} = icmp eq i32 {status}, 3"));
                let t3 = self.out.temp();
                let t2 = self.out.temp();
                let t1 = self.out.temp();
                let tag = self.out.temp();
                self.out.emit(format!(
                    "{t3} = select i1 {is_3}, i32 {decode_failed}, i32 {capture_failed}"
                ));
                self.out.emit(format!(
                    "{t2} = select i1 {is_2}, i32 {timed_out}, i32 {t3}"
                ));
                self.out.emit(format!(
                    "{t1} = select i1 {is_1}, i32 {launch_failed}, i32 {t2}"
                ));
                self.out
                    .emit(format!("{tag} = select i1 {is_0}, i32 {exited}, i32 {t1}"));
                let fields = [
                    (*code_at, "i64", code_val),
                    (*output_at, "ptr", out_val),
                    (*errors_at, "ptr", err_val),
                ];
                self.tagged(out, value, &tag, &fields);
            }
            Runtime::OpenDatabase(answer) => {
                let given = format!("ptr {}", names[0]);
                self.answer(out, value, "open_database", &given, "i64", answer, None);
            }
            Runtime::Apply(answer) => {
                let given = format!("i64 {}, ptr {}", names[0], names[1]);
                self.answer(out, value, "apply", &given, "i64", answer, None);
            }
            Runtime::Select { .. } => unreachable!("written with its operands' types"),
            // `Set(value)` with the value the runtime gave, or `Unset` for
            // null.
            Runtime::Environment {
                set,
                unset,
                value: at,
            } => {
                let given = self.out.temp();
                self.out.emit(format!(
                    "{given} = call ptr @accord_environment(ptr {})",
                    names[0]
                ));
                let missing = self.out.temp();
                self.out
                    .emit(format!("{missing} = icmp eq ptr {given}, null"));
                let tag = self.out.temp();
                self.out.emit(format!(
                    "{tag} = select i1 {missing}, i32 {unset}, i32 {set}"
                ));
                self.tagged(out, value, &tag, &[(*at, "ptr", given)]);
            }
            // `File(chunks)`, or `Missing(message)` with the reason the
            // runtime gave, which it writes to a slot it is given.
            Runtime::OpenFile {
                file,
                missing,
                chunks: chunks_at,
                message: message_at,
            } => {
                let slot = format!("%open.{}", out.trim_start_matches('%'));
                self.allocas.push(format!("{slot} = alloca ptr"));
                self.out.emit(format!("store ptr null, ptr {slot}"));
                let handle = self.out.temp();
                self.out.emit(format!(
                    "{handle} = call i64 @accord_open_file(ptr {}, ptr {slot})",
                    names[0]
                ));
                let message = self.out.temp();
                self.out.emit(format!("{message} = load ptr, ptr {slot}"));
                let opened = self.out.temp();
                self.out
                    .emit(format!("{opened} = icmp sge i64 {handle}, 0"));
                let tag = self.out.temp();
                self.out.emit(format!(
                    "{tag} = select i1 {opened}, i32 {file}, i32 {missing}"
                ));
                let chunks = self.out.temp();
                self.out.emit(format!(
                    "{chunks} = select i1 {opened}, i64 {handle}, i64 0"
                ));
                let fields = [(*chunks_at, "i64", chunks), (*message_at, "ptr", message)];
                self.tagged(out, value, &tag, &fields);
            }
            // `Regular(bytes)` for a size, `Other` for -1, `Unknown` for -2.
            Runtime::FileSize {
                regular,
                other,
                unknown,
                bytes: bytes_at,
            } => {
                let size = self.out.temp();
                self.out.emit(format!(
                    "{size} = call i64 @accord_file_size(ptr {})",
                    names[0]
                ));
                let (sized, is_other) = (self.out.temp(), self.out.temp());
                self.out.emit(format!("{sized} = icmp sge i64 {size}, 0"));
                self.out
                    .emit(format!("{is_other} = icmp eq i64 {size}, -1"));
                let (unsized_tag, tag) = (self.out.temp(), self.out.temp());
                self.out.emit(format!(
                    "{unsized_tag} = select i1 {is_other}, i32 {other}, i32 {unknown}"
                ));
                self.out.emit(format!(
                    "{tag} = select i1 {sized}, i32 {regular}, i32 {unsized_tag}"
                ));
                let bytes = self.out.temp();
                self.out
                    .emit(format!("{bytes} = select i1 {sized}, i64 {size}, i64 0"));
                self.tagged(out, value, &tag, &[(*bytes_at, "i64", bytes)]);
            }
        }
    }

    /// Where `map` holds `key`, or null.
    fn find(&mut self, module: &mut Module, map: Value, key: Value) -> String {
        let find = module.helper(Helper::Find, self.ty(map));
        let place = self.out.temp();
        self.out.emit(format!(
            "{place} = call ptr {find}(ptr {}, {} {})",
            self.name(map),
            self.llvm(key),
            self.name(key)
        ));
        place
    }

    /// Whether the list or `Bytes` `operands[1]` holds `operands[0]`, named
    /// `out`: a loop that compares every element, as the interpreter does.
    fn member(&mut self, module: &mut Module, out: &str, operands: &[Value]) {
        let (item, list) = (self.name(operands[0]), self.name(operands[1]));
        let of = self.ty(operands[0]).clone();
        let length = self.out.length(&list);
        let before = self.label.clone();
        let (head, body, done) = (
            self.out.label("head"),
            self.out.label("body"),
            self.out.label("done"),
        );
        let (k, next, more, seen) = (
            self.out.temp(),
            self.out.temp(),
            self.out.temp(),
            self.out.temp(),
        );
        self.out.emit(format!("br label %{head}"));
        self.start(head.clone());
        self.out.emit(format!(
            "{k} = phi i64 [ 0, %{before} ], [ {next}, %{body} ]"
        ));
        self.out.emit(format!(
            "{out} = phi i1 [ false, %{before} ], [ {seen}, %{body} ]"
        ));
        self.out
            .emit(format!("{more} = icmp slt i64 {k}, {length}"));
        self.out
            .emit(format!("br i1 {more}, label %{body}, label %{done}"));
        self.start(body.clone());
        let at = self.out.element(&list, &k, &of);
        let element = self.out.temp();
        self.out
            .emit(format!("{element} = load {}, ptr {at}", of.llvm()));
        // Comparing writes no block of its own, so the loop comes back
        // from `body`.
        let (_, equal) = self.out.compare(module, &element, &item, &of);
        self.out.emit(format!("{seen} = or i1 {out}, {equal}"));
        self.out.emit(format!("{next} = add i64 {k}, 1"));
        self.out.emit(format!("br label %{head}"));
        self.start(done);
    }

    fn end(&mut self, module: &mut Module, end: &Terminator) {
        match end {
            Terminator::Jump { target, .. } => {
                self.out.emit(format!("br label %{}", label(*target)));
            }
            Terminator::Branch {
                condition,
                then,
                otherwise,
            } => self.out.emit(format!(
                "br i1 {}, label %{}, label %{}",
                self.name(*condition),
                label(*then),
                label(*otherwise)
            )),
            Terminator::Return(value) => {
                let ret = format!("ret {} {}", self.llvm(*value), self.name(*value));
                self.out.emit(ret);
            }
            Terminator::Stop(message) => self.stop(module, message),
            // The runtime ends the run; the `ret` after it is never reached.
            Terminator::Refused { read, noun, rest } => {
                let (noun, noun_length) = module.message(noun);
                let (rest, rest_length) = module.message(rest);
                let read = self.name(*read);
                self.out.emit(format!(
                    "call void @accord_refused(ptr {FOLD}, i64 {FOLD_LENGTH}, ptr {noun}, i64 {noun_length}, i64 {read}, ptr {rest}, i64 {rest_length})"
                ));
                let ret = &self.function.result;
                self.out.emit(format!("ret {} {}", ret.llvm(), ret.zero()));
            }
        }
    }
}
