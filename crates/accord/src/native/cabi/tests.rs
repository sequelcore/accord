//! What a machine's states and members are in C, Python and Rust, and what
//! can't be exported. `tests/cabi.rs` runs the libraries.

use super::*;

/// Two machines and a `pub fn`, which `tests/fixtures/cabi/arena.c` calls.
const ARENA: &str = include_str!("../../../tests/fixtures/cabi/arena.accord");

fn sources(source: &str) -> Sources {
    Sources::files(vec![("arena.accord".into(), source.into())])
}

/// The header and the bindings of `source` as the library `arena`, unproved.
fn written(source: &str) -> Result<[String; 3], Diagnostic> {
    let (program, names) = crate::package::program_of(&sources(source))?;
    let exports = exports(&program, &names)?;
    Ok([
        header::header("arena", &exports)?,
        python::python("arena", &exports),
        rust::rust("arena", &exports)?,
    ])
}

/// `text` with each run of white space as one space.
fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn holds(text: &str, parts: &[&str]) {
    let text = flat(text);
    for part in parts {
        assert!(text.contains(part), "no `{part}` in {text}");
    }
}

#[test]
fn a_header_declares_each_member_on_a_handle() {
    let [header, _, _] = written(ARENA).expect("it exports");
    holds(
        &header,
        &[
            "ARENA_STATUS_STALE = 12,",
            "ARENA_STATUS_MACHINE = 13,",
            "typedef struct { uint64_t id; } arena_round_t;",
            "typedef struct { uint64_t id; } arena_door_t;",
            "typedef struct { int32_t phase; /* a variant of Phase */ int32_t ticks;",
            "typedef struct { uint8_t is_open; /* 0 or 1 */ } arena_door_fields_t;",
            "int32_t arena_round_start( arena_round_t *out );",
            "int32_t arena_round_begin( const arena_round_t *state, arena_round_t *out );",
            "int32_t arena_round_hit( const arena_round_t *state, int64_t points /*",
            "int32_t arena_round_won( const arena_round_t *state, uint8_t *out );",
            "int32_t arena_round_fields( const arena_round_t *state, arena_round_fields_t *out );",
            "int32_t arena_round_release(const arena_round_t *state);",
            "int32_t arena_door_release(const arena_door_t *state);",
            "score + points <= 100 */",
            "and states not yet released. */",
        ],
    );
    // A host fills no state, and no call checks an invariant.
    for absent in ["arena_round_in_t", "arena_round_fields_in_t", "invariant"] {
        assert!(!header.contains(absent), "{absent}: {header}");
    }
}

#[test]
fn a_binding_releases_each_state_and_takes_only_its_machine_s() {
    let [_, python, rust] = written(ARENA).expect("it exports");
    holds(
        &python,
        &[
            "class round_t(_ctypes.Structure): _fields_ = [ (\"id\", _ctypes.c_uint64), ]",
            "def round_hit(self, state, points):",
            "_held(state, round_t), _number(points),",
            "return STATUS_OK, _State(_out, self._round_release)",
            "return STATUS_OK, _from_round_fields(_out)",
            "def door_release(self, state):",
        ],
    );
    holds(
        &rust,
        &[
            // A copy of a state would be released twice.
            "#[derive(Debug)] pub struct Round(ffi::arena_round_t);",
            "impl ::std::ops::Drop for Round {",
            "pub struct RoundFields { pub phase: Phase, pub ticks: i32, pub score: i32, }",
            "pub fn round_hit(state: &Round, points: i32) -> ::std::result::Result<Round, i32>",
            "ffi::arena_round_hit(&state.0, _in_1, &mut _out)",
            "pub fn arena_door_release(state: *const arena_door_t) -> i32;",
        ],
    );
}

#[test]
fn a_library_without_machines_declares_no_state() {
    let [header, python, rust] = written("pub fn f(n: i64) -> i64 { n }").expect("it exports");
    assert!(!header.contains("_release("), "{header}");
    assert!(!python.contains("_State"), "{python}");
    assert!(!rust.contains("Drop"), "{rust}");
}

