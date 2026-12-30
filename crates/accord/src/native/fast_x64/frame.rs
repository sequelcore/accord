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

fn width(ty: &Ty, p: Option<&Program>) -> Result<usize> {
    let scalar = |ty: &Type| match ty {
        Type::Int(_) | Type::Bool => true,
        Type::Enum(name) => {
            p.is_some_and(|p| p.enums.iter().any(|e| e.name == *name && !e.has_fields()))
        }
        _ => false,
    };
    match ty {
        Ty::Int(_) | Ty::Bool | Ty::Text | Ty::Enum => Ok(1),
        Ty::List(t) if **t == Ty::Text => Ok(1),
        Ty::Record(i) => {
            let fields = &p.and_then(|p| p.records.get(*i)).ok_or("record")?.fields;
            require(!fields.is_empty() && fields.iter().all(|(_, t)| scalar(t)))?;
            Ok(fields.len())
        }
        Ty::Variant(i) => {
            let fields = &p.and_then(|p| p.enums.get(*i)).ok_or("variant")?.fields;
            require(fields.iter().flatten().all(|(_, t)| scalar(t)))?;
            Ok(1 + fields.iter().map(Vec::len).sum::<usize>())
        }
        _ => Err("frame type"),
    }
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
            .map(|info| width(&info.ty, p))
            .collect::<Result<Vec<_>>>()?;
        let words = widths.iter().sum::<usize>();
        require(words <= 448 && claim.words == words && claim.widths == widths)?;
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
                    if let Op::Call {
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
                                .all(|(a, b)| widths[a.0] == widths[b.0]),
                    )?;
                    for &v in args {
                        visit(v, position);
                    }
                }
                Terminator::Branch { condition: v, .. } | Terminator::Return(v) => {
                    visit(*v, position)
                }
                Terminator::Stop(_) => {}
                _ => return Err("terminator"),
            }
            position += 1;
        }
        require(
            allocated as usize == words && slots == claim.slots && intervals == claim.intervals,
        )?;
        // Disjoint regions below RBP: SSA homes, parallel-copy scratch,
        // padding and the caller's argument area (including shadow space).
        let bytes = (words + copies + outgoing).div_ceil(2) * 16;
        require(bytes <= 3584 && claim.frame == bytes as i32)?;
        Ok(Self {
            order,
            widths,
            words,
            frame: bytes as i32,
            slots,
        })
    }
}
