//! `conformance/programs/serve-wc`, which counts a request's body as `wc`
//! does, served by every executor: `accord serve`, the `serve.ts` that
//! `accord build` writes, and a native executable built with `--entry
//! handle`. Each must give a raw socket the same answers, to requests that
//! are well formed and to those a strict HTTP/1.1 server on loopback refuses,
//! and exit 0 once it has served its one connection.
//!
//! The native executable needs clang, as in `tests/native.rs`: without one in
//! range it is left out, except in CI. Node is `ACCORD_NODE` or the one on the
//! `PATH`.

use std::fs;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use accord::{Solvers, Sources, build, verify};

/// How long a host may take over anything it should do at once. The
/// interpreter in a debug build reads some 4 KB a second.
const PATIENCE: Duration = Duration::from_secs(180);

/// A command that serves the program, without its flags.
struct Host {
    name: &'static str,
    command: Vec<String>,
}

fn accord(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_accord"))
        .args(args)
        .output()
        .expect("accord runs")
}

/// Typechecks the modules in `out` when `ACCORD_TSC` names a compiler.
fn typecheck(out: &Path) {
    let Ok(tsc) = std::env::var("ACCORD_TSC") else {
        return;
    };
    let settings =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scripts/typecheck/tsconfig.json");
    let config = format!(
        "{{\"extends\": {:?}, \"include\": [\"**/*.ts\"]}}",
        settings.display().to_string()
    );
    fs::write(out.join("tsconfig.json"), config).expect("written");
    let checked = Command::new(&tsc)
        .arg("-p")
        .arg(out.join("tsconfig.json"))
        .output()
        .unwrap_or_else(|error| panic!("`{tsc}` runs: {error}"));
    assert!(
        checked.status.success(),
        "the modules don't typecheck:\n{}",
        String::from_utf8_lossy(&checked.stdout)
    );
}

