//! A file read to its end is closed in every executor, and so is one the
//! function that opened it doesn't read to its end, once that function
//! returns: a program that opens a file many times holds no more of the
//! system's handles than one that does so once. A second read of the same
//! `Chunks`, through any copy of it, still finds the input ended. Where
//! handles can't be counted, what each run gives is still checked.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// How long a run may take to write its first line, or to end once its
/// input has.
const PATIENCE: Duration = Duration::from_secs(120);

/// What `small.txt` holds: six bytes, read in one chunk.
const SMALL: &str = "a\nb\nc\n";

/// How the program reads each file it opens.
#[derive(Clone, Copy)]
enum Read {
    /// To its end, once.
    Once,
    /// To its end, then again through the same `Chunks`, which gives
    /// nothing more.
    Twice,
    /// Not at all, in the function that calls itself and in a helper that
    /// opens the file again: each is closed when its function returns.
    Unused,
    /// As items, until the first one, so no read observes the end.
    Until,
    /// Until a read fails: the file is locked, or a folder.
    Interrupted,
}

/// What a program that reads as [`Read::Interrupted`] opens: a file this
/// test holds locked, where a lock stops another process's reads, or else a
/// folder, which opens but can't be read.
const BLOCKED: &str = "blocked";

/// The file the program opens for `read`.
fn opened_path(read: Read) -> &'static str {
    match read {
        Read::Interrupted => BLOCKED,
        _ => "small.txt",
    }
}

/// A program that opens a file `n` times and reads it as `read` says,
/// writes how many reads gave what they should, then reads standard input,
/// so it waits while its handles are counted. A first read gives all six
/// bytes, and a second none. The function that opens the file calls itself
/// in tail position, with no parameter that can carry the file on.
fn program(n: u32, read: Read) -> String {
    let arm = match read {
        Read::Once => {
            "match fold chunk in chunks from Counter.start(): take(chunk: chunk) {
                | Ended(s) => many(n: n - 1, path: path, ok: if s.bytes == 6 { ok + 1 } else { ok })
                | Interrupted(state: s, message: m) => many(n: n - 1, path: path, ok: ok)
            }"
        }
        Read::Twice => {
            "match fold chunk in chunks from Counter.start(): take(chunk: chunk) {
                | Ended(s) => match fold chunk in chunks from Counter.start(): take(chunk: chunk) {
                    | Ended(t) => many(n: n - 1, path: path, ok: if s.bytes == 6 and t.bytes == 0 { ok + 1 } else { ok })
                    | Interrupted(state: t, message: m) => many(n: n - 1, path: path, ok: ok)
                }
                | Interrupted(state: s, message: m) => many(n: n - 1, path: path, ok: ok)
            }"
        }
        Read::Unused => "many(n: n - 1, path: path, ok: ok + opened(path: path))",
        Read::Until => {
            "match fold name in items(chunks: chunks, separator: 10) from r = Seen { names: 0 }: seen(r: r, name: name) until r.names >= 1 {
                | Ended(s) => many(n: n - 1, path: path, ok: if s.names == 1 { ok + 1 } else { ok })
                | Interrupted(state: s, message: m) => many(n: n - 1, path: path, ok: ok)
            }"
        }
        Read::Interrupted => {
            "match fold chunk in chunks from Counter.start(): take(chunk: chunk) {
                | Ended(s) => many(n: n - 1, path: path, ok: ok)
                | Interrupted(state: s, message: m) => many(n: n - 1, path: path, ok: ok + 1)
            }"
        }
    };
    let path = opened_path(read);
    format!(
        "runtime type Chunks
runtime type Items

enum Opened {{ File(chunks: Chunks), Missing(message: Text) }}

runtime fn stdin_chunks() -> Chunks / {{ stdin }}
runtime fn open_file(path: Text) -> Opened / {{ files_read }}
runtime fn write_stdout(text: Text) -> Bool / {{ stdout }}
runtime fn items(chunks: Chunks, separator: u8) -> Items

record Seen {{
    names: i64,
}}

fn seen(r: Seen, name: Text) -> Seen / {{ files_read }}
    requires 0 <= r.names and r.names < 1000000
    ensures 0 <= result.names and result.names < 1000000
{{
    Seen {{ names: if r.names < 999999 {{ r.names + 1 }} else {{ r.names }} }}
}}

/// Opens `path` and leaves it unread: 1 when it opened.
fn opened(path: Text) -> i64 / {{ files_read }}
    ensures result == 0 or result == 1
{{
    match open_file(path: path) {{
        | File(chunks) => 1
        | Missing(message: e) => 0
    }}
}}

machine Counter {{
    state {{
        bytes: i64,
    }}

    init start() {{
        next {{ bytes: 0 }}
    }}

    event take(chunk: Bytes)
        requires bytes + length(chunk) <= 9223372036854775807
    {{
        next {{ bytes: bytes + length(chunk) }}
    }}

    invariant nonneg: 0 <= bytes
}}

fn many(n: i64, path: Text, ok: i64) -> i64 / {{ files_read }}
    requires n >= 0 and n <= 1000000 and ok >= 0 and ok <= 1000000 - n
    decreases n
{{
    if n == 0 {{ ok }} else {{
        match open_file(path: path) {{
            | File(chunks) => {arm}
            | Missing(message: e) => many(n: n - 1, path: path, ok: ok)
        }}
    }}
}}

fn main(args: List<Text>) -> i32 / {{ stdin, files_read, stdout }}
{{
    let read = many(n: {n}, path: \"{path}\", ok: 0)
    let said = write_stdout(text: decimal(read))
    let line = write_stdout(text: \"\\n\")
    match fold chunk in stdin_chunks() from Counter.start(): take(chunk: chunk) {{
        | Ended(s) => 0
        | Interrupted(state: s, message: m) => 1
    }}
}}
"
    )
}

/// How many of the system's handles process `id` holds, where this test
/// can count them.
#[cfg(windows)]
fn handles(id: u32) -> Option<u64> {
    use std::ffi::c_void;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(access: u32, inherit: i32, id: u32) -> *mut c_void;
        fn GetProcessHandleCount(process: *mut c_void, count: *mut u32) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }
    const QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    // SAFETY: each call is given what its documentation asks for, and the
    // process handle is closed before returning.
    unsafe {
        let process = OpenProcess(QUERY_LIMITED_INFORMATION, 0, id);
        assert!(!process.is_null(), "process {id} can be looked at");
        let mut count = 0;
        let ok = GetProcessHandleCount(process, &mut count);
        CloseHandle(process);
        assert!(ok != 0, "process {id}'s handles can be counted");
        Some(u64::from(count))
    }
}

