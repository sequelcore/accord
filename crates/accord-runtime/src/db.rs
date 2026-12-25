//! SQLite databases for the Accord interpreter and native executables.
//!
//! A program opens a database with `open_database`, changes it with `apply`,
//! one transaction for each call, and reads it with `select`. It never holds
//! a transaction or a prepared statement: each ends before the call that
//! started it returns. What a program can run is what [`check_sql`] accepts,
//! which the compiler checks of each literal and this module checks again.
//!
//! The declarations of SQLite's functions are written here, not taken from
//! `libsqlite3-sys`, because `accord`'s build script compiles this source
//! with rustc alone; that package only builds the library they link to. A
//! browser has no SQLite, so there every database is `Unavailable`.

use std::cell::RefCell;
use std::fmt;
use std::time::Instant;

use crate::{Header, accord_alloc, borrowed, elements, halt, list, owned};

/// A value a statement is given or a row holds: `enum Cell`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cell {
    Null,
    Integer(i64),
    Words(String),
    Blob(Vec<u8>),
}

/// One SQL statement and the values its `?` parameters take, in order:
/// `record Statement`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Statement {
    pub sql: String,
    pub params: Vec<Cell>,
}

/// Why an operation on a database failed: `enum DatabaseError`, its variants
/// in the order Accord declares them, which native code reads as numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum DatabaseError {
    /// A `UNIQUE` or `PRIMARY KEY` constraint refused a row.
    Duplicate,
    /// Any other constraint refused a change.
    Constraint,
    /// Another connection held the database for longer than the wait.
    Busy,
    /// The database can't be opened, or can't be written.
    Unavailable,
    /// The file isn't a SQLite database, or is damaged.
    Corrupt,
    /// There is no room to write.
    Full,
    /// The statement, its parameters or a value it gave isn't one Accord
    /// admits here.
    Mismatch,
    /// Anything else, such as SQL that doesn't parse or names no table.
    Failed,
}

impl DatabaseError {
    /// The variant's name in Accord.
    pub fn name(self) -> &'static str {
        match self {
            DatabaseError::Duplicate => "Duplicate",
            DatabaseError::Constraint => "Constraint",
            DatabaseError::Busy => "Busy",
            DatabaseError::Unavailable => "Unavailable",
            DatabaseError::Corrupt => "Corrupt",
            DatabaseError::Full => "Full",
            DatabaseError::Mismatch => "Mismatch",
            DatabaseError::Failed => "Failed",
        }
    }
}

/// What [`Database::select`] read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Selected {
    Rows(Vec<Vec<Cell>>),
    /// The query gives more rows than the limit.
    TooMany,
}

/// Why a program can't run a text as a statement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SqlFault {
    Nul,
    Empty,
    Several,
    /// A quote it opens never ends.
    Open,
    /// It starts with this keyword.
    Forbidden(&'static str),
    OrRollback,
    /// It has this parameter, which isn't a plain `?`.
    Parameter(String),
}

impl fmt::Display for SqlFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SqlFault::Nul => write!(f, "holds a NUL character"),
            SqlFault::Empty => write!(f, "holds no statement"),
            SqlFault::Several => write!(f, "holds more than one statement"),
            SqlFault::Open => write!(f, "opens a quote that never ends"),
            SqlFault::Forbidden(word) => write!(
                f,
                "starts with `{word}`, which can change the connection or its transaction: the runtime manages both"
            ),
            SqlFault::OrRollback => write!(
                f,
                "holds `OR ROLLBACK`, which would end the transaction `apply` runs"
            ),
            SqlFault::Parameter(name) => {
                write!(f, "has the parameter `{name}`: write each parameter as `?`")
            }
        }
    }
}

/// The keywords no statement may start with. `EXPLAIN` is one because SQLite
/// applies some `PRAGMA`s as it prepares them, explained or not.
const FORBIDDEN: [&str; 12] = [
    "EXPLAIN",
    "ATTACH",
    "DETACH",
    "PRAGMA",
    "BEGIN",
    "COMMIT",
    "END",
    "ROLLBACK",
    "SAVEPOINT",
    "RELEASE",
    "VACUUM",
    "REINDEX",
];

/// What of SQL [`check_sql`] tells apart.
#[derive(Debug, PartialEq)]
enum Token<'a> {
    /// A keyword, an unquoted name or a number.
    Word(&'a str),
    /// `?`.
    Positional,
    /// `?1`, `:name`, `@name` or `$name`.
    Named(&'a str),
    Semicolon,
    /// A quote that never ends.
    Open,
    /// A quoted text or name, or any other character.
    Other,
}

/// Whether SQLite continues a name with `b`.
fn names(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80
}

/// The first token of `sql` and what follows it, or `None` when only spaces
/// and comments are left. It splits as SQLite's own tokenizer does: a
/// comment left open runs to the end.
fn token(mut sql: &str) -> Option<(Token<'_>, &str)> {
    loop {
        // SQLite reads U+FEFF where a token may start as a space.
        sql = sql.trim_start_matches([' ', '\t', '\n', '\x0C', '\r', '\u{FEFF}']);
        if let Some(comment) = sql.strip_prefix("--") {
            sql = comment.split_once('\n').map_or("", |(_, rest)| rest);
        } else if let Some(comment) = sql.strip_prefix("/*") {
            sql = comment.split_once("*/").map_or("", |(_, rest)| rest);
        } else {
            break;
        }
    }
    let bytes = sql.as_bytes();
    let run = |from: usize| {
        bytes[from..]
            .iter()
            .position(|b| !names(*b))
            .map_or(bytes.len(), |length| from + length)
    };
    // A quote written twice inside a quoted text is read as the end of one
    // and the start of the next.
    let quoted = |close: u8| {
        bytes[1..]
            .iter()
            .position(|b| *b == close)
            .map_or((Token::Open, bytes.len()), |length| {
                (Token::Other, length + 2)
            })
    };
    let first = *bytes.first()?;
    let (token, end) = match first {
        b'\'' | b'"' | b'`' => quoted(first),
        b'[' => quoted(b']'),
        b';' => (Token::Semicolon, 1),
        b'?' if bytes.get(1).is_some_and(u8::is_ascii_digit) => {
            let end = run(1);
            (Token::Named(&sql[..end]), end)
        }
        b'?' => (Token::Positional, 1),
        b':' | b'@' | b'$' => {
            let end = run(1);
            (Token::Named(&sql[..end]), end)
        }
        _ if names(first) => {
            let end = run(0);
            (Token::Word(&sql[..end]), end)
        }
        _ => (Token::Other, 1),
    };
    Some((token, &sql[end..]))
}

/// How many `?` parameters `sql` takes, or why no program may run it: it
/// must be one statement that leaves the connection and the transaction
/// alone. A `;` inside a trigger's body counts as a second statement, so no
/// program makes a trigger with one.
pub fn check_sql(sql: &str) -> Result<usize, SqlFault> {
    scan(sql).map(|(_, parameters)| parameters)
}

/// [`check_sql`], with the keyword the statement starts with, empty when it
/// starts with anything else.
fn scan(sql: &str) -> Result<(&str, usize), SqlFault> {
    if sql.contains('\0') {
        return Err(SqlFault::Nul);
    }
    let mut lead = None;
    let (mut parameters, mut ended, mut after_or) = (0, false, false);
    let mut rest = sql;
    while let Some((token, after)) = token(rest) {
        rest = after;
        if token == Token::Semicolon {
            ended = true;
            continue;
        }
        if ended {
            return Err(SqlFault::Several);
        }
        let first = lead.is_none();
        let word = if let Token::Word(word) = token {
            word
        } else {
            ""
        };
        lead.get_or_insert(word);
        let or = after_or;
        after_or = false;
        match token {
            Token::Word(word) => {
                if first
                    && let Some(found) = FORBIDDEN.iter().find(|k| word.eq_ignore_ascii_case(k))
                {
                    return Err(SqlFault::Forbidden(found));
                }
                if or && word.eq_ignore_ascii_case("ROLLBACK") {
                    return Err(SqlFault::OrRollback);
                }
                after_or = word.eq_ignore_ascii_case("OR");
            }
            Token::Positional => parameters += 1,
            Token::Named(name) => return Err(SqlFault::Parameter(name.to_string())),
            Token::Open => return Err(SqlFault::Open),
            Token::Semicolon | Token::Other => {}
        }
    }
    lead.map(|lead| (lead, parameters)).ok_or(SqlFault::Empty)
}

/// Checks a statement and its parameters before SQLite sees either, and
/// gives the keyword it starts with.
fn check(statement: &Statement) -> Result<&str, DatabaseError> {
    let holds_nul = |cell: &Cell| matches!(cell, Cell::Words(text) if text.contains('\0'));
    match scan(&statement.sql) {
        Ok((lead, parameters))
            if parameters == statement.params.len() && !statement.params.iter().any(holds_nul) =>
        {
            Ok(lead)
        }
        _ => Err(DatabaseError::Mismatch),
    }
}

/// Whether `path` names a file to SQLite: not a private temporary database,
/// one in memory or a URI.
fn names_a_file(path: &str) -> bool {
    let uri = path
        .as_bytes()
        .get(..5)
        .is_some_and(|start| start.eq_ignore_ascii_case(b"file:"));
    !path.is_empty() && path != ":memory:" && !uri && !path.contains('\0')
}

/// When a request must end, as things stand each time it is asked: a
/// shutdown may bring it forward.
type End = Box<dyn Fn() -> Instant + Send>;

/// An open database, closed when dropped.
pub struct Database {
    connection: platform::Connection,
    /// When the request it is lent to must end, and so any wait for a lock.
    /// It goes with the database, which a request may use on another thread.
    end: Option<End>,
}

impl Database {
    /// Opens the database in the file at `path`, making an empty one when
    /// there is none.
    pub fn open(path: &str) -> Result<Database, DatabaseError> {
        if !names_a_file(path) {
            return Err(DatabaseError::Unavailable);
        }
        platform::Connection::open(path).map(|connection| Database {
            connection,
            end: None,
        })
    }

    /// Runs `statements` in one transaction, and gives how many rows they
    /// inserted, updated or deleted. On an error none of them happened.
    pub fn apply(&self, statements: &[Statement]) -> Result<i64, DatabaseError> {
        for statement in statements {
            check(statement)?;
        }
        self.connection.apply(statements, self.end.as_ref())
    }

    /// The rows `query`, a `SELECT` or a `WITH` that only reads, gives, up
    /// to `limit` of them.
    pub fn select(&self, query: &Statement, limit: i64) -> Result<Selected, DatabaseError> {
        let limit = usize::try_from(limit).map_err(|_| DatabaseError::Mismatch)?;
        let lead = check(query)?;
        if !["SELECT", "WITH"]
            .iter()
            .any(|k| lead.eq_ignore_ascii_case(k))
        {
            return Err(DatabaseError::Mismatch);
        }
        self.connection.select(query, limit, self.end.as_ref())
    }

    /// Starts a write that never ends, as another process's might.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn hold(&self) {
        self.connection.hold();
    }
}