/// The program, copied outside the repository and built once for all tests.
fn hosts() -> &'static [Host] {
    static HOSTS: OnceLock<Vec<Host>> = OnceLock::new();
    HOSTS.get_or_init(|| {
        let from = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../conformance");
        let dir = std::env::temp_dir().join(format!("accord-network-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        // The copies keep their places in conformance, since the program's
        // accord.toml names the widths package by a relative path.
        for folder in ["programs/serve-wc", "packages/wc-data/widths"] {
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
        let program = dir.join("programs/serve-wc");
        let path = |path: PathBuf| path.to_str().expect("a Unicode path").to_string();
        let (modules, native) = (dir.join("ts"), dir.join("native"));
        let program = path(program);

        let built = accord(&["build", &program, "--out", &path(modules.clone())]);
        let stderr = String::from_utf8_lossy(&built.stderr).into_owned();
        assert!(built.status.success(), "{stderr}");
        fs::write(modules.join("package.json"), "{\"type\":\"module\"}\n").expect("written");
        typecheck(&modules);

        let mut hosts = vec![
            Host {
                name: "accord serve",
                command: vec![
                    env!("CARGO_BIN_EXE_accord").to_string(),
                    "serve".to_string(),
                    program.clone(),
                ],
            },
            Host {
                name: "Node",
                command: vec![
                    std::env::var("ACCORD_NODE").unwrap_or_else(|_| "node".to_string()),
                    "--experimental-strip-types".to_string(),
                    "--disable-warning=ExperimentalWarning".to_string(),
                    path(modules.join("serve.ts")),
                ],
            },
        ];
        let out = path(native.clone());
        let flags = ["--target", "native", "--out", &out, "--entry", "handle"];
        let built = accord(&[&["build", &program], &flags[..]].concat());
        let stderr = String::from_utf8_lossy(&built.stderr);
        if built.status.success() {
            let name = format!("serve-wc{}", std::env::consts::EXE_SUFFIX);
            hosts.push(Host {
                name: "native",
                command: vec![path(native.join(name))],
            });
        } else {
            assert!(stderr.contains("[ACC0017]"), "{stderr}");
            assert!(
                std::env::var_os("CI").is_none(),
                "CI must have a clang in range: {stderr}"
            );
            eprintln!("native skipped: {stderr}");
        }
        // The first run proves the program; the ledger it writes lets every
        // other start at once.
        assert_eq!(
            status(&ask(&hosts[0], &[], |port| request(port, b""))),
            "200 OK"
        );
        hosts
    })
}

/// A host that is listening, stopped if a test fails before it ends.
struct Serving {
    child: Child,
    port: u16,
}

impl Drop for Serving {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Serving {
    fn start(host: &Host, flags: &[&str]) -> Serving {
        let mut child = Command::new(&host.command[0])
            .args(&host.command[1..])
            .arg("--once")
            .args(flags)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap_or_else(|error| panic!("{}: {error}", host.name));
        let mut line = String::new();
        BufReader::new(child.stdout.take().expect("a piped output"))
            .read_line(&mut line)
            .expect("the address");
        let port = line
            .strip_prefix("listening on 127.0.0.1:")
            .and_then(|rest| rest.strip_suffix('\n'))
            .and_then(|port| port.parse().ok())
            .unwrap_or_else(|| panic!("{}: said {line:?}", host.name));
        Serving { child, port }
    }

    fn connect(&self) -> TcpStream {
        let stream = TcpStream::connect(("127.0.0.1", self.port)).expect("connects");
        stream.set_read_timeout(Some(PATIENCE)).expect("set");
        stream
    }

    /// Waits for the host to end, which it must do with exit code 0.
    fn ends(mut self, what: &str) {
        let started = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().expect("can be waited for") {
                assert_eq!(status.code(), Some(0), "{what}: exit code");
                return;
            }
            assert!(started.elapsed() < PATIENCE, "{what}: never ended");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// Everything the host sends until it closes, which must not be by a reset.
fn heard(stream: &mut TcpStream, what: &str) -> String {
    let mut answer = Vec::new();
    stream
        .read_to_end(&mut answer)
        .unwrap_or_else(|error| panic!("{what}: {error}, after {} bytes", answer.len()));
    String::from_utf8(answer).unwrap_or_else(|_| panic!("{what}: an answer in UTF-8"))
}

/// Sends what `sent` gives for the port to a fresh host, and gives its
/// answer once it has ended.
fn ask(host: &Host, flags: &[&str], sent: impl Fn(u16) -> Vec<u8>) -> String {
    let serving = Serving::start(host, flags);
    let mut stream = serving.connect();
    stream.write_all(&sent(serving.port)).expect("sends");
    let answer = heard(&mut stream, host.name);
    drop(stream);
    serving.ends(host.name);
    answer
}

/// The status code and reason of the one answer `answer` holds, whose
/// framing must be exact.
fn status(answer: &str) -> &str {
    let (head, body) = answer
        .split_once("\r\n\r\n")
        .unwrap_or_else(|| panic!("no whole head: {answer:?}"));
    let status = head
        .lines()
        .next()
        .and_then(|line| line.strip_prefix("HTTP/1.1 "))
        .unwrap_or_else(|| panic!("no status line: {answer:?}"));
    let allow = if status.starts_with("405") {
        "\r\nAllow: POST"
    } else {
        ""
    };
    assert_eq!(
        head,
        format!(
            "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}{allow}",
            body.len()
        )
    );
    status
}

fn body(answer: &str) -> &str {
    answer.split_once("\r\n\r\n").expect("a head").1
}

const TYPE: &str = "Content-Type: application/octet-stream";

/// A request line and header lines, as a head.
fn head(line: &str, headers: &[&str]) -> Vec<u8> {
    let mut out = format!("{line}\r\n");
    for header in headers {
        out += &format!("{header}\r\n");
    }
    (out + "\r\n").into_bytes()
}

/// A well formed request for `port` that says its body holds `length` bytes.
fn announced(port: u16, length: usize) -> Vec<u8> {
    let (host, length) = (
        format!("Host: 127.0.0.1:{port}"),
        format!("Content-Length: {length}"),
    );
    head("POST / HTTP/1.1", &[&host, TYPE, &length])
}

fn request(port: u16, body: &[u8]) -> Vec<u8> {
    [announced(port, body.len()).as_slice(), body].concat()
}

/// A request to refuse: what it is, the status, and the request, where
/// `PORT` stands for the port.
type Refused = (&'static str, &'static str, Vec<u8>);

fn with_port(bytes: &[u8], port: u16) -> Vec<u8> {
    let (mark, port) = (b"PORT", port.to_string());
    let mut out = Vec::new();
    let mut rest = bytes;
    while let Some(at) = rest.windows(mark.len()).position(|w| w == mark) {
        out.extend_from_slice(&rest[..at]);
        out.extend_from_slice(port.as_bytes());
        rest = &rest[at + mark.len()..];
    }
    out.extend_from_slice(rest);
    out
}

/// Asserts that every host answers each of `cases` with its status, and with
/// its reason as the body.
fn refuses(cases: &[Refused]) {
    for host in hosts() {
        for (what, want, sent) in cases {
            let answer = ask(host, &[], |port| with_port(sent, port));
            assert_eq!(status(&answer), *want, "{}: {what}", host.name);
            assert_eq!(body(&answer), &want[4..], "{}: {what}", host.name);
        }
    }
}

const POST: &str = "POST / HTTP/1.1";
const HOST: &str = "Host: 127.0.0.1:PORT";
const FIVE: &str = "Content-Length: 5";

/// `POST /` with `extra` after the headers a request needs, and its body.
fn also(extra: &[&str]) -> Vec<u8> {
    let headers = [&[HOST, TYPE, FIVE], extra].concat();
    [head(POST, &headers).as_slice(), b"12345"].concat()
}

const BAD: &str = "400 Bad Request";

/// The counts are what `conformance/programs/wc` writes for the same bytes
/// with `-l -w -m -c -L`.
#[test]
fn a_body_is_counted_as_wc_counts_it() {
    let long: Vec<u8> = (0..66_000).map(|k: u32| (k * 7 % 256) as u8).collect();
    let cases: [(&str, &[u8], &str, &[&str]); 5] = [
        ("empty", b"", "0 0 0 0 0\n", &[]),
        (
            "NUL and bytes that aren't UTF-8",
            b"a\0b \xff\xfe\n\tw\xc3\xa9\xe4\xb8\xad \xed\xa0\x80\xe2\x82",
            "1 4 10 20 13\n",
            &[],
        ),
        ("CRLF after the head", b"\r\n\r\n", "2 0 4 4 0\n", &[]),
        (
            "as long as allowed",
            b"0123456789",
            "0 1 10 10 10\n",
            &["--max-body", "10"],
        ),
        (
            "more than a chunk",
            &long,
            "258 1547 33006 66000 55\n",
            &["--deadline", "170000"],
        ),
    ];
    for host in hosts() {
        for (what, sent, counts, flags) in &cases {
            let answer = ask(host, flags, |port| request(port, sent));
            assert_eq!(status(&answer), "200 OK", "{}: {what}", host.name);
            assert_eq!(body(&answer), *counts, "{}: {what}", host.name);
        }
    }
}

#[test]
fn a_line_ends_in_crlf_alone() {
    let whole = also(&[]);
    let text = String::from_utf8(whole).expect("ASCII");
    refuses(&[
        ("bare LF", BAD, text.replace("\r\n", "\n").into_bytes()),
        (
            "one bare LF",
            BAD,
            text.replacen("\r\n", "\n", 1).into_bytes(),
        ),
        (
            "a bare LF ends the head",
            BAD,
            text.replace("\r\n\r\n", "\r\n\n").into_bytes(),
        ),
        ("bare CR", BAD, text.replace("\r\n", "\r").into_bytes()),
        ("CR in a value", BAD, also(&["X: a\rb"])),
    ]);
}

#[test]
fn a_malformed_header_is_refused() {
    refuses(&[
        ("a space before the colon", BAD, also(&["X : a"])),
        ("a folded line", BAD, also(&["X: a", " b"])),
        ("a line folded with a tab", BAD, also(&["X: a", "\tb: c"])),
        ("a leading space", BAD, [b" ", &also(&[])[..]].concat()),
        ("a leading CRLF", BAD, [b"\r\n", &also(&[])[..]].concat()),
        ("NUL", BAD, also(&["X: a\0b"])),
        ("VT", BAD, also(&["X: a\u{b}b"])),
        ("a byte beyond ASCII", BAD, also(&["X: é"])),
        ("no name", BAD, also(&[": a"])),
        ("no colon", BAD, also(&["X"])),
    ]);
}

#[test]
fn a_body_s_length_is_said_one_way() {
    let chunked = "Transfer-Encoding: chunked";
    let length = |value: &str| {
        let length = format!("Content-Length: {value}");
        [head(POST, &[HOST, TYPE, &length]).as_slice(), b"12345"].concat()
    };
    let digits = "9".repeat(40);
    let too_large = "413 Content Too Large";
    refuses(&[
        (
            "chunked",
            "501 Not Implemented",
            head(POST, &[HOST, TYPE, chunked]),
        ),
        ("a length, then chunked", BAD, also(&[chunked])),
        (
            "chunked, then a length",
            BAD,
            head(POST, &[HOST, TYPE, chunked, FIVE]),
        ),
        ("two lengths that agree", BAD, also(&[FIVE])),
        ("+5", BAD, length("+5")),
        ("05", BAD, length("05")),
        ("5, 5", BAD, length("5, 5")),
        ("no digits", BAD, length("")),
        ("40 digits", too_large, length(&digits)),
        (
            "40 digits and a letter",
            BAD,
            length(&(digits.clone() + "x")),
        ),
        ("a byte over the default", too_large, length("16777217")),
    ]);
}

#[test]
fn nothing_is_continued_and_a_second_request_is_ignored() {
    refuses(&[(
        "100-continue",
        "417 Expectation Failed",
        also(&["Expect: 100-continue"]),
    )]);
    for host in hosts() {
        let answer = ask(host, &[], |port| {
            [request(port, b"one two"), request(port, b"three\n")].concat()
        });
        // `status` finds no second answer after the first.
        assert_eq!(status(&answer), "200 OK", "{}", host.name);
        assert_eq!(body(&answer), "0 2 7 7 7\n", "{}", host.name);
    }
}

#[test]
fn one_method_path_and_version_are_served() {
    let line = |line: &str| head(line, &[HOST, TYPE, "Content-Length: 0"]);
    let large = "431 Request Header Fields Too Large";
    let long = format!("X: {}", "x".repeat(8192));
    refuses(&[
        ("GET", "405 Method Not Allowed", line("GET / HTTP/1.1")),
        (
            "another path",
            "404 Not Found",
            line("POST /other HTTP/1.1"),
        ),
        (
            "HTTP/1.0",
            "505 HTTP Version Not Supported",
            line("POST / HTTP/1.0"),
        ),
        ("two spaces", BAD, line("POST  / HTTP/1.1")),
        ("a head over 8 KiB", large, also(&[&long])),
        ("33 headers", large, also(&["X: y"; 30])),
        (
            "no length",
            "411 Length Required",
            head(POST, &[HOST, TYPE]),
        ),
    ]);
    for host in hosts() {
        let answer = ask(host, &[], |port| with_port(&also(&["X: y"; 29]), port));
        assert_eq!(status(&answer), "200 OK", "{}: 32 headers", host.name);
    }
}

#[test]
fn a_web_page_can_t_reach_the_handler() {
    let host = |host: &str| head(POST, &[host, TYPE, "Content-Length: 0"]);
    let forbidden = "403 Forbidden";
    refuses(&[
        ("another name", forbidden, host("Host: attacker.example")),
        (
            "another name, this port",
            forbidden,
            host("Host: attacker.example:PORT"),
        ),
        ("0.0.0.0", forbidden, host("Host: 0.0.0.0:PORT")),
        ("localhost", forbidden, host("Host: localhost:PORT")),
        ("two hosts", BAD, also(&[HOST])),
        ("an empty host", BAD, host("Host:")),
        (
            "Origin",
            forbidden,
            also(&["Origin: http://127.0.0.1:PORT"]),
        ),
        (
            "Sec-Fetch-Site",
            forbidden,
            also(&["Sec-Fetch-Site: same-origin"]),
        ),
        (
            "a type a form can send",
            "415 Unsupported Media Type",
            head(POST, &[HOST, "Content-Type: text/plain", FIVE]),
        ),
    ]);
}

/// The host refuses the upload from its head alone. Were it to close with
/// the client's bytes unread, the connection would be reset, and the answer
/// lost to a client that hadn't read it yet.
#[test]
fn an_upload_refused_early_still_reads_why() {
    const LENGTH: usize = 4 * 1024 * 1024;
    for host in hosts() {
        for attempt in 1..=20 {
            let what = format!("{}, attempt {attempt}", host.name);
            let serving = Serving::start(host, &["--max-body", "1024"]);
            let mut stream = serving.connect();
            let mut upload = stream.try_clone().expect("clones");
            let port = serving.port;
            let writer = std::thread::spawn(move || {
                // The host may stop reading before it has all of it.
                let _ = upload.write_all(&announced(port, LENGTH));
                let _ = upload.write_all(&vec![b'x'; LENGTH]);
            });
            std::thread::sleep(Duration::from_millis(100));
            let answer = heard(&mut stream, &what);
            assert_eq!(status(&answer), "413 Content Too Large", "{what}");
            stream.shutdown(Shutdown::Both).ok();
            drop(stream);
            serving.ends(&what);
            writer.join().expect("the upload ends");
        }
    }
}

#[test]
fn a_client_that_ends_its_side_still_hears_its_answer() {
    for host in hosts() {
        for (what, length, want, says) in [
            ("a whole body", 7, "200 OK", "0 2 7 7 7\n"),
            ("a body cut short", 8, BAD, "Connection closed early"),
        ] {
            let what = format!("{}: {what}", host.name);
            let serving = Serving::start(host, &[]);
            let mut stream = serving.connect();
            let sent = [&announced(serving.port, length)[..], b"one two"].concat();
            stream.write_all(&sent).expect("sends");
            stream.shutdown(Shutdown::Write).expect("ends its side");
            let answer = heard(&mut stream, &what);
            assert_eq!(status(&answer), want, "{what}");
            assert_eq!(body(&answer), says, "{what}");
            drop(stream);
            serving.ends(&what);
        }
    }
}

/// Bytes that keep coming don't extend the deadline, in the head or in the
/// body, and a connection that passes it is closed unanswered.
#[test]
fn a_request_that_trickles_in_is_cut_off_at_the_deadline() {
    for host in hosts() {
        for in_body in [false, true] {
            let what = format!("{}, in the body: {in_body}", host.name);
            let serving = Serving::start(host, &["--deadline", "1000"]);
            let mut stream = serving.connect();
            let started = Instant::now();
            if in_body {
                stream
                    .write_all(&announced(serving.port, 1000))
                    .expect("sends");
            }
            stream
                .set_read_timeout(Some(Duration::from_millis(200)))
                .expect("set");
            // Each read waits out the 200 ms between two bytes.
            loop {
                assert!(started.elapsed() < Duration::from_secs(20), "{what}: hangs");
                let mut byte = [0];
                if stream.write_all(b"x").is_err() {
                    break;
                }
                match stream.read(&mut byte) {
                    Ok(0) => break,
                    Ok(_) => panic!("{what}: answered"),
                    Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                    // Closed with a byte unread.
                    Err(_) => break,
                }
            }
            let took = started.elapsed();
            assert!(took > Duration::from_millis(900), "{what}: {took:?}");
            assert!(took < Duration::from_millis(1900), "{what}: {took:?}");
            drop(stream);
            serving.ends(&what);
        }
    }
}

#[test]
fn flags_that_don_t_parse_exit_2() {
    for host in hosts() {
        for flags in [
            &["--once", "--once"][..],
            &["--once", "--max-body"],
            &["--once", "--max-body", "+5"],
            &["--once", "--deadline", "0"],
            &["--once", "--port", "65536"],
        ] {
            let output = Command::new(&host.command[0])
                .args(&host.command[1..])
                .args(flags)
                .output()
                .expect("runs");
            assert_eq!(output.status.code(), Some(2), "{}: {flags:?}", host.name);
            assert!(output.stdout.is_empty(), "{}: {flags:?}", host.name);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.starts_with("usage: "), "{}: {stderr}", host.name);
        }
    }
}

/// `conformance/cases/effects-input-fault.accord` covers `open_file`.
#[test]
fn input_permits_no_output() {
    let solvers =
        Solvers::from_env().expect("Z3 and cvc5 are available (see conformance/README.md)");
    let source = "runtime type Chunks\n\nruntime fn write_stdout(text: Text) -> Bool / { stdout }\n\nfn shout(body: Chunks) -> Bool / { input }\n{\n    write_stdout(text: \"x\")\n}\n";
    let refused = verify(source, &solvers).expect_err("an effect it doesn't list");
    assert!(refused.message.contains("`stdout`"), "{refused:?}");
}

#[test]
fn only_a_handler_takes_the_name_serve() {
    let solvers =
        Solvers::from_env().expect("Z3 and cvc5 are available (see conformance/README.md)");
    let handler = "runtime type Chunks\n\nenum Reply { Answered(text: Text), Refused(reason: Text) }\n\nfn handle(body: Chunks) -> Reply / { input }\n{\n    Answered(text: \"\")\n}\n";
    // A `handle` of another shape is an ordinary function.
    let ordinary = "pub fn handle(n: i32) -> i32\n{\n    n\n}\n";
    let written = |file: &str, source: &str| {
        let sources = Sources::files(vec![(file.to_string(), source.to_string())]);
        build(&sources, &solvers).map(|built| {
            let modules = built.modules.expect("every obligation proved");
            modules.into_iter().map(|m| m.name).collect::<Vec<_>>()
        })
    };
    let own = [
        "rule.ts",
        "accord-runtime.ts",
        "accord-serve.ts",
        "serve.ts",
    ];
    assert_eq!(written("rule.accord", handler).expect("written"), own);
    assert_eq!(
        written("serve.accord", ordinary).expect("written"),
        ["serve.ts"]
    );
    for (file, source) in [
        ("serve.accord", handler),
        ("accord-serve.accord", handler),
        ("accord-serve.accord", ordinary),
    ] {
        let refused = written(file, source).expect_err(file);
        let says = format!("so a file can't be named `{file}`");
        assert!(refused.message.contains(&says), "{refused:?}");
    }
}
