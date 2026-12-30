//! Windows x64 runtime calls and their independent byte decoder.
use super::{
    Decoder, Flow, Handles, Layout, Op, Reference, Result, Runtime, Ty, Value, Writer, require,
};

impl Writer {
    pub(super) fn runtime(
        &mut self,
        op: &Op,
        args: &[Value],
        dst: Value,
        f: &Flow,
        l: &Layout,
    ) -> Result<()> {
        let arg = |k: usize| l.slots[args[k].0];
        let result = l.slots[dst.0];
        match op {
            Op::Next => {
                self.mem(false, 0, arg(0));
                self.put(&[0x48, 0xff, 0xc0]);
            }
            Op::Tally => {
                self.mem(false, 0, arg(0));
                self.mem(false, 1, arg(1));
                self.put(&[0x48, 1, 0xc8]);
            }
            Op::Index { message, .. } => {
                self.mem(false, 0, arg(0));
                self.mem(false, 1, arg(1));
                if let Some(message) = message {
                    self.put(&[0x48, 0x3b, 0x48, 8]);
                    self.guard(0x72, message);
                }
                match &f.values[args[0].0].ty {
                    Ty::Bytes => self.put(&[15, 182, 68, 8, 16]),
                    Ty::List(t) if **t == Ty::Text => self.put(&[72, 139, 68, 200, 16]),
                    _ => return Err("index type"),
                }
            }
            Op::Slice { message, to } => {
                self.mem(false, 1, arg(0));
                self.mem(false, 2, arg(1));
                if *to {
                    self.mem(false, 8, arg(2));
                } else {
                    self.put(&[0x45, 0x31, 0xc0]);
                }
                self.put(&[0x41, 0xb9]);
                self.put(&u32::from(!to).to_le_bytes());
                self.reference(
                    &[0x48, 0x8d, 5],
                    Reference::Data(message.as_bytes().to_vec()),
                );
                self.mem(true, 0, 32 - l.frame);
                self.put(&[0x48, 0xb8]);
                self.put(&(message.len() as u64).to_le_bytes());
                self.mem(true, 0, 40 - l.frame);
                self.call("accord_text_slice");
            }
            Op::Null => {
                self.mem(false, 0, arg(0));
                self.put(&[72, 133, 192, 15, 148, 192, 15, 182, 192]);
            }
            Op::Enter => {
                self.fold_args(1, 2);
                self.call("accord_within");
                self.put(&[49, 201]);
                self.call("accord_x64_depth");
            }
            Op::Leave => {
                self.mem(false, 1, arg(0));
                self.call("accord_x64_depth");
                self.put(&[49, 201, 49, 210]);
                self.call("accord_within");
                self.put(&[49, 192]);
            }
            Op::Chunk | Op::Item => {
                self.put(&[49, 192]);
                self.mem(true, 0, 32);
                self.mem(false, 1, arg(0));
                if matches!(op, Op::Chunk) {
                    self.address(2, 32);
                    self.call("accord_chunk");
                } else {
                    self.mem(false, 2, arg(1));
                    self.fold_args(8, 9);
                    self.address(0, 32);
                    self.mem(true, 0, 32 - l.frame);
                    self.call("accord_item");
                }
            }
            Op::Failure => self.mem(false, 0, 32),
            Op::Mark(Handles::Files) => self.call("accord_files_mark"),
            Op::Mark(Handles::Items) => self.call("accord_items_mark"),
            Op::Close(h) => {
                self.mem(false, 1, arg(0));
                self.call(match h {
                    Handles::Files => "accord_files_release",
                    Handles::Items => "accord_items_release",
                    _ => return Err("unsupported handles"),
                });
                self.put(&[49, 192]);
            }
            Op::Runtime(Runtime::StdinChunks) => self.call("accord_stdin_chunks"),
            Op::Runtime(Runtime::Items) => {
                self.mem(false, 1, arg(0));
                self.mem(false, 2, arg(1));
                self.mem(false, 8, arg(2));
                self.call("accord_items");
            }
            Op::Runtime(Runtime::Write(name)) => {
                self.mem(false, 1, arg(0));
                self.call(match *name {
                    "write_stdout" => "accord_write_stdout",
                    "write_stderr" => "accord_write_stderr",
                    _ => return Err("write operation"),
                });
                self.put(&[15, 182, 192]);
            }
            // Accept only the declarations with these tag and field positions.
            Op::Runtime(Runtime::Environment {
                set: 0,
                unset: 1,
                value: 1,
            }) => {
                self.mem(false, 1, arg(0));
                self.call("accord_environment");
                self.mem(true, 0, result - 8);
                self.put(&[72, 133, 192, 15, 148, 192, 15, 182, 192]);
            }
            Op::Runtime(Runtime::OpenFile {
                file: 0,
                missing: 1,
                chunks: 1,
                message: 2,
            }) => {
                self.put(&[49, 192]);
                self.mem(true, 0, result - 16);
                self.mem(false, 1, arg(0));
                self.address(2, result - 16);
                self.call("accord_open_file");
                // CDQ's 64-bit form makes a sign mask. Clear the inactive handle.
                self.put(&[72, 153, 72, 49, 208]);
                self.mem(true, 0, result - 8);
                self.put(&[72, 137, 208, 72, 247, 216]);
            }
            Op::Runtime(Runtime::FileSize {
                regular: 0,
                other: 1,
                unknown: 2,
                bytes: 1,
            }) => {
                self.mem(false, 1, arg(0));
                self.call("accord_file_size");
                // RDX = min(size,0), RAX = max(size,0). Tags are 0, 1 and 2.
                self.put(&[72, 153, 72, 33, 194, 72, 41, 208]);
                self.mem(true, 0, result - 8);
                self.put(&[72, 137, 208, 72, 247, 216]);
            }
            _ => return Err("unsupported runtime operation or result layout"),
        }
        Ok(())
    }
}

