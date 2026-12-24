//! The runtime linked into every native Accord executable, as one static
//! library built with `panic = "abort"`, and the runtime `accord run` gives
//! the interpreter: both call the same functions here, such as
//! [`write_stdout`] and [`environment`], so the two executors can't drift
//! apart. The executable's C `main` calls [`accord_start`] with the
//! program's compiled `main` and its name; this decodes and checks the
//! arguments as `accord run` does, runs `main` on them and turns its result
//! into the process's exit code. Whatever stops the runtime writes why to standard error and exits 4,
//! the code `accord run` gives a run it can't finish, as does a check the
//! compiled code makes that fails, through [`accord_stop`].
//!
//! A `fold`'s input is a `Chunks`, which compiled code holds as a number:
//! 0 for standard input, then each file [`accord_open_file`] opened. Its
//! loop is compiled code that asks [`accord_chunk`] for each chunk, of at
//! most [`CHUNK`] bytes, as `accord run` reads them with [`next_chunk`].
//! An `Items` is a number too, of the input [`accord_items`] split; both
//! executors split it with [`Splitting`] and check each item with
//! [`item_text`].

//!
//! A `Text`, `Bytes` or a list lives on the heap as a [`Header`] followed by
//! its elements: a `Text`'s code points as `u32`, `Bytes` as `u8`, a list's
//! elements as the compiled code lays them out. The compiled code counts
//! the references to each and frees one when its count reaches zero; a
//! count of 0 marks a literal, which is never counted or freed. The runtime
//! allocates and frees, and counts the values alive: a run that ends with
//! any still allocated, or frees more than it allocated, stops, so a fault
//! in the counts the compiler inserts can't pass unseen.

use std::ffi::{CStr, OsString, c_char, c_void};
use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

mod collections;
pub use collections::{
    CmpFn, MakeNodeFn, PairBuilder, TypeDesc, VecBuilder, accord_pairs_group, accord_pairs_new,
    accord_pairs_push, accord_pairs_sort_gather, accord_vec_freeze, accord_vec_new,
    accord_vec_push,
};
pub mod rat;
pub use rat::{
    RatSum, RawRat, accord_rat_add, accord_rat_cmp, accord_rat_div, accord_rat_format,
    accord_rat_from_i64, accord_rat_mul, accord_rat_neg, accord_rat_parse, accord_rat_ratio,
    accord_rat_sub, accord_rat_sum_finish, accord_rat_sum_new, accord_rat_sum_push,
};
pub mod os;
pub use os::{
    accord_list_dir, accord_make_dir, accord_remove_dir, accord_run_process, accord_sha256,
    accord_temp_dir, accord_utf8, accord_write_file,
};

/// The exit code of a run that couldn't finish.
const STOPPED: i32 = 4;

/// The program's name, which every message about the run starts with.
static PROGRAM: OnceLock<String> = OnceLock::new();

/// The compiled `main`: it takes the arguments, a `List<Text>` it lets go
/// of, and gives its result.
pub type Main = extern "C" fn(args: *mut Header) -> i32;

/// The argument at `index`, counted from 0, as text, or why it isn't valid
/// Unicode.
pub fn decoded(index: usize, given: OsString) -> Result<String, String> {
    given
        .into_string()
        .map_err(|_| format!("argument {} isn't valid Unicode", index + 1))
}

/// Why the argument at `index`, counted from 0, can't be a `Text`, if it
/// can't: a `Text` holds characters up to U+2FFFF, as SMT-LIB's strings do.
pub fn holdable(index: usize, arg: &str) -> Result<(), String> {
    match arg.chars().find(|c| u32::from(*c) > 0x2FFFF) {
        None => Ok(()),
        Some(c) => Err(format!(
            "argument {} holds U+{:X}, beyond U+2FFFF, the last character a `Text` holds",
            index + 1,
            u32::from(c)
        )),
    }
}

/// Writes `text` to standard output and flushes it, so the streams
/// interleave in the order the program wrote them: whether it was written.
pub fn write_stdout(text: &str) -> bool {
    let mut out = std::io::stdout().lock();
    out.write_all(text.as_bytes())
        .and_then(|()| out.flush())
        .is_ok()
}

/// Writes `text` to standard error and flushes it: whether it was written.
pub fn write_stderr(text: &str) -> bool {
    let mut err = std::io::stderr().lock();
    err.write_all(text.as_bytes())
        .and_then(|()| err.flush())
        .is_ok()
}

/// The value of the environment variable `name`, `None` when it isn't set
/// or no variable can have that name. A value that isn't Unicode has each
/// malformed part replaced with U+FFFD.
pub fn environment(name: &str) -> Option<String> {
    // No variable can have such a name, and `var_os` may panic on one.
    if name.is_empty() || name.contains(['=', '\0']) {
        return None;
    }
    std::env::var_os(name).map(|value| value.to_string_lossy().into_owned())
}

/// How many bytes a chunk holds at most.
pub const CHUNK: usize = 64 * 1024;

