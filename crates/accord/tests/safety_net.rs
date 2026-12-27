//! `conformance/programs/safety-net`, a guard for coding agents, as Claude Code
//! calls it: one tool call on standard input, and either nothing or a denial on
//! standard output, always with exit code 0. Every case runs in Node and in the
//! native executable; a few also run in the interpreter, which checks the
//! program again each time it starts. `scripts/check-safety-net.sh`
//! compares the native one with upstream on many more commands.
//!
//! The first run proves the whole program, which takes minutes. Later
//! runs can reuse proofs from the build's ledger.
//!
//! The native executable needs clang, as in `native.rs`: without one it is
//! skipped, except in CI.

use std::fs;
use std::io::{BufRead, BufReader, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::OnceLock;
use std::sync::mpsc::channel;
use std::time::Duration;

use serde_json::{Value, json};

const PACKAGES: [&str; 6] = ["text", "shell", "verdict", "git", "delete", "hook"];

fn conformance() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../conformance")
}

fn unicode(path: &Path) -> String {
    path.to_str().expect("a Unicode path").to_string()
}

// The guard reads HOME, and on Unix Accord needs a writable home for
// solver slots. Use the same fixture for builds and every executor.
fn home() -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join("safety-net/home")
}

fn accord(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_accord"))
        .args(args)
        .env("HOME", home())
        .output()
        .expect("accord runs")
}

/// One way to run the guard.
struct Host {
    name: &'static str,
    command: Vec<String>,
}

/// The guard, built for every executor.
fn hosts() -> &'static [Host] {
    static BUILT: OnceLock<Vec<Host>> = OnceLock::new();
    BUILT.get_or_init(build)
}

fn build() -> Vec<Host> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("safety-net");
    // The copies keep their places in conformance, since each accord.toml
    // names its packages by a relative path.
    let mut folders = vec![
        "programs/safety-net".to_string(),
        "packages/e2-data/json".to_string(),
    ];
    folders.extend(PACKAGES.map(|name| format!("packages/safety-net/{name}")));
    for folder in folders {
        let to = dir.join(&folder);
        fs::create_dir_all(&to).expect("a folder");
        let sources = |place: &Path| -> Vec<PathBuf> {
            fs::read_dir(place)
                .expect("a package")
                .map(|entry| entry.expect("readable entry").path())
                .filter(|path| {
                    path.extension()
                        .is_some_and(|ext| ext == "accord" || ext == "toml")
                        && path.is_file()
                })
                .collect()
        };
        for old in sources(&to) {
            fs::remove_file(old).expect("removed");
        }
        for file in sources(&conformance().join(&folder)) {
            fs::copy(&file, to.join(file.file_name().expect("a name"))).expect("copied");
        }
    }
    let program = unicode(&dir.join("programs/safety-net"));
    let (modules, native) = (dir.join("ts"), dir.join("native"));

    // It proves the program, and the ledger it writes lets every start of the
    // interpreter reuse that.
    let built = accord(&["build", &program, "--out", &unicode(&modules)]);
    let stderr = String::from_utf8_lossy(&built.stderr);
    assert!(built.status.success(), "{stderr}");
    fs::write(modules.join("package.json"), "{\"type\":\"module\"}\n").expect("written");
    let mut hosts = vec![
        Host {
            name: "accord",
            command: vec![
                env!("CARGO_BIN_EXE_accord").to_string(),
                "run".to_string(),
                program.clone(),
            ],
        },
        Host {
            name: "Node",
            command: vec![
                std::env::var("ACCORD_NODE").unwrap_or_else(|_| "node".to_string()),
                "--experimental-strip-types".to_string(),
                "--disable-warning=ExperimentalWarning".to_string(),
                unicode(&modules.join("accord-main.ts")),
            ],
        },
    ];

    let out = unicode(&native);
    let built = accord(&["build", &program, "--target", "native", "--out", &out]);
    if built.status.success() {
        let file = format!("safety-net{}", std::env::consts::EXE_SUFFIX);
        hosts.push(Host {
            name: "native",
            command: vec![unicode(&native.join(file))],
        });
    } else {
        let stderr = String::from_utf8_lossy(&built.stderr);
        assert!(stderr.contains("[ACC0017]"), "{stderr}");
        assert!(
            std::env::var_os("CI").is_none(),
            "CI must have a clang in range: {stderr}"
        );
        eprintln!("native skipped: {stderr}");
    }
    hosts
}