/// Where there is no SQLite, no connection exists.
#[cfg(target_arch = "wasm32")]
mod platform {
    use super::{DatabaseError, End, Selected, Statement};

    pub(super) enum Connection {}

    impl Connection {
        pub(super) fn open(_path: &str) -> Result<Connection, DatabaseError> {
            Err(DatabaseError::Unavailable)
        }

        pub(super) fn apply(
            &self,
            _statements: &[Statement],
            _end: Option<&End>,
        ) -> Result<i64, DatabaseError> {
            match *self {}
        }

        pub(super) fn select(
            &self,
            _query: &Statement,
            _limit: usize,
            _end: Option<&End>,
        ) -> Result<Selected, DatabaseError> {
            match *self {}
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod platform {
    use std::ffi::{CStr, CString, c_char, c_int, c_void};
    use std::ptr;
    use std::time::{Duration, Instant};

    use super::{Cell, DatabaseError, End, Selected, Statement};
    use crate::holdable;

    #[repr(C)]
    struct Sqlite {
        _opaque: [u8; 0],
    }

    #[repr(C)]
    struct Stmt {
        _opaque: [u8; 0],
    }

    // `accord`'s build script and Cargo both say where the library is.
    #[link(name = "sqlite3", kind = "static")]
    unsafe extern "C" {
        fn sqlite3_open_v2(
            path: *const c_char,
            db: *mut *mut Sqlite,
            flags: c_int,
            vfs: *const c_char,
        ) -> c_int;
        fn sqlite3_close(db: *mut Sqlite) -> c_int;
        fn sqlite3_db_config(db: *mut Sqlite, option: c_int, ...) -> c_int;
        fn sqlite3_busy_timeout(db: *mut Sqlite, ms: c_int) -> c_int;
        fn sqlite3_busy_handler(
            db: *mut Sqlite,
            handler: extern "C" fn(*mut c_void, c_int) -> c_int,
            given: *mut c_void,
        ) -> c_int;
        fn sqlite3_get_autocommit(db: *mut Sqlite) -> c_int;
        fn sqlite3_changes64(db: *mut Sqlite) -> i64;
        fn sqlite3_total_changes64(db: *mut Sqlite) -> i64;
        fn sqlite3_next_stmt(db: *mut Sqlite, after: *mut Stmt) -> *mut Stmt;
        fn sqlite3_prepare_v2(
            db: *mut Sqlite,
            sql: *const c_char,
            length: c_int,
            statement: *mut *mut Stmt,
            tail: *mut *const c_char,
        ) -> c_int;
        fn sqlite3_finalize(statement: *mut Stmt) -> c_int;
        fn sqlite3_step(statement: *mut Stmt) -> c_int;
        fn sqlite3_stmt_readonly(statement: *mut Stmt) -> c_int;
        fn sqlite3_bind_parameter_count(statement: *mut Stmt) -> c_int;
        fn sqlite3_bind_null(statement: *mut Stmt, at: c_int) -> c_int;
        fn sqlite3_bind_int64(statement: *mut Stmt, at: c_int, value: i64) -> c_int;
        fn sqlite3_bind_text64(
            statement: *mut Stmt,
            at: c_int,
            value: *const u8,
            length: u64,
            destructor: *const c_void,
            encoding: u8,
        ) -> c_int;
        fn sqlite3_bind_blob64(
            statement: *mut Stmt,
            at: c_int,
            value: *const u8,
            length: u64,
            destructor: *const c_void,
        ) -> c_int;
        fn sqlite3_column_count(statement: *mut Stmt) -> c_int;
        fn sqlite3_column_type(statement: *mut Stmt, at: c_int) -> c_int;
        fn sqlite3_column_int64(statement: *mut Stmt, at: c_int) -> i64;
        fn sqlite3_column_text(statement: *mut Stmt, at: c_int) -> *const u8;
        fn sqlite3_column_blob(statement: *mut Stmt, at: c_int) -> *const u8;
        fn sqlite3_column_bytes(statement: *mut Stmt, at: c_int) -> c_int;
    }

    const OK: c_int = 0;
    const NOMEM: c_int = 7;
    const ROW: c_int = 100;
    const DONE: c_int = 101;

    const OPEN_READWRITE: c_int = 0x2;
    const OPEN_CREATE: c_int = 0x4;
    const OPEN_EXRESCODE: c_int = 0x0200_0000;

    const UTF8: u8 = 1;

    const INTEGER: c_int = 1;
    const FLOAT: c_int = 2;
    const TEXT: c_int = 3;
    const BLOB: c_int = 4;
    const NULL: c_int = 5;

    /// What each connection is set to, whatever the library's defaults:
    /// `SQLITE_DBCONFIG_DEFENSIVE` on; `DQS_DDL`, `DQS_DML`,
    /// `TRUSTED_SCHEMA` and `ENABLE_LOAD_EXTENSION` off.
    const CONFIGURATION: [(c_int, c_int); 5] =
        [(1010, 1), (1014, 0), (1013, 0), (1017, 0), (1005, 0)];

    /// How long opening a database waits for other connections. SQLite's own
    /// wait, `busy_timeout`, doesn't cover it: changing a file to WAL gives
    /// `SQLITE_BUSY` at once when another connection is changing it too.
    const PATIENCE: Duration = Duration::from_secs(5);
    /// [`PATIENCE`] in milliseconds, each connection's `busy_timeout`.
    const BUSY_MS: c_int = 5000;
    const _: () = assert!(PATIENCE.as_millis() == BUSY_MS as u128);
    /// The longest a wait goes on without looking at the request's deadline,
    /// which a shutdown brings forward.
    const SLICE: Duration = Duration::from_millis(50);

    /// The statements each connection starts with, in order, and the first
    /// value the answer must hold, or else the error to give.
    const BOOTSTRAP: [(&CStr, Option<(Expected, DatabaseError)>); 7] = [
        (
            c"PRAGMA journal_mode = WAL",
            Some((Expected::Words("wal"), DatabaseError::Unavailable)),
        ),
        (c"PRAGMA synchronous = FULL", None),
        (c"PRAGMA foreign_keys = ON", None),
        (
            c"PRAGMA foreign_keys",
            Some((Expected::Integer(1), DatabaseError::Failed)),
        ),
        (c"PRAGMA trusted_schema = OFF", None),
        (c"PRAGMA mmap_size = 0", None),
        (c"PRAGMA journal_size_limit = 67108864", None),
    ];

    enum Expected {
        Integer(i64),
        Words(&'static str),
    }

    impl Expected {
        fn matches(&self, cell: &Cell) -> bool {
            match (self, cell) {
                (Expected::Integer(want), Cell::Integer(got)) => want == got,
                (Expected::Words(want), Cell::Words(got)) => want == got,
                _ => false,
            }
        }
    }

    /// The error SQLite's extended result code `code` stands for.
    pub(super) fn mapped(code: c_int) -> DatabaseError {
        match (code, code & 0xFF) {
            (1555 | 2067, _) => DatabaseError::Duplicate,
            (_, 19) => DatabaseError::Constraint,
            (_, 5 | 6) => DatabaseError::Busy,
            (_, 14 | 8) => DatabaseError::Unavailable,
            (_, 11 | 26) => DatabaseError::Corrupt,
            (_, 13) => DatabaseError::Full,
            _ => DatabaseError::Failed,
        }
    }

    fn succeeded(code: c_int) -> Result<(), DatabaseError> {
        if code == OK {
            Ok(())
        } else {
            Err(mapped(code))
        }
    }

    /// `SQLITE_TRANSIENT`: SQLite copies the value before the call returns.
    fn copied() -> *const c_void {
        ptr::without_provenance(usize::MAX)
    }

    /// Where `bytes` start, never null: SQLite binds a null pointer as
    /// `NULL`, not as an empty value.
    fn start(bytes: &[u8]) -> *const u8 {
        const EMPTY: &[u8] = &[0];
        if bytes.is_empty() {
            EMPTY.as_ptr()
        } else {
            bytes.as_ptr()
        }
    }

    /// A prepared statement, finalized when dropped.
    struct Prepared(*mut Stmt);

    impl Drop for Prepared {
        fn drop(&mut self) {
            // SAFETY: SQLite gave the statement, and it is finalized once.
            // The code it gives repeats the last step's.
            unsafe { sqlite3_finalize(self.0) };
        }
    }

    impl Prepared {
        /// Whether a row was read, or that the statement is done.
        fn step(&self) -> Result<bool, DatabaseError> {
            // SAFETY: the statement is live.
            match unsafe { sqlite3_step(self.0) } {
                ROW => Ok(true),
                DONE => Ok(false),
                code => Err(mapped(code)),
            }
        }

        fn bind(&self, params: &[Cell]) -> Result<(), DatabaseError> {
            for (at, param) in (1..).zip(params) {
                // SAFETY: the statement is live and hasn't been stepped, and
                // SQLite copies each value within the call.
                succeeded(unsafe {
                    match param {
                        Cell::Null => sqlite3_bind_null(self.0, at),
                        Cell::Integer(value) => sqlite3_bind_int64(self.0, at, *value),
                        Cell::Words(text) => sqlite3_bind_text64(
                            self.0,
                            at,
                            start(text.as_bytes()),
                            text.len() as u64,
                            copied(),
                            UTF8,
                        ),
                        Cell::Blob(bytes) => sqlite3_bind_blob64(
                            self.0,
                            at,
                            start(bytes),
                            bytes.len() as u64,
                            copied(),
                        ),
                    }
                })?;
            }
            Ok(())
        }

        /// The value at column `at` of the row just read. Its type is read
        /// first, before a call that could convert it.
        fn cell(&self, at: c_int) -> Result<Cell, DatabaseError> {
            // SAFETY: a row was just read and `at` is one of its columns.
            match unsafe { sqlite3_column_type(self.0, at) } {
                NULL => Ok(Cell::Null),
                // SAFETY: as above.
                INTEGER => Ok(Cell::Integer(unsafe { sqlite3_column_int64(self.0, at) })),
                TEXT => {
                    // SAFETY: as above.
                    let text = self.bytes(at, unsafe { sqlite3_column_text(self.0, at) })?;
                    let text = String::from_utf8(text).map_err(|_| DatabaseError::Mismatch)?;
                    if text.contains('\0') || holdable(0, &text).is_err() {
                        return Err(DatabaseError::Mismatch);
                    }
                    Ok(Cell::Words(text))
                }
                // SAFETY: as above.
                BLOB => self
                    .bytes(at, unsafe { sqlite3_column_blob(self.0, at) })
                    .map(Cell::Blob),
                FLOAT => Err(DatabaseError::Mismatch),
                _ => Err(DatabaseError::Failed),
            }
        }

        /// The bytes of column `at`, which SQLite gave at `start`: null for
        /// none, or when it had no memory for them.
        fn bytes(&self, at: c_int, start: *const u8) -> Result<Vec<u8>, DatabaseError> {
            // SAFETY: a row was just read and `at` is one of its columns.
            let length = unsafe { sqlite3_column_bytes(self.0, at) };
            match usize::try_from(length) {
                Ok(0) => Ok(Vec::new()),
                // SAFETY: SQLite gives `length` bytes at `start`, valid
                // until the next step.
                Ok(length) if !start.is_null() => {
                    Ok(unsafe { std::slice::from_raw_parts(start, length) }.to_vec())
                }
                _ => Err(mapped(NOMEM)),
            }
        }
    }

    /// What [`wait_within_deadline`] is given.
    struct Wait<'a> {
        /// When the wait under way began.
        started: Instant,
        end: &'a End,
    }

    /// SQLite's busy handler while a request is handled: waits a little for
    /// the lock another connection holds and gives 1 to try again, or 0 to
    /// give `SQLITE_BUSY` once [`PATIENCE`] or the request's time is over.
    /// A wait begins at 0 `tries`.
    extern "C" fn wait_within_deadline(wait: *mut c_void, tries: c_int) -> c_int {
        // SAFETY: `Bounded` passes a `Wait` that nothing else uses while the
        // handler is in place.
        let wait = unsafe { &mut *wait.cast::<Wait>() };
        let now = Instant::now();
        if tries == 0 {
            wait.started = now;
        }
        let until = (wait.end)().min(wait.started + PATIENCE);
        let left = until.saturating_duration_since(now);
        if left.is_zero() {
            return 0;
        }
        let pause = Duration::from_millis(1 << tries.clamp(0, 6)).min(SLICE);
        std::thread::sleep(pause.min(left));
        1
    }

    /// While it lives, the connection waits for a lock no longer than the
    /// request it is lent to may take. `busy_timeout` alone would hold a
    /// worker past its request's deadline, or past a shutdown's grace.
    struct Bounded<'a> {
        connection: &'a Connection,
        /// What the handler is given, freed here.
        wait: *mut Wait<'a>,
    }

    impl<'a> Bounded<'a> {
        fn new(connection: &'a Connection, end: &'a End) -> Bounded<'a> {
            let started = Instant::now();
            let wait = Box::into_raw(Box::new(Wait { started, end }));
            // SAFETY: the connection is open, and `wait` lives until the
            // handler is replaced.
            unsafe { sqlite3_busy_handler(connection.0, wait_within_deadline, wait.cast()) };
            Bounded { connection, wait }
        }
    }