#[test]
fn a_machine_that_cannot_cross_refuses_the_library() {
    let machine = |more: &str| {
        format!(
            "pub machine M {{
    state {{ n: i64 }}
    init start() {{ next {{ n: 0 }} }}
    event reset() {{ next {{ n: 0 }} }}
    {more}
}}
"
        )
    };
    let plain = machine("");
    written(&plain).expect("the plain machine exports");
    for (source, why) in [
        (
            machine("event fields() { next { n: 0 } }"),
            "both `arena_m_fields`",
        ),
        (
            machine("event release() { next { n: 0 } }"),
            "both `arena_m_release`",
        ),
        (
            machine("event put(state: i64) { next { n: 0 } }"),
            "both named `state`",
        ),
        (
            machine("event put(m_t: i64) { next { n: 0 } }"),
            "the parameter `m_t` of `m_put` has the name of a type",
        ),
        (
            machine("event put(b: Bytes) { next { n: 0 } }"),
            "a value of type `Bytes` can't cross",
        ),
        (
            plain.replace("n:", "class:"),
            "the field `class` of `M` has a name",
        ),
        (
            format!("{plain}pub fn m_start() -> i64 {{ 0 }}"),
            "both `arena_m_start`",
        ),
        (
            format!(
                "{plain}pub record MFields {{ n: i64 }}\npub fn f(r: MFields) -> i64 {{ r.n }}"
            ),
            "both `m_fields` in C",
        ),
        (
            format!("{plain}pub fn f(fed: Fed<M>) -> i64 {{ 0 }}"),
            "inside a `Fed`",
        ),
    ] {
        match written(&source) {
            Ok(_) => panic!("{source}: exported"),
            Err(refused) => {
                let words = refused.message;
                assert!(words.contains(why), "{source}: {words}");
            }
        }
    }
    // A machine that isn't `pub` is no part of the library.
    let private = plain.replace("pub machine", "machine");
    let private = format!("{private}pub fn f(n: i64) -> i64 {{ n }}");
    let [header, _, _] = written(&private).expect("it exports");
    assert!(!header.contains("arena_m_"), "{header}");
}

/// The LLVM function called `name`, whole.
fn defined<'a>(ir: &'a str, name: &str) -> &'a str {
    let called = ir.find(&format!("@{name}(ptr %")).expect("it is defined");
    let start = ir[..called].rfind("\ndefine").expect("its definition") + 1;
    let end = ir[start..].find("\n}\n").expect("its end");
    &ir[start..start + end]
}

/// Requires each of `steps` in `function`, in order.
fn in_order(function: &str, steps: &[&str]) {
    let mut rest = function;
    for step in steps {
        let at = rest.find(step);
        let at = at.unwrap_or_else(|| panic!("no `{step}` next in {function}"));
        rest = &rest[at + step.len()..];
    }
}

#[test]
fn a_state_is_kept_only_once_its_call_is_good() {
    let solvers =
        Solvers::from_env().expect("Z3 and cvc5 are available (see conformance/README.md)");
    let library = build(&sources(ARENA), &solvers, "arena").expect("it checks");
    let ir = library.files.expect("it is proved").ir;
    // `Round` has five inits and events, and `Door` two.
    for (call, times) in [
        ("call i32 @accord_cabi_state_new(i64 1, ", 5),
        ("call i32 @accord_cabi_state_new(i64 2, ", 2),
        ("call i32 @accord_cabi_state_read(i64 1, ", 1),
        ("call i32 @accord_cabi_state_read(i64 2, ", 1),
        ("call i32 @accord_cabi_state_release(i64 1, ", 1),
        ("call i32 @accord_cabi_state_release(i64 2, ", 1),
    ] {
        assert_eq!(ir.matches(call).count(), times, "{call}");
    }
    in_order(
        defined(&ir, "arena_round_hit"),
        &[
            "@accord_cabi_call(",
            "label %write, label %refused",
            "@accord_cabi_state_new(",
            "label %hand, label %refused",
            "store i64 %new",
        ],
    );
    let hit = defined(&ir, "accord.cabi.call.round_hit");
    in_order(
        hit,
        &[
            "br i1 %apart.state,",
            "@accord.cabi.read.round(",
            "@accord.cabi.read.i32(",
            "%holds = call i1",
            "%result = call",
            "@accord.cabi.give.round(",
        ],
    );
    assert!(!hit.contains("state_new"), "{hit}");
    // Nothing of the program runs to read a state.
    let fields = defined(&ir, "accord.cabi.call.round_fields");
    assert!(!fields.contains("@accord.machine."), "{fields}");
}
