//! The server itself: it keeps the open documents, checks them on every edit
//! and proves them on a save.
//!
//! One thread reads messages, one writes them, one proves, and the main loop
//! owns every piece of state. The loop never waits for a proof: an edit
//! cancels the proofs of the text before it.
//!
//! A proof is of exact sources, and the server keeps those with it. Only
//! while they are what the editor shows is anything called `verified`; after
//! that, a failure is marked `Outdated:`.

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::{self, BufRead, BufReader, Write};
use std::ops::Range as Span;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::{Builder, JoinHandle};

use serde_json::{Value, json};

use super::index::{
    self, CompletionKind, DocSymbol, IndexedFile, LocationSpan, SymbolKind, WorkspaceIndex,
};
use super::position::{LineIndex, Position, Range};
use super::rpc::{
    self, INTERNAL_ERROR, INVALID_PARAMS, INVALID_REQUEST, METHOD_NOT_FOUND, Message,
    REQUEST_CANCELLED, RequestId, ResponseError, SERVER_NOT_INITIALIZED,
};
use super::uri::{path_to_uri, uri_to_path};
use crate::format::{FormatError, format_source};
use crate::package::{MANIFEST, STANDARD, fast_check};
use crate::syntax::tree::{SyntaxTree, parse_tree};
use crate::{
    CancelToken, Cancelled, DiagnosticCode, Inputs, Openness, Outcome, Overlay, Report, STACK,
    Solvers, Sources, Standing,
};

/// What a proof's failure begins with once the text it is about changed.
const OUTDATED: &str = "Outdated: ";

/// The standard library's source, for its hovers.
const STANDARD_FILES: [(&str, &str); 2] = [
    ("maybe.accord", include_str!("../../std/maybe.accord")),
    ("result.accord", include_str!("../../std/result.accord")),
];

// LSP numbers a `DiagnosticSeverity` and a `MessageType` alike.
const ERROR: u8 = 1;
const WARNING: u8 = 2;
const INFORMATION: u8 = 3;

type Answer = Result<Value, ResponseError>;

/// Serves the client on standard input and output, and gives the exit code:
/// 0 after `shutdown` and `exit`, or once the input ends; 1 for an `exit`
/// alone, or input that isn't the protocol.
pub fn run_stdio() -> i32 {
    run_io(BufReader::new(io::stdin()), io::stdout())
}

/// As [`run_stdio`], over any pair of streams. After `exit` the thread that
/// reads is left behind until its read returns.
pub fn run_io(reader: impl BufRead + Send + 'static, writer: impl Write + Send + 'static) -> i32 {
    // An update can replace the executable before the first document opens.
    let _ = crate::ledger::program_hash();
    match serve(reader, writer) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("accord lsp: a thread didn't start: {error}");
            1
        }
    }
}

fn serve(
    reader: impl BufRead + Send + 'static,
    writer: impl Write + Send + 'static,
) -> io::Result<i32> {
    let (events, inbox) = channel();
    let (out, outbox) = channel();
    let writing = Builder::new()
        .name("lsp-writer".to_string())
        .spawn(move || write_all(writer, &outbox))?;
    let prover = Prover::start(events.clone())?;
    Builder::new()
        .name("lsp-reader".to_string())
        .spawn(move || read_all(reader, &events))?;
    let main = Builder::new()
        .name("lsp-main".to_string())
        .stack_size(STACK)
        .spawn(move || Server::new(out, prover).run(&inbox))?;
    // The loop's end drops the last sender, which ends the writer once
    // everything before it is written.
    let code = main.join().unwrap_or(1);
    let _ = writing.join();
    Ok(code)
}

// ── Threads ─────────────────────────────────────────────────────────────

/// What the main loop waits for.
enum Event {
    Message(Message),
    /// A whole frame that isn't a message.
    Malformed(ResponseError),
    /// The input ended, or, with 1, can't be read any further.
    End(i32),
    Proved(Proved),
}

fn read_all(mut reader: impl BufRead, events: &Sender<Event>) {
    loop {
        let event = match rpc::read_message(&mut reader) {
            Ok(Some(message)) => Event::Message(message),
            Ok(None) => Event::End(0),
            Err(error) => match rpc::rejection(&error) {
                Some(rejection) => Event::Malformed(rejection.clone()),
                None if error.kind() == io::ErrorKind::UnexpectedEof => Event::End(0),
                None => {
                    eprintln!("accord lsp: the input can't be read: {error}");
                    Event::End(1)
                }
            },
        };
        let last = matches!(event, Event::End(_));
        if events.send(event).is_err() || last {
            return;
        }
    }
}

fn write_all(mut writer: impl Write, outbox: &Receiver<Message>) {
    for message in outbox {
        if let Err(error) = rpc::write_message(&mut writer, &message) {
            // The client is gone, and its end of the input closes too.
            eprintln!("accord lsp: the output can't be written: {error}");
            return;
        }
    }
}

/// A program to prove.
struct Job {
    id: u64,
    root: PathBuf,
    sources: Arc<Sources>,
    paths: BTreeMap<String, PathBuf>,
    cancel: CancelToken,
}

/// How a [`Job`] that wasn't cancelled ended.
struct Proved {
    id: u64,
    root: PathBuf,
    result: Result<Proof, Unproved>,
}

/// Why a job established nothing.
enum Unproved {
    NoSolvers(String),
    Failed(String),
}

/// The thread that proves, one program at a time.
struct Prover {
    jobs: Sender<Job>,
    thread: JoinHandle<()>,
}

impl Prover {
    fn start(events: Sender<Event>) -> io::Result<Prover> {
        let (jobs, queue) = channel::<Job>();
        let thread = Builder::new()
            .name("lsp-prover".to_string())
            .stack_size(STACK)
            .spawn(move || {
                for job in queue {
                    let Some(result) = prove(&job) else {
                        continue;
                    };
                    let (id, root) = (job.id, job.root);
                    let _ = events.send(Event::Proved(Proved { id, root, result }));
                }
            })?;
        Ok(Prover { jobs, thread })
    }

    /// Ends the thread once its job does; every job must be cancelled first.
    fn finish(self) {
        drop(self.jobs);
        let _ = self.thread.join();
    }
}

