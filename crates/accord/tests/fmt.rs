//! `accord fmt`: the command's contract, that formatting is idempotent and
//! keeps every comment and token, and that it leaves the definition hashes as
//! they are.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, SystemTime};

use accord::format::{FormatError, format_source};
use serde_json::Value;

/// A temporary folder, removed when dropped.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("accord-fmt-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("a temporary folder");
        Self(dir)
    }

    /// Writes `content` to `name`, whose folders it makes.
    fn write(&self, name: &str, content: &str) -> PathBuf {
        let path = name
            .split('/')
            .fold(self.0.clone(), |dir, part| dir.join(part));
        fs::create_dir_all(path.parent().expect("a parent")).expect("a folder");
        fs::write(&path, content).expect("a writable file");
        path
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn accord<A: AsRef<std::ffi::OsStr>>(args: &[A]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_accord"))
        .args(args)
        .output()
        .expect("the accord binary runs")
}

/// `accord fmt` with `flags`, on `paths`.
fn fmt(flags: &[&str], paths: &[&Path]) -> Output {
    let mut args = vec![std::ffi::OsStr::new("fmt")];
    args.extend(flags.iter().map(std::ffi::OsStr::new));
    args.extend(paths.iter().map(|path| path.as_os_str()));
    accord(&args)
}

/// `accord fmt -` with `flags`, on `input`.
fn fmt_stdin(flags: &[&str], input: &[u8]) -> Output {
    let mut running = Command::new(env!("CARGO_BIN_EXE_accord"))
        .args(["fmt", "-"])
        .args(flags)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the accord binary runs");
    let mut stdin = running.stdin.take().expect("a pipe");
    stdin.write_all(input).expect("stdin is read");
    drop(stdin);
    running.wait_with_output().expect("the command ends")
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).expect("UTF-8")
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).expect("UTF-8")
}

/// Asserts the exit code and the paths on stdout, one per line and in order.
#[track_caller]
fn assert_ended(output: &Output, code: i32, paths: &[&Path]) {
    let expected: String = paths
        .iter()
        .map(|path| format!("{}\n", path.display()))
        .collect();
    assert_eq!(
        (output.status.code(), stdout(output)),
        (Some(code), expected),
        "{}",
        stderr(output)
    );
}

fn formatted(source: &str) -> String {
    match format_source(source) {
        Ok(formatted) => formatted,
        Err(error) => panic!("{}\n{source}", reason(&error)),
    }
}

fn reason(error: &FormatError) -> String {
    match error {
        FormatError::Parse(diagnostic) => {
            format!("doesn't parse: {}: {}", diagnostic.line, diagnostic.message)
        }
        FormatError::Fault(message) => format!("compiler fault: {message}"),
    }
}

const UGLY: &str = "fn  larger( a:i32,b : i32 )->i32\n ensures result>=a\n{ if a>b {a} else {b}}\n";
const BROKEN: &str = "fn broken( -> i32 {\n";

/// An hour ago, which a write would change.
fn age(path: &Path) -> SystemTime {
    let old = SystemTime::now() - Duration::from_secs(3600);
    fs::File::options()
        .write(true)
        .open(path)
        .and_then(|file| file.set_modified(old))
        .expect("a file whose time can be set");
    modified(path)
}

fn modified(path: &Path) -> SystemTime {
    fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .expect("a file with a time")
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).expect("a readable file")
}

