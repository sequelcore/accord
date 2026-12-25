//! `file:` URIs and the paths they name.
//!
//! The conversions take the platform's rules as a value, so every host tests
//! both. A URI that doesn't name exactly one local path gives none.

use std::path::{Path, PathBuf};

/// Whose paths a URI names.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Rules {
    Windows,
    Posix,
}

const HOST: Rules = if cfg!(windows) {
    Rules::Windows
} else {
    Rules::Posix
};

/// The path a `file:` URI names. None when the URI has another scheme, a
/// query, a fragment, a malformed escape, bytes that aren't UTF-8, or a host
/// this platform can't reach through a path.
///
/// On Windows a drive letter comes out in upper case, so the spellings
/// clients use for one file give one path.
pub(crate) fn uri_to_path(uri: &str) -> Option<PathBuf> {
    decode(uri, HOST).map(PathBuf::from)
}

/// The `file:` URI of a path; a relative path is taken from the current
/// directory. A name that isn't Unicode is written with replacement
/// characters, so its URI doesn't lead back to the file.
///
/// Clients spell the same URI differently (`file:///d%3A/`). To answer about
/// a document that a client opened, send back the URI it used.
pub(crate) fn path_to_uri(path: &Path) -> String {
    // `/a` has a root but no drive on Windows; `absolute` would add one.
    let absolute = if path.has_root() {
        None
    } else {
        std::path::absolute(path).ok()
    };
    let path = absolute.as_deref().unwrap_or(path);
    encode(&path.to_string_lossy(), HOST)
}

fn decode(uri: &str, rules: Rules) -> Option<String> {
    let (scheme, rest) = uri.split_once(':')?;
    if !scheme.eq_ignore_ascii_case("file") || rest.contains(['?', '#']) {
        return None;
    }
    let (host, path) = match rest.strip_prefix("//") {
        Some(rest) => rest.split_at(rest.find('/')?),
        None => ("", rest),
    };
    let host = unescape(host)?;
    let path = unescape(path)?;
    if !path.starts_with('/') {
        return None;
    }
    let local = host.is_empty() || host.eq_ignore_ascii_case("localhost");
    match rules {
        Rules::Posix => local.then_some(path),
        Rules::Windows if local => {
            let path = path
                .strip_prefix('/')
                .filter(|path| has_drive(path))
                .unwrap_or(&path);
            Some(plain(path).replace('/', "\\"))
        }
        Rules::Windows => {
            let named = |c: char| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | '$');
            // `\\.\` names devices, not a host.
            (host.chars().all(named) && host != "." && host != "..")
                .then(|| format!("//{host}{path}").replace('/', "\\"))
        }
    }
}