/// Proves a program, with the evidence `accord check` shares and without
/// mutants. None if it was cancelled.
fn prove(job: &Job) -> Option<Result<Proof, Unproved>> {
    if job.cancel.is_cancelled() {
        return None;
    }
    let solvers = match Solvers::from_env() {
        Ok(solvers) => solvers.with_shared_ledger(),
        Err(reason) => return Some(Err(Unproved::NoSolvers(reason))),
    };
    // Proof consumes verdicts and openness, so skip receipt-only warning queries.
    let checked = guarded(|| {
        crate::solver::cancellable(&solvers, &job.cancel, |solvers| {
            let (program, names) = crate::package::program_of(&job.sources)?;
            Ok::<_, crate::Diagnostic>(crate::evidence::report(&program, None, &names, solvers))
        })
    });
    Some(match checked {
        Ok(Err(Cancelled)) => return None,
        Ok(Ok(Ok(report))) => Ok(Proof::new(job, &report)),
        Ok(Ok(Err(rejected))) => Err(Unproved::Failed(rejected.message)),
        Err(fault) => Err(Unproved::Failed(fault)),
    })
}

/// `work`, or what to say when it panics: one program the compiler can't
/// take mustn't end the session.
fn guarded<T>(work: impl FnOnce() -> T) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(work)).map_err(|panic| {
        let why = panic
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic.downcast_ref::<&str>().copied())
            .unwrap_or("no reason given");
        format!("Accord failed, which is a bug in it: {why}")
    })
}

// ── Proofs ──────────────────────────────────────────────────────────────

/// Something to show at a line of a file.
#[derive(Clone, Debug, PartialEq)]
struct Finding {
    path: PathBuf,
    /// Counted from one; 0 is about the whole file.
    line: usize,
    severity: u8,
    code: Option<DiagnosticCode>,
    message: String,
}

impl Finding {
    fn to_json(&self, range: Range, outdated: bool) -> Value {
        let prefix = if outdated { OUTDATED } else { "" };
        let mut out = json!({
            "range": range_json(range),
            "severity": self.severity,
            "source": "accord",
            "message": format!("{prefix}{}", self.message),
        });
        if let Some(code) = self.code {
            out["code"] = code.name().into();
        }
        out
    }
}

/// What the solvers established about a program.
struct Proof {
    /// Exactly what was proved.
    sources: Arc<Sources>,
    /// The text of each file that has a path.
    texts: BTreeMap<PathBuf, String>,
    findings: Vec<Finding>,
    /// By file and by name in it.
    standings: BTreeMap<(PathBuf, String), Standing>,
}

impl Proof {
    fn new(job: &Job, report: &Report) -> Proof {
        let texts: BTreeMap<PathBuf, String> = named_files(&job.sources)
            .filter_map(|(name, text)| Some((job.paths.get(&name)?.clone(), text.to_string())))
            .collect();
        let mut findings = Vec::new();
        let mut standings = BTreeMap::new();
        for definition in &report.definitions {
            // The standard library's have no path, and nowhere to be shown.
            let Some(path) = definition.file.as_ref().and_then(|f| job.paths.get(f)) else {
                continue;
            };
            let name = definition.name.as_str();
            // An imported definition is named after its package.
            let own = name.rsplit('.').next().unwrap_or(name);
            standings.insert((path.clone(), own.to_string()), definition.standing);
            let mut add = |path: &Path, line, severity, code, message| {
                findings.push(Finding {
                    path: path.to_path_buf(),
                    line,
                    severity,
                    code: Some(code),
                    message,
                });
            };
            for verdict in report.verdicts.iter().filter(|v| v.function == name) {
                let Some((severity, code, label)) = failure(&verdict.outcome) else {
                    continue;
                };
                let detail = verdict.detail().unwrap_or_default();
                let message = format!("{label}: {}\n{detail}", verdict.clause);
                add(path, verdict.line, severity, code, message);
            }
            for example in report.examples.iter().filter(|e| e.function == name) {
                let Some(reason) = example.detail() else {
                    continue;
                };
                // The report doesn't say which file of the package it is in.
                let holds = |path: &Path| {
                    let line = example.line.checked_sub(1);
                    line.and_then(|line| texts.get(path)?.lines().nth(line))
                        .is_some_and(|line| line.contains(example.text.trim()))
                };
                let place = if holds(path) {
                    path
                } else {
                    texts.keys().find(|p| holds(p)).unwrap_or(path)
                };
                let code = DiagnosticCode::ExampleFailed;
                let message = format!("failed: {}\n{reason}", example.text);
                add(place, example.line, ERROR, code, message);
            }
            let openness = report.openness.iter().find(|o| o.function == name);
            match openness.map(|o| &o.openness) {
                Some(Openness::Open {
                    inputs,
                    results: (one, other),
                    code,
                }) => {
                    let message = format!(
                        "open: for {}, the contract of `{own}` allows both {one} and {other} (the code gives {code})",
                        values(inputs)
                    );
                    let code = DiagnosticCode::OpenCase;
                    add(path, definition.line, WARNING, code, message);
                }
                Some(Openness::Undecided { reason }) => {
                    let message = format!(
                        "undecided: whether the contract of `{own}` determines its result\n{reason}"
                    );
                    let code = DiagnosticCode::OpennessUndecided;
                    add(path, definition.line, WARNING, code, message);
                }
                // `unverified_specs` says it once for the definition.
                Some(Openness::Blocked | Openness::Determined) | None => {}
            }
            if !definition.unverified_specs.is_empty() {
                let message = format!(
                    "blocked: nothing is concluded about `{own}`, which rests on spec fn `{}`, not proved defined",
                    definition.unverified_specs.join("`, `")
                );
                let code = DiagnosticCode::UnverifiedCallee;
                add(path, definition.line, WARNING, code, message);
            }
        }
        Proof {
            sources: Arc::clone(&job.sources),
            texts,
            findings,
            standings,
        }
    }
}

/// How an outcome that isn't a proof is shown. None for a blocked one too,
/// which its definition's `unverified_specs` explains.
fn failure(outcome: &Outcome) -> Option<(u8, DiagnosticCode, &'static str)> {
    use DiagnosticCode as Code;
    Some(match outcome {
        Outcome::Proved { .. } | Outcome::Blocked => return None,
        Outcome::Refuted { .. } => (ERROR, Code::ObligationRefuted, "refuted"),
        Outcome::Undecided { .. } => (WARNING, Code::ObligationUndecided, "undecided"),
        Outcome::Unsupported { .. } => (WARNING, Code::ObligationUnsupported, "unsupported"),
        Outcome::WeakCallee { .. } => (WARNING, Code::WeakCalleeContract, "weak callee"),
        Outcome::NotInductive { unenumerated, .. } => {
            let code = if unenumerated.is_empty() {
                Code::NotInductive
            } else {
                Code::UnenumeratedParameter
            };
            (WARNING, code, "not inductive")
        }
    })
}

fn values(inputs: &Inputs) -> String {
    if inputs.is_empty() {
        return "no inputs".to_string();
    }
    let named: Vec<_> = inputs.iter().map(|(n, v)| format!("{n} = {v}")).collect();
    named.join(", ")
}

