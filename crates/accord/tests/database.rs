//! Databases, by every executor: `accord run`, the modules `accord build`
//! writes, in Node, and a native executable. Two programs run in all three,
//! `conformance/programs/db-counts`, which keeps counts of its input, and
//! [`CELLS`], which stores and reads values at their limits, breaks every
//! constraint, and opens and closes databases. What one executor stores the
//! others must read, since each may bring a SQLite of its own.
//!
//! The native executable needs clang, as in `tests/native.rs`: without one in
//! range it is left out, except in CI. Node is `ACCORD_NODE` or the one on the
//! `PATH`, 24.16 or newer.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use accord::{Solvers, Sources, build, verify};

/// How long a program may take over anything it should do at once.
const PATIENCE: Duration = Duration::from_secs(180);

/// What every program that uses a database declares.
const DECLARATIONS: &str = "
runtime type Database

enum Cell { Null, Integer(value: i64), Words(value: Text), Blob(value: Bytes) }

record Statement { sql: Text, params: List<Cell> }

enum DatabaseError { Duplicate, Constraint, Busy, Unavailable, Corrupt, Full, Mismatch, Failed }

enum OpenedDatabase { Connected(db: Database), NotOpened(error: DatabaseError) }

enum Applied { Committed(changes: i64), RolledBack(error: DatabaseError) }

enum Selected { Rows(rows: List<List<Cell>>), TooMany, QueryFailed(error: DatabaseError) }

runtime fn open_database(path: Text) -> OpenedDatabase / { files_read, files_write }
runtime fn apply(db: Database, statements: List<Statement>) -> Applied / { database_write }
runtime fn select(db: Database, query: Statement, limit: i64) -> Selected / { database_read }
";

/// `main` takes a path and what to do there, and writes what each step gave,
/// one on a line.
const CELLS: &str = r#"
enum FileSize { Regular(bytes: i64), Other, Unknown }

enum Removed { Deleted, DeleteFailed }

runtime fn write_stdout(text: Text) -> Bool / { stdout }
runtime fn file_size(path: Text) -> FileSize / { files_read }
runtime fn remove_dir(path: Text) -> Removed / { files_write }

fn main(args: List<Text>) -> i32 / { stdout, files_read, files_write, database_read, database_write }
{
    if length(args) != 2 {
        2
    } else if args[1] == "cycle" { cycles(args[0]) } else {
        match open_database(path: args[0]) {
            | NotOpened(error: e) => said("not opened: " + kind(e))
            | Connected(db)       => chosen(db: db, what: args[1])
        }
    }
}

fn chosen(db: Database, what: Text) -> i32 / { stdout, database_read, database_write }
{
    if what == "write" { write(db) }
    else if what == "read" { read(db) }
    else if what == "faults" { faults(db) }
    else if what == "queries" { queries(db) }
    else if what == "crash" { crash(db) }
    else { said("opened") }
}

fn said(text: Text) -> i32 / { stdout }
{
    if write_stdout(text: text) and write_stdout(text: "\n") { 0 } else { 1 }
}

fn digits(n: i64) -> Text
    ensures length(result) <= 20
{
    decimal(n)
}

fn kind(error: DatabaseError) -> Text
    ensures length(result) <= 11
{
    match error {
        | Duplicate   => "Duplicate"
        | Constraint  => "Constraint"
        | Busy        => "Busy"
        | Unavailable => "Unavailable"
        | Corrupt     => "Corrupt"
        | Full        => "Full"
        | Mismatch    => "Mismatch"
        | Failed      => "Failed"
    }
}

fn applied(given: Applied) -> i32 / { stdout }
{
    match given {
        | Committed(changes: n) => said("committed " + digits(n))
        | RolledBack(error: e)  => said("rolled back: " + kind(e))
    }
}

fn one(db: Database, statement: Statement) -> i32 / { stdout, database_write }
{
    applied(apply(db: db, statements: [statement]))
}

