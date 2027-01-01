//! Prefix-free encoding of a checked tree. Tags distinguish alternatives,
//! sequences carry counts and scalar widths are independent of the host.
//! Display data follows the same walk in a separate manifest stream.

use super::super::Renamer;
use crate::syntax::{
    Binder, Body, Example, Expr, Function, Ordered, Owner, Range, Site, Traversal, Type,
    default_text,
};

#[derive(Default)]
pub(super) struct Encoding {
    pub tree: Vec<u8>,
    pub display: Vec<u8>,
}

fn number(out: &mut Vec<u8>, n: usize) {
    out.extend((n as u64).to_be_bytes());
}
fn text(out: &mut Vec<u8>, s: &str) {
    number(out, s.len());
    out.extend(s.as_bytes());
}

impl Encoding {
    pub(super) fn example(&mut self, example: &Example, names: &mut Renamer) {
        self.str(&example.function);
        // The checker orders arguments by parameter. Bind private variants
        // and fields by position too, just as the replay tree does.
        let mut args = example.args.clone();
        for (_, arg) in &mut args {
            names.expr(arg, &[]);
        }
        let mut expected = example.expected.clone();
        names.expr(&mut expected, &[]);
        self.args(&args);
        self.expr(&expected);
        for binding in example.with.iter().flat_map(|w| &w.bindings) {
            self.str(&binding.capability);
            let mut state = binding.state.clone();
            if let Some(state) = &mut state {
                names.expr(state, &[]);
            }
            self.opt(state.as_ref(), Self::expr);
        }
        self.types(names);
    }

