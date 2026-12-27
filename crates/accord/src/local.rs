//! Private native state. A project may choose a cache, never the slot namespace.
use std::path::{Path, PathBuf};
use std::{fs, io};

pub(crate) fn home() -> Option<PathBuf> {
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(not(windows))]
    let base = std::env::home_dir().map(|p| p.join(".cache"));
    Some(base.filter(|p| p.is_absolute())?.join("accord"))
}

pub(crate) fn directory(path: &Path) -> io::Result<()> {
    // Most writes reuse a shard. Validate it without first asking the
    // filesystem to create a directory that already exists.
    match check(path, true) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        result => return result,
    }
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(path)?;
    check(path, true)
}

pub(crate) fn check(path: &Path, dir: bool) -> io::Result<()> {
    let metadata = path.symlink_metadata()?;
    let valid = if dir {
        metadata.is_dir()
    } else {
        metadata.is_file()
    };
    if valid && owned(path, &metadata) {
        Ok(())
    } else {
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

#[cfg(test)]
#[test]
fn directory_rechecks_existing_paths_on_every_use() {
    let root = std::env::temp_dir().join(format!("accord-directory-{}", std::process::id()));
    let path = root.join("nested");
    directory(&path).unwrap();
    directory(&path).unwrap();
    fs::remove_dir(&path).unwrap();
    fs::write(&path, b"untouched").unwrap();
    assert!(directory(&path).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"untouched");
    #[cfg(unix)]
    {
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&root, &path).unwrap();
        assert!(directory(&path).is_err());
    }
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
fn owned(_: &Path, metadata: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    unsafe extern "C" {
        fn geteuid() -> u32;
    }
    // SAFETY: geteuid has no arguments or preconditions.
    metadata.uid() == unsafe { geteuid() } && metadata.mode() & 0o022 == 0
}

#[cfg(windows)]
fn owned(path: &Path, metadata: &fs::Metadata) -> bool {
    use std::ffi::c_void;
    use std::os::windows::{ffi::OsStrExt, fs::MetadataExt};
    use std::ptr::null_mut;
    type Ptr = *mut c_void;
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn GetNamedSecurityInfoW(
            name: *const u16,
            kind: u32,
            info: u32,
            owner: *mut Ptr,
            group: *mut Ptr,
            dacl: *mut Ptr,
            sacl: *mut Ptr,
            descriptor: *mut Ptr,
        ) -> u32;
        fn GetTokenInformation(
            token: Ptr,
            class: u32,
            buffer: Ptr,
            size: u32,
            written: *mut u32,
        ) -> i32;
        fn EqualSid(a: Ptr, b: Ptr) -> i32;
        fn IsWellKnownSid(sid: Ptr, kind: i32) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LocalFree(memory: Ptr) -> Ptr;
    }
    const REPARSE_POINT: u32 = 0x400;
    if metadata.file_attributes() & REPARSE_POINT != 0 {
        return false;
    }
    let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let (mut owner, mut descriptor) = (null_mut(), null_mut());
    // TOKEN_USER starts with a SID pointer. Its variable-length SID fits
    // in SECURITY_MAX_SID_SIZE (68 bytes) after SID_AND_ATTRIBUTES.
    let mut user = [0usize; 32];
    let mut written = 0;
    const CURRENT_PROCESS_TOKEN: Ptr = -4isize as Ptr;
    // SAFETY: the path is terminated, buffers are aligned and live, and
    // both SID pointers remain valid until the descriptor is freed.
    unsafe {
        if GetTokenInformation(
            CURRENT_PROCESS_TOKEN,
            1,
            user.as_mut_ptr().cast(),
            std::mem::size_of_val(&user) as u32,
            &mut written,
        ) == 0
            || GetNamedSecurityInfoW(
                name.as_ptr(),
                1,
                1,
                &mut owner,
                null_mut(),
                null_mut(),
                null_mut(),
                &mut descriptor,
            ) != 0
        {
            return false;
        }
        // An elevated token can create files owned by the local
        // Administrators group, even inside its own profile.
        const WIN_BUILTIN_ADMINISTRATORS_SID: i32 = 26;
        let same = !owner.is_null()
            && (EqualSid(owner, user[0] as Ptr) != 0
                || IsWellKnownSid(owner, WIN_BUILTIN_ADMINISTRATORS_SID) != 0);
        LocalFree(descriptor);
        same
    }
}
