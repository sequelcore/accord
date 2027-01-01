//! Fixed-frame x64 emitter and independent instruction and relocation decoder.
#[cfg(test)]
use super::{emit, ir::Module};
use super::{
    flow::{Block, Instruction, Terminator, Value},
    ir::{Code, Ty},
    lower::{self, Handles, Op, Runtime},
    ownership::VerifiedFlow as Flow,
};
#[cfg(test)]
use crate::interpret;
use crate::syntax::{Arith, MAX_DEPTH, Op as Relation, Program, Width};

#[cfg(test)]
const SOURCE: &str = "
fn score(x: i64, y: i64) -> i64 { if x < y { scale(x: y - x) } else { x + y } }
fn scale(x: i64) -> i64 { x * 3 }
";
#[cfg(all(windows, target_env = "msvc"))]
mod coff;
mod frame;
#[cfg(test)]
mod lemmas;
#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
pub(crate) mod ram;
mod runtime;

// RSP is fixed after PUSH RBP, optional probes and SUB RSP, imm32.
// Windows requires descending unwind codes and four-byte alignment.
#[cfg(all(windows, target_env = "msvc"))]
fn unwind(data: &mut Vec<u8>, frame: i32) {
    let end = 11 + 6 * (frame / 4096) as u8;
    let units = frame / 8;
    if units <= 16 {
        data.extend([1, end, 2, 0, end, ((units - 1) as u8) << 4 | 2, 1, 0x50]);
    } else {
        data.extend([1, end, 3, 0, end, 1]);
        data.extend((units as u16).to_le_bytes());
        data.extend([1, 0x50, 0, 0]);
    }
}
#[cfg(all(test, windows, target_env = "msvc"))]
mod windows;

#[cfg(all(windows, target_env = "msvc"))]
pub(super) fn object(
    native: &super::Native,
    solvers: &crate::Solvers,
    name: &str,
) -> std::result::Result<Vec<u8>, String> {
    let fs = reachable(native, solvers)?;
    let image = build(&fs, false, Some(&native.program))?;
    decode(&fs, &image, false, Some(&native.program))?;
    Ok(coff::object(image, name)?)
}

#[cfg(all(windows, target_env = "msvc"))]
fn reachable(
    native: &super::Native,
    solvers: &crate::Solvers,
) -> std::result::Result<Vec<Flow>, String> {
    if native.handler.is_some() {
        return Err("service handlers are unsupported".into());
    }
    // Discover only reachable definitions. Runtime declarations occupy
    // program indices too, so give local calls dense image indices.
    let mut ids = vec![Code::Function(native.index)];
    let mut fs = Vec::new();
    while let Some(&id) = ids.get(fs.len()) {
        let f = super::ir::settled(
            lower::function(&native.program, id).map_err(|e| e.what)?,
            &native.program,
        )?;
        // Compare program identities before assigning dense image indices.
        super::validate::gate(&native.program, id, &f, solvers)?;
        let mut f = f.into_inner();
        for b in &mut f.blocks {
            for ins in &mut b.instructions {
                let Instruction::Define { op, .. } = ins else {
                    continue;
                };
                match op {
                    Op::Call { code, .. } | Op::Run { code, .. } | Op::Fold { code, .. } => {
                        let j = ids.iter().position(|k| k == code).unwrap_or_else(|| {
                            ids.push(*code);
                            ids.len() - 1
                        });
                        *code = Code::Function(j);
                    }
                    Op::Length
                    | Op::Index { .. }
                    | Op::Slice { .. }
                    | Op::Next
                    | Op::Tally
                    | Op::Enter
                    | Op::Leave
                    | Op::Chunk
                    | Op::Item
                    | Op::Failure
                    | Op::Null
                    | Op::Mark(_)
                    | Op::Close(_)
                    | Op::Record { .. }
                    | Op::Variant { .. }
                    | Op::Field(_)
                    | Op::Order(_)
                    | Op::Concat { .. }
                    | Op::Decimal
                    | Op::StartsWith
                    | Op::Checked { .. }
                    | Op::Constant(_)
                    | Op::Text(_)
                    | Op::Compare(_)
                    | Op::Not
                    | Op::And
                    | Op::Or
                    | Op::Implies
                    | Op::Runtime(
                        Runtime::Write(_)
                        | Runtime::Environment { .. }
                        | Runtime::OpenFile { .. }
                        | Runtime::FileSize { .. }
                        | Runtime::StdinChunks
                        | Runtime::Items,
                    ) => {}
                    _ => return Err(format!("unsupported operation in {}: {op}", f.name)),
                }
            }
        }
        // Renumbering consumes the original verification. Check the exact
        // body emitted and decoded, without inserting counts a second time.
        fs.push(Flow::check(f, &native.program).map_err(|fault| fault.to_string())?);
    }
    Ok(fs)
}
#[cfg(test)]
fn fixture(source: &str) -> (Program, Vec<Flow>) {
    let sources = crate::Sources::files(vec![("main.accord".into(), source.into())]);
    let program = crate::package::program_of(&sources).expect("checked").0;
    let fs = (0..program.functions.len())
        .map(|i| {
            super::ir::settled(
                lower::function(&program, Code::Function(i)).unwrap(),
                &program,
            )
            .unwrap()
        })
        .collect();
    (program, fs)
}
#[test]
fn differential() {
    for source in [
        SOURCE,
        "fn tally(x: i64, y: i64) -> i64 decreases x { if x <= 0 { y } else { tally(x: x - 1, y: y + x) } }",
        "fn diff(x: i32, y: i32) -> i32 { x - y }",
        "fn small(x: u8, y: u8) -> u8 { x + y }",
        "fn less(x: i64, y: i64) -> Bool { x < y }",
        "enum Side { Left, Right }
         fn choose(x: i64, y: i64) -> Bool {
             let side = if x < y { Side.Left } else { Side.Right }
             side == Side.Left
         }",
    ] {
        let (p, fs) = fixture(source);
        let image = compile(&fs).unwrap();
        validate(&fs, &image).unwrap();
        for (x, y) in [(2, 5), (7, 1), (0, 0), (1, 1)] {
            let given = [
                ("x".into(), interpret::Value::Int(x)),
                ("y".into(), interpret::Value::Int(y)),
            ];
            let expected =
                match interpret::execute(&p.functions[0], &given, &p.functions, None).unwrap() {
                    interpret::Value::Int(n) => n as i64,
                    interpret::Value::Bool(b) => i64::from(b),
                    _ => panic!(),
                };
            assert_eq!(run(&image.bytes, x as i64, y as i64), expected, "{source}");
        }
    }
}
#[test]
fn planted_faults() {
    let (_, fs) = fixture(SOURCE);
    let mut image = compile(&fs).unwrap();
    validate(&fs, &image).unwrap();
    for i in 0..image.bytes.len() {
        for bit in 0..8 {
            image.bytes[i] ^= 1 << bit;
            assert!(
                validate(&fs, &image).is_err(),
                "accepted byte {i} bit {bit}"
            );
            image.bytes[i] ^= 1 << bit;
        }
    }
    println!(
        "rejected all {} single-bit faults (including opcodes, offsets, branches and traps)",
        image.bytes.len() * 8
    );
    image.ends[0] += 1;
    assert!(validate(&fs, &image).is_err());
    image.ends[0] -= 1;
    image.targets[0] += 1;
    assert!(validate(&fs, &image).is_err());
    image.targets[0] -= 1;
    image.layouts[0].slots.swap(0, 1);
    assert!(validate(&fs, &image).is_err());
}
type Result<T> = std::result::Result<T, &'static str>;
fn require(ok: bool) -> Result<()> {
    ok.then_some(())
        .ok_or("invalid translation or unsupported IR")
}

