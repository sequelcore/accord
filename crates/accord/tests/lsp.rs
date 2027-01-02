//! `accord lsp`, driven as an editor drives it: the real binary, over
//! JSON-RPC on standard input and output. Every wait has a limit, so a
//! server that hangs fails its test instead of holding it.
//!
//! Except where a test says otherwise the solvers are missing, so whatever
//! it sees comes from the checks that need none.

use std::ffi::OsStr;
use std::fs;
use std::io::{BufRead, BufReader, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

#[path = "fixtures/tools.rs"]
mod tools;

/// The longest a test waits for one answer. Generous, for a busy machine.
const WAIT: Duration = Duration::from_secs(60);
/// How long the server may take to stop. Well under the 30 seconds a solver
/// has for one query, so waiting for a solver doesn't pass.
const PROMPT: Duration = Duration::from_secs(5);

/// Two functions the solvers prove.
const GOOD: &str = "/// Documented.
pub fn keep(n: i32) -> i32
    intent \"The number given.\"
    requires n >= 0 and n < 100
    ensures result == n
{
    n
}

fn bump(x: i32) -> i32
    requires x >= 0 and x < 10
    ensures result == x + 1
{
    x + 1
}
";

/// [`GOOD`] with a `bump` that only 7 refutes.
fn bad() -> String {
    GOOD.replace("    x + 1\n}", "    if x == 7 { 0 } else { x + 1 }\n}")
}

// ── Files ───────────────────────────────────────────────────────────────

/// A temporary folder, removed when dropped.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("accord-lsp-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("a temporary folder");
        Self(dir)
    }

    fn write(&self, name: &str, content: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, content).expect("a writable file");
        path
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A file of the repository's `conformance` folder, and its text.
fn conformance(name: &str) -> (PathBuf, String) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../conformance")
        .join(name)
        .canonicalize()
        .expect("a conformance file");
    let text = fs::read_to_string(&path).expect("a readable file");
    (path, text)
}

/// The URI VS Code gives a file: on Windows, `file:///d%3A/…`.
fn uri(path: &Path) -> String {
    let path = path.to_string_lossy().replace('\\', "/");
    let path = path.strip_prefix("//?/").unwrap_or(&path);
    let mut out = String::from("file://");
    if !path.starts_with('/') {
        out.push('/');
    }
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Whether a URI the server wrote, in any spelling, names `path`.
fn names(uri: &Value, path: &Path) -> bool {
    let uri = uri.as_str().expect("a URI is a string").as_bytes();
    let mut bytes = Vec::new();
    let mut at = 0;
    while at < uri.len() {
        if uri[at] == b'%' {
            let hex = std::str::from_utf8(&uri[at + 1..at + 3]).expect("an escape");
            bytes.push(u8::from_str_radix(hex, 16).expect("an escape"));
            at += 3;
        } else {
            bytes.push(uri[at]);
            at += 1;
        }
    }
    let decoded = String::from_utf8(bytes).expect("UTF-8");
    let found = decoded.strip_prefix("file://").expect("a file URI");
    let found = if cfg!(windows) { &found[1..] } else { found };
    let real = |path: &Path| path.canonicalize().expect("a file that exists");
    real(Path::new(found)) == real(path)
}

// ── Positions ───────────────────────────────────────────────────────────

/// The LSP position of a byte offset.
fn position(text: &str, offset: usize) -> Value {
    let before = &text[..offset];
    let start = before.rfind('\n').map_or(0, |at| at + 1);
    json!({
        "line": before.matches('\n').count(),
        "character": before[start..].encode_utf16().count(),
    })
}

/// The position of `part` within the only `around` of `text`.
fn at(text: &str, around: &str, part: &str) -> Value {
    assert_eq!(text.matches(around).count(), 1, "{around:?} must be unique");
    let start = text.find(around).expect("present");
    position(text, start + around.find(part).expect("part of it"))
}

/// The byte offset of an LSP position, which must be a character boundary
/// inside the text.
fn offset(text: &str, position: &Value) -> usize {
    let number = |name: &str| {
        let value = position[name].as_u64().expect("a position");
        usize::try_from(value).expect("a small number")
    };
    let (line, character) = (number("line"), number("character"));
    assert!(line <= text.matches('\n').count(), "{position} is past it");
    let start: usize = text.split_inclusive('\n').take(line).map(str::len).sum();
    let content = text[start..].split('\n').next().expect("a line");
    let mut units = 0;
    for (byte, c) in content.char_indices() {
        if units == character {
            return start + byte;
        }
        units += c.len_utf16();
    }
    assert_eq!(units, character, "{position} is in no line");
    start + content.len()
}

/// The text an LSP range covers.
fn slice<'t>(text: &'t str, range: &Value) -> &'t str {
    &text[offset(text, &range["start"])..offset(text, &range["end"])]
}

/// `text` after a response's `TextEdit`s, none when it is `null`.
fn edited(text: &str, edits: &Value) -> String {
    let mut spans: Vec<(usize, usize, &str)> = list(edits)
        .iter()
        .map(|edit| {
            let range = &edit["range"];
            let new = edit["newText"].as_str().expect("an edit's text");
            let start = offset(text, &range["start"]);
            (start, offset(text, &range["end"]), new)
        })
        .collect();
    spans.sort_by_key(|(start, end, _)| (*start, *end));
    let mut out = String::new();
    let mut last = 0;
    for (start, end, new) in spans {
        assert!(last <= start, "edits overlap");
        out.push_str(&text[last..start]);
        out.push_str(new);
        last = end;
    }
    out + &text[last..]
}

/// A result that is a list, one item or `null`, as LSP lets many be.
fn list(result: &Value) -> Vec<&Value> {
    match result {
        Value::Null => Vec::new(),
        Value::Array(items) => items.iter().collect(),
        one => vec![one],
    }
}

// ── Answers ─────────────────────────────────────────────────────────────

fn message(diagnostic: &Value) -> &str {
    diagnostic["message"].as_str().expect("a message")
}