fn cell(k: i64, n: Cell, t: Cell, b: Cell) -> Statement
{
    Statement { sql: "INSERT INTO cells (k, n, t, b) VALUES (?, ?, ?, ?)", params: [Integer(value: k), n, t, b] }
}

/// Stores every kind of value, at its limits.
fn write(db: Database) -> i32 / { stdout, database_write }
{
    let table = Statement { sql: "CREATE TABLE cells (k INTEGER PRIMARY KEY, n INTEGER, t TEXT, b BLOB) STRICT", params: [] }
    applied(apply(db: db, statements: [
        table,
        cell(k: 1, n: Integer(value: 0), t: Words(value: ""), b: Blob(value: [])),
        cell(k: 2, n: Integer(value: -1), t: Words(value: "\u{E9}\u{1F600}\u{2FFFF}\t\"\\"), b: Blob(value: [0, 255, 10, 0])),
        cell(k: 3, n: Integer(value: 9007199254740991), t: Words(value: "'); DROP TABLE cells; --"), b: Null),
        cell(k: 4, n: Integer(value: 9007199254740993), t: Words(value: "?1 :a NULL"), b: Null),
        cell(k: 5, n: Integer(value: -9223372036854775807 - 1), t: Null, b: Null),
        cell(k: 6, n: Integer(value: 9223372036854775807), t: Null, b: Null),
    ]))
}

fn read(db: Database) -> i32 / { stdout, database_read }
{
    shown(db: db, query: Statement { sql: "SELECT k, n, typeof(n), t, b, typeof(b) FROM cells ORDER BY k", params: [] })
}

/// Runs `query` and writes what it gives, at most 6 rows.
fn shown(db: Database, query: Statement) -> i32 / { stdout, database_read }
{
    match select(db: db, query: query, limit: 6) {
        | Rows(rows)            => rows_from(rows: rows, k: 0)
        | TooMany               => said("too many")
        | QueryFailed(error: e) => said("failed: " + kind(e))
    }
}

fn rows_from(rows: List<List<Cell>>, k: i64) -> i32 / { stdout }
    requires 0 <= k and k <= length(rows)
    decreases length(rows) - k
{
    if k == length(rows) {
        said("end")
    } else if cells_from(row: rows[k], k: 0) { rows_from(rows: rows, k: k + 1) } else { 1 }
}

fn cells_from(row: List<Cell>, k: i64) -> Bool / { stdout }
    requires 0 <= k and k <= length(row)
    decreases length(row) - k
{
    if k == length(row) {
        write_stdout(text: "\n")
    } else if written(row[k]) { cells_from(row: row, k: k + 1) } else { false }
}

fn written(value: Cell) -> Bool / { stdout }
{
    match value {
        | Null              => write_stdout(text: "[null]")
        | Integer(value: n) => write_stdout(text: "[" + digits(n) + "]")
        | Words(value: t)   => write_stdout(text: "[") and write_stdout(text: t) and write_stdout(text: "]")
        | Blob(value: b)    => {
            let bytes = if b == [0, 255, 10, 0] { "00FF0A00" } else if length(b) == 0 { "empty" } else { "other" }
            write_stdout(text: "<") and write_stdout(text: bytes) and write_stdout(text: ">")
        }
    }
}

