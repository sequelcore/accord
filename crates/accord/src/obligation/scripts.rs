//! Scripts for analyses beside obligations: judging a mutant, and searching
//! for an open case.

use super::builds::relevant;
use super::calls::{CallFacts, declarations};
use super::lists::{list_facts, result_facts};
use super::operations::calls_in;
use super::smt::{all, ending, fits, prelude, sort, term, value};
use crate::syntax::{ClauseKind, Expr, Function, Program};

/// Mutation edits only the body. The declarations, contract and original
/// result are shared by every worker judging a mutant of this function.
pub(crate) struct MutantContext<'a> {
    pub(crate) original: &'a Function,
    pub(super) program: &'a Program,
    pub(super) prelude: String,
    pub(crate) params: Vec<String>,
    pub(crate) named: Vec<String>,
    ret: String,
    ours: String,
    our_cover: Option<String>,
    breaks: String,
    callees: Vec<String>,
    declarations: String,
    calls: CallFacts<'a>,
}

impl<'a> MutantContext<'a> {
    pub(crate) fn new(original: &'a Function, program: &'a Program) -> Self {
        let params: Vec<_> = original.params.iter().map(|(n, _)| n.clone()).collect();
        let mut named = params.clone();
        named.extend(["r0".to_string(), "r1".to_string()]);
        let (ours, our_cover) = value(original);
        let ensures = original
            .clauses
            .iter()
            .filter(|c| c.kind == ClauseKind::Ensures)
            .map(|c| term(&c.expr))
            .collect();
        let mut calls = Vec::new();
        calls_in(original, &mut calls);
        let mut callees = Vec::new();
        for call in &calls {
            crate::check::callees(call.expr, &mut callees);
        }
        Self {
            original,
            program,
            params,
            named,
            ours,
            our_cover,
            prelude: prelude(original, program, &super::definitions(program)),
            ret: sort(&original.ret),
            breaks: format!("(not {})", all("and", ensures, "true")),
            declarations: declarations(program, &callees),
            callees,
            calls: CallFacts::new(program, &calls),
        }
    }

    pub(crate) fn scripts<'m>(&'m self, mutant: &'m Function) -> MutantScripts<'m> {
        let mut calls = Vec::new();
        calls_in(mutant, &mut calls);
        // The original's calls come first, including when a mutant
        // removes a call. Continue numbering only new, distinct calls.
        let mut callees = self.callees.clone();
        for call in &calls {
            crate::check::callees(call.expr, &mut callees);
        }
        let mut facts = self.calls.clone();
        facts.extend(self.program, &calls);
        let prelude = format!(
            "{}{}{}{}{}",
            self.prelude,
            self.declarations,
            declarations(self.program, &callees[self.callees.len()..]),
            list_facts(&[self.original, mutant]),
            facts.script
        );
        let mut with_calls = self.params.clone();
        with_calls.extend(facts.names.iter().map(|(constant, _)| constant.clone()));
        let (theirs, their_cover) = value(mutant);
        MutantScripts {
            context: self,
            mutant,
            prelude,
            theirs,
            their_cover,
            calls: facts.names,
            with_calls,
        }
    }
}

/// The shared parts of a mutant's two queries. Only a mutant the contract
/// allows and the compiler accepts needs the second query.
pub(crate) struct MutantScripts<'a> {
    pub(super) context: &'a MutantContext<'a>,
    pub(super) mutant: &'a Function,
    prelude: String,
    pub(super) theirs: String,
    pub(super) their_cover: Option<String>,
    pub(crate) calls: Vec<(String, &'a Expr)>,
    pub(crate) with_calls: Vec<String>,
}

impl MutantScripts<'_> {
    /// An admitted input on which the mutant breaks some postcondition.
    pub(crate) fn survives_script(&self) -> String {
        let mut breaks = vec![
            format!("(= result {})", self.theirs),
            self.context.breaks.clone(),
        ];
        breaks.extend(self.their_cover.clone());
        let functions = [self.context.original, self.mutant];
        relevant(
            format!(
                "{}(declare-const result {})\n{}(assert {})\n{}",
                self.prelude,
                self.context.ret,
                result_facts(&functions),
                all("and", breaks, "true"),
                ending(&self.with_calls)
            ),
            &functions,
        )
    }

    /// An admitted input on which the two bodies give different results.
    pub(crate) fn differs_script(&self) -> String {
        let ctx = self.context;
        let ret = &ctx.ret;
        let mut apart = vec![
            format!("(= r0 {})", ctx.ours),
            format!("(= r1 {})", self.theirs),
            "(not (= r0 r1))".to_string(),
        ];
        apart.extend(ctx.our_cover.clone());
        apart.extend(self.their_cover.clone());
        relevant(
            format!(
                "{}(declare-const r0 {ret})\n(declare-const r1 {ret})\n(assert {})\n{}",
                self.prelude,
                all("and", apart, "true"),
                ending(&ctx.named)
            ),
            &[ctx.original, self.mutant],
        )
    }
}