    fn tag(&mut self, tag: u8) {
        self.tree.push(tag);
    }
    fn len(&mut self, n: usize) {
        number(&mut self.tree, n);
    }
    fn str(&mut self, s: &str) {
        text(&mut self.tree, s);
    }
    fn location(&mut self, line: usize, s: &str) {
        number(&mut self.display, line);
        text(&mut self.display, s);
    }
    fn opt<T>(&mut self, x: Option<&T>, write: impl FnOnce(&mut Self, &T)) {
        self.tag(x.is_some() as u8);
        if let Some(x) = x {
            write(self, x);
        }
    }
    fn binders(&mut self, binders: &[Binder]) {
        self.len(binders.len());
        for b in binders {
            self.binder(b);
        }
    }
    fn binder(&mut self, b: &Binder) {
        self.len(b.index);
        self.opt(b.bound.as_ref(), |e, b| e.tag(*b as u8));
    }
    pub(super) fn arguments(&mut self, args: &[Type]) {
        self.len(args.len());
        for ty in args {
            self.ty(ty);
        }
    }
    fn ty(&mut self, ty: &Type) {
        match ty {
            Type::Parameter(b) => {
                self.tag(0);
                self.binder(b);
            }
            Type::Apply(..) => unreachable!("the checker resolves applications"),
            Type::Bool => self.tag(1),
            Type::Rat => self.tag(2),
            Type::Int(w) => {
                self.tag(3);
                self.tag(*w as u8);
            }
            Type::Text => self.tag(4),
            Type::List(item) => {
                self.tag(5);
                self.ty(item);
            }
            Type::Bytes => self.tag(6),
            Type::Map(k, v) => {
                self.tag(7);
                self.ty(k);
                self.ty(v);
            }
            Type::Set(item) => {
                self.tag(8);
                self.ty(item);
            }
            Type::Enum(n) => {
                self.tag(9);
                self.str(n);
            }
            Type::Record(n) => {
                self.tag(10);
                self.str(n);
            }
            Type::Runtime(n) => {
                self.tag(11);
                self.str(n);
            }
        }
    }
    fn fields(&mut self, fields: &[(String, Type)], source: &[(String, Type)], public: bool) {
        self.len(fields.len());
        for ((_, ty), (label, _)) in fields.iter().zip(source) {
            self.ty(ty);
            if public {
                self.str(label);
            }
            text(&mut self.display, label);
        }
    }
    pub(super) fn types(&mut self, names: &mut Renamer) {
        self.len(names.enums.len());
        for i in 0..names.enums.len() {
            let source = names.enums[i];
            let e = names.enumeration(i);
            self.binders(&e.generic.params);
            self.arguments(&names.arguments(&source.generic));
            self.tag(source.public as u8);
            self.len(e.fields.len());
            text(&mut self.display, &source.name);
            for (j, fields) in e.fields.iter().enumerate() {
                let name = &source.variants[j];
                let value = source.text(name);
                // A private variant without an override has only its position.
                self.opt(
                    (source.public || value != default_text(name)).then_some(&value),
                    |e, v| e.str(v),
                );
                text(&mut self.display, name);
                self.fields(fields, &source.fields[j], source.public);
            }
        }
        self.len(names.records.len());
        for i in 0..names.records.len() {
            let source = names.records[i];
            let r = names.record(i);
            text(&mut self.display, &source.name);
            self.binders(&r.generic.params);
            self.arguments(&names.arguments(&source.generic));
            self.tag(source.public as u8);
            self.fields(&r.fields, &source.fields, source.public);
        }
    }
    fn site(&mut self, site: &Site) {
        self.opt(site.width.as_ref(), |e, w| e.tag(*w as u8));
        self.opt(site.call.as_ref(), |e, n| e.len(*n));
        // Native lowering uses the absolute token offset. Receipts only
        // show the line and text, which survive edits earlier in the file.
        self.location(site.line, &site.text);
    }
    fn order(&mut self, order: &Ordered) {
        self.ty(&order.ty);
        self.len(order.ranks.len());
        for (owner, vs) in &order.ranks {
            self.str(owner);
            self.len(vs.len());
            for v in vs {
                self.str(v);
            }
        }
    }
    fn range(&mut self, r: &Range) {
        self.tag(match r {
            Range::Elements(_) => 0,
            Range::Indices(_) => 1,
        });
        self.expr(r.list());
    }
    fn exprs(&mut self, xs: &[Expr]) {
        self.len(xs.len());
        for x in xs {
            self.expr(x);
        }
    }
    fn args(&mut self, args: &[(Option<String>, Expr)]) {
        self.len(args.len());
        for (label, x) in args {
            self.opt(label.as_ref(), |e, s| e.str(s));
            self.expr(x);
        }
    }
    pub(super) fn expr(&mut self, x: &Expr) {
        match x {
            Expr::Bool(v) => {
                self.tag(0);
                self.tag(*v as u8);
            }
            Expr::Int(v, _) => {
                self.tag(1);
                self.tree.extend(v.to_be_bytes());
            }
            Expr::Text(v, _) => {
                self.tag(2);
                self.str(v);
            }
            Expr::List(xs, t, _) => {
                self.tag(3);
                self.opt(t.as_ref(), Self::ty);
                self.exprs(xs);
            }
            Expr::Name(n, _) => {
                self.tag(4);
                self.str(n);
            }
            Expr::Variant(e, v, _) => {
                self.tag(5);
                self.str(e);
                self.str(v);
            }
            Expr::Not(x) => {
                self.tag(6);
                self.expr(x);
            }
            Expr::Binary(op, l, r) => {
                self.tag(7);
                self.tag(*op as u8);
                self.expr(l);
                self.expr(r);
            }
            Expr::Arith(op, l, r, s) => {
                self.tag(8);
                self.tag(*op as u8);
                self.site(s);
                self.expr(l);
                self.expr(r);
            }
            Expr::Neg(x, s) => {
                self.tag(9);
                self.site(s);
                self.expr(x);
            }
            Expr::If(c, t, f) => {
                self.tag(10);
                self.expr(c);
                self.expr(t);
                self.expr(f);
            }
            Expr::Call(n, args, s) => {
                self.tag(11);
                self.str(n);
                self.site(s);
                self.args(args);
            }
            Expr::Quantified(q, n, r, c, _) => {
                self.tag(12);
                self.tag(*q as u8);
                self.str(n);
                self.range(r);
                self.expr(c);
            }
            Expr::Length(x, _) => {
                self.tag(13);
                self.expr(x);
            }
            Expr::Index(x, i, s) => {
                self.tag(14);
                self.site(s);
                self.expr(x);
                self.expr(i);
            }
            Expr::Next(fields, _) => {
                self.tag(15);
                self.len(fields.len());
                // Checked state fields are always in declaration order.
                for (_, v) in fields {
                    self.expr(v);
                }
            }
            Expr::Construct(e, v, args, _) => {
                self.tag(16);
                self.str(e);
                self.str(v);
                self.args(args);
            }
            Expr::Record(n, fields, _) => {
                self.tag(17);
                self.str(n);
                self.len(fields.len());
                for (label, v) in fields {
                    self.str(label);
                    self.expr(v);
                }
            }
            Expr::Field(x, owner, n, _) => {
                self.tag(18);
                self.expr(x);
                match owner {
                    Some(Owner::Record(r)) => {
                        self.tag(0);
                        self.str(r);
                    }
                    Some(Owner::Variant(e, v)) => {
                        self.tag(1);
                        self.str(e);
                        self.str(v);
                    }
                    None => unreachable!("the checker resolves fields"),
                }
                self.str(n);
            }
            Expr::Match(x, arms, _) => {
                self.tag(19);
                self.expr(x);
                self.len(arms.len());
                // The checker resolves patterns and bindings to tests and projections.
                for arm in arms {
                    self.opt(arm.test.as_ref(), Self::expr);
                    self.expr(&arm.result);
                }
            }
            Expr::Let(n, t, v, rest, _) => {
                self.tag(20);
                self.str(n);
                self.opt(t.as_ref(), Self::ty);
                self.expr(v);
                self.expr(rest);
            }
            Expr::Is(x, e, v) => {
                self.tag(21);
                self.expr(x);
                self.str(e);
                self.str(v);
            }
            Expr::TextLength(x, _) => {
                self.tag(22);
                self.expr(x);
            }
            Expr::Order(op, l, r, o) => {
                self.tag(23);
                self.tag(*op as u8);
                self.order(o);
                self.expr(l);
                self.expr(r);
            }
            Expr::Concat(l, r, s) => {
                self.tag(24);
                self.site(s);
                self.expr(l);
                self.expr(r);
            }
            Expr::Rational(n, args, s) => {
                self.tag(25);
                self.str(n);
                self.site(s);
                self.exprs(args);
            }
            Expr::Decimal(x, s) => {
                self.tag(26);
                self.site(s);
                self.expr(x);
            }
            Expr::Slice(x, i, j, s) => {
                self.tag(27);
                self.site(s);
                self.expr(x);
                self.expr(i);
                self.opt(j.as_deref(), Self::expr);
            }
            Expr::StartsWith(x, y, _) => {
                self.tag(28);
                self.expr(x);
                self.expr(y);
            }
            Expr::Keyed(k, args, o, s) => {
                self.tag(29);
                self.tag(*k as u8);
                self.order(o);
                self.site(s);
                self.exprs(args);
            }
            Expr::Fold(_) => unreachable!("the checker lowers folds to calls"),
            Expr::Build(b) => {
                self.tag(30);
                self.tag(b.form as u8);
                self.site(&b.site);
                self.str(&b.name);
                self.range(&b.range);
                self.opt(b.filter.as_ref(), Self::expr);
                self.expr(&b.body);
                self.opt(b.element.as_ref(), Self::ty);
                self.opt(b.body_type.as_ref(), Self::ty);
                self.opt(b.order.as_ref(), Self::order);
            }
        }
    }
    pub(super) fn contract(&mut self, f: &Function) {
        self.location(f.line, &f.name);
        self.binders(&f.generic.params);
        self.arguments(
            f.generic
                .instance
                .as_ref()
                .map_or(&[], |(_, args)| args.as_slice()),
        );
        self.tag(f.spec as u8);
        self.tag(f.is_runtime() as u8);
        if matches!(f.body, Body::Runtime) {
            self.str(&f.name);
        }
        self.opt(f.machine.as_ref(), |e, m| {
            e.tag(m.role as u8);
            e.len(m.state);
        });
        // No capability is named as an effect is, so one list tells them
        // apart. A capability's name is part of a contract; what is bound to
        // it isn't.
        self.len(f.effects.len() + f.capabilities.len());
        for effect in &f.effects {
            self.str(effect.name());
        }
        for capability in &f.capabilities {
            self.str(capability);
        }
        self.len(f.params.len());
        for (_, ty) in &f.params {
            self.ty(ty);
        }
        self.ty(&f.ret);
        self.len(f.clauses.len());
        for c in &f.clauses {
            self.tag(c.kind as u8);
            self.tag(c.helper as u8);
            self.location(c.line, &c.text);
            self.expr(&c.expr);
        }
    }
    pub(super) fn body(&mut self, body: &Body) {
        match body {
            Body::Runtime => self.tag(0),
            Body::Expr(x) => {
                self.tag(1);
                self.expr(x);
            }
            Body::Decide(rows, line) => {
                self.tag(2);
                self.len(rows.len());
                number(&mut self.display, *line);
                for r in rows {
                    self.location(r.line, &r.text);
                    self.opt(r.condition.as_ref(), Self::expr);
                    self.expr(&r.result);
                }
            }
            Body::Fold(t) => match &**t {
                Traversal::State(s) => {
                    self.tag(3);
                    self.expr(&s.call);
                    self.opt(s.until.as_ref(), Self::expr);
                    let g = &s.gives;
                    for n in [&g.name, &g.ended, &g.interrupted, &g.state, &g.message] {
                        self.str(n);
                    }
                }
                Traversal::Machine(feed) => {
                    self.tag(4);
                    self.str(&feed.init);
                    self.str(&feed.event);
                    self.len(feed.machine.members().count());
                    for member in feed.machine.members() {
                        self.contract(member);
                        self.body(&member.body);
                    }
                }
            },
        }
    }
}
