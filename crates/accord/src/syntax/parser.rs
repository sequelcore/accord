//! The parser: tokens to a [`Program`].

use super::token::{Token, tokenize};
use super::{Program, RuntimeType, Site};
use crate::Diagnostic;

pub(super) struct Parser<'a> {
    function_names: Option<&'a mut Vec<(String, usize, usize)>>,
    pub(super) source: Vec<&'a str>,
    pub(super) tokens: Vec<(Token, usize, usize)>,
    pub(super) pos: usize,
    /// How deep the parser is in nested expressions.
    pub(super) nesting: usize,
}

impl Parser<'_> {
    // Only the editor requests source positions. A normal check never
    // collects an index or changes the syntax tree that evidence hashes.
    pub(super) fn record_function(&mut self, index: usize) {
        if let Some(names) = &mut self.function_names
            && let Some((Token::Word(name), line, column)) = self.tokens.get(index)
        {
            names.push((name.clone(), *line, *column));
        }
    }

    pub(super) fn line(&self) -> usize {
        self.tokens
            .get(self.pos)
            .or(self.tokens.last())
            .map_or(1, |t| t.1)
    }

    pub(super) fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos).map(|t| &t.0)
    }

    pub(super) fn at_word(&self, word: &str) -> bool {
        matches!(self.peek(), Some(Token::Word(w)) if w == word)
    }

    pub(super) fn at_sym(&self, sym: &str) -> bool {
        matches!(self.peek(), Some(Token::Sym(s)) if *s == sym)
    }

    pub(super) fn error<T>(&self, message: impl Into<String>) -> Result<T, Diagnostic> {
        Err(Diagnostic::new(self.line(), message))
    }

    pub(super) fn expect_sym(&mut self, sym: &str) -> Result<(), Diagnostic> {
        if self.at_sym(sym) {
            self.pos += 1;
            Ok(())
        } else {
            self.error(format!("expected `{sym}`"))
        }
    }

    pub(super) fn expect_word(&mut self, word: &str) -> Result<(), Diagnostic> {
        if self.at_word(word) {
            self.pos += 1;
            Ok(())
        } else {
            self.error(format!("expected `{word}`"))
        }
    }

    pub(super) fn name(&mut self) -> Result<String, Diagnostic> {
        match self.peek() {
            Some(Token::Word(w)) if !is_keyword(w) => {
                let w = w.clone();
                self.pos += 1;
                Ok(w)
            }
            _ => self.error("expected a name"),
        }
    }

    /// The source text from the current token to the end of its line,
    /// without a trailing comment, with the token's line.
    pub(super) fn rest_of_line(&self) -> (String, usize) {
        let (line, column) = (self.tokens[self.pos].1, self.tokens[self.pos].2);
        let text = self.source[line - 1][column..]
            .split("//")
            .next()
            .unwrap_or_default()
            .trim();
        (text.to_string(), line)
    }

    /// A clause's text, from token `start` to the end of the expression just
    /// parsed when it ends on the clause's first line, so whatever follows on
    /// that line is left out; otherwise that first line, as `rest_of_line`
    /// gives it.
    pub(super) fn clause_text(&self, start: usize, first_line: String) -> String {
        if self.tokens[self.pos - 1].1 == self.tokens[start].1 {
            self.text_since(start)
        } else {
            first_line
        }
    }

    /// The source text of tokens `start..self.pos`: on each of their lines,
    /// from its first token to its last, so comments are left out, and the
    /// lines joined by spaces.
    pub(super) fn text_since(&self, start: usize) -> String {
        self.tokens[start..self.pos]
            .chunk_by(|a, b| a.1 == b.1)
            .map(|line| self.on_line(&line[0], &line[line.len() - 1]))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// The source text from token `first` to token `last`, on one line.
    fn on_line(&self, first: &(Token, usize, usize), last: &(Token, usize, usize)) -> &str {
        let len = match &last.0 {
            Token::Word(w) => w.len(),
            Token::Sym(s) => s.len(),
            Token::Str(_, width) => *width,
        };
        &self.source[first.1 - 1][first.2..last.2 + len]
    }

    pub(super) fn site(&self, start: usize) -> Site {
        Site {
            width: None,
            text: self.text_since(start),
            line: self.tokens[start].1,
            call: None,
        }
    }
}