/// The script that searches for an open case of `function`: an admitted input
/// no `open when` covers, with two different results, `r0` and `r1`, that
/// both meet every `ensures`. `sat` finds one; `unsat` means the contract determines the
/// result for every admitted input.
pub(crate) fn open_script(function: &Function, program: &Program, datatypes: &str) -> String {
    let ret = sort(&function.ret);
    let ensures = all(
        "and",
        function
            .clauses
            .iter()
            .filter(|c| c.kind == ClauseKind::Ensures)
            .map(|c| term(&c.expr))
            .collect(),
        "true",
    );
    let mut results = format!("(declare-const r0 {ret})\n(declare-const r1 {ret})\n");
    for r in ["r0", "r1"] {
        if let Some(fact) = fits(r, &function.ret, program) {
            results += &format!("(assert {fact})\n");
        }
    }
    let free = all(
        "or",
        function
            .clauses
            .iter()
            .filter(|c| c.kind == ClauseKind::Open)
            .map(|c| term(&c.expr))
            .collect(),
        "false",
    );
    let mut named: Vec<String> = function.params.iter().map(|(n, _)| n.clone()).collect();
    named.extend(["r0".to_string(), "r1".to_string()]);
    format!(
        "{}{}(define-fun contract ((result {ret})) Bool {ensures})\n{results}(assert (and (not {free}) (contract r0) (contract r1) (not (= r0 r1))))\n{}",
        prelude(function, program, datatypes),
        list_facts(&[function]),
        ending(&named)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{check, identity, syntax};

    #[test]
    fn mutant_scripts_keep_call_order_list_facts_and_spec_indexes() {
        let source = "fn positive(n: i32) -> Bool
    requires n >= 0
    ensures result == (n > 0)
{ n > 0 }
fn first(xs: List<i32>) -> Bool
    requires length(xs) > 1
    ensures result implies xs[0] > 0
    ensures result implies xs[0] in xs
decide {
    | positive(xs[0]) => true
    | otherwise => false
}";
        let checked = |source: &str| {
            let mut program = syntax::parse(source).unwrap();
            check::check(&mut program, &[]).unwrap();
            program
        };
        let program = checked(source);
        let changed = checked(&source.replace("positive(xs[0])", "positive(xs[1])"));
        let original = &program.functions[1];
        let mutant = &changed.functions[1];
        let datatypes = super::super::definitions(&program);
        let context = MutantContext::new(original, &program);
        let scripts = context.scripts(mutant);
        assert_eq!(scripts.with_calls, ["xs", "c!0", "c!1"]);
        // SHA-256 of the exact scripts from the eager generator.
        assert_eq!(
            identity::hash(&scripts.survives_script()),
            "73d2e0318fc26ba620eac221737fa4e61f20dd8752f7ece162f110851f8b0863"
        );
        assert_eq!(
            identity::hash(&scripts.differs_script()),
            "94779f7c9049fb52b00c525e8c6f74ffa5ee4c7e416cc47543494ac5945ae31e"
        );

        let expected = super::super::obligations_of(mutant, &program, &datatypes);
        let actual = super::super::mutant_obligations(&scripts);
        assert!(
            actual
                .iter()
                .any(|o| matches!(o.claim, super::super::Claim::InBounds { ensures: true, .. }))
        );
        let key =
            |o: &super::super::Obligation| (o.line, o.polarity, o.params.clone(), o.script.clone());
        assert_eq!(
            actual.iter().map(key).collect::<Vec<_>>(),
            expected
                .iter()
                .filter(|o| !matches!(o.claim, super::super::Claim::Ensures(_)))
                .map(key)
                .collect::<Vec<_>>()
        );
    }
}
