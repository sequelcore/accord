//! Normalize each definition in its own namespace. Edges follow first use,
//! never map iteration or file order. A proof reads contracts and expands
//! specifications. Replay also runs ordinary bodies. A manifest restores
//! source-facing claims, so it additionally binds their text and locations.

mod encode;

use super::{Index, Renamer, Unit, Uses, number_effectful_calls};
use crate::syntax::{ClauseKind, Example, Function, Program, With};
use encode::Encoding;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

type Hash = [u8; 32];

#[cfg(test)]
thread_local! {
    static VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A normalized tree and what each name in it stands for, by position. A type
/// is the address of its declaration, which tells equal ones apart.
struct Local {
    tree: Hash,
    edges: Vec<usize>,
    types: Vec<usize>,
}

struct Node<'a> {
    uses: Uses<'a>,
    measures: bool,
    decimal: bool,
    contract_measures: bool,
    declarations: bool,
    full: Local,
    contract: Option<Local>,
    spec: bool,
    /// The step and what the `until` of each `fold` calls, beyond the direct
    /// callees. Its scripts declare the contracts of both.
    steps: Vec<usize>,
    display: Hash,
    repeated: bool,
}

fn node<'a>(index: &Index<'a>, ids: &HashMap<&str, usize>, source: &Function) -> Node<'a> {
    let edges = |functions: &[&Function]| -> Vec<usize> {
        functions.iter().map(|f| ids[f.name.as_str()]).collect()
    };
    let local = |names: &Renamer, encoding: &Encoding| Local {
        tree: Sha256::digest(&encoding.tree).into(),
        edges: edges(&names.functions),
        types: (names.enums.iter().map(|&e| std::ptr::from_ref(e).addr()))
            .chain(names.records.iter().map(|&r| std::ptr::from_ref(r).addr()))
            .collect(),
    };
    // A measure and declared freedom belong only to the definition itself.
    // A spec or a traversal contributes its entire tree at a call.
    let contract = (!source.spec && !source.is_runtime()).then(|| {
        let mut names = Renamer::new(index, false);
        let mut signature = source.clone();
        signature
            .clauses
            .retain(|c| !matches!(c.kind, ClauseKind::Open | ClauseKind::Decreases));
        let mut encoding = Encoding::default();
        encoding.contract(&names.normalize_contract(source, signature));
        encoding.types(&mut names);
        local(&names, &encoding)
    });
    let mut names = Renamer::new(index, false);
    let mut f = names.contract(source);
    let contract_calls = names.functions.len();
    let contract_enums = names.enums.len();
    let mut numbered = 0;
    let mut repeated = number_effectful_calls(index, &mut f, &mut numbered);
    names.body(&mut f, &source.params);
    let mut encoding = Encoding::default();
    encoding.contract(&f);
    encoding.body(&f.body);
    encoding.types(&mut names);
    let full = local(&names, &encoding);
    let uses = Uses {
        calls: names.functions.clone(),
        enums: names.enums.clone(),
        records: names.records.clone(),
        contract_calls,
        contract_enums,
    };
    let mut stops = Vec::new();
    for i in 0..names.functions.len() {
        let traversal = names.functions[i];
        if let Some((stop, again)) = names.stop(traversal, "", source.params.len(), numbered) {
            stops.push(stop);
            repeated |= again;
        }
    }
    let steps = edges(&names.functions[full.edges.len()..]);
    // The caller's tree contains the fold call, not its lifted stop condition.
    // A helper newly reaching a runtime changes the numbering of calls in
    // `until` or the step's declaration even if its contract is unchanged.
    // Bind that distinction in the same order that `stop` registered them.
    if !stops.is_empty() {
        encoding
            .display
            .extend((names.functions.len() as u64).to_be_bytes());
        for callee in &names.functions {
            encoding
                .display
                .push(index.varying.contains(callee.name.as_str()) as u8);
        }
    }
    encoding.display.push(repeated as u8);
    // Every script declares each runtime type of the program.
    let runtime = &index.program.runtime_types;
    encoding
        .display
        .extend((runtime.len() as u64).to_be_bytes());
    for t in runtime {
        encoding.display.extend((t.name.len() as u64).to_be_bytes());
        encoding.display.extend(t.name.as_bytes());
    }
    Node {
        uses,
        measures: crate::obligation::measures(&f, true)
            || stops.iter().any(|s| crate::obligation::measures(s, true)),
        declarations: crate::obligation::contributes_declarations(source),
        contract_measures: crate::obligation::measures(&f, f.spec),
        decimal: !f.spec
            && std::iter::once(&f)
                .chain(&stops)
                .any(crate::obligation::decimal_in_body),
        full,
        contract,
        spec: source.spec,
        steps,
        display: Sha256::digest(encoding.display).into(),
        repeated,
    }
}