/// Breaks each constraint in turn, then lists what is left.
fn faults(db: Database) -> i32 / { stdout, database_read, database_write }
{
    let made = applied(apply(db: db, statements: [
        Statement { sql: "CREATE TABLE people (id INTEGER PRIMARY KEY, email TEXT UNIQUE, age INTEGER NOT NULL CHECK (age >= 0)) STRICT", params: [] },
        Statement { sql: "CREATE TABLE pets (owner INTEGER NOT NULL REFERENCES people (id)) STRICT", params: [] },
        Statement { sql: "CREATE TABLE late (owner INTEGER REFERENCES people (id) DEFERRABLE INITIALLY DEFERRED) STRICT", params: [] },
        person(id: 1, email: "a", age: Integer(value: 30)),
        person(id: 2, email: "b", age: Integer(value: 40)),
    ]))
    let key = one(db: db, statement: person(id: 1, email: "c", age: Integer(value: 31)))
    let unique = one(db: db, statement: person(id: 3, email: "a", age: Integer(value: 32)))
    let check = one(db: db, statement: person(id: 3, email: "c", age: Integer(value: -1)))
    let missing = one(db: db, statement: person(id: 3, email: "c", age: Null))
    let strict = one(db: db, statement: person(id: 3, email: "c", age: Words(value: "old")))
    let owner = one(db: db, statement: Statement { sql: "INSERT INTO pets VALUES (?)", params: [Integer(value: 9)] })
    let commit = one(db: db, statement: Statement { sql: "INSERT INTO late VALUES (?)", params: [Integer(value: 9)] })
    let second = applied(apply(db: db, statements: [
        person(id: 3, email: "c", age: Integer(value: 1)),
        person(id: 2, email: "d", age: Integer(value: 2)),
    ]))
    let table = applied(apply(db: db, statements: [
        person(id: 3, email: "c", age: Integer(value: 1)),
        Statement { sql: "INSERT INTO nowhere VALUES (1)", params: [] },
    ]))
    let few = applied(apply(db: db, statements: [
        person(id: 3, email: "c", age: Integer(value: 1)),
        Statement { sql: "DELETE FROM people WHERE id = ?", params: [] },
    ]))
    let nul = one(db: db, statement: person(id: 3, email: "c\u{0}d", age: Integer(value: 1)))
    let none = applied(apply(db: db, statements: []))
    let both = one(db: db, statement: Statement { sql: "UPDATE people SET age = age + ?", params: [Integer(value: 1)] })
    let pets = shown(db: db, query: Statement { sql: "SELECT (SELECT count(*) FROM pets), (SELECT count(*) FROM late)", params: [] })
    shown(db: db, query: Statement { sql: "SELECT id, email, age FROM people ORDER BY id", params: [] })
}

fn person(id: i64, email: Text, age: Cell) -> Statement
{
    Statement { sql: "INSERT INTO people (id, email, age) VALUES (?, ?, ?)", params: [Integer(value: id), Words(value: email), age] }
}

/// Queries that give what no `Cell` holds, too much, or that write.
fn queries(db: Database) -> i32 / { stdout, database_read }
{
    let names = shown(db: db, query: Statement { sql: "SELECT 1 AS a, 2 AS a, ';?', ? -- ?", params: [Words(value: "x")] })
    let real = shown(db: db, query: Statement { sql: "SELECT 1.0", params: [] })
    let nul = shown(db: db, query: Statement { sql: "SELECT CAST(x'4100' AS TEXT)", params: [] })
    let beyond = shown(db: db, query: Statement { sql: "SELECT char(196608)", params: [] })
    let six = shown(db: db, query: Statement { sql: "WITH v(x) AS (VALUES (1), (2), (3), (4), (5), (6)) SELECT x FROM v", params: [] })
    let seven = shown(db: db, query: Statement { sql: "WITH v(x) AS (VALUES (1), (2), (3), (4), (5), (6), (7)) SELECT x FROM v", params: [] })
    let endless = shown(db: db, query: Statement { sql: "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c) SELECT x FROM c", params: [] })
    let writes = shown(db: db, query: Statement { sql: "WITH c(x) AS (SELECT 1) INSERT INTO cells (k) SELECT x + 90 FROM c RETURNING k", params: [] })
    let drops = shown(db: db, query: Statement { sql: "DROP TABLE cells", params: [] })
    let values = shown(db: db, query: Statement { sql: "VALUES (1)", params: [] })
    let few = shown(db: db, query: Statement { sql: "SELECT ?", params: [] })
    let absent = shown(db: db, query: Statement { sql: "SELECT * FROM nowhere", params: [] })
    let name = shown(db: db, query: Statement { sql: "SELECT \"nowhere\"", params: [] })
    let negative = match select(db: db, query: Statement { sql: "SELECT 1", params: [] }, limit: -1) {
        | Rows(rows: _)         => said("rows")
        | TooMany               => said("too many")
        | QueryFailed(error: e) => said("failed: " + kind(e))
    }
    let nothing = match select(db: db, query: Statement { sql: "SELECT 1 WHERE 0", params: [] }, limit: 0) {
        | Rows(rows)            => said("rows " + digits(length(rows)))
        | TooMany               => said("too many")
        | QueryFailed(error: e) => said("failed: " + kind(e))
    }
    shown(db: db, query: Statement { sql: "SELECT count(*) FROM cells", params: [] })
}

