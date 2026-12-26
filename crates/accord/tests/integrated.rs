//! The file counting service as one application, by every executor: the
//! server, the program and its database, through failures and restarts.
//! `conformance/programs/file-counter-service` counts a request's body and
//! stores the counts under the request's job key. `client/e2e.test.mjs` adds
//! the browser and its gateway.
//!
//! Every fault comes from outside the server, as it would in use: a client
//! that leaves, a proxy that loses an answer, a trigger another program put
//! in the file. No executor has a mode for tests, and no test sleeps: each
//! waits for an answer, for the end of a stream or for a process to exit.
//!
//! `tests/service.rs` covers the server alone, and `tests/database.rs` the
//! database. The native executable needs clang, as in `tests/native.rs`:
//! without one in range it is left out, except in CI. Node is `ACCORD_NODE`
//! or the one on the `PATH`, 24.16 or newer.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Output, Stdio};
use std::sync::OnceLock;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

/// How long a host may take over anything it should do at once. The
/// interpreter in a debug build reads some 4 KB a second.
const PATIENCE: Duration = Duration::from_secs(180);

/// A deadline no test reaches, and a grace no shutdown needs.
const UNHURRIED: [&str; 4] = ["--deadline", "170000", "--shutdown-grace", "170000"];

/// One request at a time, so an answer shows that every earlier request has
/// ended.
const ONE_AT_A_TIME: [&str; 6] = [
    "--max-active",
    "1",
    "--deadline",
    "170000",
    "--shutdown-grace",
    "170000",
];

/// A command that serves a program, without its flags.
struct Host {
    name: &'static str,
    command: Vec<String>,
}

impl Host {
    fn command(&self, flags: &[&str]) -> Command {
        let mut command = Command::new(&self.command[0]);
        command.args(&self.command[1..]).args(flags);
        command
    }

    /// Runs the host with flags it must refuse. One that serves instead ends
    /// at once too, since its input is empty.
    fn refuses(&self, flags: &[&str]) {
        let what = format!("{}: {flags:?}", self.name);
        let output = self
            .command(&["--shutdown-on-stdin-eof"])
            .args(flags)
            .stdin(Stdio::null())
            .output()
            .expect("runs");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{what}: {stderr}");
        assert!(output.stdout.is_empty(), "{what}: it listened");
        assert!(stderr.contains("--db"), "{what}: {stderr}");
    }
}

fn node() -> String {
    std::env::var("ACCORD_NODE").unwrap_or_else(|_| "node".to_string())
}

fn text(path: &Path) -> String {
    path.to_str().expect("a Unicode path").to_string()
}

