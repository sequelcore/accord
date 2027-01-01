//! Evaluating expressions and bodies, in code or with mathematical integers.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::machine::traverse;
use super::value::insert;
use super::{Host, Value, broken_requires, meets};
use crate::obligation::{Guard, MAX_LENGTH, MAX_TEXT_LENGTH, term};
use crate::syntax::{
    Arith, Body, Build, ClauseKind, Expr, Form, Function, ITEM, Keyed, MAX_DEPTH, Op, Ordered,
    Owner, Quantifier, Range, Site, Stepped, Traversal, Type,
};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Mode {
    Code,
    Math,
    /// Mathematical integers and guarded indexes in contracts.
    Spec,
}

pub(super) struct Env<'a> {
    pub(super) names: &'a [(String, Value)],
    pub(super) result: Option<&'a Value>,
    pub(super) mode: Mode,
    /// The functions a call may run.
    pub(super) functions: &'a [Function],
    /// When replaying a model, each call's value as the model gives it, by
    /// the call's term; a call then takes that value instead of running.
    pub(super) assumed: Option<&'a [(String, Value)]>,
    /// When replaying a model, the value it gives each call to the runtime,
    /// by the call's term: the runtime may give any value of its type, so a
    /// runtime call takes the model's whether or not `assumed` is set.
    pub(super) runtime: Option<&'a [(String, Value)]>,
    /// When `accord run` runs the program, what gives a runtime call its
    /// value where `runtime` and `assumed` don't.
    pub(super) host: Option<&'a dyn Host>,
    /// How many calls run inside the one this environment belongs to.
    pub(super) depth: usize,
    /// When set, the calls the run may make.
    pub(super) budget: Option<&'a Budget>,
}

/// The most calls, a call a function makes to itself in tail position
/// included, a run on values a solver gave may make. Such a run may be of a
/// mutant, which may never end, or of code proved to end only after as many
/// calls as the model's values allow.
pub(crate) const MAX_STEPS: usize = 100_000;

/// Only differential runs opt in. Replays and contract evaluation don't
/// observe calls as executions of proved code.
#[cfg(test)]
type CheckReturn = fn(&Function, &[(String, Value)], &Value, &[Function]) -> Result<(), String>;

/// The calls one or more runs may make between them, a call a function makes
/// to itself in tail position included. A run that would make one more
/// fails.
pub(crate) struct Budget {
    limit: usize,
    used: AtomicUsize,
    #[cfg(test)]
    pub(crate) check_return: Option<CheckReturn>,
}

impl Budget {
    pub(crate) fn new(limit: usize) -> Budget {
        Budget {
            limit,
            used: AtomicUsize::new(0),
            #[cfg(test)]
            check_return: None,
        }
    }

    /// How many calls the runs made, at most the limit.
    pub(crate) fn used(&self) -> usize {
        self.used.load(Ordering::Relaxed).min(self.limit)
    }

    /// Whether a run asked for more calls than the limit allows.
    pub(crate) fn exhausted(&self) -> bool {
        self.used.load(Ordering::Relaxed) > self.limit
    }

    /// One more call, or why the run can't make it.
    fn spend(&self, function: &str) -> Result<(), String> {
        if self.used.fetch_add(1, Ordering::Relaxed) < self.limit {
            Ok(())
        } else {
            Err(format!("`{function}` runs more than {} calls", self.limit))
        }
    }
}

/// How a run that needs more than `MAX_DEPTH` calls ends.
const TOO_DEEP: &str = "calls inside one another";

/// Whether `reason` is why a run needed more than `MAX_DEPTH` calls.
#[cfg(test)]
pub(crate) fn too_deep(reason: &str) -> bool {
    reason.ends_with(&format!("more than {MAX_DEPTH} {TOO_DEEP}"))
}

/// Whether `reason` is why a run gave up after `MAX_STEPS` calls.
#[cfg(test)]
pub(crate) fn too_long(reason: &str) -> bool {
    reason.ends_with(&format!("runs more than {MAX_STEPS} calls"))
}

impl<'a> Env<'a> {
    /// An environment with no functions to call and no assumed values.
    pub(super) fn plain(
        names: &'a [(String, Value)],
        result: Option<&'a Value>,
        mode: Mode,
    ) -> Env<'a> {
        Env {
            names,
            result,
            mode,
            functions: &[],
            assumed: None,
            runtime: None,
            host: None,
            depth: 0,
            budget: None,
        }
    }
}

impl<'a> Env<'a> {
    /// An environment for a contract's clauses, which may call the spec
    /// functions among `functions`, with mathematical integers.
    pub(super) fn contract(
        names: &'a [(String, Value)],
        result: Option<&'a Value>,
        functions: &'a [Function],
    ) -> Env<'a> {
        Env {
            functions,
            ..Env::plain(names, result, Mode::Spec)
        }
    }
}

