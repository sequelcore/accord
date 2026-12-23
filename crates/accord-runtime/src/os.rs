//! Whole-value file and directory operations shared between the Accord
//! interpreter and native executables.

use std::fs;
use std::hash::{BuildHasher, RandomState};
use std::io::{self, Read};
use std::process::{Command, Stdio};
use std::ptr;
use std::time::{Duration, Instant};

use crate::{Header, accord_alloc, borrowed, elements, holdable, list, owned};

/// Outcome of [`list_dir`].
#[derive(Debug, PartialEq, Eq)]
pub enum Listing {
    Entries(Vec<String>),
    Missing,
    Failed,
}

/// Writes `content` to `path`, returning whether it succeeded.
pub fn write_file(path: &str, content: &[u8]) -> bool {
    fs::write(path, content).is_ok()
}

/// Creates `path` and any missing parent directories. Empty paths fail.
pub fn make_dir(path: &str) -> bool {
    !path.is_empty() && fs::create_dir_all(path).is_ok()
}

/// Removes `path` and its contents recursively.
pub fn remove_dir(path: &str) -> bool {
    fs::remove_dir_all(path).is_ok()
}

/// Creates a fresh temporary directory whose name starts with `prefix`
/// (rejecting path separators).
pub fn temp_dir(prefix: &str) -> Option<String> {
    if prefix.contains(['/', '\\', ':']) {
        return None;
    }
    let builder = &mut fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    for _ in 0..16 {
        let suffix = RandomState::new().hash_one(prefix);
        let path = std::env::temp_dir()
            .join(format!("{prefix}{suffix:016x}"))
            .into_os_string()
            .into_string()
            .ok()?;
        holdable(0, &path).ok()?;
        match builder.create(&path) {
            Ok(()) => return Some(path),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(_) => break,
        }
    }
    None
}

/// Lists regular file names directly inside `path`, sorted in code-point order.
pub fn list_dir(path: &str) -> Listing {
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Listing::Missing,
        Err(_) => return Listing::Failed,
    };
    let mut names = Vec::new();
    for entry in entries {
        let Ok(entry) = entry else {
            return Listing::Failed;
        };
        let Ok(kind) = entry.file_type() else {
            return Listing::Failed;
        };
        if kind.is_file() {
            let Ok(name) = entry.file_name().into_string() else {
                return Listing::Failed;
            };
            if holdable(0, &name).is_err() {
                return Listing::Failed;
            }
            names.push(name);
        }
    }
    names.sort_unstable();
    Listing::Entries(names)
}

/// C-ABI wrapper for [`write_file`]: 1 when written, 0 on failure.
///
/// # Safety
///
/// `path` must be a valid `Text` and `content` a valid `Bytes`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_write_file(path: *const Header, content: *const Header) -> u8 {
    let path = unsafe { borrowed(path) };
    let data = unsafe { elements::<u8>(content) };
    u8::from(write_file(&path, data))
}

/// C-ABI wrapper for [`make_dir`]: 1 when created, 0 on failure.
///
/// # Safety
///
/// `path` must be a valid `Text`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_make_dir(path: *const Header) -> u8 {
    let path = unsafe { borrowed(path) };
    u8::from(make_dir(&path))
}

/// C-ABI wrapper for [`remove_dir`]: 1 when deleted, 0 on failure.
///
/// # Safety
///
/// `path` must be a valid `Text`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_remove_dir(path: *const Header) -> u8 {
    let path = unsafe { borrowed(path) };
    u8::from(remove_dir(&path))
}

/// C-ABI wrapper for [`temp_dir`]: returns an owned `Text` path, or null on failure.
///
/// # Safety
///
/// `prefix` must be a valid `Text`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_temp_dir(prefix: *const Header) -> *mut Header {
    let prefix = unsafe { borrowed(prefix) };
    match temp_dir(&prefix) {
        Some(path) => owned(&path),
        None => ptr::null_mut(),
    }
}