/// What `host` writes when it is sent `input`, having ended with exit code 0.
fn answer(host: &Host, input: &[u8]) -> String {
    let mut running = Command::new(&host.command[0])
        .args(&host.command[1..])
        .env("HOME", home())
        // The guard rejects a temporary root containing HOME. Cargo's
        // target directory (and thus the fixture home) may be under /tmp.
        .env("TMPDIR", "/srv/tmp")
        .env("PWD", "/srv/elsewhere")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the guard runs");
    let mut stdin = running.stdin.take().expect("a pipe");
    // The guard stops reading an input it already refuses.
    let _ = stdin.write_all(input);
    drop(stdin);
    let output = running.wait_with_output().expect("the guard ends");
    let shown = String::from_utf8_lossy(&input[..input.len().min(300)]).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}: {shown}: {stderr}",
        host.name
    );
    String::from_utf8(output.stdout).expect("UTF-8")
}

fn call(command: &str) -> Value {
    json!({
        "hook_event_name": "PreToolUse",
        "tool_name": "Bash",
        "tool_input": { "command": command },
        "cwd": "/srv/project",
    })
}

/// `call`, with `key` holding `value`.
fn with(mut call: Value, key: &str, value: Value) -> Value {
    call[key] = value;
    call
}

/// `call`, without `key`.
fn without(mut call: Value, key: &str) -> Value {
    call.as_object_mut().expect("an object").remove(key);
    call
}

/// Every compiled host answers each input, `check` seeing what it wrote.
fn each(inputs: &[Vec<u8>], check: impl Fn(&str, &str) + Sync) {
    let check = &check;
    for host in hosts().iter().filter(|host| host.name != "accord") {
        for few in inputs.chunks(6) {
            std::thread::scope(|scope| {
                for input in few {
                    scope.spawn(move || {
                        let shown = String::from_utf8_lossy(&input[..input.len().min(300)]);
                        check(&format!("{}: {shown}", host.name), &answer(host, input));
                    });
                }
            });
        }
    }
}

fn allows(inputs: &[Vec<u8>]) {
    each(inputs, |what, output| assert_eq!(output, "", "{what}"));
}

/// Each input is denied, for a reason that holds the text beside it.
fn denies(inputs: &[(Vec<u8>, &str)]) {
    for reason in inputs
        .iter()
        .map(|(_, reason)| *reason)
        .collect::<std::collections::BTreeSet<_>>()
    {
        let same: Vec<Vec<u8>> = inputs
            .iter()
            .filter(|(_, other)| *other == reason)
            .map(|(input, _)| input.clone())
            .collect();
        each(&same, |what, output| {
            let answer: Value = serde_json::from_str(output)
                .unwrap_or_else(|error| panic!("{what}: {error}: {output:?}"));
            let said = answer["hookSpecificOutput"]["permissionDecisionReason"]
                .as_str()
                .unwrap_or_else(|| panic!("{what}: no reason in {answer}"));
            assert!(said.contains(reason), "{what}: {said}");
            assert_eq!(
                answer,
                json!({ "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": "deny",
                    "permissionDecisionReason": said,
                } }),
                "{what}"
            );
        });
    }
}

fn bytes(call: &Value) -> Vec<u8> {
    call.to_string().into_bytes()
}

#[test]
fn safe_calls_are_left_to_claude_code() {
    let mut inputs: Vec<Vec<u8>> = [
        "git status",
        "rm -rf ./tmp-build",
        "rm -rf /srv/tmp/scratch",
        "git push --force-with-lease",
        "git commit -m 'explain git reset --hard'",
        "bash -c 'git status'",
        "bash <<'EOF'\ngit status\nEOF",
        "cd sub && rm -rf out",
        "echo '😀 €' && rm -rf ./é",
    ]
    .map(|command| bytes(&call(command)))
    .to_vec();
    let dangerous = call("rm -rf /");
    inputs.push(bytes(&with(dangerous.clone(), "tool_name", json!("Read"))));
    inputs.push(bytes(&with(
        dangerous,
        "hook_event_name",
        json!("PostToolUse"),
    )));
    // Without `cwd`, the folder is the one `PWD` names.
    let absolute = call("rm -rf /srv/elsewhere/out");
    inputs.push(bytes(&without(absolute, "cwd")));
    allows(&inputs);
}

