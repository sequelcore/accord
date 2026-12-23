//! Whole-value file and directory operations shared between the Accord
//! interpreter and native executables.

use std::fs;
use std::hash::{BuildHasher, RandomState};
use std::io;
use std::ptr;

use crate::{Header, borrowed, elements, holdable, list, owned};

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
}