pub(crate) fn is_keyword(word: &str) -> bool {
    matches!(
        word,
        "fn" | "enum"
            | "example"
            | "pub"
            | "intent"
            | "open"
            | "when"
            | "in"
            | "requires"
            | "ensures"
            | "decide"
            | "otherwise"
            | "if"
            | "else"
            | "true"
            | "false"
            | "and"
            | "or"
            | "not"
            | "implies"
            | "result"
            | "all"
            | "any"
            | "count"
            | "length"
            | "decimal"
            | "slice"
            | "starts_with"
            | "indices"
            | "match"
            | "let"
            | "runtime"
            | "fold"
            | "import"
    )
}

/// Parses every enum, record, function, machine and example in `source`, a
/// file on its own, which imports nothing.
pub(crate) fn parse(source: &str) -> Result<Program, Diagnostic> {
    let (program, imports) = parse_file(source, &[])?;
    match imports.first() {
        Some((name, line)) => Err(Diagnostic::new(
            *line,
            format!(
                "a file that imports `{name}` is checked with its package: check its folder, whose `accord.toml` lists `{name}`"
            ),
        )),
        None => Ok(program),
    }
}

/// Parses a file of a package that depends on `dependencies`: the packages
/// its `import` lines name, each with its line, and its declarations, in
/// which `name.declaration` reaches an imported package's declaration.
pub(crate) fn parse_file(
    source: &str,
    dependencies: &[String],
) -> Result<(Program, Vec<(String, usize)>), Diagnostic> {
    parse_with_names(source, dependencies, None)
}

pub(super) fn parse_with_names(
    source: &str,
    dependencies: &[String],
    function_names: Option<&mut Vec<(String, usize, usize)>>,
) -> Result<(Program, Vec<(String, usize)>), Diagnostic> {
    let mut tokens = tokenize(source)?;
    let imports = imports(&mut tokens, dependencies)?;
    let mut parser = Parser {
        function_names,
        source: source.lines().collect(),
        tokens,
        pos: 0,
        nesting: 0,
    };
    let mut program = Program {
        runtime_types: Vec::new(),
        enums: Vec::new(),
        records: Vec::new(),
        functions: Vec::new(),
        machines: Vec::new(),
        examples: Vec::new(),
        machine_examples: Vec::new(),
    };
    while parser.peek().is_some() {
        if parser.at_word("import") {
            return parser.error("a file's `import` lines come before its declarations");
        }
        // Within a package every file sees every declaration; `pub` decides
        // what other packages reach and what a file's generated module
        // exports.
        let public = parser.at_word("pub");
        if public {
            parser.pos += 1;
        }
        if parser.at_word("runtime") {
            if public {
                return parser.error(
                    "a runtime declaration can't be `pub`: the runtime provides it to the program",
                );
            }
            let line = parser.line();
            parser.pos += 1;
            if parser.at_word("type") {
                parser.pos += 1;
                let name = parser.name()?;
                program.runtime_types.push(RuntimeType {
                    name,
                    line,
                    file: 0,
                });
            } else {
                program.functions.push(parser.runtime_function()?);
            }
        } else if parser.at_word("enum") {
            let mut enumeration = parser.enumeration()?;
            enumeration.public = public;
            program.enums.push(enumeration);
        } else if parser.at_word("record") {
            let mut record = parser.record()?;
            record.public = public;
            program.records.push(record);
        } else if parser.at_word("machine") {
            let mut machine = parser.machine()?;
            machine.public = public;
            program.machines.push(machine);
        } else if parser.at_word("example") {
            // `example f(…) == v` calls a function; `example M` runs a machine.
            if matches!(
                parser.tokens.get(parser.pos + 2),
                Some((Token::Sym("("), ..))
            ) {
                program.examples.push(parser.example()?);
            } else {
                program.machine_examples.push(parser.machine_example()?);
            }
        } else if parser.at_word("spec")
            && matches!(parser.tokens.get(parser.pos + 1), Some((Token::Word(w), ..)) if w == "fn")
        {
            parser.pos += 1;
            let mut function = parser.function(true)?;
            function.public = public;
            program.functions.push(function);
        } else {
            let mut function = parser.function(false)?;
            function.public = public;
            program.functions.push(function);
        }
    }
    // Bind before package qualification, so a local parameter never names
    // a declaration in this or an imported package.
    for e in &mut program.enums {
        for (_, ty) in e.fields.iter_mut().flatten() {
            bind(ty, &e.generic.params);
        }
    }
    for r in &mut program.records {
        for (_, ty) in &mut r.fields {
            bind(ty, &r.generic.params);
        }
    }
    for f in &mut program.functions {
        for (_, ty) in &mut f.params {
            bind(ty, &f.generic.params);
        }
        bind(&mut f.ret, &f.generic.params);
    }
    Ok((program, imports))
}