/// Why a file can't be opened or read: for the usual reasons, the words
/// C's `strerror` gives them on every system, as `wc` and the other Unix
/// tools print them; else the operating system's, each character beyond
/// U+2FFFF, which a `Text` doesn't hold, replaced with U+FFFD.
pub fn failure(error: &std::io::Error) -> String {
    match error.kind() {
        ErrorKind::NotFound => "No such file or directory".to_string(),
        ErrorKind::PermissionDenied => "Permission denied".to_string(),
        ErrorKind::IsADirectory => "Is a directory".to_string(),
        _ => error
            .to_string()
            .chars()
            .map(|c| {
                if u32::from(c) > 0x2FFFF {
                    '\u{FFFD}'
                } else {
                    c
                }
            })
            .collect(),
    }
}

/// The next chunk `input` gives, of at most [`CHUNK`] bytes, `None` at its
/// end, or why it can't be read.
pub fn next_chunk(input: &mut impl Read) -> Result<Option<Vec<u8>>, String> {
    let mut buffer = vec![0; CHUNK];
    loop {
        match input.read(&mut buffer) {
            Ok(0) => return Ok(None),
            Ok(read) => {
                buffer.truncate(read);
                return Ok(Some(buffer));
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(failure(&error)),
        }
    }
}

/// A file a `Chunks` reads, whose handle is closed once its end is read,
/// so a program that reads many files to their ends holds no more of the
/// system's handles than one that reads one. A `Chunks` can be copied, and
/// a read after the end, through any copy, finds the input ended still, as
/// the TypeScript runtime does. A file not read to its end stays open
/// until the function that opened it returns, since a copy of its `Chunks`
/// may read on until then, and is closed with [`OpenFile::close`].
pub struct OpenFile(Option<File>);

impl OpenFile {
    pub fn new(file: File) -> Self {
        OpenFile(Some(file))
    }

    /// Closes the file if it is still open; a read after gives `None`.
    /// Closing a file only read can't lose anything, so a failure to close
    /// it is ignored, as dropping a [`File`] ignores it.
    pub fn close(&mut self) {
        self.0 = None;
    }

    /// [`next_chunk`] of the file; `None` at its end and after.
    pub fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, String> {
        let Some(file) = &mut self.0 else {
            return Ok(None);
        };
        let chunk = next_chunk(file);
        if matches!(chunk, Ok(None)) {
            self.0 = None;
        }
        chunk
    }

    /// Reads up to `len` bytes directly into `dst` (which may be uninitialized),
    /// returning `0` at EOF and closing the file handle.
    ///
    /// # Safety
    ///
    /// `dst` must be writable for `len` bytes.
    #[cfg(any(unix, windows))]
    unsafe fn read_raw(&mut self, dst: *mut c_void, len: usize) -> Result<usize, String> {
        let Some(file) = &mut self.0 else {
            return Ok(0);
        };
        let res = unsafe { raw_file_read(file, dst, len) };
        if matches!(res, Ok(0)) {
            self.0 = None;
        }
        res
    }
}

#[cfg(unix)]
unsafe fn raw_file_read(file: &mut File, dst: *mut c_void, len: usize) -> Result<usize, String> {
    use std::os::fd::AsRawFd;
    unsafe extern "C" {
        fn read(fd: i32, buf: *mut c_void, count: usize) -> isize;
    }
    let fd = file.as_raw_fd();
    loop {
        let n = unsafe { read(fd, dst, len) };
        if n >= 0 {
            return Ok(n as usize);
        }
        let err = std::io::Error::last_os_error();
        if err.kind() == ErrorKind::Interrupted {
            continue;
        }
        return Err(failure(&err));
    }
}

#[cfg(windows)]
unsafe fn raw_file_read(file: &mut File, dst: *mut c_void, len: usize) -> Result<usize, String> {
    use std::os::windows::io::AsRawHandle;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn ReadFile(
            h_file: *mut c_void,
            lp_buffer: *mut c_void,
            n_number_of_bytes_to_read: u32,
            lp_number_of_bytes_read: *mut u32,
            lp_overlapped: *mut c_void,
        ) -> i32;
    }
    const ERROR_BROKEN_PIPE: i32 = 109;
    let mut read = 0u32;
    let ok = unsafe {
        ReadFile(
            file.as_raw_handle(),
            dst,
            len.min(u32::MAX as usize) as u32,
            &mut read,
            std::ptr::null_mut(),
        )
    };
    if ok != 0 {
        return Ok(read as usize);
    }
    let err = std::io::Error::last_os_error();
    if err.raw_os_error() == Some(ERROR_BROKEN_PIPE) {
        return Ok(0);
    }
    Err(failure(&err))
}

/// What `file_size` says of a path.
#[derive(Debug, PartialEq)]
pub enum FileSize {
    /// A regular file, of this many bytes.
    Regular(u64),
    /// A folder or a device.
    Other,
    /// Nothing that can be looked at.
    Unknown,
}