#[cfg(target_os = "linux")]
fn handles(id: u32) -> Option<u64> {
    let open = std::fs::read_dir(format!("/proc/{id}/fd")).expect("/proc lists the files");
    Some(open.count() as u64)
}

#[cfg(not(any(windows, target_os = "linux")))]
fn handles(_: u32) -> Option<u64> {
    None
}

/// A child that is killed if the test stops before it ends.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Waits at most [`PATIENCE`] for what `work` gives, on a thread of its
/// own.
fn within<T: Send + 'static>(what: &str, work: impl FnOnce() -> T + Send + 'static) -> T {
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = send.send(work());
    });
    receive
        .recv_timeout(PATIENCE)
        .unwrap_or_else(|_| panic!("{what} within {PATIENCE:?}"))
}

/// Runs `command`, which must write `want` as its first line, then wait on
/// standard input, exit 0 once it ends, and write nothing to standard
/// error; the handles it held while it waited, where they can be counted.
fn counted(mut command: Command, name: &str, want: &str, paused: impl FnOnce()) -> Option<u64> {
    let mut child = Running(
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap_or_else(|error| panic!("{name} starts: {error}")),
    );
    let stdout = child.0.stdout.take().expect("its output");
    let stderr = child.0.stderr.take().expect("its errors");
    // Read standard error all along, so a full pipe can't stop the run.
    let errors = std::thread::spawn(move || std::io::read_to_string(stderr).unwrap_or_default());
    let (line, rest) = within(&format!("{name} writes its first line"), move || {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        reader.read_line(&mut line).expect("its first line");
        (line, reader)
    });
    let count = handles(child.0.id());
    paused();
    drop(child.0.stdin.take());
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.0.try_wait().expect("it can be waited for") {
            break status;
        }
        assert!(
            started.elapsed() < PATIENCE,
            "{name} ends within {PATIENCE:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    drop(rest);
    let stderr = errors.join().expect("its errors read");
    assert_eq!(
        line.trim_end(),
        want,
        "{name}: its first line; stderr: {stderr}"
    );
    assert!(
        stderr.is_empty(),
        "{name}: nothing on standard error: {stderr}"
    );
    assert_eq!(status.code(), Some(0), "{name}: its exit code");
    count
}

/// A new folder for `what`, holding `small.txt` and the program; it is
/// never one that was there before.
fn folder(what: &str, source: &str) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "accord-handles-{}-{}-{what}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir(&dir).unwrap_or_else(|error| panic!("{} is new: {error}", dir.display()));
    std::fs::write(dir.join("small.txt"), SMALL).expect("written");
    std::fs::write(dir.join("main.accord"), source).expect("written");
    dir
}

