//! Reference counts written into a function that has none, as Lean's
//! `ExplicitRC` pass writes them: from a liveness analysis, a `release`
//! where a value is no longer needed and a `retain` where an operation
//! consumes a value that is still needed after it. The ownership verifier
//! ([`super::ownership`]) then checks the result.
//!
//! A value an operation borrows from another has no reference of its own:
//! a use of it keeps alive the owned value it borrows from, directly or
//! through other borrowed values, and each use that consumes it is given a
//! reference of its own first. Values that hold no reference to count are
//! left alone.
//!
//! An owned value is let go at the first point it is dead: right after the
//! instruction that last uses it, or that defines it if nothing does; at
//! the start of a block whose parameter nothing uses; and at the start of
//! a block a branch enters, for what is needed on the other side of the
//! branch only.
//!
//! A value still needed after a jump is held across it: a join keeps in
//! scope what was defined before the branch that leads to it, and takes as
//! parameters only what its predecessors make.
//!
//! The function must contain no `retain` or `release`, and a block a
//! branch enters must have no other predecessor. Lowering writes functions
//! of this shape. The verifier rejects one that isn't, naming the block.

use std::collections::{BTreeMap, BTreeSet};

use super::flow::{Block, Function, Gives, Instruction, Operation, Terminator, Use, Value};

type Live = BTreeSet<Value>;

/// What the pass knows of a function's values.
struct Facts {
    counted: Vec<bool>,
    /// The value each borrowed value borrows from.
    sources: Vec<Option<Value>>,
}

impl Facts {
    fn of<O: Operation>(function: &Function<O>) -> Facts {
        let mut sources = vec![None; function.values.len()];
        for block in &function.blocks {
            for instruction in &block.instructions {
                if let Instruction::Define {
                    value,
                    op,
                    operands,
                } = instruction
                    && let Gives::BorrowedFrom(at) = op.signature().result
                {
                    sources[value.0] = operands.get(at).copied();
                }
            }
        }
        Facts {
            counted: function
                .values
                .iter()
                .map(|v| v.counted && !v.ty.linear())
                .collect(),
            sources,
        }
    }

    /// Whether `value` holds a reference of its own to count.
    fn owned(&self, value: Value) -> bool {
        self.counted[value.0] && self.sources[value.0].is_none()
    }

    /// The owned value a use of `value` keeps alive: itself if it is owned,
    /// the one it borrows from, through any number of borrowed values, if
    /// it isn't; `None` when no reference is involved.
    fn anchor(&self, value: Value) -> Option<Value> {
        let mut at = value;
        // Each source is defined before what borrows from it, so the chain
        // is no longer than the function's values.
        for _ in 0..=self.counted.len() {
            if !self.counted[at.0] {
                return None;
            }
            match self.sources[at.0] {
                None => return Some(at),
                Some(source) => at = source,
            }
        }
        None
    }

    fn anchors(&self, values: &[Value]) -> Live {
        values.iter().filter_map(|&v| self.anchor(v)).collect()
    }

    /// How many times each counted value is consumed by one instruction or
    /// terminator that consumes `values`.
    fn consumed(&self, values: impl IntoIterator<Item = Value>) -> BTreeMap<Value, usize> {
        let mut counts = BTreeMap::new();
        for value in values {
            if self.counted[value.0] {
                *counts.entry(value).or_insert(0) += 1;
            }
        }
        counts
    }

    /// The retains that let an instruction consume `consumed` while `after`
    /// is still needed: one for each consume of a borrowed value, and for
    /// an owned value one for each consume beyond the first, and one more
    /// if it is needed after.
    fn retains(
        &self,
        consumed: &BTreeMap<Value, usize>,
        after: &Live,
        out: &mut Vec<Instruction<impl Operation>>,
    ) {
        for (&value, &times) in consumed {
            let retains = if self.owned(value) {
                times - 1 + usize::from(after.contains(&value))
            } else {
                times
            };
            out.extend((0..retains).map(|_| Instruction::Retain(value)));
        }
    }

    /// The releases of what `uses`, with `defined` if it is owned, leaves
    /// dead once `after` is all that is needed, apart from what was
    /// consumed.
    fn releases<O: Operation>(
        &self,
        uses: Live,
        defined: Option<Value>,
        after: &Live,
        consumed: &BTreeMap<Value, usize>,
        out: &mut Vec<Instruction<O>>,
    ) {
        let mut dying = uses;
        dying.extend(defined.filter(|&v| self.owned(v)));
        for value in dying {
            let taken = self.owned(value) && consumed.contains_key(&value);
            if !after.contains(&value) && !taken {
                out.push(Instruction::Release(value));
            }
        }
    }
}

