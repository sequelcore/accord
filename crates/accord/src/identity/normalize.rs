//! Normalizing a function: its names replaced by positions, and the
//! canonical text its identity hashes.

use super::number_effectful_calls;
use crate::syntax::{
    Body, CHUNKS_TYPE, ClauseKind, Enum, Expr, Fed, Function, ITEM, Ordered, Owner, Program,
    Record, STATE, Stepped, Traversal, Type, stop_name,
};

fn normalized(b: &crate::Binder) -> crate::Binder {
    crate::Binder {
        name: format!("T{}", b.index),
        owner: String::new(),
        ..b.clone()
    }
}

/// The name of the field at `index`, normalized.
/// The normalized name every value-building form binds, which no Accord
/// name can be.
const BOUND: &str = "b!x";

fn field_name(index: usize) -> String {
    format!("x{index}")
}

/// The position of `name` among `fields`.
fn position(fields: &[(String, Type)], name: &str) -> usize {
    fields
        .iter()
        .position(|(f, _)| f == name)
        .unwrap_or_default()
}

#[derive(Clone)]
pub(super) struct Renamer<'a> {
    pub(super) program: &'a Program,
    pub(super) enums: Vec<&'a Enum>,
    pub(super) records: Vec<&'a Record>,
    pub(super) functions: Vec<&'a Function>,
}

impl<'a> Renamer<'a> {
    /// The enum's position, found or added; the types its fields hold are
    /// added with it.
    fn enum_index(&mut self, name: &str) -> usize {
        if let Some(index) = self.enums.iter().position(|e| e.name == name) {
            return index;
        }
        let Some(e) = self.program.enums.iter().find(|e| e.name == name) else {
            unreachable!("`check` rejects the unknown enum `{name}`")
        };
        self.enums.push(e);
        for (_, ty) in e.fields.iter().flatten() {
            self.ty(ty);
        }
        self.enums
            .iter()
            .position(|o| o.name == name)
            .unwrap_or_default()
    }

    /// The record's position, found or added; the types its fields hold are
    /// added with it.
    fn record_index(&mut self, name: &str) -> usize {
        if let Some(index) = self.records.iter().position(|r| r.name == name) {
            return index;
        }
        let Some(r) = self.program.records.iter().find(|r| r.name == name) else {
            unreachable!("`check` rejects the unknown record `{name}`")
        };
        self.records.push(r);
        for (_, ty) in &r.fields {
            self.ty(ty);
        }
        self.records
            .iter()
            .position(|o| o.name == name)
            .unwrap_or_default()
    }

    /// The enum at `index` with its names replaced by positions: `E{index}`,
    /// with variants `v0`, `v1`, ..., fields `x0`, `x1`, ... and no written
    /// values, which no proof reads.
    pub(super) fn enumeration(&mut self, index: usize) -> Enum {
        let e = self.enums[index];
        Enum {
            generic: crate::syntax::Generics {
                params: e.generic.params.iter().map(normalized).collect(),
                instance: None,
            },
            name: format!("E{index}"),
            public: false,
            variants: (0..e.variants.len()).map(|v| format!("v{v}")).collect(),
            values: vec![None; e.variants.len()],
            fields: e.fields.iter().map(|fields| self.fields(fields)).collect(),
            line: 0,
            file: 0,
        }
    }

    /// The record at `index` with its names replaced by positions.
    pub(super) fn record(&mut self, index: usize) -> Record {
        let r = self.records[index];
        Record {
            generic: crate::syntax::Generics {
                params: r.generic.params.iter().map(normalized).collect(),
                instance: None,
            },
            name: format!("R{index}"),
            public: false,
            fields: self.fields(&r.fields),
            line: 0,
            file: 0,
        }
    }

    fn fields(&mut self, fields: &[(String, Type)]) -> Vec<(String, Type)> {
        fields
            .iter()
            .enumerate()
            .map(|(index, (_, ty))| (field_name(index), self.ty(ty)))
            .collect()
    }

    pub(super) fn function_index(&mut self, name: &str) -> usize {
        if let Some(index) = self.functions.iter().position(|f| f.name == name) {
            return index;
        }
        let Some(f) = self.program.functions.iter().find(|f| f.name == name) else {
            unreachable!("`check` rejects the unknown function `{name}`")
        };
        self.functions.push(f);
        self.functions.len() - 1
    }

