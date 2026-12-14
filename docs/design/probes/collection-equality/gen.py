"""Writes the SMT controls for guarded collection equality into a folder.

Each query asserts the axioms Accord 0471034 emits for a map or set sort
(crates/accord/src/obligation/keyed.rs), one equality rule, and the negation
of a claim: unsat means the claim is proved. Usage: py -3 -I gen.py OUT_DIR
"""
import pathlib
import sys

M, S, N = "|Map<i64, Bool>|", "|Set<i64>|", "|Map<i64, Set<i64>>|"


def op(own, name):
    return own[:-1] + "." + name + "|"


def base(own, value):
    """keyed.rs's declarations and axioms for one sort; value None for a set."""
    has, keys, ins, empty = (op(own, o) for o in ("has", "keys", "insert", "empty"))
    out = [f"(declare-sort {own} 0)", f"(declare-const {empty} {own})",
           f"(declare-fun {has} ({own} Int) Bool)", f"(declare-fun {keys} ({own}) (Seq Int))"]
    if value:
        get = op(own, "get")
        out += [f"(declare-fun {get} ({own} Int) {value})",
                f"(declare-fun {ins} ({own} Int {value}) {own})",
                f"(assert (forall ((m {own}) (k Int) (v {value}) (x Int)) (! (= ({get} ({ins} m k v) x) (ite (= x k) v ({get} m x))) :pattern (({get} ({ins} m k v) x)))))"]
        taken, grown = f"(m {own}) (k Int) (v {value})", f"({ins} m k v)"
    else:
        out.append(f"(declare-fun {ins} ({own} Int) {own})")
        taken, grown = f"(m {own}) (k Int)", f"({ins} m k)"
    out += [f"(assert (forall ({taken} (x Int)) (! (= ({has} {grown} x) (or (= x k) ({has} m x))) :pattern (({has} {grown} x)))))",
            f"(assert (forall ({taken}) (! (= (seq.len ({keys} {grown})) (ite ({has} m k) (seq.len ({keys} m)) (+ (seq.len ({keys} m)) 1))) :pattern ({grown}))))",
            f"(assert (forall ((x Int)) (not ({has} {empty} x))))",
            f"(assert (= (seq.len ({keys} {empty})) 0))",
            f"(assert (forall ((m {own}) (x Int)) (! (= ({has} m x) (seq.contains ({keys} m) (seq.unit x))) :pattern (({has} m x)))))",
            f"(assert (forall ((m {own}) (i Int)) (! (=> (and (<= 0 i) (< (+ i 1) (seq.len ({keys} m)))) (< (seq.nth ({keys} m) i) (seq.nth ({keys} m) (+ i 1)))) :pattern ((seq.nth ({keys} m) i)))))"]
    return out


def same(own, value, rule, inner=None):
    """`same` and `same => =`. G guards the payload by `has` (the
    prototype's rule), U compares payloads at every key, K compares keys
    only (a planted fault)."""
    has, get, s = op(own, "has"), op(own, "get"), op(own, "same")
    contents = f"(= ({has} a x) ({has} b x))"
    if value and rule != "K":
        eq = f"({inner} ({get} a x) ({get} b x))" if inner else f"(= ({get} a x) ({get} b x))"
        payload = eq if rule == "U" else f"(=> ({has} a x) {eq})"
        contents = f"(and {contents} {payload})"
    return [f"(declare-fun {s} ({own} {own}) Bool)",
            f"(assert (forall ((a {own}) (b {own})) (! (= ({s} a b) (forall ((x Int)) {contents})) :pattern (({s} a b)))))",
            f"(assert (forall ((a {own}) (b {own})) (! (=> ({s} a b) (= a b)) :pattern (({s} a b)))))"]


def remove(own, junk):
    """A hypothetical `remove`; Accord has none. With `junk` its axiom pins
    the removed key's payload to the old one; otherwise it leaves it free."""
    has, get, rm = op(own, "has"), op(own, "get"), op(own, "remove")
    g = f"(= ({get} ({rm} m k) x) ({get} m x))"
    body = g if junk else f"(=> (not (= x k)) {g})"
    return [f"(declare-fun {rm} ({own} Int) {own})",
            f"(assert (forall ((m {own}) (k Int) (x Int)) (! (= ({has} ({rm} m k) x) (and (not (= x k)) ({has} m x))) :pattern (({has} ({rm} m k) x)))))",
            f"(assert (forall ((m {own}) (k Int) (x Int)) (! {body} :pattern (({get} ({rm} m k) x)))))"]