/// The conformance program `name`, copied outside the repository and built
/// for every executor.
fn built(name: &str) -> Vec<Host> {
    let from = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../conformance");
    let dir = std::env::temp_dir().join(format!("accord-integrated-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let place = format!("programs/{name}");
    // The copies keep their places in conformance, since the program's
    // accord.toml names the widths package by a relative path.
    for folder in [place.as_str(), "packages/wc-data/widths"] {
        let to = dir.join(folder);
        fs::create_dir_all(&to).expect("a temporary folder");
        for entry in fs::read_dir(from.join(folder)).expect("a package") {
            let file = entry.expect("readable entry").path();
            if file
                .extension()
                .is_some_and(|ext| ext == "accord" || ext == "toml")
            {
                fs::copy(&file, to.join(file.file_name().expect("a name"))).expect("copied");
            }
        }
    }
    let program = dir.join(&place);
    let (modules, native, program) = (dir.join("ts"), dir.join("native"), text(&program));
    let build = |flags: &[&str]| -> Output {
        Command::new(env!("CARGO_BIN_EXE_accord"))
            .args(["build", &program])
            .args(flags)
            .output()
            .expect("accord runs")
    };

    // It proves the program, and the ledger it writes lets every start of
    // the interpreter reuse that.
    let written = build(&["--out", &text(&modules)]);
    let stderr = String::from_utf8_lossy(&written.stderr);
    assert!(written.status.success(), "{stderr}");
    fs::write(modules.join("package.json"), "{\"type\":\"module\"}\n").expect("written");
    let mut hosts = vec![
        Host {
            name: "accord",
            command: vec![
                env!("CARGO_BIN_EXE_accord").to_string(),
                "serve".to_string(),
                program.clone(),
            ],
        },
        Host {
            name: "Node",
            command: vec![
                node(),
                "--disable-warning=ExperimentalWarning".to_string(),
                text(&modules.join("serve.ts")),
            ],
        },
    ];
    let out = text(&native);
    let written = build(&["--target", "native", "--out", &out, "--entry", "handle"]);
    if written.status.success() {
        let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
        hosts.push(Host {
            name: "native",
            command: vec![text(&native.join(file))],
        });
    } else {
        let stderr = String::from_utf8_lossy(&written.stderr);
        assert!(stderr.contains("[ACC0017]"), "{stderr}");
        assert!(
            std::env::var_os("CI").is_none(),
            "CI must have a clang in range: {stderr}"
        );
        eprintln!("native skipped: {stderr}");
    }
    hosts
}

fn services() -> &'static [Host] {
    static BUILT: OnceLock<Vec<Host>> = OnceLock::new();
    BUILT.get_or_init(|| built("file-counter-service"))
}

/// A database file in a folder of its own.
struct Store {
    folder: PathBuf,
    path: String,
}

impl Store {
    fn new(test: &str, host: &Host) -> Store {
        let (id, host) = (std::process::id(), host.name);
        let folder = std::env::temp_dir().join(format!("accord-integrated-{id}-{test}-{host}"));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).expect("a temporary folder");
        let path = text(&folder.join("jobs.db"));
        Store { folder, path }
    }

    /// Runs `statement` from a process of its own, and gives its rows, a line
    /// each, their cells separated by `|`.
    fn sql(&self, statement: &str) -> String {
        const SCRIPT: &str = "const { DatabaseSync } = require('node:sqlite');
const db = new DatabaseSync(process.argv[1], { timeout: 5000 });
const rows = db.prepare(process.argv[2]).all();
process.stdout.write(rows.map((row) => Object.values(row).join('|') + '\\n').join(''));
db.close();";
        assert!(Path::new(&self.path).exists(), "{} is missing", self.path);
        let ran = Command::new(node())
            .args(["--disable-warning=ExperimentalWarning", "--eval", SCRIPT])
            .args([&self.path, statement])
            .output()
            .expect("node runs");
        let stderr = String::from_utf8_lossy(&ran.stderr);
        assert!(ran.status.success(), "{statement}: {stderr}");
        String::from_utf8(ran.stdout).expect("UTF-8")
    }

    /// Every stored job, in the order they were stored.
    fn rows(&self) -> String {
        self.sql("SELECT id, job_key, filename, lines, words, bytes, chars, max_line FROM jobs ORDER BY id")
    }

    /// How many jobs are stored under `key`.
    fn stored(&self, key: &str) -> usize {
        let count = self.sql(&format!(
            "SELECT count(*) FROM jobs WHERE job_key = '{key}'"
        ));
        count.trim().parse().expect("a count")
    }

    fn assert_sound(&self, what: &str) {
        assert_eq!(self.sql("PRAGMA integrity_check"), "ok\n", "{what}");
    }

    /// Asserts that a server that has exited left the database whole and
    /// nothing beside it. SQLite deletes its log when the last connection
    /// closes, so one left open would leave it there.
    fn assert_closed(&self, what: &str) {
        for suffix in ["-wal", "-shm"] {
            let left = Path::new(&format!("{}{suffix}", self.path)).exists();
            assert!(!left, "{what}: {suffix} is left behind");
        }
        self.assert_sound(what);
    }

    /// Deletes the folder, which Windows refuses while anything in it is open.
    fn delete(self, what: &str) {
        fs::remove_dir_all(&self.folder).unwrap_or_else(|error| panic!("{what}: {error}"));
    }
}

/// A server that is listening, stopped if a test fails before it ends.
struct Serving {
    name: &'static str,
    child: Child,
    /// Closing it asks the server to stop.
    stdin: Option<ChildStdin>,
    /// Gives what the server wrote to standard error, once it is closed.
    stderr: Receiver<String>,
    port: u16,
}