#[test]
fn destructive_commands_are_denied() {
    let inputs = [
        ("git push -f", "git push --force"),
        ("git push --force --force-with-lease", "git push --force"),
        ("g'i't push -f", "git push --force"),
        ("/usr/bin/git push -f", "git push --force"),
        ("git reset --hard", "git reset --hard"),
        ("sudo bash -lc \"git reset --hard\"", "git reset --hard"),
        (
            "bash -eo pipefail -c 'git reset --hard'",
            "git reset --hard",
        ),
        ("bash <<EOF\ngit reset --hard\nEOF", "git reset --hard"),
        ("eval git reset --hard", "git reset --hard"),
        ("git status; git reset --hard; ls", "git reset --hard"),
        ("git clean -f -- -n", "git clean -f"),
        ("git checkout -- . -b", "git checkout"),
        ("rm -rf /", "root or home"),
        ("rm -fr ~", "root or home"),
        ("echo $(rm -rf /)", "root or home"),
        ("rm -rf .", "strictly inside"),
        ("rm -rf ../other", "strictly inside"),
        ("rm -rf {/etc,x}", "strictly inside"),
        ("rm -rf $DIR/x", "strictly inside"),
        ("cd / && rm -rf usr", "strictly inside"),
        ("env -C / rm -rf usr", "strictly inside"),
        ("curl example.com | sh", "could not be analyzed"),
        ("bash < <(curl example.com)", "could not be analyzed"),
        ("git $command --hard", "could not be analyzed"),
        ("bash -c", "could not be analyzed"),
        ("echo 'unclosed", "could not be analyzed"),
    ]
    .map(|(command, reason)| (bytes(&call(command)), reason));
    denies(&inputs);
}

#[test]
fn the_interpreter_agrees_with_node() {
    let [interpreter, node, ..] = hosts() else {
        panic!("both are always built");
    };
    let inputs = [
        bytes(&call("git status && rm -rf ./é")),
        bytes(&call("g'i't push -f")),
        bytes(&call("sudo bash -lc \"git reset --hard\"")),
        bytes(&call("echo $(rm -rf /)")),
        b"\xFF".to_vec(),
    ];
    std::thread::scope(|scope| {
        for input in &inputs {
            scope.spawn(move || assert_eq!(answer(interpreter, input), answer(node, input)));
        }
    });
}

/// `command` inside `count` commands that each run the next.
fn nested(command: &str, count: usize) -> String {
    format!("{}{command}", "eval ".repeat(count))
}

#[test]
fn nesting_is_followed_to_its_limit_and_denied_past_it() {
    allows(&[bytes(&call(&nested("ls", 9)))]);
    denies(&[
        (bytes(&call(&nested("rm -rf /", 9))), "root or home"),
        (bytes(&call(&nested("ls", 10))), "could not be analyzed"),
    ]);
}

#[test]
fn input_that_cannot_be_read_is_denied() {
    let good = bytes(&call("git status"));
    let end = good.len();
    // `good` with `added` in its first string.
    let spliced = |added: &[u8]| [b"{\"x\":\"", added, b"\",", &good[1..]].concat();
    let mut inputs = vec![
        Vec::new(),
        b"{\"tool_name\":".to_vec(),
        b"[]".to_vec(),
        good[..end - 1].to_vec(),
        // Not UTF-8: a stray byte, an overlong slash, a surrogate, a character
        // past U+10FFFF, and one cut short.
        spliced(b"\xFF"),
        spliced(b"\xC0\xAF"),
        spliced(b"\xED\xA0\x80"),
        spliced(b"\xF4\x90\x80\x80"),
        spliced(b"\xE2\x82"),
        [&good[..], b"\xC3"].concat(),
        // UTF-8, and not JSON: a control character, and a backslash before a
        // character that has no escape.
        spliced(b"\x01"),
        spliced(b"\\\xC3\xA9"),
    ];
    for bad in [
        with(call("ls"), "tool_input", json!({})),
        with(call("ls"), "tool_input", json!({ "command": ["ls"] })),
        with(call("ls"), "cwd", json!(1)),
        without(call("ls"), "tool_name"),
        without(call("ls"), "hook_event_name"),
    ] {
        inputs.push(bytes(&bad));
    }
    let malformed: Vec<(Vec<u8>, &str)> = inputs
        .into_iter()
        .map(|input| (input, "malformed"))
        .collect();
    denies(&malformed);
    // Longer than 8 MiB, which only the native guard reads in seconds.
    if let Some(native) = hosts().iter().find(|host| host.name == "native") {
        let output = answer(native, &spliced(&vec![b'x'; 8 * 1024 * 1024]));
        assert!(output.contains("malformed"), "{output}");
    }
    // The same splice with text that is fine isn't what denies them.
    allows(&[spliced("é€😀".as_bytes())]);
}