/// Writes 20 MB of rows, which SQLite can't hold in memory, and then never
/// ends: the transaction stays open, partly on disk, until the process dies.
fn crash(db: Database) -> i32 / { stdout, database_write }
{
    let started = said("writing")
    applied(apply(db: db, statements: [
        Statement { sql: "WITH RECURSIVE c(x) AS (SELECT 1000 UNION ALL SELECT x + 1 FROM c WHERE x < 101000) INSERT INTO cells (k, t) SELECT x, printf('%0200d', x) FROM c", params: [] },
        Statement { sql: "DELETE FROM cells WHERE k = (WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c) SELECT count(*) FROM c)", params: [] },
    ]))
}

/// Opens databases in `folder` again and again, and deletes it. Windows
/// deletes no file this process still holds open, and SQLite deletes a
/// database's log once its last connection closes.
fn cycles(folder: Text) -> i32 / { stdout, files_read, files_write, database_write }
{
    if length(folder) > 4000 {
        2
    } else {
        let a = folder + "/a.db"
        let b = folder + "/b.db"
        let looped = cycle(path: a, left: 25)
        let two = both(first: a, second: b)
        let closed = absent(folder + "/a.db-wal") and absent(folder + "/b.db-wal")
        let removed = match remove_dir(path: folder) {
            | Deleted      => true
            | DeleteFailed => false
        }
        said(if looped and two and closed and removed { "closed" } else { "left open" })
    }
}

/// Each round is a call in tail position, which closes what it opened.
fn cycle(path: Text, left: i64) -> Bool / { files_read, files_write, database_write }
    requires 0 <= left
    decreases left
{
    if left == 0 {
        true
    } else {
        match open_database(path: path) {
            | NotOpened(error: _) => false
            | Connected(db)       => if touched(db) { cycle(path: path, left: left - 1) } else { false }
        }
    }
}

fn touched(db: Database) -> Bool / { database_write }
{
    let table = Statement { sql: "CREATE TABLE IF NOT EXISTS rounds (n INTEGER) STRICT", params: [] }
    let round = Statement { sql: "INSERT INTO rounds VALUES (?)", params: [Integer(value: 1)] }
    match apply(db: db, statements: [table, round]) {
        | Committed(changes: n) => n == 1
        | RolledBack(error: _)  => false
    }
}

/// Two databases open at once, one of them given up with nothing done.
fn both(first: Text, second: Text) -> Bool / { files_read, files_write, database_write }
{
    match open_database(path: first) {
        | NotOpened(error: _) => false
        | Connected(a)        => {
            match open_database(path: second) {
                | NotOpened(error: _) => false
                | Connected(b)        => touched(a) and touched(b)
            }
        }
    }
}

fn absent(path: Text) -> Bool / { files_read }
{
    match file_size(path: path) {
        | Regular(bytes: _) => false
        | Other             => false
        | Unknown           => true
    }
}
"#;

/// A command that runs a program, without its arguments.
struct Executor {
    name: &'static str,
    command: Vec<String>,
}