impl Env<'_> {
    /// Runs a `fold`'s traversal that threads a state on `names`, the first
    /// state, the items or chunks and the step's other arguments: the step on
    /// each `host` gives, until the input ends, a read fails or `until`
    /// holds of the state. An item that isn't UTF-8, or an item or a chunk
    /// the step's `requires` doesn't admit, stops the run, as an argument does;
    /// `written` is the `fold` as written.
    fn step_through(
        &self,
        stepped: &Stepped,
        names: &[(String, Value)],
        host: &dyn Host,
        written: &str,
    ) -> Result<Value, String> {
        let [(named, first), (_, items), others @ ..] = names else {
            return Err(format!("`{written}` reads a state and items"));
        };
        let Expr::Call(step, args, _) = &stepped.call else {
            return Err(format!("`{written}` calls its step"));
        };
        let Some(step) = self.functions.iter().find(|f| f.name == *step) else {
            return Err(format!("`{}` can't be run here", stepped.step));
        };
        let gives = &stepped.gives;
        let at = |why: String| format!("`{written}`: {why}");
        let give = |variant: &str, state: Value, mut fields: Vec<(String, Value)>| {
            fields.insert(0, (gives.state.clone(), state));
            Value::Variant(gives.name.clone(), variant.to_string(), fields)
        };
        let mut state = first.clone();
        let chunked = matches!(items, Value::Runtime(ty, _) if ty == "Chunks");
        let noun = if chunked { "chunk" } else { "item" };
        let mut read = 0i64;
        loop {
            let next = if chunked {
                host.chunk(items)
            } else {
                host.item(items)
            };
            let bytes = match next {
                Ok(Some(bytes)) => bytes,
                Ok(None) => return Ok(give(&gives.ended, state, Vec::new())),
                Err(message) => {
                    return Ok(give(
                        &gives.interrupted,
                        state,
                        vec![(gives.message.clone(), Value::Text(message))],
                    ));
                }
            };
            read += 1;
            let item = if chunked {
                Value::list(bytes.into_iter().map(|b| Value::Int(b.into())).collect())
            } else {
                Value::Text(accord_runtime::item_text(read, bytes).map_err(at)?)
            };

            let mut bound = vec![(named.clone(), state), (ITEM.to_string(), item)];
            bound.extend(others.iter().cloned());
            let env = Env {
                names: &bound,
                result: None,
                mode: Mode::Code,
                assumed: None,
                runtime: None,
                host: Some(host),
                depth: self.depth,
                ..*self
            };
            let given = step
                .params
                .iter()
                .zip(args)
                .map(|((param, _), (_, arg))| Ok((param.clone(), env.eval(arg)?)))
                .collect::<Result<Vec<_>, String>>()?;
            if let Some(clause) = broken_requires(step, &given, self.functions)? {
                return Err(at(format!(
                    "{noun} {read} breaks `{clause}` of `{}`",
                    step.name
                )));
            }
            state = env.eval(&stepped.call)?;
            if let Some(until) = &stepped.until {
                let names = [(named.clone(), state.clone())];
                let stops = Env {
                    names: &names,
                    ..env
                }
                .boolean(until)?;
                if stops {
                    return Ok(give(&gives.ended, state, Vec::new()));
                }
            }
        }
    }

    /// The value of an operation on a map or a set.
    fn keyed(
        &self,
        keyed: Keyed,
        operands: &[Expr],
        ordered: &Ordered,
        site: &Site,
    ) -> Result<Value, String> {
        let mut values = keyed
            .evaluated(operands)
            .into_iter()
            .map(|o| self.eval(o))
            .collect::<Result<Vec<_>, _>>()?;
        if keyed == Keyed::Has {
            // Back to the map or set, then the key.
            values.reverse();
        }
        let entries = |collection: &Value| -> Vec<Value> {
            match collection {
                Value::Map(entries) => entries.iter().map(|(k, _)| k.clone()).collect(),
                Value::Set(values) => (**values).clone(),
                _ => unreachable!("`check` applies a map's operations only to a map or a set"),
            }
        };
        Ok(match (keyed, values.as_slice()) {
            (Keyed::Empty, _) => match ordered.ty {
                Type::Map(..) => Value::Map(Arc::new(Vec::new())),
                _ => Value::Set(Arc::new(Vec::new())),
            },
            (Keyed::Insert, [collection, key, rest @ ..]) => {
                let grown = insert(collection, key.clone(), rest.first().cloned(), ordered);
                if self.mode == Mode::Code && entries(&grown).len() as u64 > MAX_LENGTH {
                    return Err(format!(
                        "`{}` holds more entries than a map holds",
                        site.text
                    ));
                }
                grown
            }
            (Keyed::Get, [Value::Map(entries), key]) => entries
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.clone())
                .ok_or(format!(
                    "`{}` looks up a key the map doesn't hold",
                    site.text
                ))?,
            (Keyed::Has, [collection, key]) => Value::Bool(entries(collection).contains(key)),
            (Keyed::Keys, [collection]) => Value::list(entries(collection)),
            (Keyed::Size, [collection]) => Value::Int(entries(collection).len() as i128),
            _ => unreachable!("`check` gives each operation on a map its operands"),
        })
    }

    pub(super) fn eval(&self, expr: &Expr) -> Result<Value, String> {
        match expr {
            Expr::Fold(_) => unreachable!("`check` turns every `fold` into a call"),
            Expr::Bool(b) => Ok(Value::Bool(*b)),
            Expr::Int(n, _) => Ok(Value::Int(*n)),
            Expr::Text(t, _) => Ok(Value::Text(t.clone())),
            Expr::List(items, ..) => Ok(Value::list(
                items
                    .iter()
                    .map(|i| self.eval(i))
                    .collect::<Result<_, _>>()?,
            )),
            Expr::Variant(owner, name, _) => {
                Ok(Value::Variant(owner.clone(), name.clone(), Vec::new()))
            }
            Expr::Construct(owner, name, args, _) => Ok(Value::Variant(
                owner.clone(),
                name.clone(),
                args.iter()
                    .map(|(label, arg)| Ok((label.clone().unwrap_or_default(), self.eval(arg)?)))
                    .collect::<Result<_, String>>()?,
            )),
            Expr::Record(name, fields, _) => Ok(Value::Record(
                name.clone(),
                fields
                    .iter()
                    .map(|(field, value)| Ok((field.clone(), self.eval(value)?)))
                    .collect::<Result<_, String>>()?,
            )),
            Expr::Field(value, owner, field, _) => {
                let fields = match (self.eval(value)?, owner) {
                    (Value::Record(_, fields), Some(Owner::Record(_))) => fields,
                    (Value::Variant(_, got, fields), Some(Owner::Variant(_, want)))
                        if got == *want =>
                    {
                        fields
                    }
                    (other, _) => {
                        return Err(format!("`{}` has no field `{field}`", other.source()));
                    }
                };
                fields
                    .into_iter()
                    .find(|(name, _)| name == field)
                    .map(|(_, value)| value)
                    .ok_or(format!("no field `{field}`"))
            }
            Expr::Is(value, _, want) => match self.eval(value)? {
                Value::Variant(_, got, _) => Ok(Value::Bool(got == *want)),
                other => Err(format!("`{}` isn't a variant", other.source())),
            },
            // The first arm whose test holds; the tests cover every variant.
            Expr::Match(value, arms, _) => {
                for arm in arms {
                    let holds = match &arm.test {
                        Some(test) => self.boolean(test)?,
                        None => true,
                    };
                    if holds {
                        return self.eval(&arm.result);
                    }
                }
                Err(format!("no arm matches `{}`", self.eval(value)?.source()))
            }
            Expr::Name(name, _) if name == "result" => self
                .result
                .cloned()
                .ok_or("`result` has no value here".to_string()),
            Expr::Name(name, _) => self
                .names
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.clone())
                .ok_or(format!("`{name}` has no value")),
            Expr::Not(inner) => Ok(Value::Bool(!self.boolean(inner)?)),
            Expr::Binary(op, left, right) => {
                let l = self.eval(left)?;
                // Specification indexes are proved only under the matching
                // guard in spec_indexes. Executable code evaluates both sides.
                if self.mode == Mode::Spec {
                    match (op, &l) {
                        (Op::Implies, Value::Bool(false)) => return Ok(Value::Bool(true)),
                        (Op::Or, Value::Bool(true)) => return Ok(Value::Bool(true)),
                        (Op::And, Value::Bool(false)) => return Ok(Value::Bool(false)),
                        _ => {}
                    }
                }
                let r = self.eval(right)?;
                let ints = || match (&l, &r) {
                    (Value::Int(a), Value::Int(b)) => Ok((*a, *b)),
                    _ => Err("an ordering needs integers".to_string()),
                };
                let bools = || match (&l, &r) {
                    (Value::Bool(a), Value::Bool(b)) => Ok((*a, *b)),
                    _ => Err("a connective needs `Bool` values".to_string()),
                };
                Ok(Value::Bool(match op {
                    Op::In => match &r {
                        Value::List(items) => items.contains(&l),
                        _ => return Err("`in` needs a list".to_string()),
                    },
                    Op::Eq => l == r,
                    Op::Ne => l != r,
                    Op::Lt => ints().map(|(a, b)| a < b)?,
                    Op::Le => ints().map(|(a, b)| a <= b)?,
                    Op::Gt => ints().map(|(a, b)| a > b)?,
                    Op::Ge => ints().map(|(a, b)| a >= b)?,
                    Op::And => bools().map(|(a, b)| a && b)?,
                    Op::Or => bools().map(|(a, b)| a || b)?,
                    Op::Implies => bools().map(|(a, b)| !a || b)?,
                }))
            }
            Expr::If(condition, then, otherwise) => {
                if self.boolean(condition)? {
                    self.eval(then)
                } else {
                    self.eval(otherwise)
                }
            }
            Expr::Rational(name, args, _) => {
                use crate::rat::Rat;
                match name.as_str() {
                    "rat" => Ok(Value::Rat(Rat::integer(self.int(&args[0])?))),
                    "ratio" => Ok(Value::Rat(
                        Rat::integer(self.int(&args[0])?)
                            .calc(Arith::Div, &Rat::integer(self.int(&args[1])?))?,
                    )),
                    "parse_rat" => Ok(Value::list(
                        Rat::parse(&self.text(&args[0])?)
                            .into_iter()
                            .map(Value::Rat)
                            .collect(),
                    )),
                    "format_rat" => {
                        let Value::Rat(x) = self.eval(&args[0])? else {
                            unreachable!()
                        };
                        Ok(Value::Text(x.format(self.int(&args[1])?)?))
                    }
                    _ => unreachable!(),
                }
            }
            Expr::Arith(op, left, right, site) if site.width.is_none() => {
                let (Value::Rat(a), Value::Rat(b)) = (self.eval(left)?, self.eval(right)?) else {
                    unreachable!()
                };
                Ok(Value::Rat(a.calc(*op, &b)?))
            }
            Expr::Neg(inner, site) if site.width.is_none() => {
                let Value::Rat(x) = self.eval(inner)? else {
                    unreachable!()
                };
                Ok(Value::Rat(x.neg()))
            }
            Expr::Arith(op, left, right, site) => {
                let (a, b) = (self.int(left)?, self.int(right)?);
                let value = match op {
                    Arith::Add => a.checked_add(b),
                    Arith::Sub => a.checked_sub(b),
                    Arith::Mul => a.checked_mul(b),
                    Arith::Div => unreachable!(),
                }
                .ok_or(format!("`{}` is too large to evaluate", site.text))?;
                self.fits(value, site)
            }
            Expr::Neg(inner, site) => {
                let value = self.int(inner)?.checked_neg();
                self.fits(
                    value.ok_or(format!("`{}` is too large to evaluate", site.text))?,
                    site,
                )
            }
            Expr::Call(name, args, site) => {
                let Some(callee) = self.functions.iter().find(|f| f.name == *name) else {
                    return Err(format!("`{name}` can't be run here"));
                };
                let names = callee
                    .params
                    .iter()
                    .zip(args)
                    .map(|((param, _), (_, arg))| Ok((param.clone(), self.eval(arg)?)))
                    .collect::<Result<Vec<_>, String>>()?;
                if let Some(clause) = broken_requires(callee, &names, self.functions)? {
                    return Err(format!("`{}` breaks `{clause}`", site.text));
                }
                if callee.is_runtime() {
                    let key = term(expr);
                    let given = self
                        .runtime
                        .into_iter()
                        .chain(self.assumed)
                        .flatten()
                        .find(|(t, _)| *t == key)
                        .map(|(_, v)| v.clone());
                    return match (given, self.host) {
                        (Some(value), _) => Ok(value),
                        (None, Some(host)) => match &callee.body {
                            Body::Fold(traversal) => match &**traversal {
                                Traversal::Machine(feed) => {
                                    traverse(feed, &names, self.functions, host, &site.text)
                                }
                                Traversal::State(stepped) => {
                                    self.step_through(stepped, &names, host, &site.text)
                                }
                            },
                            _ if callee.is_abstract_operation() => {
                                let provided = host.provided(name).ok_or_else(|| {
                                    format!("nothing is bound to provide `{}`", site.text)
                                })?;
                                provided.answer(names, |names| {
                                    self.enter(provided.function, names, site)
                                })
                            }
                            _ => host.call(&callee.name, &names),
                        },
                        (None, None) if callee.is_abstract_operation() => Err(format!(
                            "`{}` is a capability's, which runs only with a provider bound to it",
                            site.text
                        )),
                        (None, None) => Err(format!(
                            "`{}` is the runtime's, which only `accord run` provides",
                            site.text
                        )),
                    };
                }
                // A spec function is its own definition: it always runs.
                if let Some(assumed) = self.assumed.filter(|_| !callee.spec) {
                    // A call takes the model's value only where its callee's
                    // contract admits it.
                    let key = term(expr);
                    let value = assumed
                        .iter()
                        .find(|(t, _)| *t == key)
                        .map(|(_, v)| v.clone())
                        .ok_or(format!("the model gives `{}` no value", site.text))?;
                    if !meets(callee, &names, &value, self.functions)? {
                        return Err(format!(
                            "the model's value of `{}` breaks its contract",
                            site.text
                        ));
                    }
                    return Ok(value);
                }
                self.enter(callee, &names, site)
            }
            Expr::Quantified(quantifier, name, range, condition, _) => {
                self.quantified(*quantifier, name, range, condition)
            }
            Expr::Build(build) => self.build(build),
            Expr::Let(name, _, value, rest, _) => {
                let mut names = self.names.to_vec();
                names.push((name.clone(), self.eval(value)?));
                Env {
                    names: &names,
                    ..*self
                }
                .eval(rest)
            }
            Expr::Length(list, _) => Ok(Value::Int(self.list(list)?.len() as i128)),
            Expr::TextLength(text, _) => Ok(Value::Int(self.text(text)?.chars().count() as i128)),
            // In code, the text a join makes must fit in a `Text`.
            Expr::Concat(left, right, site) => {
                let joined = self.text(left)? + &self.text(right)?;
                if self.mode == Mode::Code && joined.chars().count() as u64 > MAX_TEXT_LENGTH {
                    return Err(format!("`{}` is longer than a `Text` holds", site.text));
                }
                Ok(Value::Text(joined))
            }
            Expr::Decimal(value, _) => Ok(Value::Text(self.int(value)?.to_string())),
            // Maps and sets keep their entries in the built-in order, so
            // equal contents are equal values.
            Expr::Order(op @ (Op::Eq | Op::Ne), left, right, _) => {
                let (l, r) = (self.eval(left)?, self.eval(right)?);
                Ok(Value::Bool((l == r) == (*op == Op::Eq)))
            }
            Expr::Order(op, left, right, ordered) => {
                let order = super::value::order(&self.eval(left)?, &self.eval(right)?, ordered);
                Ok(Value::Bool(match op {
                    Op::Lt => order.is_lt(),
                    Op::Le => order.is_le(),
                    Op::Gt => order.is_gt(),
                    Op::Ge => order.is_ge(),
                    _ => unreachable!("`check` writes only orderings as an `Order`"),
                }))
            }
            // The state a transition ends in, as its fields' values in order.
            Expr::Next(fields, _) => fields
                .iter()
                .map(|(_, value)| self.eval(value))
                .collect::<Result<_, _>>()
                .map(Value::list),
            Expr::Keyed(keyed, operands, ordered, site) => {
                self.keyed(*keyed, operands, ordered, site)
            }
            Expr::Index(list, index, site) => {
                let items = self.list(list)?;
                usize::try_from(self.int(index)?)
                    .ok()
                    .and_then(|at| items.get(at).cloned())
                    .ok_or(format!("`{}` is out of range", site.text))
            }
            Expr::Slice(text, from, to, site) => {
                let text = self.text(text)?;
                let from = self.int(from)?;
                let to = match to {
                    Some(to) => self.int(to)?,
                    None => from + 1,
                };
                let length = text.chars().count() as i128;
                if !(0 <= from && from <= to && to <= length) {
                    return Err(format!("`{}` is out of range", site.text));
                }
                // Both bounds are within the text, so they fit a `usize`.
                let (from, to) = (from as usize, to as usize);
                Ok(Value::Text(
                    text.chars().skip(from).take(to - from).collect(),
                ))
            }
            Expr::StartsWith(text, prefix, _) => Ok(Value::Bool(
                self.text(text)?.starts_with(&self.text(prefix)?),
            )),
        }
    }

    pub(super) fn list(&self, expr: &Expr) -> Result<Arc<Vec<Value>>, String> {
        match self.eval(expr)? {
            Value::List(items) => Ok(items),
            _ => Err("expected a list".to_string()),
        }
    }

    pub(super) fn text(&self, expr: &Expr) -> Result<String, String> {
        match self.eval(expr)? {
            Value::Text(text) => Ok(text),
            _ => Err("expected a `Text`".to_string()),
        }
    }

    /// `all`, `any` or `count` over `range`, evaluating the condition for
    /// every element, as its obligations hold for every element.
    fn quantified(
        &self,
        quantifier: Quantifier,
        name: &str,
        range: &Range,
        condition: &Expr,
    ) -> Result<Value, String> {
        let items = self.list(range.list())?;
        let mut holds = 0;
        for (index, item) in items.iter().enumerate() {
            let bound = match range {
                Range::Elements(_) => item.clone(),
                Range::Indices(_) => Value::Int(index as i128),
            };
            let mut names = self.names.to_vec();
            names.push((name.to_string(), bound));
            let env = Env {
                names: &names,
                ..*self
            };
            holds += usize::from(env.boolean(condition)?);
        }
        Ok(match quantifier {
            Quantifier::All => Value::Bool(holds == items.len()),
            Quantifier::Any => Value::Bool(holds > 0),
            Quantifier::Count => Value::Int(holds as i128),
        })
    }

    /// Each element `build` keeps, with its body's value: its value, or
    /// its key. The filter and body run for every element, in order.
    fn kept(&self, build: &Build) -> Result<Vec<(Value, Value)>, String> {
        let items = self.list(build.range.list())?;
        let mut out = Vec::new();
        for (index, item) in items.iter().enumerate() {
            let bound = match build.range {
                Range::Elements(_) => item.clone(),
                Range::Indices(_) => Value::Int(index as i128),
            };
            let mut names = self.names.to_vec();
            names.push((build.name.clone(), bound.clone()));
            let env = Env {
                names: &names,
                ..*self
            };
            let keep = match &build.filter {
                Some(filter) => env.boolean(filter)?,
                None => true,
            };
            if keep {
                out.push((bound, env.eval(&build.body)?));
            }
        }
        Ok(out)
    }

    /// A `sum`'s running totals, from 0 before any element to the sum after
    /// the last, as mathematical integers.
    pub(super) fn running_totals(&self, build: &Build) -> Result<Vec<i128>, String> {
        let mut totals = vec![0];
        let mut total: i128 = 0;
        for (_, value) in self.kept(build)? {
            let Value::Int(value) = value else {
                return Err("`sum` adds integers".to_string());
            };
            total = total
                .checked_add(value)
                .ok_or(format!("`{}` is too large to evaluate", build.site.text))?;
            totals.push(total);
        }
        Ok(totals)
    }

    /// The value `for`, `sum`, `group` or `sort` builds. In code, a `sum`
    /// whose running total leaves its type stops the run, as `+` would.
    fn build(&self, build: &Build) -> Result<Value, String> {
        let order = |a: &Value, b: &Value| match &build.order {
            Some(ordered) => super::value::order(a, b, ordered),
            None => unreachable!("`check` orders the key of every `group` and `sort`"),
        };
        Ok(match build.form {
            Form::For => Value::list(self.kept(build)?.into_iter().map(|(_, v)| v).collect()),
            Form::Sum if build.body_type == Some(crate::Type::Rat) => {
                let mut total = crate::rat::Rat::integer(0);
                for (_, x) in self.kept(build)? {
                    let Value::Rat(x) = x else { unreachable!() };
                    total = total.calc(Arith::Add, &x)?;
                }
                Value::Rat(total)
            }
            Form::Sum => {
                let totals = self.running_totals(build)?;
                for total in &totals {
                    self.fits(*total, &build.site)?;
                }
                Value::Int(totals.last().copied().unwrap_or(0))
            }
            Form::Group => {
                let mut groups: Vec<(Value, Vec<Value>)> = Vec::new();
                for (element, key) in self.kept(build)? {
                    match groups.binary_search_by(|(k, _)| order(k, &key)) {
                        Ok(at) => groups[at].1.push(element),
                        Err(at) => groups.insert(at, (key, vec![element])),
                    }
                }
                Value::Map(Arc::new(
                    groups
                        .into_iter()
                        .map(|(key, elements)| (key, Value::list(elements)))
                        .collect(),
                ))
            }
            // `sort_by` is stable: elements with equal keys keep their order.
            Form::Sort => {
                let mut kept = self.kept(build)?;
                kept.sort_by(|(_, a), (_, b)| order(a, b));
                Value::list(kept.into_iter().map(|(element, _)| element).collect())
            }
        })
    }

    fn fits(&self, value: i128, site: &Site) -> Result<Value, String> {
        match site.width {
            Some(width)
                if self.mode == Mode::Code && !(width.min()..=width.max()).contains(&value) =>
            {
                Err(format!("`{}` overflows `{}`", site.text, width.name()))
            }
            _ => Ok(Value::Int(value)),
        }
    }

    pub(super) fn boolean(&self, expr: &Expr) -> Result<bool, String> {
        match self.eval(expr)? {
            Value::Bool(b) => Ok(b),
            _ => Err("expected a `Bool`".to_string()),
        }
    }

    pub(super) fn int(&self, expr: &Expr) -> Result<i128, String> {
        match self.eval(expr)? {
            Value::Int(n) => Ok(n),
            _ => Err("expected an integer".to_string()),
        }
    }

    pub(super) fn guard(&self, guard: &Guard) -> Result<bool, String> {
        let value = match guard.condition {
            Some(condition) => self.boolean(condition)?,
            None => true,
        };
        Ok(value == guard.holds)
    }
}