#[derive(Clone, Copy, Default)]
struct Linked {
    definition: Hash,
    exported: Hash,
    replay: Hash,
    manifest: Hash,
}

// Find components iteratively so a long chain needs no extra call stack.
// Checked bodies allow only self recursion. A measure can add a spec edge
// outside the body graph, so handle nontrivial components too.
fn components(nodes: &[Node]) -> Vec<Vec<usize>> {
    let mut callers = vec![Vec::new(); nodes.len()];
    let mut seen = vec![false; nodes.len()];
    let mut order = Vec::new();
    for (i, node) in nodes.iter().enumerate() {
        for &j in &node.full.edges {
            callers[j].push(i);
        }
        let mut stack = vec![(i, false)];
        while let Some((at, done)) = stack.pop() {
            if done {
                order.push(at);
            } else if !std::mem::replace(&mut seen[at], true) {
                stack.push((at, true));
                stack.extend(nodes[at].full.edges.iter().map(|&j| (j, false)));
            }
        }
    }
    let mut out = Vec::new();
    for i in order.into_iter().rev() {
        if !seen[i] {
            continue;
        }
        let mut group = vec![];
        let mut stack = vec![i];
        while let Some(j) = stack.pop() {
            if std::mem::take(&mut seen[j]) {
                group.push(j);
                stack.extend(&callers[j]);
            }
        }
        out.push(group);
    }
    out.reverse();
    out
}

#[derive(Clone, Copy)]
enum View {
    Definition,
    Contract,
    Replay,
    Manifest,
}

fn link(nodes: &[Node], linked: &[Option<Linked>], root: usize, view: View) -> Hash {
    let mut h = Sha256::new();
    h.update(b"accord.structural.v1");
    h.update([view as u8]);
    // Within a component write back references by position in the ordered
    // traversal from this root. All outgoing edges already have a digest.
    let mut group = vec![root];
    let mut i = 0;
    while i < group.len() {
        let node = &nodes[group[i]];
        #[cfg(test)]
        VISITS.set(VISITS.get() + 1 + node.full.edges.len());
        let local = if matches!(view, View::Contract) {
            node.contract.as_ref().unwrap_or(&node.full)
        } else {
            &node.full
        };
        h.update(local.tree);
        if matches!(view, View::Manifest) {
            h.update(node.display);
        }
        h.update((local.edges.len() as u64).to_be_bytes());
        for &target in &local.edges {
            if let Some(child) = linked[target] {
                h.update([0]);
                h.update(match view {
                    View::Definition | View::Contract => child.exported,
                    View::Replay => child.replay,
                    // A traversal contributes source locations for its stop
                    // condition. Callee declarations join the key at lookup.
                    View::Manifest if nodes[target].contract.is_some() => child.exported,
                    View::Manifest => child.manifest,
                });
            } else {
                let pos = group.iter().position(|&j| j == target).unwrap_or_else(|| {
                    group.push(target);
                    group.len() - 1
                });
                h.update([1]);
                h.update((pos as u64).to_be_bytes());
            }
        }
        i += 1;
    }
    if matches!(view, View::Manifest) {
        h.update(sharing(nodes, root));
    }
    h.finalize().into()
}

