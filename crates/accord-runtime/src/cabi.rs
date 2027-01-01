//! The runtime's side of a C library
//! (`crates/accord/src/native/cabi.rs`): it runs one exported call inside a
//! host process that isn't Accord's, so nothing here ends that process. A
//! stop, or a fault of the runtime, unwinds to [`accord_cabi_call`] and
//! becomes a status.
//!
//! No value crosses with its [`Header`]: a text or a list comes in as memory
//! the host keeps, and goes out as a buffer of its own, which the host frees
//! through [`accord_cabi_free`]. A list's buffer owns those of the texts and
//! lists inside it, so the host frees one buffer for the whole list. A
//! machine's state never goes out: the host gets a number for it
//! ([`states`]).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::{Mutex, PoisonError};

use super::{ALIVE, Header, accord_alloc, elements, halt, heap, request};

#[path = "cabi_states.rs"]
mod states;

/// The call gave its result.
pub const OK: i32 = 0;
/// A pointer is null, or isn't aligned for what it points to.
pub const POINTER: i32 = 1;
/// An integer or a `Bool` is outside its type.
pub const RANGE: i32 = 2;
/// An enum's number or tag names no variant.
pub const VARIANT: i32 = 3;
/// A text isn't UTF-8.
pub const ENCODING: i32 = 4;
/// A text holds a character beyond U+2FFFF, or is too long to address.
pub const CHARACTER: i32 = 5;
/// The arguments break a `requires`.
pub const REQUIRES: i32 = 6;
/// The compiled code stopped, as at an operation that overflows.
pub const STOPPED: i32 = 7;
/// The runtime or the compiler is at fault, or memory ran out.
pub const FAULT: i32 = 8;
/// The buffer to free isn't one the library gave, or was freed already.
pub const FOREIGN: i32 = 9;
/// A list is longer than [`LONGEST`], or too long to address.
pub const LENGTH: i32 = 10;
/// A binding was given a value of the wrong shape. The library never gives it.
pub const TYPE: i32 = 11;
/// The library holds no such state: it was released, or never given.
pub const STALE: i32 = 12;
/// A state is another machine's.
pub const MACHINE: i32 = 13;

/// The most elements a list holds, which every proof about one assumes.
pub const LONGEST: u64 = 4_294_967_295;

/// An export's compiled body: it reads its arguments from `frame`.
pub type Body = unsafe extern "C-unwind" fn(frame: *mut c_void) -> i32;

/// The buffers a host frees and hasn't, of every thread: those hosts hold,
/// and those of calls still running. Each has the buffers it owns, which are
/// freed with it.
static HELD: Mutex<BTreeMap<usize, Vec<usize>>> = Mutex::new(BTreeMap::new());

thread_local! {
    /// The buffers of the call this thread runs, which no host has yet.
    static PENDING: RefCell<Vec<*mut u8>> = const { RefCell::new(Vec::new()) };
}

/// Runs `body` on `frame` and gives its status. Whatever happens, no value
/// this thread allocated for the call outlives it, and unless the status is
/// [`OK`] neither does a buffer. Only then may the caller hand on
/// what `body` wrote: a fault can show after `body` has returned.
///
/// # Safety
///
/// `frame` must be what `body` reads.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_cabi_call(body: Body, frame: *mut c_void) -> i32 {
    // SAFETY: the caller passes the frame the body reads.
    let status = request::hosted(|| unsafe { body(frame) });
    let pending = PENDING.take();
    if status != OK {
        for buffer in pending {
            accord_cabi_free(buffer);
        }
    }
    status
}