/// The index of the first row whose condition holds, if any.
pub(super) fn first_row(function: &Function, env: &Env) -> Result<Option<usize>, String> {
    let Body::Decide(rows, _) = &function.body else {
        return Ok(None);
    };
    for (index, row) in rows.iter().enumerate() {
        let holds = match &row.condition {
            Some(condition) => env.boolean(condition)?,
            None => true,
        };
        if holds {
            return Ok(Some(index));
        }
    }
    Ok(None)
}

/// The stack a run that may recurse gets: room for `MAX_DEPTH` calls in a
/// debug build, which takes tens of kilobytes for each, whatever stack the
/// caller's thread has.
#[cfg(not(target_arch = "wasm32"))]
const DEEP_STACK: usize = 256 << 20;

/// Whether `function` may call itself.
fn measured(function: &Function) -> bool {
    function
        .clauses
        .iter()
        .any(|c| c.kind == ClauseKind::Decreases)
}

// The browser's whole check already runs in a disposable worker.
#[cfg(target_arch = "wasm32")]
fn deep<T>(_share_while_idle: bool, run: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    run()
}

/// `run` on a thread of its own with `DEEP_STACK`, or on the current
/// `DEEP_STACK` thread when it is idle (between tail steps of a bounded
/// recursive run). Nested recursion while the stack is in use always gets
/// a fresh stack so deep code + recursive contracts never share one.
#[cfg(not(target_arch = "wasm32"))]
fn deep<T: Send>(
    share_while_idle: bool,
    run: impl FnOnce() -> Result<T, String> + Send,
) -> Result<T, String> {
    thread_local! {
        static DEEP_STACK_IDLE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    struct Restore;
    impl Drop for Restore {
        fn drop(&mut self) {
            DEEP_STACK_IDLE.set(true);
        }
    }
    if DEEP_STACK_IDLE.replace(false) {
        let _restore = Restore;
        return run();
    }
    #[cfg(test)]
    let starts = tests::SPAWNS.with_borrow(Arc::clone);
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(DEEP_STACK)
            .spawn_scoped(scope, move || {
                #[cfg(test)]
                {
                    starts.fetch_add(1, Ordering::Relaxed);
                    tests::SPAWNS.replace(starts);
                }
                DEEP_STACK_IDLE.set(share_while_idle);
                run()
            })
            .map_err(|e| format!("the interpreter couldn't start a thread: {e}"))?
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

/// What a tail position of a function gives: its value, or the arguments of
/// a call the function makes to itself there.
enum Tail {
    Value(Value),
    Again(Vec<(String, Value)>),
}

/// The function's value. A call it makes to itself in tail position runs
/// the body again with the call's arguments, in this same frame: such calls
/// take no stack, however many there are.
///
/// A function owns the files it opens and the inputs it splits into items:
/// the host lets go of them when it returns, however it returns, and when
/// it calls itself in tail position if no parameter can carry them on.
/// `items` needs no effect, so any function may own some.
pub(super) fn body(function: &Function, env: &Env) -> Result<Value, String> {
    // Keep the stack around for the whole bounded replay. A stalled
    // recursive mutant can call a helper on every one of its tail steps.
    if env.depth == 0 && env.budget.is_some() && measured(function) {
        return deep(true, || run_body(function, env));
    }
    run_body(function, env)
}

fn run_body(function: &Function, env: &Env) -> Result<Value, String> {
    let Some(host) = env.host else {
        return frame(function, env, &mut || {});
    };
    let mut mark = host.mark();
    let mut ends = None;
    let value = frame(function, env, &mut || {
        if *ends.get_or_insert_with(|| !host.carries(&function.name)) {
            host.release(mark);
            mark = host.mark();
        }
    });
    host.release(mark);
    value
}

/// [`body`], calling `again` before each call the function makes to
/// itself in tail position runs, once its arguments are computed.
fn frame(function: &Function, env: &Env, again: &mut dyn FnMut()) -> Result<Value, String> {
    let mut names = env.names.to_vec();
    loop {
        if let Some(budget) = env.budget {
            budget.spend(&function.name)?;
        }
        let here = Env {
            names: &names,
            ..*env
        };
        let start = match &function.body {
            Body::Runtime | Body::Fold(_) => {
                return Err(format!(
                    "`{}` is the runtime's, which only `accord run` provides",
                    function.name
                ));
            }
            Body::Expr(body) => body,
            Body::Decide(rows, _) => match first_row(function, &here)? {
                Some(index) => &rows[index].result,
                None => return Err("no row matches".to_string()),
            },
        };
        match here.tail(function, start)? {
            Tail::Value(value) => return Ok(value),
            Tail::Again(next) => {
                again();
                names = next;
            }
        }
    }
}

impl Env<'_> {
    /// Runs `callee` on `names`, inside the call at `site`.
    fn enter(
        &self,
        callee: &Function,
        names: &[(String, Value)],
        site: &Site,
    ) -> Result<Value, String> {
        let depth = self.depth + 1;
        if depth >= MAX_DEPTH {
            return Err(format!(
                "`{}` runs more than {MAX_DEPTH} {TOO_DEEP}",
                site.text
            ));
        }
        // A spec function's integers are mathematical, wherever
        // it is called from.
        let mode = if callee.spec { Mode::Spec } else { self.mode };
        let env = Env {
            names,
            result: None,
            mode,
            functions: self.functions,
            assumed: None,
            runtime: None,
            host: self.host,
            depth,
            budget: self.budget,
        };
        let result = if self.depth == 0 && self.functions.iter().any(measured) {
            deep(false, || body(callee, &env))
        } else {
            body(callee, &env)
        }?;
        #[cfg(test)]
        if let Some(check) = self.budget.and_then(|b| b.check_return) {
            check(callee, names, &result, self.functions)?;
        }
        Ok(result)
    }

    /// `expr`, in tail position of `function`: an `if` or a `match` passes
    /// its tail position on; a call to `function` itself gives its
    /// arguments, once its `requires` holds of them. When replaying a model,
    /// the call takes the model's value instead, as any call does.
    fn tail(&self, function: &Function, expr: &Expr) -> Result<Tail, String> {
        match expr {
            Expr::If(condition, then, otherwise) => {
                let next = if self.boolean(condition)? {
                    then
                } else {
                    otherwise
                };
                self.tail(function, next)
            }
            Expr::Match(value, arms, _) => {
                for arm in arms {
                    let holds = match &arm.test {
                        Some(test) => self.boolean(test)?,
                        None => true,
                    };
                    if holds {
                        return self.tail(function, &arm.result);
                    }
                }
                Err(format!("no arm matches `{}`", self.eval(value)?.source()))
            }
            Expr::Let(name, _, value, rest, _) => {
                let mut names = self.names.to_vec();
                names.push((name.clone(), self.eval(value)?));
                Env {
                    names: &names,
                    ..*self
                }
                .tail(function, rest)
            }
            Expr::Call(name, args, site)
                if *name == function.name && (self.assumed.is_none() || function.spec) =>
            {
                let names = function
                    .params
                    .iter()
                    .zip(args)
                    .map(|((param, _), (_, arg))| Ok((param.clone(), self.eval(arg)?)))
                    .collect::<Result<Vec<_>, String>>()?;
                if let Some(clause) = broken_requires(function, &names, self.functions)? {
                    return Err(format!("`{}` breaks `{clause}`", site.text));
                }
                Ok(Tail::Again(names))
            }
            _ => self.eval(expr).map(Tail::Value),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{Env, Mode, Value};
    use crate::syntax::Expr;

    #[cfg(not(target_arch = "wasm32"))]
    thread_local! {
        // Include threads started from inside the replay, isolated from
        // unrelated tests running concurrently.
        pub(super) static SPAWNS: std::cell::RefCell<Arc<super::AtomicUsize>> = Default::default();
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn stalled_scan_shares_one_stack_across_tail_steps() {
        // Like wc's scan mutant 3, k stalls but the accumulator changes.
        let mut program = crate::syntax::parse(
            "fn step(p: i64) -> i64 { p + 1 }
             fn scan(k: i64, p: i64) -> i64
                 decreases 1 - k
             { if k == 1 { p } else { scan(k: k + 0, p: step(p: p)) } }",
        )
        .unwrap();
        crate::check::check(&mut program, &[]).expect("checks");
        let names = vec![("k".into(), Value::Int(0)), ("p".into(), Value::Int(0))];
        let budget = super::Budget::new(2_000);
        let starts = Arc::new(super::AtomicUsize::new(0));
        SPAWNS.replace(starts.clone());
        let err = crate::interpret::execute(
            &program.functions[1],
            &names,
            &program.functions,
            Some(&budget),
        )
        .unwrap_err();
        assert!(budget.exhausted(), "{err}");
        assert_eq!(starts.load(super::Ordering::Relaxed), 1);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn deep_recursion_into_recursive_requires_gets_its_own_stack() {
        let mut program = crate::syntax::parse(
            "spec fn s(n: i64) -> i64
                 decreases n
             { if n <= 0 { 0 } else { s(n: n - 1) + 0 } }
             fn g(x: i64) -> i64
                 requires s(n: 50) >= 0
             { x }
             fn f(n: i64) -> i64
                 requires n >= 0
                 decreases n
             { if n == 0 { g(x: 0) } else { f(n: n - 1) + 0 } }",
        )
        .unwrap();
        crate::check::check(&mut program, &[]).expect("checks");
        let names = vec![("n".into(), Value::Int(50))];
        let starts = Arc::new(super::AtomicUsize::new(0));
        SPAWNS.replace(starts.clone());
        let value =
            crate::interpret::execute(&program.functions[2], &names, &program.functions, None)
                .expect("runs");
        assert_eq!(value, Value::Int(0));
        assert!(
            starts.load(super::Ordering::Relaxed) >= 2,
            "nested recursive requires must not reuse an active deep stack"
        );
    }

    #[test]
    fn reading_a_list_shares_it_instead_of_copying_it() {
        let items: Arc<Vec<Value>> = Arc::new((0..100_000).map(Value::Int).collect());
        let names = vec![("xs".to_string(), Value::List(Arc::clone(&items)))];
        let env = Env::plain(&names, None, Mode::Code);
        let xs = Expr::Name("xs".to_string(), 1);
        let Ok(Value::List(read)) = env.eval(&xs) else {
            panic!("`xs` is a list");
        };
        assert!(Arc::ptr_eq(&read, &items), "a name's list is shared");
        let indexed = env.list(&xs).expect("`xs` is a list");
        assert!(
            Arc::ptr_eq(&indexed, &items),
            "indexing reads the shared list"
        );
    }

    #[test]
    fn a_run_on_a_solvers_values_gives_up_after_max_steps_calls() {
        // A mutant can call itself in tail position with the arguments it
        // was given, which runs in one frame and would never end.
        let program = crate::syntax::parse("fn forever(n: i64) -> i64\n{\n    forever(n: n)\n}\n")
            .expect("parses");
        let names = vec![("n".to_string(), Value::Int(1))];
        let reason =
            crate::interpret::result(&program.functions[0], &names, &program.functions, None)
                .expect_err("it never ends");
        assert_eq!(
            reason,
            format!("`forever` runs more than {} calls", super::MAX_STEPS)
        );
    }
}