#[cfg(windows)]
const ARGS: &[u8] = &[1, 2, 8, 9];
#[cfg(unix)]
const ARGS: &[u8] = &[7, 6, 2, 1, 8, 9];

#[derive(PartialEq, Debug)]
struct Layout {
    order: Vec<Block>,
    // Inclusive instruction positions. Keep distinct homes across edges,
    // including loop-carried values. No register allocation in E3.
    intervals: Vec<(usize, usize)>,
    slots: Vec<i32>,
    frame: i32,
    widths: Vec<usize>,
    words: usize,
}
impl Layout {
    fn homes(&self, v: Value) -> impl Iterator<Item = i32> + '_ {
        (0..self.widths[v.0]).map(move |k| self.slots[v.0] - 8 * k as i32)
    }
    fn flatten<'a>(&'a self, vs: &'a [Value]) -> impl Iterator<Item = i32> + 'a {
        vs.iter().flat_map(|&v| self.homes(v))
    }
}
// The private ABI flattens aggregates recursively, including zero-filled
// inactive alternatives. A returned tuple is written into the caller's homes.
fn leaves(ty: &Ty, p: Option<&Program>) -> Result<Vec<Ty>> {
    match ty {
        Ty::Record(_) | Ty::Variant(_) => {
            let mut result = Vec::new();
            for t in super::ir::elements(ty, p.ok_or("aggregate")?) {
                result.extend(leaves(&t, p)?);
                require(result.len() <= 4096)?;
            }
            require(!result.is_empty())?;
            Ok(result)
        }
        Ty::List(t) if **t == Ty::Text => Ok(vec![ty.clone()]),
        Ty::Text | Ty::Bool | Ty::Int(_) | Ty::Enum | Ty::Bytes | Ty::Items | Ty::Chunks => {
            Ok(vec![ty.clone()])
        }
        _ => Err("unsupported value type"),
    }
}
fn field_start(ty: &Ty, at: usize, p: Option<&Program>) -> Result<usize> {
    let mut start = 0;
    let fields = super::ir::elements(ty, p.ok_or("aggregate")?);
    for t in fields.get(..at).ok_or("field offset")? {
        start += leaves(t, p)?.len();
    }
    Ok(start)
}
fn layout(f: &Flow, program: Option<&Program>) -> Result<Layout> {
    let mut order = Vec::new();
    let mut seen = vec![false; f.blocks.len()];
    let mut work = vec![(Block(0), false)];
    while let Some((b, done)) = work.pop() {
        if done {
            order.push(b);
            continue;
        }
        if std::mem::replace(&mut seen[b.0], true) {
            continue;
        }
        work.push((b, true));
        match f.blocks[b.0].end {
            Terminator::Jump { target, .. } => work.push((target, false)),
            Terminator::Branch {
                then, otherwise, ..
            } => work.extend([(otherwise, false), (then, false)]),
            _ => {}
        }
    }
    order.reverse();
    require(order.len() == f.blocks.len())?;
    let widths = f
        .values
        .iter()
        .map(|v| Ok(leaves(&v.ty, program)?.len()))
        .collect::<Result<Vec<_>>>()?;
    let words: usize = widths.iter().sum();
    require(words <= 4096)?;
    let count = |vs: &[Value]| vs.iter().map(|v| widths[v.0]).sum::<usize>();
    let mut outgoing = ARGS.len();
    let mut intervals = vec![(usize::MAX, 0); f.values.len()];
    let mut slots = vec![0; f.values.len()];
    let mut allocated = 0;
    let mut pc = 0;
    let mut max_args = 0;
    let mut touch = |v: Value, at: usize| {
        let (start, end) = &mut intervals[v.0];
        *start = (*start).min(at);
        *end = (*end).max(at);
        if slots[v.0] == 0 {
            slots[v.0] = -allocated - 8;
            allocated += 8 * widths[v.0] as i32;
        }
    };
    for b in &order {
        let block = &f.blocks[b.0];
        max_args = max_args.max(count(&block.params));
        for &v in &block.params {
            touch(v, pc);
        }
        for ins in &block.instructions {
            let Instruction::Define {
                value,
                operands,
                op,
            } = ins
            else {
                continue;
            };
            if matches!(op, Op::Call { .. } | Op::Fold { .. } | Op::Run { .. }) {
                outgoing = outgoing.max(count(operands));
            }
            outgoing = outgoing.max(match op {
                Op::Slice { .. } => 6,
                Op::Item => 5,
                _ => 0,
            });
            for &v in operands {
                touch(v, pc);
            }
            touch(*value, pc);
            pc += 1;
        }
        match &block.end {
            Terminator::Jump { args, target } => {
                require(args.len() == f.blocks[target.0].params.len())?;
                for &v in args {
                    touch(v, pc);
                }
            }
            Terminator::Return(v) | Terminator::Branch { condition: v, .. } => touch(*v, pc),
            Terminator::Stop(_) => {}
            Terminator::Refused { read, .. } => {
                touch(*read, pc);
                outgoing = outgoing.max(7);
            }
        }
        pc += 1;
    }
    // Parallel copies use temporary homes below all SSA slots.
    require(cfg!(windows) || outgoing == ARGS.len())?;
    let size = 8 * (words + max_args + if cfg!(windows) { outgoing } else { 0 });
    require(size <= 32768)?;
    let result = Layout {
        order,
        intervals,
        widths,
        words,
        slots,
        frame: size.next_multiple_of(16) as i32,
    };
    #[cfg(test)]
    let result = ALLOCATION_FAULT.with(|fault| {
        let mut result = result;
        fault.get()(&mut result);
        result
    });
    Ok(result)
}

