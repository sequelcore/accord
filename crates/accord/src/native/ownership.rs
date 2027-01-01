//! The ownership verifier: proof, path by path, that a function's
//! reference counts balance, checked before any LLVM is written.
//!
//! For every value that holds a reference to count, on every path through
//! the function: each owned reference is consumed exactly once, by a
//! `release`, an operand the operation consumes, a `return` or a jump's
//! argument; a `retain` makes one more; a borrowed operand, and a value an
//! operation borrows from one of its operands, may be used only while
//! some owned reference to it, or to the value it borrows from, is held.
//! At a `return` no owned reference may be left, and a jump may bind a
//! parameter afresh only once its previous binding is let go; after a stop
//! or a refusal nothing is required. A jump keeps what else is held in scope, as Lean's
//! join points keep their free variables: every predecessor of a block must
//! reach it holding the same references, so a loop back to a block holding
//! one more is caught where it re-enters. Values that hold none are ignored, apart from
//! being defined where they are used.
//!
//! The check walks a block's instructions once each time the block's entry
//! state changes. An entry state can only lose defined values as more of
//! the block's predecessors are seen, so the walk ends after a few rounds
//! over the blocks. A failure is a fault of the compiler, never of the
//! program it compiles, and names the function, the block and the value.

use std::collections::BTreeSet;
use std::fmt;

use super::flow::{
    Block, ENTRY, Function, Gives, Instruction, Operation, Terminator, Use, Value, type_name,
};
use super::ir::Ty;
use super::lower::{self, Op};
use crate::syntax::Program;

/// Only the verifier can seal a counted function. Emission may read it,
/// but changing even a call target requires verifying the new IR.
#[derive(Debug)]
pub(super) struct VerifiedFlow(Function<Op>);

impl VerifiedFlow {
    pub(super) fn check(function: Function<Op>, program: &Program) -> Result<Self, Fault> {
        verify(&function)?;
        lower::origins(&function, program, Op::signature)?;
        Ok(Self(function))
    }

    #[cfg(all(target_arch = "x86_64", any(test, all(windows, target_env = "msvc"))))]
    pub(super) fn into_inner(self) -> Function<Op> {
        self.0
    }
}

impl std::ops::Deref for VerifiedFlow {
    type Target = Function<Op>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// A function whose counts don't balance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Fault {
    pub(crate) function: String,
    pub(crate) block: Block,
    pub(crate) value: Option<Value>,
    pub(crate) kind: FaultKind,
}

/// What went wrong.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FaultKind {
    /// An owned reference is still held at a return, or when a jump binds
    /// its parameter afresh.
    Leak,
    /// The value is consumed when no owned reference to it is left.
    DoubleConsume,
    /// The value is borrowed when no owned reference to it is left.
    UseAfterConsume,
    /// A value borrowed from another, with no reference of its own, is
    /// consumed.
    ConsumesBorrowed,
    /// A borrowed value is used once no reference to the value it borrows
    /// from, named here, is held.
    BorrowOutlivesSource(Value),
    /// Two predecessors reach the block holding different numbers of owned
    /// references to the value: each with the number it holds.
    Mismatch {
        first: (Block, u32),
        second: (Block, u32),
    },
    /// A `retain` or `release` of a value that holds no reference.
    CountsUncounted,
    /// The value is used on a path where it isn't defined.
    Undefined,
    /// The value is defined a second time: by another instruction or
    /// block parameter, or again on a path where it already is.
    DefinedTwice,
    /// A jump's argument or a returned value doesn't have the type its
    /// parameter or the function's result has.
    Retyped { expected: String, found: String },
    /// An operation or a jump is given a different number of values than
    /// it takes.
    Arity { expected: usize, found: usize },
    /// A block that doesn't exist.
    UnknownBlock(Block),
    /// An operation's result borrows from an operand it doesn't have.
    UnknownSource(usize),
    /// An operation's result borrows from the operand at this place, which
    /// the same operation consumes.
    BorrowsConsumed(usize),
    /// An operation's result holds a reference, but borrows from the
    /// operand at this place, which holds none to keep it alive.
    BorrowsUncounted(usize),
    /// An operation's result borrows from the operand at this place, whose
    /// type has no such value where the operation reads.
    BorrowsUnrelated(usize),
    /// A value read out of an operand is given as a new reference.
    OwnsRead,
    /// A branch enters a block that takes parameters.
    BranchIntoParameters(Block),
    /// A branch enters a block that is also entered another way: by the
    /// other side of the branch, another branch, a jump or, for the entry
    /// block, the call. Count insertion lets go where a branch's side
    /// starts, which needs that side to be entered only from the branch.
    BranchIntoShared(Block),
    /// A `retain` on a linear builder value, which cannot be duplicated.
    DuplicatesLinear,
    /// A `release` on a linear builder value, which must be consumed by its
    /// freeze or finish operation instead.
    ReleasesLinear,
    /// An operation borrows a linear builder value instead of consuming it.
    BorrowsLinear,
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "ownership fault in `{}`, {}",
            self.function,
            self.finding()
        )
    }
}

/// What the verifier found, without the function's name: the block, and
/// what went wrong there.
pub(crate) struct Finding<'a>(&'a Fault);

impl Fault {
    pub(crate) fn finding(&self) -> Finding<'_> {
        Finding(self)
    }
}