fn encode(path: &str, rules: Rules) -> String {
    let path = match rules {
        Rules::Windows => plain(path),
        Rules::Posix => path.to_string(),
    };
    let mut uri = String::from("file:");
    let rest = match rules {
        // A share's `//host/` is already an authority.
        Rules::Windows if path.starts_with("//") => path.as_str(),
        Rules::Windows if has_drive(&path) => {
            uri.push_str("///");
            uri.push_str(&path[..2]);
            &path[2..]
        }
        _ => {
            uri.push_str(if path.starts_with('/') { "//" } else { "///" });
            path.as_str()
        }
    };
    for byte in rest.bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

/// A Windows path with `/` separators, its drive in upper case and no `\\?\`
/// prefix where the path has a form without one.
fn plain(path: &str) -> String {
    let path = path.replace('\\', "/");
    let path = match path.strip_prefix("//?/") {
        Some(rest) if has_drive(rest) => rest.to_string(),
        Some(rest) => match rest.split_at_checked(4) {
            Some((unc, share)) if unc.eq_ignore_ascii_case("UNC/") => format!("//{share}"),
            _ => path,
        },
        None => path,
    };
    if has_drive(&path) {
        path[..1].to_ascii_uppercase() + &path[1..]
    } else {
        path
    }
}

/// Whether a path starts with a drive's root, such as `D:/`.
fn has_drive(path: &str) -> bool {
    matches!(path.as_bytes(), [letter, b':', b'/' | b'\\', ..] if letter.is_ascii_alphabetic())
}

/// The text a percent-encoded part stands for. A NUL ends a path early in a
/// system call, so a part that holds one stands for nothing.
fn unescape(part: &str) -> Option<String> {
    let digit = |byte: u8| char::from(byte).to_digit(16);
    let mut bytes = Vec::with_capacity(part.len());
    let mut rest = part.as_bytes();
    while let [byte, after @ ..] = rest {
        rest = after;
        if *byte != b'%' {
            bytes.push(*byte);
            continue;
        }
        let [high, low, after @ ..] = rest else {
            return None;
        };
        rest = after;
        bytes.push(u8::try_from(digit(*high)? * 16 + digit(*low)?).ok()?);
    }
    String::from_utf8(bytes)
        .ok()
        .filter(|text| !text.contains('\0'))
}

#[cfg(test)]
mod tests {
    use super::Rules::{Posix, Windows};
    use super::*;

    #[test]
    fn windows_paths_round_trip() {
        for (path, uri) in [
            (r"D:\src\a.accord", "file:///D:/src/a.accord"),
            (r"D:\", "file:///D:/"),
            (
                r"C:\My Files\año 𝑥#1%.accord",
                "file:///C:/My%20Files/a%C3%B1o%20%F0%9D%91%A5%231%25.accord",
            ),
            (
                r"\\server\share\a b.accord",
                "file://server/share/a%20b.accord",
            ),
            (r"\\wsl$\Ubuntu\a", "file://wsl%24/Ubuntu/a"),
            (r"\home\user\a.accord", "file:///home/user/a.accord"),
        ] {
            assert_eq!(encode(path, Windows), uri);
            assert_eq!(decode(uri, Windows).as_deref(), Some(path));
        }
    }

    #[test]
    fn posix_paths_round_trip() {
        for (path, uri) in [
            ("/home/user/a.accord", "file:///home/user/a.accord"),
            ("/", "file:///"),
            ("/a b/año?.accord", "file:///a%20b/a%C3%B1o%3F.accord"),
            // Neither a separator nor a drive here.
            (r"/a\b", "file:///a%5Cb"),
            ("/d:/a", "file:///d%3A/a"),
        ] {
            assert_eq!(encode(path, Posix), uri);
            assert_eq!(decode(uri, Posix).as_deref(), Some(path));
        }
    }

    #[test]
    fn spellings_of_one_windows_file_give_one_path() {
        for uri in [
            "file:///D:/src/a.accord",
            "file:///d:/src/a.accord",
            "file:///d%3A/src/a.accord",
            "file:///d%3a/src/a.accord",
            "FILE:///D:/src/a.accord",
            "file://localhost/D:/src/a.accord",
            "file:/D:/src/a.accord",
            "file:///d:%5Csrc%5Ca.accord",
            "file:////%3F/d:/src/a.accord",
        ] {
            let path = decode(uri, Windows);
            assert_eq!(path.as_deref(), Some(r"D:\src\a.accord"), "{uri}");
        }
    }

    #[test]
    fn verbatim_prefixes_are_left_out() {
        for (path, uri) in [
            (r"\\?\d:\src\a.accord", "file:///D:/src/a.accord"),
            (r"\\?\UNC\server\share\a", "file://server/share/a"),
            ("d:/src/a.accord", "file:///D:/src/a.accord"),
        ] {
            assert_eq!(encode(path, Windows), uri);
        }
    }

    #[test]
    fn uris_that_name_no_local_path_are_refused() {
        for uri in [
            "",
            "file:",
            "file://",
            "file:a.accord",
            "file://host",
            "/home/a.accord",
            "https://example.com/a.accord",
            "untitled:Untitled-1",
            "file:///a%",
            "file:///a%2",
            "file:///a%zz",
            "file:///a%+1",
            "file:///a%é",
            "file:///a%FF",
            "file:///a%00b",
            "file:///a?b",
            "file:///a#b",
        ] {
            assert_eq!(decode(uri, Windows), None, "{uri}");
            assert_eq!(decode(uri, Posix), None, "{uri}");
        }
        assert_eq!(decode("file://server/share/a", Posix), None);
        for uri in ["file://D:/a", "file://./pipe/a", "file://a%2Fb/c"] {
            assert_eq!(decode(uri, Windows), None, "{uri}");
        }
    }

    #[test]
    fn this_platforms_paths_round_trip() {
        let path = std::env::current_dir().unwrap().join("año 😀.accord");
        assert_eq!(uri_to_path(&path_to_uri(&path)), Some(path.clone()));
        assert_eq!(
            path_to_uri(Path::new("año 😀.accord")),
            path_to_uri(&path),
            "a relative path starts at the current directory"
        );
        let posix = Path::new("/home/user/a.accord");
        assert_eq!(path_to_uri(posix), "file:///home/user/a.accord");
        assert_eq!(uri_to_path(&path_to_uri(posix)).as_deref(), Some(posix));
    }
}