// The nth end bounds the nth prologue, definition or terminator in RPO.
// Register roles are fixed throughout: RAX result/left, RCX right, RDX
// remainder. Branch edges carry absolute destinations in order of use.
enum Reference {
    External(&'static str),
    Data(Vec<u8>),
}
struct Image {
    refs: Vec<(usize, Reference)>,
    // Common to all operations, so record the register assignment once.
    scratch: [u8; 3],
    arguments: &'static [u8],
    bytes: Vec<u8>,
    layouts: Vec<Layout>,
    ends: Vec<usize>,
    entries: Vec<usize>,
    blocks: Vec<Vec<usize>>,
    targets: Vec<usize>,
}
#[derive(Clone, Copy)]
enum Target {
    Entry(usize),
    Block(usize, Block),
}
struct Writer {
    image: Image,
    fixups: Vec<(usize, Target)>,
}
impl Writer {
    fn put(&mut self, b: &[u8]) {
        self.image.bytes.extend_from_slice(b)
    }
    fn mem(&mut self, store: bool, r: u8, d: i32) {
        self.put(&[
            0x48 | ((r >> 3) << 2),
            if store { 0x89 } else { 0x8b },
            0x85 | ((r & 7) << 3),
        ]);
        self.put(&d.to_le_bytes());
    }
    fn address(&mut self, r: u8, d: i32) {
        self.put(&[0x48 | ((r >> 3) << 2), 0x8d, 0x85 | ((r & 7) << 3)]);
        self.put(&d.to_le_bytes());
    }
    fn fold_args(&mut self, first: u8, second: u8) {
        self.mem(false, first, 24);
        // length lives at [first], UTF-8 starts eight bytes later.
        if second == 2 {
            self.put(&[0x48, 0x8b, 0x11, 0x48, 0x83, 0xc1, 8]);
        } else {
            self.put(&[0x4d, 0x8b, 8, 0x49, 0x83, 0xc0, 8]);
        }
    }
    fn edge(&mut self, op: &[u8], target: Target) {
        self.put(op);
        self.fixups.push((self.image.bytes.len(), target));
        self.put(&[0; 4]);
    }
    fn end(&mut self) {
        self.image.ends.push(self.image.bytes.len());
    }
    fn reference(&mut self, opcode: &[u8], target: Reference) {
        self.put(opcode);
        self.image.refs.push((self.image.bytes.len(), target));
        self.put(&[0; 4]);
    }
    fn call(&mut self, name: &'static str) {
        self.reference(&[0xe8], Reference::External(name))
    }
    fn stop(&mut self, msg: &str) {
        self.reference(
            &[0x48, 0x8d, 0x0d],
            Reference::Data(msg.as_bytes().to_vec()),
        );
        self.put(&[0x48, 0xba]);
        self.put(&(msg.len() as u64).to_le_bytes());
        self.call("accord_stop");
        self.put(&[0x0f, 0x0b]);
    }
    fn guard(&mut self, cc: u8, msg: &str) {
        self.put(&[cc, 24]);
        self.stop(msg);
    }
    fn arithmetic(&mut self, a: Arith, w: Width, remainder: bool, message: &str) {
        match a {
            Arith::Add => self.put(&[0x48, 1, 0xc8]),
            Arith::Sub => self.put(&[0x48, 0x29, 0xc8]),
            Arith::Mul => self.put(&[0x48, 0x0f, 0xaf, 0xc1]),
            Arith::Div => {
                // Nonzero divisor and no MIN / -1, even for remainder.
                self.put(&[0x48, 0x85, 0xc9]);
                self.guard(0x75, message);
                self.put(&[0x48, 0xba]);
                self.put(&(w.min() as i64).to_le_bytes());
                if w != Width::U8 {
                    self.put(&[0x48, 0x39, 0xd0, 0x75, 30, 0x48, 0x83, 0xf9, 0xff]);
                    self.guard(0x75, message);
                }
                self.put(&[0x48, 0x99, 0x48, 0xf7, 0xf9]);
                if remainder {
                    self.put(&[0x48, 0x89, 0xd0]);
                }
                return;
            }
        }
        self.guard(0x71, message);
        match w {
            Width::I64 => {}
            Width::I32 => {
                self.put(&[0x48, 0x63, 0xd0, 0x48, 0x39, 0xd0]);
                self.guard(0x74, message)
            }
            Width::U8 => {
                self.put(&[0x48, 0x3d, 255, 0, 0, 0]);
                self.guard(0x76, message)
            }
        }
    }
}
#[cfg(test)]
fn compile(fs: &[Flow]) -> Result<Image> {
    build(fs, false, None)
}
// Integer division isn't produced by lower today. For synthetic Div
// fixtures only, select quotient or remainder without changing Accord.
fn build(fs: &[Flow], remainder: bool, program: Option<&Program>) -> Result<Image> {
    if program.is_none() {
        check_calls(fs)?;
    }
    let mut out = Writer {
        image: Image {
            refs: vec![],
            scratch: [0, 1, 2],
            arguments: ARGS,
            bytes: vec![],
            layouts: vec![],
            ends: vec![],
            entries: vec![],
            blocks: fs.iter().map(|f| vec![0; f.blocks.len()]).collect(),
            targets: vec![],
        },
        fixups: vec![],
    };
    for (i, f) in fs.iter().enumerate() {
        let l = layout(f, program)?;
        let slot = |v: Value| l.slots[v.0];
        out.image.entries.push(out.image.bytes.len());
        out.put(&[0x55, 0x48, 0x89, 0xe5]);
        // Probe every intervening Windows stack guard page before moving RSP.
        for offset in (4096..=l.frame).step_by(4096) {
            out.put(&[0x85, 0x85]);
            out.put(&(-offset).to_le_bytes());
        }
        out.put(&[0x48, 0x81, 0xec]);
        out.put(&l.frame.to_le_bytes());
        if program.is_some() {
            // Incoming shadow space: result address, counted fold literal,
            // and the traversal's last read error. Never shared by calls.
            out.mem(true, 10, 16);
            out.mem(true, 11, 24);
        }
        for (k, home) in l.flatten(&f.blocks[0].params).enumerate() {
            if let Some(&reg) = ARGS.get(k) {
                out.mem(true, reg, home);
            } else {
                out.mem(false, 0, 16 + 8 * k as i32);
                out.mem(true, 0, home);
            }
        }
        out.end();
        for &Block(b) in &l.order {
            out.image.blocks[i][b] = out.image.bytes.len();
            let block = &f.blocks[b];
            for ins in &block.instructions {
                let Instruction::Define {
                    value,
                    op,
                    operands,
                } = ins
                else {
                    let (Instruction::Retain(v) | Instruction::Release(v)) = ins else {
                        unreachable!()
                    };
                    for (ty, home) in leaves(&f.values[v.0].ty, program)?.iter().zip(l.homes(*v)) {
                        if matches!(ty, Ty::Text | Ty::Bytes | Ty::List(_)) {
                            out.mem(false, 1, home);
                            out.call(match ins {
                                Instruction::Retain(_) => "accord_x64_retain",
                                _ if matches!(ty, Ty::List(_)) => "accord_x64_release_args",
                                _ => "accord_x64_release_text",
                            });
                        }
                    }
                    out.end();
                    continue;
                };
                match op {
                    Op::Length => {
                        require(matches!(
                            f.values[operands[0].0].ty,
                            Ty::Text | Ty::Bytes | Ty::List(_)
                        ))?;
                        out.mem(false, 0, slot(operands[0]));
                        out.put(&[0x48, 0x8b, 0x40, 8]);
                    }
                    Op::Decimal => {
                        out.mem(false, 1, slot(operands[0]));
                        out.call("accord_decimal");
                    }
                    Op::StartsWith | Op::Concat { .. } => {
                        out.mem(false, 1, slot(operands[0]));
                        out.mem(false, 2, slot(operands[1]));
                        if let Op::Concat { message } = op {
                            out.reference(
                                &[0x4c, 0x8d, 5],
                                Reference::Data(message.as_bytes().to_vec()),
                            );
                            out.put(&[0x49, 0xb9]);
                            out.put(&(message.len() as u64).to_le_bytes());
                            out.call("accord_text_concat");
                        } else {
                            out.call("accord_text_starts_with");
                            out.put(&[15, 182, 192]);
                        }
                    }
                    Op::Record { .. } | Op::Variant { .. } => {
                        let ty = &f.values[value.0].ty;
                        if let Op::Variant { place, .. } = op {
                            for (k, home) in l.homes(*value).enumerate() {
                                out.put(&[0xb8]);
                                out.put(&(if k == 0 { *place as u32 } else { 0 }).to_le_bytes());
                                out.mem(true, 0, home);
                            }
                        }
                        for (k, &v) in operands.iter().enumerate() {
                            let at = if let Op::Variant { offsets, .. } = op {
                                offsets[k]
                            } else {
                                k
                            };
                            let first = field_start(ty, at, program)?;
                            for (j, home) in l.homes(v).enumerate() {
                                out.mem(false, 0, home);
                                out.mem(true, 0, slot(*value) - 8 * (first + j) as i32);
                            }
                        }
                        out.end();
                        continue;
                    }
                    Op::Field(at) => {
                        let first = field_start(&f.values[operands[0].0].ty, *at, program)?;
                        for (j, dst) in l.homes(*value).enumerate() {
                            out.mem(false, 0, slot(operands[0]) - 8 * (first + j) as i32);
                            out.mem(true, 0, dst);
                        }
                        out.end();
                        continue;
                    }
                    Op::Order(relation) => {
                        let [x, y] = operands[..] else {
                            return Err("order");
                        };
                        if f.values[x.0].ty == Ty::Text {
                            out.mem(false, 1, slot(x));
                            out.mem(false, 2, slot(y));
                            out.call("accord_x64_text_cmp");
                            out.put(&[72, 133, 192]);
                        } else {
                            require(
                                matches!(f.values[x.0].ty, Ty::Record(_) | Ty::Variant(_))
                                    && !super::ir::counted(
                                        &f.values[x.0].ty,
                                        program.ok_or("aggregate")?,
                                    ),
                            )?;
                            let n = l.widths[x.0];
                            // A differing field jumps directly to SETcc with its flags intact.
                            for k in 0..n {
                                out.mem(false, 0, slot(x) - 8 * k as i32);
                                out.mem(false, 1, slot(y) - 8 * k as i32);
                                out.put(&[72, 57, 200]);
                                if k + 1 < n {
                                    out.put(&[15, 133]);
                                    out.put(&(((n - k - 1) * 23 - 6) as i32).to_le_bytes());
                                }
                            }
                        }
                        let cc = match relation {
                            Relation::Eq => 4,
                            Relation::Ne => 5,
                            Relation::Lt => 12,
                            Relation::Le => 14,
                            Relation::Gt => 15,
                            Relation::Ge => 13,
                            _ => return Err("relation"),
                        };
                        out.put(&[15, 144 + cc, 192, 15, 182, 192]);
                    }
                    Op::Text(t) => {
                        let mut data = vec![0; 8];
                        data.extend((t.chars().count() as u64).to_le_bytes());
                        for c in t.chars() {
                            data.extend((c as u32).to_le_bytes());
                        }
                        out.reference(&[0x48, 0x8d, 0x05], Reference::Data(data));
                    }
                    Op::Runtime(_)
                    | Op::Mark(_)
                    | Op::Close(_)
                    | Op::Chunk
                    | Op::Item
                    | Op::Failure
                    | Op::Null
                    | Op::Enter
                    | Op::Leave
                    | Op::Slice { .. }
                    | Op::Index { .. }
                    | Op::Next
                    | Op::Tally => {
                        out.runtime(op, operands, *value, f, &l)?;
                    }
                    Op::Constant(s) => {
                        let n: i64 = match s.as_str() {
                            "true" => 1,
                            "false" => 0,
                            _ => s.parse().map_err(|_| "literal")?,
                        };
                        out.put(&[0x48, 0xb8]);
                        out.put(&n.to_le_bytes());
                    }
                    Op::Call {
                        code: Code::Function(j),
                        arity,
                        ..
                    }
                    | Op::Fold {
                        code: Code::Function(j),
                        arity,
                        ..
                    }
                    | Op::Run {
                        code: Code::Function(j),
                        arity,
                    } => {
                        require(*arity == operands.len() && *j < fs.len())?;
                        if let Op::Call { message, .. } = op
                            && program.is_some()
                        {
                            out.call("accord_x64_push");
                            out.put(&[0x3d]);
                            out.put(&(MAX_DEPTH as u32).to_le_bytes());
                            out.guard(0x72, message);
                        }
                        for (k, home) in l.flatten(operands).enumerate() {
                            if let Some(&reg) = ARGS.get(k) {
                                out.mem(false, reg, home);
                            } else {
                                out.mem(false, 0, home);
                                out.mem(true, 0, -l.frame + 8 * k as i32);
                            }
                        }
                        if let Op::Fold { text, .. } = op {
                            let mut data = (text.len() as u64).to_le_bytes().to_vec();
                            data.extend(text.as_bytes());
                            out.reference(&[0x4c, 0x8d, 0x1d], Reference::Data(data));
                        }
                        if l.widths[value.0] > 1 {
                            out.address(10, slot(*value));
                        }
                        out.edge(&[0xe8], Target::Entry(*j));
                        if l.widths[value.0] == 1 {
                            out.mem(true, 0, slot(*value));
                        }
                        if matches!(op, Op::Call { .. }) && program.is_some() {
                            out.call("accord_x64_pop");
                        }
                        out.end();
                        continue;
                    }
                    Op::Not => {
                        out.mem(false, 0, slot(operands[0]));
                        out.put(&[0x48, 0x83, 0xf0, 1]);
                    }
                    _ => {
                        let [x, y] = operands[..] else {
                            return Err("binary");
                        };
                        out.mem(false, 0, slot(x));
                        out.mem(false, 1, slot(y));
                        match op {
                            Op::Checked {
                                arith,
                                width,
                                message,
                                ..
                            } => out.arithmetic(*arith, *width, remainder, message),
                            Op::Compare(p) => {
                                let cc = match *p {
                                    "eq" => 4,
                                    "ne" => 5,
                                    "slt" => 12,
                                    "sle" => 14,
                                    "sgt" => 15,
                                    "sge" => 13,
                                    "ult" => 2,
                                    "ule" => 6,
                                    "ugt" => 7,
                                    "uge" => 3,
                                    _ => return Err("predicate"),
                                };
                                out.put(&[
                                    0x48,
                                    0x39,
                                    0xc8,
                                    0x0f,
                                    0x90 + cc,
                                    0xc0,
                                    0x0f,
                                    0xb6,
                                    0xc0,
                                ]);
                            }
                            Op::And => out.put(&[0x48, 0x21, 0xc8]),
                            Op::Or => out.put(&[0x48, 9, 0xc8]),
                            Op::Implies => out.put(&[0x48, 0x83, 0xf0, 1, 0x48, 9, 0xc8]),
                            _ => return Err("unsupported operation"),
                        }
                    }
                }
                out.mem(true, 0, slot(*value));
                out.end();
            }
            match &block.end {
                Terminator::Jump { target, args } => {
                    let tmp = |k: usize| -8 * ((l.words + 1 + k) as i32);
                    for (k, home) in l.flatten(args).enumerate() {
                        out.mem(false, 0, home);
                        out.mem(true, 0, tmp(k));
                    }
                    for (k, home) in l.flatten(&f.blocks[target.0].params).enumerate() {
                        out.mem(false, 0, tmp(k));
                        out.mem(true, 0, home);
                    }
                    out.edge(&[0xe9], Target::Block(i, *target));
                }
                Terminator::Branch {
                    condition,
                    then,
                    otherwise,
                } => {
                    out.mem(false, 0, slot(*condition));
                    out.put(&[0x48, 0x85, 0xc0]);
                    out.edge(&[0x0f, 0x85], Target::Block(i, *then));
                    out.edge(&[0xe9], Target::Block(i, *otherwise));
                }
                Terminator::Return(v) => {
                    if l.widths[v.0] == 1 {
                        out.mem(false, 0, slot(*v));
                    } else {
                        out.mem(false, 2, 16);
                        for (k, home) in l.homes(*v).enumerate() {
                            out.mem(false, 0, home);
                            out.put(&[0x48, 0x89, 0x82]);
                            out.put(&(-8 * (k as i32)).to_le_bytes());
                        }
                    }
                    out.put(&[0x48, 0x81, 0xc4]);
                    out.put(&l.frame.to_le_bytes());
                    out.put(&[0x5d, 0xc3]);
                }
                Terminator::Stop(msg) => out.stop(msg),
                Terminator::Refused { read, noun, rest } => {
                    out.fold_args(1, 2);
                    out.reference(&[0x4c, 0x8d, 5], Reference::Data(noun.as_bytes().to_vec()));
                    out.put(&[0x49, 0xb9]);
                    out.put(&(noun.len() as u64).to_le_bytes());
                    out.mem(false, 0, slot(*read));
                    out.mem(true, 0, 32 - l.frame);
                    out.reference(&[0x48, 0x8d, 5], Reference::Data(rest.as_bytes().to_vec()));
                    out.mem(true, 0, 40 - l.frame);
                    out.put(&[0x48, 0xb8]);
                    out.put(&(rest.len() as u64).to_le_bytes());
                    out.mem(true, 0, 48 - l.frame);
                    out.call("accord_refused");
                    out.put(&[15, 11]);
                }
            }
            out.end();
        }
        out.image.layouts.push(l);
    }
    let mut image = out.image;
    for (at, t) in out.fixups {
        let dest = match t {
            Target::Entry(i) => image.entries[i],
            Target::Block(i, b) => image.blocks[i][b.0],
        };
        image.targets.push(dest);
        let d = i32::try_from(dest as i64 - at as i64 - 4).map_err(|_| "rel32")?;
        image.bytes[at..at + 4].copy_from_slice(&d.to_le_bytes());
    }
    Ok(image)
}
#[cfg(test)]
thread_local! {
    static ALLOCATION_FAULT: std::cell::Cell<fn(&mut Layout)> = const { std::cell::Cell::new(|_| {}) };
}

#[test]
fn faulty_allocator() {
    let (_, fs) = fixture(SOURCE);
    let faults: [fn(&mut Layout); 3] =
        [|l| l.frame -= 16, |l| l.slots.swap(0, 1), |l| l.frame += 16];
    for (i, fault) in faults.into_iter().enumerate() {
        // Keep the bug active during decoding. Calling layout again would
        // endorse both the bad metadata and the matching code bytes.
        let saved = ALLOCATION_FAULT.replace(fault);
        let image = compile(&fs).unwrap();
        assert_eq!(layout(&fs[0], None).unwrap(), image.layouts[0]);
        let verdict = validate(&fs, &image);
        ALLOCATION_FAULT.set(saved);
        assert!(verdict.is_err(), "allocator fault {i}");
    }
}

#[cfg(windows)]
#[test]
fn outgoing_stack_arguments_need_space_beyond_shadow_space() {
    let (_, fs) = fixture(
        "fn caller(x:i64)->i64 { take(a:x,b:x,c:x,d:x,e:x,f:x) }
        fn take(a:i64,b:i64,c:i64,d:i64,e:i64,f:i64)->i64 { e + f }",
    );
    validate(&fs, &compile(&fs).unwrap()).unwrap();
    // Omit the two stack arguments when reserving space in the caller.
    // The callee still reads them at their correct ABI offsets.
    let saved = ALLOCATION_FAULT.replace(|layout| {
        if layout.words == 2 {
            layout.frame = ((layout.words + 1 + 4) * 8).next_multiple_of(16) as i32;
        }
    });
    let image = compile(&fs).unwrap();
    let verdict = validate(&fs, &image);
    ALLOCATION_FAULT.set(saved);
    assert_eq!(
        image.layouts[0].frame,
        layout(&fs[0], None).unwrap().frame - 16
    );
    assert!(verdict.is_err());
}

// Read the instruction stream once. Every claimed destination must
// coincide with the cursor at its IR block or prologue.
struct Decoder<'a> {
    image: &'a Image,
    pc: usize,
    step: usize,
    edge: usize,
    reference: usize,
}
impl Decoder<'_> {
    fn take<const N: usize>(&mut self) -> Result<[u8; N]> {
        let bytes = self
            .image
            .bytes
            .get(self.pc..self.pc + N)
            .ok_or("truncated")?;
        self.pc += N;
        Ok(bytes.try_into().unwrap())
    }
    fn expect<const N: usize>(&mut self, bytes: [u8; N]) -> Result<()> {
        require(self.take::<N>()? == bytes)
    }
    fn end(&mut self) -> Result<()> {
        require(self.image.ends.get(self.step) == Some(&self.pc))?;
        self.step += 1;
        Ok(())
    }
    fn memory(&mut self, opcode: u8, register: u8, offset: i32) -> Result<()> {
        let [rex, op, m] = self.take()?;
        require(matches!(rex, 0x48 | 0x4c) && op == opcode && m & 0xc7 == 0x85)?;
        require(((m >> 3) & 7) | ((rex & 4) << 1) == register)?;
        require(i32::from_le_bytes(self.take()?) == offset)
    }
    fn relative(&mut self, target: usize) -> Result<()> {
        let delta = i32::from_le_bytes(self.take()?);
        require(
            self.pc.checked_add_signed(delta as isize) == Some(target)
                && self.image.targets.get(self.edge) == Some(&target),
        )?;
        self.edge += 1;
        Ok(())
    }
    fn relocation(&mut self) -> Result<&Reference> {
        let pc = self.pc;
        self.expect([0; 4])?;
        let (at, target) = self
            .image
            .refs
            .get(self.reference)
            .ok_or("missing relocation")?;
        require(*at == pc)?;
        self.reference += 1;
        Ok(target)
    }
    fn external(&mut self, name: &str) -> Result<()> {
        self.expect([0xe8])?;
        require(matches!(self.relocation()?,Reference::External(n) if *n==name))
    }
    fn stop(&mut self, msg: &str) -> Result<()> {
        self.expect([0x48, 0x8d, 0x0d])?;
        require(matches!(self.relocation()?,Reference::Data(b) if b==msg.as_bytes()))?;
        self.expect([0x48, 0xba])?;
        require(u64::from_le_bytes(self.take()?) == msg.len() as u64)?;
        self.external("accord_stop")?;
        self.expect([0x0f, 0x0b])
    }
    fn guard(&mut self, condition: u8, msg: &str) -> Result<()> {
        let [jump, skip] = self.take()?;
        let dest = self.pc + skip as usize;
        self.stop(msg)?;
        require(jump == condition && dest == self.pc)
    }
    fn checked(&mut self, a: Arith, w: Width, rem: bool, message: &str) -> Result<()> {
        match a {
            Arith::Div => {
                self.expect([0x48, 0x85, 0xc9])?;
                self.guard(0x75, message)?;
                self.expect([0x48, 0xba])?;
                require(i64::from_le_bytes(self.take()?) as i128 == w.min())?;
                if w != Width::U8 {
                    self.expect([0x48, 0x39, 0xd0, 0x75, 30])?;
                    self.expect([0x48, 0x83, 0xf9, 0xff])?;
                    self.guard(0x75, message)?;
                }
                self.expect([0x48, 0x99])?;
                self.expect([0x48, 0xf7, 0xf9])?;
                if rem {
                    self.expect([0x48, 0x89, 0xd0])?;
                }
                return Ok(());
            }
            Arith::Add => self.expect([0x48, 0x01, 0xc8])?,
            Arith::Sub => self.expect([0x48, 0x29, 0xc8])?,
            Arith::Mul => self.expect([0x48, 0x0f, 0xaf, 0xc1])?,
        }
        self.guard(0x71, message)?;
        match w {
            Width::I64 => Ok(()),
            Width::I32 => {
                self.expect([0x48, 0x63, 0xd0])?;
                self.expect([0x48, 0x39, 0xd0])?;
                self.guard(0x74, message)
            }
            Width::U8 => {
                self.expect([0x48, 0x3d])?;
                require(u32::from_le_bytes(self.take()?) == 255)?;
                self.guard(0x76, message)
            }
        }
    }
    fn binary(&mut self, op: &Op, rem: bool) -> Result<()> {
        match op {
            Op::Checked {
                arith,
                width,
                message,
                ..
            } => self.checked(*arith, *width, rem, message),
            Op::Compare(predicate) => {
                self.expect([0x48, 0x39, 0xc8, 0x0f])?;
                let actual = match self.take()? {
                    [0x94] => "eq",
                    [0x95] => "ne",
                    [0x9c] => "slt",
                    [0x9d] => "sge",
                    [0x9e] => "sle",
                    [0x9f] => "sgt",
                    [0x92] => "ult",
                    [0x93] => "uge",
                    [0x96] => "ule",
                    [0x97] => "ugt",
                    _ => return Err("setcc"),
                };
                require(actual == *predicate)?;
                self.expect([0xc0, 0x0f, 0xb6, 0xc0])
            }
            Op::And => self.expect([0x48, 0x21, 0xc8]),
            Op::Or => self.expect([0x48, 0x09, 0xc8]),
            Op::Implies => {
                self.expect([0x48, 0x83, 0xf0, 1])?;
                self.expect([0x48, 0x09, 0xc8])
            }
            _ => Err("binary"),
        }
    }
}