/// Each contract is hashed in its own namespace, but a script declares them
/// all in one. Two equal declarations have one digest, so edges alone can't
/// tell which of them a callee's contract shares with its caller or with
/// another callee. Number what each contract names by first use across the
/// unit. What a spec function names in turn is in `obligation::definitions`,
/// which joins the key at lookup.
///
/// Every unit hashes this, and the numbers are mostly small, so each takes as
/// few bytes as it needs.
fn sharing(nodes: &[Node], root: usize) -> Vec<u8> {
    fn number(out: &mut Vec<u8>, mut n: usize) {
        while n >= 0x80 {
            out.push(n as u8 | 0x80);
            n >>= 7;
        }
        out.push(n as u8);
    }
    fn bind(out: &mut Vec<u8>, seen: &mut Vec<usize>, names: &[usize]) {
        number(out, names.len());
        for &name in names {
            let position = seen.iter().position(|&s| s == name).unwrap_or_else(|| {
                seen.push(name);
                seen.len() - 1
            });
            number(out, position);
        }
    }
    let node = &nodes[root];
    let (mut out, mut functions, mut types) = (Vec::new(), Vec::new(), Vec::new());
    let callees = node.full.edges.iter().chain(&node.steps);
    let callees = callees.filter(|&&i| !nodes[i].spec).map(|&i| {
        // A traversal or a runtime function contributes its whole tree.
        let callee = &nodes[i];
        (i, callee.contract.as_ref().unwrap_or(&callee.full))
    });
    for (i, local) in std::iter::once((root, &node.full)).chain(callees) {
        #[cfg(test)]
        VISITS.set(VISITS.get() + 1 + local.edges.len() + local.types.len());
        bind(&mut out, &mut functions, &[i]);
        bind(&mut out, &mut functions, &local.edges);
        bind(&mut out, &mut types, &local.types);
    }
    out
}

pub(super) fn units<'a>(
    program: &'a Program,
    machine: Option<&'a crate::syntax::Machine>,
) -> Vec<Unit<'a>> {
    select(program, machine, |f| !f.is_runtime())
}

/// Diff sees declared runtime signatures too. Synthetic functions produced
/// by lowering folds have no declaration of their own. The bundled library
/// remains available to callers even if one revision drops its import.
pub(crate) fn declarations(program: &Program) -> Vec<Unit<'_>> {
    select(program, None, |f| {
        !matches!(f.body, crate::syntax::Body::Fold(_))
            && !matches!(f.name.split_once('.'), Some((crate::package::STANDARD, _)))
    })
}