/// Every file of a program under the name diagnostics and definitions give
/// it: a root file's own, an imported one's after its package.
fn named_files(sources: &Sources) -> impl Iterator<Item = (String, &str)> {
    let packages = sources.packages.iter().enumerate();
    packages.flat_map(|(index, package)| {
        package.files.iter().map(move |(file, text)| {
            let name = if index == 0 {
                file.clone()
            } else {
                format!("{}/{file}", package.name)
            };
            (name, text.as_str())
        })
    })
}

// ── State ───────────────────────────────────────────────────────────────

/// A buffer the client has open.
struct Document {
    /// As the client spells it.
    uri: String,
    version: i64,
    text: String,
    lines: OnceCell<LineIndex>,
}

impl Document {
    fn lines(&self) -> &LineIndex {
        self.lines.get_or_init(|| LineIndex::new(&self.text))
    }

    /// This document beside the tree it has, which can be older.
    fn shown<'a>(&'a self, tree: &'a SyntaxTree) -> Shown<'a> {
        Shown {
            old: tree.root().text(),
            new: &self.text,
            lines: self.lines(),
        }
    }
}

/// A program some open document belongs to, as last checked.
struct Program {
    /// Its folder, or its only file where the folder isn't one package.
    root: PathBuf,
    /// The files of its root package.
    members: BTreeSet<PathBuf>,
    /// None when it couldn't be loaded.
    sources: Option<Arc<Sources>>,
    paths: BTreeMap<String, PathBuf>,
    /// Whether its syntax, names and types check.
    checked: bool,
    findings: Vec<Finding>,
    index: WorkspaceIndex,
}

/// A [`Job`] the prover has.
struct Running {
    id: u64,
    sources: Arc<Sources>,
    cancel: CancelToken,
}

/// The diagnostics last published for a file.
#[derive(PartialEq)]
struct Published {
    uri: String,
    version: Option<i64>,
    diagnostics: Vec<Value>,
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Starting,
    Running,
    ShutDown,
}

struct Server {
    out: Sender<Message>,
    prover: Prover,
    phase: Phase,
    docs: BTreeMap<PathBuf, Document>,
    overlay: Overlay,
    programs: Vec<Program>,
    /// Each file's last text that parsed.
    trees: BTreeMap<PathBuf, Arc<SyntaxTree>>,
    standard: Vec<Arc<SyntaxTree>>,
    /// By the root of the program each is about, as `proofs` is.
    running: BTreeMap<PathBuf, Running>,
    proofs: BTreeMap<PathBuf, Proof>,
    last_job: u64,
    /// Documents to prove at the next refresh, and whether they were saved
    /// rather than opened.
    wanted: BTreeMap<PathBuf, bool>,
    published: BTreeMap<PathBuf, Published>,
    /// Whether a document changed since `programs` was checked.
    stale: bool,
    /// Whether the client was told that there are no solvers.
    warned: bool,
}

impl Server {
    fn new(out: Sender<Message>, prover: Prover) -> Server {
        let standard = STANDARD_FILES
            .iter()
            .filter_map(|(_, text)| parse_tree(text).ok().map(Arc::new))
            .collect();
        Server {
            out,
            prover,
            phase: Phase::Starting,
            docs: BTreeMap::new(),
            overlay: Overlay::new(),
            programs: Vec::new(),
            trees: BTreeMap::new(),
            standard,
            running: BTreeMap::new(),
            proofs: BTreeMap::new(),
            last_job: 0,
            wanted: BTreeMap::new(),
            published: BTreeMap::new(),
            stale: false,
            warned: false,
        }
    }

    // ── Messages ────────────────────────────────────────────────────────

    /// Answers until the session ends, and gives its exit code.
    fn run(mut self, inbox: &Receiver<Event>) -> i32 {
        let mut queue = VecDeque::new();
        let code = loop {
            // Take what has arrived, so that edits in a row are checked once
            // and a request can be cancelled before its turn.
            while let Ok(event) = inbox.try_recv() {
                self.enqueue(&mut queue, event);
            }
            let Some(event) = queue.pop_front() else {
                if self.stale {
                    self.refresh();
                } else if let Ok(event) = inbox.recv() {
                    self.enqueue(&mut queue, event);
                } else {
                    break 0;
                }
                continue;
            };
            match event {
                Event::Message(message) => {
                    if let Some(code) = self.receive(message) {
                        break code;
                    }
                }
                Event::Malformed(error) => self.respond(None, Err(error)),
                Event::End(code) => break code,
                Event::Proved(proved) => self.proved(proved),
            }
        };
        self.cancel_all();
        self.prover.finish();
        code
    }

    /// Queues an event, or drops the request it cancels.
    fn enqueue(&self, queue: &mut VecDeque<Event>, event: Event) {
        let params = match &event {
            Event::Message(Message::Notification { method, params })
                if method == "$/cancelRequest" =>
            {
                params
            }
            _ => {
                queue.push_back(event);
                return;
            }
        };
        let cancelled = params.as_ref().and_then(|p| p.get("id"));
        // One that isn't waiting has its answer already.
        let waiting = queue.iter().position(|event| match (event, cancelled) {
            (Event::Message(Message::Request { id, .. }), Some(cancelled)) => match id {
                RequestId::Int(id) => cancelled.as_i64() == Some(*id),
                RequestId::Str(id) => cancelled.as_str() == Some(id),
            },
            _ => false,
        });
        if let Some(Event::Message(Message::Request { id, .. })) =
            waiting.and_then(|at| queue.remove(at))
        {
            let error = ResponseError::new(REQUEST_CANCELLED, "the request was cancelled");
            self.respond(Some(id), Err(error));
        }
    }

    fn send(&self, message: Message) {
        // Fails only once the client stopped reading.
        let _ = self.out.send(message);
    }

    fn respond(&self, id: Option<RequestId>, answer: Answer) {
        let (result, error) = match answer {
            Ok(result) => (Some(result), None),
            Err(error) => (None, Some(error)),
        };
        self.send(Message::Response { id, result, error });
    }

    fn notify(&self, method: &str, params: Value) {
        self.send(Message::Notification {
            method: method.to_string(),
            params: Some(params),
        });
    }

    fn show(&self, severity: u8, message: &str) {
        let params = json!({ "type": severity, "message": message });
        self.notify("window/showMessage", params);
    }

