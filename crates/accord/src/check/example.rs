//! Checks an `example`'s call: the function it names, its labels and the
//! types of its arguments and expected result.

use super::Types;
use super::{Scope, ordered, type_name};
use crate::Diagnostic;
use crate::syntax::{Example, Function, ProviderBinding};

/// Checks an example's call against its function, and puts its arguments in
/// the order of the parameters, each labelled.
pub(super) fn check(
    types: Types<'_>,
    functions: &[Function],
    example: &mut Example,
) -> Result<(), Diagnostic> {
    let line = example.line;
    let Some(function) = functions.iter().find(|f| f.name == example.function) else {
        return Err(Diagnostic::new(
            line,
            format!("unknown function `{}`", example.function),
        ));
    };
    if function.spec {
        return Err(Diagnostic::new(
            line,
            format!(
                "`{}` is a spec function: it never runs, so it has no examples",
                function.name
            ),
        ));
    }
    let args = std::mem::take(&mut example.args);
    let ordered = ordered(&function.name, &function.params, args, line)?;
    let scope = Scope {
        types,
        params: &[],
        result: None,
        spec: false,
        functions: None,
        indexing: false,
        bound: false,
    };
    for ((name, ty), mut expr) in function.params.iter().zip(ordered) {
        scope.value(
            &mut expr,
            ty,
            &format!("`{name}` needs a `{}`", type_name(ty)),
        )?;
        example.args.push((Some(name.clone()), expr));
    }
    scope.value(
        &mut example.expected,
        &function.ret,
        &format!(
            "`{}` returns a `{}`",
            function.name,
            type_name(&function.ret)
        ),
    )
}

/// Checks the first state `binding` gives its provider: a constant of the
/// state's type, as an example's arguments are.
pub(super) fn state(
    types: Types<'_>,
    functions: &[Function],
    binding: &mut ProviderBinding,
) -> Result<(), Diagnostic> {
    let Some(state) = &mut binding.state else {
        return Ok(());
    };
    let provider = Some(&binding.provider);
    let (_, ty) = functions
        .iter()
        .find(|f| {
            f.operation
                .as_ref()
                .is_some_and(|o| o.provider.as_ref() == provider)
        })
        .and_then(|f| f.params.first())
        .expect("a stateful provider's operations take its state");
    let scope = Scope {
        types,
        params: &[],
        result: None,
        spec: false,
        functions: None,
        indexing: false,
        bound: false,
    };
    scope.value(
        state,
        ty,
        &format!("`{}` keeps a `{}`", binding.provider, type_name(ty)),
    )
}