/// Whether some diagnostic is an error whose message has `text`.
fn has_error(diagnostics: &[Value], text: &str) -> bool {
    diagnostics
        .iter()
        .any(|d| d["severity"] == 1 && message(d).contains(text))
}

/// Whether a hover says `verified` as a word, so `unverified` doesn't count.
fn claims_verified(hover: &str) -> bool {
    hover
        .split(|c: char| !c.is_alphanumeric())
        .any(|word| word == "verified")
}

/// What `accord fmt -` makes of `text`.
fn command_formats(text: &str) -> String {
    let mut running = Command::new(env!("CARGO_BIN_EXE_accord"))
        .args(["fmt", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("the accord binary runs");
    let mut stdin = running.stdin.take().expect("a pipe");
    stdin.write_all(text.as_bytes()).expect("stdin is read");
    drop(stdin);
    let output = running.wait_with_output().expect("the command ends");
    assert!(output.status.success());
    String::from_utf8(output.stdout).expect("UTF-8")
}

// ── The client ──────────────────────────────────────────────────────────

/// Which solvers the server finds.
enum Solvers<'a> {
    /// The variables name files that don't exist.
    Missing,
    /// Neither the variables nor the `PATH` name any.
    Unset,
    /// The pinned ones, from the test's own environment.
    Pinned,
    /// One program in place of both.
    Program(&'a Path),
    /// Replace one tool between saves, keeping the same private ledger.
    ReplaceZ3 { program: &'a Path, ledger: &'a Path },
}

/// One publication of a file's diagnostics.
struct Published {
    uri: String,
    version: Option<i64>,
    diagnostics: Vec<Value>,
}

/// An editor with one `accord lsp`, which is killed when dropped.
struct LspClient {
    server: Child,
    stdin: Option<ChildStdin>,
    messages: Receiver<Value>,
    stderr: Arc<Mutex<String>>,
    /// Every publication, in order.
    published: Vec<Published>,
    next_id: i64,
}

impl LspClient {
    fn spawn(solvers: &Solvers) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_accord"));
        command
            .arg("lsp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut both = |program: &OsStr| {
            command
                .env("ACCORD_Z3", program)
                .env("ACCORD_CVC5", program);
        };
        match solvers {
            Solvers::Missing => both(OsStr::new("no-such-solver-for-lsp")),
            Solvers::Program(program) => both(program.as_os_str()),
            Solvers::ReplaceZ3 { program, ledger } => {
                command
                    .env_remove("ACCORD_LEDGER")
                    .env("ACCORD_Z3", program)
                    .env("ACCORD_LEDGER_DIR", ledger);
            }
            Solvers::Unset => {
                command
                    .env_remove("ACCORD_Z3")
                    .env_remove("ACCORD_CVC5")
                    .env("PATH", "");
            }
            // Found as `accord check` finds them in the other tests.
            Solvers::Pinned => {}
        }
        let mut server = command.spawn().expect("the accord binary runs");
        let stdin = server.stdin.take();
        let mut stdout = BufReader::new(server.stdout.take().expect("a pipe"));
        let mut errors = server.stderr.take().expect("a pipe");
        let (sender, messages) = channel();
        std::thread::spawn(move || {
            while let Some(message) = read_frame(&mut stdout) {
                if sender.send(message).is_err() {
                    break;
                }
            }
        });
        let stderr = Arc::new(Mutex::new(String::new()));
        let said = Arc::clone(&stderr);
        std::thread::spawn(move || {
            let mut chunk = [0; 4096];
            while let Ok(count @ 1..) = errors.read(&mut chunk) {
                let text = String::from_utf8_lossy(&chunk[..count]);
                said.lock().expect("unpoisoned").push_str(&text);
            }
        });
        Self {
            server,
            stdin,
            messages,
            stderr,
            published: Vec::new(),
            next_id: 0,
        }
    }

    /// A server that has been initialized with `root` as its folder.
    fn start(root: &Path, solvers: &Solvers) -> Self {
        let mut client = Self::spawn(solvers);
        client.initialize(root);
        client
    }

    fn initialize(&mut self, root: &Path) -> Value {
        let root = uri(root);
        let result = self.request(
            "initialize",
            &json!({
                "processId": null,
                "rootUri": root,
                "workspaceFolders": [{ "uri": root, "name": "test" }],
                "capabilities": { "textDocument": {
                    "documentSymbol": { "hierarchicalDocumentSymbolSupport": true },
                    "hover": { "contentFormat": ["markdown"] },
                    "publishDiagnostics": { "versionSupport": true },
                } },
            }),
        );
        self.notify("initialized", &json!({}));
        result
    }

    /// Ends the test, with what the server wrote to standard error.
    fn fail(&self, why: &str) -> ! {
        let stderr = self.stderr.lock().expect("unpoisoned").clone();
        panic!("{why}\nthe server's standard error:\n{stderr}");
    }

    /// Sends one frame, whatever its content.
    fn send(&mut self, content: &str) {
        let stdin = self.stdin.as_mut().expect("standard input is open");
        let sent = write!(stdin, "Content-Length: {}\r\n\r\n{content}", content.len())
            .and_then(|()| stdin.flush());
        if let Err(error) = sent {
            self.fail(&format!("the server stopped reading: {error}"));
        }
    }

    fn notify(&mut self, method: &str, params: &Value) {
        let message = json!({ "jsonrpc": "2.0", "method": method, "params": params });
        self.send(&message.to_string());
    }

    /// The next message, by `deadline`; None once the output has ended. Keeps
    /// diagnostics, and answers the server's own requests with `null`.
    fn next(&mut self, deadline: Instant, waiting_for: &str) -> Option<Value> {
        let left = deadline.saturating_duration_since(Instant::now());
        let message = match self.messages.recv_timeout(left) {
            Ok(message) => message,
            Err(RecvTimeoutError::Disconnected) => return None,
            Err(RecvTimeoutError::Timeout) => {
                self.fail(&format!("timed out waiting for {waiting_for}"))
            }
        };
        assert_eq!(message["jsonrpc"], "2.0", "{message}");
        if message["method"] == "textDocument/publishDiagnostics" {
            let params = &message["params"];
            self.published.push(Published {
                uri: params["uri"].as_str().expect("a URI").to_string(),
                version: params["version"].as_i64(),
                diagnostics: params["diagnostics"].as_array().expect("a list").clone(),
            });
        } else if message["method"].is_string() && !message["id"].is_null() && self.stdin.is_some()
        {
            let answer = json!({ "jsonrpc": "2.0", "id": message["id"], "result": null });
            self.send(&answer.to_string());
        }
        Some(message)
    }

    /// The response with this id, which may be `null`.
    fn response(&mut self, id: &Value) -> Value {
        let deadline = Instant::now() + WAIT;
        let waiting_for = format!("the response {id}");
        loop {
            let Some(message) = self.next(deadline, &waiting_for) else {
                self.fail(&format!("the output ended before {waiting_for}"));
            };
            if message["method"].is_null() && message["id"] == *id {
                return message;
            }
        }
    }

    /// Sends a request and gives its whole response.
    fn ask(&mut self, method: &str, params: &Value) -> Value {
        self.next_id += 1;
        let id = json!(self.next_id);
        let message = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        self.send(&message.to_string());
        self.response(&id)
    }

    /// The result of a request that must succeed.
    fn request(&mut self, method: &str, params: &Value) -> Value {
        let mut response = self.ask(method, params);
        if response.get("error").is_some() || response.get("result").is_none() {
            self.fail(&format!("{method} failed: {response}"));
        }
        response["result"].take()
    }

    /// A request about a place in a file.
    fn request_at(&mut self, method: &str, path: &Path, position: &Value) -> Value {
        self.request(
            &format!("textDocument/{method}"),
            &json!({ "textDocument": { "uri": uri(path) }, "position": position }),
        )
    }

    fn references(&mut self, path: &Path, position: &Value, declaration: bool) -> Value {
        self.request(
            "textDocument/references",
            &json!({
                "textDocument": { "uri": uri(path) },
                "position": position,
                "context": { "includeDeclaration": declaration },
            }),
        )
    }

    /// The text of a hover, which there must be.
    fn hover(&mut self, path: &Path, position: &Value) -> String {
        let hover = self.request_at("hover", path, position);
        let Some(text) = hover["contents"]["value"].as_str() else {
            self.fail(&format!("no hover at {position}: {hover}"));
        };
        text.to_string()
    }

    fn format(&mut self, path: &Path) -> Value {
        self.request(
            "textDocument/formatting",
            &json!({
                "textDocument": { "uri": uri(path) },
                "options": { "tabSize": 4, "insertSpaces": true },
            }),
        )
    }

    fn symbols(&mut self, path: &Path) -> Value {
        self.request(
            "textDocument/documentSymbol",
            &json!({ "textDocument": { "uri": uri(path) } }),
        )
    }

    /// Opens a buffer, as version 1.
    fn open(&mut self, path: &Path, text: &str) {
        self.notify(
            "textDocument/didOpen",
            &json!({ "textDocument": {
                "uri": uri(path), "languageId": "accord", "version": 1, "text": text,
            } }),
        );
    }

    /// Replaces the whole buffer.
    fn change(&mut self, path: &Path, version: i64, text: &str) {
        self.notify(
            "textDocument/didChange",
            &json!({
                "textDocument": { "uri": uri(path), "version": version },
                "contentChanges": [{ "text": text }],
            }),
        );
    }

    /// Writes the buffer's text to disk, then says so.
    fn save(&mut self, path: &Path, text: &str) {
        fs::write(path, text).expect("a writable file");
        self.notify(
            "textDocument/didSave",
            &json!({ "textDocument": { "uri": uri(path) } }),
        );
    }

    /// Says that a file changed on disk.
    fn watched(&mut self, path: &Path) {
        self.notify(
            "workspace/didChangeWatchedFiles",
            &json!({ "changes": [{ "uri": uri(path), "type": 2 }] }),
        );
    }

    /// Waits until the last diagnostics published for a file are for
    /// `version` and as `wanted`, and gives them. The server must name an
    /// open file by the URI the client gave it.
    fn diagnostics(
        &mut self,
        path: &Path,
        version: i64,
        what: &str,
        wanted: impl Fn(&[Value]) -> bool,
    ) -> Vec<Value> {
        let uri = uri(path);
        let deadline = Instant::now() + WAIT;
        loop {
            let last = self.published.iter().rev().find(|p| p.uri == uri);
            if let Some(last) = last
                && last.version == Some(version)
                && wanted(&last.diagnostics)
            {
                return last.diagnostics.clone();
            }
            let last = last.map(|p| (p.version, &p.diagnostics));
            let waiting_for = format!("{what} at version {version} of {uri}; the last: {last:?}");
            if self.next(deadline, &waiting_for).is_none() {
                self.fail(&format!("the output ended before {waiting_for}"));
            }
        }
    }

    fn clean(&mut self, path: &Path, version: i64) {
        self.diagnostics(path, version, "no diagnostics", <[Value]>::is_empty);
    }

    fn close_stdin(&mut self) {
        self.stdin = None;
    }

    /// The exit status, which must come within [`PROMPT`]. Reads what the
    /// server still had to say.
    fn exit(&mut self) -> ExitStatus {
        let deadline = Instant::now() + PROMPT;
        let status = loop {
            if let Some(status) = self.server.try_wait().expect("a child") {
                break status;
            }
            if Instant::now() >= deadline {
                self.fail(&format!("the server still runs after {PROMPT:?}"));
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        // The output ends too, unless a process the server left holds it.
        let deadline = Instant::now() + PROMPT;
        while self.next(deadline, "the end of the output").is_some() {}
        status
    }

    /// Ends the session as an editor does.
    fn finish(mut self) {
        let result = self.request("shutdown", &Value::Null);
        assert!(result.is_null(), "{result}");
        self.notify("exit", &Value::Null);
        assert_eq!(self.exit().code(), Some(0));
    }
}

impl Drop for LspClient {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

/// One framed message; None at the end of the output.
fn read_frame(reader: &mut impl BufRead) -> Option<Value> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        // Anything else on standard output would break an editor.
        let line = line.strip_suffix("\r\n").expect("a header ends in CRLF");
        if line.is_empty() {
            break;
        }
        let (name, value) = line.split_once(':').expect("a header has a colon");
        if name.eq_ignore_ascii_case("Content-Length") {
            length = value.trim().parse::<usize>().ok();
        }
    }
    let mut content = vec![0; length.expect("a Content-Length")];
    reader.read_exact(&mut content).ok()?;
    Some(serde_json::from_slice(&content).expect("a message is JSON"))
}

// ── Lifecycle ───────────────────────────────────────────────────────────

#[test]
fn an_extra_argument_is_a_usage_error() {
    let output = Command::new(env!("CARGO_BIN_EXE_accord"))
        .args(["lsp", "--bogus"])
        .stdin(Stdio::null())
        .output()
        .expect("the accord binary runs");
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("accord lsp"), "{stderr}");
}

#[test]
fn a_session_starts_and_ends() {
    let folder = Folder::new("session");
    let mut client = LspClient::spawn(&Solvers::Missing);
    let result = client.initialize(&folder.0);
    let capabilities = &result["capabilities"];
    for provider in [
        "documentFormattingProvider",
        "documentSymbolProvider",
        "definitionProvider",
        "referencesProvider",
        "hoverProvider",
        "completionProvider",
    ] {
        let offered = &capabilities[provider];
        assert!(*offered == true || offered.is_object(), "{provider}");
    }
    let encoding = &capabilities["positionEncoding"];
    assert!(encoding.is_null() || encoding == "utf-16", "{encoding}");
    client.finish();
}

#[test]
fn exit_without_shutdown_fails() {
    let folder = Folder::new("exit");
    let mut client = LspClient::start(&folder.0, &Solvers::Missing);
    client.notify("exit", &Value::Null);
    assert_eq!(client.exit().code(), Some(1));
}

#[test]
fn the_end_of_input_ends_the_server() {
    let folder = Folder::new("eof");
    let text = "fn f() -> i64 { 1 }\n";
    let path = folder.write("a.accord", text);
    let mut client = LspClient::start(&folder.0, &Solvers::Missing);
    client.open(&path, text);
    client.clean(&path, 1);
    client.close_stdin();
    assert_eq!(client.exit().code(), Some(0));

    // Before `initialize` too.
    let mut client = LspClient::spawn(&Solvers::Missing);
    client.close_stdin();
    assert_eq!(client.exit().code(), Some(0));
}

#[test]
fn malformed_messages_are_answered_and_survived() {
    let folder = Folder::new("malformed");
    let text = "fn f() -> i64 { 1 }\n";
    let path = folder.write("a.accord", text);
    let mut client = LspClient::spawn(&Solvers::Missing);

    let early = client.ask("textDocument/hover", &json!({}));
    assert_eq!(early["error"]["code"], -32002, "{early}");
    client.initialize(&folder.0);

    // The id of a message that can't be read is `null`.
    for (content, code) in [
        ("{\"jsonrpc\": \"2.0\", ", -32700),
        ("[]", -32600),
        ("{\"id\": 1, \"method\": \"shutdown\"}", -32600),
    ] {
        client.send(content);
        let response = client.response(&Value::Null);
        assert_eq!(response["error"]["code"], code, "{content}: {response}");
        assert!(response["error"]["message"].is_string(), "{response}");
    }
    let unknown = client.ask("accord/unknown", &json!({}));
    assert_eq!(unknown["error"]["code"], -32601, "{unknown}");
    let empty = client.ask("textDocument/hover", &json!({}));
    assert_eq!(empty["error"]["code"], -32602, "{empty}");
    // A notification has no answer, even one the server doesn't know or
    // can't read.
    client.notify("$/unknown", &json!({}));
    client.notify("textDocument/didOpen", &json!({ "textDocument": 1 }));

    client.open(&path, text);
    client.clean(&path, 1);
    assert_eq!(client.symbols(&path)[0]["name"], "f");
    client.finish();
}

// ── Checks on every edit ────────────────────────────────────────────────

#[test]
fn errors_are_published_and_cleared_without_solvers() {
    let folder = Folder::new("errors");
    let fixed = "fn f() -> i64\n{\n    1\n}\n";
    for solvers in [Solvers::Missing, Solvers::Unset] {
        let mut client = LspClient::start(&folder.0, &solvers);
        for (name, broken, expected) in [
            ("syntax", "\nfn f( -> i64 { 1 }\n", "expected a name"),
            ("type", "fn f() -> i64 { true }\n", "return type"),
        ] {
            let path = folder.write(&format!("{name}.accord"), broken);
            client.open(&path, broken);
            let found = client.diagnostics(&path, 1, expected, |d| has_error(d, expected));
            if name == "syntax" {
                assert_eq!(found[0]["range"]["start"]["line"], 1, "{found:?}");
            }
            // The fix is in the buffer alone, the error still on disk.
            client.change(&path, 2, fixed);
            client.clean(&path, 2);
            client.change(&path, 3, broken);
            client.diagnostics(&path, 3, expected, |d| has_error(d, expected));
            client.change(&path, 4, fixed);
            client.clean(&path, 4);
            // The next file declares `f` too.
            client.notify(
                "textDocument/didClose",
                &json!({ "textDocument": { "uri": uri(&path) } }),
            );
            fs::remove_file(&path).expect("a file");
        }
        client.finish();
    }
}

#[test]
fn an_unsaved_edit_reaches_the_other_files() {
    let folder = Folder::new("unsaved");
    let caller = "fn call_it() -> i64 { twice(n: 1) }\n";
    let saved = "fn twice(n: i64) -> i64 { n }\n";
    let unsaved = "fn twice(n: Text) -> i64 { length(n) }\n";
    let wrong = "a `Text` is needed here";
    let a = folder.write("a.accord", caller);
    let b = folder.write("b.accord", saved);
    let mut client = LspClient::start(&folder.0, &Solvers::Missing);

    // `b` changes before `a` is opened.
    client.open(&b, saved);
    client.clean(&b, 1);
    client.change(&b, 2, unsaved);
    client.open(&a, caller);
    client.diagnostics(&a, 1, wrong, |d| has_error(d, wrong));
    // And while it is open, which leaves `a` at its version.
    client.change(&b, 3, saved);
    client.clean(&a, 1);
    client.change(&b, 4, unsaved);
    client.diagnostics(&a, 1, wrong, |d| has_error(d, wrong));
    client.clean(&b, 4);

    let on_disk = fs::read_to_string(&b).expect("a file");
    assert_eq!(on_disk, saved);
    client.finish();
}

#[test]
fn a_dependency_changed_on_disk_reaches_the_open_importer() {
    let folder = Folder::new("watched");
    for package in ["app", "lib"] {
        fs::create_dir(folder.0.join(package)).expect("a folder");
    }
    let main = "import lib

fn two() -> i64
    ensures result == 2
{
    lib.one() + 1
}
";
    let one = "pub fn one() -> i64
    ensures result == 1
{
    1
}
";
    let manifest = "[package]\nname = \"app\"\n";
    let app = folder.write("app/accord.toml", manifest);
    let path = folder.write("app/main.accord", main);
    folder.write("lib/accord.toml", "[package]\nname = \"lib\"\n");
    let lib = folder.write("lib/lib.accord", one);
    let mut client = LspClient::start(&folder.0.join("app"), &Solvers::Pinned);

    // The importer's manifest doesn't list `lib` until it changes on disk.
    let unlisted = "a dependency isn't listed";
    client.open(&path, main);
    client.diagnostics(&path, 1, unlisted, |d| has_error(d, "lib"));
    folder.write(
        "app/accord.toml",
        &format!("{manifest}\n[dependencies]\nlib = {{ path = \"../lib\" }}\n"),
    );
    client.watched(&app);
    client.clean(&path, 1);

    // What was proved holds only while the dependency is what it was.
    client.save(&path, main);
    let two = at(main, "fn two", "two");
    let deadline = Instant::now() + WAIT;
    while !claims_verified(&client.hover(&path, &two)) {
        assert!(Instant::now() < deadline, "the save proved nothing");
        std::thread::sleep(Duration::from_millis(20));
    }
    folder.write("lib/lib.accord", &one.replace("result == 1", "result >= 1"));
    assert!(claims_verified(&client.hover(&path, &two)), "not told yet");
    client.watched(&lib);
    let hover = client.hover(&path, &two);
    assert!(!claims_verified(&hover), "its dependency changed: {hover}");
    client.clean(&path, 1);

    // A declaration that is gone, then back. No request asks for either.
    folder.write("lib/lib.accord", &one.replace("one", "uno"));
    client.watched(&lib);
    let gone = "`lib` has no `pub` declaration `one`";
    client.diagnostics(&path, 1, gone, |d| has_error(d, gone));
    folder.write("lib/lib.accord", one);
    client.watched(&lib);
    client.clean(&path, 1);
    client.finish();
}

#[test]
fn files_that_repeat_a_name_are_checked_alone() {
    let folder = Folder::new("alone");
    let one = "fn same() -> i64 { 1 }\n";
    let two = "fn same() -> i64 { 2 }\nfn other() -> i64 { same() }\n";
    let broken = "fn same() -> i64 { true }\n";
    let a = folder.write("a.accord", one);
    let b = folder.write("b.accord", two);
    let mut client = LspClient::start(&folder.0, &Solvers::Missing);
    let no_problem = |diagnostics: &[Value]| {
        diagnostics
            .iter()
            .all(|d| d["severity"].as_i64().is_some_and(|severity| severity > 2))
    };
    client.open(&a, one);
    client.diagnostics(&a, 1, "no errors", no_problem);
    client.open(&b, two);
    client.diagnostics(&b, 1, "no errors", no_problem);

    // Alone, but checked.
    client.change(&b, 2, broken);
    client.diagnostics(&b, 2, "a type error", |d| has_error(d, "return type"));
    client.change(&b, 3, two);
    client.diagnostics(&b, 3, "no errors", no_problem);
    client.diagnostics(&a, 1, "no errors", no_problem);
    let conflict = client
        .published
        .iter()
        .flat_map(|p| &p.diagnostics)
        .find(|d| message(d).contains("declared more than once"));
    assert_eq!(conflict, None);
    client.finish();
}

// ── Formatting ──────────────────────────────────────────────────────────

#[test]
fn formatting_does_what_the_command_does() {
    let folder = Folder::new("formatting");
    let source = "fn   f(x:i64)->i64{x}\n// 😀\nfn g()->i64{\n1\n}\n";
    let path = folder.write("a.accord", source);
    let mut client = LspClient::start(&folder.0, &Solvers::Missing);
    client.open(&path, source);
    let formatted = edited(source, &client.format(&path));
    assert_ne!(formatted, source);
    assert_eq!(formatted, command_formats(source));

    client.change(&path, 2, &formatted);
    let edits = client.format(&path);
    assert!(list(&edits).is_empty(), "formatted already: {edits}");
    client.change(&path, 3, "fn   f( -> i64 { 1 }\n");
    let edits = client.format(&path);
    assert!(list(&edits).is_empty(), "doesn't parse: {edits}");
    client.finish();
}

#[test]
fn crlf_files_keep_their_line_ends_and_positions() {
    let folder = Folder::new("crlf");
    let source = "fn   f(x:i64)->i64{x}\r\n\r\nfn g()->i64{\r\n1\r\n}\r\n";
    let path = folder.write("a.accord", source);
    let mut client = LspClient::start(&folder.0, &Solvers::Missing);
    client.open(&path, source);
    client.clean(&path, 1);
    let symbols = client.symbols(&path);
    assert_eq!(
        symbols[1]["selectionRange"],
        json!({
            "start": { "line": 2, "character": 3 },
            "end": { "line": 2, "character": 4 },
        })
    );

    let formatted = edited(source, &client.format(&path));
    assert_ne!(formatted, source);
    assert_eq!(formatted, command_formats(source));
    assert_eq!(
        formatted.matches('\n').count(),
        formatted.matches("\r\n").count(),
        "{formatted:?}"
    );

    let broken = source.replace("g()", "g(");
    client.change(&path, 2, &broken);
    let found = client.diagnostics(&path, 2, "a syntax error", |d| has_error(d, "expected"));
    let range = &found[0]["range"];
    assert_eq!(range["start"]["line"], 2, "{range}");
    // Within its line, whose end is before the `\r`.
    assert!(!slice(&broken, range).contains(['\r', '\n']), "{range}");
    client.finish();
}

// ── Navigation in real programs ─────────────────────────────────────────

#[test]
fn a_machine_program_has_an_outline() {
    let (path, text) = conformance("programs/file-counter-ui/main.accord");
    let mut client = LspClient::start(path.parent().expect("a folder"), &Solvers::Missing);
    client.open(&path, &text);
    let symbols = client.symbols(&path);
    let expect = |machine: &str, expected: &[&str]| {
        let symbol = list(&symbols)
            .into_iter()
            .find(|s| s["name"] == machine)
            .unwrap_or_else(|| panic!("no {machine}: {symbols}"));
        let mut found = Vec::new();
        for member in list(&symbol["children"]) {
            let name = member["name"].as_str().expect("a name");
            assert_eq!(slice(&text, &member["selectionRange"]), name);
            found.push(name);
        }
        for name in expected {
            assert!(found.contains(name), "no {name} in {machine}: {found:?}");
        }
    };
    // Each has an init, events, observers and invariants, in that order.
    expect(
        "Submission",
        &[
            "initial",
            "choose_file",
            "submit",
            "cancel",
            "finish_success",
            "finish_failure",
            "can_submit",
            "can_cancel",
            "is_busy",
            "is_current",
            "job_bounds",
            "loading_active",
            "idle_active",
            "empty_zero",
        ],
    );
    expect(
        "History",
        &[
            "initial_history",
            "record_saved",
            "sync",
            "select_row",
            "is_empty",
            "has_selection",
            "count_bounds",
            "empty_selection",
            "present_selection",
        ],
    );

    let machine = client.hover(&path, &at(&text, "pub machine History", "History"));
    for part in [
        "machine History",
        "intent \"Keep exactly one row selected",
        "invariant count_bounds",
    ] {
        assert!(machine.contains(part), "{part}: {machine}");
    }
    client.finish();
}

#[test]
fn a_dependency_s_names_are_found_in_every_file() {
    let (wc, text) = conformance("programs/wc/wc.accord");
    let (widths, table) = conformance("packages/wc-data/widths/widths.accord");
    let mut client = LspClient::start(wc.parent().expect("a folder"), &Solvers::Missing);
    client.open(&wc, &text);
    let used = at(&text, "w: widths.display_width(", "display_width");

    let found = client.request_at("definition", &wc, &used);
    let [definition] = list(&found)[..] else {
        panic!("one definition: {found}");
    };
    assert!(names(&definition["uri"], &widths), "{definition}");
    let declared = at(&table, "fn display_width", "display_width");
    assert_eq!(definition["range"]["start"], declared);
    assert_eq!(slice(&table, &definition["range"]), "display_width");

    // Neither file writes the name with a `(` in a comment.
    let uses = |text: &str| -> Vec<String> {
        let mut uses: Vec<String> = text
            .match_indices("display_width(")
            .map(|(offset, _)| position(text, offset).to_string())
            .collect();
        uses.sort();
        uses
    };
    let mut references = |declaration: bool| {
        let result = client.references(&wc, &used, declaration);
        let (mut here, mut there) = (Vec::new(), Vec::new());
        for reference in list(&result) {
            let start = reference["range"]["start"].to_string();
            if names(&reference["uri"], &wc) {
                here.push(start);
            } else {
                assert!(names(&reference["uri"], &widths), "{reference}");
                there.push(start);
            }
        }
        here.sort();
        there.sort();
        (here, there)
    };
    let mut there = uses(&table);
    assert!(there.len() > 10, "the declaration and its examples");
    assert_eq!(references(true), (uses(&text), there.clone()));
    let declared = declared.to_string();
    there.retain(|start| *start != declared);
    assert_eq!(references(false), (uses(&text), there));
    client.finish();
}

#[test]
fn names_are_found_across_packages() {
    let (main, text) = conformance("programs/e2-scorer/main.accord");
    let (json_file, library) = conformance("packages/e2-data/json/json.accord");
    let mut client = LspClient::start(main.parent().expect("a folder"), &Solvers::Missing);
    client.open(&main, &text);
    client.clean(&main, 1);
    let used = at(&text, "json.pretty(", "pretty");
    let found = client.request_at("definition", &main, &used);
    let [definition] = list(&found)[..] else {
        panic!("one definition: {found}");
    };
    assert!(names(&definition["uri"], &json_file), "{definition}");
    assert_eq!(
        definition["range"]["start"],
        at(&library, "pub fn pretty", "pretty")
    );
    let hover = client.hover(&main, &used);
    assert!(
        hover.contains("pub fn pretty(t: Text) -> List<Text>"),
        "{hover}"
    );

    // Its public declarations and nothing else, also while the name is still
    // missing and the buffer doesn't parse.
    let typing = text.replace("json.pretty(", "json.(");
    for (version, buffer) in [(2, &text), (3, &typing)] {
        client.change(&main, version, buffer);
        let after_dot = buffer.find("{ json.").expect("the call") + "{ json.".len();
        let place = position(buffer, after_dot);
        let result = client.request_at("completion", &main, &place);
        let items = result.get("items").unwrap_or(&result);
        let mut labels: Vec<&str> = list(items)
            .into_iter()
            .map(|item| item["label"].as_str().expect("a label"))
            .collect();
        labels.sort_unstable();
        assert_eq!(
            labels,
            [
                "Document",
                "JsonValue",
                "Node",
                "format_json",
                "parse_json",
                "pretty"
            ],
            "version {version}"
        );
    }
    client.finish();
}

#[test]
fn hover_shows_the_contract_and_claims_no_proof() {
    let folder = Folder::new("hover");
    let path = folder.write("a.accord", GOOD);
    let mut client = LspClient::start(&folder.0, &Solvers::Missing);
    client.open(&path, GOOD);
    let place = at(GOOD, "fn keep", "keep");
    let hover = client.hover(&path, &place);
    for part in [
        "pub fn keep(n: i32) -> i32",
        "intent \"The number given.\"",
        "requires n >= 0 and n < 100",
        "ensures result == n",
        "Documented.",
    ] {
        assert!(hover.contains(part), "{part}: {hover}");
    }
    assert!(!claims_verified(&hover), "never checked: {hover}");
    // Saving can't prove anything without solvers.
    client.save(&path, GOOD);
    let hover = client.hover(&path, &place);
    assert!(!claims_verified(&hover), "no solvers: {hover}");
    let changed = GOOD.replace("n < 100", "n < 99");
    client.change(&path, 2, &changed);
    let hover = client.hover(&path, &place);
    assert!(hover.contains("n < 99"), "the buffer's: {hover}");
    assert!(!claims_verified(&hover), "{hover}");
    client.finish();
}

// ── Unicode and odd positions ───────────────────────────────────────────

#[test]
fn columns_count_utf16_units() {
    let folder = Folder::new("unicode");
    let source = "fn año𝑥(año: i64) -> i64 { año }
fn pair(t: Text, n: i64) -> i64 { n }
fn use_it() -> i64 { pair(t: \"a😀b\", n: año𝑥(año: 1)) }
";
    let path = folder.write("a.accord", source);
    let mut client = LspClient::start(&folder.0, &Solvers::Missing);
    client.open(&path, source);
    client.clean(&path, 1);
    // Written out, not computed: `😀` and `𝑥` are two units each and `ñ` one.
    let range = |line: u32, start: u32, end: u32| {
        json!({
            "start": { "line": line, "character": start },
            "end": { "line": line, "character": end },
        })
    };
    // The name's first unit, the middle of `𝑥`'s pair, and the name's end.
    for character in [40, 44, 45] {
        let place = json!({ "line": 2, "character": character });
        let found = client.request_at("definition", &path, &place);
        let [definition] = list(&found)[..] else {
            panic!("one definition at {character}: {found}");
        };
        assert!(names(&definition["uri"], &path));
        assert_eq!(definition["range"], range(0, 3, 8), "at {character}");
        let hover = client.request_at("hover", &path, &place);
        assert_eq!(hover["range"], range(2, 40, 45), "at {character}");
        let text = hover["contents"]["value"].as_str().expect("Markdown");
        assert!(text.contains("fn año𝑥(año: i64) -> i64"), "{text}");
    }
    // The space before it, and inside the emoji.
    for character in [39, 32] {
        let place = json!({ "line": 2, "character": character });
        let hover = client.request_at("hover", &path, &place);
        assert!(hover.is_null(), "at {character}: {hover}");
    }
    let label = client.request_at("definition", &path, &json!({ "line": 2, "character": 46 }));
    assert_eq!(list(&label)[0]["range"], range(0, 9, 12));
    client.finish();
}

#[test]
fn positions_past_the_text_name_nothing() {
    let folder = Folder::new("positions");
    let source = "fn f() -> i64 { 1 }\n";
    let path = folder.write("a.accord", source);
    let mut client = LspClient::start(&folder.0, &Solvers::Missing);
    client.open(&path, source);
    for (line, character) in [
        (999_999, 999_999),
        (999_999, 0),
        (0, 999_999),
        (u32::MAX, u32::MAX),
    ] {
        let place = json!({ "line": line, "character": character });
        for method in ["hover", "definition"] {
            let result = client.request_at(method, &path, &place);
            assert!(result.is_null(), "{method} at {place}: {result}");
        }
        let references = client.references(&path, &place, true);
        assert!(list(&references).is_empty(), "{place}: {references}");
        client.request_at("completion", &path, &place);
    }
    // A file that was never opened, and isn't there.
    let missing = folder.0.join("missing.accord");
    let hover = client.request_at("hover", &missing, &json!({ "line": 0, "character": 0 }));
    assert!(hover.is_null(), "{hover}");

    let hover = client.hover(&path, &at(source, "fn f", "f"));
    assert!(hover.contains("fn"), "{hover}");
    client.finish();
}

// ── Proofs on save ──────────────────────────────────────────────────────

#[test]
fn saving_proves_and_editing_takes_it_back() {
    let folder = Folder::new("proofs");
    let bad = bad();
    let path = folder.write("a.accord", &bad);
    let mut client = LspClient::start(&folder.0, &Solvers::Pinned);
    let keep = at(GOOD, "fn keep", "keep");
    let bump = at(GOOD, "fn bump", "bump");
    client.open(&path, &bad);
    client.save(&path, &bad);

    let found = client.diagnostics(&path, 1, "the counterexample", |d| has_error(d, "x = 7"));
    let failure = found
        .iter()
        .find(|d| message(d).contains("x = 7"))
        .expect("the counterexample");
    assert!(!message(failure).starts_with("Outdated:"), "{failure}");
    let clause = at(&bad, "ensures result == x + 1", "ensures");
    assert_eq!(failure["range"]["start"]["line"], clause["line"]);
    let hover = client.hover(&path, &keep);
    assert!(claims_verified(&hover), "its own proof holds: {hover}");
    let hover = client.hover(&path, &bump);
    assert!(!claims_verified(&hover), "refuted: {hover}");

    // The fix isn't checked until it is saved.
    client.change(&path, 2, GOOD);
    for place in [&keep, &bump] {
        let hover = client.hover(&path, place);
        assert!(!claims_verified(&hover), "edited since: {hover}");
    }
    client.diagnostics(&path, 2, "the failure as outdated", |diagnostics| {
        diagnostics
            .iter()
            .any(|d| message(d).starts_with("Outdated:") && message(d).contains("x = 7"))
    });
    client.save(&path, GOOD);
    client.clean(&path, 2);
    for place in [&keep, &bump] {
        let hover = client.hover(&path, place);
        assert!(claims_verified(&hover), "saved and proved: {hover}");
    }

    client.change(&path, 3, &bad);
    for place in [&keep, &bump] {
        let hover = client.hover(&path, place);
        assert!(!claims_verified(&hover), "edited since: {hover}");
    }
    client.finish();
}

#[test]
fn a_replaced_solver_cannot_leave_a_verified_hover_on_the_next_save() {
    let folder = Folder::new("replacement");
    let source = "fn same(x: i32) -> i32 ensures result == x { x }\n";
    let path = folder.write("same.accord", source);
    let position = at(source, "fn same", "same");
    let real = std::env::var("ACCORD_Z3").unwrap_or_else(|_| "z3".into());
    let program = tools::solver(&folder.0, &real, false);
    let before = tools::identity(&program);
    let ledger = folder.0.join("ledger");
    let mut client = LspClient::start(
        &folder.0,
        &Solvers::ReplaceZ3 {
            program: &program,
            ledger: &ledger,
        },
    );
    let standing = |client: &mut LspClient| {
        let deadline = Instant::now() + WAIT;
        loop {
            let hover = client.hover(&path, &position);
            if hover.contains("standing: verified") || hover.contains("standing: incomplete") {
                return hover;
            }
            assert!(Instant::now() < deadline, "no current standing: {hover}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    client.open(&path, source);
    client.save(&path, source);
    assert!(claims_verified(&standing(&mut client)));
    assert!(
        ledger.join("evidence").is_dir(),
        "the first save must store evidence"
    );

    tools::solver(&folder.0, &real, true);
    assert_eq!(tools::identity(&program), before);
    let edited = format!("{source}\n");
    client.change(&path, 2, &edited);
    client.save(&path, &edited);
    let hover = standing(&mut client);
    assert!(
        !claims_verified(&hover),
        "solver no longer answers: {hover}"
    );
    client.finish();
}

/// A solver that answers `--version` and nothing else. While it runs, it
/// adds to the file `ticks` beside it.
struct SilentSolver {
    program: PathBuf,
    ticks: PathBuf,
}

/// It gives up after two minutes, so a server that leaks it doesn't for good.
const SILENT_SOLVER: &str = r#"use std::io::Write;
fn main() {
    if std::env::args().any(|arg| arg == "--version") {
        println!("Z3 version 0.0.0 - silent");
        return;
    }
    let ticks = std::env::current_exe().unwrap().with_file_name("ticks");
    let mut ticks = std::fs::OpenOptions::new().create(true).append(true).open(ticks).unwrap();
    for _ in 0..6000 {
        ticks.write_all(b".").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}
"#;

impl SilentSolver {
    /// Compiled, not a script: killing a script can leave its child running.
    fn new(folder: &Folder) -> Self {
        let source = folder.write("silent.rs", SILENT_SOLVER);
        let name = format!("silent{}", std::env::consts::EXE_SUFFIX);
        let program = folder.0.join(name);
        let compiled = Command::new("rustc")
            .arg(&source)
            .arg("-o")
            .arg(&program)
            .status()
            .expect("rustc runs");
        assert!(compiled.success());
        Self {
            program,
            ticks: folder.0.join("ticks"),
        }
    }

    fn ticked(&self) -> u64 {
        fs::metadata(&self.ticks).map_or(0, |file| file.len())
    }

    /// Waits until one has run since `before` was read.
    fn wait_for_start(&self, before: u64) {
        let deadline = Instant::now() + WAIT;
        while self.ticked() == before {
            assert!(Instant::now() < deadline, "the save started no solver");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Waits until none runs, which must be within [`PROMPT`].
    fn wait_for_stop(&self, why: &str) {
        let deadline = Instant::now() + PROMPT;
        let mut before = self.ticked();
        loop {
            std::thread::sleep(Duration::from_millis(500));
            let now = self.ticked();
            if now == before {
                return;
            }
            assert!(Instant::now() < deadline, "a solver still runs after {why}");
            before = now;
        }
    }
}

#[test]
fn an_edit_and_the_end_of_input_stop_a_running_proof() {
    let tools = Folder::new("silent-solver");
    let solver = SilentSolver::new(&tools);
    let folder = Folder::new("cancel");
    let path = folder.write("a.accord", GOOD);
    let mut client = LspClient::start(&folder.0, &Solvers::Program(&solver.program));
    client.open(&path, GOOD);
    client.clean(&path, 1);
    client.save(&path, GOOD);
    solver.wait_for_start(0);

    // The edit stops the proof of the text before it, and the server answers.
    let changed = GOOD.replace("n < 100", "n < 99");
    let asked = Instant::now();
    client.change(&path, 2, &changed);
    let hover = client.hover(&path, &at(&changed, "fn keep", "keep"));
    assert!(asked.elapsed() < PROMPT, "the proof held up a hover");
    assert!(hover.contains("n < 99"), "{hover}");
    assert!(!claims_verified(&hover), "{hover}");
    client.clean(&path, 2);
    solver.wait_for_stop("an edit");

    // The same, with the input closed right after the edit.
    let before = solver.ticked();
    client.save(&path, &changed);
    solver.wait_for_start(before);
    client.change(&path, 3, GOOD);
    client.close_stdin();
    assert_eq!(client.exit().code(), Some(0));
    solver.wait_for_stop("the server's end");

    // Nothing came of either proof, and no version came back.
    let versions: Vec<_> = client.published.iter().map(|p| p.version).collect();
    assert!(versions.is_sorted(), "{versions:?}");
    for published in &client.published {
        let diagnostics = &published.diagnostics;
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }
}
