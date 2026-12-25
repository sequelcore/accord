# Use a database

**Status: experimental and unstable until the first release.** A program
stores values in a [SQLite](https://sqlite.org) file and reads them back,
with nothing to install beside it.

## Store and read values

This program signs a guest book. It stores a name, refuses one already
there, and prints how many guests have signed.

```accord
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
runtime fn write_stdout(text: Text) -> Bool / { stdout }

fn main(args: List<Text>) -> i32 / { stdout, files_read, files_write, database_read, database_write }
{
    if length(args) != 1 {
        2
    } else {
        match open_database(path: "guests.db") {
            | NotOpened(error: _) => 3
            | Connected(db)       => {
                match sign(db: db, name: args[0]) {
                    | RolledBack(error: e)  => if e == Duplicate { 1 } else { 3 }
                    | Committed(changes: _) => if write_stdout(text: guests(db)) and write_stdout(text: "\n") { 0 } else { 3 }
                }
            }
        }
    }
}

fn sign(db: Database, name: Text) -> Applied / { database_write }
{
    let table = Statement { sql: "CREATE TABLE IF NOT EXISTS guests (name TEXT PRIMARY KEY) STRICT", params: [] }
    let guest = Statement { sql: "INSERT INTO guests (name) VALUES (?)", params: [Words(value: name)] }
    apply(db: db, statements: [table, guest])
}

/// How many guests have signed, as digits.
fn guests(db: Database) -> Text / { database_read }
{
    match select(db: db, query: Statement { sql: "SELECT name FROM guests", params: [] }, limit: 1000) {
        | Rows(rows)            => decimal(length(rows))
        | TooMany               => "more than 1000"
        | QueryFailed(error: _) => "an unknown number"
    }
}
```

Save it as `guests.accord` and run it:

```
$ accord run guests.accord Ada
1
$ accord run guests.accord Ben
2
$ accord run guests.accord Ada
```

The last run prints nothing and exits 1: `Ada` is already in the file, so
the primary key refuses it.

Declare the types and functions exactly as above. `open_database` needs
`Database`, `OpenedDatabase` and `DatabaseError`. `apply` and `select` need
`Statement` and `Cell`, and their own result.
[`conformance/programs/db-counts`](../conformance/programs/db-counts) is a
larger program: it keeps the line, word and byte counts of its inputs. A
program that [serves requests](serve.md#store-results) is given a database
instead of opening one.

## Open a database

`open_database(path)` opens the file at `path`, relative to the folder the
program runs in, and makes it when there is none. It needs `files_read` and
`files_write`, since SQLite does both.

- The function that opens a database owns it, as it owns
  [an open file](effects.md#who-owns-an-open-input). It can pass the
  `Database` down and never give it back. When the function returns, the
  databases it opened close, the last one opened first.
- An empty path, `:memory:`, a path that starts with `file:` or one that
  holds NUL gives `NotOpened(Unavailable)`. SQLite would take these for a
  temporary database or a URI, not for a file.
- A file that isn't a database gives `NotOpened(Corrupt)`.

Each connection uses the same settings, which a program can't change:

| Setting | Effect |
| --- | --- |
| `journal_mode = WAL` | Readers don't wait for a writer. While the database is open, two more files sit beside it, `<path>-wal` and `<path>-shm`. The file must be on a local disk |
| `synchronous = FULL` | A committed change is synced to the disk before `apply` returns |
| `foreign_keys = ON` | A `REFERENCES` clause is enforced |
| `busy_timeout = 5000` | A write waits about 5 seconds for another connection's, then gives `Busy` |
| `trusted_schema = OFF`, and SQLite's defensive mode | What a file's own schema can do is limited, so opening a file from elsewhere is safer |

## Write with `apply`

`apply(db, statements)` runs the statements in order, in one transaction. It
gives `Committed(changes)` once all of them are on the disk, with the number
of rows they inserted, updated or deleted. On any error it gives
`RolledBack(error)`, and the database is as it was before the call.

- There is no way to hold a transaction open between two calls, so a
  function that returns early leaves nothing half done.
- If the process dies during `apply`, the next program to open the file finds
  none of that call's changes.
- To act on what is stored without a race, let the statement decide: a
  `PRIMARY KEY` or `UNIQUE` column refuses a second row with `Duplicate`,
  where a `select` followed by an `apply` could both pass in two processes.

`apply` needs `database_write`, and doesn't permit `select`.

## Read with `select`

`select(db, query, limit)` gives `Rows(rows)`, each row a list of cells in the
query's column order. More than `limit` rows give `TooMany` and no rows, and
SQLite stops at the first one past the limit. A `limit` below 0 is a
`Mismatch`.

The query must start with `SELECT` or `WITH` and only read. A `WITH` that
starts an `INSERT` gives `QueryFailed(Mismatch)` and changes nothing.
`select` needs `database_read`, and doesn't permit `apply`.

## SQL is a literal

The `sql` of a `Statement` must be a text literal, or the program is
rejected before anything is proved. A value reaches SQLite only through
`params`, one for each `?`, in order. So no input can become SQL, whatever it
spells.

The compiler also rejects SQL that:

- holds no statement, more than one, or NUL. A trigger's body holds `;`, so
  no program makes a trigger;
- starts with `ATTACH`, `DETACH`, `PRAGMA`, `EXPLAIN`, `BEGIN`, `COMMIT`,
  `END`, `ROLLBACK`, `SAVEPOINT`, `RELEASE`, `VACUUM` or `REINDEX`, or holds
  `OR ROLLBACK`: the runtime manages the connection and its transaction;
- has a numbered or a named parameter, such as `?1` or `:name`.

It doesn't read the SQL further. A misspelled table, or a number of `params`
other than the number of `?`, shows when the statement runs.

## Values

| `Cell` | SQLite |
| --- | --- |
| `Null` | `NULL` |
| `Integer(value)` | `INTEGER`, every `i64` exactly |
| `Words(value)` | `TEXT` in UTF-8 |
| `Blob(value)` | `BLOB`; an empty one stays a `BLOB`, not `NULL` |

What a `Cell` can't hold exactly is a `Mismatch`, never a rounded or replaced
value:

- Storing a text that holds NUL, and reading one that holds NUL or a
  character beyond U+2FFFF.
- Reading a `REAL`. Store an amount as an integer of its smallest unit.

SQLite converts what it is given to a column's type unless the table is
`STRICT`: in an ordinary table, the text `"12"` in an `INTEGER` column becomes
the integer 12. End each `CREATE TABLE` with `STRICT`, so that a value of
another type is a `Constraint` error or converts without loss.

## Errors

| `DatabaseError` | When |
| --- | --- |
| `Duplicate` | A row repeats a `PRIMARY KEY` or a `UNIQUE` value |
| `Constraint` | A row breaks a `CHECK`, `NOT NULL`, `REFERENCES` or `STRICT` rule |
| `Busy` | Another connection held the database for longer than the wait |
| `Unavailable` | The path doesn't name a file that can be opened, or the database can't be written |
| `Corrupt` | The file isn't a SQLite database, or is damaged |
| `Full` | There is no room to write |
| `Mismatch` | The statement, its number of `params`, a value or the limit isn't one Accord admits |
| `Failed` | Anything else, such as SQL that doesn't parse or a table that doesn't exist |

## Three executors

`accord run`, the TypeScript that `accord build` writes and native
executables give the same results, and each opens the files the others
write.

- `accord run` and native executables carry their own SQLite.
- The TypeScript uses the one in Node, through `node:sqlite`, and needs
  Node 24.16 or newer ([TypeScript](typescript.md#databases)).
- SQLite can hold text that isn't UTF-8, which only another program could
  have stored. `accord run` and native code give `Mismatch` for it. Node
  replaces the invalid bytes with U+FFFD before the runtime sees them, so
  there it reads as `Words`.
- The browser playground checks a program that uses a database. It has no
  SQLite, so it can't run one.

## What it trusts

The proofs cover what the program does with every result a call can give, each
error included. They say nothing of SQLite, of the SQL inside a literal or of
what a table holds: a row another program stored can hold anything, so match
on every `Cell`. The runtime and SQLite are trusted, as the rest of the
[runtime](effects.md#runtime-declarations) is.
[`tests/database.rs`](../crates/accord/tests/database.rs) runs the same
programs through all three executors, kills a process inside `apply` and
compares what each one reads afterwards. [What a whole application
proves](application.md) draws the same line through a service, its database and
its page.