    impl Drop for Bounded<'_> {
        fn drop(&mut self) {
            // SAFETY: the connection is open. The timeout replaces the
            // handler, after which nothing uses `wait`, freed once.
            unsafe {
                sqlite3_busy_timeout(self.connection.0, BUSY_MS);
                drop(Box::from_raw(self.wait));
            }
        }
    }

    pub(super) struct Connection(*mut Sqlite);

    // SAFETY: the library is built with `SQLITE_THREADSAFE=1`, so a
    // connection may move between threads.
    unsafe impl Send for Connection {}

    impl Drop for Connection {
        fn drop(&mut self) {
            // SAFETY: SQLite gave the connection, and it is closed once. A
            // connection with a live statement can't be closed, so any left
            // is finalized first.
            unsafe {
                loop {
                    let left = sqlite3_next_stmt(self.0, ptr::null_mut());
                    if left.is_null() {
                        break;
                    }
                    sqlite3_finalize(left);
                }
                sqlite3_close(self.0);
            }
        }
    }

    impl Connection {
        pub(super) fn open(path: &str) -> Result<Connection, DatabaseError> {
            let path = CString::new(path).map_err(|_| DatabaseError::Unavailable)?;
            let mut db = ptr::null_mut();
            let flags = OPEN_READWRITE | OPEN_CREATE | OPEN_EXRESCODE;
            // SAFETY: `path` is NUL-terminated and `db` writable.
            let code = unsafe { sqlite3_open_v2(path.as_ptr(), &mut db, flags, ptr::null()) };
            if db.is_null() {
                return Err(mapped(if code == OK { NOMEM } else { code }));
            }
            // One that failed to open is closed too.
            let connection = Connection(db);
            succeeded(code)?;
            for (option, value) in CONFIGURATION {
                // SAFETY: each option takes an `int` and a pointer to one,
                // which may be null.
                succeeded(unsafe {
                    sqlite3_db_config(connection.0, option, value, ptr::null_mut::<c_int>())
                })?;
            }
            let until = Instant::now() + PATIENCE;
            for (sql, expected) in &BOOTSTRAP {
                let first = connection.patiently(sql, until)?;
                if let Some((expected, error)) = expected
                    && !first.is_some_and(|cell| expected.matches(&cell))
                {
                    return Err(*error);
                }
            }
            // The first read of the file finds one that isn't a database.
            connection.patiently(c"SELECT 1 FROM sqlite_master LIMIT 1", until)?;
            // SAFETY: the connection is open.
            succeeded(unsafe { sqlite3_busy_timeout(connection.0, BUSY_MS) })?;
            Ok(connection)
        }