/// Uses of an operation's operands that consume them, in order.
fn consumes(signature: &[Use], operands: &[Value]) -> Vec<Value> {
    signature
        .iter()
        .zip(operands)
        .filter(|(u, _)| **u == Use::Consume)
        .map(|(_, &v)| v)
        .collect()
}

/// `function` with its reference counts written in.
pub(crate) fn insert<O: Operation>(mut function: Function<O>) -> Function<O> {
    let facts = Facts::of(&function);
    let live_in = live_in(&function, &facts);
    // What a branch holds that only the other side needs, let go where
    // each side starts.
    let mut on_entry: Vec<Live> = vec![Live::new(); function.blocks.len()];
    for at in 0..function.blocks.len() {
        if let Terminator::Branch {
            then, otherwise, ..
        } = &function.blocks[at].end
        {
            let held = before_end(&function, &facts, &live_in, Block(at));
            for to in [*then, *otherwise] {
                on_entry[to.0].extend(held.difference(&live_in[to.0]));
            }
        }
    }
    // What each block needs just before it ends, and after.
    let ends: Vec<(Live, Live)> = (0..function.blocks.len())
        .map(|at| {
            (
                before_end(&function, &facts, &live_in, Block(at)),
                after_end(&function, &live_in, Block(at)),
            )
        })
        .collect();
    let blocks = function.blocks.iter_mut().zip(on_entry).zip(ends);
    for ((block, on_entry), (end, after_end)) in blocks {
        let instructions = std::mem::take(&mut block.instructions);
        // What is needed after each instruction, from the last back.
        let mut after = vec![Live::new(); instructions.len()];
        let mut live = end;
        for (k, instruction) in instructions.iter().enumerate().rev() {
            after[k] = live.clone();
            if let Instruction::Define {
                value, operands, ..
            } = instruction
            {
                live.remove(value);
                live.extend(facts.anchors(operands));
            }
        }
        let mut out = Vec::new();
        for &value in &on_entry {
            out.push(Instruction::Release(value));
        }
        for &param in &block.params {
            if facts.owned(param) && !live.contains(&param) {
                out.push(Instruction::Release(param));
            }
        }
        for (instruction, after) in instructions.into_iter().zip(&after) {
            debug_assert!(
                matches!(instruction, Instruction::Define { .. }),
                "the pass starts from a function with no counts"
            );
            let Instruction::Define {
                value,
                op,
                operands,
            } = instruction
            else {
                out.push(instruction);
                continue;
            };
            let signature = op.signature();
            let consumed = facts.consumed(consumes(&signature.operands, &operands));
            facts.retains(&consumed, after, &mut out);
            let uses = facts.anchors(&operands);
            out.push(Instruction::Define {
                value,
                op,
                operands,
            });
            facts.releases(uses, Some(value), after, &consumed, &mut out);
        }
        let consumed_at_end: Vec<Value> = match &block.end {
            Terminator::Jump { args, .. } => args.clone(),
            Terminator::Return(value) => vec![*value],
            Terminator::Branch { .. } | Terminator::Stop(_) | Terminator::Refused { .. } => {
                Vec::new()
            }
        };
        if !consumed_at_end.is_empty() {
            let consumed = facts.consumed(consumed_at_end.iter().copied());
            facts.retains(&consumed, &after_end, &mut out);
            let uses = facts.anchors(&consumed_at_end);
            facts.releases(uses, None, &after_end, &consumed, &mut out);
        }
        block.instructions = out;
    }
    function
}

/// What a jump's target needs beyond its parameters; nothing after a
/// return or a stop. A branch's needs are let go in its successors.
fn after_end<O: Operation>(function: &Function<O>, live_in: &[Live], block: Block) -> Live {
    match &function.blocks[block.0].end {
        Terminator::Jump { target, .. } => {
            let params = &function.blocks[target.0].params;
            live_in[target.0]
                .iter()
                .filter(|v| !params.contains(v))
                .copied()
                .collect()
        }
        Terminator::Branch { .. }
        | Terminator::Return(_)
        | Terminator::Stop(_)
        | Terminator::Refused { .. } => Live::new(),
    }
}