impl Decoder<'_> {
    pub(super) fn data(&mut self, expected: &str) -> Result<()> {
        require(matches!(self.relocation()?,Reference::Data(bytes) if bytes==expected.as_bytes()))
    }
    pub(super) fn size(&mut self, s: &str) -> Result<()> {
        require(u64::from_le_bytes(self.take()?) == s.len() as u64)
    }
    pub(super) fn fold(&mut self) -> Result<()> {
        self.memory(139, 1, 24)?;
        self.expect([72, 139, 17])?;
        self.expect([72, 131, 193, 8])
    }
    pub(super) fn runtime(
        &mut self,
        op: &Op,
        args: &[Value],
        dst: Value,
        f: &Flow,
        l: &super::frame::Frame,
    ) -> Result<()> {
        let slot = |v: &Value| l.slots[v.0];
        let result = slot(&dst);
        match (op, args) {
            (Op::Next, [v]) => {
                self.memory(139, 0, slot(v))?;
                self.expect([72, 255, 192])
            }
            (Op::Tally, [n, yes]) => {
                self.memory(139, 0, slot(n))?;
                self.memory(139, 1, slot(yes))?;
                self.expect([72, 1, 200])
            }
            (Op::Index { message, .. }, [seq, k]) => {
                self.memory(139, 0, slot(seq))?;
                self.memory(139, 1, slot(k))?;
                if let Some(msg) = message {
                    self.expect([72, 59, 72, 8])?;
                    self.guard(114, msg)?;
                }
                match (&f.values[seq.0].ty, &f.values[dst.0].ty) {
                    (Ty::Bytes, Ty::Int(super::Width::U8)) => self.expect([15, 182, 68, 8, 16]),
                    (Ty::List(t), Ty::Text) if **t == Ty::Text => {
                        self.expect([72, 139, 68, 200, 16])
                    }
                    _ => Err("index type"),
                }
            }
            (Op::Slice { message, to }, [s, from, end @ ..]) => {
                self.memory(139, 1, slot(s))?;
                self.memory(139, 2, slot(from))?;
                match (to, end) {
                    (true, [upto]) => {
                        self.memory(139, 8, slot(upto))?;
                        self.expect([65, 185, 0, 0, 0, 0])?;
                    }
                    (false, []) => self.expect([69, 49, 192, 65, 185, 1, 0, 0, 0])?,
                    _ => return Err("slice arity"),
                }
                self.expect([72, 141, 5])?;
                self.data(message)?;
                self.memory(137, 0, 32 - l.frame)?;
                self.expect([72, 184])?;
                self.size(message)?;
                self.memory(137, 0, 40 - l.frame)?;
                self.external("accord_text_slice")
            }
            (Op::Null, [v]) => {
                self.memory(139, 0, slot(v))?;
                self.expect([72, 133, 192, 15, 148, 192, 15, 182, 192])
            }
            (Op::Enter, []) => {
                self.fold()?;
                self.external("accord_within")?;
                self.expect([49, 201])?;
                self.external("accord_x64_depth")
            }
            (Op::Leave, [depth]) => {
                self.memory(139, 1, slot(depth))?;
                self.external("accord_x64_depth")?;
                self.expect([49, 201, 49, 210])?;
                self.external("accord_within")?;
                self.expect([49, 192])
            }
            (Op::Chunk, [chunks]) => {
                self.expect([49, 192])?;
                self.memory(137, 0, 32)?;
                self.memory(139, 1, slot(chunks))?;
                self.memory(141, 2, 32)?;
                self.external("accord_chunk")
            }
            (Op::Item, [items, n]) => {
                self.expect([49, 192])?;
                self.memory(137, 0, 32)?;
                self.memory(139, 1, slot(items))?;
                self.memory(139, 2, slot(n))?;
                self.memory(139, 8, 24)?;
                self.expect([77, 139, 8])?;
                self.expect([73, 131, 192, 8])?;
                self.memory(141, 0, 32)?;
                self.memory(137, 0, 32 - l.frame)?;
                self.external("accord_item")
            }
            (Op::Failure, []) => self.memory(139, 0, 32),
            (Op::Mark(Handles::Files), []) => self.external("accord_files_mark"),
            (Op::Mark(Handles::Items), []) => self.external("accord_items_mark"),
            (Op::Close(h), [mark]) => {
                self.memory(139, 1, slot(mark))?;
                match h {
                    Handles::Files => self.external("accord_files_release")?,
                    Handles::Items => self.external("accord_items_release")?,
                    _ => return Err("handles"),
                }
                self.expect([49, 192])
            }
            (Op::Runtime(Runtime::StdinChunks), []) => self.external("accord_stdin_chunks"),
            (Op::Runtime(Runtime::Items), [chunks, separator, limit]) => {
                self.memory(139, 1, slot(chunks))?;
                self.memory(139, 2, slot(separator))?;
                self.memory(139, 8, slot(limit))?;
                self.external("accord_items")
            }
            (Op::Runtime(Runtime::Write(name)), [text]) => {
                self.memory(139, 1, slot(text))?;
                match *name {
                    "write_stdout" => self.external("accord_write_stdout")?,
                    "write_stderr" => self.external("accord_write_stderr")?,
                    _ => return Err("write"),
                }
                self.expect([15, 182, 192])
            }
            (Op::Runtime(Runtime::Environment { set, unset, value }), [key]) => {
                require((*set, *unset, *value, l.widths[dst.0]) == (0, 1, 1, 2))?;
                self.memory(139, 1, slot(key))?;
                self.external("accord_environment")?;
                self.memory(137, 0, result - 8)?;
                self.expect([72, 133, 192, 15, 148, 192, 15, 182, 192])
            }
            (
                Op::Runtime(Runtime::OpenFile {
                    file,
                    missing,
                    chunks,
                    message,
                }),
                [path],
            ) => {
                require((*file, *missing, *chunks, *message, l.widths[dst.0]) == (0, 1, 1, 2, 3))?;
                self.expect([49, 192])?;
                self.memory(137, 0, result - 16)?;
                self.memory(139, 1, slot(path))?;
                self.memory(141, 2, result - 16)?;
                self.external("accord_open_file")?;
                self.expect([72, 153, 72, 49, 208])?;
                self.memory(137, 0, result - 8)?;
                self.expect([72, 137, 208, 72, 247, 216])
            }
            (
                Op::Runtime(Runtime::FileSize {
                    regular,
                    other,
                    unknown,
                    bytes,
                }),
                [path],
            ) => {
                require((*regular, *other, *unknown, *bytes, l.widths[dst.0]) == (0, 1, 2, 1, 2))?;
                self.memory(139, 1, slot(path))?;
                self.external("accord_file_size")?;
                self.expect([72, 153, 72, 33, 194, 72, 41, 208])?;
                self.memory(137, 0, result - 8)?;
                self.expect([72, 137, 208, 72, 247, 216])
            }
            _ => Err("runtime operation"),
        }
    }
}
