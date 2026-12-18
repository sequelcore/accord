//! Single-file declaration lookup. Parsing a declaration says nothing about
//! the validity of its contract or the type correctness of its callers.
use super::{Body, parser};
use std::collections::BTreeMap;

#[derive(Debug, PartialEq)]
pub(crate) struct Declaration {
    pub signature: String,
    pub intent: Option<String>,
    pub line: usize,
    /// One-based lines and zero-based UTF-16 columns, including the declaration.
    pub occurrences: Vec<(usize, usize)>,
}

pub(crate) fn functions(source: &str) -> BTreeMap<String, Declaration> {
    let mut names = Vec::new();
    let Ok((program, imports)) = parser::parse_with_names(source, &[], Some(&mut names)) else {
        return BTreeMap::new();
    };
    if !imports.is_empty() {
        return BTreeMap::new();
    }
    let mut declarations = BTreeMap::new();
    for f in program.functions {
        let params = f
            .params
            .iter()
            .map(|(name, ty)| format!("{name}: {}", ty.name()))
            .collect::<Vec<_>>()
            .join(", ");
        let visibility = if f.public { "pub " } else { "" };
        let kind = if f.spec {
            "spec "
        } else if matches!(f.body, Body::Runtime) {
            "runtime "
        } else {
            ""
        };
        let mut signature = format!(
            "{visibility}{kind}fn {}{}({params}) -> {}",
            f.name,
            crate::syntax::parameter_list(&f.generic.params),
            f.ret.name()
        );
        if !f.effects.is_empty() {
            let effects = f
                .effects
                .iter()
                .map(|e| e.name())
                .collect::<Vec<_>>()
                .join(", ");
            signature.push_str(&format!(" / {{ {effects} }}"));
        }
        declarations
            .entry(f.name)
            .and_modify(|existing| *existing = None)
            .or_insert(Some(Declaration {
                signature,
                intent: f.intent,
                line: f.line,
                occurrences: Vec::new(),
            }));
    }
    let lines = source.lines().collect::<Vec<_>>();
    for (name, line, byte) in names {
        if let Some(Some(decl)) = declarations.get_mut(&name) {
            let column = lines[line - 1][..byte].encode_utf16().count();
            decl.occurrences.push((line, column));
        }
    }
    declarations
        .into_iter()
        .filter_map(|(name, decl)| Some((name, decl?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::functions;

    #[test]
    fn only_function_names_and_calls_are_indexed() {
        let source = "pub fn echo(x: Text) -> Text\n intent \"Keep the text\"\n { x } // echo(x)\nexample echo(x: \"😀 echo\") == echo(x: \"😀 echo\")";
        let index = functions(source);
        let echo = &index["echo"];
        assert_eq!(echo.signature, "pub fn echo(x: Text) -> Text");
        assert_eq!(echo.intent.as_deref(), Some("Keep the text"));
        assert_eq!(echo.line, 1);
        assert_eq!(echo.occurrences, [(1, 7), (4, 8), (4, 30)]);
    }

    #[test]
    fn ambiguous_and_broken_files_do_not_guess() {
        let source = "fn f() -> Bool { true }";
        assert!(functions(&format!("{source}\n{source}")).is_empty());
        assert!(functions(&format!("{source}\nfn")).is_empty());
        assert!(!functions("fn f() -> Bool { missing() }").contains_key("missing"));
    }
}
