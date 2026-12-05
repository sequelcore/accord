//! The runtime linked into every native Accord executable, as one static
//! library built with `panic = "abort"`. The executable's C `main` calls
//! [`accord_start`] with the program's compiled `main` and its name; this
//! runs it and turns its result into the process's exit code, as `accord run`
//! does. Whatever stops the runtime writes why to standard error and exits 4,
//! the code `accord run` gives a run it can't finish, as does a check the
//! compiled code makes that fails, through [`accord_stop`].
//!
//! A `Text`, `Bytes` or a list lives on the heap as a [`Header`] followed by
//! its elements: a `Text`'s code points as `u32`, `Bytes` as `u8`, a list's
//! elements as the compiled code lays them out. The compiled code counts
//! the references to each and frees one when its count reaches zero; a
//! count of 0 marks a literal, which is never counted or freed. The runtime
//! allocates and frees, and counts the values alive: a run that ends with
//! any still allocated, or frees more than it allocated, stops, so a fault
//! in the counts the compiler inserts can't pass unseen.

use std::ffi::{CStr, c_char, c_void};
use std::io::Write;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicI64, Ordering};

/// The exit code of a run that couldn't finish.
const STOPPED: i32 = 4;

/// The program's name, which every message about the run starts with.
static PROGRAM: OnceLock<String> = OnceLock::new();

/// The compiled `main`: it takes the arguments, which no program reads yet,
/// and gives its result.
pub type Main = extern "C" fn(args: *const c_void) -> i32;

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
    let result = main(std::ptr::null());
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
/// that overflows, with the interpreter's words for it.
///
/// # Safety
///
/// `message` must point to `length` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_stop(message: *const u8, length: usize) {
    // SAFETY: the caller passes `length` bytes of UTF-8 at `message`.
    let bytes = unsafe { std::slice::from_raw_parts(message, length) };
    let program = PROGRAM.get().map_or("", String::as_str);
    report(program, &String::from_utf8_lossy(bytes));
    std::process::exit(STOPPED);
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
        Header, accord_alloc, accord_decimal, accord_free, accord_text_concat, accord_text_slice,
        accord_text_starts_with, elements, exit_code, text,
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
