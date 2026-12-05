//! The runtime linked into every native Accord executable, as one static
//! library built with `panic = "abort"`. The executable's C `main` calls
//! [`accord_start`] with the program's compiled `main` and its name; this
//! runs it and turns its result into the process's exit code, as `accord run`
//! does. Whatever stops the runtime writes why to standard error and exits 4,
//! the code `accord run` gives a run it can't finish, as does a check the
//! compiled code makes that fails, through [`accord_stop`].

use std::ffi::{CStr, c_char, c_void};
use std::io::Write;
use std::sync::OnceLock;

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
    match exit_code(main(std::ptr::null())) {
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

#[cfg(test)]
mod tests {
    use super::exit_code;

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