/// Makes [`BLOCKED`] in `dir` a file whose reads fail: on Windows, one this
/// test holds locked until what it gives is dropped.
#[cfg(windows)]
fn blocked(dir: &Path) -> Option<std::fs::File> {
    let file = std::fs::File::create(dir.join(BLOCKED)).expect("created");
    std::io::Write::write_all(&mut &file, SMALL.as_bytes()).expect("written");
    file.lock().expect("locked");
    Some(file)
}

/// Makes [`BLOCKED`] in `dir` a folder, which opens but can't be read.
#[cfg(not(windows))]
fn blocked(dir: &Path) -> Option<std::fs::File> {
    std::fs::create_dir(dir.join(BLOCKED)).expect("created");
    None
}

fn accord(dir: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_accord"));
    command.current_dir(dir);
    command
}

/// The executors that can run the program in `dir`, each as the command
/// that runs it: `accord run`, then the native executable when a clang
/// builds it, then the TypeScript module in Node.
fn executors(dir: &Path) -> Vec<(&'static str, Command)> {
    let mut run = accord(dir);
    run.args(["run", "main.accord"]);
    let mut out = vec![("interpreter", run)];
    let built = accord(dir)
        .args(["build", "main.accord", "--target", "native"])
        .args(["--out", "native"])
        .output()
        .expect("accord build runs");
    let stderr = String::from_utf8_lossy(&built.stderr);
    if built.status.code() == Some(4) && stderr.contains("[ACC0017]") {
        assert!(
            std::env::var_os("CI").is_none(),
            "CI must have a clang in range: {stderr}"
        );
        eprintln!("not built natively: {stderr}");
    } else {
        assert!(built.status.success(), "built natively: {stderr}");
        let executable = dir
            .join("native/main")
            .with_extension(std::env::consts::EXE_EXTENSION);
        let mut native = Command::new(executable);
        native.current_dir(dir);
        out.push(("native", native));
    }
    let built = accord(dir)
        .args(["build", "main.accord", "--out", "ts"])
        .output()
        .expect("accord build runs");
    assert!(
        built.status.success(),
        "built as TypeScript: {}",
        String::from_utf8_lossy(&built.stderr)
    );
    std::fs::write(dir.join("ts/package.json"), "{\"type\":\"module\"}\n").expect("written");
    let node = std::env::var("ACCORD_NODE").unwrap_or_else(|_| "node".to_string());
    let mut typescript = Command::new(node);
    typescript
        .current_dir(dir)
        .arg("--experimental-strip-types")
        .arg("--disable-warning=ExperimentalWarning")
        .arg("ts/accord-main.ts");
    out.push(("typescript", typescript));
    out
}

/// Reading many files as `read` says gives what it should, and holds no
/// more handles than reading one, give or take a few the executor opens
/// for itself.
fn bounded(read: Read, what: &str) {
    const MANY: u32 = 300;
    const SLACK: u64 = 16;
    let one = folder(&format!("{what}-1"), &program(1, read));
    let many = folder(&format!("{what}-{MANY}"), &program(MANY, read));
    let locks = matches!(read, Read::Interrupted).then(|| [blocked(&one), blocked(&many)]);
    for ((name, once), (_, repeated)) in executors(&one).into_iter().zip(executors(&many)) {
        let base = counted(once, name, "1", || {});
        let after = counted(repeated, name, &MANY.to_string(), || {});
        match (base, after) {
            (Some(base), Some(after)) => assert!(
                after <= base + SLACK,
                "{name}, {what}: {base} handles after reading one file, {after} after reading {MANY}"
            ),
            _ => eprintln!("{name}, {what}: handles can't be counted on this system"),
        }
    }
    drop(locks);
    std::fs::remove_dir_all(one).ok();
    std::fs::remove_dir_all(many).ok();
}