    /// Handles a message, and gives the exit code when it ends the session.
    fn receive(&mut self, message: Message) -> Option<i32> {
        match message {
            Message::Request { id, method, params } => {
                let params = params.unwrap_or(Value::Null);
                let answer = guarded(|| self.request(&method, &params))
                    .unwrap_or_else(|fault| Err(ResponseError::new(INTERNAL_ERROR, fault)));
                self.respond(Some(id), answer);
            }
            Message::Notification { method, .. } if method == "exit" => {
                return Some(i32::from(self.phase != Phase::ShutDown));
            }
            Message::Notification { method, params } => {
                let params = params.unwrap_or(Value::Null);
                if self.phase == Phase::Running
                    && let Err(error) = self.notified(&method, &params)
                {
                    eprintln!("accord lsp: {method} was ignored: {error}");
                }
            }
            // The server asks the client nothing.
            Message::Response { .. } => {}
        }
        None
    }

    fn request(&mut self, method: &str, params: &Value) -> Answer {
        let refuse = |code, why: &str| Err(ResponseError::new(code, why));
        match (self.phase, method) {
            (Phase::Starting, "initialize") => {
                self.phase = Phase::Running;
                Ok(capabilities())
            }
            (Phase::Starting, _) => refuse(SERVER_NOT_INITIALIZED, "the server isn't initialized"),
            (Phase::ShutDown, _) => refuse(INVALID_REQUEST, "the server is shut down"),
            (Phase::Running, "initialize") => {
                refuse(INVALID_REQUEST, "the server is initialized already")
            }
            (Phase::Running, "shutdown") => {
                self.phase = Phase::ShutDown;
                self.stale = false;
                self.cancel_all();
                Ok(Value::Null)
            }
            (Phase::Running, "textDocument/formatting") => self.formatting(params),
            (Phase::Running, "textDocument/documentSymbol") => self.document_symbols(params),
            (Phase::Running, "textDocument/hover") => self.hover(params),
            (Phase::Running, "textDocument/definition") => self.definition(params),
            (Phase::Running, "textDocument/references") => self.references(params),
            (Phase::Running, "textDocument/completion") => self.completion(params),
            (Phase::Running, _) => refuse(METHOD_NOT_FOUND, &format!("`{method}` isn't supported")),
        }
    }

