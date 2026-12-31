//! Declarations: types, enums, records, functions with their clauses and
//! bodies, decision tables, and examples.

use super::parser::Parser;
use super::token::Token;
use super::tree::NodeKind;
use super::{Body, Clause, ClauseKind, Effect, Enum, Example, Function, Record, Row, Type, Width};
use crate::Diagnostic;

impl Parser<'_> {
    fn binders(&mut self, owner: &str) -> Result<super::Generics, Diagnostic> {
        use super::{Binder, Bound, Generics};
        let mut generic = Generics::default();
        if !self.at_sym("<") {
            return Ok(generic);
        }
        let start = self.pos;
        self.pos += 1;
        loop {
            let param = self.pos;
            let name = self.name()?;
            if matches!(
                name.as_str(),
                "Bool" | "Rat" | "Text" | "Bytes" | "List" | "Map" | "Set" | "u8" | "i32" | "i64"
            ) {
                return self.error(format!("the type `{name}` is already defined"));
            }
            if generic.params.iter().any(|p| p.name == name) {
                return self.error(format!("type parameter `{name}` is declared twice"));
            }
            let bound = if self.at_sym(":") {
                self.pos += 1;
                Some(match self.name()?.as_str() {
                    "Eq" => Bound::Eq,
                    "Ord" => Bound::Ord,
                    other => return self.error(format!("unknown bound `{other}`: use Eq or Ord")),
                })
            } else {
                None
            };
            generic.params.push(Binder {
                name,
                bound,
                owner: owner.to_owned(),
                index: generic.params.len(),
            });
            self.finish(NodeKind::TypeParam, param);
            if !self.at_sym(",") {
                break;
            }
            self.pos += 1;
        }
        self.expect_sym(">")?;
        self.finish(NodeKind::TypeParamList, start);
        Ok(generic)
    }

    pub(super) fn ty(&mut self) -> Result<Type, Diagnostic> {
        let start = self.pos;
        let name = self.name()?;
        let ty = match name.as_str() {
            "Bool" => Type::Bool,
            "u8" => Type::Int(Width::U8),
            "i32" => Type::Int(Width::I32),
            "i64" => Type::Int(Width::I64),
            "Rat" => Type::Rat,
            "Text" => Type::Text,
            "Bytes" => Type::Bytes,
            "List" => {
                self.expect_sym("<")?;
                self.enter()?;
                let element = self.ty();
                self.nesting -= 1;
                let element = element?;
                self.expect_sym(">")?;
                Type::List(Box::new(element))
            }
            "Map" | "Set" if self.at_sym("<") => {
                self.pos += 1;
                self.enter()?;
                let key = self.ty();
                let value = match key {
                    Ok(_) if name == "Map" => {
                        self.expect_sym(",").and_then(|()| self.ty()).map(Some)
                    }
                    _ => Ok(None),
                };
                self.nesting -= 1;
                let (key, value) = (Box::new(key?), value?);
                self.expect_sym(">")?;
                match value {
                    Some(value) => Type::Map(key, Box::new(value)),
                    None => Type::Set(key),
                }
            }
            // What a `fold` over the machine gives, which the checker
            // declares as an enum.
            "Fed" if self.at_sym("<") => {
                self.pos += 1;
                let machine = self.name()?;
                self.expect_sym(">")?;
                Type::Enum(super::fed(&machine))
            }
            _ if self.at_sym("<") => {
                self.pos += 1;
                self.enter()?;
                let mut args = vec![self.ty()?];
                while self.at_sym(",") {
                    self.pos += 1;
                    args.push(self.ty()?);
                }
                self.nesting -= 1;
                self.expect_sym(">")?;
                Type::Apply(name, args)
            }
            _ => Type::Enum(name),
        };
        self.finish(NodeKind::Type, start);
        Ok(ty)
    }

    pub(super) fn enumeration(&mut self) -> Result<Enum, Diagnostic> {
        let line = self.line();
        self.expect_word("enum")?;
        let name = self.name()?;
        let generic = self.binders(&name)?;
        self.expect_sym("{")?;
        let (mut variants, mut values, mut fields) = (Vec::new(), Vec::new(), Vec::new());
        while !self.at_sym("}") {
            let start = self.pos;
            variants.push(self.name()?);
            fields.push(if self.at_sym("(") {
                self.parameters()?
            } else {
                Vec::new()
            });
            values.push(if self.at_sym("=") {
                self.pos += 1;
                match self.peek().cloned() {
                    Some(Token::Str(text, _)) => {
                        self.pos += 1;
                        Some(text)
                    }
                    _ => return self.error("expected the variant's value as a string"),
                }
            } else {
                None
            });
            self.finish(NodeKind::EnumVariant, start);
            if !self.at_sym("}") {
                self.expect_sym(",")?;
            }
        }
        self.expect_sym("}")?;
        if variants.is_empty() {
            return Err(Diagnostic::new(line, format!("`{name}` has no variants")));
        }
        Ok(Enum {
            generic,
            name,
            public: false,
            variants,
            values,
            fields,
            line,
            file: 0,
        })
    }

    /// `record Name { field: Type, ... }`.
    pub(super) fn record(&mut self) -> Result<Record, Diagnostic> {
        let line = self.line();
        self.expect_word("record")?;
        let name = self.name()?;
        let generic = self.binders(&name)?;
        let fields = self.fields()?;
        if fields.is_empty() {
            return Err(Diagnostic::new(line, format!("`{name}` has no fields")));
        }
        Ok(Record {
            generic,
            name,
            public: false,
            fields,
            line,
            file: 0,
        })
    }

    /// `{ field: Type, ... }`, as a record or a machine's state declares them.
    pub(super) fn fields(&mut self) -> Result<Vec<(String, Type)>, Diagnostic> {
        let start = self.pos;
        self.expect_sym("{")?;
        let mut fields = Vec::new();
        while !self.at_sym("}") {
            let from = self.pos;
            let field = self.name()?;
            self.expect_sym(":")?;
            fields.push((field, self.ty()?));
            self.finish(NodeKind::Field, from);
            if !self.at_sym("}") {
                self.expect_sym(",")?;
            }
        }
        self.expect_sym("}")?;
        self.finish(NodeKind::FieldList, start);
        Ok(fields)
    }

    /// `(name: Type, ...)`.
    pub(super) fn parameters(&mut self) -> Result<Vec<(String, Type)>, Diagnostic> {
        let start = self.pos;
        self.expect_sym("(")?;
        let mut params = Vec::new();
        while !self.at_sym(")") {
            let from = self.pos;
            let param = self.name()?;
            self.expect_sym(":")?;
            params.push((param, self.ty()?));
            self.finish(NodeKind::Param, from);
            if !self.at_sym(")") {
                self.expect_sym(",")?;
            }
        }
        self.expect_sym(")")?;
        self.finish(NodeKind::ParamList, start);
        Ok(params)
    }

    /// An `intent "..."` clause, where there is one.
    pub(super) fn intent(&mut self) -> Result<Option<String>, Diagnostic> {
        if !self.at_word("intent") {
            return Ok(None);
        }
        let start = self.pos;
        self.pos += 1;
        match self.peek().cloned() {
            Some(Token::Str(text, _)) => {
                self.pos += 1;
                self.finish(NodeKind::Intent, start);
                Ok(Some(text))
            }
            _ => self.error("expected the intent as a string"),
        }
    }

    /// Every clause that starts with one of `words`, in order.
    pub(super) fn clauses(&mut self, words: &[&str]) -> Result<Vec<Clause>, Diagnostic> {
        let mut clauses = Vec::new();
        while words.iter().any(|word| self.at_word(word)) {
            let (kind, node) = if self.at_word("requires") {
                (ClauseKind::Requires, NodeKind::Requires)
            } else if self.at_word("ensures") {
                (ClauseKind::Ensures, NodeKind::Ensures)
            } else if self.at_word("decreases") {
                (ClauseKind::Decreases, NodeKind::Decreases)
            } else {
                (ClauseKind::Open, NodeKind::OpenWhen)
            };
            let (start, line) = (self.pos, self.line());
            self.pos += 1;
            if kind == ClauseKind::Open {
                self.expect_word("when")?;
            }
            let expr = self.expr()?;
            self.finish(node, start);
            clauses.push(Clause {
                kind,
                helper: false,
                expr,
                text: self.text_since(start),
                line,
            });
        }
        Ok(clauses)
    }

    /// `/ { stdin, Clock }` after a result type: the effects, from the closed
    /// list, and every other name, a capability's, each once; none when there
    /// is no `/`.
    pub(super) fn effects(&mut self) -> Result<(Vec<Effect>, Vec<String>), Diagnostic> {
        if !self.at_sym("/") {
            return Ok((Vec::new(), Vec::new()));
        }
        let start = self.pos;
        self.pos += 1;
        self.expect_sym("{")?;
        let (mut effects, mut capabilities) = (Vec::new(), Vec::new());
        while !self.at_sym("}") {
            let line = self.line();
            let name = self.name()?;
            let effect = Effect::ALL.into_iter().find(|e| e.name() == name);
            if effect.is_some_and(|e| effects.contains(&e)) || capabilities.contains(&name) {
                return Err(Diagnostic::new(line, format!("`{name}` is listed twice")));
            }
            match effect {
                Some(effect) => effects.push(effect),
                None => capabilities.push(name),
            }
            if !self.at_sym("}") {
                self.expect_sym(",")?;
            }
        }
        if effects.is_empty() && capabilities.is_empty() {
            return self.error("a pure function has no effect list, not an empty one");
        }
        self.expect_sym("}")?;
        self.finish(NodeKind::EffectList, start);
        Ok((effects, capabilities))
    }

    /// `runtime fn name(params) -> Type / { effects }`, after `runtime`: a
    /// signature with no clauses and no body, which the runtime provides.
    pub(super) fn runtime_function(&mut self) -> Result<Function, Diagnostic> {
        let line = self.line();
        self.expect_word("fn")?;
        self.record_function(self.pos);
        let name = self.name()?;
        let params = self.parameters()?;
        self.expect_sym("->")?;
        let ret = self.ty()?;
        let (effects, capabilities) = self.effects()?;
        if let Some(name) = capabilities.first() {
            return Err(Diagnostic::new(
                line,
                format!(
                    "`{name}` isn't an effect: an effect is one of {}",
                    Effect::list()
                ),
            ));
        }
        let intent = self.intent()?;
        if self.at_sym("{") {
            return self.error("a runtime function has no body: the runtime provides it");
        }
        if ["requires", "ensures", "decreases", "open"]
            .iter()
            .any(|word| self.at_word(word))
        {
            return self.error("a runtime function has no contract: a caller knows only its type");
        }
        Ok(Function {
            generic: Default::default(),
            name,
            public: false,
            spec: false,
            intent,
            line,
            file: 0,
            params,
            ret,
            effects,
            clauses: Vec::new(),
            body: Body::Runtime,
            written: None,
            capabilities: Vec::new(),
            operation: None,
            machine: None,
        })
    }

    /// A function; a `spec` one keeps its body as written, which its
    /// receipt shows as its specification.
    pub(super) fn function(&mut self, spec: bool) -> Result<Function, Diagnostic> {
        let line = self.line();
        self.expect_word("fn")?;
        self.record_function(self.pos);
        let name = self.name()?;
        let generic = self.binders(&name)?;
        let params = self.parameters()?;
        self.expect_sym("->")?;
        let ret = self.ty()?;
        let (effects, capabilities) = self.effects()?;
        let intent = self.intent()?;
        let clauses = self.clauses(&["requires", "ensures", "decreases", "open"])?;
        let (start, first) = (self.pos, self.line());
        let body = if self.at_word("decide") {
            self.decide(Self::expr)?
        } else {
            Body::Expr(self.block()?)
        };
        let written = spec.then(|| (first, self.text_since(start)));
        Ok(Function {
            generic,
            name,
            public: false,
            spec,
            intent,
            line,
            file: 0,
            params,
            ret,
            clauses,
            body,
            effects,
            written,
            capabilities,
            operation: None,
            machine: None,
        })
    }

    pub(super) fn example(&mut self) -> Result<Example, Diagnostic> {
        let (start, line) = (self.pos, self.line());
        self.expect_word("example")?;
        self.record_function(self.pos);
        let function = self.name()?;
        let args = self.arguments()?;
        let with = if self.at_word("with") {
            Some(self.with(true)?)
        } else {
            None
        };
        self.expect_sym("==")?;
        let expected = self.expr()?;
        Ok(Example {
            function,
            file: 0,
            args,
            with,
            expected,
            text: self.text_since(start),
            line,
        })
    }

    /// A call's parenthesized arguments, each with its label where written.
    pub(super) fn arguments(&mut self) -> Result<Vec<(Option<String>, super::Expr)>, Diagnostic> {
        let start = self.pos;
        self.expect_sym("(")?;
        let mut args = Vec::new();
        while !self.at_sym(")") {
            let from = self.pos;
            let labelled = matches!(self.tokens.get(self.pos + 1), Some((Token::Sym(":"), ..)));
            let label = if labelled {
                let label = self.name()?;
                self.expect_sym(":")?;
                Some(label)
            } else {
                None
            };
            args.push((label, self.expr()?));
            self.finish(NodeKind::Arg, from);
            if !self.at_sym(")") {
                self.expect_sym(",")?;
            }
        }
        self.expect_sym(")")?;
        self.finish(NodeKind::ArgList, start);
        Ok(args)
    }

    /// A decision table whose rows give what `result` parses.
    pub(super) fn decide(
        &mut self,
        result: fn(&mut Self) -> Result<super::Expr, Diagnostic>,
    ) -> Result<Body, Diagnostic> {
        let (start, line) = (self.pos, self.line());
        self.expect_word("decide")?;
        self.expect_sym("{")?;
        let mut rows: Vec<Row> = Vec::new();
        while self.at_sym("|") {
            if rows.last().is_some_and(|row| row.condition.is_none()) {
                return self.error("`otherwise` must be the last row");
            }
            let (row, row_line) = (self.pos, self.line());
            self.pos += 1;
            let condition = if self.at_word("otherwise") {
                self.pos += 1;
                None
            } else {
                Some(self.expr()?)
            };
            self.expect_sym("=>")?;
            let result = result(self)?;
            self.finish(NodeKind::DecideRow, row);
            rows.push(Row {
                condition,
                result,
                text: self.text_since(row),
                line: row_line,
            });
        }
        if rows.is_empty() {
            return self.error("expected a row starting with `|`");
        }
        self.expect_sym("}")?;
        self.finish(NodeKind::Decide, start);
        Ok(Body::Decide(rows, line))
    }
}
