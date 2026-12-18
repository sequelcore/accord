//! Whole-value host operations. No open handle crosses the Accord boundary.
use super::Value;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{self, Read};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn variant(ty: &str, tag: &str, fields: Vec<(String, Value)>) -> Value {
    Value::Variant(ty.into(), tag.into(), fields)
}

fn bytes(values: &[Value]) -> Option<Vec<u8>> {
    values
        .iter()
        .map(|v| match v {
            Value::Int(i) => u8::try_from(*i).ok(),
            _ => None,
        })
        .collect()
}

pub(super) fn call(name: &str, args: &[(String, Value)]) -> Option<Value> {
    use Value::{Int, List, Text};
    Some(match (name, args) {
        ("sha256", [(_, List(data))]) => Text(format!("{:x}", Sha256::digest(bytes(data)?))),
        ("utf8", [(_, Text(text))]) => {
            Value::list(text.bytes().map(|b| Int(i128::from(b))).collect())
        }
        ("write_file", [(_, Text(path)), (_, List(data))]) => variant(
            "WriteResult",
            if fs::write(path, bytes(data)?).is_ok() {
                "Written"
            } else {
                "WriteFailed"
            },
            vec![],
        ),
        ("make_dir", [(_, Text(path))]) => variant(
            "Made",
            if !path.is_empty() && fs::create_dir_all(path).is_ok() {
                "Created"
            } else {
                "CreateFailed"
            },
            vec![],
        ),
        ("remove_dir", [(_, Text(path))]) => variant(
            "Removed",
            if fs::remove_dir_all(path).is_ok() {
                "Deleted"
            } else {
                "DeleteFailed"
            },
            vec![],
        ),
        ("temp_dir", [(_, Text(prefix))]) => match temporary(prefix) {
            Some(path) => variant("Temporary", "Ready", vec![("path".into(), Text(path))]),
            None => variant("Temporary", "TempFailed", vec![]),
        },
        ("list_dir", [(_, Text(path))]) => listing(path),
        (
            "run_process",
            [
                (_, Text(program)),
                (_, List(args)),
                (_, Text(cwd)),
                (_, Int(ms)),
            ],
        ) => {
            let args = args
                .iter()
                .map(|v| match v {
                    Text(s) => Some(s.as_str()),
                    _ => None,
                })
                .collect::<Option<Vec<_>>>()?;
            process(program, &args, cwd, *ms)
        }
        _ => return None,
    })
}

fn temporary(prefix: &str) -> Option<String> {
    use std::hash::{BuildHasher, RandomState};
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
        accord_runtime::holdable(0, &path).ok()?;
        match builder.create(&path) {
            Ok(()) => return Some(path),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(_) => break,
        }
    }
    None
}

fn listing(path: &str) -> Value {
    let failed = || variant("Listing", "ListFailed", vec![]);
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return variant("Listing", "Missing", vec![]);
        }
        Err(_) => return failed(),
    };
    let mut names = Vec::new();
    for entry in entries {
        let Ok(entry) = entry else { return failed() };
        let Ok(kind) = entry.file_type() else {
            return failed();
        };
        if kind.is_file() {
            let Ok(name) = entry.file_name().into_string() else {
                return failed();
            };
            if accord_runtime::holdable(0, &name).is_err() {
                return failed();
            }
            names.push(name);
        }
    }
    names.sort_unstable();
    variant(
        "Listing",
        "Entries",
        vec![(
            "names".into(),
            Value::List(std::sync::Arc::new(
                names.into_iter().map(Value::Text).collect(),
            )),
        )],
    )
}

const LIMIT: u64 = 16 * 1024 * 1024;

// Drain both pipes concurrently. A descendant can inherit a pipe, so waiting
// for EOF must share the child's deadline too.
fn capture(
    pipe: impl Read + Send + 'static,
) -> io::Result<std::sync::mpsc::Receiver<io::Result<Vec<u8>>>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new().spawn(move || {
        let mut data = Vec::new();
        let result = pipe.take(LIMIT + 1).read_to_end(&mut data).map(|_| data);
        let _ = tx.send(result);
    })?;
    Ok(rx)
}

fn process(program: &str, args: &[&str], cwd: &str, ms: i128) -> Value {
    let failure = |tag| variant("ProcessResult", tag, vec![]);
    if !(1..=i128::from(i32::MAX)).contains(&ms) || cwd.is_empty() {
        return failure("LaunchFailed");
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
        return failure("LaunchFailed");
    }
    let Ok(mut child) = Command::new(program)
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    else {
        return failure("LaunchFailed");
    };
    let start = Instant::now();
    let timeout = Duration::from_millis(ms as u64);
    let result = (|| {
        let out = capture(child.stdout.take()?).ok()?;
        let err = capture(child.stderr.take()?).ok()?;
        let mut streams = [("output", out, None), ("errors", err, None)];
        let status = loop {
            for (_, rx, bytes) in &mut streams {
                if bytes.is_none() {
                    match rx.try_recv() {
                        Ok(Ok(data)) if data.len() as u64 <= LIMIT => *bytes = Some(data),
                        Err(std::sync::mpsc::TryRecvError::Empty) => {}
                        _ => return None,
                    }
                }
            }
            if let Some(status) = child.try_wait().ok()?
                && streams.iter().all(|(_, _, data)| data.is_some())
            {
                break status;
            }
            if start.elapsed() >= timeout {
                return Some(failure("TimedOut"));
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        let mut fields = vec![("code".into(), Value::Int(status.code()?.into()))];
        for (name, _, data) in streams {
            let data = data?;
            let Ok(text) = String::from_utf8(data) else {
                return Some(failure("DecodeFailed"));
            };
            if accord_runtime::holdable(0, &text).is_err() {
                return Some(failure("DecodeFailed"));
            }
            fields.push((name.into(), Value::Text(text)));
        }
        Some(variant("ProcessResult", "Exited", fields))
    })();
    let _ = child.kill();
    if child.wait().is_err() {
        return failure("CaptureFailed");
    }
    result.unwrap_or_else(|| failure("CaptureFailed"))
}