#[cfg(test)]
fn validate(fs: &[Flow], image: &Image) -> Result<()> {
    decode(fs, image, false, None)
}
fn decode(fs: &[Flow], image: &Image, rem: bool, program: Option<&Program>) -> Result<()> {
    if program.is_none() {
        check_calls(fs)?;
    }
    require(image.scratch == [0, 1, 2] && image.arguments == frame::REGISTERS)?;
    let mut d = Decoder {
        image,
        pc: 0,
        step: 0,
        edge: 0,
        reference: 0,
    };
    require(
        image.entries.len() == fs.len()
            && image.blocks.len() == fs.len()
            && image.layouts.len() == fs.len(),
    )?;
    for (i, f) in fs.iter().enumerate() {
        require(image.entries[i] == d.pc && image.blocks[i].len() == f.blocks.len())?;
        let l = frame::Frame::verify(fs, i, program, &image.blocks[i], &image.layouts[i])?;
        let slot = |v: Value| l.slots[v.0];
        d.expect([0x55])?;
        d.expect([0x48, 0x89, 0xe5])?;
        for page in 1..=l.frame / 4096 {
            d.expect([133, 133])?;
            require(i32::from_le_bytes(d.take()?) == page * (-4096))?;
        }
        d.expect([0x48, 0x81, 0xec])?;
        require(i32::from_le_bytes(d.take()?) == l.frame)?;
        if program.is_some() {
            d.memory(137, 10, 16)?;
            d.memory(137, 11, 24)?;
        }
        for (k, home) in l.flatten(&f.blocks[0].params).enumerate() {
            if k < frame::REGISTERS.len() {
                d.memory(0x89, frame::REGISTERS[k], home)?;
            } else {
                d.memory(0x8b, 0, 48 + 8 * (k as i32 - 4))?;
                d.memory(0x89, 0, home)?;
            }
        }
        d.end()?;
        for &Block(b) in &l.order {
            let block = &f.blocks[b];
            let labels = &image.blocks[i];
            require(labels[b] == d.pc)?;
            for ins in &block.instructions {
                let Instruction::Define {
                    value,
                    op,
                    operands,
                } = ins
                else {
                    let (Instruction::Retain(v) | Instruction::Release(v)) = ins else {
                        return Err("count");
                    };
                    for (k, t) in frame::words(&f.values[v.0].ty, program)?.iter().enumerate() {
                        let symbol = match t {
                            Ty::Text | Ty::Bytes => "accord_x64_release_text",
                            Ty::List(_) => "accord_x64_release_args",
                            _ => continue,
                        };
                        d.memory(139, 1, slot(*v) - 8 * k as i32)?;
                        d.external(if matches!(ins, Instruction::Retain(_)) {
                            "accord_x64_retain"
                        } else {
                            symbol
                        })?;
                    }
                    d.end()?;
                    continue;
                };
                match (op, &operands[..]) {
                    (Op::Length, [x])
                        if matches!(f.values[x.0].ty, Ty::Text | Ty::Bytes | Ty::List(_)) =>
                    {
                        d.memory(0x8b, 0, slot(*x))?;
                        d.expect([72, 139, 64, 8])?;
                    }
                    (Op::Decimal, [x]) => {
                        d.memory(0x8b, 1, slot(*x))?;
                        d.external("accord_decimal")?;
                    }
                    (Op::StartsWith, [x, y]) => {
                        d.memory(139, 1, slot(*x))?;
                        d.memory(139, 2, slot(*y))?;
                        d.external("accord_text_starts_with")?;
                        d.expect([15, 182, 192])?;
                    }
                    (Op::Concat { message }, [x, y]) => {
                        d.memory(139, 1, slot(*x))?;
                        d.memory(139, 2, slot(*y))?;
                        d.expect([76, 141, 5])?;
                        require(
                            matches!(d.relocation()?,Reference::Data(b) if b==message.as_bytes()),
                        )?;
                        d.expect([73, 185])?;
                        require(u64::from_le_bytes(d.take()?) == message.len() as u64)?;
                        d.external("accord_text_concat")?;
                    }
                    (Op::Record { arity }, args) => {
                        require(
                            *arity == args.len() && matches!(f.values[value.0].ty, Ty::Record(_)),
                        )?;
                        let mut homes = l.homes(*value);
                        for (i, &v) in args.iter().enumerate() {
                            frame::field(&f.values[value.0].ty, i, &f.values[v.0].ty, program)?;
                            for source in l.homes(v) {
                                d.memory(139, 0, source)?;
                                d.memory(137, 0, homes.next().ok_or("record width")?)?;
                            }
                        }
                        require(homes.next().is_none())?;
                        d.end()?;
                        continue;
                    }
                    (Op::Variant { place, offsets }, args) => {
                        let Ty::Variant(e) = f.values[value.0].ty else {
                            return Err("variant");
                        };
                        let variants = &program.ok_or("variant")?.enums[e].fields;
                        require(
                            variants
                                .get(*place)
                                .is_some_and(|fields| fields.len() == args.len())
                                && offsets.len() == args.len(),
                        )?;
                        let start = 1 + variants[..*place].iter().map(Vec::len).sum::<usize>();
                        for (k, home) in l.homes(*value).enumerate() {
                            d.expect([184])?;
                            require(
                                u32::from_le_bytes(d.take()?) as usize
                                    == if k == 0 { *place } else { 0 },
                            )?;
                            d.memory(137, 0, home)?;
                        }
                        for (i, (&at, &v)) in offsets.iter().zip(args).enumerate() {
                            require(at == start + i)?;
                            let delta = frame::field(
                                &f.values[value.0].ty,
                                at,
                                &f.values[v.0].ty,
                                program,
                            )?;
                            for (j, home) in l.homes(v).enumerate() {
                                d.memory(139, 0, home)?;
                                d.memory(137, 0, slot(*value) + delta - 8 * j as i32)?;
                            }
                        }
                        d.end()?;
                        continue;
                    }
                    (Op::Field(at), [v]) => {
                        let delta =
                            frame::field(&f.values[v.0].ty, *at, &f.values[value.0].ty, program)?;
                        for (j, home) in l.homes(*value).enumerate() {
                            d.memory(139, 0, slot(*v) + delta - 8 * j as i32)?;
                            d.memory(137, 0, home)?;
                        }
                        d.end()?;
                        continue;
                    }
                    (Op::Order(relation), [x, y]) => {
                        let ty = &f.values[x.0].ty;
                        require(*ty == f.values[y.0].ty)?;
                        if *ty == Ty::Text {
                            d.memory(139, 1, slot(*x))?;
                            d.memory(139, 2, slot(*y))?;
                            d.external("accord_x64_text_cmp")?;
                            d.expect([72, 133, 192])?;
                        } else {
                            require(
                                matches!(ty, Ty::Record(_) | Ty::Variant(_))
                                    && frame::words(ty, program)?
                                        .iter()
                                        .all(|t| matches!(t, Ty::Int(_) | Ty::Bool | Ty::Enum)),
                            )?;
                            let mut target = None;
                            for (k, (a, b)) in l.homes(*x).zip(l.homes(*y)).enumerate() {
                                if k > 0 {
                                    d.expect([15, 133])?;
                                    let delta = i32::from_le_bytes(d.take()?);
                                    let end =
                                        d.pc.checked_add_signed(delta as isize)
                                            .ok_or("order jump")?;
                                    require(*target.get_or_insert(end) == end)?;
                                }
                                d.memory(139, 0, a)?;
                                d.memory(139, 1, b)?;
                                d.expect([72, 57, 200])?;
                            }
                            require(target.is_none_or(|pc| pc == d.pc))?;
                        }
                        d.expect([15])?;
                        let actual = match d.take()? {
                            [148] => Relation::Eq,
                            [149] => Relation::Ne,
                            [156] => Relation::Lt,
                            [157] => Relation::Ge,
                            [158] => Relation::Le,
                            [159] => Relation::Gt,
                            _ => return Err("order condition"),
                        };
                        require(actual == *relation)?;
                        d.expect([192, 15, 182, 192])?;
                    }
                    (Op::Text(t), []) => {
                        d.expect([0x48, 0x8d, 0x05])?;
                        let Reference::Data(data) = d.relocation()? else {
                            return Err("literal relocation");
                        };
                        require(
                            data.len() == 16 + 4 * t.chars().count()
                                && data[..8] == [0; 8]
                                && data[8..16] == (t.chars().count() as u64).to_le_bytes()
                                && data[16..]
                                    .chunks_exact(4)
                                    .zip(t.chars())
                                    .all(|(b, c)| b == (c as u32).to_le_bytes()),
                        )?;
                    }
                    (
                        Op::Runtime(_)
                        | Op::Mark(_)
                        | Op::Close(_)
                        | Op::Chunk
                        | Op::Item
                        | Op::Failure
                        | Op::Null
                        | Op::Enter
                        | Op::Leave
                        | Op::Slice { .. }
                        | Op::Index { .. }
                        | Op::Next
                        | Op::Tally,
                        args,
                    ) => {
                        d.runtime(op, args, *value, f, &l)?;
                    }
                    (Op::Constant(s), []) => {
                        d.expect([0x48, 0xb8])?;
                        let n = i64::from_le_bytes(d.take()?);
                        require(match s.as_str() {
                            "true" => n == 1,
                            "false" => n == 0,
                            _ => s.parse() == Ok(n),
                        })?;
                    }
                    (
                        Op::Call {
                            code: Code::Function(j),
                            arity,
                            ..
                        }
                        | Op::Run {
                            code: Code::Function(j),
                            arity,
                        }
                        | Op::Fold {
                            code: Code::Function(j),
                            arity,
                            ..
                        },
                        args,
                    ) => {
                        require(*arity == args.len())?;
                        if let Op::Call { message, .. } = op
                            && program.is_some()
                        {
                            d.external("accord_x64_push")?;
                            d.expect([61])?;
                            require(u32::from_le_bytes(d.take()?) as usize == MAX_DEPTH)?;
                            d.guard(114, message)?;
                        }
                        for (k, home) in l.flatten(args).enumerate() {
                            if let Some(&r) = frame::REGISTERS.get(k) {
                                d.memory(139, r, home)?;
                            } else {
                                d.memory(139, 0, home)?;
                                d.memory(137, 0, 32 + 8 * (k as i32 - 4) - l.frame)?;
                            }
                        }
                        if let Op::Fold { text, .. } = op {
                            d.expect([76, 141, 29])?;
                            let Reference::Data(data) = d.relocation()? else {
                                return Err("fold literal");
                            };
                            require(
                                data.get(..8) == Some(&(text.len() as u64).to_le_bytes()[..])
                                    && data[8..] == *text.as_bytes(),
                            )?;
                        }
                        if l.widths[value.0] != 1 {
                            d.memory(141, 10, slot(*value))?;
                        }
                        d.expect([232])?;
                        d.relative(image.entries[*j])?;
                        if l.widths[value.0] == 1 {
                            d.memory(137, 0, slot(*value))?;
                        }
                        if program.is_some() && matches!(op, Op::Call { .. }) {
                            d.external("accord_x64_pop")?;
                        }
                        d.end()?;
                        continue;
                    }
                    (Op::Not, [x]) => {
                        d.memory(0x8b, 0, slot(*x))?;
                        d.expect([0x48, 0x83, 0xf0, 1])?;
                    }
                    (_, [x, y]) => {
                        d.memory(0x8b, 0, slot(*x))?;
                        d.memory(0x8b, 1, slot(*y))?;
                        d.binary(op, rem)?;
                    }
                    _ => return Err("operation"),
                }
                d.memory(0x89, 0, slot(*value))?;
                d.end()?;
            }
            match &block.end {
                Terminator::Jump { target, args } => {
                    let mut temp = -8 * l.words as i32;
                    for home in l.flatten(args) {
                        temp -= 8;
                        d.memory(0x8b, 0, home)?;
                        d.memory(0x89, 0, temp)?;
                    }
                    temp = -8 * l.words as i32;
                    for home in l.flatten(&f.blocks[target.0].params) {
                        temp -= 8;
                        d.memory(0x8b, 0, temp)?;
                        d.memory(0x89, 0, home)?;
                    }
                    d.expect([0xe9])?;
                    d.relative(labels[target.0])?;
                }
                Terminator::Branch {
                    condition,
                    then,
                    otherwise,
                } => {
                    d.memory(0x8b, 0, slot(*condition))?;
                    d.expect([0x48, 0x85, 0xc0])?;
                    d.expect([0x0f, 0x85])?;
                    d.relative(labels[then.0])?;
                    d.expect([0xe9])?;
                    d.relative(labels[otherwise.0])?;
                }
                Terminator::Return(v) => {
                    require(f.values[v.0].ty == f.result)?;
                    if l.widths[v.0] == 1 {
                        d.memory(139, 0, slot(*v))?;
                    } else {
                        d.memory(139, 2, 16)?;
                        for (k, home) in l.homes(*v).enumerate() {
                            d.memory(139, 0, home)?;
                            d.expect([72, 137, 130])?;
                            require(i32::from_le_bytes(d.take()?) == -8 * k as i32)?;
                        }
                    }
                    d.expect([0x48, 0x81, 0xc4])?;
                    d.expect(l.frame.to_le_bytes())?;
                    d.expect([0x5d, 0xc3])?;
                }
                Terminator::Stop(msg) => d.stop(msg)?,
                Terminator::Refused { read, noun, rest } => {
                    d.fold()?;
                    d.expect([76, 141, 5])?;
                    d.data(noun)?;
                    d.expect([73, 185])?;
                    d.size(noun)?;
                    d.memory(139, 0, slot(*read))?;
                    d.memory(137, 0, 32 - l.frame)?;
                    d.expect([72, 141, 5])?;
                    d.data(rest)?;
                    d.memory(137, 0, 40 - l.frame)?;
                    d.expect([72, 184])?;
                    d.size(rest)?;
                    d.memory(137, 0, 48 - l.frame)?;
                    d.external("accord_refused")?;
                    d.expect([15, 11])?;
                }
            }
            d.end()?;
        }
    }
    require(
        d.reference == image.refs.len()
            && d.pc == image.bytes.len()
            && d.step == image.ends.len()
            && d.edge == image.targets.len(),
    )
}
#[cfg(windows)]
mod memory {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub(super) fn VirtualAlloc(addr: usize, len: usize, kind: u32, protect: u32) -> usize;
        pub(super) fn VirtualProtect(addr: usize, len: usize, protect: u32, old: &mut u32) -> i32;
        pub(super) fn VirtualFree(addr: usize, len: usize, kind: u32) -> i32;
        pub(super) fn FlushInstructionCache(process: usize, addr: usize, len: usize) -> i32;
        pub(super) fn GetCurrentProcess() -> usize;
    }
}
#[cfg(all(test, windows))]
mod pages {
    use super::memory::{
        FlushInstructionCache, GetCurrentProcess, VirtualAlloc, VirtualFree, VirtualProtect,
    };
    pub(super) unsafe fn allocate(n: usize) -> *mut u8 {
        let p = unsafe { VirtualAlloc(0, n, 0x3000, 4) };
        assert_ne!(p, 0);
        p as *mut u8
    }
    pub(super) unsafe fn seal(p: *mut u8, n: usize) {
        unsafe {
            assert_ne!(VirtualProtect(p as usize, n, 0x20, &mut 0), 0);
            assert_ne!(FlushInstructionCache(GetCurrentProcess(), p as usize, n), 0);
        }
    }
    pub(super) unsafe fn release(p: *mut u8, _: usize) {
        assert_ne!(unsafe { VirtualFree(p as usize, 0, 0x8000) }, 0);
    }
}
#[cfg(unix)]
mod pages {
    use std::ffi::c_void;
    unsafe extern "C" {
        fn mmap(
            addr: *mut c_void,
            len: usize,
            prot: i32,
            flags: i32,
            fd: i32,
            off: i64,
        ) -> *mut c_void;
        fn mprotect(addr: *mut c_void, len: usize, prot: i32) -> i32;
        fn munmap(addr: *mut c_void, len: usize) -> i32;
    }
    pub(super) unsafe fn allocate(n: usize) -> *mut u8 {
        let anon = if cfg!(any(target_os = "linux", target_os = "android")) {
            0x20
        } else {
            0x1000
        };
        let p = unsafe { mmap(std::ptr::null_mut(), n, 3, 2 | anon, -1, 0) };
        assert_ne!(p as isize, -1);
        assert!(!p.is_null());
        p.cast()
    }
    pub(super) unsafe fn seal(p: *mut u8, n: usize) {
        assert_eq!(unsafe { mprotect(p.cast(), n, 5) }, 0);
    }
    pub(super) unsafe fn release(p: *mut u8, n: usize) {
        assert_eq!(unsafe { munmap(p.cast(), n) }, 0);
    }
}
#[cfg(test)]
fn run(bytes: &[u8], x: i64, y: i64) -> i64 {
    // Only validated two-argument fixtures are executed. The private mapping
    // stays alive for the entire call and is never writable while executable.
    unsafe {
        let p = pages::allocate(bytes.len());
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
        pages::seal(p, bytes.len());
        let entry: extern "C" fn(i64, i64) -> i64 = std::mem::transmute(p);
        let result = entry(x, y);
        pages::release(p, bytes.len());
        result
    }
}

