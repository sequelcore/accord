//! Whole-program publication. Only a private, verified Native can enter
//! the loader. No object reader, dynamic symbol lookup or file cache.
use super::{Image, Reference, build, decode, reachable, unwind};
use crate::{Diagnostic, Execution, Report, Solvers, Sources, native::Native};
use accord_runtime::x64;
use std::sync::{Arc, Mutex};

const RW: u32 = 4;
const RX: u32 = 0x20;
const READ: u32 = 2;
const PAGE: usize = 4096;

use super::memory::{
    FlushInstructionCache, GetCurrentProcess, VirtualAlloc, VirtualFree, VirtualProtect,
};
#[link(name = "kernel32")]
unsafe extern "system" {
    fn RtlAddFunctionTable(table: usize, count: u32, base: usize) -> u8;
    fn RtlDeleteFunctionTable(table: usize) -> u8;
}

#[cfg(test)]
mod tests;

struct Mapping {
    base: usize,
    table: Option<usize>,
    #[cfg(test)]
    size: usize,
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: unique owner, after the last execution has returned or
        // unwound. Never free a table Windows may still consult.
        unsafe {
            if let Some(table) = self.table
                && RtlDeleteFunctionTable(table) == 0
            {
                std::process::abort();
            }
            if VirtualFree(self.base, 0, 0x8000) == 0 {
                std::process::abort();
            }
        }
    }
}

// The report cannot be supplied by a caller or reused for different code.
struct Verified<'a> {
    native: &'a Native,
    stamp: Arc<[String]>,
}
impl<'a> Verified<'a> {
    fn check(native: &'a Native, solvers: &Solvers) -> Result<Self, Box<Report>> {
        let report = crate::report(&native.program, None, &native.names, solvers);
        if report.permits_execution() {
            let stamp = report.definitions.into_iter().map(|d| d.hash).collect();
            Ok(Self { native, stamp })
        } else {
            Err(Box::new(report))
        }
    }
}

struct Generation {
    mapping: Mapping,
    // Normalized identities of every definition in the verified program.
    _stamp: Arc<[String]>,
}

impl Generation {
    fn execute(&self, args: &[String]) -> Result<u8, String> {
        // SAFETY: the first function is checked main. Only decoded code,
        // with all runtime targets resolved and unwind rows registered, can
        // reach here. This borrow pins the entire image through catch_unwind.
        unsafe {
            x64::run(
                std::mem::transmute::<
                    usize,
                    unsafe extern "C-unwind" fn(*mut accord_runtime::Header) -> i32,
                >(self.mapping.base),
                args,
            )
        }
    }
}

#[derive(Default)]
struct RamRunner(Mutex<Option<Arc<Generation>>>);
impl RamRunner {
    fn publish(
        &self,
        verified: &Verified<'_>,
        solvers: &Solvers,
    ) -> Result<Arc<Generation>, String> {
        let mapping = load(verified.native, solvers)?;
        let generation = Arc::new(Generation {
            mapping,
            _stamp: Arc::clone(&verified.stamp),
        });
        let old = self
            .0
            .lock()
            .map_err(|_| "generation lock poisoned")?
            .replace(Arc::clone(&generation));
        drop(old);
        Ok(generation)
    }
}

pub(crate) fn run(
    sources: &Sources,
    args: &[String],
    solvers: &Solvers,
) -> Result<Execution, Diagnostic> {
    let native = crate::native::program(sources)?;
    let verified = match Verified::check(&native, solvers) {
        Ok(v) => v,
        Err(report) => return Ok(Execution::NotRun(*report)),
    };
    let runner = RamRunner::default();
    let image = runner
        .publish(&verified, solvers)
        .map_err(|e| Diagnostic::new(0, format!("fast_x64_ram: {e}")))?;
    solvers.end_idle();
    Ok(match image.execute(args) {
        Ok(code) => Execution::Exited(code),
        Err(reason) => Execution::Stopped(reason),
    })
}

fn load(native: &Native, solvers: &Solvers) -> Result<Mapping, String> {
    let fs = reachable(native, solvers)?;
    let image = build(&fs, false, Some(&native.program))?;
    #[cfg(test)]
    let image = tests::inject(image);
    decode(&fs, &image, false, Some(&native.program))?;
    install(image)
}