    fn notified(&mut self, method: &str, params: &Value) -> Result<(), ResponseError> {
        match method {
            "textDocument/didOpen" => {
                let document = field(params, "textDocument")?;
                let (uri, content) = (text(document, "uri")?, text(document, "text")?);
                let version = version(document)?;
                if let Some(path) = uri_to_path(uri) {
                    self.set(path.clone(), uri, version, content);
                    self.wanted.entry(path).or_insert(false);
                }
            }
            "textDocument/didChange" => {
                let document = field(params, "textDocument")?;
                let (uri, version) = (text(document, "uri")?, version(document)?);
                let changes = field(params, "contentChanges")?.as_array();
                let changes = changes.ok_or_else(|| invalid("contentChanges"))?;
                // The server asked for whole texts, the last of which is the
                // document's.
                if changes.iter().any(|change| change.get("range").is_some()) {
                    return Err(invalid("contentChanges"));
                }
                let Some(last) = changes.last() else {
                    return Ok(());
                };
                let content = text(last, "text")?;
                if let Some(path) = uri_to_path(uri).filter(|p| self.docs.contains_key(p)) {
                    self.set(path, uri, version, content);
                }
            }
            "textDocument/didSave" => {
                let path = document_path(params)?;
                if let Some(path) = path.filter(|p| self.docs.contains_key(p)) {
                    self.wanted.insert(path, true);
                    self.stale = true;
                }
            }
            "textDocument/didClose" => {
                if let Some(path) = document_path(params)? {
                    self.close(&path);
                }
            }
            "workspace/didChangeWatchedFiles" => {
                let changes = field(params, "changes")?.as_array();
                for change in changes.ok_or_else(|| invalid("changes"))? {
                    let path = uri_to_path(text(change, "uri")?);
                    // Every open program is loaded again: the paths of one
                    // don't tell whether it needs a file that was missing.
                    // What was proved of other sources is then outdated.
                    self.stale |= path.is_some_and(|path| {
                        is_accord(&path) || path.file_name().is_some_and(|name| name == MANIFEST)
                    });
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn set(&mut self, path: PathBuf, uri: &str, version: i64, text: &str) {
        self.overlay.insert(path.clone(), text);
        let document = Document {
            uri: uri.to_string(),
            version,
            text: text.to_string(),
            lines: OnceCell::new(),
        };
        self.docs.insert(path, document);
        self.stale = true;
    }

    fn close(&mut self, path: &Path) {
        self.docs.remove(path);
        self.overlay.remove(path);
        self.wanted.remove(path);
        self.stale = true;
        // Under the client's URI, which goes with the document.
        if let Some(published) = self.published.remove(path) {
            self.publish_one(&published.uri, None, &[]);
        }
    }

    // ── Checks ──────────────────────────────────────────────────────────

    /// Checks every open program again, cancels the proofs of a text that is
    /// gone, starts those that are wanted and publishes what changed.
    fn refresh(&mut self) {
        if !self.stale {
            return;
        }
        self.stale = false;
        let open: Vec<PathBuf> = self
            .docs
            .keys()
            .filter(|path| is_accord(path))
            .cloned()
            .collect();
        let mut programs: Vec<Program> = Vec::new();
        for path in &open {
            if !programs.iter().any(|p| p.members.contains(path)) {
                programs.push(self.check(path));
            }
        }
        let used: BTreeSet<&PathBuf> = programs
            .iter()
            .flat_map(|p| p.paths.values())
            .chain(&open)
            .collect();
        self.trees.retain(|path, _| used.contains(path));
        self.proofs
            .retain(|root, _| programs.iter().any(|p| p.root == *root));
        self.running.retain(|root, job| {
            let current = programs
                .iter()
                .any(|p| p.root == *root && p.sources.as_ref() == Some(&job.sources));
            if !current {
                job.cancel.cancel();
            }
            current
        });
        self.programs = programs;
        self.start_proofs();
        self.publish();
    }

    /// Loads and checks the program of an open file, without a solver.
    fn check(&mut self, path: &Path) -> Program {
        let folder = path.parent().unwrap_or(path).to_path_buf();
        let mut program = Program {
            root: folder,
            members: BTreeSet::from([path.to_path_buf()]),
            sources: None,
            paths: BTreeMap::new(),
            checked: false,
            findings: Vec::new(),
            index: WorkspaceIndex::new(),
        };
        match guarded(|| fast_check(path, &self.overlay)) {
            Err(fault) => program.findings.push(Finding {
                path: path.to_path_buf(),
                line: 0,
                severity: ERROR,
                code: None,
                message: fault,
            }),
            Ok(fast) => {
                program.checked = fast.diagnostic().is_none();
                if let Some(rejected) = fast.diagnostic() {
                    let named = rejected.file.as_ref().and_then(|f| fast.paths.get(f));
                    program.findings.push(Finding {
                        path: named.map_or(path, PathBuf::as_path).to_path_buf(),
                        line: rejected.line,
                        severity: ERROR,
                        code: Some(rejected.code),
                        message: rejected.message.clone(),
                    });
                }
                if let Some(note) = fast.fallback_note {
                    program.root = path.to_path_buf();
                    program.findings.push(Finding {
                        path: path.to_path_buf(),
                        line: 1,
                        severity: INFORMATION,
                        code: None,
                        message: note,
                    });
                }
                program.paths = fast.paths;
                program.sources = fast.sources.map(Arc::new);
            }
        }
        let root = program.sources.iter().filter_map(|s| s.packages.first());
        let files = root.flat_map(|package| &package.files);
        let paths = files.filter_map(|(name, _)| program.paths.get(name).cloned());
        program.members.extend(paths);
        program.index = self.index(path, &program);
        program
    }

    fn index(&mut self, path: &Path, program: &Program) -> WorkspaceIndex {
        let mut index = WorkspaceIndex::new();
        let Some(sources) = &program.sources else {
            // Without its program, the file still has its own names.
            let text = self.docs.get(path).map(|d| d.text.clone());
            let tree = text.and_then(|text| self.tree(path, &text));
            let file = tree.map(|tree| IndexedFile {
                path: Some(path.to_path_buf()),
                tree,
            });
            index.add_package("", file.into_iter().collect());
            return index;
        };
        let mut named = named_files(sources);
        for package in &sources.packages {
            let mut files = Vec::new();
            for (name, text) in named.by_ref().take(package.files.len()) {
                if let Some(path) = program.paths.get(&name)
                    && let Some(tree) = self.tree(path, text)
                {
                    let path = Some(path.clone());
                    files.push(IndexedFile { path, tree });
                }
            }
            index.add_package(package.name.clone(), files);
        }
        // Only where it is imported: its variants can be written bare.
        if named_files(sources).any(|(_, text)| imports_standard(text)) {
            let files = self.standard.iter().map(|tree| IndexedFile {
                path: None,
                tree: Arc::clone(tree),
            });
            index.add_package(STANDARD, files.collect());
        }
        index
    }

    /// The tree of a file's text, or of its last text that parsed.
    fn tree(&mut self, path: &Path, text: &str) -> Option<Arc<SyntaxTree>> {
        let last = self.trees.get(path);
        if last.is_none_or(|tree| tree.root().text() != text)
            && let Ok(Ok(tree)) = guarded(|| parse_tree(text))
        {
            self.trees.insert(path.to_path_buf(), Arc::new(tree));
        }
        self.trees.get(path).cloned()
    }

    // ── Proofs ──────────────────────────────────────────────────────────

    fn start_proofs(&mut self) {
        for (path, saved) in std::mem::take(&mut self.wanted) {
            for program in &self.programs {
                // A save is news to every program that has the file.
                let concerned = program.members.contains(&path)
                    || (saved && program.paths.values().any(|p| *p == path));
                // What still runs is about these sources.
                let known = self.running.contains_key(&program.root)
                    || (!saved && self.current_proof(program).is_some());
                let Some(sources) = program.sources.as_ref().filter(|_| program.checked) else {
                    continue;
                };
                if !concerned || known {
                    continue;
                }
                self.last_job += 1;
                let running = Running {
                    id: self.last_job,
                    sources: Arc::clone(sources),
                    cancel: CancelToken::new(),
                };
                let job = Job {
                    id: running.id,
                    root: program.root.clone(),
                    sources: Arc::clone(sources),
                    paths: program.paths.clone(),
                    cancel: running.cancel.clone(),
                };
                if self.prover.jobs.send(job).is_ok() {
                    self.running.insert(program.root.clone(), running);
                }
            }
        }
    }

    /// The proof of a program as it is now.
    fn current_proof(&self, program: &Program) -> Option<&Proof> {
        let proof = self.proofs.get(&program.root)?;
        (program.sources.as_ref() == Some(&proof.sources)).then_some(proof)
    }

    fn proved(&mut self, proved: Proved) {
        // An edit that came first cancels this one.
        self.refresh();
        if self.running.get(&proved.root).map(|job| job.id) != Some(proved.id) {
            return;
        }
        self.running.remove(&proved.root);
        match proved.result {
            Ok(proof) => {
                self.proofs.insert(proved.root, proof);
                self.publish();
            }
            Err(Unproved::NoSolvers(reason)) => {
                if !std::mem::replace(&mut self.warned, true) {
                    self.show(WARNING, &format!("Accord can't prove anything: {reason}"));
                }
            }
            Err(Unproved::Failed(reason)) => {
                self.show(ERROR, &format!("The proofs didn't finish: {reason}"));
            }
        }
    }

    fn cancel_all(&mut self) {
        for job in std::mem::take(&mut self.running).into_values() {
            job.cancel.cancel();
        }
    }

    // ── Diagnostics ─────────────────────────────────────────────────────

    /// Publishes each file's diagnostics that differ from the last ones.
    fn publish(&mut self) {
        // A file that had some is published again even if it has none now.
        let known = self.docs.keys().chain(self.published.keys());
        let mut found: BTreeMap<PathBuf, Vec<Value>> =
            known.map(|path| (path.clone(), Vec::new())).collect();
        for (path, diagnostic) in self.diagnostics() {
            let all = found.entry(path).or_default();
            // Two programs can share a file.
            if !all.contains(&diagnostic) {
                all.push(diagnostic);
            }
        }
        for (path, diagnostics) in found {
            let document = self.docs.get(&path);
            let next = Published {
                uri: document.map_or_else(|| path_to_uri(&path), |d| d.uri.clone()),
                version: document.map(|d| d.version),
                diagnostics,
            };
            if self.published.get(&path) == Some(&next) {
                continue;
            }
            self.publish_one(&next.uri, next.version, &next.diagnostics);
            if document.is_none() && next.diagnostics.is_empty() {
                self.published.remove(&path);
            } else {
                self.published.insert(path, next);
            }
        }
    }

    fn diagnostics(&self) -> Vec<(PathBuf, Value)> {
        let mut out = Vec::new();
        for program in &self.programs {
            for finding in &program.findings {
                let path = &finding.path;
                let lines = match self.text_of(program, path) {
                    Some(text) => LineIndex::new(text),
                    // A manifest, or a file of a program that didn't load.
                    None => LineIndex::new(&std::fs::read_to_string(path).unwrap_or_default()),
                };
                let range = lines.line_trimmed_range(finding.line);
                out.push((path.clone(), finding.to_json(range, false)));
            }
            let Some(proof) = self.proofs.get(&program.root) else {
                continue;
            };
            let outdated = self.current_proof(program).is_none();
            for finding in &proof.findings {
                let path = &finding.path;
                // A file's own program speaks for it.
                let owns = |p: &Program| p.members.contains(path);
                if !owns(program) && self.programs.iter().any(owns) {
                    continue;
                }
                let Some(text) = self.text_of(program, path) else {
                    continue;
                };
                let proved = proof.texts.get(path).map_or("", String::as_str);
                let line = moved_line(proved, text, finding.line);
                let range = LineIndex::new(text).line_trimmed_range(line);
                out.push((path.clone(), finding.to_json(range, outdated)));
            }
        }
        out
    }

    fn publish_one(&self, uri: &str, version: Option<i64>, diagnostics: &[Value]) {
        let mut params = json!({ "uri": uri, "diagnostics": diagnostics });
        if let Some(version) = version {
            params["version"] = version.into();
        }
        self.notify("textDocument/publishDiagnostics", params);
    }

    /// The text of one of a program's source files as last loaded.
    fn text_of<'a>(&'a self, program: &'a Program, path: &Path) -> Option<&'a str> {
        if let Some(document) = self.docs.get(path) {
            return Some(&document.text);
        }
        named_files(program.sources.as_deref()?)
            .find(|(name, _)| program.paths.get(name).is_some_and(|p| p == path))
            .map(|(_, text)| text)
    }

    // ── Requests ────────────────────────────────────────────────────────

    /// The document a request is about; None for one that isn't open.
    fn asked(&self, params: &Value) -> Result<Option<(PathBuf, &Document)>, ResponseError> {
        let path = document_path(params)?;
        Ok(path.and_then(|path| {
            let document = self.docs.get(&path)?;
            Some((path, document))
        }))
    }

    /// The open program a document belongs to.
    fn program_of(&self, path: &Path) -> Option<&Program> {
        self.programs.iter().find(|p| p.members.contains(path))
    }

    /// The place a request names in the tree of an open document's program.
    /// None when it isn't in the text, or is in a part the tree doesn't have.
    fn place(&self, params: &Value) -> Result<Option<Place<'_>>, ResponseError> {
        let position = position(params)?;
        let asked = self.asked(params)?;
        Ok(asked.and_then(|(path, document)| {
            let offset = document.lines().utf16_to_byte(position);
            if document.lines().byte_to_utf16(offset).line != position.line {
                return None;
            }
            let shown = document.shown(self.trees.get(&path)?);
            let offset = shown.offset(offset)?;
            Some(Place {
                program: self.program_of(&path)?,
                path,
                offset,
                shown,
            })
        }))
    }

    fn formatting(&self, params: &Value) -> Answer {
        let Some((_, document)) = self.asked(params)? else {
            return Ok(Value::Null);
        };
        let formatted = match format_source(&document.text) {
            Ok(formatted) => formatted,
            Err(FormatError::Parse(_)) => return Ok(Value::Null),
            Err(fault) => return Err(ResponseError::new(INTERNAL_ERROR, fault.to_string())),
        };
        let edit = line_edit(&document.text, &formatted).map(|(old, new)| {
            json!({
                "range": range_json(document.lines().range_to_lsp(old.start, old.end)),
                "newText": &formatted[new],
            })
        });
        Ok(edit.into_iter().collect())
    }

    fn document_symbols(&mut self, params: &Value) -> Answer {
        self.refresh();
        let Some((path, document)) = self.asked(params)? else {
            return Ok(Value::Null);
        };
        Ok(self.trees.get(&path).map_or_else(
            || json!([]),
            |tree| document.shown(tree).symbols(&index::document_symbols(tree)),
        ))
    }

    fn hover(&mut self, params: &Value) -> Answer {
        self.refresh();
        let Some(place) = self.place(params)? else {
            return Ok(Value::Null);
        };
        let standing = self
            .standing(&place)
            .map(|standing| format!("standing: {standing}"));
        let hover = index::hover(
            &place.program.index,
            &place.path,
            place.offset,
            standing.as_deref(),
        );
        Ok(hover.map_or(Value::Null, |hover| {
            let mut out = json!({
                "contents": { "kind": "markdown", "value": hover.contents },
            });
            if let Some(range) = place.shown.range(&hover.range) {
                out["range"] = range_json(range);
            }
            out
        }))
    }

    /// What is known of the proof of the definition a place names; None when
    /// it names none, or one that was never checked.
    fn standing(&self, place: &Place) -> Option<&'static str> {
        let LocationSpan { path, range } =
            index::definition(&place.program.index, &place.path, place.offset)?;
        let proof = self.proofs.get(&place.program.root)?;
        // A local or a field can share a definition's name.
        let symbols = index::document_symbols(self.trees.get(&path)?);
        let symbol = symbols.into_iter().find(|s| s.selection_range == range)?;
        let standing = proof.standings.get(&(path, symbol.name))?;
        Some(if self.current_proof(place.program).is_some() {
            standing.name()
        } else {
            "edited since the last check"
        })
    }

    fn definition(&mut self, params: &Value) -> Answer {
        self.refresh();
        let Some(place) = self.place(params)? else {
            return Ok(Value::Null);
        };
        let found = index::definition(&place.program.index, &place.path, place.offset);
        Ok(found
            .and_then(|location| self.location(&location))
            .unwrap_or(Value::Null))
    }

    fn references(&mut self, params: &Value) -> Answer {
        let declaration = field(field(params, "context")?, "includeDeclaration")?
            .as_bool()
            .ok_or_else(|| invalid("includeDeclaration"))?;
        self.refresh();
        let Some(place) = self.place(params)? else {
            return Ok(Value::Null);
        };
        let find = |program: &Program, path: &Path, offset| {
            index::references(&program.index, path, offset, declaration)
        };
        let found: Vec<LocationSpan> =
            match index::definition(&place.program.index, &place.path, place.offset) {
                // Other open programs can import the package that has it.
                Some(declared) => self
                    .programs
                    .iter()
                    .flat_map(|p| find(p, &declared.path, declared.range.start))
                    .collect(),
                None => find(place.program, &place.path, place.offset),
            };
        let mut out: Vec<Value> = Vec::new();
        for location in found.iter().filter_map(|found| self.location(found)) {
            if !out.contains(&location) {
                out.push(location);
            }
        }
        Ok(out.into())
    }

    fn completion(&mut self, params: &Value) -> Answer {
        self.refresh();
        let position = position(params)?;
        let Some((path, document)) = self.asked(params)? else {
            return Ok(Value::Null);
        };
        let Some(program) = self.program_of(&path) else {
            return Ok(Value::Null);
        };
        let offset = document.lines().utf16_to_byte(position);
        let items = index::completions(&program.index, &path, offset, &document.text);
        let items = items.into_iter().map(|item| {
            let mut out = json!({ "label": item.label, "kind": completion_kind(item.kind) });
            if let Some(detail) = item.detail {
                out["detail"] = detail.into();
            }
            out
        });
        Ok(items.collect())
    }

    /// Where a span of a file's tree is for the client; None if an edit that
    /// doesn't parse took it away.
    fn location(&self, location: &LocationSpan) -> Option<Value> {
        let tree = self.trees.get(&location.path)?;
        let (uri, range) = if let Some(document) = self.docs.get(&location.path) {
            let range = document.shown(tree).range(&location.range)?;
            (document.uri.clone(), range)
        } else {
            let lines = LineIndex::new(tree.root().text());
            let range = lines.range_to_lsp(location.range.start, location.range.end);
            (path_to_uri(&location.path), range)
        };
        Some(json!({ "uri": uri, "range": range_json(range) }))
    }
}

/// A place in an open document, for the index.
struct Place<'a> {
    program: &'a Program,
    path: PathBuf,
    /// Into the text of the document's tree.
    offset: usize,
    shown: Shown<'a>,
}

/// A document's text, `new`, beside that of its tree, `old`: the last one
/// that parsed.
struct Shown<'a> {
    old: &'a str,
    new: &'a str,
    lines: &'a LineIndex,
}