#[test]
fn division_and_remainder() {
    let (program, mut fs) = fixture("fn pair(x: i64, y: i64) -> i64 { x + y }");
    let mut f = fs.pop().unwrap().into_inner();
    let Instruction::Define {
        op: Op::Checked { arith, .. },
        ..
    } = &mut f.blocks[0].instructions[0]
    else {
        panic!()
    };
    *arith = Arith::Div;
    let fs = [Flow::check(f, &program).unwrap()];
    for rem in [false, true] {
        let mut image = build(&fs, rem, None).unwrap();
        decode(&fs, &image, rem, None).unwrap();
        // Remove each UD2 in turn, leaving the witness untouched.
        let traps: Vec<_> = image
            .bytes
            .windows(2)
            .enumerate()
            .filter_map(|(i, pair)| (pair == [0x0f, 0x0b]).then_some(i))
            .collect();
        assert_eq!(traps.len(), 2);
        for at in traps {
            image.bytes[at..at + 2].fill(0x90);
            assert!(decode(&fs, &image, rem, None).is_err());
            image.bytes[at..at + 2].copy_from_slice(&[0x0f, 0x0b]);
        }
        for (x, y) in [(-17, 3), (17, -3), (i64::MIN, 1), (1, i64::MIN)] {
            assert_eq!(run(&image.bytes, x, y), if rem { x % y } else { x / y });
        }
    }
}
#[test]
fn timings() {
    use std::{
        hint::black_box,
        io::Write,
        process::{Command, Stdio},
        time::Instant,
    };
    fn mean_us<T>(n: usize, mut f: impl FnMut() -> T) -> f64 {
        black_box(f());
        let start = Instant::now();
        for _ in 0..n {
            black_box(f());
        }
        start.elapsed().as_secs_f64() * 1e6 / n as f64
    }
    // No callees: emit::define would otherwise re-lower them. Both paths
    // start from the same ownership-checked function, with no runtime link.
    let (p, fs) =
        fixture("fn score(x: i64, y: i64) -> i64 { if x < y { (y - x) * 3 } else { x + y } }");
    let direct = || {
        let image = compile(&fs).unwrap();
        validate(&fs, &image).unwrap();
        image
    };
    let llvm = || {
        let mut module = Module::new(&p);
        let body =
            emit::define(&mut module, Code::Function(0), &fs[0], &Default::default()).unwrap();
        let mut ir = module.finish();
        ir.push_str(&body);
        ir
    };
    let ir = llvm();
    println!(
        "E3 mean us (1000 iterations after warmup): direct + validation {:.3}, LLVM IR {:.3}",
        mean_us(1000, direct),
        mean_us(1000, llvm)
    );
    let clang = match super::Clang::from_env() {
        Ok(c) => c,
        Err(e) => {
            assert!(std::env::var_os("CI").is_none(), "{e}");
            eprintln!("clang skipped: {e}");
            return;
        }
    };
    let object = || {
        let mut child = Command::new(&clang.path)
            .args(["-x", "ir", "-O0", "-c", "-", "-o", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(ir.as_bytes())
            .unwrap();
        let result = child.wait_with_output().unwrap();
        assert!(
            result.status.success() && !result.stdout.is_empty(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        result.stdout
    };
    println!(
        "clang {} IR to object including process and pipes (5 iterations after warmup): {:.3} us",
        clang.version,
        mean_us(5, object)
    );
}

// Bound stack use statically for this test JIT. Tail recursion is a jump
// inside one frame. Recursive call graphs need the runtime depth check.
fn check_calls(fs: &[Flow]) -> Result<()> {
    require(!fs.is_empty() && fs.len() <= 128 && fs.len() < crate::syntax::MAX_DEPTH)?;
    fn visit(fs: &[Flow], i: usize, state: &mut [u8]) -> Result<()> {
        match state.get(i) {
            Some(2) => return Ok(()),
            Some(0) => state[i] = 1,
            _ => return Err("recursive or unresolved local call"),
        }
        for b in &fs[i].blocks {
            for ins in &b.instructions {
                if let Instruction::Define {
                    op:
                        Op::Call {
                            code: Code::Function(j),
                            ..
                        },
                    ..
                } = ins
                {
                    visit(fs, *j, state)?;
                }
            }
        }
        state[i] = 2;
        Ok(())
    }
    let mut state = vec![0; fs.len()];
    for i in 0..fs.len() {
        visit(fs, i, &mut state)?;
    }
    Ok(())
}
