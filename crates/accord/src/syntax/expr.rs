//! Expressions, by precedence: `implies`, `or`, `and`, `not`, comparison,
//! `+` and `-`, `*`, unary `-`, then literals, names, calls, records, `if`,
//! `match` and parentheses, each followed by any `[index]` or `.field`.

use super::parser::Parser;
use super::token::Token;
use super::tree::NodeKind;
use super::{
    Arith, Arm, Binding, Build, Expr, Fold, Form, MAX_NESTING, Op, Quantifier, Range, Start,
};
use crate::Diagnostic;

/// Chained conditions have one spelling: an `else` block holding only an
/// `if` is refused in favour of `else if`.
pub(super) const ELSE_IF: &str = "write `else if`, not an `else` block that holds only an `if`";

impl Parser<'_> {
    pub(super) fn expr(&mut self) -> Result<Expr, Diagnostic> {
        self.enter()?;
        let parsed = self.implication();
        self.nesting -= 1;
        self.within(parsed?)
    }

    /// One more level of the parser's own recursion, refused past the
    /// limit before it can overflow the stack.
    pub(super) fn enter(&mut self) -> Result<(), Diagnostic> {
        self.nesting += 1;
        if self.nesting > MAX_NESTING {
            return self.too_deep();
        }
        Ok(())
    }

    /// `expr`, refused if it nests past the limit. Each node a loop builds
    /// is checked as it is built, so a chain is refused before it grows
    /// deeper.
    fn within(&self, expr: Expr) -> Result<Expr, Diagnostic> {
        if expr.depth() > MAX_NESTING {
            return self.too_deep();
        }
        Ok(expr)
    }

    fn too_deep<T>(&self) -> Result<T, Diagnostic> {
        self.error(format!("this is nested more than {MAX_NESTING} deep"))
    }

    fn implication(&mut self) -> Result<Expr, Diagnostic> {
        let start = self.pos;
        let left = self.or()?;
        if self.at_word("implies") {
            self.pos += 1;
            let right = self.expr()?;
            self.finish(NodeKind::BinaryExpr, start);
            return Ok(Expr::Binary(Op::Implies, Box::new(left), Box::new(right)));
        }
        Ok(left)
    }

    fn or(&mut self) -> Result<Expr, Diagnostic> {
        let start = self.pos;
        let mut left = self.and()?;
        while self.at_word("or") {
            self.pos += 1;
            let right = self.and()?;
            self.finish(NodeKind::BinaryExpr, start);
            left = self.within(Expr::Binary(Op::Or, Box::new(left), Box::new(right)))?;
        }
        Ok(left)
    }

    fn and(&mut self) -> Result<Expr, Diagnostic> {
        let start = self.pos;
        let mut left = self.not()?;
        while self.at_word("and") {
            self.pos += 1;
            let right = self.not()?;
            self.finish(NodeKind::BinaryExpr, start);
            left = self.within(Expr::Binary(Op::And, Box::new(left), Box::new(right)))?;
        }
        Ok(left)
    }

    /// Any `not`s in a row are read in a loop, so they never deepen the
    /// parser's own recursion; each is a level of the expression.
    fn not(&mut self) -> Result<Expr, Diagnostic> {
        let first = self.pos;
        while self.at_word("not") {
            self.pos += 1;
        }
        let nots = first..self.pos;
        let mut expr = self.comparison()?;
        for start in nots.rev() {
            self.finish(NodeKind::UnaryExpr, start);
            expr = self.within(Expr::Not(Box::new(expr)))?;
        }
        Ok(expr)
    }

    fn comparison(&mut self) -> Result<Expr, Diagnostic> {
        let start = self.pos;
        let left = self.additive()?;
        let ops = [
            ("==", Op::Eq),
            ("!=", Op::Ne),
            ("<", Op::Lt),
            ("<=", Op::Le),
            (">", Op::Gt),
            (">=", Op::Ge),
        ];
        let op = if self.at_word("in") {
            Op::In
        } else if let Some(&(_, op)) = ops.iter().find(|(sym, _)| self.at_sym(sym)) {
            op
        } else {
            return Ok(left);
        };
        self.pos += 1;
        let right = self.additive()?;
        self.finish(NodeKind::BinaryExpr, start);
        Ok(Expr::Binary(op, Box::new(left), Box::new(right)))
    }

    fn additive(&mut self) -> Result<Expr, Diagnostic> {
        let start = self.pos;
        let mut left = self.multiplicative()?;
        loop {
            let op = if self.at_sym("+") {
                Arith::Add
            } else if self.at_sym("-") {
                Arith::Sub
            } else {
                return Ok(left);
            };
            self.pos += 1;
            let right = self.multiplicative()?;
            self.finish(NodeKind::BinaryExpr, start);
            left = self.within(Expr::Arith(
                op,
                Box::new(left),
                Box::new(right),
                self.site(start),
            ))?;
        }
    }

    fn multiplicative(&mut self) -> Result<Expr, Diagnostic> {
        let start = self.pos;
        let mut left = self.negation()?;
        while self.at_sym("*") || self.at_sym("/") {
            let op = if self.at_sym("*") {
                Arith::Mul
            } else {
                Arith::Div
            };
            self.pos += 1;
            let right = self.negation()?;
            self.finish(NodeKind::BinaryExpr, start);
            left = self.within(Expr::Arith(
                op,
                Box::new(left),
                Box::new(right),
                self.site(start),
            ))?;
        }
        Ok(left)
    }

    /// Any unary `-`s in a row, read in a loop as `not`s are.
    fn negation(&mut self) -> Result<Expr, Diagnostic> {
        let mut starts = Vec::new();
        while self.at_sym("-") {
            starts.push(self.pos);
            self.pos += 1;
        }
        let mut expr = self.primary()?;
        for start in starts.into_iter().rev() {
            self.finish(NodeKind::UnaryExpr, start);
            expr = self.within(Expr::Neg(Box::new(expr), self.site(start)))?;
        }
        Ok(expr)
    }

    /// An atom, then any `[index]` or `.field` after it.
    fn primary(&mut self) -> Result<Expr, Diagnostic> {
        let start = self.pos;
        let mut expr = self.atom()?;
        loop {
            if self.at_sym("[") {
                self.pos += 1;
                let index = self.expr()?;
                self.expect_sym("]")?;
                self.finish(NodeKind::IndexExpr, start);
                expr = self.within(Expr::Index(
                    Box::new(expr),
                    Box::new(index),
                    self.site(start),
                ))?;
            } else if self.at_sym(".") {
                let line = self.line();
                self.pos += 1;
                let field = self.name()?;
                self.finish(NodeKind::FieldExpr, start);
                expr = self.within(Expr::Field(Box::new(expr), None, field, line))?;
            } else {
                return Ok(expr);
            }
        }
    }

    /// `{ let name = value ... result }`: each `let` names a value for the
    /// rest of the block, and the block's value is its last expression.
    pub(super) fn block(&mut self) -> Result<Expr, Diagnostic> {
        let start = self.pos;
        self.expect_sym("{")?;
        let mut lets = Vec::new();
        while self.at_word("let") {
            let (from, line) = (self.pos, self.line());
            self.pos += 1;
            let name = self.name()?;
            self.expect_sym("=")?;
            lets.push((name, self.expr()?, line));
            self.finish(NodeKind::Let, from);
        }
        if self.at_sym("}") {
            return self.error("a block ends in its value, after its `let`s");
        }
        let mut out = self.expr()?;
        self.expect_sym("}")?;
        self.finish(NodeKind::Block, start);
        for (name, value, line) in lets.into_iter().rev() {
            out = Expr::Let(name, None, Box::new(value), Box::new(out), line);
        }
        Ok(out)
    }

    /// `match value { | Pattern => result ... }`.
    fn matched(&mut self) -> Result<Expr, Diagnostic> {
        let (start, line) = (self.pos, self.line());
        self.expect_word("match")?;
        let value = self.expr()?;
        self.expect_sym("{")?;
        let mut arms = Vec::new();
        while self.at_sym("|") {
            let arm = self.pos;
            self.pos += 1;
            let (pattern, arm_line) = (self.pos, self.line());
            if self.at_word("_") {
                return self.error("a `match` has no catch-all: name every variant");
            }
            let variant = self.name()?;
            let bindings = if self.at_sym("(") {
                self.bindings()?
            } else {
                Vec::new()
            };
            self.finish(NodeKind::Pattern, pattern);
            self.expect_sym("=>")?;
            arms.push(Arm {
                variant,
                bindings,
                test: None,
                result: self.expr()?,
                line: arm_line,
            });
            self.finish(NodeKind::MatchArm, arm);
        }
        if arms.is_empty() {
            return self.error("expected a row starting with `|`");
        }
        self.expect_sym("}")?;
        self.finish(NodeKind::Match, start);
        Ok(Expr::Match(Box::new(value), arms, line))
    }

    /// A pattern's parenthesized names, each with its label where written;
    /// `_` names nothing.
    fn bindings(&mut self) -> Result<Vec<Binding>, Diagnostic> {
        self.expect_sym("(")?;
        let mut bindings = Vec::new();
        while !self.at_sym(")") {
            let start = self.pos;
            let labelled = matches!(self.tokens.get(self.pos + 1), Some((Token::Sym(":"), ..)));
            let label = if labelled {
                let label = self.name()?;
                self.expect_sym(":")?;
                Some(label)
            } else {
                None
            };
            let name = self.name()?;
            bindings.push((label, (name != "_").then_some(name)));
            self.finish(NodeKind::Binding, start);
            if !self.at_sym(")") {
                self.expect_sym(",")?;
            }
        }
        self.expect_sym(")")?;
        Ok(bindings)
    }

    /// Whether a `{` here opens a record's value: one is followed by a field
    /// and `:`, which no block starts with.
    fn at_record(&self) -> bool {
        self.at_sym("{")
            && matches!(self.tokens.get(self.pos + 1), Some((Token::Word(_), ..)))
            && matches!(self.tokens.get(self.pos + 2), Some((Token::Sym(":"), ..)))
    }

    /// `{ field: value, ... }` after a record's name.
    fn record_value(&mut self, name: String, line: usize) -> Result<Expr, Diagnostic> {
        self.expect_sym("{")?;
        let mut fields = Vec::new();
        while !self.at_sym("}") {
            let start = self.pos;
            let field = self.name()?;
            self.expect_sym(":")?;
            fields.push((field, self.expr()?));
            self.finish(NodeKind::FieldInit, start);
            if !self.at_sym("}") {
                self.expect_sym(",")?;
            }
        }
        self.expect_sym("}")?;
        Ok(Expr::Record(name, fields, line))
    }

    /// What a quantifier or a value-building form ranges over.
    fn range(&mut self) -> Result<Range, Diagnostic> {
        if self.at_word("indices") {
            let [list] = self.operands()?;
            return Ok(Range::Indices(Box::new(list)));
        }
        Ok(Range::Elements(Box::new(self.additive()?)))
    }

    /// The `N` operands of a built-in operation, from the word that names it.
    fn operands<const N: usize>(&mut self) -> Result<[Expr; N], Diagnostic> {
        let start = self.pos;
        self.pos += 1;
        self.finish(NodeKind::NameExpr, start);
        let list = self.pos;
        self.expect_sym("(")?;
        let mut operands = Vec::with_capacity(N);
        for index in 0..N {
            if index > 0 {
                self.expect_sym(",")?;
            }
            let from = self.pos;
            operands.push(self.expr()?);
            self.finish(NodeKind::Arg, from);
        }
        self.expect_sym(")")?;
        self.finish(NodeKind::ArgList, list);
        self.finish(NodeKind::Call, start);
        Ok(operands.try_into().expect("one operand per turn"))
    }

    /// `all name in range: condition`, `any …` or `count …`: the condition
    /// extends as far as an expression does.
    fn quantified(&mut self, quantifier: Quantifier) -> Result<Expr, Diagnostic> {
        let (start, line) = (self.pos, self.line());
        self.pos += 1;
        let name = self.name()?;
        self.expect_word("in")?;
        let range = self.range()?;
        self.expect_sym(":")?;
        let condition = self.expr()?;
        self.finish(NodeKind::Quantifier, start);
        Ok(Expr::Quantified(
            quantifier,
            name,
            range,
            Box::new(condition),
            line,
        ))
    }

    /// `fold chunk in chunks from Machine.init(…): event(…)`, or `fold name
    /// in items from r = first: step(…) until condition`: the chunks are as
    /// far as a sum goes, as a quantifier's list is, and `until`'s condition
    /// as far as an expression does.
    fn fold(&mut self) -> Result<Expr, Diagnostic> {
        let start = self.pos;
        self.pos += 1;
        let chunk = self.name()?;
        self.expect_word("in")?;
        let source = self.additive()?;
        self.expect_word("from")?;
        let target = self.pos;
        let machine = self.name()?;
        if self.at_sym("=") {
            self.pos += 1;
            let first = self.expr()?;
            self.expect_sym(":")?;
            let called = self.pos;
            let step = self.name()?;
            self.finish(NodeKind::NameExpr, called);
            if !self.at_sym("(") {
                return self.error(format!(
                    "expected `(`: `{step}(…)` takes each item and the state"
                ));
            }
            let step_args = self.arguments()?;
            self.finish(NodeKind::Call, called);
            let (until, until_text) = if self.at_word("until") {
                self.pos += 1;
                let from = self.pos;
                let condition = self.expr()?;
                (Some(condition), self.canonical_since(from))
            } else {
                (None, String::new())
            };
            self.finish(NodeKind::Fold, start);
            return Ok(Expr::Fold(Box::new(Fold {
                chunk,
                source,
                source_type: None,
                start: Start::State {
                    name: machine,
                    first,
                    step,
                    step_args,
                    until,
                    until_text,
                },
                site: self.site(start),
            })));
        }
        self.finish(NodeKind::NameExpr, target);
        self.expect_sym(".")?;
        let init = self.name()?;
        self.finish(NodeKind::FieldExpr, target);
        if !self.at_sym("(") {
            return self.error(format!(
                "expected `(`: `{machine}.{init}(…)` starts the machine"
            ));
        }
        let init_args = self.arguments()?;
        self.finish(NodeKind::Call, target);
        self.expect_sym(":")?;
        let called = self.pos;
        let event = self.name()?;
        self.finish(NodeKind::NameExpr, called);
        if !self.at_sym("(") {
            return self.error(format!("expected `(`: `{event}(…)` takes each chunk"));
        }
        let event_args = self.arguments()?;
        self.finish(NodeKind::Call, called);
        self.finish(NodeKind::Fold, start);
        Ok(Expr::Fold(Box::new(Fold {
            chunk,
            source,
            source_type: None,
            start: Start::Machine {
                machine,
                init,
                init_args,
                event,
                event_args,
            },
            site: self.site(start),
        })))
    }

    /// Whether a value-building form starts here: its word, then a name and
    /// `in`. The words aren't reserved, so `sum(…)` and `by` stay names.
    fn at_build(&self, form: Form) -> bool {
        let word = |offset: usize, want: Option<&str>| match self.tokens.get(self.pos + offset) {
            Some((Token::Word(word), ..)) => want.is_none_or(|w| word == w),
            _ => false,
        };
        word(0, Some(form.name())) && word(1, None) && word(2, Some("in"))
    }

    /// `for name in range: value`, `sum …`, or `group name in range by key`
    /// and `sort …`, each with an optional `where condition` before its `:`
    /// or `by`. The range is as far as a sum goes, as a quantifier's list is;
    /// the condition, value and key as far as an expression does.
    fn build(&mut self, form: Form) -> Result<Expr, Diagnostic> {
        let start = self.pos;
        self.pos += 1;
        let name = self.name()?;
        self.expect_word("in")?;
        let range = self.range()?;
        let filter = if self.at_word("where") {
            self.pos += 1;
            Some(self.expr()?)
        } else {
            None
        };
        if form.keyed() {
            self.expect_word("by")?;
        } else {
            self.expect_sym(":")?;
        }
        let body = self.expr()?;
        self.finish(NodeKind::Build, start);
        Ok(Expr::Build(Box::new(Build {
            form,
            name,
            range,
            filter,
            body,
            element: None,
            body_type: None,
            order: None,
            site: self.site(start),
        })))
    }

    /// `if condition { … } else { … }`, or `else if` in place of the last
    /// block, whose `if` is a [`NodeKind::ElseIf`].
    fn conditional(&mut self, kind: NodeKind) -> Result<Expr, Diagnostic> {
        let start = self.pos;
        self.pos += 1;
        let condition = self.expr()?;
        let then = self.block()?;
        self.expect_word("else")?;
        let otherwise = if self.at_word("if") {
            self.conditional(NodeKind::ElseIf)?
        } else {
            let line = self.line();
            let block = self.block()?;
            if matches!(block, Expr::If(..)) {
                return Err(Diagnostic::new(line, ELSE_IF));
            }
            block
        };
        self.finish(kind, start);
        Ok(Expr::If(
            Box::new(condition),
            Box::new(then),
            Box::new(otherwise),
        ))
    }

    fn atom(&mut self) -> Result<Expr, Diagnostic> {
        for form in [Form::For, Form::Sum, Form::Group, Form::Sort] {
            if self.at_build(form) {
                return self.build(form);
            }
        }
        for quantifier in [Quantifier::All, Quantifier::Any, Quantifier::Count] {
            if self.at_word(quantifier.name()) {
                return self.quantified(quantifier);
            }
        }
        if self.at_word("fold") {
            return self.fold();
        }
        if self.at_word("match") {
            return self.matched();
        }
        let (start, line) = (self.pos, self.line());
        if self.at_word("length") {
            let [list] = self.operands()?;
            return Ok(Expr::Length(Box::new(list), line));
        }
        if self.at_word("decimal") {
            let [value] = self.operands()?;
            return Ok(Expr::Decimal(Box::new(value), self.site(start)));
        }
        if self.at_word("slice") {
            let [text, from, to] = self.operands()?;
            return Ok(Expr::Slice(
                Box::new(text),
                Box::new(from),
                Some(Box::new(to)),
                self.site(start),
            ));
        }
        if self.at_word("starts_with") {
            let [text, prefix] = self.operands()?;
            return Ok(Expr::StartsWith(Box::new(text), Box::new(prefix), line));
        }
        if self.at_sym("(") {
            self.pos += 1;
            let inner = self.expr()?;
            self.expect_sym(")")?;
            self.finish(NodeKind::ParenExpr, start);
            return Ok(inner);
        }
        if self.at_word("if") {
            return self.conditional(NodeKind::If);
        }
        if self.at_sym("{") {
            return self.block();
        }
        if self.at_word("true") || self.at_word("false") {
            let value = self.at_word("true");
            self.pos += 1;
            self.finish(NodeKind::Literal, start);
            return Ok(Expr::Bool(value));
        }
        if self.at_sym("[") {
            self.pos += 1;
            let mut items = Vec::new();
            while !self.at_sym("]") {
                items.push(self.expr()?);
                if !self.at_sym("]") {
                    self.expect_sym(",")?;
                }
            }
            self.expect_sym("]")?;
            self.finish(NodeKind::ListLit, start);
            return Ok(Expr::List(items, None, line));
        }
        if let Some(Token::Str(text, _)) = self.peek() {
            let text = text.clone();
            self.pos += 1;
            self.finish(NodeKind::Literal, start);
            return Ok(Expr::Text(text, line));
        }
        if let Some(Token::Word(word)) = self.peek()
            && word.starts_with(|c: char| c.is_ascii_digit())
        {
            let value = word
                .parse::<i128>()
                .ok()
                .filter(|_| word.chars().all(|c| c.is_ascii_digit()));
            return match value {
                Some(value) => {
                    self.pos += 1;
                    self.finish(NodeKind::Literal, start);
                    Ok(Expr::Int(value, line))
                }
                None => self.error(format!("`{word}` isn't an integer Accord can read")),
            };
        }
        if self.at_word("result") {
            self.pos += 1;
            self.finish(NodeKind::NameExpr, start);
            return Ok(Expr::Name("result".to_string(), line));
        }
        let name = self.name()?;
        self.finish(NodeKind::NameExpr, start);
        if self.at_sym(".") {
            // `Type.Variant`, or a value's field, which the checker tells
            // apart.
            self.pos += 1;
            let variant = self.name()?;
            self.finish(NodeKind::FieldExpr, start);
            if self.at_sym("(") {
                let args = self.arguments()?;
                self.finish(NodeKind::Call, start);
                return Ok(Expr::Construct(name, variant, args, self.site(start)));
            }
            return Ok(Expr::Variant(name, variant, line));
        }
        if self.at_record() {
            let value = self.record_value(name, line)?;
            self.finish(NodeKind::RecordLit, start);
            return Ok(value);
        }
        if self.at_sym("(") {
            self.record_function(start);
            let args = self.arguments()?;
            self.finish(NodeKind::Call, start);
            return Ok(Expr::Call(name, args, self.site(start)));
        }
        Ok(Expr::Name(name, line))
    }
}