        /// [`Self::first`], again while another connection holds the
        /// database, until `until`. The connection has no `busy_timeout`
        /// yet, so each try gives its answer at once.
        fn patiently(&self, sql: &CStr, until: Instant) -> Result<Option<Cell>, DatabaseError> {
            let mut wait = Duration::from_millis(1);
            loop {
                match self.first(sql) {
                    Err(DatabaseError::Busy) if Instant::now() < until => {
                        std::thread::sleep(wait);
                        wait = (wait * 2).min(Duration::from_millis(50));
                    }
                    answer => return answer,
                }
            }
        }

        /// The one statement `sql` holds.
        fn prepare(&self, sql: &CStr) -> Result<Prepared, DatabaseError> {
            let (statement, tail) = self.prepare_first(sql)?;
            let Some(statement) = statement else {
                return Err(DatabaseError::Mismatch);
            };
            // What follows may only be spaces, comments and `;`, which
            // prepare to no statement.
            let mut rest = tail;
            while !rest.is_empty() {
                match self.prepare_first(rest) {
                    Ok((None, tail)) if tail.count_bytes() < rest.count_bytes() => rest = tail,
                    _ => return Err(DatabaseError::Mismatch),
                }
            }
            Ok(statement)
        }

        /// The first statement of `sql`, none when there is none, and what
        /// follows it.
        fn prepare_first<'s>(
            &self,
            sql: &'s CStr,
        ) -> Result<(Option<Prepared>, &'s CStr), DatabaseError> {
            let (mut statement, mut tail) = (ptr::null_mut(), sql.as_ptr());
            // SAFETY: `sql` is NUL-terminated, which the length -1 says, and
            // both places are writable.
            let code =
                unsafe { sqlite3_prepare_v2(self.0, sql.as_ptr(), -1, &mut statement, &mut tail) };
            let statement = (!statement.is_null()).then(|| Prepared(statement));
            succeeded(code)?;
            // SAFETY: the tail points into `sql`, at most at its NUL.
            Ok((statement, unsafe { CStr::from_ptr(tail) }))
        }

        /// Runs `sql`, one of this module's own statements, to its end, and
        /// gives the first value of its first row, if it has one.
        fn first(&self, sql: &CStr) -> Result<Option<Cell>, DatabaseError> {
            let statement = self.prepare(sql)?;
            if !statement.step()? {
                return Ok(None);
            }
            let first = statement.cell(0)?;
            while statement.step()? {}
            Ok(Some(first))
        }

        /// `statement` prepared with its parameters bound.
        fn bound(&self, statement: &Statement) -> Result<Prepared, DatabaseError> {
            let sql = CString::new(statement.sql.as_str()).map_err(|_| DatabaseError::Mismatch)?;
            let prepared = self.prepare(&sql)?;
            // SAFETY: the statement is live.
            let count = unsafe { sqlite3_bind_parameter_count(prepared.0) };
            if usize::try_from(count) != Ok(statement.params.len()) {
                return Err(DatabaseError::Mismatch);
            }
            prepared.bind(&statement.params)?;
            Ok(prepared)
        }

        pub(super) fn apply(
            &self,
            statements: &[Statement],
            end: Option<&End>,
        ) -> Result<i64, DatabaseError> {
            let _bounded = end.map(|end| Bounded::new(self, end));
            let applied = self.transact(statements);
            // SAFETY: the connection is open. Some errors roll back on
            // their own, after which there is no transaction to end.
            if applied.is_err() && unsafe { sqlite3_get_autocommit(self.0) } == 0 {
                // The first error is the one to report; closing the
                // connection rolls back what this can't.
                let _ = self.first(c"ROLLBACK");
            }
            applied
        }