impl Drop for Serving {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Serving {
    /// Starts `host` on `store` with `flags`, to stop at the end of its input.
    fn start(host: &Host, store: &Store, flags: &[&str]) -> Serving {
        let mut child = host
            .command(&["--db", &store.path, "--shutdown-on-stdin-eof"])
            .args(flags)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap_or_else(|error| panic!("{}: {error}", host.name));
        let mut errors = child.stderr.take().expect("a piped error output");
        let (said, stderr) = mpsc::channel();
        thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = errors.read_to_end(&mut bytes);
            let _ = said.send(String::from_utf8_lossy(&bytes).into_owned());
        });
        let mut line = String::new();
        BufReader::new(child.stdout.take().expect("a piped output"))
            .read_line(&mut line)
            .expect("the address");
        let port = line
            .strip_prefix("listening on 127.0.0.1:")
            .and_then(|rest| rest.trim_end().parse().ok());
        let Some(port) = port else {
            let _ = child.kill();
            let said = stderr.recv_timeout(PATIENCE);
            panic!("{}: said {line:?}, then {said:?}", host.name);
        };
        Serving {
            name: host.name,
            stdin: child.stdin.take(),
            child,
            stderr,
            port,
        }
    }

    fn submit(&self, key: &str, file: &str, body: &[u8]) -> String {
        Held::new(self.port, key, file, body).finish()
    }

    /// Submits [`NOTES`] under `key`, which must be stored, and gives its id.
    fn stores(&self, key: &str) -> u64 {
        id(&self.submit(key, "notes.txt", NOTES), COUNTED, self.name)
    }

    /// Waits for every request made before now to end. It needs a server that
    /// takes [`ONE_AT_A_TIME`]: this one, which has no job key, is refused only
    /// once it has its turn.
    fn settle(&self) {
        let answer = asked(self.port, "X-Accord-Filename: a\r\n", b"");
        assert_eq!(status(&answer), "400 Bad Request", "{}", self.name);
    }

    /// Asks the server to stop, by ending its input.
    fn stop(&mut self) {
        drop(self.stdin.take().expect("stopped once"));
    }

    /// Waits for the server to end, which it must do with exit code 0 and
    /// nothing said, leaving `store` closed and whole.
    fn ends(mut self, store: &Store, what: &str) {
        let what = format!("{}: {what}", self.name);
        // Its error output closes as it exits.
        let said = self
            .stderr
            .recv_timeout(PATIENCE)
            .unwrap_or_else(|_| panic!("{what}: never ended"));
        let status = self.child.wait().expect("waited for");
        assert_eq!(status.code(), Some(0), "{what}: {said}");
        assert_eq!(said, "", "{what}");
        store.assert_closed(&what);
    }

    fn shut_down(mut self, store: &Store, what: &str) {
        self.stop();
        self.ends(store, what);
    }
}

fn connect(port: u16) -> TcpStream {
    let stream = TcpStream::connect(("127.0.0.1", port)).expect("connects");
    stream.set_nodelay(true).expect("set");
    stream.set_read_timeout(Some(PATIENCE)).expect("set");
    stream
}

/// A request's head for `port`, with `extra` header lines and a body of
/// `length` bytes.
fn head(port: u16, extra: &str, length: usize) -> Vec<u8> {
    format!(
        "POST / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/octet-stream\r\nContent-Length: {length}\r\n{extra}\r\n"
    )
    .into_bytes()
}

/// The answer to a whole request with `extra` header lines.
fn asked(port: u16, extra: &str, body: &[u8]) -> String {
    let mut stream = connect(port);
    // A server that refuses the head may close before it reads the body.
    let _ = stream.write_all(&[&head(port, extra, body.len())[..], body].concat());
    heard(&mut stream)
}

/// A client that has sent its request's head and the first half of its body,
/// and holds its place in the server until it sends the rest.
struct Held {
    stream: TcpStream,
    rest: Vec<u8>,
}

impl Held {
    /// `key` and `file` must already be percent-encoded.
    fn new(port: u16, key: &str, file: &str, body: &[u8]) -> Held {
        let mut stream = connect(port);
        let (sent, rest) = body.split_at(body.len() / 2);
        let extra = format!("X-Accord-Job-Key: {key}\r\nX-Accord-Filename: {file}\r\n");
        // A server with no place left may close before it reads any of it.
        let _ = stream.write_all(&[&head(port, &extra, body.len())[..], sent].concat());
        Held {
            stream,
            rest: rest.to_vec(),
        }
    }