/// The names in `folder`, which show a temporary file left behind.
fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .expect("a folder")
        .map(|entry| entry.expect("an entry").file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn a_file_is_formatted_in_place_once() {
    let folder = Folder::new("in-place");
    let file = folder.write("main.accord", UGLY);
    assert_ended(&fmt(&[], &[&file]), 0, &[&file]);
    assert_eq!(read(&file), formatted(UGLY));
    assert!(read(&file).contains("fn larger(a: i32, b: i32) -> i32\n"));
    assert_eq!(names(&folder.0), ["main.accord"]);

    let before = age(&file);
    assert_ended(&fmt(&[], &[&file]), 0, &[]);
    assert_eq!(modified(&file), before, "an unchanged file was written");
}

#[test]
fn check_lists_what_would_change_and_writes_nothing() {
    let folder = Folder::new("check");
    let file = folder.write("main.accord", UGLY);
    let before = age(&file);
    assert_ended(&fmt(&["--check"], &[&file]), 1, &[&file]);
    // The flag may follow the paths too.
    let after = accord(&[
        std::ffi::OsStr::new("fmt"),
        file.as_os_str(),
        std::ffi::OsStr::new("--check"),
    ]);
    assert_ended(&after, 1, &[&file]);
    assert_eq!((read(&file).as_str(), modified(&file)), (UGLY, before));

    folder.write("main.accord", &formatted(UGLY));
    let output = fmt(&["--check"], &[&file]);
    assert_ended(&output, 0, &[]);
    assert_eq!(stderr(&output), "");
}

#[test]
fn stdin_is_formatted_to_stdout() {
    let output = fmt_stdin(&[], UGLY.as_bytes());
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), formatted(UGLY));
    // Formatted text is written out too.
    let output = fmt_stdin(&[], formatted(UGLY).as_bytes());
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), formatted(UGLY));

    assert_ended(&fmt_stdin(&["--check"], UGLY.as_bytes()), 1, &[]);
    assert_ended(&fmt_stdin(&["--check"], formatted(UGLY).as_bytes()), 0, &[]);

    for flags in [&[][..], &["--check"]] {
        for input in [BROKEN.as_bytes(), b"\xff"] {
            let output = fmt_stdin(flags, input);
            assert_ended(&output, 4, &[]);
            assert!(stderr(&output).starts_with("-:"), "{}", stderr(&output));
        }
    }
}

#[test]
fn misuse_exits_2_with_the_usage_and_formats_nothing() {
    let folder = Folder::new("usage");
    let file = folder.write("main.accord", UGLY);
    let path = file.to_str().expect("UTF-8");
    for args in [
        &["fmt"][..],
        &["fmt", "--check"],
        &["fmt", "-", path],
        &["fmt", path, "-"],
        &["fmt", "-", "-"],
        &["fmt", "--bogus"],
        &["fmt", path, "--bogus"],
        &["fmt", "--check", path, "--check"],
    ] {
        let output = accord(args);
        assert_ended(&output, 2, &[]);
        assert!(
            stderr(&output).contains("accord fmt <file or folder>... [--check]"),
            "{args:?}: {}",
            stderr(&output)
        );
    }
    assert_eq!(read(&file), UGLY);
}

#[test]
fn folders_without_accord_files_exit_3() {
    let folder = Folder::new("empty");
    folder.write("notes.txt", "none");
    folder.write("target/built.accord", UGLY);
    for flags in [&[][..], &["--check"]] {
        let output = fmt(flags, &[&folder.0]);
        assert_ended(&output, 3, &[]);
        assert!(stderr(&output).contains("no `.accord` file"));
    }
}

#[test]
fn a_folder_is_searched_in_order_without_hidden_and_built_folders() {
    let folder = Folder::new("walk");
    let wanted =
        ["a.accord", "b/c.accord", "b/d/e.accord", "z.accord"].map(|name| folder.write(name, UGLY));
    let skipped = [
        ".hidden/a.accord",
        "b/.hidden/a.accord",
        "target/a.accord",
        "b/target/a.accord",
        "node_modules/a.accord",
        "b/other.txt",
    ]
    .map(|name| folder.write(name, UGLY));
    let wanted: Vec<&Path> = wanted.iter().map(PathBuf::as_path).collect();

    assert_ended(&fmt(&["--check"], &[&folder.0]), 1, &wanted);
    // A file given again, by itself or inside its folder, is listed once.
    let twice = fmt(&["--check"], &[&folder.0, wanted[1], &folder.0]);
    assert_ended(&twice, 1, &wanted);
    assert_ended(&fmt(&[], &[&folder.0]), 0, &wanted);
    for file in wanted {
        assert_eq!(read(file), formatted(UGLY), "{}", file.display());
    }
    for file in &skipped {
        assert_eq!(read(file), UGLY, "{}", file.display());
    }

    // What a search skips is formatted when it is named.
    assert_ended(&fmt(&[], &[&skipped[0]]), 0, &[&skipped[0]]);
    assert_eq!(read(&skipped[0]), formatted(UGLY));
}

