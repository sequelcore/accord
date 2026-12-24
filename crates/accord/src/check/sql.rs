//! A `Statement`'s SQL is a text literal, so no value a program computes can
//! become SQL: a value reaches a database only as a parameter. Each literal
//! is checked here as the runtime checks it again before SQLite reads it.

use crate::Diagnostic;
use crate::syntax::{Body, Expr, Function, Machine, Program, Record, Type};

/// The record `apply` and `select` take, as the runtime provides it.
const STATEMENT: &str = "Statement";

/// Whether `record` is declared as the runtime provides `Statement`.
fn is_statement(record: &Record) -> bool {
    let fields = [
        ("sql", Type::Text),
        ("params", Type::List(Box::new(Type::Enum("Cell".into())))),
    ];
    record.name == STATEMENT
        && record.fields.len() == fields.len()
        && record
            .fields
            .iter()
            .zip(&fields)
            .all(|((name, ty), (want, want_ty))| name == want && ty == want_ty)
}

/// Whether the program holds statements: it declares `apply` or `select`, or
/// `Statement` itself.
fn holds_statements(program: &Program) -> bool {
    program
        .functions
        .iter()
        .any(|f| matches!(f.body, Body::Runtime) && matches!(f.name.as_str(), "apply" | "select"))
        || program.records.iter().any(is_statement)
}

/// Checks the SQL of each `Statement` the program builds, or gives why one
/// is rejected, with the file it is in.
pub(super) fn check(program: &Program) -> Result<(), (Diagnostic, usize)> {
    if !holds_statements(program) {
        return Ok(());
    }
    // A machine's `next` builds its state without naming a record.
    if let Some(machine) = program.machines.iter().find(|m| m.name == STATEMENT) {
        let message = format!(
            "`{STATEMENT}` is the record a database is given, so a machine can't have its name"
        );
        return Err((Diagnostic::new(machine.line, message), machine.file));
    }
    let functions = program
        .functions
        .iter()
        .chain(program.machines.iter().flat_map(Machine::members));
    for function in functions {
        for expr in exprs(function) {
            within(expr).map_err(|d| (d, function.file))?;
        }
    }
    for machine in &program.machines {
        for clause in &machine.invariants {
            within(&clause.expr).map_err(|d| (d, machine.file))?;
        }
    }
    for example in &program.examples {
        for expr in example.args.iter().map(|(_, arg)| arg) {
            within(expr).map_err(|d| (d, example.file))?;
        }
        within(&example.expected).map_err(|d| (d, example.file))?;
    }
    for example in &program.machine_examples {
        for expr in example.steps.iter().chain([&example.gives]) {
            within(expr).map_err(|d| (d, example.file))?;
        }
    }
    Ok(())
}

/// The expressions of `function`'s clauses and body.
fn exprs(function: &Function) -> Vec<&Expr> {
    let mut out: Vec<&Expr> = function.clauses.iter().map(|c| &c.expr).collect();
    match &function.body {
        Body::Runtime | Body::Fold(_) => {}
        Body::Expr(body) => out.push(body),
        Body::Decide(rows, _) => {
            for row in rows {
                out.extend(&row.condition);
                out.push(&row.result);
            }
        }
    }
    out
}

/// Checks each `Statement` built in `expr`, itself included.
fn within(expr: &Expr) -> Result<(), Diagnostic> {
    if let Expr::Record(name, fields, line) = expr
        && name == STATEMENT
        && let Some((_, sql)) = fields.iter().find(|(field, _)| field == "sql")
    {
        literal(sql, *line)?;
    }
    expr.children().into_iter().try_for_each(within)
}

/// Checks that `sql`, of the `Statement` on `line`, is a literal that holds
/// a statement a program may run.
fn literal(sql: &Expr, line: usize) -> Result<(), Diagnostic> {
    let Expr::Text(text, line) = sql else {
        return Err(Diagnostic::new(
            line,
            "a `Statement`'s `sql` must be a text literal: write `?` for each value and give the values in `params`",
        ));
    };
    accord_runtime::db::check_sql(text)
        .map(drop)
        .map_err(|fault| Diagnostic::new(*line, format!("a `Statement`'s `sql` {fault}")))
}

#[cfg(test)]
mod tests {
    const DECLARED: &str = "runtime type Database
enum Cell { Null, Integer(value: i64), Words(value: Text), Blob(value: Bytes) }
record Statement { sql: Text, params: List<Cell> }
enum DatabaseError { Duplicate, Constraint, Busy, Unavailable, Corrupt, Full, Mismatch, Failed }
enum OpenedDatabase { Connected(db: Database), NotOpened(error: DatabaseError) }
enum Applied { Committed(changes: i64), RolledBack(error: DatabaseError) }
runtime fn open_database(path: Text) -> OpenedDatabase / { files_read, files_write }
runtime fn apply(db: Database, statements: List<Statement>) -> Applied / { database_write }
";

    fn checked(source: &str) -> Result<(), String> {
        let sources =
            crate::Sources::files(vec![("main.accord".into(), format!("{DECLARED}{source}"))]);
        crate::package::program_of(&sources)
            .map(drop)
            .map_err(|fault| format!("{fault:?}"))
    }

    fn statement(sql: &str) -> Result<(), String> {
        checked(&format!(
            "fn made(name: Text) -> Statement {{ Statement {{ sql: {sql}, params: [] }} }}"
        ))
    }

    #[test]
    fn sql_is_a_literal() {
        assert_eq!(statement("\"DELETE FROM t WHERE a = ';' -- ;\""), Ok(()));
        for sql in [
            "name",
            "\"DELETE FROM \" + name",
            "\"DELETE \" + \"FROM t\"",
        ] {
            let fault = statement(sql).expect_err(sql);
            assert!(fault.contains("must be a text literal"), "{sql}: {fault}");
        }
        let fault = checked(
            "fn made(name: Text) -> Statement
{
    let sql = \"DELETE FROM t\"
    Statement { sql: sql, params: [] }
}",
        )
        .expect_err("a name");
        assert!(fault.contains("must be a text literal"), "{fault}");
    }

    #[test]
    fn a_literal_holds_one_statement_a_program_may_run() {
        for sql in [
            "",
            " -- nothing",
            "DELETE FROM t; DELETE FROM u",
            "pragma foreign_keys = OFF",
            "/* x */ BEGIN",
            "ATTACH ? AS other",
            "INSERT OR ROLLBACK INTO t VALUES (1)",
            "DELETE FROM t WHERE a = :a",
        ] {
            let fault = statement(&format!("\"{sql}\"")).expect_err(sql);
            assert!(fault.contains("a `Statement`'s `sql` "), "{sql}: {fault}");
        }
    }

    #[test]
    fn a_statement_in_a_list_or_a_clause_is_checked() {
        for source in [
            "fn made(sql: Text) -> List<Statement>
{ [Statement { sql: \"DELETE FROM t\", params: [] }, Statement { sql: sql, params: [] }] }",
            "fn made(sql: Text) -> Statement
    ensures result == Statement { sql: sql, params: [] }
{ Statement { sql: \"DELETE FROM t\", params: [] } }",
        ] {
            let fault = checked(source).expect_err(source);
            assert!(
                fault.contains("must be a text literal"),
                "{source}: {fault}"
            );
        }
    }

    #[test]
    fn a_database_stays_in_the_function_that_opened_it() {
        let fault = checked(
            "fn made(path: Text) -> OpenedDatabase / { files_read, files_write }
{ open_database(path: path) }",
        )
        .expect_err("escapes");
        assert!(
            fault.contains("a database stays in the function that opened it"),
            "{fault}"
        );
    }
}