    /// Sends the rest of the body, and gives the answer.
    fn finish(mut self) -> String {
        let _ = self.stream.write_all(&self.rest);
        heard(&mut self.stream)
    }

    /// Leaves in the middle of the body, with a reset or an ordinary close.
    fn leave(self, reset: bool) {
        if reset {
            reset_on_close(&self.stream);
        }
    }
}

/// Has the system reset `stream` when it closes: `SO_LINGER` with no time,
/// which `TcpStream::set_linger` sets once it is stable.
fn reset_on_close(stream: &TcpStream) {
    #[cfg(windows)]
    let given = {
        use std::os::windows::io::AsRawSocket;
        #[link(name = "ws2_32")]
        unsafe extern "system" {
            fn setsockopt(s: usize, level: i32, name: i32, value: *const u16, length: i32) -> i32;
        }
        // `LINGER`: whether it is on, then its seconds.
        let linger = [1u16, 0];
        let socket = stream.as_raw_socket() as usize;
        // SAFETY: the socket is open, and `linger` holds the 4 bytes told.
        unsafe { setsockopt(socket, 0xffff, 0x80, linger.as_ptr(), 4) }
    };
    #[cfg(unix)]
    let given = {
        use std::os::fd::AsRawFd;
        unsafe extern "C" {
            fn setsockopt(s: i32, level: i32, name: i32, value: *const i32, length: u32) -> i32;
        }
        let (level, name) = if cfg!(target_os = "linux") {
            (1, 13)
        } else {
            (0xffff, 0x80)
        };
        // `struct linger`: whether it is on, then its time.
        let linger = [1i32, 0];
        // SAFETY: the socket is open, and `linger` holds the 8 bytes told.
        unsafe { setsockopt(stream.as_raw_fd(), level, name, linger.as_ptr(), 8) }
    };
    assert_eq!(given, 0, "{}", std::io::Error::last_os_error());
}

/// Everything the server sends until it closes, which must not be by a reset.
fn heard(stream: &mut TcpStream) -> String {
    let mut answer = Vec::new();
    stream
        .read_to_end(&mut answer)
        .unwrap_or_else(|error| panic!("{error}, after {} bytes", answer.len()));
    String::from_utf8(answer).expect("an answer in UTF-8")
}

fn status(answer: &str) -> &str {
    answer
        .strip_prefix("HTTP/1.1 ")
        .and_then(|rest| rest.split_once("\r\n"))
        .unwrap_or_else(|| panic!("no status line: {answer:?}"))
        .0
}

fn body(answer: &str) -> &str {
    answer.split_once("\r\n\r\n").expect("a whole head").1
}

/// The id of the row `answer` gives, whose other fields must be `rest`.
fn id(answer: &str, rest: &str, what: &str) -> u64 {
    assert_eq!(status(answer), "200 OK", "{what}: {answer:?}");
    let (id, fields) = body(answer).split_once('\t').expect("fields");
    assert_eq!(fields, rest, "{what}");
    id.parse().expect("an id")
}

fn assert_refused(answer: &str, why: &str, what: &str) {
    let given = (status(answer), body(answer));
    assert_eq!(given, ("400 Bad Request", why), "{what}");
}

/// A body, and what the service answers for it after the id: its lines,
/// words, bytes, characters and longest line, and the file's name.
const NOTES: &[u8] = b"one two\nthree\n";
const COUNTED: &str = "2\t3\t14\t14\t7\tnotes.txt";

