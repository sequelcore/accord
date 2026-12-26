//! A server that takes many requests, by every executor: `accord serve`, the
//! `serve.ts` that `accord build` writes, and a native executable built with
//! `--entry handle`. `conformance/programs/serve-wc` counts bodies, and
//! `conformance/programs/serve-items` stops on a body that isn't UTF-8.
//! `tests/network.rs` covers what one request may hold.
//!
//! A request whose body is only half sent holds its place in the server until
//! the test sends the rest, so overlap is the test's to decide, not the
//! clock's. Connections are taken in the order they are made: once a later one
//! hears `503`, every earlier one holds a place ([`Serving::is_full`]).
//!
//! The native executable needs clang, as in `tests/native.rs`: without one in
//! range it is left out, except in CI. Node is `ACCORD_NODE` or the one on the
//! `PATH`, 24.16 or newer.

use std::fs;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Barrier, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// How long a host may take over anything it should do at once. The
/// interpreter in a debug build reads some 4 KB a second.
const PATIENCE: Duration = Duration::from_secs(180);

/// How long a freed place may take to be used again, far less than
/// [`UNHURRIED`], so that no deadline is what frees it.
const PROMPT: Duration = Duration::from_secs(20);

/// A deadline no test reaches.
const UNHURRIED: [&str; 2] = ["--deadline", "170000"];

/// Two requests at a time, and two waiting.
const TWO_AND_TWO: [&str; 6] = [
    "--max-active",
    "2",
    "--max-queue",
    "2",
    "--deadline",
    "170000",
];

/// Runs one test at a time: they measure time, and one that starts a server
/// again on its port must find it free.
fn alone() -> MutexGuard<'static, ()> {
    static ALONE: Mutex<()> = Mutex::new(());
    ALONE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A command that runs a program, without its arguments.
struct Host {
    name: &'static str,
    command: Vec<String>,
}

impl Host {
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(&self.command[0]);
        command.args(&self.command[1..]).args(args);
        command
    }
}