impl Shown<'_> {
    /// Where an offset into the document is in its tree; None inside an edit
    /// the tree doesn't have.
    fn offset(&self, offset: usize) -> Option<usize> {
        let old = index::old_offset(self.old, self.new, offset);
        (self.moved(old) == offset).then_some(old)
    }

    /// Where an offset into the tree is in the document.
    fn moved(&self, offset: usize) -> usize {
        index::old_offset(self.new, self.old, offset)
    }

    /// The range of a span of the tree, if its text is still there.
    fn range(&self, span: &Span<usize>) -> Option<Range> {
        let (start, end) = (self.moved(span.start), self.moved(span.end));
        let kept = self.new.get(start..end)? == self.old.get(span.clone())?;
        kept.then(|| self.lines.range_to_lsp(start, end))
    }

    fn symbols(&self, symbols: &[DocSymbol]) -> Value {
        let shown = symbols.iter().filter_map(|symbol| {
            let selection = self.range(&symbol.selection_range)?;
            let (start, end) = (self.moved(symbol.range.start), self.moved(symbol.range.end));
            Some(json!({
                "name": symbol.name,
                "kind": symbol_kind(symbol.kind),
                "range": range_json(self.lines.range_to_lsp(start, end)),
                "selectionRange": range_json(selection),
                "children": self.symbols(&symbol.children),
            }))
        });
        shown.collect()
    }
}