impl Executor {
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(&self.command[0]);
        command.args(&self.command[1..]).args(args);
        command
    }

    /// Runs the program on `input`, and gives its output once it has ended.
    fn run(&self, args: &[&str], input: &str) -> Output {
        let mut child = self
            .command(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap_or_else(|error| panic!("{}: {error}", self.name));
        // A program that reads no input may have ended before it is written.
        let _ = child
            .stdin
            .take()
            .expect("a piped input")
            .write_all(input.as_bytes());
        child.wait_with_output().expect("waited for")
    }

    /// Runs the program, which must exit with `code` and write nothing but
    /// `stdout` and `stderr`.
    fn gives(&self, args: &[&str], input: &str, (code, stdout, stderr): (i32, &str, &str)) {
        let ran = self.run(args, input);
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        assert_eq!(
            (ran.status.code(), text(&ran.stdout), text(&ran.stderr)),
            (Some(code), stdout.to_string(), stderr.to_string()),
            "{}: {args:?}",
            self.name
        );
    }
}

fn node() -> String {
    std::env::var("ACCORD_NODE").unwrap_or_else(|_| "node".to_string())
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

/// `source`, written outside the repository as the program `name` and built
/// for every executor.
fn executors(name: &str, source: &str) -> Vec<Executor> {
    let accord = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_accord"))
            .args(args)
            .output()
            .expect("accord runs")
    };
    let text = |path: PathBuf| path.to_str().expect("a Unicode path").to_string();
    let dir = std::env::temp_dir().join(format!("accord-database-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("a temporary folder");
    let program = dir.join(format!("{name}.accord"));
    fs::write(&program, source).expect("written");
    let program = text(program);
    let (modules, native) = (dir.join("ts"), dir.join("native"));

    // This proves the program; the ledger it writes lets every later run
    // start at once.
    let built = accord(&["build", &program, "--out", &text(modules.clone())]);
    assert!(
        built.status.success(),
        "{}{}",
        String::from_utf8_lossy(&built.stdout),
        String::from_utf8_lossy(&built.stderr)
    );
    fs::write(modules.join("package.json"), "{\"type\":\"module\"}\n").expect("written");
    typecheck(&modules);
    let mut executors = vec![
        Executor {
            name: "accord run",
            command: vec![
                env!("CARGO_BIN_EXE_accord").to_string(),
                "run".to_string(),
                program.clone(),
            ],
        },
        Executor {
            name: "Node",
            command: vec![
                node(),
                "--experimental-strip-types".to_string(),
                "--disable-warning=ExperimentalWarning".to_string(),
                text(modules.join("accord-main.ts")),
            ],
        },
    ];
    let out = text(native.clone());
    let built = accord(&["build", &program, "--target", "native", "--out", &out]);
    let stderr = String::from_utf8_lossy(&built.stderr);
    if built.status.success() {
        let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
        executors.push(Executor {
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
    executors
}

fn counts() -> &'static [Executor] {
    static BUILT: OnceLock<Vec<Executor>> = OnceLock::new();
    BUILT.get_or_init(|| {
        let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../conformance/programs/db-counts/main.accord");
        executors("counts", &fs::read_to_string(source).expect("readable"))
    })
}

fn cells() -> &'static [Executor] {
    static BUILT: OnceLock<Vec<Executor>> = OnceLock::new();
    BUILT.get_or_init(|| executors("cells", &format!("{DECLARATIONS}{CELLS}")))
}

/// A folder of its own for a test's databases. Dropping it deletes it, which
/// Windows refuses while any process holds a file in it open.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Folder {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "accord-database-{}-files-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("a temporary folder");
        Folder(path)
    }

    fn file(&self, name: &str) -> String {
        let path = self.0.join(name);
        path.to_str().expect("a Unicode path").to_string()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let removed = fs::remove_dir_all(&self.0);
        if !std::thread::panicking() {
            removed.expect("no process holds a file open");
        }
    }
}

const TAKEN: (i32, &str, &str) = (1, "", "nothing stored: a name is already stored\n");

/// A count stored by a process that has ended is read by another, whichever
/// executors the two are, and stays as it was when its name comes again.
#[test]
fn a_count_outlives_its_process_for_every_pair_of_executors() {
    for writer in counts() {
        for reader in counts() {
            let folder = Folder::new();
            let db = folder.file("counts.db");
            let stored = "2 3 6 one\n";
            writer.gives(&[&db, "add", "one"], "a b\nc\n", (0, "", ""));
            reader.gives(&[&db, "show"], "", (0, stored, ""));
            reader.gives(&[&db, "add", "one"], "other\n", TAKEN);
            // `two` goes in first, and is taken back.
            reader.gives(&[&db, "add", "two", "one"], "other\n", TAKEN);
            writer.gives(&[&db, "show"], "", (0, stored, ""));
            // A closed database leaves its log and its index of it to no one.
            assert!(!Path::new(&format!("{db}-wal")).exists());
            assert!(!Path::new(&format!("{db}-shm")).exists());
        }
    }
}

#[test]
fn a_name_is_data_whatever_it_spells() {
    for executor in counts() {
        let folder = Folder::new();
        let db = folder.file("counts.db");
        let name = "x'); DROP TABLE counts; --";
        executor.gives(&[&db, "add", name, "?1"], "", (0, "", ""));
        let both = format!("0 0 0 ?1\n0 0 0 {name}\n");
        executor.gives(&[&db, "show"], "", (0, &both, ""));
    }
}

/// Each executor writes a file that all of them read alike.
#[test]
fn every_value_reads_back_as_it_was_stored() {
    let rows = "[1][0][integer][]<empty>[blob]
[2][-1][integer][\u{E9}\u{1F600}\u{2FFFF}\t\"\\]<00FF0A00>[blob]
[3][9007199254740991][integer]['); DROP TABLE cells; --][null][null]
[4][9007199254740993][integer][?1 :a NULL][null][null]
[5][-9223372036854775808][integer][null][null][null]
[6][9223372036854775807][integer][null][null][null]
end
";
    for writer in cells() {
        let folder = Folder::new();
        let db = folder.file("cells.db");
        writer.gives(&[&db, "write"], "", (0, "committed 6\n", ""));
        for reader in cells() {
            reader.gives(&[&db, "read"], "", (0, rows, ""));
        }
    }
}

/// What `faults` writes: what each step gave, then the rows left.
const FAULTS: &str = "committed 2
rolled back: Duplicate
rolled back: Duplicate
rolled back: Constraint
rolled back: Constraint
rolled back: Constraint
rolled back: Constraint
rolled back: Constraint
rolled back: Duplicate
rolled back: Failed
rolled back: Mismatch
rolled back: Mismatch
committed 0
committed 2
[0][0]
end
[1][a][31]
[2][b][41]
end
";

#[test]
fn a_statement_that_fails_leaves_nothing_of_its_transaction() {
    for executor in cells() {
        let folder = Folder::new();
        executor.gives(&[&folder.file("faults.db"), "faults"], "", (0, FAULTS, ""));
    }
}

#[test]
fn a_query_gives_only_cells_and_never_writes() {
    let want = "[1][2][;?][x]
end
failed: Mismatch
failed: Mismatch
failed: Mismatch
[1]
[2]
[3]
[4]
[5]
[6]
end
too many
too many
failed: Mismatch
failed: Mismatch
failed: Mismatch
failed: Mismatch
failed: Failed
failed: Failed
failed: Mismatch
rows 0
[6]
end
";
    for executor in cells() {
        let folder = Folder::new();
        let db = folder.file("queries.db");
        executor.gives(&[&db, "write"], "", (0, "committed 6\n", ""));
        executor.gives(&[&db, "queries"], "", (0, want, ""));
    }
}

#[test]
fn what_is_not_a_database_file_does_not_open() {
    let folder = Folder::new();
    fs::write(folder.file("text.db"), "not a database\n".repeat(100)).expect("written");
    fs::write(folder.file("empty.db"), "").expect("written");
    let (text, empty, within) = (
        folder.file("text.db"),
        folder.file("empty.db"),
        folder.file("missing/a.db"),
    );
    let itself = folder.0.to_str().expect("a Unicode path");
    for executor in cells() {
        for (path, want) in [
            ("", "not opened: Unavailable\n"),
            (":memory:", "not opened: Unavailable\n"),
            ("FILE:a.db?mode=memory", "not opened: Unavailable\n"),
            (itself, "not opened: Unavailable\n"),
            (&within, "not opened: Unavailable\n"),
            (&text, "not opened: Corrupt\n"),
            (&empty, "opened\n"),
        ] {
            executor.gives(&[path, "open"], "", (0, want, ""));
        }
    }
}

#[test]
fn a_function_closes_the_databases_it_opened() {
    for executor in cells() {
        let folder = Folder::new();
        let inner = folder.file("cycles");
        fs::create_dir(&inner).expect("made");
        executor.gives(&[&inner, "cycle"], "", (0, "closed\n", ""));
        assert!(!Path::new(&inner).exists(), "{}", executor.name);
    }
}

/// A child killed when dropped, so that a failed test leaves none.
struct Killed(Child);

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `docs/database.md`'s program, run as the page says.
#[test]
fn the_documented_program_signs_each_guest_once() {
    let page = include_str!("../../../docs/database.md").replace("\r\n", "\n");
    let (_, rest) = page.split_once("```accord\n").expect("a program");
    let (source, _) = rest.split_once("```\n").expect("its end");
    for executor in executors("guests", source) {
        let folder = Folder::new();
        for (name, code, stdout) in [("Ada", 0, "1\n"), ("Ben", 0, "2\n"), ("Ada", 1, "")] {
            let ran = executor
                .command(&[name])
                .current_dir(&folder.0)
                .output()
                .expect("runs");
            assert_eq!(ran.status.code(), Some(code), "{}: {ran:?}", executor.name);
            assert_eq!(ran.stdout, stdout.as_bytes(), "{}: {name}", executor.name);
        }
    }
}

/// Kills a process inside `apply`, once part of its transaction is in the
/// log on disk. Every executor then finds the database as it was before.
#[test]
fn a_killed_write_is_rolled_back() {
    let length = |path: &str| fs::metadata(path).map_or(0, |found| found.len());
    let before = "[1][0][integer][]<empty>[blob]";
    for writer in cells() {
        for reader in cells() {
            let folder = Folder::new();
            let db = folder.file("crash.db");
            let log = format!("{db}-wal");
            writer.gives(&[&db, "write"], "", (0, "committed 6\n", ""));
            let mut child = Killed(
                writer
                    .command(&[&db, "crash"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .spawn()
                    .unwrap_or_else(|error| panic!("{}: {error}", writer.name)),
            );
            let mut line = String::new();
            BufReader::new(child.0.stdout.take().expect("a piped output"))
                .read_line(&mut line)
                .expect("a line");
            assert_eq!(line, "writing\n", "{}", writer.name);
            let started = Instant::now();
            while length(&log) < 4 << 20 {
                let ended = child.0.try_wait().expect("can be waited for");
                assert!(ended.is_none(), "{}: ended with {ended:?}", writer.name);
                assert!(started.elapsed() < PATIENCE, "{}: no write", writer.name);
                std::thread::sleep(Duration::from_millis(5));
            }
            child.0.kill().expect("killed");
            child.0.wait().expect("waited for");
            assert!(length(&log) >= 4 << 20, "the log is left behind");

            let read = reader.run(&[&db, "read"], "");
            let rows = String::from_utf8_lossy(&read.stdout);
            let pair = format!("{} after {}", reader.name, writer.name);
            assert_eq!(read.status.code(), Some(0), "{pair}");
            assert_eq!(rows.lines().next(), Some(before), "{pair}: {rows}");
            assert_eq!(rows.lines().count(), 7, "{pair}: {rows}");
            assert_eq!(integrity(&db), "ok", "{pair}");
            // It takes writes again.
            reader.gives(&[&db, "faults"], "", (0, FAULTS, ""));
        }
    }
}

/// What SQLite's `integrity_check`, which no program can run, says of `db`.
fn integrity(db: &str) -> String {
    let script = "const { DatabaseSync } = require('node:sqlite');
const db = new DatabaseSync(process.argv[1]);
process.stdout.write(db.prepare('PRAGMA integrity_check').all().map((row) => row.integrity_check).join('\\n'));
db.close();";
    let ran = Command::new(node())
        .args([
            "--disable-warning=ExperimentalWarning",
            "--eval",
            script,
            db,
        ])
        .output()
        .expect("node runs");
    assert!(
        ran.status.success(),
        "{}",
        String::from_utf8_lossy(&ran.stderr)
    );
    String::from_utf8(ran.stdout).expect("UTF-8")
}

/// SQLite applies some settings while it prepares the `PRAGMA`, before it
/// runs and even when the statement only explains it, so `EXPLAIN` is
/// refused as `PRAGMA` is.
#[test]
fn sql_that_changes_the_connection_is_refused() {
    let solvers = Solvers::from_env().expect("solvers");
    for sql in [
        "PRAGMA foreign_keys = OFF",
        "EXPLAIN PRAGMA foreign_keys = OFF",
        "EXPLAIN QUERY PLAN PRAGMA foreign_keys = OFF",
        "ATTACH 'other.db' AS other",
        "/* */ commit",
        "SELECT 1; SELECT 2",
        "SELECT ?1",
        "",
    ] {
        let source = format!(
            "{DECLARATIONS}
fn attempt(db: Database) -> Selected / {{ database_read }}
{{
    select(db: db, query: Statement {{ sql: \"{sql}\", params: [] }}, limit: 1)
}}
"
        );
        assert!(verify(&source, &solvers).is_err(), "{sql:?} is accepted");
    }
}

#[test]
fn the_database_module_is_written_only_for_a_program_that_uses_one() {
    let solvers = Solvers::from_env().expect("solvers");
    let written = |file: &str, source: &str| {
        let sources = Sources::files(vec![(file.to_string(), source.to_string())]);
        build(&sources, &solvers).map(|built| {
            let modules = built.modules.expect("every obligation proved");
            modules.into_iter().map(|m| m.name).collect::<Vec<_>>()
        })
    };
    let pure = "pub fn same(n: i32) -> i32\n{\n    n\n}\n";
    // `apply` and `select` are names like any others.
    let ordinary = "fn apply(n: i32) -> i32\n{\n    n\n}\n\npub fn select(n: i32) -> i32\n{\n    apply(n)\n}\n";
    let clock = "runtime fn utf8(text: Text) -> Bytes\n\npub fn bytes(text: Text) -> Bytes\n{\n    utf8(text: text)\n}\n";
    let uses = format!(
        "{DECLARATIONS}
pub fn opens(path: Text) -> Bool / {{ files_read, files_write }}
{{
    match open_database(path: path) {{
        | Connected(db: _)    => true
        | NotOpened(error: _) => false
    }}
}}
"
    );
    assert_eq!(written("rule.accord", pure).expect("written"), ["rule.ts"]);
    assert_eq!(
        written("rule.accord", ordinary).expect("written"),
        ["rule.ts"]
    );
    assert_eq!(
        written("rule.accord", clock).expect("written"),
        ["rule.ts", "accord-runtime.ts"]
    );
    assert_eq!(
        written("rule.accord", &uses).expect("written"),
        ["rule.ts", "accord-runtime.ts", "accord-db.ts"]
    );
    for source in [pure, &uses] {
        let refused = written("accord-db.accord", source).expect_err("reserved");
        let says = "so a file can't be named `accord-db.accord`";
        assert!(refused.message.contains(says), "{refused:?}");
    }
    // No caller outside Accord has a database to pass.
    let takes = format!(
        "{DECLARATIONS}\npub fn given(db: Database) -> Bool / {{ database_read }}\n{{\n    true\n}}\n"
    );
    let refused = written("rule.accord", &takes).expect_err("refused");
    let says = "a `pub` function that takes a `Database`";
    assert!(refused.message.contains(says), "{refused:?}");
}