fn bind(ty: &mut super::Type, params: &[super::Binder]) {
    use super::Type;
    match ty {
        Type::Enum(n) => {
            if let Some(b) = params.iter().find(|b| b.name == *n) {
                *ty = Type::Parameter(Box::new(b.clone()));
            }
        }
        Type::Map(k, v) => {
            bind(k, params);
            bind(v, params);
        }
        Type::List(t) | Type::Set(t) => bind(t, params),
        Type::Apply(_, args) => {
            for t in args {
                bind(t, params);
            }
        }
        _ => {}
    }
}

/// Takes the `import name` lines that begin a file from `tokens`, and joins
/// each `name.declaration` after them into one word, which names the
/// declaration in the package `name`. A dependency's name is written only
/// so, and only in a file that imports it: it can't name a value, a field
/// or a declaration of its package.
fn imports(
    tokens: &mut Vec<(Token, usize, usize)>,
    dependencies: &[String],
) -> Result<Vec<(String, usize)>, Diagnostic> {
    let mut imports: Vec<(String, usize)> = Vec::new();
    let mut pos = 0;
    while matches!(tokens.get(pos), Some((Token::Word(w), ..)) if w == "import") {
        let line = tokens[pos].1;
        let name = match tokens.get(pos + 1) {
            Some((Token::Word(name), on, _)) if *on == line && !is_keyword(name) => name.clone(),
            _ => {
                return Err(Diagnostic::new(
                    line,
                    "expected a package's name after `import`",
                ));
            }
        };
        if imports.iter().any(|(n, _)| *n == name) {
            return Err(Diagnostic::new(line, format!("`{name}` is imported twice")));
        }
        imports.push((name, line));
        pos += 2;
    }
    tokens.drain(..pos);
    let mut joined = Vec::with_capacity(tokens.len());
    let mut rest = std::mem::take(tokens).into_iter().peekable();
    while let Some((token, line, at)) = rest.next() {
        let Token::Word(package) = &token else {
            joined.push((token, line, at));
            continue;
        };
        let imported = imports.iter().any(|(n, _)| n == package);
        if !imported && !dependencies.contains(package) {
            joined.push((token, line, at));
            continue;
        }
        let dot = rest
            .next_if(|(t, l, a)| *t == Token::Sym(".") && *l == line && *a == at + package.len());
        let member = dot.and_then(|(_, _, dot_at)| {
            rest.next_if(|(t, l, a)| matches!(t, Token::Word(_)) && *l == line && *a == dot_at + 1)
        });
        let message = match member {
            Some((Token::Word(member), ..)) if imported => {
                joined.push((Token::Word(format!("{package}.{member}")), line, at));
                continue;
            }
            Some((Token::Word(member), ..)) => {
                format!("`{package}.{member}` needs `import {package}` at the top of this file")
            }
            _ => format!(
                "`{package}` names a package this package depends on; its declarations are written `{package}.name`"
            ),
        };
        return Err(Diagnostic::new(line, message));
    }
    *tokens = joined;
    Ok(imports)
}