fn rva(n: usize) -> Result<[u8; 4], String> {
    Ok(u32::try_from(n)
        .map_err(|_| "image RVA overflow")?
        .to_le_bytes())
}

fn install(image: Image) -> Result<Mapping, String> {
    let mut bytes = image.bytes;
    let end = bytes.len();
    // Leaf tail jumps bridge rel32 to arbitrary statically linked addresses.
    // They never change RSP and have no unwind state of their own.
    let mut imports = std::collections::BTreeMap::new();
    for (_, target) in &image.refs {
        if let Reference::External(name) = target
            && !imports.contains_key(name)
        {
            let address = x64::symbol(name).ok_or("unknown runtime import")?;
            imports.insert(*name, bytes.len());
            bytes.extend([0xff, 0x25, 0, 0, 0, 0]);
            bytes.extend(address.to_le_bytes());
        }
    }
    let code = bytes.len().next_multiple_of(PAGE);
    bytes.resize(code, 0xcc);
    for (at, target) in &image.refs {
        let dest = match target {
            Reference::External(name) => imports[name],
            Reference::Data(data) => {
                let offset = bytes.len().next_multiple_of(8);
                bytes.resize(offset, 0);
                bytes.extend(data);
                offset
            }
        };
        let delta = i32::try_from(dest as i64 - *at as i64 - 4)
            .map_err(|_| "image displacement overflow")?;
        bytes[*at..*at + 4].copy_from_slice(&delta.to_le_bytes());
    }
    // Re-read every applied displacement, including each import's final VA.
    for (at, target) in &image.refs {
        let next = at + 4;
        let d = i32::from_le_bytes(bytes[*at..next].try_into().map_err(|_| "relocation")?);
        let pos = next
            .checked_add_signed(d as isize)
            .ok_or("bad relocation")?;
        match target {
            Reference::External(name)
                if pos >= end
                    && pos + 14 <= code
                    && bytes[pos..pos + 6] == [255, 37, 0, 0, 0, 0]
                    && bytes[pos + 6..pos + 14]
                        == x64::symbol(name).ok_or("import")?.to_le_bytes() => {}
            Reference::Data(data)
                if pos >= code
                    && pos % 8 == 0
                    && bytes.get(pos..pos + data.len()) == Some(data) => {}
            _ => return Err("invalid resolved target".into()),
        }
    }
    let mut rows = Vec::new();
    bytes.resize(bytes.len().next_multiple_of(4), 0);
    for (i, &start) in image.entries.iter().enumerate() {
        rows.extend(rva(start)?);
        rows.extend(rva(image.entries.get(i + 1).copied().unwrap_or(end))?);
        rows.extend(rva(bytes.len())?);
        unwind(&mut bytes, image.layouts[i].frame);
    }
    let table = bytes.len();
    bytes.extend(rows);
    let count = u32::try_from(image.entries.len()).map_err(|_| "too many functions")?;
    let size = bytes.len().next_multiple_of(PAGE);
    rva(size)?;
    #[cfg(test)]
    tests::ALLOCATIONS.set(tests::ALLOCATIONS.get() + 1);
    // SAFETY: one private reservation. Copy only while RW, then split on
    // page boundaries. No mutable pointer escapes and no page is ever RWX.
    unsafe {
        let base = VirtualAlloc(0, size, 0x3000, RW);
        if base == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let mut mapping = Mapping {
            base,
            table: None,
            #[cfg(test)]
            size,
        };
        #[cfg(test)]
        tests::protection(base, size, RW);
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), base as *mut u8, bytes.len());
        for (at, len, protection) in [(base + code, size - code, READ), (base, code, RX)] {
            let mut old = 0;
            if VirtualProtect(at, len, protection, &mut old) == 0 || old != RW {
                return Err("failed to seal image".into());
            }
            #[cfg(test)]
            tests::protection(at, len, protection);
        }
        if FlushInstructionCache(GetCurrentProcess(), base, code) == 0 {
            return Err("instruction cache flush failed".into());
        }
        if RtlAddFunctionTable(base + table, count, base) == 0 {
            return Err("unwind registration failed".into());
        }
        mapping.table = Some(base + table);
        Ok(mapping)
    }
}
