//! The runtime linked into every native Accord executable, as one static
//! library built with `panic = "unwind"`, and the runtime `accord run` gives
//! the interpreter: both call the same functions here, such as
//! [`write_stdout`] and [`environment`], so the two executors can't drift
//! apart. The executable's C `main` calls [`accord_start`] with the
//! program's compiled `main` and its name; this decodes and checks the
//! arguments as `accord run` does, runs `main` on them and turns its result
//! into the process's exit code. Whatever stops the runtime writes why to standard error and exits 4,
//! the code `accord run` gives a run it can't finish, as does a check the
//! compiled code makes that fails, through [`accord_stop`].
//!
//! A service ([`net::serve`]) runs `handle` on several threads at once, and a
//! check that fails there ends that request alone: [`accord_stop`] unwinds
//! through the compiled code to the worker, which lets go of what the request
//! still held ([`request`]). So everything a run opens and allocates belongs
//! to its thread. A fault of the runtime itself still ends the process.
//!
//! A `fold`'s input is a `Chunks`, which compiled code holds as a number:
//! 0 for standard input, then each file [`accord_open_file`] opened; the
//! body of the request [`accord_serve`] hands to a compiled `handle`
//! has a number of its own ([`net`]). Its
//! loop is compiled code that asks [`accord_chunk`] for each chunk, of at
//! most [`CHUNK`] bytes, as `accord run` reads them with [`next_chunk`].
//! An `Items` is a number too, of the input [`accord_items`] split; both
//! executors split it with [`Splitting`] and check each item with
//! [`item_text`]. A `Database` is a number too, of a connection [`db`]
//! holds.
//!
//! A `Text`, `Bytes` or a list lives on the heap as a [`Header`] followed by
//! its elements: a `Text`'s code points as `u32`, `Bytes` as `u8`, a list's
//! elements as the compiled code lays them out. The compiled code counts
//! the references to each and frees one when its count reaches zero; a
//! count of 0 marks a literal, which is never counted or freed. The runtime
//! allocates and frees, and counts the values alive: a run that ends with
//! any still allocated, or frees more than it allocated, stops, so a fault
//! in the counts the compiler inserts can't pass unseen.

use std::cell::{Cell, RefCell};
use std::ffi::{CStr, OsString, c_char, c_void};
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::sync::atomic::Ordering;
use std::sync::{Mutex, OnceLock, PoisonError};

mod collections;
pub use collections::{
    CmpFn, MakeNodeFn, PairBuilder, TypeDesc, VecBuilder, accord_pairs_group, accord_pairs_new,
    accord_pairs_push, accord_pairs_sort_gather, accord_vec_freeze, accord_vec_new,
    accord_vec_push,
};
pub mod cabi;
pub mod db;
pub use db::{
    accord_apply, accord_databases_mark, accord_databases_release, accord_open_database,
    accord_select,
};
pub mod rat;
pub use rat::{
    RatSum, RawRat, accord_rat_add, accord_rat_cmp, accord_rat_div, accord_rat_format,
    accord_rat_from_i64, accord_rat_mul, accord_rat_neg, accord_rat_parse, accord_rat_ratio,
    accord_rat_sub, accord_rat_sum_finish, accord_rat_sum_new, accord_rat_sum_push,
};
pub mod net;
pub use net::accord_serve;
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

/// The last character in the solvers' alphabet. Arguments, input items
/// and C calls reject larger values. OS error messages replace them.
const LAST_CHARACTER: char = '\u{2FFFF}';

/// Why the argument at `index`, counted from 0, can't be a `Text`, if it
/// can't: a `Text` holds characters up to U+2FFFF, as SMT-LIB's strings do.
pub fn holdable(index: usize, arg: &str) -> Result<(), String> {
    match arg.chars().find(|c| *c > LAST_CHARACTER) {
        None => Ok(()),
        Some(c) => Err(format!(
            "argument {} holds U+{:X}, beyond U+2FFFF, the last character a `Text` holds",
            index + 1,
            u32::from(c)
        )),
    }
}

/// Writes `text` to standard output before returning, so the streams
/// interleave in the order the program wrote them: whether it was written.
pub fn write_stdout(text: &str) -> bool {
    write_raw_stdout(text.as_bytes()).is_ok()
}

/// Writes `bytes` to standard output before returning, exactly as they are,
/// or says why it can't.
pub fn write_stdout_bytes(bytes: &[u8]) -> Result<(), String> {
    write_raw_stdout(bytes)
}

/// Writes `text` to standard error before returning: whether it was written.
/// Each call's text stays whole, whatever other threads write.
pub fn write_stderr(text: &str) -> bool {
    static WRITING: Mutex<()> = Mutex::new(());
    let _writing = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
    stdio::write(stdio::Stream::Error, text.as_bytes()).is_ok()
}

/// Writes every byte of `bytes` to standard output, or says why it can't.
/// Nothing is buffered here: bytes a failed write leaves out are never
/// written by a later write or at exit, as [`std::io::stdout`]'s buffer
/// would.
fn write_raw_stdout(bytes: &[u8]) -> Result<(), String> {
    stdio::write(stdio::Stream::Output, bytes)
}

/// The standard streams, written with the system's own calls, and the state
/// Rust's own `main` would give them, which a native executable's C `main`
/// doesn't.
#[cfg(unix)]
mod stdio {
    use std::ffi::{c_char, c_void};
    use std::io::{Error, ErrorKind};

    use super::failure;

    const POLLOUT: i16 = 0x0004;
    const O_RDWR: i32 = 2;

    #[repr(C)]
    struct PollFd {
        fd: i32,
        events: i16,
        revents: i16,
    }

    unsafe extern "C" {
        #[link_name = "write"]
        fn write_fd(fd: i32, buf: *const c_void, count: usize) -> isize;
        fn poll(fds: *mut PollFd, nfds: usize, timeout: i32) -> i32;
        fn fcntl(fd: i32, cmd: i32, ...) -> i32;
        fn open(path: *const c_char, flags: i32, ...) -> i32;
        fn dup(fd: i32) -> i32;
        fn signal(signum: i32, handler: usize) -> usize;
    }

    pub(super) enum Stream {
        Output = 1,
        Error = 2,
    }

    pub(super) fn write(stream: Stream, bytes: &[u8]) -> Result<(), String> {
        write_to(stream as i32, bytes)
    }

    /// Writes every byte of `bytes` to `fd`. One that would block is waited
    /// for: whoever shares the descriptor chose `O_NONBLOCK`, so it stays set.
    pub(super) fn write_to(fd: i32, mut bytes: &[u8]) -> Result<(), String> {
        while !bytes.is_empty() {
            // macOS refuses to write more than `i32::MAX` bytes at once.
            let count = bytes.len().min(i32::MAX as usize);
            // SAFETY: `bytes` holds at least `count` bytes.
            let written = unsafe { write_fd(fd, bytes.as_ptr().cast(), count) };
            if written > 0 {
                bytes = &bytes[written as usize..];
                continue;
            }
            if written == 0 {
                return Err("write zero".to_string());
            }
            let error = Error::last_os_error();
            match error.kind() {
                ErrorKind::Interrupted => {}
                ErrorKind::WouldBlock => wait_until_writable(fd)?,
                _ => return Err(failure(&error)),
            }
        }
        Ok(())
    }