        fn transact(&self, statements: &[Statement]) -> Result<i64, DatabaseError> {
            self.first(c"BEGIN IMMEDIATE")?;
            let mut changes: i64 = 0;
            for statement in statements {
                changes = changes.saturating_add(self.run(statement)?);
            }
            self.first(c"COMMIT")?;
            Ok(changes)
        }

        /// Runs `statement` to its end and gives how many rows it changed.
        fn run(&self, statement: &Statement) -> Result<i64, DatabaseError> {
            // SAFETY: the connection is open.
            let total = || unsafe { sqlite3_total_changes64(self.0) };
            let before = total();
            let prepared = self.bound(statement)?;
            while prepared.step()? {}
            // A statement that isn't an `INSERT`, `UPDATE` or `DELETE`
            // leaves the last one's count in place.
            if total() == before {
                return Ok(0);
            }
            // SAFETY: the connection is open.
            Ok(unsafe { sqlite3_changes64(self.0) })
        }

        pub(super) fn select(
            &self,
            query: &Statement,
            limit: usize,
            end: Option<&End>,
        ) -> Result<Selected, DatabaseError> {
            let _bounded = end.map(|end| Bounded::new(self, end));
            let prepared = self.bound(query)?;
            // SAFETY: the statement is live.
            if unsafe { sqlite3_stmt_readonly(prepared.0) } == 0 {
                return Err(DatabaseError::Mismatch);
            }
            // SAFETY: the statement is live.
            let columns = unsafe { sqlite3_column_count(prepared.0) };
            let mut rows = Vec::new();
            while prepared.step()? {
                if rows.len() == limit {
                    return Ok(Selected::TooMany);
                }
                let row: Result<Vec<Cell>, _> = (0..columns).map(|at| prepared.cell(at)).collect();
                rows.push(row?);
            }
            Ok(Selected::Rows(rows))
        }

        /// What the setting `name` is; none when this build has none.
        #[cfg(test)]
        pub(super) fn pragma(&self, name: &str) -> Option<Cell> {
            let sql = CString::new(format!("PRAGMA {name}")).expect("no NUL");
            self.first(&sql).expect("a setting")
        }

        /// Starts a write that never ends, as another process's might.
        #[cfg(test)]
        pub(super) fn hold(&self) {
            self.first(c"BEGIN IMMEDIATE").expect("held");
        }
    }
}

thread_local! {
    /// The databases compiled code opened: a `Database` is a place here.
    pub(crate) static DATABASES: RefCell<Vec<Database>> = const { RefCell::new(Vec::new()) };
    /// How many of [`DATABASES`], from the first, this thread's server keeps
    /// from one request to the next: 1 when it was given `--db`, or else 0.
    static KEPT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The `Database` a server gives a compiled `handle`: where [`keep`] put it.
pub(crate) const KEPT_DATABASE: i64 = 0;

/// Makes `database` the one this thread's requests are given, until
/// [`close_kept`]. It must be the thread's first.
pub fn keep(database: Database) {
    DATABASES.with_borrow_mut(|databases| {
        if !databases.is_empty() {
            halt("a server's database isn't its thread's first");
        }
        databases.push(database);
    });
    KEPT.set(1);
}

/// Where the databases a request opens start: after the one kept, if any.
pub(crate) fn kept() -> usize {
    KEPT.get()
}

/// Closes the database [`keep`] took, if any. Threads take turns: the last
/// connection to close removes the `-wal` and `-shm` files, and of two that
/// closed together each could take the other for one still open.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn close_kept() {
    static CLOSING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _closing = CLOSING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    KEPT.set(0);
    DATABASES.with_borrow_mut(|databases| close_since(databases, 0));
}

/// Lends the database [`keep`] took to the caller, who gives it back with
/// [`keep`] before the request ends; `None` when there is none. Compiled code
/// uses it where it is, but `accord serve` may run a request's calls on a
/// thread of their own.
pub fn lend() -> Option<Database> {
    if KEPT.replace(0) == 0 {
        return None;
    }
    DATABASES.with_borrow_mut(Vec::pop)
}

/// Has the database [`keep`] took, if any, wait for a lock only until `end`,
/// or with `None` for as long as one a program opens does.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn bound_kept(end: Option<End>) {
    DATABASES.with_borrow_mut(|databases| {
        if let Some(database) = databases[..kept()].first_mut() {
            database.end = end;
        }
    });
}

/// What `run` gives of the database compiled code holds as `db`.
fn with_database<T>(db: i64, run: impl FnOnce(&Database) -> T) -> T {
    DATABASES.with_borrow(|databases| {
        match usize::try_from(db).ok().and_then(|at| databases.get(at)) {
            Some(database) => run(database),
            None => halt(&format!("no database {db}")),
        }
    })
}

/// An error as compiled code reads it: its place in `DatabaseError` plus 1.
fn status(error: DatabaseError) -> i32 {
    error as i32 + 1
}

/// A `Cell` as compiled code lays one out: the variant's place, then every
/// variant's field, those of the others zero.
#[repr(C)]
struct RawCell {
    variant: i32,
    integer: i64,
    words: *mut Header,
    blob: *mut Header,
}

/// A `Statement` as compiled code lays one out.
#[repr(C)]
struct RawStatement {
    sql: *mut Header,
    params: *mut Header,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(size_of::<RawCell>() == 32 && size_of::<RawStatement>() == 16);

/// The statement of `sql` and `params`.
///
/// # Safety
///
/// `sql` must be a `Text` and `params` a `List<Cell>`.
unsafe fn statement(sql: *const Header, params: *const Header) -> Statement {
    // SAFETY: the caller passes a `Text` and a `List<Cell>`, whose cells
    // hold a `Text` or a `Bytes` where their variant says so.
    unsafe {
        let params = elements::<RawCell>(params)
            .iter()
            .map(|cell| match cell.variant {
                0 => Cell::Null,
                1 => Cell::Integer(cell.integer),
                2 => Cell::Words(borrowed(cell.words)),
                3 => Cell::Blob(elements::<u8>(cell.blob).to_vec()),
                other => halt(&format!("no variant {other} of `Cell`")),
            })
            .collect();
        Statement {
            sql: borrowed(sql),
            params,
        }
    }
}

/// `row` as a new `List<Cell>`.
fn raw_row(row: &[Cell]) -> *mut Header {
    let value = accord_alloc(row.len() as i64, size_of::<RawCell>() as i64);
    // SAFETY: `accord_alloc` gave room for every cell after the header.
    let start = unsafe { value.add(1).cast::<RawCell>() };
    for (at, cell) in row.iter().enumerate() {
        let mut raw = RawCell {
            variant: 0,
            integer: 0,
            words: std::ptr::null_mut(),
            blob: std::ptr::null_mut(),
        };
        match cell {
            Cell::Null => {}
            Cell::Integer(value) => (raw.variant, raw.integer) = (1, *value),
            Cell::Words(text) => (raw.variant, raw.words) = (2, owned(text)),
            Cell::Blob(bytes) => {
                let blob = accord_alloc(bytes.len() as i64, 1);
                // SAFETY: `accord_alloc` gave room for every byte after the
                // header.
                unsafe {
                    std::ptr::copy_nonoverlapping(bytes.as_ptr(), blob.add(1).cast(), bytes.len());
                }
                (raw.variant, raw.blob) = (3, blob);
            }
        }
        // SAFETY: `at` is below the row's length.
        unsafe { start.add(at).write(raw) };
    }
    value
}

/// [`Database::open`] for compiled code: 0 with the `Database` written to
/// `db`, or a [`DatabaseError`]'s place plus 1. `path` stays the caller's.
///
/// # Safety
///
/// `path` must be a `Text`, and `db` writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_open_database(path: *const Header, db: *mut i64) -> i32 {
    // SAFETY: the caller passes a `Text`.
    match Database::open(&unsafe { borrowed(path) }) {
        Ok(database) => {
            let place = DATABASES.with_borrow_mut(|databases| {
                databases.push(database);
                databases.len() as i64 - 1
            });
            // SAFETY: the caller passes somewhere to write.
            unsafe { db.write(place) };
            0
        }
        Err(error) => status(error),
    }
}

