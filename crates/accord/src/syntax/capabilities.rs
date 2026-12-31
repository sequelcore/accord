//! Capabilities, the providers that implement them, and the bindings that
//! choose a provider for each: bundles, a program's `bind` and an example's
//! `with`.

use super::parser::Parser;
use super::token::Token;
use super::tree::NodeKind;
use super::{Bind, Body, Bundle, Capability, Effect, Function, Provider, ProviderBinding, With};
use crate::Diagnostic;

impl Parser<'_> {
    /// `capability Name { fn operation(…) -> Type requires … ensures … … }`.
    pub(super) fn capability(&mut self) -> Result<Capability, Diagnostic> {
        let line = self.line();
        self.expect_word("capability")?;
        let name = self.name()?;
        let operations = self.operations(&name, false)?;
        Ok(Capability {
            name,
            public: false,
            operations,
            line,
            file: 0,
        })
    }

    /// `provider Name(state: Type) for Capability needs { … } / { … }`, then
    /// its operations; the state, the needs and the authorities where written.
    pub(super) fn provider(&mut self) -> Result<Provider, Diagnostic> {
        let line = self.line();
        self.expect_word("provider")?;
        let name = self.name()?;
        let state = if self.at_sym("(") {
            let mut params = self.parameters()?;
            if params.len() != 1 {
                return Err(Diagnostic::new(
                    line,
                    format!("`{name}` keeps one value as its state: use a record for more"),
                ));
            }
            params.pop()
        } else {
            None
        };
        self.expect_word("for")?;
        let capability = self.name()?;
        let needs = if self.at_word("needs") {
            self.needs()?
        } else {
            Vec::new()
        };
        let at = self.line();
        let (effects, capabilities) = self.effects()?;
        if let Some(capability) = capabilities.first() {
            return Err(Diagnostic::new(
                at,
                format!(
                    "`{capability}` isn't an effect: a provider's capabilities go in `needs {{ … }}`, and an effect after `/` is one of {}",
                    Effect::list()
                ),
            ));
        }
        let operations = self.operations(&name, true)?;
        Ok(Provider {
            name,
            public: false,
            state,
            capability,
            needs,
            effects,
            operations,
            line,
            file: 0,
        })
    }

    /// `needs { Tls, Clock }`, each once.
    fn needs(&mut self) -> Result<Vec<String>, Diagnostic> {
        let start = self.pos;
        self.expect_word("needs")?;
        self.expect_sym("{")?;
        let mut needs = Vec::new();
        while !self.at_sym("}") {
            let line = self.line();
            let name = self.name()?;
            if Effect::ALL.iter().any(|e| e.name() == name) {
                return Err(Diagnostic::new(
                    line,
                    format!("`{name}` is an effect, not a capability: write it after `/`"),
                ));
            }
            if needs.contains(&name) {
                return Err(Diagnostic::new(line, format!("`{name}` is listed twice")));
            }
            needs.push(name);
            if !self.at_sym("}") {
                self.expect_sym(",")?;
            }
        }
        if needs.is_empty() {
            return self.error("a provider that needs nothing has no `needs`, not an empty one");
        }
        self.expect_sym("}")?;
        self.finish(NodeKind::Needs, start);
        Ok(needs)
    }

    /// The operations in the braces of `owner`: signatures and contracts for
    /// a capability, signatures and bodies for a `provider`.
    fn operations(&mut self, owner: &str, provider: bool) -> Result<Vec<Function>, Diagnostic> {
        let line = self.line();
        self.expect_sym("{")?;
        let mut operations: Vec<Function> = Vec::new();
        while !self.at_sym("}") {
            let start = self.pos;
            let operation = self.operation(provider)?;
            self.finish(NodeKind::Operation, start);
            if operations.iter().any(|o| o.name == operation.name) {
                return Err(Diagnostic::new(
                    operation.line,
                    format!("`{owner}` has the operation `{}` twice", operation.name),
                ));
            }
            operations.push(operation);
        }
        if operations.is_empty() {
            return Err(Diagnostic::new(
                line,
                format!("`{owner}` has no operations"),
            ));
        }
        self.expect_sym("}")?;
        Ok(operations)
    }

    fn operation(&mut self, provider: bool) -> Result<Function, Diagnostic> {
        let line = self.line();
        self.expect_word("fn")?;
        self.record_function(self.pos);
        let name = self.name()?;
        let params = self.parameters()?;
        self.expect_sym("->")?;
        let ret = self.ty()?;
        if self.at_sym("/") {
            return self.error(
                "an operation lists no effects: a caller lists its capability, and a provider writes what it has before its operations",
            );
        }
        let intent = self.intent()?;
        let (clauses, body) = if provider {
            if ["requires", "ensures", "decreases", "open"]
                .iter()
                .any(|word| self.at_word(word))
            {
                return self.error(
                    "a provider's operation has no contract of its own: it proves the capability's",
                );
            }
            let body = if self.at_word("decide") {
                self.decide(Self::expr)?
            } else {
                Body::Expr(self.block()?)
            };
            (Vec::new(), body)
        } else {
            let clauses = self.clauses(&["requires", "ensures"])?;
            if self.at_sym("{") || self.at_word("decide") {
                return self.error("a capability's operation has no body: a provider gives it one");
            }
            if self.at_word("decreases") || self.at_word("open") {
                return self.error("a capability's operation takes `requires` and `ensures` only");
            }
            (clauses, Body::Runtime)
        };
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
            effects: Vec::new(),
            capabilities: Vec::new(),
            operation: None,
            clauses,
            body,
            written: None,
            machine: None,
        })
    }

    /// `bundle Name { Capability = Provider, … }`.
    pub(super) fn bundle(&mut self) -> Result<Bundle, Diagnostic> {
        let line = self.line();
        self.expect_word("bundle")?;
        let name = self.name()?;
        let bindings = self.provider_bindings()?;
        Ok(Bundle {
            name,
            public: false,
            bindings,
            line,
            file: 0,
        })
    }

    /// `bind main with Bundle, …`.
    pub(super) fn bind(&mut self) -> Result<Bind, Diagnostic> {
        let line = self.line();
        self.expect_word("bind")?;
        let function = self.name()?;
        if function != "main" {
            return Err(Diagnostic::new(
                line,
                format!("`bind` chooses the providers of `main`, not of `{function}`"),
            ));
        }
        let with = self.with(false)?;
        Ok(Bind {
            function,
            with,
            line,
            file: 0,
        })
    }

    /// `with Bundle, …`, or `with { Capability = Provider, … }` where
    /// `in_place` allows it.
    pub(super) fn with(&mut self, in_place: bool) -> Result<With, Diagnostic> {
        let (start, line) = (self.pos, self.line());
        self.expect_word("with")?;
        let (mut bundles, mut bindings) = (Vec::new(), Vec::new());
        if self.at_sym("{") {
            if !in_place {
                return self.error("`bind` names a bundle: declare one with these bindings");
            }
            bindings = self.provider_bindings()?;
        } else {
            loop {
                bundles.push(self.name()?);
                if !self.at_sym(",") {
                    break;
                }
                self.pos += 1;
            }
        }
        self.finish(NodeKind::With, start);
        Ok(With {
            bundles,
            unreached: Vec::new(),
            bindings,
            line,
        })
    }

    /// `{ Capability = Provider, Other = Stateful(first), … }`.
    fn provider_bindings(&mut self) -> Result<Vec<ProviderBinding>, Diagnostic> {
        self.expect_sym("{")?;
        let mut bindings = Vec::new();
        while !self.at_sym("}") {
            let (start, line) = (self.pos, self.line());
            let capability = self.name()?;
            self.expect_sym("=")?;
            let provider = self.name()?;
            let state = if matches!(self.peek(), Some(Token::Sym("("))) {
                let mut args = self.arguments()?;
                match (args.pop(), args.is_empty()) {
                    (Some((None, state)), true) => Some(state),
                    _ => {
                        return Err(Diagnostic::new(
                            line,
                            format!("`{provider}(…)` takes one value, its first state"),
                        ));
                    }
                }
            } else {
                None
            };
            self.finish(NodeKind::ProviderBinding, start);
            bindings.push(ProviderBinding {
                capability,
                provider,
                state,
                line,
            });
            if !self.at_sym("}") {
                self.expect_sym(",")?;
            }
        }
        if bindings.is_empty() {
            return self.error("expected a binding, `Capability = Provider`");
        }
        self.expect_sym("}")?;
        Ok(bindings)
    }
}