    fn ty(&mut self, ty: &Type) -> Type {
        match ty {
            Type::Parameter(b) => Type::Parameter(Box::new(normalized(b))),
            Type::Enum(name) => Type::Enum(format!("E{}", self.enum_index(name))),
            Type::Record(name) => Type::Record(format!("R{}", self.record_index(name))),
            Type::List(element) => Type::List(Box::new(self.ty(element))),
            Type::Map(key, value) => Type::Map(Box::new(self.ty(key)), Box::new(self.ty(value))),
            Type::Set(element) => Type::Set(Box::new(self.ty(element))),
            other => other.clone(),
        }
    }

    fn expr(&mut self, expr: &mut Expr, params: &[(String, Type)]) {
        match expr {
            Expr::Fold(_) => unreachable!("`check` turns every `fold` into a call"),
            Expr::Name(name, _) if name != "result" => {
                if let Some(index) = params.iter().position(|(n, _)| n == name) {
                    *name = format!("p{index}");
                }
            }
            Expr::Variant(owner, variant, _) => self.variant(owner, variant),
            Expr::Construct(owner, variant, args, _) => {
                let (e, v) = (owner.clone(), variant.clone());
                self.variant(owner, variant);
                let fields = self.source_enum(&e).fields_of(&v).to_vec();
                for (label, arg) in args {
                    self.expr(arg, params);
                    if let Some(label) = label {
                        *label = field_name(position(&fields, label));
                    }
                }
            }
            Expr::Record(name, fields, _) => {
                let index = self.record_index(name);
                let declared = &self.records[index].fields;
                let mut renamed: Vec<(String, Expr)> = std::mem::take(fields)
                    .into_iter()
                    .map(|(field, value)| (field_name(position(declared, &field)), value))
                    .collect();
                for (_, value) in &mut renamed {
                    self.expr(value, params);
                }
                *fields = renamed;
                *name = format!("R{index}");
            }
            Expr::Field(value, owner, field, _) => {
                self.expr(value, params);
                match owner {
                    Some(Owner::Record(name)) => {
                        let index = self.record_index(name);
                        *field = field_name(position(&self.records[index].fields, field));
                        *name = format!("R{index}");
                    }
                    Some(Owner::Variant(e, variant)) => {
                        let fields = self.source_enum(e).fields_of(variant).to_vec();
                        *field = field_name(position(&fields, field));
                        self.variant(e, variant);
                    }
                    None => {}
                }
            }
            Expr::Is(value, e, variant) => {
                self.expr(value, params);
                self.variant(e, variant);
            }
            Expr::Match(value, arms, _) => {
                self.expr(value, params);
                for arm in arms {
                    if let Some(test) = &mut arm.test {
                        self.expr(test, params);
                    }
                    self.expr(&mut arm.result, params);
                }
            }
            // A proof reads a `let`'s value wherever its name is in scope.
            // The name never reaches a script or a hash. The value stays where it was
            // written too, so its obligations hold once, whether or not the
            // name is read.
            Expr::Let(name, _, value, rest, _) => {
                inline(rest, name, value);
                name.clear();
                self.expr(value, params);
                self.expr(rest, params);
            }
            Expr::Not(inner) | Expr::Neg(inner, _) => self.expr(inner, params),
            Expr::Order(_, left, right, ordered) => {
                self.expr(left, params);
                self.expr(right, params);
                self.ordered(ordered);
            }
            Expr::Rational(_, args, _) => {
                for arg in args {
                    self.expr(arg, params);
                }
            }
            Expr::Keyed(_, operands, ordered, _) => {
                for operand in operands {
                    self.expr(operand, params);
                }
                self.ordered(ordered);
            }
            Expr::Binary(_, left, right)
            | Expr::Arith(_, left, right, _)
            | Expr::Concat(left, right, _) => {
                self.expr(left, params);
                self.expr(right, params);
            }
            Expr::If(condition, then, otherwise) => {
                self.expr(condition, params);
                self.expr(then, params);
                self.expr(otherwise, params);
            }
            Expr::List(items, element, _) => {
                for item in items {
                    self.expr(item, params);
                }
                if let Some(t) = element {
                    *t = self.ty(t);
                }
            }
            Expr::Call(name, args, _) => {
                for (label, arg) in args {
                    self.expr(arg, params);
                    *label = None;
                }
                *name = format!("f{}", self.function_index(name));
            }
            // A quantifier's name takes the next position after those in
            // scope, so its normalized name is unique where it is bound. Only
            // names are looked up here, so the type beside it is a stand-in.
            Expr::Quantified(_, name, range, condition, _) => {
                self.expr(range.list_mut(), params);
                let mut inner = params.to_vec();
                inner.push((std::mem::take(name), Type::Bool));
                *name = format!("p{}", params.len());
                self.expr(condition, &inner);
            }
            // No form is inside another's filter or body, but a copy of a
            // `let`'s value, which reads no name a form binds. So every form
            // binds the one name, and a copy read where more names are in
            // scope stays equal to the value it copies.
            Expr::Build(build) => {
                self.expr(build.range.list_mut(), params);
                let bound = Expr::Name(BOUND.to_string(), build.site.line);
                for part in build.filter.iter_mut().chain([&mut build.body]) {
                    inline(part, &build.name, &bound);
                    self.expr(part, params);
                }
                build.name = BOUND.to_string();
                for ty in [&mut build.element, &mut build.body_type]
                    .into_iter()
                    .flatten()
                {
                    *ty = self.ty(ty);
                }
                if let Some(order) = &mut build.order {
                    self.ordered(order);
                }
            }
            Expr::Length(list, _) | Expr::TextLength(list, _) | Expr::Decimal(list, _) => {
                self.expr(list, params)
            }
            Expr::Next(fields, _) => {
                for (_, value) in fields {
                    self.expr(value, params);
                }
            }
            Expr::Index(..) | Expr::Slice(..) | Expr::StartsWith(..) => {
                for child in expr.children_mut() {
                    self.expr(child, params);
                }
            }
            Expr::Bool(_) | Expr::Int(..) | Expr::Text(..) | Expr::Name(..) => {}
        }
    }