fn select<'a>(
    program: &'a Program,
    machine: Option<&'a crate::syntax::Machine>,
    include: fn(&Function) -> bool,
) -> Vec<Unit<'a>> {
    let mut index = Index::new(program);
    let ids: HashMap<_, _> = program
        .functions
        .iter()
        .enumerate()
        .map(|(i, f)| (f.name.as_str(), i))
        .collect();
    let mut nodes: Vec<_> = program
        .functions
        .iter()
        .chain(machine.into_iter().flat_map(|m| m.members()))
        .map(|f| node(&index, &ids, f))
        .collect();
    let mut linked = vec![None; nodes.len()];
    let mut measures = vec![false; nodes.len()];
    let mut declarations = vec![false; nodes.len()];
    for group in components(&nodes) {
        let any_declarations = group.iter().any(|&i| {
            nodes[i].declarations || nodes[i].full.edges.iter().any(|&j| declarations[j])
        });
        let any_measure = group.iter().any(|&i| {
            nodes[i].contract_measures || nodes[i].full.edges.iter().any(|&j| measures[j])
        });
        for &i in &group {
            measures[i] = any_measure;
            declarations[i] = any_declarations;
        }
        let mut results = Vec::with_capacity(group.len());
        for &i in &group {
            let digest = |view| link(&nodes, &linked, i, view);
            let definition = digest(View::Definition);
            results.push(Linked {
                definition,
                exported: if nodes[i].contract.is_some() {
                    digest(View::Contract)
                } else {
                    definition
                },
                replay: digest(View::Replay),
                manifest: digest(View::Manifest),
            });
        }
        for (i, result) in group.into_iter().zip(results) {
            linked[i] = Some(result);
        }
    }
    for (f, node) in program.functions.iter().zip(&mut nodes) {
        index.uses.insert(&f.name, std::mem::take(&mut node.uses));
    }
    if machine.is_none() {
        // Concrete generic instances have a replay graph but no proof unit.
        for example in &program.examples {
            let name = example.function.as_str();
            let mut replayed = |name: &'a str| {
                let replay = linked[ids[name]]
                    .expect("every component was linked")
                    .replay;
                index.example_replays.insert(name, replay);
            };
            // An example's providers reach nothing outside the program, so
            // a function that calls them gives the same result every run.
            if let Some(with) = &example.with {
                replayed(name);
                bound(program, with).for_each(|f| replayed(&f.name));
            } else if !index.varying.contains(name) {
                replayed(name);
            }
        }
    }
    let index = Arc::new(index);
    program
        .functions
        .iter()
        .chain(machine.into_iter().flat_map(|m| m.members()))
        .enumerate()
        .filter(|(i, f)| {
            if machine.is_some() {
                *i >= program.functions.len()
            } else {
                include(f) && f.generic.instance.is_none()
            }
        })
        .map(|(i, source)| {
            let hash = linked[i].expect("every component was linked");
            let edges = &nodes[i].full.edges;
            let callee_bodies = if edges.is_empty() {
                String::new()
            } else {
                let mut h = Sha256::new();
                for &j in edges {
                    h.update(linked[j].expect("linked callee").replay);
                }
                format!("{:x}", h.finalize())
            };
            Unit {
                source,
                index: index.clone(),
                lowered: OnceLock::new(),
                inventory: OnceLock::new(),
                measures_text: nodes[i].measures || measures[i],
                assumes_decimal_length: nodes[i].decimal,
                repeated_effect: nodes[i].repeated,
                callee_declarations: edges.iter().any(|&j| declarations[j]),
                callee_bodies,
                hash: super::hex_encode(&hash.definition),
                manifest: super::hex_encode(&hash.manifest),
            }
        })
        .collect()
}

/// Instance numbers and private type names can change between revisions.
/// Keep the concrete argument types and their field and variant structure.
pub(crate) fn instance_keys(program: &Program) -> impl Fn(&Function) -> Vec<u8> {
    let index = Index::new(program);
    move |target| {
        let mut names = Renamer::new(&index, false);
        let mut encoding = Encoding::default();
        encoding.arguments(&names.arguments(&target.generic));
        encoding.types(&mut names);
        encoding.tree
    }
}

/// A checked expression without locations or formatting. Keep source names
/// for free variables such as state fields. Used only for declaration diffs.
pub(crate) fn expression_key(expr: &crate::syntax::Expr) -> Vec<u8> {
    let mut encoding = Encoding::default();
    encoding.expr(expr);
    encoding.tree
}

/// Compare the table independently of edits to clauses or permissions.
/// Bind calls by source name too: two different callees can both be f0.
pub(crate) fn decision_key(unit: &Unit) -> (Vec<u8>, Vec<String>) {
    let mut names = Renamer::new(&unit.index, false);
    let source = unit.source;
    let mut f = source.clone();
    f.clauses.clear();
    let mut f = names.normalize_contract(source, f);
    names.body(&mut f, &source.params);
    let mut encoding = Encoding::default();
    encoding.body(&f.body);
    encoding.types(&mut names);
    let callees = names.functions.iter().map(|f| f.name.clone()).collect();
    (encoding.tree, callees)
}

/// The functions `with`'s providers run, in the order of its bindings and
/// then of their capability's operations.
fn bound<'a>(program: &'a Program, with: &'a With) -> impl Iterator<Item = &'a Function> {
    with.bindings.iter().flat_map(|binding| {
        program.functions.iter().filter(|f| {
            let operation = f.operation.as_ref();
            operation.and_then(|o| o.provider.as_ref()) == Some(&binding.provider)
        })
    })
}