#[test]
fn a_file_that_fails_leaves_the_others_formatted() {
    let folder = Folder::new("parse-error");
    let first = folder.write("a.accord", UGLY);
    let broken = folder.write("b.accord", BROKEN);
    let last = folder.write("c.accord", UGLY);
    let missing = folder.0.join("missing.accord");

    // 4 comes before `--check`'s 1.
    assert_ended(&fmt(&["--check"], &[&folder.0]), 4, &[&first, &last]);
    assert_eq!(read(&first), UGLY);

    let output = fmt(&[], &[&missing, &folder.0]);
    assert_ended(&output, 4, &[&first, &last]);
    let errors = stderr(&output);
    for named in [&missing, &broken] {
        assert!(errors.contains(&named.display().to_string()), "{errors}");
    }
    assert_eq!(read(&broken), BROKEN);
    for file in [&first, &last] {
        assert_eq!(read(file), formatted(UGLY));
    }
    assert_eq!(names(&folder.0), ["a.accord", "b.accord", "c.accord"]);
}

#[test]
fn line_endings_are_kept_and_the_last_line_ends() {
    let folder = Folder::new("endings");
    let lf = formatted(UGLY);
    assert!(lf.ends_with("}\n") && !lf.ends_with("\n\n") && !lf.contains('\r'));
    let crlf = lf.replace('\n', "\r\n");
    for (name, source, expected) in [
        ("lf", UGLY.to_string(), &lf),
        ("crlf", UGLY.replace('\n', "\r\n"), &crlf),
        ("lf-unended", UGLY.trim_end().to_string(), &lf),
        ("crlf-unended", UGLY.trim_end().replace('\n', "\r\n"), &crlf),
    ] {
        let file = folder.write(&format!("{name}.accord"), &source);
        assert_ended(&fmt(&[], &[&file]), 0, &[&file]);
        assert_eq!(&read(&file), expected, "{name}");
        assert_ended(&fmt(&["--check"], &[&file]), 0, &[]);
    }
}

#[test]
fn a_read_only_file_is_refused() {
    let folder = Folder::new("read-only");
    let file = folder.write("main.accord", UGLY);
    let writable = fs::metadata(&file).expect("a file").permissions();
    let mut read_only = writable.clone();
    read_only.set_readonly(true);
    fs::set_permissions(&file, read_only).expect("permissions");

    let output = fmt(&[], &[&file]);
    let (kept, left) = (read(&file), names(&folder.0));
    fs::set_permissions(&file, writable).expect("permissions");
    assert_ended(&output, 4, &[]);
    assert!(stderr(&output).contains("read-only"), "{}", stderr(&output));
    assert_eq!((kept.as_str(), left), (UGLY, vec!["main.accord".into()]));
}

#[cfg(unix)]
#[test]
fn a_formatted_file_keeps_its_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let folder = Folder::new("mode");
    for mode in [0o755, 0o640] {
        let file = folder.write("main.accord", UGLY);
        fs::set_permissions(&file, fs::Permissions::from_mode(mode)).expect("permissions");
        assert_ended(&fmt(&[], &[&file]), 0, &[&file]);
        let kept = fs::metadata(&file).expect("a file").permissions().mode();
        assert_eq!(kept & 0o777, mode);
    }
}

#[cfg(unix)]
use std::os::unix::fs::symlink;
#[cfg(windows)]
use std::os::windows::fs::symlink_file as symlink;