/// Looks at `path` without reading it.
pub fn file_size(path: &str) -> FileSize {
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_file() => FileSize::Regular(meta.len()),
        Ok(_) => FileSize::Other,
        Err(_) => FileSize::Unknown,
    }
}

/// The exit code `main`'s result gives, or why it gives none: an exit code
/// runs from 0 to 255.
pub fn exit_code(result: i32) -> Result<u8, String> {
    u8::try_from(result).map_err(|_| {
        format!("`main` gave {result}, which isn't an exit code: those run from 0 to 255")
    })
}

/// Writes `program: reason` to standard error. A write that fails can't be
/// reported anywhere else, and the exit code already says the run stopped.
fn report(program: &str, reason: &str) {
    let _ = writeln!(std::io::stderr().lock(), "{program}: {reason}");
}

/// Runs `main` and gives the process's exit code: its result, or 4 when the
/// result isn't an exit code or the runtime stops, each saying why on
/// standard error after `program`, the name of the Accord file or folder.
///
/// # Safety
///
/// `program` must point to a NUL-terminated string that lives as long as the
/// process.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_start(main: Main, program: *const c_char) -> i32 {
    // SAFETY: the caller passes a NUL-terminated string that lives as long
    // as the process.
    let program = unsafe { CStr::from_ptr(program) }
        .to_string_lossy()
        .into_owned();
    let _ = PROGRAM.set(program.clone());
    let named = program.clone();
    std::panic::set_hook(Box::new(move |info| {
        report(&named, &format!("the native runtime stopped: {info}"));
        std::process::exit(STOPPED);
    }));
    let mut texts = Vec::new();
    for (index, given) in std::env::args_os().skip(1).enumerate() {
        match decoded(index, given).and_then(|arg| holdable(index, &arg).map(|()| arg)) {
            Ok(arg) => texts.push(arg),
            Err(reason) => {
                report(&program, &reason);
                return STOPPED;
            }
        }
    }
    let result = main(list(texts.iter().map(|arg| owned(arg))));
    let alive = ALIVE.load(Ordering::Relaxed);
    if alive != 0 {
        report(
            &program,
            &format!("the native runtime stopped: values never freed: {alive}"),
        );
        return STOPPED;
    }
    match exit_code(result) {
        Ok(code) => i32::from(code),
        Err(reason) => {
            report(&program, &reason);
            STOPPED
        }
    }
}

/// Stops the run: writes `program: message` to standard error and exits 4.
/// The compiled code calls it when a check fails, such as an operation
/// that overflows, with the interpreter's words for it. It never returns,
/// which the IR declares (`noreturn`) and this type checks.
///
/// # Safety
///
/// `message` must point to `length` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_stop(message: *const u8, length: usize) -> ! {
    // SAFETY: the caller passes `length` bytes of UTF-8 at `message`.
    let message = String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(message, length) });
    stop_within(&message);
}

/// Stops the run with `message`, after the `fold` running, if one is, as
/// the interpreter names it.
fn stop_within(message: &str) -> ! {
    let program = PROGRAM.get().map_or("", String::as_str);
    let within = WITHIN.lock().unwrap_or_else(PoisonError::into_inner);
    match within.as_deref() {
        Some(fold) => report(program, &format!("`{fold}`: {message}")),
        None => report(program, message),
    }
    std::process::exit(STOPPED);
}

/// The `fold` whose machine is running, as written, if one is: a stop
/// inside its init or its events names it, as the interpreter's does.
static WITHIN: Mutex<Option<String>> = Mutex::new(None);

/// Records that the `fold` written as the `length` bytes at `fold` runs its
/// machine from here on, or, for a null `fold`, that none does.
///
/// # Safety
///
/// `fold` must be null or point to `length` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_within(fold: *const u8, length: usize) {
    let fold = (!fold.is_null()).then(|| {
        // SAFETY: the caller passes `length` bytes of UTF-8 at `fold`.
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(fold, length) }).into_owned()
    });
    *WITHIN.lock().unwrap_or_else(PoisonError::into_inner) = fold;
}

/// The `length` bytes of UTF-8 at `text`.
///
/// # Safety
///
/// `text` must point to `length` bytes of UTF-8.
unsafe fn utf8<'a>(text: *const u8, length: usize) -> std::borrow::Cow<'a, str> {
    // SAFETY: the caller passes `length` bytes at `text`.
    String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(text, length) })
}

/// Stops the run because what a `fold` read, its `noun` number `read`,
/// breaks the `requires` of what takes it, as `rest` says: `` `fold`: chunk
/// 2 breaks `requires …` of `take` ``.
///
/// # Safety
///
/// Each of `fold`, `noun` and `rest` must point to as many bytes of UTF-8
/// as the length after it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_refused(
    fold: *const u8,
    fold_length: usize,
    noun: *const u8,
    noun_length: usize,
    read: i64,
    rest: *const u8,
    rest_length: usize,
) {
    // SAFETY: the caller passes the three texts.
    let (fold, noun, rest) = unsafe {
        (
            utf8(fold, fold_length),
            utf8(noun, noun_length),
            utf8(rest, rest_length),
        )
    };
    let program = PROGRAM.get().map_or("", String::as_str);
    report(program, &format!("`{fold}`: {noun} {read}{rest}"));
    std::process::exit(STOPPED);
}