// ── Texts ───────────────────────────────────────────────────────────────

fn is_accord(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "accord")
}

fn imports_standard(text: &str) -> bool {
    text.lines().any(|line| {
        let mut words = line.split_whitespace();
        words.next() == Some("import") && words.next() == Some(STANDARD)
    })
}

/// Where a line of `old`, counted from one, is in `new`.
fn moved_line(old: &str, new: &str, line: usize) -> usize {
    let Some(before) = line.checked_sub(1) else {
        return 0;
    };
    let lines = old.split_inclusive('\n');
    let start: usize = lines.take(before).map(str::len).sum();
    let rest = &old[start..];
    let start = start + rest.len() - rest.trim_start().len();
    let moved = index::old_offset(new, old, start);
    let breaks = new.bytes().take(moved).filter(|byte| *byte == b'\n');
    breaks.count() + 1
}

/// The whole lines that differ: the bytes of `old` to replace, and those of
/// `new` to put there. None when the two are the same.
fn line_edit(old: &str, new: &str) -> Option<(Span<usize>, Span<usize>)> {
    if old == new {
        return None;
    }
    let pairs = old.bytes().zip(new.bytes());
    let same = pairs.take_while(|(a, b)| a == b).count();
    let start = old.as_bytes()[..same]
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |at| at + 1);
    let left = old.len().min(new.len()) - start;
    let pairs = old.bytes().rev().zip(new.bytes().rev()).take(left);
    let tail = pairs.take_while(|(a, b)| a == b).count();
    // What follows the first line end that both tails have.
    let kept = old.as_bytes()[old.len() - tail..]
        .iter()
        .position(|byte| *byte == b'\n')
        .map_or(0, |at| tail - at - 1);
    Some((start..old.len() - kept, start..new.len() - kept))
}

// ── The protocol's values ───────────────────────────────────────────────

fn capabilities() -> Value {
    json!({
        "capabilities": {
            "positionEncoding": "utf-16",
            "textDocumentSync": { "openClose": true, "change": 1, "save": true },
            "documentFormattingProvider": true,
            "documentSymbolProvider": true,
            "hoverProvider": true,
            "definitionProvider": true,
            "referencesProvider": true,
            "completionProvider": { "triggerCharacters": ["."] },
        },
        "serverInfo": { "name": "accord", "version": env!("CARGO_PKG_VERSION") },
    })
}

fn invalid(name: &str) -> ResponseError {
    ResponseError::new(INVALID_PARAMS, format!("`{name}` is missing or not valid"))
}

fn field<'v>(value: &'v Value, name: &str) -> Result<&'v Value, ResponseError> {
    value.get(name).ok_or_else(|| invalid(name))
}

fn text<'v>(value: &'v Value, name: &str) -> Result<&'v str, ResponseError> {
    field(value, name)?.as_str().ok_or_else(|| invalid(name))
}

fn version(document: &Value) -> Result<i64, ResponseError> {
    let version = field(document, "version")?;
    version.as_i64().ok_or_else(|| invalid("version"))
}

/// The path of the `textDocument` some parameters name; None if it isn't a
/// file.
fn document_path(params: &Value) -> Result<Option<PathBuf>, ResponseError> {
    Ok(uri_to_path(text(field(params, "textDocument")?, "uri")?))
}

fn position(params: &Value) -> Result<Position, ResponseError> {
    let position = field(params, "position")?;
    let number = |name| {
        let value = field(position, name)?.as_u64();
        let value = value.ok_or_else(|| invalid(name))?;
        Ok(u32::try_from(value).unwrap_or(u32::MAX))
    };
    Ok(Position {
        line: number("line")?,
        character: number("character")?,
    })
}

