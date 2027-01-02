//! Two solver wrappers with the same file metadata and version response.
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Writes the executable `name`, always with the same modification time.
pub fn tool(dir: &Path, name: &str, content: &[u8]) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, content).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let file = fs::File::options().write(true).open(&path).unwrap();
    file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000))
        .unwrap();
    path
}

pub fn identity(path: &Path) -> (u64, SystemTime) {
    let metadata = path.metadata().unwrap();
    (metadata.len(), metadata.modified().unwrap())
}

/// A script that hands everything to `real` or, when `mute`, hands it only
/// `--version` and answers no query. Both are equally long.
pub fn solver(dir: &Path, real: &str, mute: bool) -> PathBuf {
    let name = if cfg!(windows) {
        "solver.cmd"
    } else {
        "solver"
    };
    #[cfg(windows)]
    let (start, silence, comment, rest, end) = (
        "@echo off",
        "if not \"%~1\"==\"--version\" exit /b 0",
        "rem ",
        format!("\"{real}\" %*"),
        "\r\n",
    );
    #[cfg(not(windows))]
    let (start, silence, comment, rest, end) = (
        "#!/bin/sh",
        "[ \"$1\" = --version ] || exit 0",
        "# ",
        format!("exec \"{real}\" \"$@\""),
        "\n",
    );
    let line = if mute {
        silence.to_string()
    } else {
        format!("{comment}{}", "x".repeat(silence.len() - comment.len()))
    };
    tool(
        dir,
        name,
        format!("{start}{end}{line}{end}{rest}{end}").as_bytes(),
    )
}
