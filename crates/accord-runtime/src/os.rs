//! Whole-value file, directory, hashing, and process operations shared between
//! the Accord interpreter and native executables.

use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::ptr;
use std::time::Duration;

use crate::{Header, accord_alloc, borrowed, elements, failure, holdable, list, owned, written};

#[cfg(unix)]
#[path = "os_unix.rs"]
mod platform;

#[cfg(windows)]
#[path = "os_windows.rs"]
mod platform;

#[cfg(not(any(unix, windows)))]
mod platform {
    use std::fs;
    use std::hash::{BuildHasher, RandomState};
    use std::io;
    use std::path::Path;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    use super::ProcessOutcome;

    static FALLBACK_COUNTER: AtomicU64 = AtomicU64::new(1);

    pub(super) fn fill_random_bytes(buf: &mut [u8; 16]) {
        let seq = FALLBACK_COUNTER.fetch_add(1, Ordering::Relaxed);
        let a = RandomState::new().hash_one((seq, 0u8));
        let b = RandomState::new().hash_one((seq, 1u8));
        buf[..8].copy_from_slice(&a.to_le_bytes());
        buf[8..].copy_from_slice(&b.to_le_bytes());
    }

    pub(super) fn replace_file(src: &Path, dst: &Path) -> io::Result<()> {
        fs::rename(src, dst)
    }

    pub(super) fn remove_dir_all(path: &str) -> io::Result<()> {
        fs::remove_dir_all(path)
    }

    pub(super) fn run_process(
        _program: &str,
        _args: &[&str],
        _cwd: &str,
        _timeout: Duration,
    ) -> ProcessOutcome {
        ProcessOutcome::LaunchFailed
    }
}

#[cfg(any(unix, windows))]
pub(super) const PROCESS_CAPTURE_LIMIT: u64 = 16 * 1024 * 1024;
#[cfg(any(unix, windows))]
pub(super) const POST_EXIT_GRACE: Duration = Duration::from_millis(100);

fn random_hex_128() -> String {
    let mut bytes = [0u8; 16];
    platform::fill_random_bytes(&mut bytes);
    let mut out = String::with_capacity(32);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Removes a staged sibling temp file on drop unless disarmed after rename.
struct TempFileGuard(Option<PathBuf>);

impl TempFileGuard {
    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = fs::remove_file(path);
        }
    }
}

/// Outcome of [`list_dir`].
#[derive(Debug, PartialEq, Eq)]
pub enum Listing {
    Entries(Vec<String>),
    Missing,
    Failed,
}

/// Atomically writes `content` to `path` via a sibling temporary file,
/// `sync_all`, and rename, or says why it can't.
pub fn write_file(path: &str, content: &[u8]) -> Result<(), String> {
    replace_content(path, content).map_err(|error| failure(&error))
}

fn replace_content(path: &str, content: &[u8]) -> io::Result<()> {
    if path.is_empty() {
        return Err(io::ErrorKind::NotFound.into());
    }
    let dst = Path::new(path);
    let parent = match dst.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };

    #[cfg(unix)]
    let existing_mode = {
        use std::os::unix::fs::PermissionsExt;
        fs::symlink_metadata(dst)
            .ok()
            .filter(|m| m.file_type().is_file())
            .map(|m| m.permissions().mode() & 0o777)
    };

    let mut staged: Option<(fs::File, PathBuf)> = None;
    for _ in 0..16 {
        let candidate = parent.join(format!(".accord-tmp-{}", random_hex_128()));
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&candidate) {
            Ok(file) => {
                staged = Some((file, candidate));
                break;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    let Some((file, tmp_path)) = staged else {
        return Err(io::ErrorKind::AlreadyExists.into());
    };
    let mut guard = TempFileGuard(Some(tmp_path.clone()));

    {
        let mut file = file;
        file.write_all(content)?;
        #[cfg(unix)]
        if let Some(mode) = existing_mode {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(mode))?;
        }
        file.sync_all()?;
    }

    platform::replace_file(&tmp_path, dst)?;
    guard.disarm();
    Ok(())
}