/// Passes one request on to the server at `port`, waits for the server to say
/// `200`, which it does only once the row is stored, and drops the client
/// without a byte of the answer. Gives the port it listens on.
fn losing_the_answer(port: u16) -> (u16, thread::JoinHandle<()>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("binds");
    let own = listener.local_addr().expect("an address").port();
    let proxy = thread::spawn(move || {
        let (client, _) = listener.accept().expect("a client");
        client.set_read_timeout(Some(PATIENCE)).expect("set");
        let mut client = BufReader::new(client);
        let (mut head, mut length) = (String::new(), 0);
        loop {
            let mut line = String::new();
            let read = client.read_line(&mut line).expect("a line of the head");
            assert_ne!(read, 0, "the head ends early: {head:?}");
            if let Some(given) = line.strip_prefix("Content-Length: ") {
                length = given.trim_end().parse().expect("a length");
            }
            if line.starts_with("Host: ") {
                // The server answers to no name but its own.
                line = format!("Host: 127.0.0.1:{port}\r\n");
            }
            head.push_str(&line);
            if line == "\r\n" {
                break;
            }
        }
        let mut body = vec![0; length];
        client.read_exact(&mut body).expect("the whole body");
        let mut server = connect(port);
        let request = [head.as_bytes(), &body].concat();
        server.write_all(&request).expect("passed on");
        let mut said = [0; 12];
        server.read_exact(&mut said).expect("the server answers");
        assert_eq!(&said, b"HTTP/1.1 200");
        reset_on_close(client.get_ref());
    });
    (own, proxy)
}

#[test]
fn a_database_is_named_exactly_when_the_handler_takes_one() {
    for host in services() {
        host.refuses(&[]);
        host.refuses(&["--db"]);
    }
    for host in built("serve-wc") {
        let store = Store::new("unused", &host);
        host.refuses(&["--db", &store.path]);
        assert!(!Path::new(&store.path).exists(), "{}: made it", host.name);
        store.delete(host.name);
    }
}

#[test]
fn a_request_without_valid_metadata_stores_nothing() {
    const KEY: &str = "X-Accord-Job-Key: bad\r\n";
    const FILE: &str = "X-Accord-Filename: a.txt\r\n";
    for host in services() {
        let store = Store::new("metadata", host);
        let serving = Serving::start(host, &store, &UNHURRIED);
        // Names are read in any case, and values as percent-encoded UTF-8.
        let extra =
            "x-accord-filename: na%C3%AFve%20%e4%b8%ad+.txt\r\nX-ACCORD-JOB-KEY: good%20key\r\n";
        let answer = asked(serving.port, extra, b"a\n");
        id(
            &answer,
            "1\t1\t2\t2\t1\tna\u{ef}ve \u{4e2d}+.txt",
            host.name,
        );
        let before = store.rows();
        assert!(before.contains("|good key|"), "{}: {before}", host.name);

        let mut wrong = vec![
            String::new(),
            KEY.to_string(),
            FILE.to_string(),
            [KEY, KEY, FILE].concat(),
            [KEY, FILE, FILE].concat(),
        ];
        for value in ["", "%", "%4", "%zz", "%FF", "%C3", "%ED%A0%80", "%00"] {
            wrong.push(format!("X-Accord-Job-Key: {value}\r\n{FILE}"));
            wrong.push(format!("{KEY}X-Accord-Filename: {value}\r\n"));
        }
        wrong.push(format!("X-Accord-Job-Key: {}\r\n{FILE}", "k".repeat(129)));
        wrong.push(format!("{KEY}X-Accord-Filename: {}\r\n", "f".repeat(256)));
        for extra in &wrong {
            let answer = asked(serving.port, extra, b"a\n");
            let what = format!("{}: {extra:?}", host.name);
            assert_eq!(status(&answer), "400 Bad Request", "{what}");
        }
        assert_eq!(store.rows(), before, "{}", host.name);
        serving.shut_down(&store, "bad metadata");
        store.delete(host.name);
    }
}