/// The files `open_file` opened, whose chunks a `fold` reads: `Chunks` `k`
/// is the file at `k - 1` here, and `Chunks` 0 standard input.
static FILES: Mutex<Vec<OpenFile>> = Mutex::new(Vec::new());

/// The chunks of standard input.
#[unsafe(no_mangle)]
pub extern "C" fn accord_stdin_chunks() -> i64 {
    0
}

/// [`File::open`] for compiled code: the opened file's `Chunks`, or -1
/// with why it can't be opened, a new `Text`, written to `message`. `path`
/// stays the caller's.
///
/// # Safety
///
/// `path` must be a `Text`, and `message` writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_open_file(path: *const Header, message: *mut *mut Header) -> i64 {
    // SAFETY: the caller passes a `Text`.
    match File::open(unsafe { borrowed(path) }) {
        Ok(file) => {
            let mut files = FILES.lock().unwrap_or_else(PoisonError::into_inner);
            files.push(OpenFile::new(file));
            files.len() as i64
        }
        Err(error) => {
            // SAFETY: the caller passes somewhere to write.
            unsafe { message.write(owned(&failure(&error))) };
            -1
        }
    }
}

/// Where the files opened from now on start in [`FILES`]: compiled code
/// takes it when a function that may open files starts, and gives it to
/// [`accord_files_release`] when it returns.
#[unsafe(no_mangle)]
pub extern "C" fn accord_files_mark() -> i64 {
    FILES.lock().unwrap_or_else(PoisonError::into_inner).len() as i64
}

/// Closes every file opened since `mark` that is still open: the function
/// that opened them has returned, and no function gives an input back.
#[unsafe(no_mangle)]
pub extern "C" fn accord_files_release(mark: i64) {
    let mut files = FILES.lock().unwrap_or_else(PoisonError::into_inner);
    let start = usize::try_from(mark).unwrap_or(0).min(files.len());
    files[start..].iter_mut().for_each(OpenFile::close);
}

/// [`file_size`] for compiled code: a regular file's size, -1 for
/// [`FileSize::Other`] and -2 for [`FileSize::Unknown`]. A size an `i64`
/// doesn't hold stops the run. `path` stays the caller's.
///
/// # Safety
///
/// `path` must be a `Text`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_file_size(path: *const Header) -> i64 {
    // SAFETY: the caller passes a `Text`.
    let path = unsafe { borrowed(path) };
    match file_size(&path) {
        FileSize::Regular(bytes) => i64::try_from(bytes).unwrap_or_else(|_| {
            halt(&format!(
                "`{path}` holds {bytes} bytes, more than an `i64` holds"
            ))
        }),
        FileSize::Other => -1,
        FileSize::Unknown => -2,
    }
}

/// The next chunk of `chunks`, the number compiled code holds it as.
fn read_chunk(chunks: i64) -> Result<Option<Vec<u8>>, String> {
    if chunks == 0 {
        return next_chunk(&mut std::io::stdin().lock());
    }
    let mut files = FILES.lock().unwrap_or_else(PoisonError::into_inner);
    let file = usize::try_from(chunks - 1)
        .ok()
        .and_then(|k| files.get_mut(k));
    match file {
        Some(file) => file.next_chunk(),
        None => halt(&format!("no chunks {chunks}")),
    }
}

/// The next chunk of `chunks`, as new `Bytes`; null at the input's end, or
/// null with why it can't be read, a new `Text`, written to `message`.
///
/// # Safety
///
/// `message` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_chunk(chunks: i64, message: *mut *mut Header) -> *mut Header {
    #[cfg(any(unix, windows))]
    if chunks > 0 {
        let mut files = FILES.lock().unwrap_or_else(PoisonError::into_inner);
        let file = usize::try_from(chunks - 1)
            .ok()
            .and_then(|k| files.get_mut(k));
        let Some(file) = file else {
            halt(&format!("no chunks {chunks}"));
        };
        if file.0.is_none() {
            return std::ptr::null_mut();
        }
        let value = accord_alloc(CHUNK as i64, 1);
        // SAFETY: `accord_alloc` allocated `CHUNK` writable bytes after `Header`.
        let res = unsafe { file.read_raw(value.add(1).cast::<c_void>(), CHUNK) };
        return match res {
            Ok(0) => {
                unsafe { accord_free(value) };
                std::ptr::null_mut()
            }
            Ok(n) => {
                unsafe { (*value).length = n as i64 };
                value
            }
            Err(reason) => {
                unsafe {
                    accord_free(value);
                    message.write(owned(&reason));
                }
                std::ptr::null_mut()
            }
        };
    }
    match read_chunk(chunks) {
        Ok(Some(bytes)) => {
            let value = accord_alloc(bytes.len() as i64, 1);
            // SAFETY: `accord_alloc` gave room for every byte after the
            // header.
            unsafe {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), value.add(1).cast(), bytes.len());
            }
            value
        }
        Ok(None) => std::ptr::null_mut(),
        Err(reason) => {
            // SAFETY: the caller passes somewhere to write.
            unsafe { message.write(owned(&reason)) };
            std::ptr::null_mut()
        }
    }
}