/// The conformance program `name`, copied outside the repository and built
/// for every executor. `verb` is how `accord` runs it, `module` the file Node
/// runs, and `entry` where the native executable starts.
fn built(name: &str, verb: &str, module: &str, entry: &str) -> Vec<Host> {
    let from = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../conformance");
    let dir = std::env::temp_dir().join(format!("accord-service-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let place = format!("programs/{name}");
    let mut folders = vec![place.as_str()];
    if name == "serve-wc" {
        folders.push("packages/wc-data/widths");
    }
    for folder in folders {
        let to = dir.join(folder);
        fs::create_dir_all(&to).expect("a temporary folder");
        for entry in fs::read_dir(from.join(folder)).expect("the program") {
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
    let text = |path: PathBuf| path.to_str().expect("a Unicode path").to_string();
    let (modules, native, program) = (dir.join("ts"), dir.join("native"), text(program));
    let build = |flags: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_accord"))
            .args(["build", &program])
            .args(flags)
            .output()
            .expect("accord runs");
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        (output.status.success(), stderr)
    };

    // It proves the program, and the ledger it writes lets every start of
    // the interpreter reuse that.
    let (written, stderr) = build(&["--out", &text(modules.clone())]);
    assert!(written, "{stderr}");
    fs::write(modules.join("package.json"), "{\"type\":\"module\"}\n").expect("written");
    let mut hosts = vec![
        Host {
            name: "accord",
            command: vec![
                env!("CARGO_BIN_EXE_accord").to_string(),
                verb.to_string(),
                program.clone(),
            ],
        },
        Host {
            name: "Node",
            command: vec![
                std::env::var("ACCORD_NODE").unwrap_or_else(|_| "node".to_string()),
                "--experimental-strip-types".to_string(),
                "--disable-warning=ExperimentalWarning".to_string(),
                text(modules.join(module)),
            ],
        },
    ];
    let out = text(native.clone());
    let (written, stderr) = build(&["--target", "native", "--out", &out, "--entry", entry]);
    if written {
        let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
        hosts.push(Host {
            name: "native",
            command: vec![text(native.join(file))],
        });
    } else {
        assert!(stderr.contains("[ACC0017]"), "{stderr}");
        assert!(
            std::env::var_os("CI").is_none(),
            "CI must have a clang in range: {stderr}"
        );
        eprintln!("native skipped: {stderr}");
    }
    hosts
}

fn counters() -> &'static [Host] {
    static BUILT: OnceLock<Vec<Host>> = OnceLock::new();
    BUILT.get_or_init(|| built("serve-wc", "serve", "serve.ts", "handle"))
}

fn liners() -> &'static [Host] {
    static BUILT: OnceLock<Vec<Host>> = OnceLock::new();
    BUILT.get_or_init(|| built("serve-items", "serve", "serve.ts", "handle"))
}

/// A server that is listening, stopped if a test fails before it ends.
struct Serving {
    name: &'static str,
    child: Child,
    /// Closing it asks the server to stop.
    stdin: Option<ChildStdin>,
    /// Reads all it writes to standard error, so it never waits to write.
    stderr: Option<JoinHandle<String>>,
    port: u16,
}

impl Drop for Serving {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Serving {
    /// Starts `host` with `flags`, to stop at the end of its input.
    fn start(host: &Host, flags: &[&str]) -> Serving {
        let mut child = host
            .command(flags)
            .arg("--shutdown-on-stdin-eof")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap_or_else(|error| panic!("{}: {error}", host.name));
        let mut stderr = child.stderr.take().expect("a piped error output");
        let stderr = thread::spawn(move || {
            let mut said = Vec::new();
            let _ = stderr.read_to_end(&mut said);
            String::from_utf8_lossy(&said).into_owned()
        });
        let mut line = String::new();
        BufReader::new(child.stdout.take().expect("a piped output"))
            .read_line(&mut line)
            .expect("the address");
        let port = line
            .strip_prefix("listening on 127.0.0.1:")
            .and_then(|rest| rest.strip_suffix('\n'))
            .and_then(|port| port.parse().ok());
        let Some(port) = port else {
            let _ = child.kill();
            let said = stderr.join().expect("read");
            panic!("{}: said {line:?}, then {said:?}", host.name);
        };
        Serving {
            name: host.name,
            stdin: child.stdin.take(),
            child,
            stderr: Some(stderr),
            port,
        }
    }

    fn connect(&self) -> TcpStream {
        connect(self.port)
    }

    /// A client that has sent its request's head and the first half of
    /// `body`, and holds its place until it sends the rest.
    fn hold(&self, body: &[u8]) -> Held {
        Held::new(self.port, body)
    }

    fn ask(&self, body: &[u8]) -> String {
        self.hold(body).finish()
    }

    /// Asserts that no place is left, which also shows that every client
    /// connected before now holds one or was refused one.
    fn is_full(&self, what: &str) {
        assert_shed(&self.ask(b"one more\n"), &format!("{}: {what}", self.name));
    }

    /// Waits until as many clients as `places`, and no more, are served while
    /// all of them hold a place, which takes every place being free.
    fn frees(&self, places: usize, what: &str) {
        let started = Instant::now();
        loop {
            // Finished in the order they came, so none waits on a later one.
            let held: Vec<Held> = (0..=places).map(|_| self.hold(b"a b\n")).collect();
            let answers: Vec<String> = held.into_iter().map(Held::finish).collect();
            let served = |answer: &String| status(answer) == "200 OK";
            if answers[..places].iter().all(served) && !served(&answers[places]) {
                return;
            }
            assert!(
                started.elapsed() < PROMPT,
                "{}: {what}: places never came free: {answers:?}",
                self.name
            );
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// Asks the server to stop, by ending its input.
    fn stop(&mut self) {
        drop(self.stdin.take().expect("stopped once"));
    }

    /// Waits for the server to end, which it must do with exit code 0, and
    /// gives what it wrote to standard error.
    fn ends(&mut self, what: &str) -> String {
        let started = Instant::now();
        let status = loop {
            if let Some(status) = self.child.try_wait().expect("can be waited for") {
                break status;
            }
            assert!(
                started.elapsed() < PATIENCE,
                "{}: {what}: never ended",
                self.name
            );
            thread::sleep(Duration::from_millis(5));
        };
        let said = self.stderr.take().expect("ends once").join().expect("read");
        assert_eq!(status.code(), Some(0), "{}: {what}: {said}", self.name);
        said
    }

    /// Stops the server with nothing under way: it must end at once, having
    /// said nothing.
    fn ends_quietly(mut self, what: &str) {
        self.stop();
        assert_eq!(self.ends(what), "", "{}: {what}", self.name);
    }
}

fn connect(port: u16) -> TcpStream {
    let stream = TcpStream::connect(("127.0.0.1", port)).expect("connects");
    stream.set_nodelay(true).expect("set");
    stream.set_read_timeout(Some(PATIENCE)).expect("set");
    stream
}

/// A client whose request is under way.
struct Held {
    stream: TcpStream,
    rest: Vec<u8>,
}

impl Held {
    fn new(port: u16, body: &[u8]) -> Held {
        let mut stream = connect(port);
        let (sent, rest) = body.split_at(body.len() / 2);
        // A server with no place left may close before it reads any of it.
        let _ = stream.write_all(&[&announced(port, body.len())[..], sent].concat());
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

    /// Closes the connection with a reset, not an end.
    fn reset(self) {
        reset_on_close(&self.stream);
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
        // SAFETY: the socket is open, and `linger` holds the 4 bytes told.
        unsafe {
            setsockopt(
                stream.as_raw_socket() as usize,
                0xffff,
                0x80,
                linger.as_ptr(),
                4,
            )
        }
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

/// A well formed request's head for `port`, which says its body holds
/// `length` bytes.
fn announced(port: u16, length: usize) -> Vec<u8> {
    format!(
        "POST / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/octet-stream\r\nContent-Length: {length}\r\n\r\n"
    )
    .into_bytes()
}

/// Everything the server sends until it closes, which must not be by a reset.
fn heard(stream: &mut TcpStream) -> String {
    let mut answer = Vec::new();
    stream
        .read_to_end(&mut answer)
        .unwrap_or_else(|error| panic!("{error}, after {} bytes", answer.len()));
    String::from_utf8(answer).expect("an answer in UTF-8")
}

/// The status code and reason of the one answer `answer` holds, whose
/// framing must be exact, `Connection: close` included.
fn status(answer: &str) -> &str {
    let (head, body) = answer
        .split_once("\r\n\r\n")
        .unwrap_or_else(|| panic!("no whole head: {answer:?}"));
    let status = head
        .lines()
        .next()
        .and_then(|line| line.strip_prefix("HTTP/1.1 "))
        .unwrap_or_else(|| panic!("no status line: {answer:?}"));
    assert_eq!(
        head,
        format!(
            "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}",
            body.len()
        )
    );
    status
}

fn body(answer: &str) -> &str {
    answer.split_once("\r\n\r\n").expect("a head").1
}

fn assert_answered(answer: &str, says: &str, what: &str) {
    assert_eq!((status(answer), body(answer)), ("200 OK", says), "{what}");
}

fn assert_shed(answer: &str, what: &str) {
    assert_eq!(
        (status(answer), body(answer)),
        ("503 Service Unavailable", "Service Unavailable"),
        "{what}"
    );
}

/// Requests that overlap get what each gets alone, and every executor gives
/// the same bytes.
#[test]
fn overlapping_requests_get_the_answers_they_get_alone() {
    let _alone = alone();
    let long: Vec<u8> = (0..65_537).map(|k: u32| (k * 7 % 256) as u8).collect();
    let bodies: [&[u8]; 6] = [
        b"",
        b"one two\nthree\n",
        b"a\0b \xff\xfe\n\tw\xc3\xa9\xe4\xb8\xad \xed\xa0\x80\xe2\x82",
        &long[..65_535],
        &long[..65_536],
        &long,
    ];
    let mut expected: Option<Vec<String>> = None;
    for host in counters() {
        let serving = Serving::start(host, &[&["--max-active", "4"], &UNHURRIED[..]].concat());
        let serial: Vec<String> = bodies.iter().map(|body| serving.ask(body)).collect();
        assert_answered(&serial[0], "0 0 0 0 0\n", host.name);
        assert_answered(&serial[1], "2 3 14 14 7\n", host.name);
        assert_answered(&serial[2], "1 4 10 20 13\n", host.name);
        for answer in &serial {
            assert_eq!(status(answer), "200 OK", "{}", host.name);
        }

        // Every client is under way before any sends the rest.
        let held: Vec<Held> = bodies.iter().map(|body| serving.hold(body)).collect();
        let clients: Vec<_> = held
            .into_iter()
            .map(|held| thread::spawn(|| held.finish()))
            .collect();
        let concurrent: Vec<String> = clients
            .into_iter()
            .map(|client| client.join().expect("answered"))
            .collect();
        assert!(serial == concurrent, "{}: {concurrent:?}", host.name);

        let expected = expected.get_or_insert_with(|| serial.clone());
        assert!(*expected == serial, "{}: {serial:?}", host.name);
        serving.ends_quietly("every request answered");
    }
}

#[test]
fn as_many_clients_as_there_are_places_are_all_answered() {
    let _alone = alone();
    for host in counters() {
        let serving = Serving::start(host, &TWO_AND_TWO);
        let held: Vec<Held> = (0..4).map(|_| serving.hold(b"one two\n")).collect();
        for client in held {
            assert_answered(&client.finish(), "1 2 8 8 7\n", host.name);
        }
        serving.ends_quietly("every request answered");
    }
}

#[test]
fn clients_beyond_the_queue_are_told_at_once() {
    let _alone = alone();
    for host in counters() {
        let serving = Serving::start(host, &TWO_AND_TWO);
        let held: Vec<Held> = (0..4).map(|_| serving.hold(b"one two\n")).collect();
        let (port, together) = (serving.port, Barrier::new(20));
        // The first four are held until all of these have their answer.
        thread::scope(|scope| {
            for _ in 0..20 {
                scope.spawn(|| {
                    together.wait();
                    assert_shed(&Held::new(port, b"one two\n").finish(), host.name);
                });
            }
        });
        for client in held {
            assert_answered(&client.finish(), "1 2 8 8 7\n", host.name);
        }
        serving.ends_quietly("every request answered");
    }
}

/// Were the server to close with the clients' bytes unread, the connections
/// would be reset and the answers lost. Were it to wait for these clients one
/// after another, up to half a second each, any other would wait too.
#[test]
fn uploads_refused_a_place_hear_why_and_delay_no_one() {
    const LENGTH: usize = 4 * 1024 * 1024;
    const UPLOADS: usize = 8;
    let _alone = alone();
    for host in counters() {
        let serving = Serving::start(host, &TWO_AND_TWO);
        let mut held: Vec<Held> = (0..4).map(|_| serving.hold(b"one two\n")).collect();
        serving.is_full("before the uploads");

        let mut writers = Vec::new();
        let mut uploads: Vec<TcpStream> = (0..UPLOADS)
            .map(|_| {
                let stream = serving.connect();
                let (mut upload, port) = (stream.try_clone().expect("clones"), serving.port);
                writers.push(thread::spawn(move || {
                    // The server may stop reading before it has all of it.
                    let _ = upload.write_all(&announced(port, LENGTH));
                    let _ = upload.write_all(&vec![b'x'; LENGTH]);
                }));
                stream
            })
            .collect();

        // Wait until every upload has been accepted and refused before
        // freeing any held place, so none can take a place that opens up.
        let started = Instant::now();
        for upload in &uploads {
            let mut byte = [0u8; 1];
            let n = upload.peek(&mut byte).expect("refusal begins");
            assert_eq!(n, 1, "{}: closed without refusing", host.name);
        }

        // Three held clients end, and another takes the place they leave.
        for client in held.drain(..3) {
            assert_answered(&client.finish(), "1 2 8 8 7\n", host.name);
        }
        while status(&serving.ask(b"")) != "200 OK" {
            assert!(started.elapsed() < PROMPT, "{}: no place", host.name);
            thread::sleep(Duration::from_millis(5));
        }
        let took = started.elapsed();
        assert!(took < Duration::from_secs(2), "{}: {took:?}", host.name);

        for upload in &mut uploads {
            assert_shed(&heard(upload), host.name);
            let _ = upload.shutdown(Shutdown::Both);
        }
        for writer in writers {
            writer.join().expect("the upload ends");
        }
        for client in held {
            assert_answered(&client.finish(), "1 2 8 8 7\n", host.name);
        }
        serving.ends_quietly("every request answered");
    }
}

/// A client that leaves in the middle of its body frees its place, whether
/// its request was being served or waiting.
#[test]
fn clients_that_leave_free_their_places() {
    let _alone = alone();
    for host in counters() {
        for reset in [false, true] {
            let serving = Serving::start(host, &TWO_AND_TWO);
            let what = format!("resets: {reset}");
            let held: Vec<Held> = (0..4).map(|_| serving.hold(b"one two\n")).collect();
            serving.is_full(&what);
            for client in held {
                if reset {
                    client.reset();
                } else {
                    drop(client);
                }
            }
            serving.frees(4, &what);
            serving.ends_quietly(&what);
        }
    }
}

/// Bytes that keep coming don't extend the deadline, so a client that sends
/// slowly holds its place no longer than that.
#[test]
fn slow_clients_are_cut_off_and_those_waiting_are_served() {
    let _alone = alone();
    for host in liners() {
        let flags = ["--max-active", "2", "--max-queue", "2", "--deadline", "700"];
        let serving = Serving::start(host, &flags);
        let drip = |mut stream: TcpStream, started: Instant| {
            stream
                .set_read_timeout(Some(Duration::from_millis(50)))
                .expect("set");
            // Each read waits out the 50 ms between two bytes.
            loop {
                assert!(started.elapsed() < PROMPT, "{}: never cut", host.name);
                if stream.write_all(b"x").is_err() {
                    break;
                }
                match stream.read(&mut [0]) {
                    Ok(0) => break,
                    Ok(_) => panic!("{}: answered", host.name),
                    Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                    // Closed with a byte unread.
                    Err(_) => break,
                }
            }
            started.elapsed()
        };
        thread::scope(|scope| {
            let slow: Vec<_> = (0..2)
                .map(|_| {
                    let mut stream = serving.connect();
                    let started = Instant::now();
                    stream
                        .write_all(&announced(serving.port, 1000))
                        .expect("sends");
                    scope.spawn(move || drip(stream, started))
                })
                .collect();
            // A request's deadline counts the time it waits, so these come
            // late enough to have time left once the slow ones are cut.
            thread::sleep(Duration::from_millis(400));
            let waiting: Vec<Held> = (0..2).map(|_| serving.hold(b"one\ntwo\n")).collect();
            for client in waiting {
                assert_answered(&client.finish(), "2", host.name);
            }
            for client in slow {
                let took = client.join().expect("cut off");
                assert!(
                    (Duration::from_millis(600)..Duration::from_millis(1600)).contains(&took),
                    "{}: {took:?}",
                    host.name
                );
            }
        });
        serving.ends_quietly("the slow clients cut off");
    }
}

/// `items` stops the handler on a line that isn't UTF-8. The reason goes to
/// standard error, never to the client.
#[test]
fn a_handler_that_stops_fails_its_own_request_alone() {
    let _alone = alone();
    for host in liners() {
        let mut serving = Serving::start(host, &[&["--max-active", "2"], &UNHURRIED[..]].concat());
        let held = serving.hold(b"one\ntwo\n");
        for _ in 0..3 {
            let answer = serving.ask(b"\xff\n");
            assert_eq!(
                (status(&answer), body(&answer)),
                ("500 Internal Server Error", "Internal Server Error"),
                "{}",
                host.name
            );
        }
        assert_answered(&serving.ask(b"during\n"), "1", host.name);
        assert_answered(&held.finish(), "2", host.name);
        assert_answered(&serving.ask(b"a\nb\nc"), "3", host.name);
        serving.stop();
        let said = serving.ends("after three stops");
        assert_eq!(said.matches("UTF-8").count(), 3, "{}: {said}", host.name);
    }
}

#[test]
fn a_shutdown_ends_what_is_under_way_and_refuses_what_waits() {
    let _alone = alone();
    for host in counters() {
        let flags = ["--max-active", "1", "--max-queue", "2"];
        let grace = ["--shutdown-grace", "170000"];
        let mut serving = Serving::start(host, &[&flags[..], &grace[..], &UNHURRIED[..]].concat());
        let active = serving.hold(b"one two\n");
        let waiting = [serving.hold(b"three\n"), serving.hold(b"four\n")];
        serving.is_full("before the shutdown");
        serving.stop();
        // They hear it while the first is still under way.
        for client in waiting {
            assert_shed(&client.finish(), host.name);
        }
        assert_answered(&active.finish(), "1 2 8 8 7\n", host.name);
        assert_eq!(serving.ends("drained"), "", "{}", host.name);
    }
}

#[test]
fn a_client_that_stalls_is_cut_off_once_the_grace_ends() {
    let _alone = alone();
    for host in counters() {
        let flags = ["--shutdown-grace", "400"];
        let mut serving = Serving::start(host, &[&flags[..], &UNHURRIED[..]].concat());
        // Answered after it, which shows the server had taken it.
        let stalled = serving.hold(b"one two\n");
        assert_eq!(status(&serving.ask(b"")), "200 OK", "{}", host.name);
        let started = Instant::now();
        serving.stop();
        serving.ends("a client stalled");
        let took = started.elapsed();
        assert!(
            (Duration::from_millis(350)..Duration::from_millis(1900)).contains(&took),
            "{}: {took:?}",
            host.name
        );
        drop(stalled);
    }
}

#[test]
fn a_server_starts_again_at_once_on_its_port() {
    let _alone = alone();
    for host in counters() {
        let first = Serving::start(host, &["--port", "0"]);
        let port = first.port;
        assert_answered(&first.ask(b"one\n"), "1 1 4 4 3\n", host.name);
        first.ends_quietly("the first server");
        let again = Serving::start(host, &["--port", &port.to_string()]);
        assert_eq!(again.port, port, "{}", host.name);
        assert_answered(&again.ask(b"one\n"), "1 1 4 4 3\n", host.name);
        again.ends_quietly("the second server");
    }
}

/// Windows has no signal to send another process, only console events, which
/// reach every process of the console, this one too.
#[test]
fn a_signal_shuts_the_server_down_as_the_end_of_its_input_does() {
    if !cfg!(unix) {
        return;
    }
    let _alone = alone();
    for host in counters() {
        for signal in ["-INT", "-TERM"] {
            let mut serving = Serving::start(host, &UNHURRIED);
            let active = serving.hold(b"one two\n");
            assert_eq!(status(&serving.ask(b"")), "200 OK", "{}", host.name);
            let sent = Command::new("kill")
                .args([signal, &serving.child.id().to_string()])
                .status()
                .expect("kill runs");
            assert!(sent.success());
            assert_answered(&active.finish(), "1 2 8 8 7\n", host.name);
            assert_eq!(serving.ends(signal), "", "{}", host.name);
        }
    }
}

/// Eight connections that make a new database at the same moment each wait
/// for the others, and none is told the database is busy.
/// Processes seldom open it at the very same moment: the runtime's own tests
/// have threads do so.
#[test]
fn a_new_database_opened_by_many_at_once_is_never_busy() {
    const PROCESSES: usize = 8;
    let _alone = alone();
    let folder = std::env::temp_dir().join(format!("accord-service-{}-files", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).expect("a temporary folder");
    for host in built("db-counts", "run", "accord-main.ts", "main") {
        for round in 0..5 {
            let what = format!("{}, round {round}", host.name);
            let db = folder.join(format!("{}-{round}.db", host.name));
            let db = db.to_str().expect("a Unicode path");
            let together = Barrier::new(PROCESSES);
            thread::scope(|scope| {
                for k in 0..PROCESSES {
                    let (host, what, together) = (&host, &what, &together);
                    scope.spawn(move || {
                        let mut command = host.command(&[db, "add", &format!("name-{k}")]);
                        command.stdin(Stdio::null());
                        together.wait();
                        let ran = command.output().expect("runs");
                        let said = String::from_utf8_lossy(&ran.stderr);
                        assert_eq!((ran.status.code(), &*said), (Some(0), ""), "{what}");
                    });
                }
            });
            let shown = host.command(&[db, "show"]).output().expect("runs");
            let expected: String = (0..PROCESSES)
                .map(|k| format!("0 0 0 name-{k}\n"))
                .collect();
            assert_eq!(String::from_utf8_lossy(&shown.stdout), expected, "{what}");
        }
    }
    fs::remove_dir_all(&folder).expect("no process holds a file open");
}

#[test]
fn flags_that_a_service_can_t_take_exit_2() {
    let _alone = alone();
    for host in counters() {
        for flags in [
            &["--max-active", "0"][..],
            &["--deadline", "0"],
            &["--shutdown-grace", "0"],
            &["--port", "65536"],
            &["--max-queue", "-1"],
            &["--max-active"],
            &["--max-active", "2", "--max-active", "2"],
            &["--workers", "2"],
            &["--once", "--max-active", "2"],
            &["--once", "--max-queue", "2"],
            &["--once", "--shutdown-grace", "400"],
            &["--once", "--shutdown-on-stdin-eof"],
        ] {
            let what = format!("{}: {flags:?}", host.name);
            let mut child = host
                .command(flags)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("runs");
            // One that takes the flags would serve on.
            let started = Instant::now();
            while child.try_wait().expect("can be waited for").is_none() {
                if started.elapsed() > PROMPT {
                    let _ = child.kill();
                    panic!("{what}: still runs");
                }
                thread::sleep(Duration::from_millis(5));
            }
            let output = child.wait_with_output().expect("waited for");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert_eq!(output.status.code(), Some(2), "{what}: {stderr}");
            assert!(output.stdout.is_empty(), "{what}");
            assert!(stderr.starts_with("usage: "), "{what}: {stderr}");
        }
    }
}
