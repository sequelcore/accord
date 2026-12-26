//! Relate a direct recursion F to a recursion G with an extra parameter.
//! For arbitrary H, prove G_step[R(H)] = R(F_step[H]) at every argument.
//! Taking H = F shows that R(F) solves G's equation. Termination gives
//! uniqueness. The comparison still checks the caller's actual initial value.

use super::{
    STEP, arbitrary, data_definitions, inputs, recursive, spec_definitions, step_definition, value,
};
use crate::Solvers;
use crate::obligation::term;
use crate::syntax::{Arith, Body, Expr, Function, Program, Site, Type};

/// Keep the actual arguments, including their order, in both the proof and
/// the derived definition. The synthetic expression lives only in SMT input.
fn relation(f: &Function, name: &str, acc: usize, op: Arith) -> Expr {
    let site = Site {
        line: f.line,
        width: None,
        text: String::new(),
        call: None,
        origin: 0,
    };
    let args = f
        .params
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != acc)
        .map(|(_, (p, _))| (None, Expr::Name(p.clone(), f.line)))
        .collect();
    let call = Expr::Call(name.to_owned(), args, site.clone());
    let seed = Expr::Name(f.params[acc].0.clone(), f.line);
    Expr::Arith(op, Box::new(seed), Box::new(call), site)
}

fn single(functions: &[Function]) -> Option<&Function> {
    let mut recurrences = functions.iter().filter(|f| recursive(f));
    let first = recurrences.next()?;
    recurrences.next().is_none().then_some(first)
}

/// The two revisions have separate names here. Only replace a definition
/// in the joint solver program, never in either interpreter replay.
pub(super) fn relate(program: &mut Program, split: usize, solvers: &Solvers) {
    let (Some(a), Some(b)) = (
        single(&program.functions[1..split]),
        single(&program.functions[split..]),
    ) else {
        return;
    };
    let (direct, threaded) = if a.params.len() < b.params.len() {
        (a, b)
    } else {
        (b, a)
    };
    if threaded.params.len() != direct.params.len() + 1
        || threaded.ret != direct.ret
        || !matches!(direct.ret, Type::Int(_))
    {
        return;
    }
    let mut helpers = program.clone();
    helpers
        .functions
        .retain(|f| f.name != direct.name && f.name != threaded.name);
    let prelude = format!(
        "(set-logic ALL)\n{}{}",
        data_definitions(program),
        arbitrary(direct)
    );
    // The induction hypothesis must be declared before any helper using G.
    let hypothesis = helpers.functions.len();
    helpers.functions.push(threaded.clone());
    let params = inputs(threaded);
    let lhs = value(threaded).0;
    let direct_step = step_definition(direct);
    for (i, (_, ty)) in threaded.params.iter().enumerate() {
        if *ty != direct.ret
            || !threaded
                .params
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != i)
                .map(|(_, (_, ty))| ty)
                .eq(direct.params.iter().map(|(_, ty)| ty))
        {
            continue;
        }
        for op in [Arith::Add, Arith::Mul] {
            helpers.functions[hypothesis].body =
                Body::Expr(relation(threaded, &direct.name, i, op));
            let definitions = spec_definitions(&helpers);
            let rhs = term(&relation(threaded, STEP, i, op));
            let script = format!(
                "{prelude}{definitions}{direct_step}{params}(assert (distinct {lhs} {rhs}))\n(check-sat)\n"
            );
            if solvers.proves_identity(&script) {
                let candidate = helpers.functions.swap_remove(hypothesis);
                if let Some(f) = program.functions[1..]
                    .iter_mut()
                    .find(|f| f.name == candidate.name)
                {
                    f.body = candidate.body;
                }
                return;
            }
        }
    }
}