/// An input split into items at each `separator` byte, which is dropped: a
/// separator at the end starts no empty item. It holds the bytes read past
/// the last item given.
pub struct Splitting {
    separator: u8,
    pending: Vec<u8>,
    /// Where the bytes not yet given start in `pending`.
    start: usize,
    ended: bool,
}

impl Splitting {
    pub fn new(separator: u8) -> Self {
        Splitting {
            separator,
            pending: Vec::new(),
            start: 0,
            ended: false,
        }
    }

    /// The next item, reading chunks from `chunk` as it needs them; `None`
    /// once the input has ended, or why a chunk can't be read.
    pub fn next(
        &mut self,
        mut chunk: impl FnMut() -> Result<Option<Vec<u8>>, String>,
    ) -> Result<Option<Vec<u8>>, String> {
        loop {
            let rest = &self.pending[self.start..];
            if let Some(end) = rest.iter().position(|b| *b == self.separator) {
                let item = rest[..end].to_vec();
                self.start += end + 1;
                return Ok(Some(item));
            }
            if self.ended {
                let item = rest.to_vec();
                self.pending.clear();
                self.start = 0;
                return Ok((!item.is_empty()).then_some(item));
            }
            match chunk()? {
                Some(bytes) => {
                    self.pending.drain(..self.start);
                    self.start = 0;
                    self.pending.extend(bytes);
                }
                None => self.ended = true,
            }
        }
    }
}

/// `bytes`, item number `read` of a `fold`, as text, or why it can't be a
/// `Text`: it must be UTF-8, with no character beyond U+2FFFF.
pub fn item_text(read: i64, bytes: Vec<u8>) -> Result<String, String> {
    let item = String::from_utf8(bytes).map_err(|_| format!("item {read} isn't UTF-8"))?;
    match item.chars().find(|c| u32::from(*c) > 0x2FFFF) {
        None => Ok(item),
        Some(c) => Err(format!(
            "item {read} holds U+{:X}, beyond U+2FFFF, the last character a `Text` holds",
            u32::from(c)
        )),
    }
}

/// The inputs `items` split: `Items` `k` is the one at `k` here, with the
/// `Chunks` it reads.
static ITEMS: Mutex<Vec<(i64, Splitting)>> = Mutex::new(Vec::new());

/// The items of `chunks`, split at each `separator` byte.
#[unsafe(no_mangle)]
pub extern "C" fn accord_items(chunks: i64, separator: u8) -> i64 {
    let mut items = ITEMS.lock().unwrap_or_else(PoisonError::into_inner);
    items.push((chunks, Splitting::new(separator)));
    items.len() as i64 - 1
}

/// The next item of `items`, as a new `Text`: item number `read` of the
/// `fold` written as the `fold_length` bytes at `fold`, which an item that
/// can't be a `Text` stops, naming it. Null at the input's end, or null
/// with why a chunk can't be read, a new `Text`, written to `message`.
///
/// # Safety
///
/// `fold` must point to `fold_length` bytes of UTF-8, and `message` be
/// writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_item(
    items: i64,
    read: i64,
    fold: *const u8,
    fold_length: usize,
    message: *mut *mut Header,
) -> *mut Header {
    let next = {
        let mut all = ITEMS.lock().unwrap_or_else(PoisonError::into_inner);
        let Some((chunks, split)) = usize::try_from(items).ok().and_then(|k| all.get_mut(k)) else {
            halt(&format!("no items {items}"));
        };
        let chunks = *chunks;
        split.next(|| read_chunk(chunks))
    };
    match next {
        Ok(Some(bytes)) => match item_text(read, bytes) {
            Ok(item) => owned(&item),
            Err(reason) => {
                // SAFETY: the caller passes the `fold`.
                let fold = unsafe { utf8(fold, fold_length) };
                let program = PROGRAM.get().map_or("", String::as_str);
                report(program, &format!("`{fold}`: {reason}"));
                std::process::exit(STOPPED);
            }
        },
        Ok(None) => std::ptr::null_mut(),
        Err(reason) => {
            // SAFETY: the caller passes somewhere to write.
            unsafe { message.write(owned(&reason)) };
            std::ptr::null_mut()
        }
    }
}

/// Stops the run because the runtime itself can't go on.
fn halt(reason: &str) -> ! {
    let program = PROGRAM.get().map_or("", String::as_str);
    report(program, &format!("the native runtime stopped: {reason}"));
    std::process::exit(STOPPED);
}