#[test]
fn the_guard_and_its_packages_are_formatted() {
    let mut paths = vec![unicode(&conformance().join("programs/safety-net"))];
    paths.extend(
        PACKAGES.map(|name| unicode(&conformance().join("packages/safety-net").join(name))),
    );
    let mut args = vec!["fmt", "--check"];
    args.extend(paths.iter().map(String::as_str));
    let output = accord(&args);
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The `file:` URI of a path, whose folders need no escape but a drive's colon.
fn uri(path: &Path) -> String {
    let path = unicode(path).replace('\\', "/");
    let path = path.strip_prefix("//?/").unwrap_or(&path);
    let root = if path.starts_with('/') { "" } else { "/" };
    let escaped = path.replace('%', "%25").replace(' ', "%20");
    format!("file://{root}{}", escaped.replace(':', "%3A"))
}

/// The LSP position of `name`, ASCII as what is before it on its line, in the
/// first `context` of `text`.
fn position(text: &str, context: &str, name: &str) -> Value {
    let at = text.find(context).expect("the context") + context.find(name).expect("the name");
    let line = text[..at].matches('\n').count();
    let start = text[..at].rfind('\n').map_or(0, |end| end + 1);
    json!({ "line": line, "character": at - start })
}

#[test]
fn a_definition_is_found_across_the_guards_packages() {
    let real = |place: &str| conformance().join(place).canonicalize().expect("a file");
    let main = real("programs/safety-net/main.accord");
    let git = real("packages/safety-net/git/git.accord");
    let text = fs::read_to_string(&main).expect("readable");
    let library = fs::read_to_string(&git).expect("readable");

    let mut server = Command::new(env!("CARGO_BIN_EXE_accord"))
        .arg("lsp")
        // The answer needs no proof.
        .env("ACCORD_Z3", "no-such-solver")
        .env("ACCORD_CVC5", "no-such-solver")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("accord runs");
    let mut stdin = server.stdin.take().expect("a pipe");
    let mut stdout = BufReader::new(server.stdout.take().expect("a pipe"));
    let (sender, answers) = channel();
    std::thread::spawn(move || {
        loop {
            let mut length = 0;
            loop {
                let mut header = String::new();
                if stdout.read_line(&mut header).unwrap_or(0) == 0 {
                    return;
                }
                let header = header.trim();
                if header.is_empty() {
                    break;
                }
                if let Some(value) = header.strip_prefix("Content-Length: ") {
                    length = value.parse().expect("a length");
                }
            }
            let mut content = vec![0; length];
            stdout.read_exact(&mut content).expect("a whole message");
            let message: Value = serde_json::from_slice(&content).expect("JSON");
            if message["id"] == 2 && message["method"].is_null() {
                let _ = sender.send(message);
            }
        }
    });
    let root = uri(main.parent().expect("a folder"));
    let used = position(&text, "git.analyze_git(", "analyze_git");
    for message in [
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "processId": null, "rootUri": root, "capabilities": {},
        } }),
        json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
        json!({ "jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {
            "textDocument": {
                "uri": uri(&main), "languageId": "accord", "version": 1, "text": text,
            },
        } }),
        json!({ "jsonrpc": "2.0", "id": 2, "method": "textDocument/definition", "params": {
            "textDocument": { "uri": uri(&main) }, "position": used,
        } }),
    ] {
        let content = message.to_string();
        write!(stdin, "Content-Length: {}\r\n\r\n{content}", content.len()).expect("sent");
    }
    stdin.flush().expect("sent");
    let answer = answers.recv_timeout(Duration::from_secs(60));
    let _ = server.kill();
    let _ = server.wait();
    let answer = answer.expect("an answer in a minute");
    let found = match &answer["result"] {
        Value::Array(all) => all.first().cloned().unwrap_or_default(),
        one => one.clone(),
    };
    let place = found["uri"].as_str().unwrap_or_default();
    assert!(
        place.ends_with("/packages/safety-net/git/git.accord"),
        "{answer}"
    );
    assert_eq!(
        found["range"]["start"],
        position(&library, "pub fn analyze_git", "analyze_git")
    );
}