def query(lines, claim):
    return "\n".join(["(set-option :produce-models true)", "(set-logic ALL)", *lines,
                      f"(assert (not {claim}))", "(check-sat)"]) + "\n"


def controls():
    e, ins, keys, get, rm = (op(M, o) for o in ("empty", "insert", "keys", "get", "remove"))
    params = [f"(declare-const p0 {M})", f"(declare-const p1 {M})"]
    one = lambda v: f"({ins} {e} 1 {v})"
    out = {}
    # now: Accord 0471034, `==` is SMT `=`. G, U, K: `==` is `same`.
    for rule in ("now", "G", "U", "K"):
        ax = base(M, "Bool") + ([] if rule == "now" else same(M, "Bool", rule))
        E = (lambda a, b: f"(= {a} {b})") if rule == "now" else (lambda a, b: f"({op(M, 'same')} {a} {b})")
        both_empty = f"(and (= (seq.len ({keys} p0)) 0) (= (seq.len ({keys} p1)) 0))"
        # True laws.
        out[f"{rule}.order"] = query(ax + params, E(f"({ins} ({ins} {e} 1 true) 2 false)", f"({ins} ({ins} {e} 2 false) 1 true)"))
        out[f"{rule}.empty"] = query(ax + params, f"(=> {both_empty} {E('p0', 'p1')})")
        # False claims: never to be proved.
        out[f"{rule}.value_witness"] = query(ax + params, E(one("true"), one("false")))
        out[f"{rule}.keys_only_witness"] = query(ax + params, f"(=> (= ({keys} p0) ({keys} p1)) {E('p0', 'p1')})")
        out[f"{rule}.equal_then_unequal"] = query(ax + params, f"(=> {E('p0', 'p1')} (not {E('p0', 'p1')}))")
        # A payload at an absent key: no program can read it.
        out[f"{rule}.absent_payload"] = query(ax + params, f"(=> {both_empty} (= ({get} p0 5) ({get} p1 5)))")
        for junk in (False, True):
            tag = "junk" if junk else "free"
            r = lambda v: f"({rm} {one(v)} 1)"
            ax2 = ax + remove(M, junk)
            # False under value semantics: both are Map.empty.
            out[f"{rule}.remove_{tag}.unequal"] = query(ax2 + params, f"(not {E(r('true'), r('false'))})")
            # Consistency: proving `false` from the axioms and these true
            # facts (both are Map.empty) means the axioms contradict.
            if rule != "now":
                facts = [f"(assert {E(r('true'), e)})", f"(assert {E(r('false'), e)})"]
                out[f"{rule}.remove_{tag}.false"] = query(ax2 + params + facts, "false")
    # Map<i64, Set<i64>>, the inner equality also `same`, as the prototype emits.
    si, s0, ni, ne = op(S, "insert"), op(S, "empty"), op(N, "insert"), op(N, "empty")
    nest = base(S, None) + same(S, None, "G") + base(N, S) + same(N, S, "G", inner=op(S, "same"))
    inner = lambda a, b: f"({si} ({si} {s0} {a}) {b})"
    out["G.nested_order"] = query(nest, f"({op(N, 'same')} ({ni} {ne} 1 {inner(1, 2)}) ({ni} {ne} 1 {inner(2, 1)}))")
    out["G.nested_fault"] = query(nest, f"({op(N, 'same')} ({ni} {ne} 1 {inner(1, 2)}) ({ni} {ne} 1 {inner(1, 3)}))")
    # A record holding a map: datatype `=`, which the prototype leaves alone.
    rec = base(M, "Bool") + same(M, "Bool", "G") + [f"(declare-datatypes ((R 0)) (((R.mk (R.m {M})))))"]
    two = lambda a, b: f"({ins} ({ins} {e} {a}) {b})"
    out["G.record_order"] = query(rec, f"(= (R.mk {two('1 true', '2 false')}) (R.mk {two('2 false', '1 true')}))")
    out["G.record_fault"] = query(rec, f"(= (R.mk {one('true')}) (R.mk {one('false')}))")
    return out


if __name__ == "__main__":
    folder = pathlib.Path(sys.argv[1])
    folder.mkdir(parents=True, exist_ok=True)
    made = controls()
    for name, text in made.items():
        (folder / f"{name}.smt2").write_text(text, newline="\n")
    print(len(made), "queries")