/// What every value on the heap starts with: its count of references, 0
/// for a literal, and how many elements follow.
#[repr(C)]
pub struct Header {
    pub count: i64,
    pub length: i64,
}

/// The values allocated and not yet freed.
static ALIVE: AtomicI64 = AtomicI64::new(0);

/// The most code points a `Text` holds, as `accord run` counts them.
const MAX_TEXT_LENGTH: i64 = 9_007_199_254_740_991;

unsafe extern "C" {
    fn malloc(size: usize) -> *mut c_void;
    fn free(pointer: *mut c_void);
}

/// A value of `length` elements of `size` bytes each, counted once, its
/// elements not yet written. A value too large to allocate stops the run.
#[unsafe(no_mangle)]
pub extern "C" fn accord_alloc(length: i64, size: i64) -> *mut Header {
    let bytes = usize::try_from(length)
        .ok()
        .zip(usize::try_from(size).ok())
        .and_then(|(length, size)| length.checked_mul(size))
        .and_then(|elements| elements.checked_add(size_of::<Header>()));
    let Some(bytes) = bytes else {
        halt(&format!(
            "a value of {length} elements is too large to allocate"
        ));
    };
    // SAFETY: `malloc` takes any size and gives null or memory of that size,
    // aligned for any type.
    let header = unsafe { malloc(bytes) }.cast::<Header>();
    if header.is_null() {
        halt(&format!("out of memory allocating {bytes} bytes"));
    }
    // SAFETY: `header` points to at least `size_of::<Header>()` bytes.
    unsafe { header.write(Header { count: 1, length }) };
    ALIVE.fetch_add(1, Ordering::Relaxed);
    header
}

/// Frees a value whose count reached zero.
///
/// # Safety
///
/// `value` must come from [`accord_alloc`] and not have been freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_free(value: *mut Header) {
    if ALIVE.fetch_sub(1, Ordering::Relaxed) <= 0 {
        halt("a value was freed more often than allocated");
    }
    // SAFETY: the caller passes memory `malloc` gave, freed once.
    unsafe { free(value.cast()) };
}

/// The elements after `value`'s header.
///
/// # Safety
///
/// `value` must point to a header followed by `length` elements of `T`.
unsafe fn elements<'a, T>(value: *const Header) -> &'a [T] {
    // SAFETY: the caller passes a header followed by its elements; a length
    // is never negative.
    unsafe {
        let length = (*value).length as usize;
        std::slice::from_raw_parts(value.add(1).cast::<T>(), length)
    }
}

/// A new `Text` holding `code_points`.
fn text(code_points: impl ExactSizeIterator<Item = u32>) -> *mut Header {
    let length = code_points.len() as i64;
    let value = accord_alloc(length, 4);
    // SAFETY: `accord_alloc` gave room for `length` code points after the
    // header.
    let start = unsafe { value.add(1).cast::<u32>() };
    for (at, c) in code_points.enumerate() {
        // SAFETY: `at` is below `length`.
        unsafe { start.add(at).write(c) };
    }
    value
}

/// `s` as a new `Text`.
fn owned(s: &str) -> *mut Header {
    text(s.chars().map(u32::from).collect::<Vec<_>>().into_iter())
}

/// A new list holding `items`, values on the heap whose references it takes.
fn list(items: impl ExactSizeIterator<Item = *mut Header>) -> *mut Header {
    let value = accord_alloc(items.len() as i64, size_of::<*mut Header>() as i64);
    // SAFETY: `accord_alloc` gave room for every item after the header.
    let start = unsafe { value.add(1).cast::<*mut Header>() };
    for (at, item) in items.enumerate() {
        // SAFETY: `at` is below the list's length.
        unsafe { start.add(at).write(item) };
    }
    value
}

/// `t`'s code points as Rust text. A `Text` holds only characters, so the
/// replacement is never needed.
///
/// # Safety
///
/// `t` must be a `Text`.
unsafe fn borrowed(t: *const Header) -> String {
    // SAFETY: the caller passes a `Text`.
    unsafe { elements::<u32>(t) }
        .iter()
        .map(|&c| char::from_u32(c).unwrap_or('\u{FFFD}'))
        .collect()
}

/// [`write_stdout`] for compiled code: 1 when `text` was written, 0
/// otherwise. `text` stays the caller's.
///
/// # Safety
///
/// `text` must be a `Text`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_write_stdout(text: *const Header) -> u8 {
    // SAFETY: the caller passes a `Text`.
    u8::from(write_stdout(&unsafe { borrowed(text) }))
}

/// [`write_stderr`] for compiled code: 1 when `text` was written, 0
/// otherwise. `text` stays the caller's.
///
/// # Safety
///
/// `text` must be a `Text`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_write_stderr(text: *const Header) -> u8 {
    // SAFETY: the caller passes a `Text`.
    u8::from(write_stderr(&unsafe { borrowed(text) }))
}