/// Reads `length` bytes of UTF-8 at `bytes` as a new `Text` written to `to`:
/// [`OK`], or why it can't.
///
/// # Safety
///
/// `bytes` must be null or point to `length` readable bytes, and `to` be
/// writable.
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn accord_cabi_text(
    bytes: *const u8,
    length: usize,
    to: *mut *mut Header,
) -> i32 {
    if bytes.is_null() {
        return POINTER;
    }
    // A slice can't be longer.
    if isize::try_from(length).is_err() {
        return CHARACTER;
    }
    // SAFETY: the caller passes `length` readable bytes, not null.
    let Ok(given) = std::str::from_utf8(unsafe { std::slice::from_raw_parts(bytes, length) })
    else {
        return ENCODING;
    };
    let mut count = 0;
    for c in given.chars() {
        if c > crate::LAST_CHARACTER {
            return CHARACTER;
        }
        count += 1;
    }
    let value = accord_alloc(count, 4);
    // SAFETY: `accord_alloc` gave room for `count` code points after the
    // header, and `to` is writable.
    unsafe {
        let start = value.add(1).cast::<u32>();
        for (at, c) in given.chars().enumerate() {
            start.add(at).write(u32::from(c));
        }
        to.write(value);
    }
    OK
}

/// Whether the host's `length` elements at `data`, each of `size` bytes
/// aligned to `align`, can be read as a list: [`OK`], or why not.
#[unsafe(no_mangle)]
pub extern "C-unwind" fn accord_cabi_list(
    data: *const u8,
    length: usize,
    size: usize,
    align: usize,
) -> i32 {
    if data.is_null() || !data.addr().is_multiple_of(align) {
        return POINTER;
    }
    let bytes = length.checked_mul(size).map(isize::try_from);
    if length as u64 > LONGEST || !matches!(bytes, Some(Ok(_))) {
        return LENGTH;
    }
    OK
}

/// A new buffer of `size` bytes, all zero. The buffer `owner` frees it, or
/// the host when `owner` is null.
fn buffer(size: usize, owner: *mut u8) -> *mut u8 {
    // SAFETY: `malloc` takes any size.
    let new = unsafe { heap::malloc(size.max(1)) }.cast::<u8>();
    if new.is_null() {
        halt(&format!("out of memory allocating {size} bytes"));
    }
    // SAFETY: the buffer holds at least that many bytes.
    unsafe { new.write_bytes(0, size.max(1)) };
    let address = new.expose_provenance();
    if owner.is_null() {
        held().insert(address, Vec::new());
        PENDING.with_borrow_mut(|pending| pending.push(new));
        return new;
    }
    let owned = held()
        .get_mut(&owner.addr())
        .map(|parts| parts.push(address));
    if owned.is_none() {
        // SAFETY: `malloc` gave it and nothing else knows it.
        unsafe { heap::free(new.cast()) };
        halt("a buffer's owner isn't held");
    }
    new
}

/// A new buffer for the host with room for a list's `length` elements of
/// `size` bytes each, all zero. An empty list has a buffer too. `owner` is
/// the list's buffer it is inside, null for none. It is the host's once the
/// call that made it gives [`OK`].
#[unsafe(no_mangle)]
pub extern "C-unwind" fn accord_cabi_row(length: usize, size: usize, owner: *mut u8) -> *mut u8 {
    match length.checked_mul(size) {
        Some(bytes) => buffer(bytes, owner),
        None => halt(&format!("a list of {length} elements is too large to give")),
    }
}

/// Writes `text` as a new UTF-8 buffer for the host to `data`, and its
/// length in bytes to `length`. `text` stays the caller's. An empty text has
/// a buffer too, so a null pointer never means one. `owner` is the list's
/// buffer it is inside, null for none. The buffer is the host's once the call
/// that made it gives [`OK`].
///
/// # Safety
///
/// `text` must be a `Text`, and `data` and `length` writable.
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn accord_cabi_give(
    text: *const Header,
    data: *mut *mut u8,
    length: *mut usize,
    owner: *mut u8,
) {
    // SAFETY: the caller passes a `Text`.
    let points = unsafe { elements::<u32>(text) };
    let character = |&point: &u32| match char::from_u32(point) {
        Some(c) => c,
        None => halt(&format!("a `Text` holds {point}, which is no character")),
    };
    let size: usize = points.iter().map(|p| character(p).len_utf8()).sum();
    let buffer = buffer(size, owner);
    let mut at = 0;
    for point in points {
        let mut encoded = [0; 4];
        let encoded = character(point).encode_utf8(&mut encoded).as_bytes();
        // SAFETY: the buffer holds the encodings of every character, one
        // after another, and this one starts at `at`.
        unsafe { std::ptr::copy_nonoverlapping(encoded.as_ptr(), buffer.add(at), encoded.len()) };
        at += encoded.len();
    }
    // SAFETY: the caller passes somewhere to write.
    unsafe {
        data.write(buffer);
        length.write(size);
    }
}