/// The counts are those `wc -l -w -c -m -L` gives in a UTF-8 locale.
#[test]
fn counts_match_wc_and_outlive_a_restart() {
    // The two bytes of `é` fall on either side of the 64 KiB a chunk holds.
    let long = ["x".repeat(65_535).as_bytes(), "\u{e9} b\n".as_bytes()].concat();
    let binary = b"a\0b\xff\xfe z\n\tw\xc3\xa9\xe4\xb8\xad c\n";
    let fixtures: [(&str, &[u8], &str); 4] = [
        ("empty", b"", "0\t0\t0\t0\t0\tempty"),
        ("text", NOTES, "2\t3\t14\t14\t7\ttext"),
        ("binary", binary, "2\t4\t18\t13\t14\tbinary"),
        ("long", &long, "1\t2\t65540\t65539\t65538\tlong"),
    ];
    for host in services() {
        let store = Store::new("restart", host);
        let serving = Serving::start(host, &store, &UNHURRIED);
        let ids: Vec<u64> = fixtures
            .iter()
            .map(|(name, body, counts)| id(&serving.submit(name, name, body), counts, host.name))
            .collect();
        let before = store.rows();
        assert_eq!(before.lines().count(), fixtures.len(), "{}", host.name);
        serving.shut_down(&store, "every job stored");

        let serving = Serving::start(host, &store, &UNHURRIED);
        assert_eq!(store.rows(), before, "{}: started again", host.name);
        // The new process knows the jobs the last one stored.
        for ((name, body, counts), first) in fixtures.iter().zip(&ids) {
            let again = id(&serving.submit(name, name, body), counts, host.name);
            assert_eq!(again, *first, "{}: {name}", host.name);
        }
        assert_eq!(store.rows(), before, "{}: sent again", host.name);
        assert!(!ids.contains(&serving.stores("fresh")), "{}", host.name);
        serving.shut_down(&store, "started again");
        store.delete(host.name);
    }
}

#[test]
fn a_client_lost_in_its_upload_stores_nothing() {
    for host in services() {
        let store = Store::new("upload", host);
        let serving = Serving::start(host, &store, &ONE_AT_A_TIME);
        // The first job makes the table the counts below read.
        serving.stores("first");
        for (key, reset) in [("closed", false), ("reset", true)] {
            Held::new(serving.port, key, "notes.txt", NOTES).leave(reset);
            serving.settle();
            assert_eq!(store.stored(key), 0, "{}: {key}", host.name);
            serving.stores(key);
            assert_eq!(store.stored(key), 1, "{}: {key}", host.name);
        }
        serving.shut_down(&store, "clients lost");
        store.delete(host.name);
    }
}

#[test]
fn an_answer_lost_after_the_commit_is_given_again_without_a_second_row() {
    for host in services() {
        let store = Store::new("answer", host);
        let serving = Serving::start(host, &store, &UNHURRIED);
        let (port, proxy) = losing_the_answer(serving.port);
        let mut client = Held::new(port, "lost", "notes.txt", NOTES);
        client.stream.write_all(&client.rest).expect("sends");
        let mut answer = Vec::new();
        let _ = client.stream.read_to_end(&mut answer);
        assert!(answer.is_empty(), "{}: heard {answer:?}", host.name);
        proxy.join().expect("the server had answered 200");

        let before = store.rows();
        assert_eq!(before.lines().count(), 1, "{}: {before}", host.name);
        let row = serving.stores("lost");
        assert!(before.starts_with(&format!("{row}|lost|")), "{before}");
        assert_eq!(store.rows(), before, "{}", host.name);
        serving.shut_down(&store, "an answer lost");
        store.delete(host.name);
    }
}

#[test]
fn a_job_key_names_one_job() {
    const TAKEN: &str = "Job key already used for different content";
    for host in services() {
        let store = Store::new("duplicate", host);
        let serving = Serving::start(host, &store, &UNHURRIED);
        let first = serving.stores("k");
        let before = store.rows();
        assert_eq!(serving.stores("k"), first, "{}", host.name);
        for (file, body) in [("notes.txt", &b"another\n"[..]), ("other.txt", NOTES)] {
            assert_refused(&serving.submit("k", file, body), TAKEN, host.name);
        }
        // The service keeps counts, not contents: a body that differs only in
        // what `wc` can't see is taken for the same one.
        let alike = serving.submit("k", "notes.txt", b"two one\neerht\n");
        assert_eq!(id(&alike, COUNTED, host.name), first, "{}", host.name);
        assert_eq!(store.rows(), before, "{}", host.name);
        serving.shut_down(&store, "one key, many requests");
        store.delete(host.name);
    }
}

#[test]
fn a_failed_transaction_stores_nothing_and_harms_nothing() {
    for host in services() {
        let store = Store::new("transaction", host);
        let serving = Serving::start(host, &store, &UNHURRIED);
        serving.stores("before");
        let before = store.rows();
        // Another program's trigger, in the file the server has open.
        store.sql(
            "CREATE TRIGGER fail_insert BEFORE INSERT ON jobs BEGIN SELECT RAISE(ABORT, 'injected'); END",
        );
        let failed = serving.submit("during", "notes.txt", NOTES);
        assert_refused(&failed, "Constraint failed", host.name);
        assert_eq!(store.rows(), before, "{}", host.name);
        store.assert_sound(host.name);

        store.sql("DROP TRIGGER fail_insert");
        serving.stores("during");
        assert_eq!(store.stored("during"), 1, "{}", host.name);
        serving.shut_down(&store, "a transaction failed");
        store.delete(host.name);
    }
}