/// [`environment`] for compiled code: the value as a new `Text`, or null
/// when the variable isn't set. `name` stays the caller's.
///
/// # Safety
///
/// `name` must be a `Text`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_environment(name: *const Header) -> *mut Header {
    // SAFETY: the caller passes a `Text`.
    match environment(&unsafe { borrowed(name) }) {
        Some(value) => owned(&value),
        None => std::ptr::null_mut(),
    }
}

/// `a` followed by `b`, a new `Text`; one longer than a `Text` holds stops
/// the run with `message`.
///
/// # Safety
///
/// `a` and `b` must be `Text`s, and `message` point to `length` bytes of
/// UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_text_concat(
    a: *const Header,
    b: *const Header,
    message: *const u8,
    length: usize,
) -> *mut Header {
    // SAFETY: the caller passes two `Text`s.
    let (a, b) = unsafe { (elements::<u32>(a), elements::<u32>(b)) };
    if (a.len() + b.len()) as i64 > MAX_TEXT_LENGTH {
        // SAFETY: the caller passes the message.
        unsafe { accord_stop(message, length) };
    }
    text(a.iter().chain(b).copied().collect::<Vec<_>>().into_iter())
}

/// The code points of `t` from `from` up to `to`, not included, or only
/// the one at `from` when `one` isn't 0, as a new `Text`; bounds outside
/// the text stop the run with `message`.
///
/// # Safety
///
/// `t` must be a `Text`, and `message` point to `length` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_text_slice(
    t: *const Header,
    from: i64,
    to: i64,
    one: i64,
    message: *const u8,
    length: usize,
) -> *mut Header {
    // SAFETY: the caller passes a `Text`.
    let code_points = unsafe { elements::<u32>(t) };
    let (from, to) = (
        i128::from(from),
        if one != 0 {
            i128::from(from) + 1
        } else {
            i128::from(to)
        },
    );
    if !(0 <= from && from <= to && to <= code_points.len() as i128) {
        // SAFETY: the caller passes the message.
        unsafe { accord_stop(message, length) };
    }
    text(code_points[from as usize..to as usize].iter().copied())
}

/// Whether `t` begins with `prefix`: 1 when it does, 0 otherwise.
///
/// # Safety
///
/// `t` and `prefix` must be `Text`s.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_text_starts_with(t: *const Header, prefix: *const Header) -> u8 {
    // SAFETY: the caller passes two `Text`s.
    let (t, prefix) = unsafe { (elements::<u32>(t), elements::<u32>(prefix)) };
    u8::from(t.starts_with(prefix))
}

/// `n`'s decimal text, as a new `Text`.
#[unsafe(no_mangle)]
pub extern "C" fn accord_decimal(n: i64) -> *mut Header {
    let digits = n.to_string();
    text(
        digits
            .chars()
            .map(u32::from)
            .collect::<Vec<_>>()
            .into_iter(),
    )
}

#[cfg(test)]
mod tests {
    use super::{
        CHUNK, Header, OpenFile, Splitting, accord_alloc, accord_decimal, accord_free,
        accord_text_concat, accord_text_slice, accord_text_starts_with, decoded, elements,
        exit_code, failure, holdable, item_text, next_chunk, text,
    };

    fn read(value: *const Header) -> String {
        // SAFETY: every value here is a `Text` the runtime made.
        unsafe { elements::<u32>(value) }
            .iter()
            .map(|&c| char::from_u32(c).expect("a code point"))
            .collect()
    }

    fn made(s: &str) -> *mut Header {
        text(s.chars().map(u32::from).collect::<Vec<_>>().into_iter())
    }

    #[test]
    fn texts_are_joined_sliced_and_compared_by_code_point() {
        let (a, b) = (made("a\u{1F600}"), made("\u{2FFFF}"));
        let message = "unused";
        // SAFETY: both are `Text`s, the message is UTF-8.
        unsafe {
            let joined = accord_text_concat(a, b, message.as_ptr(), message.len());
            assert_eq!(read(joined), "a\u{1F600}\u{2FFFF}");
            let middle = accord_text_slice(joined, 1, 0, 1, message.as_ptr(), message.len());
            assert_eq!(read(middle), "\u{1F600}");
            let tail = accord_text_slice(joined, 1, 3, 0, message.as_ptr(), message.len());
            assert_eq!(read(tail), "\u{1F600}\u{2FFFF}");
            assert_eq!(accord_text_starts_with(joined, a), 1);
            assert_eq!(accord_text_starts_with(a, joined), 0);
            for value in [a, b, joined, middle, tail] {
                accord_free(value);
            }
        }
    }

    #[test]
    fn decimal_writes_every_i64() {
        for (n, want) in [(0, "0"), (-1, "-1"), (i64::MIN, "-9223372036854775808")] {
            let value = accord_decimal(n);
            assert_eq!(read(value), want);
            // SAFETY: the runtime allocated it.
            unsafe { accord_free(value) };
        }
    }