/// [`Database::apply`] for compiled code: 0 with the count written to
/// `changes`, or a [`DatabaseError`]'s place plus 1. `statements` stays the
/// caller's.
///
/// # Safety
///
/// `statements` must be a `List<Statement>`, and `changes` writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_apply(
    db: i64,
    statements: *const Header,
    changes: *mut i64,
) -> i32 {
    // SAFETY: the caller passes a `List<Statement>`.
    let statements: Vec<Statement> = unsafe { elements::<RawStatement>(statements) }
        .iter()
        // SAFETY: a `Statement` holds a `Text` and a `List<Cell>`.
        .map(|raw| unsafe { statement(raw.sql, raw.params) })
        .collect();
    match with_database(db, |database| database.apply(&statements)) {
        Ok(count) => {
            // SAFETY: the caller passes somewhere to write.
            unsafe { changes.write(count) };
            0
        }
        Err(error) => status(error),
    }
}

/// [`Database::select`] for compiled code: 0 with the rows, a new
/// `List<List<Cell>>`, written to `rows`; -1 when there are too many; or a
/// [`DatabaseError`]'s place plus 1. `sql` and `params`, the fields of the
/// query's `Statement`, stay the caller's.
///
/// # Safety
///
/// `sql` must be a `Text`, `params` a `List<Cell>`, and `rows` writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn accord_select(
    db: i64,
    sql: *const Header,
    params: *const Header,
    limit: i64,
    rows: *mut *mut Header,
) -> i32 {
    // SAFETY: the caller passes a `Text` and a `List<Cell>`.
    let query = unsafe { statement(sql, params) };
    match with_database(db, |database| database.select(&query, limit)) {
        Ok(Selected::Rows(read)) => {
            // SAFETY: the caller passes somewhere to write.
            unsafe { rows.write(list(read.iter().map(|row| raw_row(row)))) };
            0
        }
        Ok(Selected::TooMany) => -1,
        Err(error) => status(error),
    }
}

/// Where the databases opened from now on start: compiled code takes it when
/// a function that calls `open_database` starts, and gives it to
/// [`accord_databases_release`] when it returns.
#[unsafe(no_mangle)]
pub extern "C" fn accord_databases_mark() -> i64 {
    DATABASES.with_borrow(Vec::len) as i64
}

/// Closes every database opened since `mark`, the last opened first: the
/// function that opened them has returned, and no function gives a
/// `Database` back.
#[unsafe(no_mangle)]
pub extern "C" fn accord_databases_release(mark: i64) {
    let mark = usize::try_from(mark).unwrap_or(0);
    DATABASES.with_borrow_mut(|databases| close_since(databases, mark));
}

