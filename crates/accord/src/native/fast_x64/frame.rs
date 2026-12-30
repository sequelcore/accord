//! Audit the allocator's claims against the calling convention and SSA.
//! Block order is free after entry. The decoder binds every label to the
//! actual instruction boundary, and checks every displacement against it.
use super::{
    Block, Flow, Instruction, Layout, Op, Program, Result, Terminator, Ty, Value, require,
};
use crate::syntax::Type;

#[cfg(windows)]
pub(super) const REGISTERS: &[u8] = &[1, 2, 8, 9]; // RCX, RDX, R8, R9
#[cfg(unix)]
pub(super) const REGISTERS: &[u8] = &[7, 6, 2, 1, 8, 9]; // RDI, RSI, RDX, RCX, R8, R9

// Reconstruct field boundaries from declarations, independently of the
// emitter's IR flattening. Each leaf occupies one eight-byte home.
fn fields(ty: &Ty, p: Option<&Program>) -> Result<Vec<Ty>> {
    let mut out = vec![];
    let Some(p) = p else { return Ok(out) };
    let lower = |t: &Type| super::super::ir::lower(t, p).map_err(|_| "field type");
    match ty {
        Ty::Record(i) => {
            for (_, t) in &p.records.get(*i).ok_or("record")?.fields {
                out.push(lower(t)?);
            }
            require(!out.is_empty())?;
        }
        Ty::Variant(i) => {
            out.push(Ty::Int(super::Width::I32));
            for (_, t) in p.enums.get(*i).ok_or("enum")?.fields.iter().flatten() {
                out.push(lower(t)?);
            }
        }
        _ => {}
    }
    Ok(out)
}
pub(super) fn words(ty: &Ty, p: Option<&Program>) -> Result<Vec<Ty>> {
    let mut pending = vec![ty.clone()];
    let mut result = vec![];
    while let Some(t) = pending.pop() {
        match &t {
            Ty::Record(_) | Ty::Variant(_) => {
                require(p.is_some())?;
                pending.extend(fields(&t, p)?.into_iter().rev());
            }
            Ty::List(element) if **element == Ty::Text => result.push(t),
            Ty::Text | Ty::Bytes | Ty::Chunks | Ty::Items | Ty::Int(_) | Ty::Bool | Ty::Enum => {
                result.push(t)
            }
            _ => return Err("frame type"),
        }
        require(pending.len() + result.len() <= 4096)?;
    }
    Ok(result)
}
pub(super) fn field(ty: &Ty, index: usize, expected: &Ty, p: Option<&Program>) -> Result<i32> {
    let members = fields(ty, p)?;
    require(members.get(index) == Some(expected))?;
    let mut displacement = 0;
    for member in &members[..index] {
        displacement -= 8 * words(member, p)?.len() as i32;
    }
    Ok(displacement)
}

pub(super) struct Frame {
    pub(super) order: Vec<Block>,
    pub(super) widths: Vec<usize>,
    pub(super) words: usize,
    pub(super) frame: i32,
    pub(super) slots: Vec<i32>,
}

impl Frame {
    pub(super) fn homes(&self, v: Value) -> impl Iterator<Item = i32> + '_ {
        let base = self.slots[v.0];
        (0..self.widths[v.0]).map(move |i| base - (i as i32) * 8)
    }
    pub(super) fn flatten<'a>(&'a self, vs: &'a [Value]) -> impl Iterator<Item = i32> + 'a {
        vs.iter().flat_map(|v| self.homes(*v))
    }

    pub(super) fn verify(
        fs: &[Flow],
        i: usize,
        p: Option<&Program>,
        labels: &[usize],
        claim: &Layout,
    ) -> Result<Self> {
        let f = &fs[i];
        let mut order: Vec<_> = (0..f.blocks.len()).map(Block).collect();
        order.sort_unstable_by_key(|b| labels[b.0]);
        require(order.first() == Some(&Block(0)) && order == claim.order)?;
        let widths = f
            .values
            .iter()
            .map(|info| words(&info.ty, p).map(|v| v.len()))
            .collect::<Result<Vec<_>>>()?;
        let words = widths.iter().sum::<usize>();
        require(words <= 4096 && claim.words == words && claim.widths == widths)?;
        let mut slots = vec![0; widths.len()];
        let mut intervals = vec![(usize::MAX, 0); widths.len()];
        let mut position = 0;
        let mut allocated = 0;
        let mut copies = 0;
        let mut outgoing = if cfg!(windows) { 4 } else { 0 };
        let size = |values: &[Value]| values.iter().map(|v| widths[v.0]).sum::<usize>();
        let mut visit = |v: Value, at: usize| {
            if intervals[v.0].0 == usize::MAX {
                intervals[v.0].0 = at;
                slots[v.0] = -8 * (allocated + 1);
                allocated += widths[v.0] as i32;
            }
            intervals[v.0].1 = at;
        };
        for &Block(b) in &order {
            let block = &f.blocks[b];
            copies = copies.max(size(&block.params));
            for &v in &block.params {
                visit(v, position);
            }
            for ins in &block.instructions {
                if let Instruction::Define {
                    value,
                    op,
                    operands,
                } = ins
                {
                    match op {
                        Op::Slice { .. } => outgoing = outgoing.max(6),
                        Op::Item => outgoing = outgoing.max(5),
                        _ => {}
                    }
                    if let Op::Call {
                        code: super::Code::Function(j),
                        ..
                    }
                    | Op::Fold {
                        code: super::Code::Function(j),
                        ..
                    }
                    | Op::Run {
                        code: super::Code::Function(j),
                        ..
                    } = op
                    {
                        let callee = fs.get(*j).ok_or("bad callee")?;
                        let params = &callee.blocks.first().ok_or("missing entry")?.params;
                        require(
                            callee.result == f.values[value.0].ty
                                && operands.len() == params.len()
                                && operands
                                    .iter()
                                    .zip(params)
                                    .all(|(a, b)| f.values[a.0].ty == callee.values[b.0].ty),
                        )?;
                        let count = size(operands);
                        if cfg!(windows) {
                            outgoing = outgoing.max(count);
                        } else {
                            require(count <= REGISTERS.len())?;
                        }
                    }
                    for &v in operands {
                        visit(v, position);
                    }
                    visit(*value, position);
                    position += 1;
                }
            }
            match &block.end {
                Terminator::Jump { args, target } => {
                    let params = &f.blocks[target.0].params;
                    require(
                        args.len() == params.len()
                            && args
                                .iter()
                                .zip(params)
                                .all(|(a, b)| f.values[a.0].ty == f.values[b.0].ty),
                    )?;
                    for &v in args {
                        visit(v, position);
                    }
                }
                Terminator::Branch { condition: v, .. } | Terminator::Return(v) => {
                    visit(*v, position)
                }
                Terminator::Stop(_) => {}
                Terminator::Refused { read, .. } => {
                    outgoing = outgoing.max(7);
                    visit(*read, position);
                }
            }
            position += 1;
        }
        require(
            allocated as usize == words && slots == claim.slots && intervals == claim.intervals,
        )?;
        // Disjoint regions below RBP: SSA homes, parallel-copy scratch,
        // padding and the caller's argument area (including shadow space).
        let bytes = (words + copies + outgoing).div_ceil(2) * 16;
        require(bytes <= 32768 && claim.frame == bytes as i32)?;
        Ok(Self {
            order,
            widths,
            words,
            frame: bytes as i32,
            slots,
        })
    }
}