/// C-ABI wrapper for [`list_dir`]: returns 0 and writes an owned `List<Text>`
/// to `*out` on success, 1 when missing, and 2 on failure.
///
/// # Safety
///
/// `path` must be a valid `Text` and `out` a writable pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_list_dir(path: *const Header, out: *mut *mut Header) -> i32 {
    let path = unsafe { borrowed(path) };
    match list_dir(&path) {
        Listing::Entries(names) => {
            let items = list(names.iter().map(|n| owned(n)));
            unsafe { out.write(items) };
            0
        }
        Listing::Missing => {
            unsafe { out.write(ptr::null_mut()) };
            1
        }
        Listing::Failed => {
            unsafe { out.write(ptr::null_mut()) };
            2
        }
    }
}

/// Outcome of [`run_process`].
#[derive(Debug, PartialEq, Eq)]
pub enum ProcessOutcome {
    Exited {
        code: i64,
        output: String,
        errors: String,
    },
    LaunchFailed,
    TimedOut,
    DecodeFailed,
    CaptureFailed,
}

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

/// Lowercase hexadecimal SHA-256 digest (FIPS 180-4) of `data`.
pub fn sha256_hex(data: &[u8]) -> String {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity((data.len() + 9 + 63) & !63);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in padded.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[4 * i],
                chunk[4 * i + 1],
                chunk[4 * i + 2],
                chunk[4 * i + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, delta) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(delta);
        }
    }
    use std::fmt::Write;
    let mut out = String::with_capacity(64);
    for word in h {
        let _ = write!(out, "{word:08x}");
    }
    out
}

const PROCESS_CAPTURE_LIMIT: u64 = 16 * 1024 * 1024;

fn capture_pipe(
    pipe: impl Read + Send + 'static,
) -> io::Result<std::sync::mpsc::Receiver<io::Result<Vec<u8>>>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new().spawn(move || {
        let mut data = Vec::new();
        let result = pipe
            .take(PROCESS_CAPTURE_LIMIT + 1)
            .read_to_end(&mut data)
            .map(|_| data);
        let _ = tx.send(result);
    })?;
    Ok(rx)
}

/// Runs `program` with `args` in `cwd`, enforcing `timeout_ms` and the 16 MiB
/// per-stream capture limit.
pub fn run_process(program: &str, args: &[&str], cwd: &str, ms: i128) -> ProcessOutcome {
    if !(1..=i128::from(i32::MAX)).contains(&ms) || cwd.is_empty() {
        return ProcessOutcome::LaunchFailed;
    }
    // On Windows Command would otherwise run a batch file via cmd.exe.
    if cfg!(windows)
        && program
            .trim_end_matches([' ', '.'])
            .rsplit_once('.')
            .is_some_and(|(_, ext)| {
                ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat")
            })
    {
        return ProcessOutcome::LaunchFailed;
    }
    let Ok(mut child) = Command::new(program)
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    else {
        return ProcessOutcome::LaunchFailed;
    };
    let start = Instant::now();
    let timeout = Duration::from_millis(ms as u64);
    let result = (|| {
        let out = capture_pipe(child.stdout.take()?).ok()?;
        let err = capture_pipe(child.stderr.take()?).ok()?;
        let mut streams = [out, err];
        let mut captured: [Option<Vec<u8>>; 2] = [None, None];
        let status = loop {
            for (rx, slot) in streams.iter_mut().zip(&mut captured) {
                if slot.is_none() {
                    match rx.try_recv() {
                        Ok(Ok(data)) if data.len() as u64 <= PROCESS_CAPTURE_LIMIT => {
                            *slot = Some(data);
                        }
                        Err(std::sync::mpsc::TryRecvError::Empty) => {}
                        _ => return None,
                    }
                }
            }
            if let Some(status) = child.try_wait().ok()?
                && captured.iter().all(Option::is_some)
            {
                break status;
            }
            if start.elapsed() >= timeout {
                return Some(ProcessOutcome::TimedOut);
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        let code = i64::from(status.code()?);
        let [Some(out_bytes), Some(err_bytes)] = captured else {
            return None;
        };
        let Ok(output) = String::from_utf8(out_bytes) else {
            return Some(ProcessOutcome::DecodeFailed);
        };
        let Ok(errors) = String::from_utf8(err_bytes) else {
            return Some(ProcessOutcome::DecodeFailed);
        };
        if holdable(0, &output).is_err() || holdable(0, &errors).is_err() {
            return Some(ProcessOutcome::DecodeFailed);
        }
        Some(ProcessOutcome::Exited {
            code,
            output,
            errors,
        })
    })();
    let _ = child.kill();
    if child.wait().is_err() {
        return ProcessOutcome::CaptureFailed;
    }
    result.unwrap_or(ProcessOutcome::CaptureFailed)
}

/// C-ABI wrapper for `utf8(text: Text) -> Bytes`.
///
/// # Safety
///
/// `text` must be a valid `Text` header pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_utf8(text: *const Header) -> *mut Header {
    let s = unsafe { borrowed(text) };
    let bytes = s.as_bytes();
    let out = accord_alloc(bytes.len() as i64, 1);
    if !bytes.is_empty() {
        unsafe {
            ptr::copy_nonoverlapping(bytes.as_ptr(), out.add(1).cast::<u8>(), bytes.len());
        }
    }
    out
}

/// C-ABI wrapper for `sha256(bytes: Bytes) -> Text`.
///
/// # Safety
///
/// `bytes` must be a valid `Bytes` header pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_sha256(bytes: *const Header) -> *mut Header {
    let data = unsafe { elements::<u8>(bytes) };
    owned(&sha256_hex(data))
}