/// All proof units share the checked program's index. A replay follows
/// implementations at every call, including calls made by preconditions.
pub(crate) fn example_hash(units: &[Unit], example: &Example) -> Option<String> {
    let index = &units.first()?.index;
    let replay = index.example_replays.get(example.function.as_str())?;
    let mut names = Renamer::new(index, false);
    let mut encoding = Encoding::default();
    encoding.example(example, &mut names);
    // Arguments and the expectation are checked without a function scope.
    if !names.functions.is_empty() {
        return None;
    }
    let mut h = Sha256::new();
    h.update(b"accord.example.v1");
    h.update((encoding.tree.len() as u64).to_be_bytes());
    h.update(encoding.tree);
    h.update(replay);
    for function in example.with.iter().flat_map(|w| bound(index.program, w)) {
        // Which operation it runs as, whatever its provider is called.
        let operation = function.name.rsplit('.').next().unwrap_or_default();
        h.update((operation.len() as u64).to_be_bytes());
        h.update(operation);
        h.update(index.example_replays.get(function.name.as_str())?);
    }
    Some(super::hex_encode(&h.finalize()))
}

#[cfg(test)]
mod tests {
    use super::{VISITS, units};
    use crate::{check, syntax};

    const CONTRACT: &str = "requires same(r: Flag { on: x }) ";

    fn graph(size: usize, diamond: bool, contract: &str) -> syntax::Program {
        let mut source = format!("fn f0(x: Bool) -> Bool {contract}{{ x }}\n");
        if !contract.is_empty() {
            source += "record Flag { on: Bool }\n";
            source += "spec fn same(r: Flag) -> Bool { r.on or not r.on }\n";
        }
        for i in 1..size {
            let previous = i - 1;
            let other = if diamond && i > 1 {
                format!(" and f{}(x: x)", i - 2)
            } else {
                String::new()
            };
            source +=
                &format!("fn f{i}(x: Bool) -> Bool {contract}{{ f{previous}(x: x){other} }}\n");
        }
        let mut program = syntax::parse(&source).unwrap();
        check::check(&mut program, &[]).unwrap();
        program
    }

    #[test]
    fn bounded_degree_identity_work_scales_linearly() {
        for (diamond, contract) in [(false, ""), (true, ""), (false, CONTRACT), (true, CONTRACT)] {
            let mut previous = None;
            for size in [16, 32, 64, 128] {
                let program = graph(size, diamond, contract);
                VISITS.set(0);
                let all = units(&program, None);
                assert_eq!(all.len(), program.functions.len());
                assert!(
                    all.iter()
                        .all(|u| u.lowered.get().is_none() && u.inventory.get().is_none())
                );
                let visits = VISITS.get();
                assert!(visits >= size);
                if let Some(before) = previous {
                    assert!(10 * visits <= 23 * before);
                }
                previous = Some(visits);
                eprintln!("diamond={diamond} {contract}size={size} visits={visits}");
            }
        }
    }

    #[test]
    #[ignore = "measure in release mode on an idle host"]
    fn identity_wall_time() {
        for diamond in [false, true] {
            let programs = [32, 64, 128, 256].map(|size| graph(size, diamond, ""));
            let mut samples: [Vec<_>; 4] = std::array::from_fn(|_| Vec::new());
            for round in 0..21 {
                for step in 0..4 {
                    let i = (step + round) % 4;
                    let start = std::time::Instant::now();
                    for _ in 0..(32 >> i) {
                        std::hint::black_box(units(&programs[i], None));
                    }
                    samples[i].push(start.elapsed() / (32 >> i));
                }
            }
            let medians = samples.map(|mut times| {
                times.sort();
                times[10]
            });
            eprintln!("diamond={diamond} medians={medians:?}");
            for pair in medians.windows(2) {
                assert!(pair[1] <= pair[0].mul_f64(2.3));
            }
        }
    }
}