    /// Blocks until `fd` takes bytes or fails, which the next write reports.
    fn wait_until_writable(fd: i32) -> Result<(), String> {
        let mut waited = PollFd {
            fd,
            events: POLLOUT,
            revents: 0,
        };
        // SAFETY: `waited` is one `PollFd`.
        if unsafe { poll(&mut waited, 1, -1) } < 0 {
            let error = Error::last_os_error();
            if error.kind() != ErrorKind::Interrupted {
                return Err(failure(&error));
            }
        }
        Ok(())
    }

    /// Prepares the process as Rust's own `main` does: a write to a closed
    /// pipe fails instead of ending the process with `SIGPIPE`, and each
    /// standard stream the process was started without is `/dev/null`, so
    /// no file it opens later takes the stream's place. `Command` gives the
    /// processes it starts `SIGPIPE`'s default again.
    pub(super) fn prepare() {
        const SIGPIPE: i32 = 13;
        const SIG_IGN: usize = 1;
        const SIG_ERR: usize = usize::MAX;
        // SAFETY: ignoring a signal installs no handler.
        if unsafe { signal(SIGPIPE, SIG_IGN) } == SIG_ERR {
            std::process::abort();
        }
        let mut null = None;
        for (fd, closed) in (0..).zip(closed_streams()) {
            if closed {
                // Both give the lowest free descriptor, which is `fd`: those
                // below it are open by now.
                let opened = match null {
                    // SAFETY: `dup` takes any descriptor.
                    Some(null) => unsafe { dup(null) },
                    // SAFETY: the path is NUL-terminated.
                    None => unsafe { open(c"/dev/null".as_ptr(), O_RDWR) },
                };
                if opened != fd {
                    std::process::abort();
                }
                null = Some(fd);
            }
        }
    }

    /// Which of descriptors 0, 1 and 2 are closed.
    fn closed_streams() -> [bool; 3] {
        // macOS's `poll` doesn't report a closed descriptor.
        #[cfg(target_os = "linux")]
        {
            const POLLNVAL: i16 = 0x0020;
            let mut streams = [0, 1, 2].map(|fd| PollFd {
                fd,
                events: 0,
                revents: 0,
            });
            // SAFETY: `streams` holds three `PollFd`s.
            if unsafe { poll(streams.as_mut_ptr(), streams.len(), 0) } >= 0 {
                return streams.map(|stream| stream.revents & POLLNVAL != 0);
            }
            // A low limit on open files makes `poll` fail; `fcntl` doesn't.
        }
        const F_GETFD: i32 = 1;
        const EBADF: i32 = 9;
        [0, 1, 2].map(|fd| {
            // SAFETY: `F_GETFD` only reads the descriptor's flags.
            let flags = unsafe { fcntl(fd, F_GETFD) };
            flags == -1 && Error::last_os_error().raw_os_error() == Some(EBADF)
        })
    }
}

/// The standard streams, written with the system's own calls.
#[cfg(windows)]
mod stdio {
    use std::ffi::c_void;
    use std::io::{Error, ErrorKind};
    use std::ptr::null_mut;

    use super::failure;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetStdHandle(n_std_handle: u32) -> *mut c_void;
        fn GetConsoleMode(h_console_handle: *mut c_void, lp_mode: *mut u32) -> i32;
        fn WriteConsoleW(
            h_console_output: *mut c_void,
            lp_buffer: *const c_void,
            n_number_of_chars_to_write: u32,
            lp_number_of_chars_written: *mut u32,
            lp_reserved: *mut c_void,
        ) -> i32;
        fn WriteFile(
            h_file: *mut c_void,
            lp_buffer: *const c_void,
            n_number_of_bytes_to_write: u32,
            lp_number_of_bytes_written: *mut u32,
            lp_overlapped: *mut c_void,
        ) -> i32;
    }

    pub(super) enum Stream {
        /// `STD_OUTPUT_HANDLE`.
        Output = -11,
        /// `STD_ERROR_HANDLE`.
        Error = -12,
    }

    pub(super) fn write(stream: Stream, bytes: &[u8]) -> Result<(), String> {
        // SAFETY: it takes any number and gives a handle, null or -1.
        let handle = unsafe { GetStdHandle(stream as i32 as u32) };
        // A process started without the stream writes to nothing, as one
        // does on Unix.
        if handle.is_null() {
            return Ok(());
        }
        let mut mode = 0;
        // SAFETY: `mode` is writable. It fails on what isn't a console.
        let console = unsafe { GetConsoleMode(handle, &mut mode) } != 0;
        // A console shows the bytes `WriteFile` gives it in its code page,
        // which often isn't UTF-8.
        if console && let Ok(text) = std::str::from_utf8(bytes) {
            return write_console(handle, text);
        }
        write_to(handle, bytes)
    }

    /// Writes every byte of `bytes` to `handle`.
    pub(super) fn write_to(handle: *mut c_void, mut bytes: &[u8]) -> Result<(), String> {
        while !bytes.is_empty() {
            let count = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
            let mut written = 0;
            // SAFETY: `bytes` holds at least `count` bytes.
            let ok = unsafe {
                WriteFile(
                    handle,
                    bytes.as_ptr().cast(),
                    count,
                    &mut written,
                    null_mut(),
                )
            };
            bytes = &bytes[advanced(ok, written)?..];
        }
        Ok(())
    }

    fn write_console(handle: *mut c_void, text: &str) -> Result<(), String> {
        /// How many UTF-16 units a write gives the console at most.
        const UNITS: usize = 4096;
        let units: Vec<u16> = text.encode_utf16().collect();
        let mut rest = units.as_slice();
        while !rest.is_empty() {
            let mut count = rest.len().min(UNITS);
            // A pair of surrogates is one character: both go together.
            if count > 1 && (0xD800..0xDC00).contains(&rest[count - 1]) {
                count -= 1;
            }
            let mut written = 0;
            // SAFETY: `rest` holds at least `count` units.
            let ok = unsafe {
                WriteConsoleW(
                    handle,
                    rest.as_ptr().cast(),
                    count as u32,
                    &mut written,
                    null_mut(),
                )
            };
            rest = &rest[advanced(ok, written)?..];
        }
        Ok(())
    }

    /// How much a write that gave `ok` wrote, or why it failed. A pipe
    /// whose reader is gone gives either of two errors.
    fn advanced(ok: i32, written: u32) -> Result<usize, String> {
        const ERROR_BROKEN_PIPE: i32 = 109;
        const ERROR_NO_DATA: i32 = 232;
        if ok == 0 {
            let error = Error::last_os_error();
            return Err(match error.raw_os_error() {
                Some(ERROR_BROKEN_PIPE | ERROR_NO_DATA) => {
                    failure(&Error::from(ErrorKind::BrokenPipe))
                }
                _ => failure(&error),
            });
        }
        if written == 0 {
            return Err("write zero".to_string());
        }
        Ok(written as usize)
    }
}