impl fmt::Display for Finding<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let fault = self.0;
        write!(f, "{}: ", fault.block)?;
        let value = match fault.value {
            Some(value) => value.to_string(),
            None => "a value".to_string(),
        };
        match &fault.kind {
            FaultKind::Leak => write!(f, "{value} is still owned where the block ends"),
            FaultKind::DoubleConsume => {
                write!(f, "{value} is consumed with no owned reference left")
            }
            FaultKind::UseAfterConsume => {
                write!(f, "{value} is used with no owned reference left")
            }
            FaultKind::ConsumesBorrowed => write!(f, "{value} is consumed but only borrowed"),
            FaultKind::BorrowOutlivesSource(source) => {
                write!(f, "{value} is used after {source}, which it borrows from")
            }
            FaultKind::Mismatch { first, second } => write!(
                f,
                "{value} arrives owned {} times from {} and {} times from {}",
                first.1, first.0, second.1, second.0
            ),
            FaultKind::CountsUncounted => write!(f, "{value} is counted but holds no reference"),
            FaultKind::Undefined => write!(f, "{value} isn't defined on this path"),
            FaultKind::DefinedTwice => write!(f, "{value} is defined a second time"),
            FaultKind::Retyped { expected, found } => {
                write!(f, "{value} is a `{found}` taken as a `{expected}`")
            }
            FaultKind::Arity { expected, found } => {
                write!(f, "{expected} values are expected and {found} given")
            }
            FaultKind::UnknownBlock(block) => write!(f, "{block} doesn't exist"),
            FaultKind::UnknownSource(at) => {
                write!(f, "{value} borrows from operand {at}, which isn't there")
            }
            FaultKind::BorrowsConsumed(at) => write!(
                f,
                "{value} borrows from operand {at}, which its operation consumes"
            ),
            FaultKind::BorrowsUncounted(at) => write!(
                f,
                "{value} borrows from operand {at}, which holds no reference"
            ),
            FaultKind::BorrowsUnrelated(at) => write!(
                f,
                "{value} borrows from operand {at}, which doesn't hold it"
            ),
            FaultKind::OwnsRead => {
                write!(f, "{value} is read out of an operand but given as owned")
            }
            FaultKind::BranchIntoParameters(block) => {
                write!(f, "a branch enters {block}, which takes parameters")
            }
            FaultKind::BranchIntoShared(block) => write!(
                f,
                "a branch enters {block}, which is also entered another way"
            ),
            FaultKind::DuplicatesLinear => {
                write!(f, "{value} is linear and cannot be retained")
            }
            FaultKind::ReleasesLinear => {
                write!(f, "{value} is linear and cannot be released")
            }
            FaultKind::BorrowsLinear => {
                write!(f, "{value} is linear and cannot be borrowed")
            }
        }
    }
}

impl std::error::Error for Fault {}

/// What a path holds at a point of the function.
#[derive(Clone, Debug, PartialEq)]
struct State {
    /// Whether each value is defined on every path that reaches here.
    defined: Vec<bool>,
    /// How many owned references to each value are held.
    owned: Vec<u32>,
}

/// A block's entry state, with the predecessor that first gave it: `None`
/// for the function's start.
struct Entry {
    state: State,
    from: Option<Block>,
}

struct Checker<'f, O> {
    function: &'f Function<O>,
    /// The value each borrowed value borrows from.
    sources: Vec<Option<Value>>,
    entries: Vec<Option<Entry>>,
    pending: BTreeSet<usize>,
}

/// Checks that on every path through `function` each owned reference is
/// consumed exactly once and nothing is used once its references are gone.
pub(crate) fn verify<O: Operation>(function: &Function<O>) -> Result<(), Fault> {
    let mut checker = Checker {
        function,
        sources: vec![None; function.values.len()],
        entries: function.blocks.iter().map(|_| None).collect(),
        pending: BTreeSet::new(),
    };
    checker.shape()?;
    let Some(entry) = function.blocks.first() else {
        return Ok(());
    };
    let mut state = State {
        defined: vec![false; function.values.len()],
        owned: vec![0; function.values.len()],
    };
    for &param in &entry.params {
        checker.define(&mut state, ENTRY, param, true)?;
    }
    checker.entries[ENTRY.0] = Some(Entry { state, from: None });
    checker.pending.insert(ENTRY.0);
    while let Some(at) = checker.pending.pop_first() {
        checker.walk(Block(at))?;
    }
    Ok(())
}