/// Creates `path` and any missing parent directories. Empty paths fail.
pub fn make_dir(path: &str) -> bool {
    !path.is_empty() && fs::create_dir_all(path).is_ok()
}

/// Removes `path` and its contents recursively.
pub fn remove_dir(path: &str) -> bool {
    platform::remove_dir_all(path).is_ok()
}

/// Creates a fresh temporary directory whose name starts with `prefix`
/// (rejecting path separators, NUL, and `..`).
pub fn temp_dir(prefix: &str) -> Option<String> {
    if prefix.contains(['/', '\\', ':', '\0']) || prefix.contains("..") {
        return None;
    }
    let builder = &mut fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    for _ in 0..64 {
        let suffix = random_hex_128();
        let path = std::env::temp_dir()
            .join(format!("{prefix}{suffix}"))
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
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => return Listing::Failed,
        };
        let kind = match entry.file_type() {
            Ok(kind) => kind,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => return Listing::Failed,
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

/// C-ABI wrapper for [`write_file`]: 1 when written, or 0 with why it wasn't,
/// an owned `Text`, written to `*message`.
///
/// # Safety
///
/// `path` must be a valid `Text`, `content` a valid `Bytes` and `message` a
/// writable pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_write_file(
    path: *const Header,
    content: *const Header,
    message: *mut *mut Header,
) -> u8 {
    let path = unsafe { borrowed(path) };
    let data = unsafe { elements::<u8>(content) };
    unsafe { written(write_file(&path, data), message) }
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
    let mut out = String::with_capacity(64);
    for word in h {
        let _ = write!(out, "{word:08x}");
    }
    out
}

/// Runs `program` with `args` in `cwd`, enforcing `timeout_ms` and the 16 MiB
/// per-stream capture limit, with process-tree containment.
pub fn run_process(program: &str, args: &[&str], cwd: &str, ms: i128) -> ProcessOutcome {
    if !(1..=i128::from(i32::MAX)).contains(&ms) || cwd.is_empty() {
        return ProcessOutcome::LaunchFailed;
    }
    platform::run_process(program, args, cwd, Duration::from_millis(ms as u64))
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
    use std::time::Instant;

    #[test]
    fn temp_make_write_list_and_remove_round_trip() {
        assert_eq!(temp_dir("bad/prefix"), None);
        assert_eq!(temp_dir("bad\\prefix"), None);
        assert_eq!(temp_dir("bad:prefix"), None);
        assert_eq!(temp_dir("bad..prefix"), None);
        assert_eq!(temp_dir("bad\0prefix"), None);

        let root = temp_dir("accord-rt-os-").expect("temp dir created");
        let name = Path::new(&root).file_name().unwrap().to_str().unwrap();
        let suffix = name.strip_prefix("accord-rt-os-").unwrap();
        assert_eq!(suffix.len(), 32);
        assert!(suffix.bytes().all(|b| b.is_ascii_hexdigit()));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&root).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700);
        }

        let sub = format!("{root}/sub");
        assert!(make_dir(&sub));
        assert!(!make_dir(""));
        assert_eq!(write_file(&format!("{sub}/b.bin"), &[98, 0, 255]), Ok(()));
        assert_eq!(write_file(&format!("{sub}/a.bin"), &[97, 10]), Ok(()));
        assert_eq!(write_file(&format!("{sub}/a.bin"), &[1, 2, 3, 4]), Ok(()));
        assert_eq!(fs::read(format!("{sub}/a.bin")).unwrap(), vec![1, 2, 3, 4]);
        let missing = Err("No such file or directory".to_string());
        assert_eq!(write_file(&format!("{root}/nope/x.bin"), &[1]), missing);
        assert_eq!(write_file("", &[1]), missing);
        let folder = write_file(&sub, &[1]).expect_err("a folder isn't replaced");
        assert!(
            ["Is a directory", "Permission denied"].contains(&folder.as_str()),
            "{folder}"
        );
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
    fn write_file_concurrent_overwrites_are_atomic() {
        let root = temp_dir("accord-rt-atomic-").expect("temp dir");
        let target = format!("{root}/shared.bin");
        let payload_a = vec![b'A'; 64 * 1024];
        let payload_b = vec![b'B'; 64 * 1024];
        assert_eq!(write_file(&target, &payload_a), Ok(()));

        let t1 = target.clone();
        let pa = payload_a.clone();
        let h1 = std::thread::spawn(move || {
            for _ in 0..20 {
                assert_eq!(write_file(&t1, &pa), Ok(()));
            }
        });
        let t2 = target.clone();
        let pb = payload_b.clone();
        let h2 = std::thread::spawn(move || {
            for _ in 0..20 {
                assert_eq!(write_file(&t2, &pb), Ok(()));
            }
        });
        for _ in 0..40 {
            if let Ok(bytes) = fs::read(&target) {
                assert!(bytes == payload_a || bytes == payload_b);
            }
        }
        h1.join().unwrap();
        h2.join().unwrap();
        assert_eq!(list_dir(&root), Listing::Entries(vec!["shared.bin".into()]));
        assert!(remove_dir(&root));
    }

    #[cfg(unix)]
    #[test]
    fn unix_write_file_preserves_mode_and_list_dir_skips_broken_symlink() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let root = temp_dir("accord-rt-unix-").expect("temp dir");
        let file = format!("{root}/script.sh");
        assert_eq!(write_file(&file, b"first"), Ok(()));
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(write_file(&file, b"second"), Ok(()));
        assert_eq!(fs::read(&file).unwrap(), b"second");
        let mode = fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755);

        symlink(format!("{root}/does-not-exist"), format!("{root}/broken")).unwrap();
        assert_eq!(list_dir(&root), Listing::Entries(vec!["script.sh".into()]));
        assert!(remove_dir(&root));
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

    #[cfg(windows)]
    #[test]
    fn windows_run_process_handles_still_active_code_and_grandchild_pipe_timeout() {
        let comspec = std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".to_string());
        // Exit code 259 == STILL_ACTIVE on Windows.
        assert_eq!(
            run_process(&comspec, &["/C", "echo ok& exit /B 259"], ".", 5000),
            ProcessOutcome::Exited {
                code: 259,
                output: "ok\r\n".into(),
                errors: String::new(),
            }
        );

        // Instant-exit stress test across 20 runs.
        for _ in 0..20 {
            assert_eq!(
                run_process(&comspec, &["/C", "exit /B 0"], ".", 5000),
                ProcessOutcome::Exited {
                    code: 0,
                    output: String::new(),
                    errors: String::new(),
                }
            );
        }

        // Direct child spawns a long-lived grandchild that inherits stdout and
        // exits immediately; Job Object + post-exit grace must terminate the
        // grandchild instead of hanging for 30 seconds.
        let start = Instant::now();
        let outcome = run_process(
            &comspec,
            &["/C", "start /B ping -n 30 127.0.0.1 & exit /B 0"],
            ".",
            3000,
        );
        assert_eq!(outcome, ProcessOutcome::TimedOut);
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "grandchild pipe leak took {:?}",
            start.elapsed()
        );
    }

    #[cfg(unix)]
    #[test]
    fn unix_run_process_handles_instant_exit_and_grandchild_pipe_timeout() {
        // Instant-exit stress test across 20 runs (exercises fast exit / ESRCH).
        for _ in 0..20 {
            assert_eq!(
                run_process("/bin/sh", &["-c", "exit 7"], ".", 5000),
                ProcessOutcome::Exited {
                    code: 7,
                    output: String::new(),
                    errors: String::new(),
                }
            );
        }

        // Grandchild inherits stdout and sleeps 30s while leader exits immediately.
        let start = Instant::now();
        let outcome = run_process("/bin/sh", &["-c", "sleep 30 & exit 0"], ".", 3000);
        assert_eq!(outcome, ProcessOutcome::TimedOut);
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "grandchild pipe leak took {:?}",
            start.elapsed()
        );
    }
}