#[test]
fn a_symlink_stays_one_and_its_target_is_formatted() {
    let folder = Folder::new("symlink");
    let target = folder.write("real/main.accord", UGLY);
    let link = folder
        .write("links/unused", "")
        .with_file_name("main.accord");
    if let Err(error) = symlink(Path::new("..").join("real").join("main.accord"), &link) {
        // Windows gives the right to make one only in developer mode.
        if cfg!(unix) {
            panic!("{error}");
        }
        eprintln!("skipped: no symlink can be made: {error}");
        return;
    }
    // A search leaves it alone.
    let searched = fmt(&[], &[link.parent().expect("a folder")]);
    assert_ended(&searched, 3, &[]);

    assert_ended(&fmt(&[], &[&link]), 0, &[&link]);
    let kind = fs::symlink_metadata(&link).expect("a link").file_type();
    assert!(kind.is_symlink());
    assert_eq!(read(&target), formatted(UGLY));
    assert_eq!(names(&folder.0.join("links")), ["main.accord", "unused"]);
    assert_eq!(names(&folder.0.join("real")), ["main.accord"]);
}

/// The tokens and comments of `source`, each with where it starts and ends:
/// a reader of its own, so that it can't share a mistake with the formatter.
fn pieces(source: &str) -> Vec<(usize, usize)> {
    let mut pieces = Vec::new();
    let mut at = 0;
    while let Some(first) = source[at..].chars().next() {
        let rest = &source[at..];
        let word = |c: char| c.is_alphanumeric() || c == '_';
        let len = if first.is_whitespace() {
            at += first.len_utf8();
            continue;
        } else if rest.starts_with("//") {
            rest.lines().next().expect("a line").trim_end().len()
        } else if first == '"' {
            let mut escaped = false;
            let end = rest[1..].find(|c| {
                let ends = c == '"' && !escaped;
                escaped = c == '\\' && !escaped;
                ends
            });
            end.expect("a closed string") + 2
        } else if word(first) {
            rest.find(|c| !word(c)).unwrap_or(rest.len())
        } else if ["->", "=>", "==", "!=", "<=", ">="]
            .iter()
            .any(|symbol| rest.starts_with(symbol))
        {
            2
        } else {
            first.len_utf8()
        };
        pieces.push((at, at + len));
        at += len;
    }
    pieces
}

/// The comments of `source`, and its tokens but for the commas, which a
/// layout adds and removes at the end of a list.
fn content(source: &str) -> (Vec<&str>, Vec<&str>) {
    pieces(source)
        .into_iter()
        .map(|(start, end)| &source[start..end])
        .filter(|piece| *piece != ",")
        .partition(|piece| piece.starts_with("//"))
}

/// What is wrong with how `source` is formatted, if anything is.
fn problem(source: &str) -> Option<String> {
    let first = match format_source(source) {
        Ok(first) => first,
        Err(error) => return Some(reason(&error)),
    };
    let ((comments, tokens), (kept_comments, kept_tokens)) = (content(source), content(&first));
    if comments != kept_comments {
        return Some(format!("comments {comments:?} became {kept_comments:?}"));
    }
    if tokens != kept_tokens {
        return Some(format!("tokens {tokens:?} became {kept_tokens:?}"));
    }
    match format_source(&first) {
        Ok(second) if second == first => None,
        Ok(second) => Some(format!("not idempotent; once:\n{first}\ntwice:\n{second}")),
        Err(error) => Some(format!("its output {}:\n{first}", reason(&error))),
    }
}

#[track_caller]
fn assert_none(tried: usize, problems: &[String]) {
    assert!(
        problems.is_empty(),
        "{} of {tried} went wrong, such as:\n{}",
        problems.len(),
        problems[..problems.len().min(3)].join("\n---\n")
    );
}

/// Where a comment goes in the gap between two tokens.
#[derive(Clone, Copy, Debug)]
enum Place {
    /// On the line of the token before the gap.
    Trailing,
    /// On its own line, before the token after the gap.
    OwnLine,
}