/// The standard streams, where the system gives no calls to write them with.
#[cfg(not(any(unix, windows)))]
mod stdio {
    use std::io::Write;

    use super::failure;

    pub(super) enum Stream {
        Output,
        Error,
    }

    pub(super) fn write(stream: Stream, bytes: &[u8]) -> Result<(), String> {
        fn all(mut out: impl Write, bytes: &[u8]) -> std::io::Result<()> {
            out.write_all(bytes)?;
            out.flush()
        }
        match stream {
            Stream::Output => all(std::io::stdout().lock(), bytes),
            Stream::Error => all(std::io::stderr().lock(), bytes),
        }
        .map_err(|error| failure(&error))
    }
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

/// Why a file can't be opened, read or written, or a stream written: for the
/// usual reasons, the words
/// C's `strerror` gives them on every system, as `wc` and the other Unix
/// tools print them; else the operating system's, each character beyond
/// U+2FFFF, which a `Text` doesn't hold, replaced with U+FFFD.
pub fn failure(error: &std::io::Error) -> String {
    match error.kind() {
        ErrorKind::NotFound => "No such file or directory".to_string(),
        ErrorKind::PermissionDenied => "Permission denied".to_string(),
        ErrorKind::IsADirectory => "Is a directory".to_string(),
        ErrorKind::NotADirectory => "Not a directory".to_string(),
        ErrorKind::BrokenPipe => "Broken pipe".to_string(),
        ErrorKind::StorageFull => "No space left on device".to_string(),
        _ => error
            .to_string()
            .chars()
            .map(|c| if c > LAST_CHARACTER { '\u{FFFD}' } else { c })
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
/// may read on until then, and is closed when its `OpenFile`
/// is dropped. Closing a file only read can't lose anything, so a failure
/// to close it is ignored, as dropping a [`File`] ignores it.
pub struct OpenFile(Option<File>);

impl OpenFile {
    pub fn new(file: File) -> Self {
        OpenFile(Some(file))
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
    write_stderr(&format!("{program}: {reason}\n"));
}

/// Prepares the process to run the compiled program `program`, whose name
/// starts every message about the run, and gives the name.
fn begin(program: &CStr) -> String {
    #[cfg(unix)]
    stdio::prepare();
    let program = program.to_string_lossy().into_owned();
    let _ = PROGRAM.set(program.clone());
    let named = program.clone();
    std::panic::set_hook(Box::new(move |info| {
        report(&named, &format!("the native runtime stopped: {info}"));
        exit_stopped();
    }));
    program
}

/// Whether the compiled code, once it has run on this thread, freed every value it
/// allocated; it says so on standard error when it didn't.
fn balanced(program: &str) -> bool {
    let alive = ALIVE.load();
    if alive != 0 {
        report(
            program,
            &format!("the native runtime stopped: values never freed: {alive}"),
        );
    }
    alive == 0
}

/// Ends a run that stopped, once standard error says why.
fn exit_stopped() -> ! {
    net::abandon();
    std::process::exit(STOPPED);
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
    let program = begin(unsafe { CStr::from_ptr(program) });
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
    if !balanced(&program) {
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

/// Stops the run: writes `program: message` to standard error and exits 4,
/// or, while a service's worker handles a request, ends that request alone.
/// The compiled code calls it when a check fails, such as an operation
/// that overflows, with the interpreter's words for it. It never returns,
/// which the IR declares (`noreturn`) and this type checks.
///
/// # Safety
///
/// `message` must point to `length` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn accord_stop(message: *const u8, length: usize) -> ! {
    // SAFETY: the caller passes `length` bytes of UTF-8 at `message`.
    let message = String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(message, length) });
    stop_within(&message);
}

/// Stops the run with `message`, after the `fold` running, if one is, as
/// the interpreter names it.
fn stop_within(message: &str) -> ! {
    stop(match WITHIN.take() {
        Some(fold) => format!("`{fold}`: {message}"),
        None => message.to_string(),
    })
}

/// Stops what the program runs for `reason`: the request a service's worker
/// handles, or else the process.
fn stop(reason: String) -> ! {
    if request::handling() {
        request::stop(reason);
    }
    report(PROGRAM.get().map_or("", String::as_str), &reason);
    exit_stopped();
}

thread_local! {
    /// The `fold` whose machine is running, as written, if one is: a stop
    /// inside its init or its events names it, as the interpreter's does.
    static WITHIN: RefCell<Option<String>> = const { RefCell::new(None) };
}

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
    WITHIN.set(fold);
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
pub unsafe extern "C-unwind" fn accord_refused(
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
    stop(format!("`{fold}`: {noun} {read}{rest}"));
}

thread_local! {
    /// The files `open_file` opened, whose chunks a `fold` reads: `Chunks`
    /// `k` is the file at `k - 1` here, and `Chunks` 0 standard input.
    static FILES: RefCell<Vec<OpenFile>> = const { RefCell::new(Vec::new()) };
}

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
        Ok(file) => FILES.with_borrow_mut(|files| {
            files.push(OpenFile::new(file));
            files.len() as i64
        }),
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
    FILES.with_borrow(Vec::len) as i64
}

/// Closes every file opened since `mark` that is still open and forgets
/// them all: the function that opened them has returned, and no function
/// gives an input back, so nothing names one any more.
#[unsafe(no_mangle)]
pub extern "C" fn accord_files_release(mark: i64) {
    // Dropping a file closes it.
    FILES.with_borrow_mut(|files| files.truncate(usize::try_from(mark).unwrap_or(0)));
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
    if chunks == net::REQUEST_CHUNKS {
        return net::request_chunk();
    }
    with_file(chunks, OpenFile::next_chunk)
}

/// What `run` gives of the file whose `Chunks` is `chunks`.
fn with_file<T>(chunks: i64, run: impl FnOnce(&mut OpenFile) -> T) -> T {
    FILES.with_borrow_mut(|files| {
        let file = usize::try_from(chunks - 1)
            .ok()
            .and_then(|k| files.get_mut(k));
        match file {
            Some(file) => run(file),
            None => halt(&format!("no chunks {chunks}")),
        }
    })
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
        if with_file(chunks, |file| file.0.is_none()) {
            return std::ptr::null_mut();
        }
        let value = accord_alloc(CHUNK as i64, 1);
        let res = with_file(chunks, |file| {
            // SAFETY: `accord_alloc` allocated `CHUNK` writable bytes after
            // `Header`.
            unsafe { file.read_raw(value.add(1).cast::<c_void>(), CHUNK) }
        });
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

/// Why a [`Splitting`] gives no more items: one holds more bytes than its
/// limit, or the limit admits none.
pub const ITEM_LIMIT: &str = "Item exceeds limit";

/// An input split into items at each `separator` byte, which is dropped: a
/// separator at the end starts no empty item. It holds the bytes read past
/// the last item given, never more than the limit and one chunk.
pub struct Splitting {
    separator: u8,
    /// The most bytes an item holds. 0, which a limit below 1 and an item
    /// over the limit leave here, fails every read from then on.
    limit: usize,
    pending: Vec<u8>,
    /// Where the bytes not yet given start in `pending`.
    start: usize,
    /// Where the bytes not yet searched for a separator start in `pending`,
    /// never before `start`: an item that spans many chunks is searched
    /// once, not again with each chunk.
    scanned: usize,
    ended: bool,
}

impl Splitting {
    pub fn new(separator: u8, limit: i64) -> Self {
        Splitting {
            separator,
            limit: usize::try_from(limit.max(0)).unwrap_or(usize::MAX),
            pending: Vec::new(),
            start: 0,
            scanned: 0,
            ended: false,
        }
    }

    /// The next item, reading chunks from `chunk` as it needs them; `None`
    /// once the input has ended, or why a chunk can't be read or that the item
    /// exceeds the limit, which each later call says too.
    pub fn next(
        &mut self,
        mut chunk: impl FnMut() -> Result<Option<Vec<u8>>, String>,
    ) -> Result<Option<Vec<u8>>, String> {
        if self.limit == 0 {
            return Err(ITEM_LIMIT.to_string());
        }
        loop {
            let unscanned = &self.pending[self.scanned..];
            let found = unscanned.iter().position(|b| *b == self.separator);
            let end = found.map_or(self.pending.len(), |at| self.scanned + at);
            if end - self.start > self.limit {
                self.limit = 0;
                self.pending = Vec::new();
                return Err(ITEM_LIMIT.to_string());
            }
            if found.is_some() {
                let item = self.pending[self.start..end].to_vec();
                self.start = end + 1;
                self.scanned = self.start;
                return Ok(Some(item));
            }
            self.scanned = self.pending.len();
            if self.ended {
                let item = self.pending[self.start..].to_vec();
                self.pending.clear();
                self.start = 0;
                self.scanned = 0;
                return Ok((!item.is_empty()).then_some(item));
            }
            match chunk()? {
                Some(bytes) => {
                    self.pending.drain(..self.start);
                    self.scanned -= self.start;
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
    match item.chars().find(|c| *c > LAST_CHARACTER) {
        None => Ok(item),
        Some(c) => Err(format!(
            "item {read} holds U+{:X}, beyond U+2FFFF, the last character a `Text` holds",
            u32::from(c)
        )),
    }
}

thread_local! {
    /// The inputs `items` split: `Items` `k` is the one at `k` here, with
    /// the `Chunks` it reads.
    static ITEMS: RefCell<Vec<(i64, Splitting)>> = const { RefCell::new(Vec::new()) };
}

/// The items of `chunks`, split at each `separator` byte, each of at most
/// `limit` bytes.
#[unsafe(no_mangle)]
pub extern "C" fn accord_items(chunks: i64, separator: u8, limit: i64) -> i64 {
    ITEMS.with_borrow_mut(|items| {
        items.push((chunks, Splitting::new(separator, limit)));
        items.len() as i64 - 1
    })
}

/// Where the inputs split from now on start in [`ITEMS`]: compiled code
/// takes it when a function that calls `items` starts, and gives it to
/// [`accord_items_release`] when it returns.
#[unsafe(no_mangle)]
pub extern "C" fn accord_items_mark() -> i64 {
    ITEMS.with_borrow(Vec::len) as i64
}

/// Forgets every input split since `mark`, with the bytes it read ahead:
/// the function that split them has returned, and no function gives an
/// `Items` back.
#[unsafe(no_mangle)]
pub extern "C" fn accord_items_release(mark: i64) {
    ITEMS.with_borrow_mut(|items| items.truncate(usize::try_from(mark).unwrap_or(0)));
}

/// The next item of `items`, as a new `Text`: item number `read` of the
/// `fold` written as the `fold_length` bytes at `fold`, which an item that
/// can't be a `Text` stops, naming it. Null at the input's end, or null
/// with why a chunk can't be read, or that the item exceeds the limit, a new
/// `Text`, written to `message`.
///
/// # Safety
///
/// `fold` must point to `fold_length` bytes of UTF-8, and `message` be
/// writable.
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn accord_item(
    items: i64,
    read: i64,
    fold: *const u8,
    fold_length: usize,
    message: *mut *mut Header,
) -> *mut Header {
    let next = ITEMS.with_borrow_mut(|all| {
        let Some((chunks, split)) = usize::try_from(items).ok().and_then(|k| all.get_mut(k)) else {
            halt(&format!("no items {items}"));
        };
        let chunks = *chunks;
        split.next(|| read_chunk(chunks))
    });
    match next {
        Ok(Some(bytes)) => match item_text(read, bytes) {
            Ok(item) => owned(&item),
            Err(reason) => {
                // SAFETY: the caller passes the `fold`.
                let fold = unsafe { utf8(fold, fold_length) };
                stop(format!("`{fold}`: {reason}"));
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

/// Ends the process because the runtime itself can't go on, even while a
/// service handles other requests: what it holds may be wrong from here on.
/// A process that isn't Accord's isn't ended: the call it made is
/// ([`request::hosted`]).
fn halt(reason: &str) -> ! {
    if request::hosting() {
        request::fault();
    }
    let program = PROGRAM.get().map_or("", String::as_str);
    report(program, &format!("the native runtime stopped: {reason}"));
    exit_stopped();
}

/// What every value on the heap starts with: its count of references, 0
/// for a literal, and how many elements follow.
#[repr(C)]
pub struct Header {
    pub count: i64,
    pub length: i64,
}

// Direct x64 passes Text, Bytes and List<Text> headers. Inactive variant
// fields and the end of a traversal have null headers.
// A zero count denotes read-only storage. Never even write zero back.
#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
pub mod x64 {
    use std::cell::Cell;
    thread_local! { static DEPTH:Cell<u32>=const {Cell::new(0)}; }

    #[unsafe(no_mangle)]
    extern "C" fn accord_x64_push() -> u32 {
        DEPTH.set(DEPTH.get() + 1);
        DEPTH.get()
    }
    #[unsafe(no_mangle)]
    extern "C" fn accord_x64_pop() {
        DEPTH.set(DEPTH.get() - 1);
    }
    #[unsafe(no_mangle)]
    extern "C" fn accord_x64_depth(new: u32) -> u32 {
        DEPTH.replace(new)
    }

    #[unsafe(no_mangle)]
    unsafe extern "C" fn accord_x64_text_cmp(a: *const Header, b: *const Header) -> i64 {
        // SAFETY: both operands are borrowed code point arrays.
        unsafe { elements::<u32>(a).cmp(elements::<u32>(b)) as i64 }
    }

    /// Resolve only statically linked entry points used by the direct backend.
    pub fn symbol(name: &str) -> Option<usize> {
        use super::{
            accord_chunk, accord_decimal, accord_environment, accord_file_size, accord_files_mark,
            accord_files_release, accord_item, accord_items, accord_items_mark,
            accord_items_release, accord_open_file, accord_refused, accord_stdin_chunks,
            accord_stop, accord_text_concat, accord_text_slice, accord_text_starts_with,
            accord_within, accord_write_stderr, accord_write_stdout,
        };
        macro_rules! exports {
            ($($f:ident),*) => {match name {$(stringify!($f)=>Some($f as *const () as usize),)*_=>None}};
        }
        exports!(
            accord_stop,
            accord_decimal,
            accord_text_concat,
            accord_text_slice,
            accord_text_starts_with,
            accord_write_stdout,
            accord_write_stderr,
            accord_environment,
            accord_open_file,
            accord_file_size,
            accord_stdin_chunks,
            accord_items,
            accord_items_mark,
            accord_items_release,
            accord_files_mark,
            accord_files_release,
            accord_chunk,
            accord_item,
            accord_within,
            accord_refused,
            accord_x64_push,
            accord_x64_pop,
            accord_x64_depth,
            accord_x64_text_cmp,
            accord_x64_retain,
            accord_x64_release_text,
            accord_x64_release_args
        )
    }

    /// Run a single main with thread-local allocation and trap cleanup.
    ///
    /// # Safety
    /// The entry must consume its List<Text> argument using this runtime's ABI.
    pub unsafe fn run(
        entry: unsafe extern "C-unwind" fn(*mut Header) -> i32,
        args: &[String],
    ) -> Result<u8, String> {
        for (i, arg) in args.iter().enumerate() {
            super::holdable(i, arg)?;
        }
        DEPTH.set(0);
        let result = super::request::handled(|| {
            let args = super::list(args.iter().map(|s| super::owned(s)));
            // SAFETY: the caller pins the decoded image until this returns or unwinds.
            unsafe { entry(args) }
        });
        DEPTH.set(0);
        super::exit_code(result?)
    }

    use super::{Header, accord_free, elements};

    #[unsafe(no_mangle)]
    unsafe extern "C" fn accord_x64_retain(p: *mut Header) {
        // SAFETY: counted values belong to this thread.
        unsafe {
            if !p.is_null() && (*p).count != 0 {
                (*p).count += 1;
            }
        }
    }

    unsafe fn last(p: *mut Header) -> bool {
        // SAFETY: the ownership pass transfers one live reference.
        unsafe {
            if p.is_null() || (*p).count == 0 {
                return false;
            }
            (*p).count -= 1;
            (*p).count == 0
        }
    }

    #[unsafe(no_mangle)]
    unsafe extern "C" fn accord_x64_release_text(p: *mut Header) {
        // SAFETY: Text contains only code points.
        unsafe {
            if last(p) {
                accord_free(p);
            }
        }
    }

    #[unsafe(no_mangle)]
    unsafe extern "C" fn accord_x64_release_args(p: *mut Header) {
        // SAFETY: each slot in the argument list owns one Text reference.
        unsafe {
            if last(p) {
                for &item in elements::<*mut Header>(p) {
                    accord_x64_release_text(item);
                }
                accord_free(p);
            }
        }
    }
}

/// The values this thread allocated and hasn't freed yet, counted as an
/// atomic would be, though no other thread sees the count.
struct Alive;

static ALIVE: Alive = Alive;

impl Alive {
    fn load(&self) -> i64 {
        COUNT.get()
    }

    /// Adds `n` and gives the count before.
    fn fetch_add(&self, n: i64, _: Ordering) -> i64 {
        COUNT.replace(COUNT.get() + n)
    }

    /// Says no value is alive.
    fn reset(&self) {
        COUNT.set(0);
    }

    /// Takes `n` away and gives the count before.
    fn fetch_sub(&self, n: i64, order: Ordering) -> i64 {
        self.fetch_add(-n, order)
    }
}

thread_local! {
    static COUNT: Cell<i64> = const { Cell::new(0) };
}

/// The most code points a `Text` holds, as `accord run` counts them.
const MAX_TEXT_LENGTH: i64 = 9_007_199_254_740_991;

/// C's allocator, whose memory compiled code and the runtime share.
mod heap {
    use std::ffi::c_void;

    unsafe extern "C" {
        pub(crate) fn malloc(size: usize) -> *mut c_void;
        pub(crate) fn free(pointer: *mut c_void);
    }
}

/// C's `malloc`, for one of the runtime's builders, recorded while a
/// service's worker handles a request.
///
/// # Safety
///
/// The builder written there must be one [`request`] knows by its size.
unsafe fn malloc(size: usize) -> *mut c_void {
    // SAFETY: `malloc` takes any size.
    let builder = unsafe { heap::malloc(size) };
    if !builder.is_null() {
        request::allocated(builder, Some(size));
    }
    builder
}

/// C's `free`, for a builder or the buffer it grew.
///
/// # Safety
///
/// `pointer` must be memory `malloc` or `realloc` gave, freed once.
unsafe fn free(pointer: *mut c_void) {
    request::freed(pointer);
    // SAFETY: the caller passes memory `malloc` gave, freed once.
    unsafe { heap::free(pointer) };
}

/// What a service's worker keeps of the request it handles, so that one that
/// stops lets go of all it held and the worker goes on to the next.
mod request {
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;
    use std::ffi::c_void;
    use std::hash::{BuildHasherDefault, Hasher};
    use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
    use std::sync::atomic::Ordering;

    use super::{ALIVE, FILES, ITEMS, WITHIN, db, halt, heap};
    use crate::collections::{PairBuilder, VecBuilder};
    use crate::rat::RatSum;

    /// Hashes an address, which no client chooses: an odd multiplier spreads
    /// it over the high bits, which the map reads too.
    #[derive(Default)]
    struct Address(u64);

    impl Hasher for Address {
        fn finish(&self) -> u64 {
            self.0
        }

        fn write(&mut self, bytes: &[u8]) {
            for byte in bytes {
                self.write_usize(usize::from(*byte));
            }
        }

        fn write_usize(&mut self, address: usize) {
            let spread = (self.0 ^ address as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
            self.0 = spread ^ (spread >> 32);
        }
    }

    /// All the memory allocated and not freed: `None` for a value, or a
    /// builder's size, which tells the builders apart.
    type Live = HashMap<*mut c_void, Option<usize>, BuildHasherDefault<Address>>;

    thread_local! {
        /// Whether this thread is handling a service's request.
        static HANDLING: Cell<bool> = const { Cell::new(false) };
        /// Whether it runs a call another language's process made.
        static HOSTING: Cell<bool> = const { Cell::new(false) };
        /// What the request allocated and hasn't freed.
        static LIVE: RefCell<Live> = RefCell::new(Live::default());
    }

    /// The sizes that tell the builders apart in [`release`].
    const VEC: usize = size_of::<VecBuilder>();
    const PAIRS: usize = size_of::<PairBuilder>();
    const SUM: usize = size_of::<RatSum>();
    const _: () = assert!(VEC != PAIRS && PAIRS != SUM && VEC != SUM);

    /// Why a request stopped, as [`stop`] unwinds with it.
    struct Stopped(String);

    /// Why a hosted call ended, when the runtime itself is at fault.
    struct Faulted;

    pub(super) fn handling() -> bool {
        HANDLING.get()
    }

    pub(super) fn hosting() -> bool {
        HOSTING.get()
    }

    /// Ends the hosted call, through the compiled code, to [`hosted`].
    pub(super) fn fault() -> ! {
        resume_unwind(Box::new(Faulted))
    }

    /// Records memory allocated for a value, or for a builder of a size.
    pub(super) fn allocated(pointer: *mut c_void, builder: Option<usize>) {
        if HANDLING.get() {
            LIVE.with_borrow_mut(|live| live.insert(pointer, builder));
        }
    }

    /// Forgets memory about to be freed: whether it may be, which it may not
    /// when the request handled never allocated it or freed it already.
    pub(super) fn freed(pointer: *mut c_void) -> bool {
        !HANDLING.get() || LIVE.with_borrow_mut(|live| live.remove(&pointer).is_some())
    }

    /// Ends the request handled, through the compiled code, to [`handled`].
    /// No panic hook runs: nothing is wrong with the runtime.
    pub(super) fn stop(reason: String) -> ! {
        resume_unwind(Box::new(Stopped(reason)))
    }

    /// Runs the compiled `handle` on a request, as `run`, and gives what it
    /// gives or why it stopped. Either way the request holds nothing after:
    /// one left holding something is a fault of the runtime or the compiler,
    /// which ends the process.
    pub(crate) fn handled<T>(run: impl FnOnce() -> T) -> Result<T, String> {
        WITHIN.set(None);
        HANDLING.set(true);
        let ran = catch_unwind(AssertUnwindSafe(run));
        HANDLING.set(false);
        let ended = match ran {
            Ok(given) => Ok(given),
            Err(payload) => match payload.downcast::<Stopped>() {
                Ok(stopped) => {
                    release();
                    Err(stopped.0)
                }
                Err(fault) => resume_unwind(fault),
            },
        };
        let alive = ALIVE.load();
        if alive != 0 {
            halt(&format!("values never freed: {alive}"));
        }
        // The database a server keeps isn't the request's.
        let Some(databases) = db::DATABASES.with_borrow(Vec::len).checked_sub(db::kept()) else {
            halt("a request closed its server's database");
        };
        let open = FILES.with_borrow(Vec::len) + ITEMS.with_borrow(Vec::len) + databases;
        if open != 0 {
            halt(&format!("inputs or databases never closed: {open}"));
        }
        ended
    }

    /// Runs a call another language's process made, as `run`, and gives its
    /// status ([`crate::cabi`]). Unlike [`handled`] it never ends the
    /// process. A call that leaves a value behind is a fault, and what it
    /// left is freed.
    pub(crate) fn hosted(run: impl FnOnce() -> i32) -> i32 {
        use crate::cabi::{FAULT, OK, STOPPED};
        WITHIN.set(None);
        HANDLING.set(true);
        HOSTING.set(true);
        let ran = catch_unwind(AssertUnwindSafe(run));
        HOSTING.set(false);
        HANDLING.set(false);
        let status = match ran {
            Ok(OK) if LIVE.with_borrow(Live::is_empty) => return OK,
            Ok(OK) => FAULT,
            Ok(status) => status,
            Err(payload) if payload.is::<Stopped>() => STOPPED,
            Err(_) => FAULT,
        };
        release();
        // A fault can leave the count wrong, and no value is alive now.
        ALIVE.reset();
        status
    }

    /// Lets go of everything the request that stopped still held, which the
    /// database its server keeps isn't among.
    fn release() {
        db::DATABASES.with_borrow_mut(|databases| db::close_since(databases, db::kept()));
        ITEMS.take();
        FILES.take();
        WITHIN.set(None);
        for (pointer, builder) in LIVE.take() {
            // SAFETY: the request allocated it and never freed it, and the
            // compiled code that held it is gone. A builder that isn't a sum
            // starts with the buffer it grew, null at first, and each was
            // written as soon as it was allocated.
            unsafe {
                match builder {
                    Some(VEC | PAIRS) => heap::free(pointer.cast::<*mut c_void>().read()),
                    Some(SUM) => pointer.cast::<RatSum>().drop_in_place(),
                    Some(size) => halt(&format!("no builder holds {size} bytes")),
                    None => {}
                }
                heap::free(pointer);
            }
            ALIVE.fetch_sub(1, Ordering::Relaxed);
        }
    }

    #[cfg(test)]
    mod tests {
        use std::sync::Barrier;

        use super::{allocated, handled};
        use crate::collections::{accord_pairs_new, accord_pairs_push, accord_vec_new};
        use crate::collections::{accord_vec_freeze, accord_vec_push};
        use crate::rat::{accord_rat_sum_new, accord_rat_sum_push};
        use crate::{
            ALIVE, FILES, ITEMS, accord_alloc, accord_free, accord_items, accord_open_file,
            accord_stop, accord_within, db, owned,
        };

        fn stop(message: &str) -> ! {
            // SAFETY: the message is UTF-8.
            unsafe { accord_stop(message.as_ptr(), message.len()) }
        }

        fn nothing_held() {
            assert_eq!(ALIVE.load(), 0);
            assert_eq!(FILES.with_borrow(Vec::len), 0);
            assert_eq!(ITEMS.with_borrow(Vec::len), 0);
            assert_eq!(db::DATABASES.with_borrow(Vec::len), 0);
        }

        /// A new file, removed when dropped.
        struct Temporary(std::path::PathBuf);

        impl Temporary {
            fn new(name: &str) -> Temporary {
                let name = format!("accord-request-{name}-{}", std::process::id());
                Temporary(std::env::temp_dir().join(name))
            }

            fn text(&self) -> &str {
                self.0.to_str().expect("a path in Unicode")
            }
        }

        impl Drop for Temporary {
            fn drop(&mut self) {
                std::fs::remove_file(&self.0).expect("no handle holds it");
            }
        }

        #[test]
        fn a_request_that_stops_lets_go_of_all_it_held() {
            let (file, base) = (Temporary::new("file"), Temporary::new("base"));
            std::fs::write(&file.0, b"abc").expect("written");
            for _ in 0..3 {
                let ended = handled::<()>(|| {
                    // SAFETY: every value and builder is the runtime's own,
                    // and each place written to is writable.
                    unsafe {
                        let mut message = std::ptr::null_mut();
                        assert_eq!(accord_open_file(owned(file.text()), &mut message), 1);
                        assert_eq!(accord_items(1, 10, 64), 0);
                        let mut place = -1;
                        db::accord_open_database(owned(base.text()), &mut place);
                        assert_eq!(place, 0);
                        let (vec, pairs) = (accord_vec_new(8), accord_pairs_new(8));
                        let sum = accord_rat_sum_new();
                        for at in 0..100_i64 {
                            accord_vec_push(vec, (&raw const at).cast());
                            accord_pairs_push(pairs, (&raw const at).cast(), at);
                            accord_rat_sum_push(sum, 1, at as u64 + 1);
                        }
                        accord_vec_new(8);
                        accord_within(b"fold".as_ptr(), 4);
                    }
                    stop("too large")
                });
                assert_eq!(ended, Err("`fold`: too large".to_string()));
                nothing_held();
                // The next isn't said to be inside the last one's `fold`.
                let again = handled::<()>(|| stop("again"));
                assert_eq!(again, Err("again".to_string()));
            }
        }

        #[test]
        fn a_request_leaves_its_server_s_database_open() {
            let (kept, own) = (Temporary::new("kept"), Temporary::new("opened"));
            db::keep(db::Database::open(kept.text()).expect("opens"));
            for _ in 0..3 {
                let ended = handled::<()>(|| {
                    let mut place = -1;
                    // SAFETY: the path is a `Text`, `place` writable.
                    unsafe { db::accord_open_database(owned(own.text()), &mut place) };
                    assert_eq!(place, 1, "after the server's");
                    stop("ends")
                });
                assert_eq!(ended, Err("ends".to_string()));
                assert_eq!(handled(|| 7), Ok(7));
                assert_eq!(db::DATABASES.with_borrow(Vec::len), 1);
                let lent = db::lend().expect("kept still");
                assert_eq!(lent.apply(&[]), Ok(0));
                db::keep(lent);
            }
            db::close_kept();
            nothing_held();
            assert!(db::lend().is_none());
        }

        #[test]
        fn a_request_that_ends_frees_as_it_goes() {
            let ended = handled(|| {
                let mut vec = accord_vec_new(8);
                for at in 0..100_i64 {
                    // SAFETY: the builder is new, and takes 8 bytes.
                    vec = unsafe { accord_vec_push(vec, (&raw const at).cast()) };
                }
                // SAFETY: each is freed once.
                unsafe { accord_free(accord_vec_freeze(vec)) };
                7
            });
            assert_eq!(ended, Ok(7));
            nothing_held();
        }

        #[test]
        fn each_thread_holds_its_own() {
            let together = Barrier::new(8);
            std::thread::scope(|scope| {
                for thread in 0..8 {
                    let together = &together;
                    scope.spawn(move || {
                        let file = Temporary::new(&format!("own-{thread}"));
                        std::fs::write(&file.0, [thread; 10]).expect("written");
                        let base = Temporary::new(&format!("base-{thread}"));
                        for _ in 0..20 {
                            together.wait();
                            let ended = handled::<()>(|| {
                                let mut message = std::ptr::null_mut();
                                let mut place = -1;
                                // SAFETY: as above.
                                unsafe {
                                    let name = owned(file.text());
                                    assert_eq!(accord_open_file(name, &mut message), 1);
                                    accord_free(name);
                                    let name = owned(base.text());
                                    assert_eq!(db::accord_open_database(name, &mut place), 0);
                                    accord_free(name);
                                    accord_within(format!("fold {thread}").as_ptr(), 6);
                                }
                                assert_eq!((place, accord_items(1, 10, 64)), (0, 0));
                                for _ in 0..=thread {
                                    accord_alloc(4, 4);
                                }
                                assert_eq!(ALIVE.load(), i64::from(thread) + 1);
                                // SAFETY: the message is writable.
                                let chunk = unsafe { crate::accord_chunk(1, &mut message) };
                                // SAFETY: the chunk is a `Bytes`.
                                let read = unsafe { crate::elements::<u8>(chunk) };
                                assert_eq!(read, [thread; 10]);
                                stop("ends")
                            });
                            assert_eq!(ended, Err(format!("`fold {thread}`: ends")));
                            nothing_held();
                        }
                    });
                }
            });
        }

        #[test]
        fn nothing_is_recorded_outside_a_request() {
            let value = accord_alloc(1, 1);
            allocated(value.cast(), None);
            // SAFETY: freed once.
            unsafe { accord_free(value) };
            assert!(super::LIVE.with_borrow(|live| live.is_empty()));
        }
    }
}

/// A value of `length` elements of `size` bytes each, counted once, its
/// elements not yet written. A value too large to allocate stops the run.
#[unsafe(no_mangle)]
pub extern "C-unwind" fn accord_alloc(length: i64, size: i64) -> *mut Header {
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
    let header = unsafe { heap::malloc(bytes) }.cast::<Header>();
    if header.is_null() {
        halt(&format!("out of memory allocating {bytes} bytes"));
    }
    // SAFETY: `header` points to at least `size_of::<Header>()` bytes.
    unsafe { header.write(Header { count: 1, length }) };
    request::allocated(header.cast(), None);
    ALIVE.fetch_add(1, Ordering::Relaxed);
    header
}

/// Frees a value whose count reached zero.
///
/// # Safety
///
/// `value` must come from [`accord_alloc`] and not have been freed.
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn accord_free(value: *mut Header) {
    let known = request::freed(value.cast());
    if ALIVE.fetch_sub(1, Ordering::Relaxed) <= 0 || !known {
        halt("a value was freed more often than allocated");
    }
    // SAFETY: the caller passes memory `malloc` gave, freed once.
    unsafe { heap::free(value.cast()) };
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

/// [`write_stdout_bytes`] for compiled code: 1 when `bytes` were written, or
/// 0 with why they weren't, a new `Text`, written to `message`. `bytes`
/// stays the caller's.
///
/// # Safety
///
/// `bytes` must be a `Bytes`, and `message` writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_write_stdout_bytes(
    bytes: *const Header,
    message: *mut *mut Header,
) -> u8 {
    // SAFETY: the caller passes a `Bytes` and somewhere to write.
    unsafe { written(write_stdout_bytes(elements::<u8>(bytes)), message) }
}

/// Whether a write succeeded, as compiled code reads it: 1, or 0 with why it
/// didn't, a new `Text`, written to `message`.
///
/// # Safety
///
/// `message` must be writable.
unsafe fn written(result: Result<(), String>, message: *mut *mut Header) -> u8 {
    match result {
        Ok(()) => 1,
        Err(reason) => {
            // SAFETY: the caller passes somewhere to write.
            unsafe { message.write(owned(&reason)) };
            0
        }
    }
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
pub unsafe extern "C-unwind" fn accord_text_concat(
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
pub unsafe extern "C-unwind" fn accord_text_slice(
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
pub extern "C-unwind" fn accord_decimal(n: i64) -> *mut Header {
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
        CHUNK, FILES, Header, ITEMS, OpenFile, Splitting, accord_alloc, accord_decimal,
        accord_files_mark, accord_files_release, accord_free, accord_items, accord_items_mark,
        accord_items_release, accord_open_file, accord_text_concat, accord_text_slice,
        accord_text_starts_with, decoded, elements, exit_code, failure, holdable, item_text,
        next_chunk, text,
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
        let mut split = Splitting::new(0, 64);
        let mut items = Vec::new();
        while let Some(item) = split.next(|| Ok(chunks.next())).expect("readable") {
            items.push(item);
        }
        assert_eq!(items, [&b""[..], b"ab", b"c", b"d"]);
    }

    #[test]
    fn an_item_holds_at_most_the_limit_and_one_over_it_ends_the_items() {
        /// What `chunks` give, split at NUL, and how many of up to three
        /// reads after them fail.
        fn split(limit: i64, chunks: &[&[u8]]) -> (Vec<Vec<u8>>, usize) {
            let mut chunks = chunks.iter().map(|c| c.to_vec());
            let mut split = Splitting::new(0, limit);
            let (mut items, mut failed) = (Vec::new(), 0);
            while failed < 3 {
                match split.next(|| Ok(chunks.next())) {
                    Ok(Some(item)) => items.push(item),
                    Ok(None) => break,
                    Err(why) => {
                        assert_eq!(why, "Item exceeds limit");
                        failed += 1;
                    }
                }
            }
            (items, failed)
        }
        let abc = || vec![b"abc".to_vec()];
        assert_eq!(split(3, &[b"abc\0"]), (abc(), 0));
        assert_eq!(split(3, &[b"ab", b"c"]), (abc(), 0));
        assert_eq!(split(3, &[b"abc\0defg\0h"]), (abc(), 3), "a separator");
        assert_eq!(split(3, &[b"abc\0de", b"fg"]), (abc(), 3), "the end");
        assert_eq!(split(0, &[]), (Vec::new(), 3));
        assert_eq!(split(-1, &[b"\0"]), (Vec::new(), 3));
        assert_eq!(split(i64::MAX, &[b"abc"]), (abc(), 0));
        let mut reads = 0;
        let read = Splitting::new(0, 4).next(|| {
            reads += 1;
            Ok(Some(b"abc".to_vec()))
        });
        assert_eq!((read.is_err(), reads), (true, 2), "it reads no further");
    }

    #[test]
    fn an_item_that_spans_chunks_is_searched_once() {
        let mut split = Splitting::new(0, 64);
        let mut chunks = vec![b"a\0bc".to_vec(), b"de".to_vec()].into_iter();
        let mut chunk = || chunks.next().map(Some).ok_or("no more yet".to_string());
        assert_eq!(split.next(&mut chunk), Ok(Some(b"a".to_vec())));
        assert_eq!(split.next(&mut chunk), Err("no more yet".to_string()));
        assert_eq!(
            (split.pending.as_slice(), split.start, split.scanned),
            (&b"bcde"[..], 0, 4),
            "what was given is dropped, the rest searched"
        );
        // A separator put where the search has been is never found: the
        // next search starts at the new chunk.
        split.pending[1] = 0;
        let mut more = vec![b"f\0g".to_vec()].into_iter();
        assert_eq!(split.next(|| Ok(more.next())), Ok(Some(b"b\0def".to_vec())));
        assert_eq!(split.next(|| Ok(more.next())), Ok(Some(b"g".to_vec())));
        assert_eq!(split.next(|| Ok(more.next())), Ok(None));
        assert_eq!(split.next(|| Ok(more.next())), Ok(None));
    }

    #[test]
    fn releasing_files_closes_and_forgets_those_opened_since_the_mark() {
        let path = std::env::temp_dir().join(format!("accord-table-{}", std::process::id()));
        std::fs::write(&path, b"abc").expect("written");
        let name = made(path.to_str().expect("a path in Unicode"));
        let held = || FILES.with_borrow(Vec::len) as i64;
        let open = || {
            let mut message = std::ptr::null_mut();
            // SAFETY: `name` is a `Text`, `message` writable.
            unsafe { accord_open_file(name, &mut message) }
        };
        let outer = accord_files_mark();
        let kept = open();
        for _ in 0..3 {
            let inner = accord_files_mark();
            assert_eq!((open(), open()), (kept + 1, kept + 2), "places are reused");
            accord_files_release(inner);
            assert_eq!(held(), inner);
        }
        assert!(
            FILES.with_borrow(|files| files[kept as usize - 1].0.is_some()),
            "a file opened before the mark stays open"
        );
        accord_files_release(outer);
        assert_eq!(held(), outer);
        accord_files_release(outer + 5);
        assert_eq!(held(), outer, "a mark past the end releases nothing");
        // SAFETY: the runtime allocated it.
        unsafe { accord_free(name) };
        std::fs::remove_file(path).expect("removed");
    }

    #[test]
    fn releasing_items_forgets_those_split_since_the_mark() {
        let held = || ITEMS.with_borrow(Vec::len) as i64;
        let outer = accord_items_mark();
        let kept = accord_items(0, 10, 64);
        for _ in 0..3 {
            let inner = accord_items_mark();
            assert_eq!(accord_items(0, 0, 64), kept + 1, "places are reused");
            accord_items_release(inner);
            assert_eq!(held(), inner);
        }
        accord_items_release(outer);
        assert_eq!(held(), outer);
        accord_items_release(outer + 5);
        assert_eq!(held(), outer, "a mark past the end releases nothing");
    }

    /// Writes `bytes` to `pipe` as the standard streams are written.
    #[cfg(any(unix, windows))]
    fn write_pipe(pipe: &std::io::PipeWriter, bytes: &[u8]) -> Result<(), String> {
        #[cfg(unix)]
        let raw = std::os::fd::AsRawFd::as_raw_fd(pipe);
        #[cfg(windows)]
        let raw = std::os::windows::io::AsRawHandle::as_raw_handle(pipe);
        super::stdio::write_to(raw, bytes)
    }

    /// Reads as many bytes as a test sends, after `wait`, then closes.
    #[cfg(any(unix, windows))]
    fn reading(
        mut pipe: std::io::PipeReader,
        wait: std::time::Duration,
    ) -> std::thread::JoinHandle<Vec<u8>> {
        std::thread::spawn(move || {
            std::thread::sleep(wait);
            let mut got = vec![0; 1_000_000];
            std::io::Read::read_exact(&mut pipe, &mut got).expect("read");
            got
        })
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn a_write_gives_every_byte_or_fails_once_the_reader_is_gone() {
        let (reader, writer) = std::io::pipe().expect("a pipe");
        let sent: Vec<u8> = (0..1_000_000u32).map(|n| n as u8).collect();
        let read = reading(reader, std::time::Duration::ZERO);
        assert_eq!(write_pipe(&writer, &sent), Ok(()));
        assert!(read.join().expect("read") == sent);
        assert!(write_pipe(&writer, b"more").is_err());
        assert_eq!(write_pipe(&writer, b""), Ok(()));
    }

    #[cfg(unix)]
    #[test]
    fn a_write_waits_on_a_full_pipe_that_does_not_block_and_leaves_it_so() {
        use std::os::fd::AsRawFd;
        unsafe extern "C" {
            fn fcntl(fd: i32, cmd: i32, ...) -> i32;
        }
        const F_GETFL: i32 = 3;
        const F_SETFL: i32 = 4;
        const O_NONBLOCK: i32 = if cfg!(target_os = "macos") { 4 } else { 0x800 };
        let (reader, writer) = std::io::pipe().expect("a pipe");
        let fd = writer.as_raw_fd();
        // SAFETY: `fd` is open; only its flags are read and changed.
        let flags = unsafe { fcntl(fd, F_GETFL) } | O_NONBLOCK;
        // SAFETY: as above.
        assert_eq!(unsafe { fcntl(fd, F_SETFL, flags) }, 0);
        let read = reading(reader, std::time::Duration::from_millis(50));
        let sent = vec![7u8; 1_000_000];
        assert_eq!(write_pipe(&writer, &sent), Ok(()));
        assert!(read.join().expect("read") == sent);
        // SAFETY: as above.
        // macOS sets kernel-internal bits (such as `FWASWRITTEN`) in `F_GETFL`
        // after the first write, so check `O_NONBLOCK` directly.
        assert_eq!(unsafe { fcntl(fd, F_GETFL) } & O_NONBLOCK, O_NONBLOCK);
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