    /// `ordered` with its type and its enums' variants normalized.
    fn ordered(&mut self, ordered: &mut Ordered) {
        ordered.ty = self.ty(&ordered.ty);
        for (owner, variants) in &mut ordered.ranks {
            for variant in variants.iter_mut() {
                self.variant(&mut owner.clone(), variant);
            }
            *owner = format!("E{}", self.enum_index(owner));
        }
    }

    /// The source enum named `name`.
    fn source_enum(&self, name: &str) -> &'a Enum {
        let Some(e) = self.program.enums.iter().find(|e| e.name == name) else {
            unreachable!("`check` rejects the unknown enum `{name}`")
        };
        e
    }

    /// A variant of a source enum, as `E{index}` and `v{position}`.
    fn variant(&mut self, owner: &mut String, variant: &mut String) {
        let index = self.enum_index(owner);
        let position = self.enums[index]
            .variants
            .iter()
            .position(|v| v == variant)
            .unwrap_or_default();
        *owner = format!("E{index}");
        *variant = format!("v{position}");
    }

    /// `source` with its parameters, types and clauses normalized, and its
    /// body as written.
    pub(super) fn contract(&mut self, source: &Function) -> Function {
        let mut function = source.clone();
        function.generic.params = source.generic.params.iter().map(normalized).collect();
        function.params = source
            .params
            .iter()
            .enumerate()
            .map(|(index, (_, ty))| (format!("p{index}"), self.ty(ty)))
            .collect();
        function.ret = self.ty(&source.ret);
        for clause in &mut function.clauses {
            self.expr(&mut clause.expr, &source.params);
        }
        function
    }

    /// What the `fold`s that thread a state, among the first `direct`
    /// functions, say beyond their traversals' contracts: for each, its step,
    /// the positions of the step's parameters that take the state and the
    /// item, and `until`; then what those rely on, as far as it goes: the
    /// contract of each function past `direct`, with the body of a spec
    /// function, and each type not found before. Empty without such a `fold`.
    ///
    /// The caller writes these, so they are part of its identity. No script
    /// reads them, so this consumes a copy, made before any callee's body is
    /// normalized: what a body names can't change a position here.
    pub(super) fn folds(mut self, direct: usize) -> String {
        let (enums, records) = (self.enums.len(), self.records.len());
        let mut out = String::new();
        for index in 0..direct {
            let source = self.functions[index];
            if let Body::Fold(traversal) = &source.body
                && let Traversal::State(stepped) = &**traversal
            {
                out += &format!(" (fold f{index}{})", self.stepped(stepped, &source.params));
            }
        }
        if out.is_empty() {
            return out;
        }
        let mut index = direct;
        while index < self.functions.len() {
            let source = self.functions[index];
            let mut function = self.contract(source);
            if source.spec {
                self.body(&mut function, &source.params);
            }
            out += &format!(" (callee f{index}{})", canonical(&function, source.spec));
            index += 1;
        }
        for index in enums..self.enums.len() {
            out += &enum_shape(&self.enumeration(index));
        }
        for index in records..self.records.len() {
            out += &record_shape(&self.record(index));
        }
        out
    }

    /// The step of `stepped`, the positions of its parameters that take the
    /// state and the item, and `until`, which reads the traversal's `params`.
    fn stepped(&mut self, stepped: &Stepped, params: &[(String, Type)]) -> String {
        let Expr::Call(_, args, _) = &stepped.call else {
            unreachable!("`check` makes the step's call")
        };
        let taking = |name: &str| {
            args.iter()
                .position(|(_, arg)| matches!(arg, Expr::Name(n, _) if n == name))
                .expect("`check` gives the step the state and the item")
        };
        let step = self.function_index(&stepped.step);
        let mut out = format!(" f{step} {} {}", taking(STATE), taking(ITEM));
        if let Some(until) = &stepped.until {
            let mut until = until.clone();
            self.expr(&mut until, params);
            out += &format!(" (until {})", crate::obligation::term(&until));
        }
        out
    }

    /// The `until` of `traversal`, a `fold`'s, as a normalized function, and
    /// whether it repeats an effectful call; `None` without one. Its
    /// parameters are the state a step takes, the item it takes and the state
    /// it gives, the only one `until` reads.
    ///
    /// One script reads it and the function the `fold` is in, so its names
    /// follow that function's `taken` parameters, and the numbers of its
    /// effectful calls that function's `numbered` ones.
    ///
    /// The traversal is called `callee` in the unit.
    pub(super) fn stop(
        &mut self,
        traversal: &Function,
        callee: &str,
        taken: usize,
        mut numbered: usize,
    ) -> Option<(Function, bool)> {
        let Body::Fold(source) = &traversal.body else {
            return None;
        };
        let Traversal::State(source) = &**source else {
            return None;
        };
        let until = source.until.clone()?;
        let [(_, state), (_, read), ..] = traversal.params.as_slice() else {
            unreachable!("`check` gives a traversal a state and items")
        };
        // The scripts that read `until` read the step's contract too.
        self.function_index(&source.step);
        let item = match read {
            Type::Runtime(name) if name == CHUNKS_TYPE => Type::Bytes,
            _ => Type::Text,
        };
        let state = self.ty(state);
        let named = |offset: usize| format!("p{}", taken + offset);
        let mut stop = Function {
            name: stop_name(callee),
            params: vec![
                (named(0), state.clone()),
                (named(1), item),
                (named(2), state),
            ],
            ret: Type::Bool,
            clauses: Vec::new(),
            body: Body::Expr(until),
            ..traversal.clone()
        };
        let repeated = number_effectful_calls(self.program, &mut stop, &mut numbered);
        let mut names = vec![(String::new(), Type::Bool); taken + 2];
        names.push((STATE.to_string(), Type::Bool));
        self.body(&mut stop, &names);
        Some((stop, repeated))
    }

    /// `gives` with its enum, variants and fields normalized.
    fn gives(&mut self, gives: &mut Fed) {
        let fields = self
            .source_enum(&gives.name)
            .fields_of(&gives.interrupted)
            .to_vec();
        for field in [&mut gives.state, &mut gives.message] {
            *field = field_name(position(&fields, field));
        }
        for variant in [&mut gives.ended, &mut gives.interrupted] {
            self.variant(&mut gives.name.clone(), variant);
        }
        gives.name = format!("E{}", self.enum_index(&gives.name));
    }

    /// Normalizes the body of `function`, whose source parameters are `params`.
    pub(super) fn body(&mut self, function: &mut Function, params: &[(String, Type)]) {
        match &mut function.body {
            Body::Runtime => {}
            // A machine's traversal keeps its names, which are the machine's.
            Body::Fold(traversal) => {
                if let Traversal::State(stepped) = &mut **traversal {
                    self.expr(&mut stepped.call, params);
                    if let Some(until) = &mut stepped.until {
                        self.expr(until, params);
                    }
                    self.gives(&mut stepped.gives);
                }
            }
            Body::Expr(body) => self.expr(body, params),
            Body::Decide(rows, _) => {
                for row in rows {
                    if let Some(condition) = &mut row.condition {
                        self.expr(condition, params);
                    }
                    self.expr(&mut row.result, params);
                }
            }
        }
    }
}