fn range_json(range: Range) -> Value {
    let place = |p: Position| json!({ "line": p.line, "character": p.character });
    json!({ "start": place(range.start), "end": place(range.end) })
}

/// LSP's `SymbolKind`.
fn symbol_kind(kind: SymbolKind) -> u8 {
    match kind {
        SymbolKind::Function | SymbolKind::SpecFn | SymbolKind::RuntimeFn => 12,
        SymbolKind::RuntimeType | SymbolKind::Machine => 5,
        SymbolKind::Record => 23,
        SymbolKind::Field => 8,
        SymbolKind::Enum => 10,
        SymbolKind::Variant => 22,
        SymbolKind::Init => 9,
        SymbolKind::Event => 24,
        SymbolKind::Observer => 6,
        SymbolKind::Invariant => 7,
        SymbolKind::Parameter | SymbolKind::Local => 13,
        SymbolKind::TypeParameter => 26,
    }
}

/// LSP's `CompletionItemKind`.
fn completion_kind(kind: CompletionKind) -> u8 {
    let kind = match kind {
        CompletionKind::Package => return 9,
        CompletionKind::Keyword => return 14,
        CompletionKind::Symbol(kind) => kind,
    };
    match kind {
        SymbolKind::Function | SymbolKind::SpecFn | SymbolKind::RuntimeFn => 3,
        SymbolKind::RuntimeType | SymbolKind::Machine => 7,
        SymbolKind::Record => 22,
        SymbolKind::Field => 5,
        SymbolKind::Enum => 13,
        SymbolKind::Variant => 20,
        SymbolKind::Init => 4,
        SymbolKind::Event => 23,
        SymbolKind::Observer => 2,
        SymbolKind::Invariant => 10,
        SymbolKind::Parameter | SymbolKind::Local => 6,
        SymbolKind::TypeParameter => 25,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edit_replaces_only_the_lines_that_differ() {
        for (old, new, expected) in [
            ("a\nb\nc\n", "a\nB\nc\n", Some((2..4, 2..4))),
            ("a\r\nb \r\nc\r\n", "a\r\nb\r\nc\r\n", Some((3..7, 3..6))),
            ("a\nb", "a\nb\n", Some((2..3, 2..4))),
            ("x\nx\n", "x\nx\nx\n", Some((4..4, 4..6))),
            ("a\n", "a\n", None),
            ("", "a", Some((0..0, 0..1))),
        ] {
            let edit = line_edit(old, new);
            assert_eq!(edit, expected, "{old:?} to {new:?}");
            if let Some((from, to)) = edit {
                let made = format!("{}{}{}", &old[..from.start], &new[to], &old[from.end..]);
                assert_eq!(made, new);
            }
        }
    }

    #[test]
    fn a_line_keeps_its_place_through_an_edit_elsewhere() {
        let old = "one\n  two\nthree\n";
        assert_eq!(moved_line(old, old, 2), 2);
        assert_eq!(moved_line(old, "zero\none\n  two\nthree\n", 3), 4);
        assert_eq!(moved_line(old, "one\n  two\n", 1), 1);
        assert_eq!(moved_line(old, "", 3), 1);
        assert_eq!(moved_line(old, "", 9), 1);
        assert_eq!(moved_line(old, old, 0), 0);
    }

    #[test]
    fn the_standard_library_is_all_here() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("std");
        let mut found: Vec<String> = std::fs::read_dir(folder)
            .expect("the library's folder")
            .map(|entry| entry.expect("an entry").file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| is_accord(Path::new(name)))
            .collect();
        found.sort();
        assert_eq!(found, STANDARD_FILES.map(|(name, _)| name));
        for (name, text) in STANDARD_FILES {
            assert!(parse_tree(text).is_ok(), "{name}");
        }
    }

    /// What a hover and a definition at `std.or_else` answer.
    fn ask_about_the_standard_library() -> (Value, Value) {
        let main = "../../conformance/packages/standard/main/main.accord";
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(main)
            .canonicalize()
            .expect("a conformance file");
        let source = std::fs::read_to_string(&path).expect("a readable file");
        let uri = path_to_uri(&path);
        let path = uri_to_path(&uri).expect("a path");
        let (out, _sent) = channel();
        let (events, _inbox) = channel();
        let mut server = Server::new(out, Prover::start(events).expect("a thread"));
        server.phase = Phase::Running;
        server.set(path, &uri, 1, &source);
        let offset = source.find("std.or_else").expect("a call") + "std.".len();
        let place = LineIndex::new(&source).range_to_lsp(offset, offset);
        let params = json!({
            "textDocument": { "uri": uri },
            "position": range_json(place)["start"],
        });
        let mut ask = |method| server.request(method, &params).expect("an answer");
        let answers = (ask("textDocument/hover"), ask("textDocument/definition"));
        server.prover.finish();
        answers
    }

    #[test]
    fn the_standard_library_has_hovers_and_no_place() {
        let session = Builder::new()
            .stack_size(STACK)
            .spawn(ask_about_the_standard_library);
        let (hover, definition) = session.expect("a thread").join().expect("answers");
        let shown = hover["contents"]["value"].as_str().unwrap_or_default();
        assert!(shown.contains("pub fn or_else<V: Eq>("), "{hover}");
        assert!(definition.is_null(), "{definition}");
    }

    #[test]
    fn a_waiting_request_can_be_cancelled() {
        let (out, sent) = channel();
        let (events, _inbox) = channel();
        let server = Server::new(out, Prover::start(events).expect("a thread"));
        let mut queue = VecDeque::new();
        let request = |id| {
            Event::Message(Message::Request {
                id,
                method: "textDocument/hover".to_string(),
                params: None,
            })
        };
        let cancel = |id: Value| {
            Event::Message(Message::Notification {
                method: "$/cancelRequest".to_string(),
                params: Some(json!({ "id": id })),
            })
        };
        server.enqueue(&mut queue, request(RequestId::Int(1)));
        server.enqueue(&mut queue, request(RequestId::Str("1".to_string())));
        server.enqueue(&mut queue, cancel(json!(1)));
        server.enqueue(&mut queue, cancel(json!(7)));
        assert_eq!(queue.len(), 1);
        let Ok(Message::Response { id, error, .. }) = sent.try_recv() else {
            panic!("a response");
        };
        assert_eq!(id, Some(RequestId::Int(1)));
        assert_eq!(error.map(|e| e.code), Some(REQUEST_CANCELLED));
        assert!(sent.try_recv().is_err(), "one answer");
        server.prover.finish();
    }
}