    #[test]
    fn an_allocation_starts_counted_once() {
        let value = accord_alloc(3, 1);
        // SAFETY: the runtime allocated it.
        unsafe {
            assert_eq!(((*value).count, (*value).length), (1, 3));
            accord_free(value);
        }
    }

    /// An argument that isn't valid Unicode: a lone surrogate on Windows,
    /// a byte that starts no UTF-8 sequence elsewhere.
    fn not_unicode() -> std::ffi::OsString {
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStringExt;
            std::ffi::OsString::from_wide(&[0x61, 0xD800])
        }
        #[cfg(not(windows))]
        {
            use std::os::unix::ffi::OsStringExt;
            std::ffi::OsString::from_vec(vec![0x61, 0xFF])
        }
    }

    #[test]
    fn an_argument_is_decoded_and_checked_as_accord_run_does() {
        assert_eq!(decoded(0, "ü😀".into()), Ok("ü😀".to_string()));
        assert_eq!(
            decoded(1, not_unicode()),
            Err("argument 2 isn't valid Unicode".to_string())
        );
        assert_eq!(holdable(0, "\u{2FFFF}"), Ok(()));
        assert_eq!(
            holdable(2, "a\u{30000}"),
            Err(
                "argument 3 holds U+30000, beyond U+2FFFF, the last character a `Text` holds"
                    .to_string()
            )
        );
    }

    #[test]
    fn the_usual_failures_are_given_as_strerror_words_them_on_every_system() {
        use std::io::{Error, ErrorKind};
        for (kind, words) in [
            (ErrorKind::NotFound, "No such file or directory"),
            (ErrorKind::PermissionDenied, "Permission denied"),
            (ErrorKind::IsADirectory, "Is a directory"),
        ] {
            assert_eq!(failure(&Error::from(kind)), words);
        }
    }

    #[test]
    fn an_input_is_read_in_chunks_of_at_most_64_kib() {
        let input = vec![7u8; CHUNK + 1];
        let mut reader = input.as_slice();
        assert_eq!(
            next_chunk(&mut reader).map(|c| c.map(|c| c.len())),
            Ok(Some(CHUNK))
        );
        assert_eq!(next_chunk(&mut reader), Ok(Some(vec![7])));
        assert_eq!(next_chunk(&mut reader), Ok(None));
    }

    #[test]
    fn a_file_is_closed_at_its_end_and_stays_ended() {
        let path = std::env::temp_dir().join(format!("accord-open-{}", std::process::id()));
        std::fs::File::create_new(&path)
            .and_then(|mut new| std::io::Write::write_all(&mut new, b"abc"))
            .expect("a new file, written");
        let mut file = OpenFile::new(std::fs::File::open(&path).expect("opened"));
        assert_eq!(file.next_chunk(), Ok(Some(b"abc".to_vec())));
        assert!(file.0.is_some(), "open until its end is read");
        assert_eq!(file.next_chunk(), Ok(None));
        assert!(file.0.is_none(), "closed at its end");
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .and_then(|mut out| std::io::Write::write_all(&mut out, b"def"))
            .expect("appended");
        assert_eq!(file.next_chunk(), Ok(None), "ended still");
        let mut reopened = OpenFile::new(std::fs::File::open(&path).expect("reopened"));
        assert_eq!(reopened.next_chunk(), Ok(Some(b"abcdef".to_vec())));
        assert_eq!(reopened.next_chunk(), Ok(None));
        std::fs::remove_file(path).expect("removed");
    }

    #[test]
    fn items_end_at_each_separator_and_no_empty_one_starts_at_the_end() {
        let mut chunks = vec![b"\0ab".to_vec(), b"\0c\0d".to_vec(), b"\0".to_vec()].into_iter();
        let mut split = Splitting::new(0);
        let mut items = Vec::new();
        while let Some(item) = split.next(|| Ok(chunks.next())).expect("readable") {
            items.push(item);
        }
        assert_eq!(items, [&b""[..], b"ab", b"c", b"d"]);
    }

    #[test]
    fn an_item_is_a_text_only_when_it_is_utf_8_up_to_u_2ffff() {
        assert_eq!(item_text(1, "ü".into()), Ok("ü".to_string()));
        assert_eq!(
            item_text(2, vec![0xFF]),
            Err("item 2 isn't UTF-8".to_string())
        );
        assert_eq!(
            item_text(3, "\u{30000}".into()),
            Err(
                "item 3 holds U+30000, beyond U+2FFFF, the last character a `Text` holds"
                    .to_string()
            )
        );
    }

    #[test]
    fn an_exit_code_runs_from_0_to_255() {
        assert_eq!(exit_code(0), Ok(0));
        assert_eq!(exit_code(255), Ok(255));
        assert_eq!(
            exit_code(256),
            Err("`main` gave 256, which isn't an exit code: those run from 0 to 255".to_string())
        );
        assert_eq!(
            exit_code(-1),
            Err("`main` gave -1, which isn't an exit code: those run from 0 to 255".to_string())
        );
    }
}