#[test]
fn a_file_read_to_its_end_is_closed() {
    bounded(Read::Once, "once");
}

#[test]
fn a_file_read_again_after_its_end_is_closed_and_still_ended() {
    bounded(Read::Twice, "twice");
}

#[test]
fn a_file_left_unread_is_closed_when_its_function_returns() {
    bounded(Read::Unused, "unused");
}

#[test]
fn a_file_until_stops_before_its_end_is_closed_when_its_function_returns() {
    bounded(Read::Until, "until");
}

#[test]
fn a_file_whose_read_fails_is_closed_when_its_function_returns() {
    bounded(Read::Interrupted, "interrupted");
}

#[test]
fn only_a_new_open_sees_bytes_appended_after_eof() {
    let (counter, _) = include_str!("../../../conformance/run/stream-twice/main.accord")
        .split_once("fn main(")
        .expect("the stream case defines total before main");
    // Signal EOF to the parent, then wait for it to append and close stdin.
    let main = r#"
runtime fn stdin_chunks() -> Chunks / { stdin }
fn main(args: List<Text>) -> i32 / { files_read, stdout, stdin } {
    match open_file(path: "small.txt") {
        | File(c) => {
            let alias = c
            let first = total(chunks: c)
            let sent = write_stdout(text: decimal(first))
            let line = write_stdout(text: "\n")
            let wait = total(chunks: stdin_chunks())
            let again = total(chunks: alias)
            match open_file(path: "small.txt") {
                | File(d) => if again == 0 and total(chunks: d) == 9 { 0 } else { 1 }
                | Missing(message: err) => 2
            }
        }
        | Missing(message: err) => 3
    }
}
"#;
    let dir = folder("append", &format!("{counter}{main}"));
    let path = dir.join("small.txt");
    for (name, command) in executors(&dir) {
        std::fs::write(&path, SMALL).expect("reset before each executor");
        counted(command, name, "6", || {
            use std::io::Write;
            std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .and_then(|mut file| file.write_all(b"xyz"))
                .expect("append after EOF");
        });
    }
    std::fs::remove_dir_all(dir).expect("removed test files");
}

#[test]
fn resumed_items_share_buffered_input_but_number_each_fold_from_one() {
    let (steps, _) = include_str!("../../../conformance/run/fold-step/main.accord")
        .split_once("fn main(")
        .unwrap();
    let main = r#"
fn traverse(reader: Items) -> i64 / { stdout } {
    let first = Seen { names: 0, stopped: false }
    match fold name in reader from r = first: seen(r: r, name: name) until r.stopped {
        | Ended(last) => last.names
        | Interrupted(state: last, message: _) => 0 - 1
    }
}

fn main(args: List<Text>) -> i32 / { stdin, stdout } {
    let reader = items(chunks: stdin_chunks(), separator: 0)
    let alias = reader
    let first = traverse(reader: reader)
    let rest = traverse(reader: alias)
    let again = traverse(reader: reader)
    if first == 1 and rest == 2 and again == 0 { 0 } else { 1 }
}
"#;
    let dir = folder("resume", &format!("{steps}{main}"));
    let input = dir.join("input");
    for (name, mut command) in executors(&dir) {
        for (bytes, code, stdout) in [
            (
                &b"stop\0next\0last"[..],
                0,
                "1: [stop]\n1: [next]\n2: [last]\n",
            ),
            (&b"stop\0next\0\xff"[..], 4, "1: [stop]\n1: [next]\n"),
        ] {
            std::fs::write(&input, bytes).unwrap();
            let output = command
                .stdin(std::fs::File::open(&input).unwrap())
                .output()
                .unwrap();
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert_eq!(output.status.code(), Some(code), "{name}: {stderr}");
            assert_eq!(output.stdout, stdout.as_bytes(), "{name}");
            if code == 4 {
                assert!(stderr.contains("item 2 isn't UTF-8"), "{name}: {stderr}");
            }
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}