impl<O: Operation> Checker<'_, O> {
    fn fault(&self, block: Block, value: Option<Value>, kind: FaultKind) -> Fault {
        Fault {
            function: self.function.name.clone(),
            block,
            value,
            kind,
        }
    }

    /// Checks what doesn't depend on the path: every value and block named
    /// exists, every value is defined once in the whole function, every
    /// operation and jump has the values it takes, each jump's arguments
    /// and the returned value have the types they are taken as, a branch
    /// enters only blocks without parameters that nothing else enters, and
    /// a borrowed result's operand exists, isn't one the operation consumes
    /// and holds a reference if the result does. Records what each borrowed
    /// value borrows from.
    fn shape(&mut self) -> Result<(), Fault> {
        let mut defined = vec![false; self.function.values.len()];
        // How many ways each block is entered, the call counting as one
        // way into the entry block.
        let mut entries = vec![0usize; self.function.blocks.len()];
        if let Some(entry) = entries.get_mut(ENTRY.0) {
            *entry = 1;
        }
        for block in &self.function.blocks {
            let targets = match &block.end {
                Terminator::Jump { target, .. } => vec![*target],
                Terminator::Branch {
                    then, otherwise, ..
                } => vec![*then, *otherwise],
                Terminator::Return(_) | Terminator::Stop(_) | Terminator::Refused { .. } => vec![],
            };
            for to in targets {
                if let Some(count) = entries.get_mut(to.0) {
                    *count += 1;
                }
            }
        }
        for (at, block) in self.function.blocks.iter().enumerate() {
            let here = Block(at);
            for &param in &block.params {
                self.known(here, param)?;
                self.once(&mut defined, here, param)?;
            }
            for instruction in &block.instructions {
                match instruction {
                    Instruction::Define {
                        value,
                        op,
                        operands,
                    } => {
                        self.known(here, *value)?;
                        self.once(&mut defined, here, *value)?;
                        for &operand in operands {
                            self.known(here, operand)?;
                        }
                        let signature = op.signature();
                        self.arity(here, signature.operands.len(), operands.len())?;
                        if let Gives::BorrowedFrom(source) = signature.result {
                            let Some(&from) = operands.get(source) else {
                                let kind = FaultKind::UnknownSource(source);
                                return Err(self.fault(here, Some(*value), kind));
                            };
                            if signature.operands.get(source) == Some(&Use::Consume) {
                                let kind = FaultKind::BorrowsConsumed(source);
                                return Err(self.fault(here, Some(*value), kind));
                            }
                            if self.counted(*value) && !self.counted(from) {
                                let kind = FaultKind::BorrowsUncounted(source);
                                return Err(self.fault(here, Some(*value), kind));
                            }
                            self.sources[value.0] = Some(from);
                        }
                    }
                    Instruction::Retain(value) | Instruction::Release(value) => {
                        self.known(here, *value)?;
                    }
                }
            }
            match &block.end {
                Terminator::Jump { target, args } => {
                    let entered = self.target(here, *target)?;
                    for &arg in args {
                        self.known(here, arg)?;
                    }
                    self.arity(here, entered, args.len())?;
                    let params = &self.function.blocks[target.0].params;
                    for (&arg, &param) in args.iter().zip(params) {
                        let expected = &self.function.values[param.0].ty;
                        self.typed(here, arg, expected)?;
                    }
                }
                Terminator::Branch {
                    condition,
                    then,
                    otherwise,
                } => {
                    self.known(here, *condition)?;
                    for to in [*then, *otherwise] {
                        if self.target(here, to)? > 0 {
                            let kind = FaultKind::BranchIntoParameters(to);
                            return Err(self.fault(here, None, kind));
                        }
                        if entries[to.0] > 1 {
                            let kind = FaultKind::BranchIntoShared(to);
                            return Err(self.fault(here, None, kind));
                        }
                    }
                }
                Terminator::Return(value) => {
                    self.known(here, *value)?;
                    self.typed(here, *value, &self.function.result)?;
                }
                Terminator::Refused { read, .. } => self.known(here, *read)?,
                Terminator::Stop(_) => {}
            }
        }
        Ok(())
    }

    /// Fails if `value` was defined before, anywhere in the function.
    fn once(&self, defined: &mut [bool], block: Block, value: Value) -> Result<(), Fault> {
        if std::mem::replace(&mut defined[value.0], true) {
            Err(self.fault(block, Some(value), FaultKind::DefinedTwice))
        } else {
            Ok(())
        }
    }

    /// Fails unless `value` has type `expected`.
    fn typed(&self, block: Block, value: Value, expected: &Ty) -> Result<(), Fault> {
        let found = &self.function.values[value.0].ty;
        if found == expected {
            return Ok(());
        }
        let kind = FaultKind::Retyped {
            expected: type_name(expected),
            found: type_name(found),
        };
        Err(self.fault(block, Some(value), kind))
    }

    fn known(&self, block: Block, value: Value) -> Result<(), Fault> {
        if value.0 < self.function.values.len() {
            Ok(())
        } else {
            Err(self.fault(block, Some(value), FaultKind::Undefined))
        }
    }

    /// The number of parameters `target` takes, if it exists.
    fn target(&self, block: Block, target: Block) -> Result<usize, Fault> {
        match self.function.blocks.get(target.0) {
            Some(data) => Ok(data.params.len()),
            None => Err(self.fault(block, None, FaultKind::UnknownBlock(target))),
        }
    }

    fn arity(&self, block: Block, expected: usize, found: usize) -> Result<(), Fault> {
        if expected == found {
            Ok(())
        } else {
            let kind = FaultKind::Arity { expected, found };
            Err(self.fault(block, None, kind))
        }
    }

    fn counted(&self, value: Value) -> bool {
        self.function.values[value.0].counted
    }

    fn linear(&self, value: Value) -> bool {
        self.function.values[value.0].ty.linear()
    }

    /// Defines `value` on this path, owned once if `owned` and it holds a
    /// reference.
    fn define(
        &self,
        state: &mut State,
        block: Block,
        value: Value,
        owned: bool,
    ) -> Result<(), Fault> {
        if state.defined[value.0] {
            return Err(self.fault(block, Some(value), FaultKind::DefinedTwice));
        }
        state.defined[value.0] = true;
        state.owned[value.0] = u32::from(owned && self.counted(value));
        Ok(())
    }

    /// The value with no owned reference left that a use of `value` relies
    /// on, or `None` while some owned reference keeps `value` valid.
    fn dead(&self, state: &State, value: Value) -> Option<Value> {
        let mut at = value;
        // Each source is defined before what borrows from it, so the chain
        // is no longer than the function's values.
        for _ in 0..=self.function.values.len() {
            if !self.counted(at) || state.owned[at.0] > 0 {
                return None;
            }
            match self.sources[at.0] {
                Some(source) => at = source,
                None => return Some(at),
            }
        }
        Some(at)
    }

    fn borrow(&self, state: &State, block: Block, value: Value) -> Result<(), Fault> {
        if !state.defined[value.0] {
            return Err(self.fault(block, Some(value), FaultKind::Undefined));
        }
        if self.linear(value) {
            return Err(self.fault(block, Some(value), FaultKind::BorrowsLinear));
        }
        let kind = match self.dead(state, value) {
            None => return Ok(()),
            Some(gone) if gone == value => FaultKind::UseAfterConsume,
            Some(gone) => FaultKind::BorrowOutlivesSource(gone),
        };
        Err(self.fault(block, Some(value), kind))
    }

    fn consume(&self, state: &mut State, block: Block, value: Value) -> Result<(), Fault> {
        if !state.defined[value.0] {
            return Err(self.fault(block, Some(value), FaultKind::Undefined));
        }
        if !self.counted(value) {
            return Ok(());
        }
        if state.owned[value.0] > 0 {
            state.owned[value.0] -= 1;
            return Ok(());
        }
        let kind = match (self.sources[value.0], self.dead(state, value)) {
            (None, _) => FaultKind::DoubleConsume,
            (Some(_), None) => FaultKind::ConsumesBorrowed,
            (Some(_), Some(gone)) => FaultKind::BorrowOutlivesSource(gone),
        };
        Err(self.fault(block, Some(value), kind))
    }

    /// Fails if any owned reference is still held as `block` ends.
    fn settled(&self, state: &State, block: Block) -> Result<(), Fault> {
        match state.owned.iter().position(|&held| held > 0) {
            None => Ok(()),
            Some(at) => Err(self.fault(block, Some(Value(at)), FaultKind::Leak)),
        }
    }

    fn uncounted(&self, block: Block, value: Value) -> Result<(), Fault> {
        if self.counted(value) {
            Ok(())
        } else {
            Err(self.fault(block, Some(value), FaultKind::CountsUncounted))
        }
    }

    /// Runs `block` from its entry state and hands what it leaves to its
    /// successors.
    fn walk(&mut self, block: Block) -> Result<(), Fault> {
        let Some(entry) = &self.entries[block.0] else {
            return Ok(());
        };
        let mut state = entry.state.clone();
        let data = &self.function.blocks[block.0];
        for instruction in &data.instructions {
            match instruction {
                Instruction::Define {
                    value,
                    op,
                    operands,
                } => {
                    let signature = op.signature();
                    let uses = || signature.operands.iter().zip(operands);
                    // Every operand is read before any is let go.
                    for (_, &operand) in uses().filter(|(u, _)| **u == Use::Borrow) {
                        self.borrow(&state, block, operand)?;
                    }
                    for (_, &operand) in uses().filter(|(u, _)| **u == Use::Consume) {
                        self.consume(&mut state, block, operand)?;
                    }
                    let owned = signature.result == Gives::Owned;
                    self.define(&mut state, block, *value, owned)?;
                }
                Instruction::Retain(value) => {
                    self.uncounted(block, *value)?;
                    if self.linear(*value) {
                        return Err(self.fault(block, Some(*value), FaultKind::DuplicatesLinear));
                    }
                    self.borrow(&state, block, *value)?;
                    state.owned[value.0] += 1;
                }
                Instruction::Release(value) => {
                    self.uncounted(block, *value)?;
                    if self.linear(*value) {
                        return Err(self.fault(block, Some(*value), FaultKind::ReleasesLinear));
                    }
                    self.consume(&mut state, block, *value)?;
                }
            }
        }
        match &data.end {
            Terminator::Jump { target, args } => {
                for &arg in args {
                    self.consume(&mut state, block, arg)?;
                }
                // What else is held stays in scope across the jump; the
                // target's entry checks that every predecessor holds it.
                for &param in &self.function.blocks[target.0].params {
                    // A parameter is bound afresh each time its block is
                    // entered, as a loop's are, once its last binding is
                    // let go.
                    if state.owned[param.0] > 0 {
                        return Err(self.fault(block, Some(param), FaultKind::Leak));
                    }
                    state.defined[param.0] = false;
                    self.define(&mut state, block, param, true)?;
                }
                self.enter(*target, block, state)
            }
            Terminator::Branch {
                condition,
                then,
                otherwise,
            } => {
                self.borrow(&state, block, *condition)?;
                self.enter(*then, block, state.clone())?;
                self.enter(*otherwise, block, state)
            }
            Terminator::Return(value) => {
                self.consume(&mut state, block, *value)?;
                self.settled(&state, block)
            }
            Terminator::Refused { read, .. } => self.borrow(&state, block, *read),
            Terminator::Stop(_) => Ok(()),
        }
    }

    /// Merges `state`, reaching `target` from `from`, into its entry state.
    fn enter(&mut self, target: Block, from: Block, state: State) -> Result<(), Fault> {
        let Some(entry) = &mut self.entries[target.0] else {
            self.entries[target.0] = Some(Entry {
                state,
                from: Some(from),
            });
            self.pending.insert(target.0);
            return Ok(());
        };
        let differs = (0..state.owned.len()).find(|&v| entry.state.owned[v] != state.owned[v]);
        if let Some(at) = differs {
            let kind = FaultKind::Mismatch {
                first: (entry.from.unwrap_or(ENTRY), entry.state.owned[at]),
                second: (from, state.owned[at]),
            };
            return Err(self.fault(target, Some(Value(at)), kind));
        }
        let mut changed = false;
        for (known, arriving) in entry.state.defined.iter_mut().zip(&state.defined) {
            if *known && !*arriving {
                *known = false;
                changed = true;
            }
        }
        if changed {
            self.pending.insert(target.0);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Fault, FaultKind, verify};
    use crate::native::flow::testing::{Builder, Op, boolean, int, record, text};
    use crate::native::flow::{Block, ENTRY, Function, Terminator, Value};

    fn rejected(function: &Function<Op>) -> Fault {
        match verify(function) {
            Ok(()) => panic!("accepted:\n{function}"),
            Err(fault) => {
                assert_eq!(fault.function, function.name, "{fault}");
                fault
            }
        }
    }

    fn accepted(function: &Function<Op>) {
        if let Err(fault) = verify(function) {
            panic!("{fault}\n{function}");
        }
    }

    fn branch(b: &mut Builder, condition: Value, then: Block, otherwise: Block) {
        b.end(Terminator::Branch {
            condition,
            then,
            otherwise,
        });
    }

    // Well-formed functions.

    #[test]
    fn a_straight_line_that_consumes_everything_passes() {
        let mut b = Builder::new("greet", text());
        let name = b.param(text());
        let hello = b.op(Op::Text, &[], text());
        let length = b.op(Op::Length, &[name], int());
        let _ = length;
        let joined = b.op(Op::Concat, &[hello, name], text());
        b.end(Terminator::Return(joined));
        accepted(&b.finish());
    }

    #[test]
    fn a_branch_whose_arms_both_consume_passes() {
        let mut b = Builder::new("pick", text());
        let s = b.param(text());
        let c = b.op(Op::Constant, &[], boolean());
        let (yes, _) = b.block(&[]);
        let (no, _) = b.block(&[]);
        let (join, joined) = b.block(&[text()]);
        branch(&mut b, c, yes, no);
        b.at(yes);
        b.end(Terminator::Jump {
            target: join,
            args: vec![s],
        });
        b.at(no);
        b.release(s);
        let other = b.op(Op::Text, &[], text());
        b.end(Terminator::Jump {
            target: join,
            args: vec![other],
        });
        b.at(join);
        b.end(Terminator::Return(joined[0]));
        accepted(&b.finish());
    }

    #[test]
    fn a_loop_through_the_entry_s_parameters_passes() {
        // A self tail call: grow(s, n) = if done then s else grow(s ++ s, n).
        let mut b = Builder::new("grow", text());
        let s = b.param(text());
        let n = b.param(int());
        let done = b.op(Op::Constant, &[], boolean());
        let (exit, _) = b.block(&[]);
        let (again, _) = b.block(&[]);
        branch(&mut b, done, exit, again);
        b.at(exit);
        b.end(Terminator::Return(s));
        b.at(again);
        b.retain(s);
        let doubled = b.op(Op::Concat, &[s, s], text());
        b.end(Terminator::Jump {
            target: ENTRY,
            args: vec![doubled, n],
        });
        accepted(&b.finish());
    }

    #[test]
    fn a_borrowed_field_retained_into_an_owned_result_passes() {
        let mut b = Builder::new("name_of", text());
        let r = b.param(record());
        let field = b.op(Op::Field(0), &[r], text());
        b.retain(field);
        b.release(r);
        b.end(Terminator::Return(field));
        accepted(&b.finish());
    }

    #[test]
    fn a_stop_may_hold_references() {
        let mut b = Builder::new("fail", text());
        let s = b.param(text());
        let t = b.op(Op::Text, &[], text());
        let _ = (s, t);
        b.end(Terminator::Stop("`xs[k]` is out of range".to_string()));
        accepted(&b.finish());
    }

    #[test]
    fn values_that_hold_no_reference_are_ignored() {
        let mut b = Builder::new("count", int());
        let n = b.param(int());
        let m = b.op(Op::Constant, &[], int());
        let _ = m;
        b.end(Terminator::Return(n));
        accepted(&b.finish());
    }

    // Planted faults.

    #[test]
    fn a_missing_release_leaks_at_the_return() {
        let mut b = Builder::new("forget", int());
        let s = b.param(text());
        let length = b.op(Op::Length, &[s], int());
        b.end(Terminator::Return(length));
        let fault = rejected(&b.finish());
        assert_eq!(
            (fault.block, fault.value, fault.kind),
            (ENTRY, Some(s), FaultKind::Leak)
        );
    }

    #[test]
    fn a_double_release_is_a_double_consume() {
        let mut b = Builder::new("twice", int());
        let s = b.param(text());
        b.release(s);
        b.release(s);
        let zero = b.op(Op::Constant, &[], int());
        b.end(Terminator::Return(zero));
        let fault = rejected(&b.finish());
        assert_eq!(
            (fault.block, fault.value, fault.kind),
            (ENTRY, Some(s), FaultKind::DoubleConsume)
        );
    }

    #[test]
    fn a_borrow_after_a_consume_is_a_use_after_consume() {
        let mut b = Builder::new("late", int());
        let s = b.param(text());
        let t = b.param(text());
        let joined = b.op(Op::Concat, &[s, t], text());
        let length = b.op(Op::Length, &[s], int());
        b.release(joined);
        b.end(Terminator::Return(length));
        let fault = rejected(&b.finish());
        assert_eq!(
            (fault.block, fault.value, fault.kind),
            (ENTRY, Some(s), FaultKind::UseAfterConsume)
        );
    }

    #[test]
    fn a_value_consumed_on_only_one_branch_leaks_on_the_other() {
        let mut b = Builder::new("half", int());
        let s = b.param(text());
        let c = b.op(Op::Constant, &[], boolean());
        let (yes, _) = b.block(&[]);
        let (no, _) = b.block(&[]);
        branch(&mut b, c, yes, no);
        b.at(yes);
        b.release(s);
        let one = b.op(Op::Constant, &[], int());
        b.end(Terminator::Return(one));
        b.at(no);
        let two = b.op(Op::Constant, &[], int());
        b.end(Terminator::Return(two));
        let fault = rejected(&b.finish());
        assert_eq!(
            (fault.block, fault.value, fault.kind),
            (no, Some(s), FaultKind::Leak)
        );
    }

    #[test]
    fn a_borrowed_field_used_after_its_record_goes_outlives_it() {
        let mut b = Builder::new("dangle", int());
        let r = b.param(record());
        let field = b.op(Op::Field(0), &[r], text());
        b.release(r);
        let length = b.op(Op::Length, &[field], int());
        b.end(Terminator::Return(length));
        let fault = rejected(&b.finish());
        assert_eq!(
            (fault.block, fault.value, fault.kind),
            (ENTRY, Some(field), FaultKind::BorrowOutlivesSource(r))
        );
    }

    #[test]
    fn predecessors_arriving_with_different_ownership_are_rejected() {
        let mut b = Builder::new("merge", int());
        let s = b.param(text());
        let c = b.op(Op::Constant, &[], boolean());
        let (yes, _) = b.block(&[]);
        let (no, _) = b.block(&[]);
        let (join, _) = b.block(&[]);
        branch(&mut b, c, yes, no);
        b.at(yes);
        b.release(s);
        b.end(Terminator::Jump {
            target: join,
            args: vec![],
        });
        b.at(no);
        b.end(Terminator::Jump {
            target: join,
            args: vec![],
        });
        b.at(join);
        let zero = b.op(Op::Constant, &[], int());
        b.end(Terminator::Return(zero));
        let fault = rejected(&b.finish());
        assert_eq!(
            (fault.block, fault.value, fault.kind),
            (
                join,
                Some(s),
                FaultKind::Mismatch {
                    first: (yes, 0),
                    second: (no, 1),
                }
            )
        );
    }

    #[test]
    fn consuming_a_borrowed_value_is_rejected() {
        let mut b = Builder::new("steal", text());
        let r = b.param(record());
        let field = b.op(Op::Field(0), &[r], text());
        b.release(r);
        let _ = field;
        b.end(Terminator::Return(field));
        let fault = rejected(&b.finish());
        assert_eq!(fault.value, Some(field));
        assert_eq!(fault.kind, FaultKind::BorrowOutlivesSource(r));

        let mut b = Builder::new("steal", text());
        let r = b.param(record());
        let field = b.op(Op::Field(0), &[r], text());
        b.end(Terminator::Return(field));
        let fault = rejected(&b.finish());
        assert_eq!(fault.value, Some(field));
        assert_eq!(fault.kind, FaultKind::ConsumesBorrowed);
    }

    #[test]
    fn a_leak_around_a_loop_is_a_mismatch_at_its_head() {
        let mut b = Builder::new("spin", int());
        let n = b.param(int());
        let (head, _) = b.block(&[]);
        let (again, _) = b.block(&[]);
        let (exit, _) = b.block(&[]);
        b.end(Terminator::Jump {
            target: head,
            args: vec![],
        });
        b.at(head);
        let _ = b.op(Op::Text, &[], text());
        let c = b.op(Op::Constant, &[], boolean());
        branch(&mut b, c, again, exit);
        b.at(again);
        b.end(Terminator::Jump {
            target: head,
            args: vec![],
        });
        b.at(exit);
        b.end(Terminator::Stop("stop".to_string()));
        let fault = rejected(&b.finish());
        assert_eq!(fault.block, head);
        assert!(matches!(fault.kind, FaultKind::Mismatch { .. }), "{fault}");
        let _ = n;
    }

    #[test]
    fn a_value_defined_on_one_arm_is_undefined_after_the_join() {
        let mut b = Builder::new("arm", int());
        let c = b.op(Op::Constant, &[], boolean());
        let (yes, _) = b.block(&[]);
        let (no, _) = b.block(&[]);
        let (join, _) = b.block(&[]);
        branch(&mut b, c, yes, no);
        b.at(yes);
        let n = b.op(Op::Constant, &[], int());
        b.end(Terminator::Jump {
            target: join,
            args: vec![],
        });
        b.at(no);
        b.end(Terminator::Jump {
            target: join,
            args: vec![],
        });
        b.at(join);
        b.end(Terminator::Return(n));
        let fault = rejected(&b.finish());
        assert_eq!(
            (fault.block, fault.value, fault.kind),
            (join, Some(n), FaultKind::Undefined)
        );
    }

    #[test]
    fn counting_a_value_that_holds_no_reference_is_rejected() {
        let mut b = Builder::new("odd", int());
        let n = b.param(int());
        b.retain(n);
        b.end(Terminator::Return(n));
        let fault = rejected(&b.finish());
        assert_eq!(
            (fault.value, fault.kind),
            (Some(n), FaultKind::CountsUncounted)
        );
    }

    #[test]
    fn malformed_functions_are_rejected() {
        // A value used where it isn't defined.
        let mut b = Builder::new("early", int());
        let c = b.op(Op::Constant, &[], boolean());
        let (yes, _) = b.block(&[]);
        let (no, _) = b.block(&[]);
        branch(&mut b, c, yes, no);
        b.at(yes);
        let n = b.op(Op::Constant, &[], int());
        b.end(Terminator::Return(n));
        b.at(no);
        b.end(Terminator::Return(n));
        let fault = rejected(&b.finish());
        assert_eq!((fault.block, fault.value), (no, Some(n)));
        assert_eq!(fault.kind, FaultKind::Undefined);

        // A jump with the wrong number of arguments.
        let mut b = Builder::new("short", int());
        let (next, _) = b.block(&[int()]);
        b.end(Terminator::Jump {
            target: next,
            args: vec![],
        });
        b.at(next);
        b.end(Terminator::Stop("stop".to_string()));
        let fault = rejected(&b.finish());
        assert_eq!(
            fault.kind,
            FaultKind::Arity {
                expected: 1,
                found: 0
            }
        );

        // A jump to a block that doesn't exist.
        let mut b = Builder::new("nowhere", int());
        b.end(Terminator::Jump {
            target: Block(7),
            args: vec![],
        });
        let fault = rejected(&b.finish());
        assert_eq!(fault.kind, FaultKind::UnknownBlock(Block(7)));
    }

    #[test]
    fn a_value_that_is_also_another_block_s_parameter_is_rejected() {
        // `b1` rebinds the entry's record, so the field it reads would
        // point into the record already let go.
        let mut b = Builder::new("alias", int());
        let r = b.param(record());
        let other = b.param(record());
        let field = b.op(Op::Field(0), &[r], text());
        b.release(r);
        let (next, _) = b.block(&[record()]);
        b.end(Terminator::Jump {
            target: next,
            args: vec![other],
        });
        b.at(next);
        let length = b.op(Op::Length, &[field], int());
        b.release(r);
        b.end(Terminator::Return(length));
        let mut function = b.finish();
        function.blocks[next.0].params = vec![r];
        let fault = rejected(&function);
        assert_eq!(
            (fault.block, fault.value, fault.kind),
            (next, Some(r), FaultKind::DefinedTwice)
        );
    }

    #[test]
    fn a_value_defined_on_each_side_of_a_branch_is_rejected() {
        // Each path defines `n` once, but the function defines it twice.
        let mut b = Builder::new("both", text());
        let c = b.op(Op::Constant, &[], boolean());
        let (yes, _) = b.block(&[]);
        let (no, _) = b.block(&[]);
        let (join, _) = b.block(&[]);
        branch(&mut b, c, yes, no);
        b.at(yes);
        let n = b.op(Op::Text, &[], text());
        b.end(Terminator::Jump {
            target: join,
            args: vec![],
        });
        b.at(no);
        let m = b.op(Op::Text, &[], text());
        b.end(Terminator::Jump {
            target: join,
            args: vec![],
        });
        b.at(join);
        b.end(Terminator::Return(n));
        let mut function = b.finish();
        if let crate::native::flow::Instruction::Define { value, .. } =
            &mut function.blocks[no.0].instructions[0]
        {
            *value = n;
        }
        let _ = m;
        let fault = rejected(&function);
        assert_eq!(
            (fault.block, fault.value, fault.kind),
            (no, Some(n), FaultKind::DefinedTwice)
        );
    }

    #[test]
    fn a_parameter_named_twice_in_one_block_is_rejected() {
        let mut b = Builder::new("pair", int());
        let s = b.param(text());
        let (next, params) = b.block(&[text(), text()]);
        b.end(Terminator::Jump {
            target: next,
            args: vec![s, s],
        });
        b.at(next);
        b.release(params[0]);
        let zero = b.op(Op::Constant, &[], int());
        b.end(Terminator::Return(zero));
        let mut function = b.finish();
        function.blocks[next.0].params = vec![params[0], params[0]];
        let fault = rejected(&function);
        assert_eq!(
            (fault.block, fault.value, fault.kind),
            (next, Some(params[0]), FaultKind::DefinedTwice)
        );
    }

    #[test]
    fn a_counted_value_taken_as_one_that_isn_t_is_rejected() {
        let mut b = Builder::new("hide", int());
        let t = b.op(Op::Text, &[], text());
        let (next, params) = b.block(&[int()]);
        b.end(Terminator::Jump {
            target: next,
            args: vec![t],
        });
        b.at(next);
        b.end(Terminator::Return(params[0]));
        let fault = rejected(&b.finish());
        let kind = FaultKind::Retyped {
            expected: "i64".to_string(),
            found: "Text".to_string(),
        };
        assert_eq!(
            (fault.block, fault.value, fault.kind),
            (ENTRY, Some(t), kind)
        );

        let mut b = Builder::new("hide", int());
        let t = b.op(Op::Text, &[], text());
        b.end(Terminator::Return(t));
        let fault = rejected(&b.finish());
        assert!(matches!(fault.kind, FaultKind::Retyped { .. }), "{fault}");
    }

    #[test]
    fn a_value_held_across_a_join_stays_in_scope() {
        let mut b = Builder::new("around", int());
        let s = b.param(text());
        let c = b.op(Op::Constant, &[], boolean());
        let (yes, _) = b.block(&[]);
        let (no, _) = b.block(&[]);
        let (join, joined) = b.block(&[int()]);
        branch(&mut b, c, yes, no);
        for side in [yes, no] {
            b.at(side);
            let n = b.op(Op::Constant, &[], int());
            b.end(Terminator::Jump {
                target: join,
                args: vec![n],
            });
        }
        b.at(join);
        let length = b.op(Op::Length, &[s], int());
        let _ = (length, joined);
        b.release(s);
        b.end(Terminator::Return(length));
        accepted(&b.finish());
    }

    #[test]
    fn a_back_edge_holding_one_more_reference_is_a_mismatch() {
        let mut b = Builder::new("gather", int());
        let n = b.param(int());
        let (head, _) = b.block(&[]);
        let (again, _) = b.block(&[]);
        let (exit, _) = b.block(&[]);
        b.end(Terminator::Jump {
            target: head,
            args: vec![],
        });
        b.at(head);
        let t = b.op(Op::Text, &[], text());
        let c = b.op(Op::Constant, &[], boolean());
        branch(&mut b, c, again, exit);
        b.at(again);
        b.end(Terminator::Jump {
            target: head,
            args: vec![],
        });
        b.at(exit);
        b.release(t);
        b.end(Terminator::Return(n));
        let fault = rejected(&b.finish());
        assert_eq!(fault.block, head);
        assert!(matches!(fault.kind, FaultKind::Mismatch { .. }), "{fault}");
    }

    #[test]
    fn a_parameter_bound_again_while_still_owned_leaks() {
        let mut b = Builder::new("rebind", text());
        let s = b.param(text());
        let (head, params) = b.block(&[text()]);
        let p = params[0];
        b.end(Terminator::Jump {
            target: head,
            args: vec![s],
        });
        b.at(head);
        let c = b.op(Op::Constant, &[], boolean());
        let (again, _) = b.block(&[]);
        let (exit, _) = b.block(&[]);
        branch(&mut b, c, again, exit);
        b.at(again);
        let fresh = b.op(Op::Text, &[], text());
        b.end(Terminator::Jump {
            target: head,
            args: vec![fresh],
        });
        b.at(exit);
        b.end(Terminator::Return(p));
        let fault = rejected(&b.finish());
        assert_eq!(
            (fault.block, fault.value, fault.kind),
            (again, Some(p), FaultKind::Leak)
        );
    }

    #[test]
    fn a_value_two_instructions_define_is_rejected() {
        let mut b = Builder::new("again", int());
        let n = b.op(Op::Constant, &[], int());
        b.end(Terminator::Return(n));
        let mut function = b.finish();
        let first = function.blocks[0].instructions[0].clone();
        function.blocks[0].instructions.push(first);
        let fault = rejected(&function);
        assert_eq!(
            (fault.block, fault.value, fault.kind),
            (ENTRY, Some(n), FaultKind::DefinedTwice)
        );
    }

    #[test]
    fn a_result_borrowed_from_an_operand_its_operation_consumes_is_rejected() {
        let mut b = Builder::new("swallow", text());
        let r = b.param(record());
        let t = b.param(text());
        let kept = b.op(Op::Swallow, &[r, t], text());
        b.release(r);
        b.end(Terminator::Return(kept));
        let fault = rejected(&b.finish());
        assert_eq!(
            (fault.block, fault.value, fault.kind),
            (ENTRY, Some(kept), FaultKind::BorrowsConsumed(1))
        );
    }

    #[test]
    fn a_counted_result_borrowed_from_an_uncounted_value_is_rejected() {
        // Nothing about the integer keeps the text alive, whatever is done
        // with the record that holds it.
        let mut b = Builder::new("adrift", int());
        let r = b.param(record());
        let n = b.param(int());
        let field = b.op(Op::Field(0), &[n], text());
        b.release(r);
        let length = b.op(Op::Length, &[field], int());
        b.end(Terminator::Return(length));
        let fault = rejected(&b.finish());
        assert_eq!(
            (fault.block, fault.value, fault.kind),
            (ENTRY, Some(field), FaultKind::BorrowsUncounted(0))
        );
    }

    #[test]
    fn an_uncounted_result_may_borrow_from_any_value() {
        // An integer is copied out as it is read: it needs no source.
        let mut b = Builder::new("copied", int());
        let r = b.param(record());
        let n = b.param(int());
        let field = b.op(Op::Field(1), &[r], int());
        let same = b.op(Op::Field(0), &[n], int());
        b.release(r);
        let _ = same;
        b.end(Terminator::Return(field));
        accepted(&b.finish());
    }

    #[test]
    fn a_borrow_through_a_borrow_ends_with_the_outermost_value() {
        // A text in a record in a record: only the outer one is owned.
        let nested = |early: bool| {
            let mut b = Builder::new("nested", int());
            let outer = b.param(record());
            let within = b.op(Op::Field(0), &[outer], record());
            let name = b.op(Op::Field(0), &[within], text());
            if early {
                b.release(outer);
            }
            let length = b.op(Op::Length, &[name], int());
            if !early {
                b.release(outer);
            }
            b.end(Terminator::Return(length));
            (b.finish(), outer, name)
        };
        accepted(&nested(false).0);
        let (function, outer, name) = nested(true);
        let fault = rejected(&function);
        assert_eq!(
            (fault.block, fault.value, fault.kind),
            (ENTRY, Some(name), FaultKind::BorrowOutlivesSource(outer))
        );
    }

    #[test]
    fn a_reference_to_the_borrowed_value_outlives_its_source() {
        // The middle record is retained, so its text stays valid.
        let mut b = Builder::new("kept", int());
        let outer = b.param(record());
        let within = b.op(Op::Field(0), &[outer], record());
        let name = b.op(Op::Field(0), &[within], text());
        b.retain(within);
        b.release(outer);
        let length = b.op(Op::Length, &[name], int());
        b.release(within);
        b.end(Terminator::Return(length));
        accepted(&b.finish());
    }

    #[test]
    fn a_branch_into_a_block_a_jump_also_enters_is_rejected() {
        let mut b = Builder::new("merge", int());
        let c = b.op(Op::Constant, &[], boolean());
        let (yes, _) = b.block(&[]);
        let (no, _) = b.block(&[]);
        branch(&mut b, c, yes, no);
        b.at(no);
        b.end(Terminator::Jump {
            target: yes,
            args: vec![],
        });
        b.at(yes);
        let n = b.op(Op::Constant, &[], int());
        b.end(Terminator::Return(n));
        let fault = rejected(&b.finish());
        assert_eq!(
            (fault.block, fault.value, fault.kind),
            (ENTRY, None, FaultKind::BranchIntoShared(yes))
        );
    }

    #[test]
    fn two_branches_into_one_block_are_rejected() {
        let mut b = Builder::new("fail", int());
        let c = b.op(Op::Constant, &[], boolean());
        let (next, _) = b.block(&[]);
        let (stop, _) = b.block(&[]);
        let (done, _) = b.block(&[]);
        branch(&mut b, c, next, stop);
        b.at(next);
        branch(&mut b, c, done, stop);
        b.at(stop);
        b.end(Terminator::Stop("out of range".to_string()));
        b.at(done);
        let n = b.op(Op::Constant, &[], int());
        b.end(Terminator::Return(n));
        let fault = rejected(&b.finish());
        assert_eq!(
            (fault.block, fault.value, fault.kind),
            (ENTRY, None, FaultKind::BranchIntoShared(stop))
        );
    }

    /// A small linear congruential generator: the property test needs
    /// repeatable draws, not good ones.
    struct Draws(u64);

    impl Draws {
        fn below(&mut self, n: usize) -> usize {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            usize::try_from(self.0 >> 33).expect("31 bits fit") % n
        }
    }

    /// A random straight-line function whose counts balance by
    /// construction: it tracks how many owned references it holds to each
    /// `Text` and counts one more before each use that consumes one.
    fn balanced(seed: u64) -> Function<Op> {
        let mut draws = Draws(seed);
        let mut b = Builder::new("random", text());
        let r = b.param(record());
        let field = b.op(Op::Field(0), &[r], text());
        let mut held: Vec<(Value, u32)> = vec![(b.param(text()), 1)];
        for _ in 0..24 {
            let live: Vec<usize> = (0..held.len()).filter(|&i| held[i].1 > 0).collect();
            match (draws.below(6), live.is_empty()) {
                (0, _) | (_, true) => held.push((b.op(Op::Text, &[], text()), 1)),
                (1, false) => {
                    let i = live[draws.below(live.len())];
                    b.retain(held[i].0);
                    held[i].1 += 1;
                }
                (2, false) => {
                    let i = live[draws.below(live.len())];
                    let _ = b.op(Op::Length, &[held[i].0], int());
                }
                (3, false) => {
                    let _ = b.op(Op::Length, &[field], int());
                }
                (4, false) => {
                    let i = live[draws.below(live.len())];
                    let j = live[draws.below(live.len())];
                    // Taking one value twice needs two references.
                    if i == j && held[i].1 < 2 {
                        b.retain(held[i].0);
                        held[i].1 += 1;
                    }
                    held[i].1 -= 1;
                    held[j].1 -= 1;
                    let op = if draws.below(2) == 0 {
                        Op::Concat
                    } else {
                        Op::Call("join")
                    };
                    held.push((b.op(op, &[held[i].0, held[j].0], text()), 1));
                }
                _ => {
                    let i = live[draws.below(live.len())];
                    b.release(held[i].0);
                    held[i].1 -= 1;
                }
            }
        }
        b.release(r);
        let result = b.op(Op::Text, &[], text());
        for (value, count) in held {
            for _ in 0..count {
                b.release(value);
            }
        }
        b.end(Terminator::Return(result));
        b.finish()
    }

    #[test]
    fn balanced_functions_pass_and_lose_balance_without_any_one_count() {
        use crate::native::flow::Instruction;
        for seed in 0..200 {
            let function = balanced(seed);
            accepted(&function);
            let counts = function.blocks[0]
                .instructions
                .iter()
                .enumerate()
                .filter(|(_, i)| matches!(i, Instruction::Retain(_) | Instruction::Release(_)));
            for (at, _) in counts {
                let mut broken = function.clone();
                broken.blocks[0].instructions.remove(at);
                let _ = rejected(&broken);
            }
        }
    }

    #[test]
    fn faults_name_the_function_the_block_and_the_value() {
        let fault = Fault {
            function: "forget".to_string(),
            block: Block(2),
            value: Some(Value(3)),
            kind: FaultKind::Leak,
        };
        assert_eq!(
            fault.to_string(),
            "ownership fault in `forget`, b2: %3 is still owned where the block ends"
        );
    }

    fn linear_builder() -> crate::native::flow::ValueInfo {
        crate::native::flow::ValueInfo {
            ty: super::Ty::VecBuilder(Box::new(super::Ty::Text)),
            counted: true,
        }
    }

    fn text_list() -> crate::native::flow::ValueInfo {
        crate::native::flow::ValueInfo {
            ty: super::Ty::List(Box::new(super::Ty::Text)),
            counted: true,
        }
    }

    #[test]
    fn linear_builders_pass_when_threaded_and_frozen() {
        let mut b = Builder::new("build", text_list());
        let x = b.param(text());
        let buf = b.op(Op::NewBuilder, &[], linear_builder());
        let buf = b.op(Op::PushBuilder, &[buf, x], linear_builder());
        let list = b.op(Op::FreezeBuilder, &[buf], text_list());
        b.end(Terminator::Return(list));
        accepted(&b.finish());
    }

    #[test]
    fn linear_builders_reject_retain_release_borrow_and_leak() {
        // Retain linear builder -> DuplicatesLinear
        let mut b = Builder::new("dup_linear", text_list());
        let buf = b.op(Op::NewBuilder, &[], linear_builder());
        b.retain(buf);
        let list = b.op(Op::FreezeBuilder, &[buf], text_list());
        b.end(Terminator::Return(list));
        assert_eq!(rejected(&b.finish()).kind, FaultKind::DuplicatesLinear);

        // Release linear builder -> ReleasesLinear
        let mut b = Builder::new("rel_linear", int());
        let buf = b.op(Op::NewBuilder, &[], linear_builder());
        b.release(buf);
        let zero = b.op(Op::Constant, &[], int());
        b.end(Terminator::Return(zero));
        assert_eq!(rejected(&b.finish()).kind, FaultKind::ReleasesLinear);

        // Borrow linear builder -> BorrowsLinear
        let mut b = Builder::new("borrow_linear", text_list());
        let buf = b.op(Op::NewBuilder, &[], linear_builder());
        let _len = b.op(Op::Length, &[buf], int());
        let list = b.op(Op::FreezeBuilder, &[buf], text_list());
        b.end(Terminator::Return(list));
        assert_eq!(rejected(&b.finish()).kind, FaultKind::BorrowsLinear);

        // Leak linear builder -> Leak
        let mut b = Builder::new("leak_linear", int());
        let _buf = b.op(Op::NewBuilder, &[], linear_builder());
        let zero = b.op(Op::Constant, &[], int());
        b.end(Terminator::Return(zero));
        assert_eq!(rejected(&b.finish()).kind, FaultKind::Leak);
    }
}