/// `source` with `// c{k}` in each gap `k` that `chosen` takes: gap 0 is
/// before the first token, and the last is after the last.
fn commented(source: &str, place: Place, chosen: impl Fn(usize) -> bool) -> String {
    let tokens: Vec<(usize, usize)> = pieces(source)
        .into_iter()
        .filter(|(start, _)| !source[*start..].starts_with("//"))
        .collect();
    let (mut out, mut copied) = (String::new(), 0);
    for gap in (0..=tokens.len()).filter(|gap| chosen(*gap)) {
        let before = gap.checked_sub(1).map_or(0, |token| tokens[token].1);
        let after = tokens.get(gap).map_or(source.len(), |token| token.0);
        let at = match place {
            Place::Trailing => before,
            Place::OwnLine => after,
        };
        out.push_str(&source[copied..at]);
        out.push_str(&match place {
            Place::Trailing => format!(" // c{gap}\n"),
            Place::OwnLine => format!("\n// c{gap}\n"),
        });
        copied = at;
    }
    out + &source[copied..]
}

/// Puts a comment in each gap of `source`, one at a time and then all at
/// once, and checks how each result is formatted.
#[track_caller]
fn comments_survive_everywhere(source: &str) {
    assert_eq!(problem(source), None);
    let gaps = content_tokens(source) + 1;
    let (mut tried, mut problems) = (0, Vec::new());
    let mut check = |name: String, source: String, expected: usize| {
        let inserted = content(&source)
            .0
            .iter()
            .filter(|comment| comment.starts_with("// c"))
            .count();
        assert_eq!(inserted, expected, "{name}");
        tried += 1;
        problems.extend(problem(&source).map(|problem| format!("{name}: {problem}")));
    };
    for place in [Place::Trailing, Place::OwnLine] {
        for only in 0..gaps {
            let source = commented(source, place, |gap| gap == only);
            check(format!("{place:?} at gap {only}"), source, 1);
        }
        let source = commented(source, place, |_| true);
        check(format!("{place:?} at every gap"), source, gaps);
    }
    assert_none(tried, &problems);
}

fn content_tokens(source: &str) -> usize {
    pieces(source)
        .iter()
        .filter(|(start, _)| !source[*start..].starts_with("//"))
        .count()
}

#[test]
fn comments_survive_in_a_contract_and_a_decision_table() {
    comments_survive_everywhere(
        "/// How it ended.
pub enum Outcome { Passed, Failed, Late(by: i64) }

pub fn outcome(late: Bool, code: i32, by: i64) -> Outcome
    intent \"Late // whatever the code.\"
    requires by >= 0 and (code == 0 or code != -1)
    ensures late implies result == Late(by: by)
    ensures not late and code == 0 implies result == Passed
decide {
    | late => Late(by: by)
    | code == 0 => Passed
    | otherwise => Failed
}

example outcome(late: false, code: 0, by: 1) == Passed
",
    );
}

#[test]
fn comments_survive_in_a_machine() {
    comments_survive_everywhere(
        "enum Light { Off, On }

machine Switch {
    state {
        light: Light,
        presses: i32,
    }

    init start() {
        next { light: Off, presses: 0 }
    }

    event press(by: i32)
        requires presses < 100 and by == 1
    {
        let more = presses + by
        if light == Off {
            next { light: On, presses: more }
        } else {
            next { light: Off, presses: more }
        }
    }

    invariant pressed: presses >= 0 and presses <= 100
}

example Switch
    start()
    press(by: 1)
    gives light == On and presses == 1
",
    );
}

#[test]
fn comments_survive_in_a_fold() {
    comments_survive_everywhere(
        "runtime type Items

runtime fn items(separator: u8, limit: i64) -> Items / { stdin }

fn names() -> i64 / { stdin, stdout }
    ensures 0 <= result
{
    let first = Tally { names: 0, stopped: false }
    match fold name in items(separator: 0, limit: 65536) from r = first: counted(r: r, name: name) until r.stopped {
        | Ended(last) => last.names
        | Interrupted(state: last, message: _) => last.names
    }
}
",
    );
}

