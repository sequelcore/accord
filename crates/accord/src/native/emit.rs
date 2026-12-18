//! LLVM IR written from a lowered function ([`super::lower`]) whose counts
//! the verifier has accepted: a translation that decides nothing about
//! memory. The function keeps the symbol, the signature, the runtime calls,
//! the stop messages and the counting of calls inside one another that the
//! existing emitter ([`super::ir::Module`]) gives it, so functions either one
//! writes call each other.
//!
//! Each value is an SSA value, a constant written where it is used, and
//! each block a label whose parameters are phi nodes. The entry block's
//! parameters take the function's arguments from LLVM's own entry block,
//! which no jump can enter. Checked arithmetic and calls write their own
//! check, which stops the run through `accord_stop`, in the middle of their
//! block.

use super::flow::{Block, Function, Instruction, Terminator, Value};
use super::ir::{Code, Helper, Lines, Module, Unsupported};
use super::lower::Op;
use crate::syntax::{Arith, MAX_DEPTH, Width};

/// The LLVM definition of `function`, the lowered form of `code`.
pub(crate) fn define(
    module: &mut Module,
    code: Code,
    function: &Function<Op>,
) -> Result<String, Unsupported> {
    // Constants are written where they are used, which may come before
    // the block that defines them in the text.
    let mut constants = vec![None; function.values.len()];
    for block in &function.blocks {
        for instruction in &block.instructions {
            if let Instruction::Define {
                value,
                op: Op::Constant(constant),
                ..
            } = instruction
            {
                constants[value.0] = Some(constant.clone());
            }
        }
    }
    let mut writer = Writer {
        function,
        out: Lines::new(),
        constants,
        label: String::new(),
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
    let params: Vec<String> = function.blocks[0]
        .params
        .iter()
        .enumerate()
        .map(|(at, p)| format!("{} %arg.{at}", function.values[p.0].ty.llvm()))
        .collect();
    let mut out = format!(
        "; {}\ndefine internal {} {}({}) {{\nentry:\n  br label %{}\n",
        function.name.replace('\n', " "),
        function.result.llvm(),
        code.symbol(),
        params.join(", "),
        label(Block(0)),
    );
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
    function: &'f Function<Op>,
    out: Lines,
    /// The constant each value defined by [`Op::Constant`] is.
    constants: Vec<Option<String>>,
    /// The label the next line lands in.
    label: String,
}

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
    ) -> Result<(), Unsupported> {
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
            } => {
                let signed = if *width == Width::U8 { "u" } else { "s" };
                let op = match arith {
                    Arith::Add => "add",
                    Arith::Sub => "sub",
                    Arith::Mul => "mul",
                    Arith::Div => unreachable!("lowering declines division"),
                };
                let t = self.llvm(operands[0]);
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
        }
    }
}