/// Closes those of `databases` from the place `mark` on, the last first.
pub fn close_since(databases: &mut Vec<Database>, mark: usize) {
    while databases.len() > mark {
        databases.pop();
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::{
        Cell, DATABASES, Database, DatabaseError, RawCell, RawStatement, Selected, SqlFault,
        Statement, accord_apply, accord_databases_mark, accord_databases_release,
        accord_open_database, accord_select, check_sql, platform, raw_row,
    };
    use crate::{Header, accord_alloc, accord_free, elements, owned};

    /// A folder of its own for one test, removed when dropped.
    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Folder {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "accord-db-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&path).expect("a new folder");
            Folder(path)
        }

        fn file(&self, name: &str) -> String {
            let path = self.0.join(name);
            path.to_str().expect("a path in Unicode").to_string()
        }

        fn open(&self) -> Database {
            Database::open(&self.file("a.db")).expect("opens")
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn sql(sql: &str, params: Vec<Cell>) -> Statement {
        Statement {
            sql: sql.to_string(),
            params,
        }
    }

    fn words(text: &str) -> Cell {
        Cell::Words(text.to_string())
    }

    /// Applies each text as a statement without parameters.
    fn apply(db: &Database, statements: &[&str]) -> Result<i64, DatabaseError> {
        let statements: Vec<Statement> = statements.iter().map(|s| sql(s, vec![])).collect();
        db.apply(&statements)
    }

    fn rows(db: &Database, text: &str) -> Vec<Vec<Cell>> {
        match db.select(&sql(text, vec![]), 100) {
            Ok(Selected::Rows(rows)) => rows,
            other => panic!("{text}: {other:?}"),
        }
    }

    fn fails(db: &Database, text: &str) -> DatabaseError {
        db.select(&sql(text, vec![]), 100).expect_err(text)
    }

    #[test]
    fn sql_is_one_statement_that_leaves_the_connection_alone() {
        for (text, parameters) in [
            ("SELECT 1", 0),
            ("INSERT INTO t VALUES (?, ?)", 2),
            ("SELECT 1;", 0),
            ("SELECT 1 ; -- done\n /* ; */ ;", 0),
            ("SELECT ';?', \";?\", `;?`, [;?] /* ;? */ -- ;?", 0),
            ("SELECT 'it''s; one', ?", 1),
            ("-- first\nSELECT 1", 0),
            ("SELECT begin, a$b FROM t WHERE a OR b", 0),
            ("INSERT OR IGNORE INTO t VALUES ('or rollback')", 0),
            ("INSERT OR /* x */ REPLACE INTO t VALUES (1)", 0),
        ] {
            assert_eq!(check_sql(text), Ok(parameters), "{text}");
        }
        for text in ["", " \n\t", ";", "-- only\n", "/* only */ ;", "/* open"] {
            assert_eq!(check_sql(text), Err(SqlFault::Empty), "{text}");
        }
        for text in [
            "SELECT 1; SELECT 2",
            "SELECT '\\'; DROP TABLE t",
            "SELECT 1 /* */; /* */ x",
            ";SELECT 1",
        ] {
            assert_eq!(check_sql(text), Err(SqlFault::Several), "{text}");
        }
        for word in super::FORBIDDEN {
            for text in [
                word.to_string(),
                format!("{} x", word.to_lowercase()),
                format!("/* a */ -- b\n\u{FEFF}{word}"),
            ] {
                assert_eq!(check_sql(&text), Err(SqlFault::Forbidden(word)), "{text}");
            }
        }
        for text in [
            "INSERT OR ROLLBACK INTO t VALUES (1)",
            "update or/**/rollback t SET a = 1",
        ] {
            assert_eq!(check_sql(text), Err(SqlFault::OrRollback), "{text}");
        }
        assert_eq!(check_sql("SELECT 1\0"), Err(SqlFault::Nul));
        for text in ["SELECT 'a", "SELECT \"a", "SELECT `a", "SELECT [a; x"] {
            assert_eq!(check_sql(text), Err(SqlFault::Open), "{text}");
        }
        for name in ["?1", ":a", "@a", "$a", ":"] {
            assert_eq!(
                check_sql(&format!("SELECT {name}")),
                Err(SqlFault::Parameter(name.to_string()))
            );
        }
    }

    #[test]
    fn a_connection_starts_with_its_settings() {
        let folder = Folder::new();
        let db = folder.open();
        for (setting, want) in [
            ("journal_mode", words("wal")),
            ("synchronous", Cell::Integer(2)),
            ("foreign_keys", Cell::Integer(1)),
            ("trusted_schema", Cell::Integer(0)),
            ("journal_size_limit", Cell::Integer(67_108_864)),
            ("busy_timeout", Cell::Integer(5000)),
        ] {
            assert_eq!(db.connection.pragma(setting), Some(want), "{setting}");
        }
        assert!(matches!(
            db.connection.pragma("mmap_size"),
            None | Some(Cell::Integer(0))
        ));
        // The functions that read a setting can't change one.
        for text in [
            "SELECT * FROM pragma_foreign_keys(0)",
            "SELECT * FROM pragma_synchronous(0)",
            "SELECT * FROM pragma_journal_mode('delete')",
            "SELECT * FROM pragma_trusted_schema(1)",
        ] {
            assert_eq!(fails(&db, text), DatabaseError::Failed, "{text}");
        }
        assert_eq!(fails(&db, "EXPLAIN SELECT 1"), DatabaseError::Mismatch);
        // A name in double quotes isn't read as a text.
        assert_eq!(
            fails(&db, "SELECT \"no such column\""),
            DatabaseError::Failed
        );
        assert_eq!(
            fails(&db, "SELECT load_extension('x')"),
            DatabaseError::Failed
        );
    }

    #[test]
    fn only_a_path_to_a_database_opens() {
        let folder = Folder::new();
        for path in ["", ":memory:", "file:a.db", "FILE:a.db?mode=memory", "a\0b"] {
            assert_eq!(
                Database::open(path).err(),
                Some(DatabaseError::Unavailable),
                "{path}"
            );
        }
        for path in [folder.file(""), folder.file("missing/a.db")] {
            assert_eq!(
                Database::open(&path).err(),
                Some(DatabaseError::Unavailable),
                "{path}"
            );
        }
        let text = folder.file("text.db");
        std::fs::write(&text, "this is not a database, only text\n".repeat(100)).expect("written");
        assert_eq!(
            Database::open(&text).err(),
            Some(DatabaseError::Corrupt),
            "a file of text"
        );
        assert!(Database::open(&folder.file("ñ 数据.db")).is_ok());
        assert!(folder.0.join("ñ 数据.db").exists());
    }

    #[test]
    fn every_kind_of_cell_comes_back_after_reopening() {
        let folder = Folder::new();
        let row = vec![
            Cell::Null,
            Cell::Integer(i64::MIN),
            Cell::Integer(i64::MAX),
            words(""),
            words("ñ\u{2FFFF}'; DROP TABLE t; --"),
            Cell::Blob(vec![]),
            Cell::Blob(vec![0, 255, 0]),
        ];
        let db = folder.open();
        let made = db.apply(&[
            sql("CREATE TABLE t (a, b, c, d, e, f, g)", vec![]),
            sql("INSERT INTO t VALUES (?, ?, ?, ?, ?, ?, ?)", row.clone()),
        ]);
        assert_eq!(made, Ok(1));
        drop(db);
        assert!(
            !folder.0.join("a.db-wal").exists(),
            "closed with nothing left"
        );
        let db = folder.open();
        assert_eq!(rows(&db, "SELECT * FROM t"), [row]);
        assert_eq!(
            rows(&db, "SELECT typeof(d), typeof(f) FROM t"),
            [[words("text"), words("blob")]],
            "an empty value isn't NULL"
        );
    }

    #[test]
    fn a_value_a_cell_cannot_hold_is_a_mismatch() {
        let folder = Folder::new();
        let db = folder.open();
        for text in [
            "SELECT 1.5",
            "SELECT 1, CAST(x'FF' AS TEXT)",
            "SELECT 'a' || char(0) || 'b'",
            "SELECT char(196608)",
        ] {
            assert_eq!(fails(&db, text), DatabaseError::Mismatch, "{text}");
        }
        apply(&db, &["CREATE TABLE t (a)"]).expect("made");
        let nul = sql("INSERT INTO t VALUES (?)", vec![words("a\0b")]);
        assert_eq!(db.apply(&[nul]), Err(DatabaseError::Mismatch));
        assert_eq!(
            db.select(&sql("SELECT ?", vec![words("\0")]), 1),
            Err(DatabaseError::Mismatch)
        );
        let blob = sql("INSERT INTO t VALUES (?)", vec![Cell::Blob(vec![0])]);
        assert_eq!(db.apply(&[blob]), Ok(1), "bytes may hold a zero");
    }

    #[test]
    fn a_refused_statement_undoes_the_whole_transaction() {
        let folder = Folder::new();
        let db = folder.open();
        apply(
            &db,
            &[
                "CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT UNIQUE, n INTEGER CHECK (n > 0))",
                "CREATE TABLE u (t INTEGER REFERENCES t DEFERRABLE INITIALLY DEFERRED)",
                "CREATE TABLE r (a UNIQUE ON CONFLICT ROLLBACK)",
                "INSERT INTO t VALUES (1, 'a', 1)",
                "INSERT INTO r VALUES (1)",
            ],
        )
        .expect("made");
        for (second, error) in [
            ("INSERT INTO t VALUES (1, 'c', 1)", DatabaseError::Duplicate),
            ("INSERT INTO t VALUES (3, 'a', 1)", DatabaseError::Duplicate),
            (
                "INSERT INTO t VALUES (3, 'c', 0)",
                DatabaseError::Constraint,
            ),
            // The commit refuses it.
            ("INSERT INTO u VALUES (9)", DatabaseError::Constraint),
            // SQLite ends the transaction itself.
            ("INSERT INTO r VALUES (1)", DatabaseError::Duplicate),
            ("INSERT INTO missing VALUES (1)", DatabaseError::Failed),
            ("INSERT INTO", DatabaseError::Failed),
            ("PRAGMA user_version = 3", DatabaseError::Mismatch),
            ("INSERT INTO t VALUES (?, 'c', 1)", DatabaseError::Mismatch),
        ] {
            let applied = apply(&db, &["INSERT INTO t VALUES (2, 'b', 1)", second]);
            assert_eq!(applied, Err(error), "{second}");
            assert_eq!(rows(&db, "SELECT id FROM t"), [[Cell::Integer(1)]]);
        }
        assert_eq!(
            apply(&db, &["INSERT INTO t VALUES (2, 'b', 1)"]),
            Ok(1),
            "the connection works on"
        );
    }

    #[test]
    fn changes_count_the_rows_each_statement_changed() {
        let folder = Folder::new();
        let db = folder.open();
        assert_eq!(apply(&db, &[]), Ok(0));
        let applied = apply(
            &db,
            &[
                "CREATE TABLE t (a)",
                "INSERT INTO t VALUES (1), (2), (3)",
                "CREATE TABLE u (a)",
                "SELECT a FROM t",
                "UPDATE t SET a = 0 WHERE a > 1",
                "DELETE FROM t WHERE a = 9",
                "INSERT INTO u VALUES (1) RETURNING a",
            ],
        );
        assert_eq!(applied, Ok(6));
    }

    #[test]
    fn a_query_reads_only_and_up_to_its_limit() {
        let folder = Folder::new();
        let db = folder.open();
        apply(
            &db,
            &["CREATE TABLE t (a)", "INSERT INTO t VALUES (1), (2)"],
        )
        .expect("made");
        let all = sql("SELECT a FROM t", vec![]);
        assert_eq!(db.select(&all, 1), Ok(Selected::TooMany));
        assert_eq!(db.select(&all, 0), Ok(Selected::TooMany));
        for limit in [2, 3, i64::MAX] {
            let read = db.select(&all, limit);
            assert!(
                matches!(&read, Ok(Selected::Rows(rows)) if rows.len() == 2),
                "{read:?}"
            );
        }
        assert_eq!(db.select(&all, -1), Err(DatabaseError::Mismatch));
        let none = sql("SELECT a FROM t WHERE a = ?", vec![Cell::Integer(9)]);
        assert_eq!(db.select(&none, 0), Ok(Selected::Rows(vec![])));
        for text in [
            "DELETE FROM t",
            "INSERT INTO t VALUES (3) RETURNING a",
            "WITH a AS (SELECT 3) INSERT INTO t SELECT * FROM a",
            "VALUES (1)",
            "SELECT 1; DELETE FROM t",
            "SELECT ?",
        ] {
            assert_eq!(fails(&db, text), DatabaseError::Mismatch, "{text}");
        }
        assert_eq!(rows(&db, "SELECT count(*) FROM t"), [[Cell::Integer(2)]]);
    }

    /// [`check_sql`] refuses these before SQLite sees them; preparing one
    /// refuses it too.
    #[test]
    fn a_second_statement_is_refused_when_prepared() {
        let folder = Folder::new();
        let db = folder.open();
        for text in ["SELECT 1; SELECT 2", "SELECT 1; nonsense", ""] {
            assert_eq!(
                db.connection.select(&sql(text, vec![]), 9, None),
                Err(DatabaseError::Mismatch),
                "{text}"
            );
        }
        assert_eq!(rows(&db, "SELECT 1; /* a */ ; -- b"), [[Cell::Integer(1)]]);
    }

    #[test]
    fn each_result_code_has_its_error() {
        for (code, error) in [
            (1555, DatabaseError::Duplicate),
            (2067, DatabaseError::Duplicate),
            (19, DatabaseError::Constraint),
            (787, DatabaseError::Constraint),
            (5, DatabaseError::Busy),
            (517, DatabaseError::Busy),
            (6, DatabaseError::Busy),
            (14, DatabaseError::Unavailable),
            (8, DatabaseError::Unavailable),
            (11, DatabaseError::Corrupt),
            (26, DatabaseError::Corrupt),
            (13, DatabaseError::Full),
            (1, DatabaseError::Failed),
            (10, DatabaseError::Failed),
        ] {
            assert_eq!(platform::mapped(code), error, "{code}");
        }
    }

    /// Frees a `List<Cell>` and what its cells hold.
    fn free_row(row: *mut Header) {
        // SAFETY: the runtime made the row, and it is freed once.
        unsafe {
            for cell in elements::<RawCell>(row) {
                for held in [cell.words, cell.blob] {
                    if !held.is_null() {
                        accord_free(held);
                    }
                }
            }
            accord_free(row);
        }
    }

    #[test]
    fn compiled_code_reads_what_it_applied_and_closes_what_it_opened() {
        let folder = Folder::new();
        let path = owned(&folder.file("a.db"));
        let held = || DATABASES.with_borrow(Vec::len) as i64;
        let open = || {
            let mut db = -1;
            // SAFETY: `path` is a `Text`, `db` writable.
            assert_eq!(unsafe { accord_open_database(path, &mut db) }, 0);
            db
        };
        let outer = accord_databases_mark();
        let kept = open();
        let inner = accord_databases_mark();
        assert_eq!((open(), open()), (kept + 1, kept + 2));
        accord_databases_release(inner);
        assert_eq!(held(), inner);

        let row = vec![
            words("a"),
            Cell::Blob(vec![]),
            Cell::Null,
            Cell::Integer(-1),
        ];
        let made = [
            ("CREATE TABLE t (a, b, c, d)", vec![]),
            ("INSERT INTO t VALUES (?, ?, ?, ?)", row.clone()),
        ];
        let statements = accord_alloc(2, size_of::<RawStatement>() as i64);
        let (mut changes, mut read) = (-1, std::ptr::null_mut());
        // SAFETY: each value is laid out as compiled code lays it out, and
        // freed once.
        unsafe {
            let start = statements.add(1).cast::<RawStatement>();
            for (at, (text, params)) in made.iter().enumerate() {
                start.add(at).write(RawStatement {
                    sql: owned(text),
                    params: raw_row(params),
                });
            }
            assert_eq!(accord_apply(kept, statements, &mut changes), 0);
            assert_eq!(changes, 1);
            assert_eq!(
                accord_apply(kept, statements, &mut changes),
                DatabaseError::Failed as i32 + 1,
                "the table is there already"
            );
            for raw in elements::<RawStatement>(statements) {
                accord_free(raw.sql);
                free_row(raw.params);
            }
            accord_free(statements);

            let (query, none) = (owned("SELECT * FROM t"), raw_row(&[]));
            assert_eq!(accord_select(kept, query, none, 0, &mut read), -1);
            assert_eq!(
                accord_select(kept, query, none, -1, &mut read),
                DatabaseError::Mismatch as i32 + 1
            );
            assert!(read.is_null());
            assert_eq!(accord_select(kept, query, none, 1, &mut read), 0);
            for got in elements::<*mut Header>(read) {
                assert_eq!(super::statement(query, *got).params, row);
                free_row(*got);
            }
            accord_free(read);
            accord_free(query);
            free_row(none);
            accord_free(path);
        }
        accord_databases_release(outer);
        assert_eq!(held(), outer);
        std::fs::remove_file(folder.0.join("a.db")).expect("no handle holds it");
        accord_databases_release(outer + 5);
        assert_eq!(held(), outer, "a mark past the end releases nothing");
    }

    /// Each changes the new file to WAL, which SQLite refuses at once while
    /// another does.
    #[test]
    fn a_new_database_opens_from_eight_threads_at_once() {
        for round in 0..20 {
            let folder = Folder::new();
            let path = folder.file("new.db");
            let together = std::sync::Barrier::new(8);
            std::thread::scope(|scope| {
                for _ in 0..8 {
                    scope.spawn(|| {
                        together.wait();
                        let opened = Database::open(&path);
                        assert_eq!(opened.err(), None, "round {round}");
                    });
                }
            });
        }
    }

    /// A request waits for a lock until its deadline, not for the 5 seconds
    /// `accord run` does, and its connection works on after.
    #[test]
    fn a_wait_for_a_lock_ends_at_the_request_s_deadline() {
        use std::time::{Duration, Instant};
        let folder = Folder::new();
        let (holder, mut waiter) = (folder.open(), folder.open());
        apply(&holder, &["CREATE TABLE t (a)"]).expect("made");
        holder.hold();
        let started = Instant::now();
        waiter.end = Some(Box::new(move || started + Duration::from_millis(200)));
        let held = apply(&waiter, &["INSERT INTO t VALUES (1)"]);
        let took = started.elapsed();
        assert_eq!(held, Err(DatabaseError::Busy));
        assert!(took >= Duration::from_millis(150), "{took:?}");
        assert!(took < Duration::from_millis(1500), "{took:?}");
        assert_eq!(
            waiter.connection.pragma("busy_timeout"),
            Some(Cell::Integer(5000))
        );
        let frees = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            drop(holder);
        });
        waiter.end = Some(Box::new(|| Instant::now() + Duration::from_secs(20)));
        let waited = apply(&waiter, &["INSERT INTO t VALUES (1)"]);
        assert_eq!(waited, Ok(1), "a lock let go in time is taken");
        frees.join().expect("lets go");
    }

    #[test]
    fn a_database_held_by_another_connection_is_busy() {
        let folder = Folder::new();
        let (holder, waiter) = (folder.open(), folder.open());
        apply(&holder, &["CREATE TABLE t (a)"]).expect("made");
        holder.hold();
        let started = std::time::Instant::now();
        assert_eq!(
            apply(&waiter, &["INSERT INTO t VALUES (1)"]),
            Err(DatabaseError::Busy)
        );
        assert!(started.elapsed() >= std::time::Duration::from_secs(4));
        drop(holder);
        assert_eq!(apply(&waiter, &["INSERT INTO t VALUES (1)"]), Ok(1));
    }
}