#[test]
fn comments_survive_in_records_and_matches() {
    comments_survive_everywhere(
        "pub enum Id { Number(digits: Text), Word(text: Text) }

pub record Version {
    major: i64,
    pre: List<Id>,
}

fn lower(x: Id, y: Version) -> Bool {
    match x {
        | Number(d) => match y.pre[0] {
            | Number(e) => length(d) < length(e)
            | Word(_) => true
        }
        | Word(_) => false
    }
}

fn first() -> Version {
    Version { major: -1 + 2 * 3, pre: [Number(digits: \"1\"), Word(text: \"a\")] }
}
",
    );
}

#[test]
fn comments_survive_in_quantifiers_and_nested_ifs() {
    comments_survive_everywhere(
        "spec fn seen(xs: List<i64>, k: i64) -> Bool
    decreases length(xs) - k
{
    all i in indices(xs): xs[i] >= 0
}

fn decisions(xs: List<i64>) -> i64
    ensures (not any x in xs: x == 1) implies result == 0
{
    if length(xs) == 0 { 0 } else if xs[0] == 1 { 1 } else { count x in xs: x == 1 }
}
",
    );
}

/// Every `.accord` file under `folder`, sorted.
fn programs(folder: &str) -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let (mut found, mut pending) = (Vec::new(), vec![root.join(folder)]);
    while let Some(folder) = pending.pop() {
        for entry in fs::read_dir(&folder).expect("a folder") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|e| e == "accord") {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

/// Checks how each file of `folder` that parses is formatted, with either
/// line ending, and that at least `least` do.
#[track_caller]
fn corpus_is_stable(folder: &str, least: usize) {
    let (mut parsed, mut problems) = (0, Vec::new());
    for path in programs(folder) {
        let source = read(&path).replace("\r\n", "\n");
        let once = match format_source(&source) {
            Err(FormatError::Parse(_)) => {
                // Only a case that expects a rejection may not parse.
                let expected = source.lines().next().unwrap_or("");
                assert!(
                    expected.starts_with("// expect: error"),
                    "{} doesn't parse",
                    path.display()
                );
                continue;
            }
            once => once,
        };
        parsed += 1;
        problems.extend(problem(&source).map(|found| format!("{}: {found}", path.display())));
        if let Ok(once) = once {
            let crlf = format_source(&source.replace('\n', "\r\n"));
            if !crlf.is_ok_and(|crlf| crlf == once.replace('\n', "\r\n")) {
                problems.push(format!("{}: CRLF changes its layout", path.display()));
            }
        }
    }
    assert!(parsed >= least, "only {parsed} files parsed");
    assert_none(parsed, &problems);
}

#[test]
fn formatting_the_conformance_cases_twice_changes_nothing() {
    corpus_is_stable("conformance/cases", 300);
}

#[test]
fn formatting_the_site_examples_twice_changes_nothing() {
    corpus_is_stable("site/examples", 8);
}

/// A program of the conformance suite, with LF line endings.
fn conformance(program: &str) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../conformance");
    read(&root.join(program)).replace("\r\n", "\n")
}

/// `source` with each token and comment on its own line.
fn scattered(source: &str) -> String {
    pieces(source)
        .into_iter()
        .map(|(start, end)| format!("{}\n", &source[start..end]))
        .collect()
}

/// A receipt's definitions, each with its hash.
fn definitions(receipt: &Value) -> &[Value] {
    let definitions = receipt["definitions"].as_array().expect("definitions");
    for definition in definitions {
        assert_eq!(definition["hash"].as_str().map(str::len), Some(64));
    }
    definitions
}

/// Each definition's name and hash, and what became of its obligations, as
/// `accord check --json` gives them. Its standing isn't here: it depends on a
/// search for open cases, which can run out of time.
fn checked(file: &Path) -> Vec<Value> {
    let output = accord(&[
        std::ffi::OsStr::new("check"),
        file.as_os_str(),
        std::ffi::OsStr::new("--json"),
    ]);
    let receipt: Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("no receipt ({error}): {}", stderr(&output)));
    definitions(&receipt)
        .iter()
        .map(|definition| {
            let obligations = definition["obligations"].as_array().expect("obligations");
            let outcomes: Vec<&Value> = obligations.iter().map(|o| &o["outcome"]).collect();
            serde_json::json!({
                "name": definition["name"],
                "hash": definition["hash"],
                "outcomes": outcomes,
            })
        })
        .collect()
}

/// Checks a proved program as written, then formatted, then formatted from a
/// layout with each token on its own line: no hash and no proof may change.
#[track_caller]
fn hashes_are_stable(name: &str, program: &str) {
    let source = conformance(program);
    let folder = Folder::new(name);
    let file = folder.write("main.accord", &source);
    let before = checked(&file);
    let mut outcomes = before
        .iter()
        .flat_map(|definition| definition["outcomes"].as_array().expect("outcomes"))
        .peekable();
    assert!(outcomes.peek().is_some(), "{program} has no obligation");
    assert!(outcomes.all(|outcome| outcome == "proved"), "{before:?}");
    for layout in [&source, &scattered(&source)] {
        folder.write("main.accord", layout);
        let output = fmt(&[], &[&file]);
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        assert_eq!(read(&file), formatted(layout));
        assert_eq!(checked(&file), before, "{program}");
    }
}

#[test]
fn formatting_keeps_the_hashes_of_a_decision_table() {
    hashes_are_stable("hash-table", "cases/proof-outcome.accord");
}

#[test]
fn formatting_keeps_the_hashes_of_a_machine() {
    hashes_are_stable("hash-machine", "cases/machine.accord");
}

#[test]
fn formatting_keeps_the_hashes_of_quantifiers() {
    hashes_are_stable("hash-quantifiers", "cases/list-any-count.accord");
}

#[test]
fn formatting_keeps_the_hashes_of_cedar() {
    hashes_are_stable("hash-cedar", "programs/cedar/partial-decision.accord");
}

/// As [`hashes_are_stable`], but for the hashes alone, for a program whose
/// full check takes over half a minute in a debug build. A hash doesn't depend
/// on what is proved, so the solvers stop early. The receipt is the one
/// `accord check --json` prints.
#[track_caller]
fn hashes_alone_are_stable(program: &str) {
    let solvers = accord::Solvers::from_env()
        .expect("Z3 and cvc5 are available (see conformance/README.md)")
        .with_resource_limits(1_000, 1_000);
    let hashes = |source: &str| -> Vec<Value> {
        let report = accord::verify(source, &solvers).expect("the program checks");
        let receipt = accord::receipt::json(&report, "main.accord");
        definitions(&serde_json::from_str(&receipt).expect("JSON"))
            .iter()
            .map(|definition| serde_json::json!([definition["name"], definition["hash"]]))
            .collect()
    };
    let source = conformance(program);
    let before = hashes(&source);
    assert!(!before.is_empty(), "{program} has no definition");
    for layout in [&source, &scattered(&source)] {
        assert_eq!(hashes(&formatted(layout)), before, "{program}");
    }
}

#[test]
fn formatting_keeps_the_hashes_of_a_fold_with_until() {
    hashes_alone_are_stable("cases/fold-step.accord");
}

#[test]
fn formatting_keeps_the_hashes_of_semver() {
    hashes_alone_are_stable("programs/semver/compare.accord");
}

/// `fold-step-until.accord` is rejected by the checker, not the parser, so it
/// has no hashes: its formatted form must be rejected for the same reason.
#[test]
fn formatting_keeps_why_a_program_is_rejected() {
    let rejection = |file: &Path| {
        let output = accord(&[
            std::ffi::OsStr::new("check"),
            file.as_os_str(),
            std::ffi::OsStr::new("--json"),
        ]);
        let receipt: Value = serde_json::from_slice(&output.stdout).expect("a receipt");
        let diagnostic = &receipt["diagnostics"][0];
        assert!(diagnostic["message"].is_string(), "{receipt}");
        (
            output.status.code(),
            diagnostic["code"].clone(),
            diagnostic["message"].clone(),
        )
    };
    let source = conformance("cases/fold-step-until.accord");
    let folder = Folder::new("rejected");
    let file = folder.write("main.accord", &source);
    let before = rejection(&file);
    assert_eq!(before.0, Some(4));
    folder.write("main.accord", &formatted(&source));
    assert_eq!(rejection(&file), before);
}