/// C-ABI wrapper for `run_process`. Returns 0 (`Exited`), 1 (`LaunchFailed`),
/// 2 (`TimedOut`), 3 (`DecodeFailed`), or 4 (`CaptureFailed`).
///
/// # Safety
///
/// `program`, `cwd` must be valid `Text`s, `args` a valid `List<Text>`, and
/// the three output pointers writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_run_process(
    program: *const Header,
    args: *const Header,
    cwd: *const Header,
    timeout_ms: i64,
    out_code: *mut i64,
    out_output: *mut *mut Header,
    out_errors: *mut *mut Header,
) -> i32 {
    let program = unsafe { borrowed(program) };
    let cwd = unsafe { borrowed(cwd) };
    let arg_ptrs = unsafe { elements::<*const Header>(args) };
    let arg_strings: Vec<String> = arg_ptrs.iter().map(|&p| unsafe { borrowed(p) }).collect();
    let arg_refs: Vec<&str> = arg_strings.iter().map(String::as_str).collect();
    unsafe {
        out_code.write(0);
        out_output.write(ptr::null_mut());
        out_errors.write(ptr::null_mut());
    }
    match run_process(&program, &arg_refs, &cwd, i128::from(timeout_ms)) {
        ProcessOutcome::Exited {
            code,
            output,
            errors,
        } => {
            unsafe {
                out_code.write(code);
                out_output.write(owned(&output));
                out_errors.write(owned(&errors));
            }
            0
        }
        ProcessOutcome::LaunchFailed => 1,
        ProcessOutcome::TimedOut => 2,
        ProcessOutcome::DecodeFailed => 3,
        ProcessOutcome::CaptureFailed => 4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temp_make_write_list_and_remove_round_trip() {
        assert_eq!(temp_dir("bad/prefix"), None);
        let root = temp_dir("accord-rt-os-").expect("temp dir created");
        let sub = format!("{root}/sub");
        assert!(make_dir(&sub));
        assert!(!make_dir(""));
        assert!(write_file(&format!("{sub}/b.bin"), &[98, 0, 255]));
        assert!(write_file(&format!("{sub}/a.bin"), &[97, 10]));
        assert!(!write_file(&format!("{root}/nope/x.bin"), &[1]));
        assert_eq!(
            list_dir(&sub),
            Listing::Entries(vec!["a.bin".into(), "b.bin".into()])
        );
        assert_eq!(list_dir(&format!("{root}/missing")), Listing::Missing);
        assert!(remove_dir(&root));
        assert_eq!(list_dir(&root), Listing::Missing);
        assert!(!remove_dir(&root));
    }

    #[test]
    fn sha256_matches_fips_180_4_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn run_process_rejects_bad_timeout_and_missing_program() {
        assert_eq!(
            run_process("accord-no-such-program-xyz", &[], ".", 5000),
            ProcessOutcome::LaunchFailed
        );
        assert_eq!(
            run_process("accord-no-such-program-xyz", &[], ".", 0),
            ProcessOutcome::LaunchFailed
        );
        assert_eq!(
            run_process("accord-no-such-program-xyz", &[], "", 5000),
            ProcessOutcome::LaunchFailed
        );
    }
}