/// The owned values needed just before `block` ends.
fn before_end<O: Operation>(
    function: &Function<O>,
    facts: &Facts,
    live_in: &[Live],
    block: Block,
) -> Live {
    match &function.blocks[block.0].end {
        Terminator::Jump { args, .. } => {
            let mut live = after_end(function, live_in, block);
            live.extend(facts.anchors(args));
            live
        }
        Terminator::Branch {
            condition,
            then,
            otherwise,
        } => {
            let mut live = facts.anchors(&[*condition]);
            live.extend(&live_in[then.0]);
            live.extend(&live_in[otherwise.0]);
            live
        }
        Terminator::Return(value) => facts.anchors(&[*value]),
        Terminator::Refused { read, .. } => facts.anchors(&[*read]),
        Terminator::Stop(_) => Live::new(),
    }
}

/// The owned values each block needs when it starts, its parameters
/// included: the least fixed point, found by passes from the last block
/// back until nothing changes.
fn live_in<O: Operation>(function: &Function<O>, facts: &Facts) -> Vec<Live> {
    let mut live_in = vec![Live::new(); function.blocks.len()];
    loop {
        let mut changed = false;
        for at in (0..function.blocks.len()).rev() {
            let mut live = before_end(function, facts, &live_in, Block(at));
            for instruction in function.blocks[at].instructions.iter().rev() {
                if let Instruction::Define {
                    value, operands, ..
                } = instruction
                {
                    live.remove(value);
                    live.extend(facts.anchors(operands));
                }
            }
            if live != live_in[at] {
                live_in[at] = live;
                changed = true;
            }
        }
        if !changed {
            return live_in;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::insert;
    use crate::native::flow::testing::{Builder, Op, boolean, int, record, text};
    use crate::native::flow::{
        Block, ENTRY, Function, Gives, Instruction, Operation, Terminator, Use, Value, ValueInfo,
    };
    use crate::native::ownership::verify;

    fn counted(function: Function<Op>) -> Function<Op> {
        let before = function.to_string();
        let after = insert(function);
        if let Err(fault) = verify(&after) {
            panic!("{fault}\nfrom:\n{before}\nto:\n{after}");
        }
        after
    }

    fn branch(b: &mut Builder, condition: Value, then: Block, otherwise: Block) {
        b.end(Terminator::Branch {
            condition,
            then,
            otherwise,
        });
    }

    #[test]
    fn a_value_borrowed_last_is_let_go_after_that_use() {
        let mut b = Builder::new("measure", int());
        let s = b.param(text());
        let length = b.op(Op::Length, &[s], int());
        b.end(Terminator::Return(length));
        assert_eq!(
            counted(b.finish()).to_string(),
            "fn measure -> i64 {\nb0(%0: Text):\n  %1: i64 = length &%0\n  release %0\n  return %1\n}"
        );
    }

    #[test]
    fn a_value_consumed_and_used_again_is_retained_first() {
        let mut b = Builder::new("twice", text());
        let s = b.param(text());
        let doubled = b.op(Op::Concat, &[s, s], text());
        let again = b.op(Op::Concat, &[doubled, s], text());
        b.end(Terminator::Return(again));
        assert_eq!(
            counted(b.finish()).to_string(),
            "fn twice -> Text {\nb0(%0: Text):\n  retain %0\n  retain %0\n  \
             %1: Text = concat %0, %0\n  %2: Text = concat %1, %0\n  return %2\n}"
        );
    }

    #[test]
    fn unused_values_and_parameters_are_let_go_where_they_are_dead() {
        let mut b = Builder::new("ignore", int());
        let _ = b.param(text());
        let _ = b.op(Op::Text, &[], text());
        let n = b.op(Op::Constant, &[], int());
        b.end(Terminator::Return(n));
        assert_eq!(
            counted(b.finish()).to_string(),
            "fn ignore -> i64 {\nb0(%0: Text):\n  release %0\n  %1: Text = text\n  \
             release %1\n  %2: i64 = constant\n  return %2\n}"
        );
    }

    #[test]
    fn a_branch_lets_go_on_each_side_what_only_the_other_needs() {
        let mut b = Builder::new("half", text());
        let s = b.param(text());
        let c = b.op(Op::Constant, &[], boolean());
        let (yes, _) = b.block(&[]);
        let (no, _) = b.block(&[]);
        branch(&mut b, c, yes, no);
        b.at(yes);
        b.end(Terminator::Return(s));
        b.at(no);
        let other = b.op(Op::Text, &[], text());
        b.end(Terminator::Return(other));
        let function = counted(b.finish());
        assert!(function.blocks[yes.0].instructions.is_empty());
        assert_eq!(
            function.blocks[no.0].instructions[0],
            Instruction::Release(s)
        );
    }

    #[test]
    fn a_borrowed_value_that_escapes_is_retained_and_its_source_let_go() {
        let mut b = Builder::new("name_of", text());
        let r = b.param(record());
        let field = b.op(Op::Field(0), &[r], text());
        b.end(Terminator::Return(field));
        assert_eq!(
            counted(b.finish()).to_string(),
            "fn name_of -> Text {\nb0(%0: record.0):\n  %1: Text = field.0 &%0 (borrows %0)\n  \
             retain %1\n  release %0\n  return %1\n}"
        );
    }

    #[test]
    fn a_source_stays_until_its_borrowed_value_is_last_used() {
        let mut b = Builder::new("late", int());
        let r = b.param(record());
        let field = b.op(Op::Field(0), &[r], text());
        let fresh = b.op(Op::Text, &[], text());
        let length = b.op(Op::Length, &[field], int());
        b.release(fresh);
        b.end(Terminator::Return(length));
        let mut function = b.finish();
        // The pass starts with no counts.
        function.blocks[0]
            .instructions
            .retain(|i| matches!(i, Instruction::Define { .. }));
        let function = counted(function);
        let text = function.to_string();
        let length_at = text.find("length").expect("the length");
        let release_at = text.find("release %0").expect("the record let go");
        assert!(length_at < release_at, "{text}");
    }

    #[test]
    fn a_loop_passes_its_values_through_the_entry_s_parameters() {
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
        let doubled = b.op(Op::Concat, &[s, s], text());
        b.end(Terminator::Jump {
            target: ENTRY,
            args: vec![doubled, n],
        });
        let function = counted(b.finish());
        assert_eq!(
            function.blocks[again.0].instructions[0],
            Instruction::Retain(s)
        );
    }

    #[test]
    fn a_join_receives_owned_values_through_its_parameters() {
        let mut b = Builder::new("pick", text());
        let s = b.param(text());
        let t = b.param(text());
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
        let both = b.op(Op::Concat, &[t, t], text());
        b.end(Terminator::Jump {
            target: join,
            args: vec![both],
        });
        b.at(join);
        let length = b.op(Op::Length, &[joined[0]], int());
        let _ = length;
        b.end(Terminator::Return(joined[0]));
        let function = counted(b.finish());
        assert_eq!(
            function.blocks[yes.0].instructions,
            vec![Instruction::Release(t)]
        );
        assert_eq!(
            function.blocks[no.0].instructions[0],
            Instruction::Release(s)
        );
    }

    #[test]
    fn values_that_hold_no_reference_get_no_counts() {
        let mut b = Builder::new("add", int());
        let n = b.param(int());
        let m = b.op(Op::Constant, &[], int());
        let _ = m;
        b.end(Terminator::Return(n));
        let function = counted(b.finish());
        assert_eq!(function.blocks[0].instructions.len(), 1);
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

    #[derive(Clone, Copy, PartialEq)]
    enum Kind {
        Text,
        Record,
        Int,
        Bool,
    }

    fn info(kind: Kind) -> ValueInfo {
        match kind {
            Kind::Text => text(),
            Kind::Record => record(),
            Kind::Int => int(),
            Kind::Bool => boolean(),
        }
    }

    /// Writes random functions without counts: straight lines of the test
    /// operations, branches, joins whose parameters carry what the sides
    /// make and that keep what came before in scope, loops back to the
    /// entry, returns and, if `stops`, stops.
    struct Random {
        draws: Draws,
        b: Builder,
        entry: Vec<(Value, Kind)>,
        blocks: usize,
        stops: bool,
    }

    type Scope = Vec<(Value, Kind)>;

    impl Random {
        fn pick(&mut self, scope: &Scope, kind: Kind) -> Option<Value> {
            let of: Vec<Value> = scope
                .iter()
                .filter(|(_, k)| *k == kind)
                .map(|(v, _)| *v)
                .collect();
            (!of.is_empty()).then(|| of[self.draws.below(of.len())])
        }

        fn value(&mut self, scope: &mut Scope, kind: Kind) -> Value {
            if let Some(value) = self.pick(scope, kind) {
                return value;
            }
            let value = match kind {
                Kind::Text => self.b.op(Op::Text, &[], text()),
                Kind::Int | Kind::Bool => self.b.op(Op::Constant, &[], info(kind)),
                Kind::Record => unreachable!("records are only the entry's"),
            };
            scope.push((value, kind));
            value
        }

        fn step(&mut self, scope: &mut Scope) {
            let made = match self.draws.below(7) {
                0 => (self.b.op(Op::Text, &[], text()), Kind::Text),
                1 => (self.b.op(Op::Constant, &[], int()), Kind::Int),
                2 => (self.b.op(Op::Constant, &[], boolean()), Kind::Bool),
                3 | 4 => {
                    let l = self.value(scope, Kind::Text);
                    let r = self.value(scope, Kind::Text);
                    let op = if self.draws.below(2) == 0 {
                        Op::Concat
                    } else {
                        Op::Call("join")
                    };
                    (self.b.op(op, &[l, r], text()), Kind::Text)
                }
                5 => {
                    let t = self.value(scope, Kind::Text);
                    (self.b.op(Op::Length, &[t], int()), Kind::Int)
                }
                _ => match self.pick(scope, Kind::Record) {
                    Some(r) => (self.b.op(Op::Field(0), &[r], text()), Kind::Text),
                    None => (self.b.op(Op::Text, &[], text()), Kind::Text),
                },
            };
            scope.push(made);
        }

        fn region(&mut self, mut scope: Scope, depth: usize) {
            for _ in 0..self.draws.below(6) {
                self.step(&mut scope);
            }
            let room = depth > 0 && self.blocks < 40;
            match self.draws.below(if room { 7 } else { 3 }) {
                1 if self.stops => self.b.end(Terminator::Stop("stop".to_string())),
                0 | 1 => {
                    let value = self.value(&mut scope, Kind::Text);
                    self.b.end(Terminator::Return(value));
                }
                2 => {
                    let Some(_) = self.pick(&scope, Kind::Record) else {
                        let value = self.value(&mut scope, Kind::Text);
                        self.b.end(Terminator::Return(value));
                        return;
                    };
                    let kinds: Vec<Kind> = self.entry.iter().map(|(_, k)| *k).collect();
                    let args = kinds
                        .into_iter()
                        .map(|kind| self.value(&mut scope, kind))
                        .collect();
                    self.b.end(Terminator::Jump {
                        target: ENTRY,
                        args,
                    });
                }
                3 | 4 => {
                    let condition = self.value(&mut scope, Kind::Bool);
                    let (then, _) = self.b.block(&[]);
                    let (otherwise, _) = self.b.block(&[]);
                    self.blocks += 2;
                    branch(&mut self.b, condition, then, otherwise);
                    self.b.at(then);
                    self.region(scope.clone(), depth - 1);
                    self.b.at(otherwise);
                    self.region(scope, depth - 1);
                }
                _ => {
                    let condition = self.value(&mut scope, Kind::Bool);
                    let (then, _) = self.b.block(&[]);
                    let (otherwise, _) = self.b.block(&[]);
                    let kinds: Vec<Kind> = (0..self.draws.below(4))
                        .map(|_| [Kind::Text, Kind::Text, Kind::Int][self.draws.below(3)])
                        .collect();
                    let infos: Vec<ValueInfo> = kinds.iter().map(|k| info(*k)).collect();
                    let (join, params) = self.b.block(&infos);
                    self.blocks += 3;
                    branch(&mut self.b, condition, then, otherwise);
                    for side in [then, otherwise] {
                        self.b.at(side);
                        let mut inner = scope.clone();
                        for _ in 0..self.draws.below(4) {
                            self.step(&mut inner);
                        }
                        let args = kinds.iter().map(|&k| self.value(&mut inner, k)).collect();
                        self.b.end(Terminator::Jump { target: join, args });
                    }
                    self.b.at(join);
                    // What dominates the join stays in scope, with the
                    // join's parameters.
                    let mut after = scope;
                    after.extend(params.into_iter().zip(kinds));
                    self.region(after, depth - 1);
                }
            }
        }
    }

    fn random(seed: u64, stops: bool) -> Function<Op> {
        let mut b = Builder::new("random", text());
        let entry = vec![
            (b.param(record()), Kind::Record),
            (b.param(text()), Kind::Text),
            (b.param(int()), Kind::Int),
        ];
        let mut random = Random {
            draws: Draws(seed),
            b,
            entry: entry.clone(),
            blocks: 1,
            stops,
        };
        random.region(entry, 4);
        random.b.finish()
    }

    #[test]
    fn counts_inserted_into_random_functions_always_balance() {
        // How many functions held each feature, so the draws are known to
        // reach them: retains, releases, joins, loops, and a join that uses
        // a counted value from before it.
        let mut seen = [0; 5];
        for seed in 0..2000 {
            let function = random(seed, true);
            assert!(
                function.blocks.iter().all(|b| b
                    .instructions
                    .iter()
                    .all(|i| matches!(i, Instruction::Define { .. }))),
                "the generator writes no counts"
            );
            let joins = function.blocks.iter().skip(1).any(|b| !b.params.is_empty());
            let loops = function
                .blocks
                .iter()
                .any(|b| matches!(b.end, Terminator::Jump { target, .. } if target == ENTRY));
            let kept = kept_across_a_join(&function);
            let function = counted(function);
            if let Some(point) = held_while_dead(&function) {
                panic!("seed {seed}: {point}:\n{function}");
            }
            let instructions = || function.blocks.iter().flat_map(|b| &b.instructions);
            let retains = instructions().any(|i| matches!(i, Instruction::Retain(_)));
            let releases = instructions().any(|i| matches!(i, Instruction::Release(_)));
            let held = [retains, releases, joins, loops, kept];
            for (count, held) in seen.iter_mut().zip(held) {
                *count += usize::from(held);
            }
        }
        assert!(seen.iter().all(|&n| n >= 100), "{seen:?}");
    }

    /// What is live just before each instruction of the block, and just
    /// before its terminator, last: what a later use on some path needs,
    /// with everything a needed value borrows from. A `release` isn't a use.
    fn live_before(
        function: &Function<Op>,
        source: &[Option<Value>],
        live_in: &[BTreeSet<Value>],
        at: usize,
    ) -> Vec<BTreeSet<Value>> {
        let needs = |v: Value, live: &mut BTreeSet<Value>| {
            let mut next = Some(v);
            while let Some(v) = next {
                live.insert(v);
                next = source[v.0];
            }
        };
        let block = &function.blocks[at];
        let mut live = BTreeSet::new();
        match &block.end {
            Terminator::Jump { target, args } => {
                live.extend(live_in[target.0].iter().copied());
                for &arg in args {
                    needs(arg, &mut live);
                }
            }
            Terminator::Branch {
                condition,
                then,
                otherwise,
            } => {
                live.extend(live_in[then.0].iter().copied());
                live.extend(live_in[otherwise.0].iter().copied());
                needs(*condition, &mut live);
            }
            Terminator::Return(value) | Terminator::Refused { read: value, .. } => {
                needs(*value, &mut live);
            }
            Terminator::Stop(_) => {}
        }
        let mut out = vec![live.clone()];
        for instruction in block.instructions.iter().rev() {
            match instruction {
                Instruction::Define {
                    value, operands, ..
                } => {
                    live.remove(value);
                    for &operand in operands {
                        needs(operand, &mut live);
                    }
                }
                Instruction::Retain(value) => needs(*value, &mut live),
                Instruction::Release(_) => {}
            }
            out.push(live.clone());
        }
        out.reverse();
        out
    }

    /// The first point where a path holds an owned reference to a value no
    /// later use needs, if there is one, since the counts let a value go
    /// as soon as it is dead. A point just before a `release` is skipped,
    /// as is one just before a stop. It works out liveness itself, so as not
    /// to share a mistake with the pass.
    fn held_while_dead(function: &Function<Op>) -> Option<String> {
        let counted = |v: &Value| function.values[v.0].counted;
        let mut source = vec![None; function.values.len()];
        for block in &function.blocks {
            for instruction in &block.instructions {
                if let Instruction::Define {
                    value,
                    op,
                    operands,
                } = instruction
                    && let Gives::BorrowedFrom(at) = op.signature().result
                {
                    source[value.0] = Some(operands[at]);
                }
            }
        }
        let mut live_in = vec![BTreeSet::new(); function.blocks.len()];
        loop {
            let mut changed = false;
            for at in (0..function.blocks.len()).rev() {
                let mut live = live_before(function, &source, &live_in, at).swap_remove(0);
                for param in &function.blocks[at].params {
                    live.remove(param);
                }
                if live != live_in[at] {
                    live_in[at] = live;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        let mut entry: Vec<Option<Vec<i64>>> = vec![None; function.blocks.len()];
        let mut start = vec![0; function.values.len()];
        for param in function.blocks[ENTRY.0]
            .params
            .iter()
            .filter(|p| counted(p))
        {
            start[param.0] = 1;
        }
        entry[ENTRY.0] = Some(start);
        let mut pending = vec![ENTRY.0];
        while let Some(at) = pending.pop() {
            let block = &function.blocks[at];
            let live = live_before(function, &source, &live_in, at);
            let mut owned = entry[at].clone().expect("reached");
            let dead = |owned: &[i64], live: &BTreeSet<Value>, k: usize| {
                (0..owned.len())
                    .find(|&v| owned[v] > 0 && !live.contains(&Value(v)))
                    .map(|v| format!("%{v} is held but dead in b{at} before step {k}"))
            };
            for (k, instruction) in block.instructions.iter().enumerate() {
                if !matches!(instruction, Instruction::Release(_))
                    && let Some(point) = dead(&owned, &live[k], k)
                {
                    return Some(point);
                }
                match instruction {
                    Instruction::Define {
                        value,
                        op,
                        operands,
                    } => {
                        let signature = op.signature();
                        for (u, operand) in signature.operands.iter().zip(operands) {
                            if *u == Use::Consume && counted(operand) {
                                owned[operand.0] -= 1;
                            }
                        }
                        if signature.result == Gives::Owned && counted(value) {
                            owned[value.0] += 1;
                        }
                    }
                    Instruction::Retain(value) => owned[value.0] += 1,
                    Instruction::Release(value) => owned[value.0] -= 1,
                }
            }
            let last = block.instructions.len();
            if !matches!(block.end, Terminator::Stop(_) | Terminator::Refused { .. })
                && let Some(point) = dead(&owned, &live[last], last)
            {
                return Some(point);
            }
            let mut enter = |to: Block, state: Vec<i64>| {
                if entry[to.0].is_none() {
                    entry[to.0] = Some(state);
                    pending.push(to.0);
                }
            };
            match &block.end {
                Terminator::Jump { target, args } => {
                    let mut state = owned;
                    for arg in args.iter().filter(|a| counted(a)) {
                        state[arg.0] -= 1;
                    }
                    let params = &function.blocks[target.0].params;
                    for param in params.iter().filter(|p| counted(p)) {
                        state[param.0] += 1;
                    }
                    enter(*target, state);
                }
                Terminator::Branch {
                    then, otherwise, ..
                } => {
                    enter(*then, owned.clone());
                    enter(*otherwise, owned);
                }
                Terminator::Return(_) | Terminator::Stop(_) | Terminator::Refused { .. } => {}
            }
        }
        None
    }

    /// Whether a join (a block other than the entry, with parameters) uses
    /// a counted value it neither takes nor defines.
    fn kept_across_a_join(function: &Function<Op>) -> bool {
        function.blocks.iter().skip(1).any(|block| {
            let defined: Vec<Value> = block
                .instructions
                .iter()
                .filter_map(|i| match i {
                    Instruction::Define { value, .. } => Some(*value),
                    _ => None,
                })
                .collect();
            !block.params.is_empty()
                && block.instructions.iter().any(|i| match i {
                    Instruction::Define { operands, .. } => operands.iter().any(|v| {
                        function.values[v.0].counted
                            && !block.params.contains(v)
                            && !defined.contains(v)
                    }),
                    _ => false,
                })
        })
    }

    #[test]
    fn without_stops_every_inserted_count_is_needed() {
        for seed in 0..500 {
            let function = counted(random(seed, false));
            for (at, block) in function.blocks.iter().enumerate() {
                for (k, instruction) in block.instructions.iter().enumerate() {
                    if matches!(instruction, Instruction::Define { .. }) {
                        continue;
                    }
                    let mut broken = function.clone();
                    broken.blocks[at].instructions.remove(k);
                    assert!(
                        verify(&broken).is_err(),
                        "seed {seed}: {instruction:?} in b{at} isn't needed:\n{function}"
                    );
                }
            }
        }
    }
}