#[test]
fn a_shutdown_commits_what_is_under_way_and_refuses_what_waits() {
    for host in services() {
        let store = Store::new("shutdown", host);
        let flags = [&ONE_AT_A_TIME[..], &["--max-queue", "2"]].concat();
        let mut serving = Serving::start(host, &store, &flags);
        let port = serving.port;
        let hold = |key| Held::new(port, key, "notes.txt", NOTES);
        let (active, waiting) = (hold("active"), [hold("waiting-1"), hold("waiting-2")]);
        // Refused for lack of a place, so the three before it hold theirs.
        let shed = hold("shed").finish();
        assert_eq!(status(&shed), "503 Service Unavailable", "{}", host.name);

        serving.stop();
        // They hear it while the first is still under way.
        for client in waiting {
            let answer = client.finish();
            assert_eq!(status(&answer), "503 Service Unavailable", "{}", host.name);
        }
        let row = id(&active.finish(), COUNTED, host.name);
        serving.ends(&store, "work was pending");
        let only = format!("{row}|active|notes.txt|2|3|14|14|7\n");
        assert_eq!(store.rows(), only, "{}", host.name);
        store.delete(host.name);
    }
}

/// How many files, sockets and other objects of the system `child` holds
/// open, where the system tells.
#[cfg(windows)]
fn handles(child: &Child) -> Option<u32> {
    use std::os::windows::io::AsRawHandle;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetProcessHandleCount(process: *mut std::ffi::c_void, count: *mut u32) -> i32;
    }
    let mut count = 0;
    // SAFETY: `child` keeps its handle open, and `count` outlives the call.
    let given = unsafe { GetProcessHandleCount(child.as_raw_handle(), &mut count) };
    assert_ne!(given, 0, "{}", std::io::Error::last_os_error());
    Some(count)
}

#[cfg(target_os = "linux")]
fn handles(child: &Child) -> Option<u32> {
    let open = fs::read_dir(format!("/proc/{}/fd", child.id())).expect("the process runs");
    Some(open.count() as u32)
}

#[cfg(not(any(windows, target_os = "linux")))]
fn handles(_: &Child) -> Option<u32> {
    None
}

/// Each round holds five of every kind of job, so a kind that leaks one
/// handle adds five in every round. What a runtime opens for its own use, such
/// as Node's threads, doesn't grow in all of them.
#[test]
fn jobs_of_every_kind_leave_nothing_open() {
    const ROUNDS: usize = 4;
    const SLACK: u32 = 4;
    for host in services() {
        let store = Store::new("leaks", host);
        let serving = Serving::start(host, &store, &ONE_AT_A_TIME);
        let mut counts = Vec::new();
        for round in 0..ROUNDS {
            for k in 0..5 {
                let key = format!("{round}-{k}");
                assert_eq!(serving.stores(&key), serving.stores(&key), "{}", host.name);
                let other = serving.submit(&key, "notes.txt", b"another\n");
                assert_eq!(status(&other), "400 Bad Request", "{}", host.name);
                for reset in [false, true] {
                    Held::new(serving.port, "gone", "notes.txt", NOTES).leave(reset);
                    serving.settle();
                }
            }
            counts.extend(handles(&serving.child));
        }
        eprintln!("{}: open handles by round: {counts:?}", host.name);
        // The first round is the warm-up.
        let flat = counts.is_empty() || counts[1..].windows(2).any(|w| w[1] <= w[0] + SLACK);
        assert!(flat, "{}: open handles by round: {counts:?}", host.name);
        assert_eq!(store.rows().lines().count(), ROUNDS * 5, "{}", host.name);
        assert_eq!(store.stored("gone"), 0, "{}", host.name);
        serving.shut_down(&store, "jobs of every kind");
        store.delete(host.name);
    }
}