/// The canonical text of a normalized enum.
pub(super) fn enum_shape(e: &Enum) -> String {
    let mut out = format!(" (enum {} {}", e.name, e.variants.len());
    if !e.generic.params.is_empty() {
        out += &format!(" (parameters {:?})", e.generic.params);
    }
    if e.has_fields() {
        out += &format!(" {:?}", e.fields);
    }
    out + ")"
}

/// The canonical text of a normalized record.
pub(super) fn record_shape(r: &Record) -> String {
    let mut out = format!(" (record {} {:?})", r.name, r.fields);
    if !r.generic.params.is_empty() {
        out += &format!(" (parameters {:?})", r.generic.params);
    }
    out
}

/// The canonical text of a normalized function's specification and body,
/// or of its contract alone.
pub(super) fn canonical(function: &Function, with_body: bool) -> String {
    let mut out = String::new();
    for binder in &function.generic.params {
        out += &format!(" (type {} {:?})", binder.name, binder.bound);
    }
    for (_, ty) in &function.params {
        out += &format!(" (param {ty:?})");
    }
    out += &format!(" (returns {:?})", function.ret);
    if function.is_runtime() {
        out += " (runtime)";
    }
    if !function.effects.is_empty() {
        let names: Vec<&str> = function.effects.iter().map(|e| e.name()).collect();
        out += &format!(" (effects {})", names.join(" "));
    }
    if function.spec {
        out += " (spec)";
    }
    if let Some(member) = function.machine {
        out += &format!(" (member {:?})", member.role);
    }
    for clause in &function.clauses {
        // A measure concerns only the calls in the function's own body, so
        // its callers' identities leave it out.
        if with_body || !matches!(clause.kind, ClauseKind::Open | ClauseKind::Decreases) {
            out += &format!(
                " ({:?}{} {})",
                clause.kind,
                if clause.helper { " helper" } else { "" },
                crate::obligation::term(&clause.expr)
            );
        }
    }
    if !with_body {
        return out;
    }
    match &function.body {
        Body::Runtime => {}
        // A replay runs the step again and again until `until` holds.
        Body::Fold(traversal) => {
            if let Traversal::State(stepped) = &**traversal {
                out += &format!(" (step {}", crate::obligation::term(&stepped.call));
                if let Some(until) = &stepped.until {
                    out += &format!(" (until {})", crate::obligation::term(until));
                }
                out += ")";
            }
        }
        Body::Expr(body) => out += &format!(" (body {})", crate::obligation::term(body)),
        Body::Decide(rows, _) => {
            out += " (decide";
            for row in rows {
                let condition = row
                    .condition
                    .as_ref()
                    .map_or("otherwise".to_string(), crate::obligation::term);
                out += &format!(" ({condition} {})", crate::obligation::term(&row.result));
            }
            out += ")";
        }
    }
    out
}

/// `expr` with every `name` it reads replaced by `value`.
fn inline(expr: &mut Expr, name: &str, value: &Expr) {
    // Disjoint effectful matches can reuse a generated binding. Inlining
    // a source let can nest them. The inner binding owns its body, but
    // its initializer still sees the outer scope.
    if let Expr::Let(inner, _, init, _, _) = expr
        && inner == name
    {
        inline(init, name, value);
        return;
    }
    if matches!(expr, Expr::Name(n, _) if n == name) {
        *expr = value.clone();
        return;
    }
    for child in expr.children_mut() {
        inline(child, name, value);
    }
}