/// Frees a buffer a call gave, and those it owns, from any thread: [`OK`],
/// for a null pointer too, or [`FOREIGN`] for one that isn't the host's to
/// free, which is left alone. A text inside a list goes with the list.
#[unsafe(no_mangle)]
pub extern "C" fn accord_cabi_free(data: *mut u8) -> i32 {
    if data.is_null() {
        return OK;
    }
    // The lock goes with this statement, before anything is freed.
    let Some(parts) = held().remove(&data.addr()) else {
        return FOREIGN;
    };
    // SAFETY: `malloc` gave each, and they left those not yet freed.
    unsafe {
        for part in parts {
            heap::free(std::ptr::with_exposed_provenance_mut(part));
        }
        heap::free(data.cast());
    }
    OK
}

/// How many buffers hosts haven't freed, a list and all in it as one, how
/// many states they haven't released, and how many values this thread's calls
/// left behind.
#[unsafe(no_mangle)]
pub extern "C" fn accord_cabi_live() -> i64 {
    let buffers = held().len() as i64;
    buffers + states::count() + ALIVE.load()
}

fn held() -> std::sync::MutexGuard<'static, BTreeMap<usize, Vec<usize>>> {
    HELD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Held by each test that reads [`accord_cabi_live`], as what it counts is
/// every thread's.
#[cfg(test)]
fn alone() -> std::sync::MutexGuard<'static, ()> {
    static ALONE: Mutex<()> = Mutex::new(());
    ALONE.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{accord_free, accord_stop};

    unsafe extern "C-unwind" fn stops(_: *mut c_void) -> i32 {
        accord_alloc(4, 4);
        // SAFETY: the message is UTF-8.
        unsafe { accord_stop(b"stop".as_ptr(), 4) }
    }

    unsafe extern "C-unwind" fn too_large(_: *mut c_void) -> i32 {
        accord_alloc(4, 4);
        accord_alloc(i64::MAX, 8);
        OK
    }

    unsafe extern "C-unwind" fn frees_twice(_: *mut c_void) -> i32 {
        let value = accord_alloc(4, 4);
        // SAFETY: the first is right, and the second is refused before it
        // touches the memory.
        unsafe {
            accord_free(value);
            accord_free(value);
        }
        OK
    }

    unsafe extern "C-unwind" fn leaks(_: *mut c_void) -> i32 {
        accord_alloc(4, 4);
        OK
    }

    unsafe extern "C-unwind" fn refuses(_: *mut c_void) -> i32 {
        accord_alloc(4, 4);
        REQUIRES
    }

    unsafe extern "C-unwind" fn panics(_: *mut c_void) -> i32 {
        accord_alloc(4, 4);
        std::panic::resume_unwind(Box::new("a bug"));
    }

    #[test]
    fn nothing_a_call_does_ends_the_process_or_outlives_it() {
        let bodies: [(Body, i32); 6] = [
            (stops, STOPPED),
            (too_large, FAULT),
            (frees_twice, FAULT),
            (leaks, FAULT),
            (refuses, REQUIRES),
            (panics, FAULT),
        ];
        for _ in 0..3 {
            for (body, status) in bodies {
                // SAFETY: no body reads its frame.
                let got = unsafe { accord_cabi_call(body, std::ptr::null_mut()) };
                assert_eq!(got, status);
                assert_eq!(ALIVE.load(), 0);
            }
        }
    }

    const GIVEN: &str = "é\u{0}界😀";

    /// What [`gives`] reads and writes.
    struct Frame {
        end: fn(*mut Header) -> i32,
        listed: bool,
        data: *mut u8,
        length: usize,
    }

    unsafe extern "C-unwind" fn gives(frame: *mut c_void) -> i32 {
        let mut value = std::ptr::null_mut();
        // SAFETY: the test passes a `Frame`, and each pointer is what its
        // function asks for.
        unsafe {
            let frame = &mut *frame.cast::<Frame>();
            assert_eq!(
                accord_cabi_text(GIVEN.as_ptr(), GIVEN.len(), &mut value),
                OK
            );
            // The text stands alone, or in a list of one.
            let mut owner = std::ptr::null_mut();
            if frame.listed {
                owner = accord_cabi_row(1, size_of::<*mut u8>(), owner);
            }
            accord_cabi_give(value, &mut frame.data, &mut frame.length, owner);
            if frame.listed {
                owner.cast::<*mut u8>().write(frame.data);
                frame.data = owner;
            }
            (frame.end)(value)
        }
    }

    /// Calls [`gives`], which ends as `end` does: the status and the buffer.
    fn call(end: fn(*mut Header) -> i32, listed: bool) -> (i32, *mut u8, usize) {
        let mut frame = Frame {
            end,
            listed,
            data: std::ptr::null_mut(),
            length: 0,
        };
        // SAFETY: `gives` reads a `Frame`.
        let status = unsafe { accord_cabi_call(gives, (&raw mut frame).cast()) };
        (status, frame.data, frame.length)
    }

    fn frees(value: *mut Header) -> i32 {
        // SAFETY: `gives` made it and is done with it.
        unsafe { accord_free(value) };
        OK
    }

    // One test, as the buffers held are every thread's.
    #[test]
    fn a_buffer_is_the_hosts_only_after_a_good_call_and_is_freed_once() {
        let _alone = alone();
        let faults: [fn(*mut Header) -> i32; 3] = [
            // The value is never freed, which shows once the body is done.
            |_| OK,
            |value| frees(value) + frees(value),
            |_| halt("out of memory"),
        ];
        for end in faults {
            for listed in [false, true] {
                let (status, data, _) = call(end, listed);
                assert_eq!(status, FAULT);
                assert!(!data.is_null());
                assert_eq!(accord_cabi_live(), 0);
                assert_eq!(accord_cabi_free(data), FOREIGN);
            }
        }
        let (status, list, _) = call(frees, true);
        assert_eq!((status, accord_cabi_live()), (OK, 1));
        // SAFETY: the list holds the text's buffer.
        let inside = unsafe { list.cast::<*mut u8>().read() };
        assert_eq!(accord_cabi_free(inside), FOREIGN);
        assert_eq!(accord_cabi_free(list), OK);
        assert_eq!((accord_cabi_free(list), accord_cabi_live()), (FOREIGN, 0));
        let (status, data, length) = call(frees, false);
        assert_eq!((status, accord_cabi_live()), (OK, 1));
        // SAFETY: the call gave the buffer, not yet freed.
        let read = unsafe { std::slice::from_raw_parts(data, length) };
        assert_eq!(read, GIVEN.as_bytes());
        let mut own = 7_u8;
        assert_eq!(accord_cabi_free(&mut own), FOREIGN);
        assert_eq!(accord_cabi_free(data), OK);
        assert_eq!(accord_cabi_free(data), FOREIGN);
        assert_eq!(accord_cabi_free(std::ptr::null_mut()), OK);
    }

    #[test]
    fn a_list_no_proof_covers_or_no_memory_holds_is_refused() {
        let room = [0_u64; 2];
        let at = room.as_ptr().cast::<u8>();
        let longest = LONGEST as usize;
        for (data, length, size, align, status) in [
            (at, 2, 8, 8, OK),
            (at, 0, 8, 8, OK),
            (std::ptr::null(), 0, 8, 8, POINTER),
            (at.wrapping_add(4), 1, 8, 8, POINTER),
            (at.wrapping_add(4), 1, 4, 4, OK),
            (at, longest, 8, 8, OK),
            (at, longest + 1, 1, 1, LENGTH),
            (at, longest, usize::MAX / longest, 8, LENGTH),
            (at, usize::MAX, 8, 8, LENGTH),
        ] {
            let got = accord_cabi_list(data, length, size, align);
            assert_eq!(got, status, "{length} of {size}");
        }
    }
}
