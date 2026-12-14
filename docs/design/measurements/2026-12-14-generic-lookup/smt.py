"""Writes SMT queries for generic map lookup into a folder.

Maps use the axioms Accord bdae54c emits (crates/accord/src/obligation/keyed.rs,
`operations` and `same`). A generic key K is an uninterpreted sort whose `K.<`
carries strict-total-order axioms; a generic value V is an uninterpreted sort.
Every query asserts the negation of a claim: unsat means proved, sat means a
counterexample. File names end in the expected answer.
Usage: py -3 -I smt.py OUT_DIR
"""
import pathlib
import sys

out = pathlib.Path(sys.argv[1])
out.mkdir(parents=True, exist_ok=True)
MAX = 4294967295


def op(own, name):
    return own[:-1] + "." + name + "|"


def ord_axioms(k):
    lt = f"{k}.<"
    return [f"(declare-fun {lt} ({k} {k}) Bool)",
            f"(assert (forall ((x {k})) (! (not ({lt} x x)) :pattern (({lt} x x)))))",
            f"(assert (forall ((x {k}) (y {k}) (z {k})) (! (=> (and ({lt} x y) ({lt} y z)) ({lt} x z)) :pattern (({lt} x y) ({lt} y z)))))",
            f"(assert (forall ((x {k}) (y {k})) (! (or ({lt} x y) (= x y) ({lt} y x)) :pattern (({lt} x y)))))"]


def keyed(own, k, v, less):
    """keyed.rs `operations` for one map sort, with `less(a, b)` its key order."""
    has, keys, ins, empty, get = (op(own, o) for o in ("has", "keys", "insert", "empty", "get"))
    grown = f"({ins} m k v)"
    a, b = f"(seq.nth ({keys} m) i)", f"(seq.nth ({keys} m) (+ i 1))"
    return [f"(declare-sort {own} 0)",
            f"(declare-const {empty} {own})",
            f"(declare-fun {has} ({own} {k}) Bool)",
            f"(declare-fun {keys} ({own}) (Seq {k}))",
            f"(declare-fun {get} ({own} {k}) {v})",
            f"(declare-fun {ins} ({own} {k} {v}) {own})",
            f"(assert (forall ((m {own}) (k {k}) (v {v}) (x {k})) (! (= ({get} {grown} x) (ite (= x k) v ({get} m x))) :pattern (({get} {grown} x)))))",
            f"(assert (forall ((m {own}) (k {k}) (v {v}) (x {k})) (! (= ({has} {grown} x) (or (= x k) ({has} m x))) :pattern (({has} {grown} x)))))",
            f"(assert (forall ((m {own}) (k {k}) (v {v})) (! (= (seq.len ({keys} {grown})) (ite ({has} m k) (seq.len ({keys} m)) (+ (seq.len ({keys} m)) 1))) :pattern ({grown}))))",
            f"(assert (forall ((x {k})) (not ({has} {empty} x))))",
            f"(assert (= (seq.len ({keys} {empty})) 0))",
            f"(assert (forall ((m {own}) (x {k})) (! (= ({has} m x) (seq.contains ({keys} m) (seq.unit x))) :pattern (({has} m x)))))",
            f"(assert (forall ((m {own}) (i Int)) (! (=> (and (<= 0 i) (< (+ i 1) (seq.len ({keys} m)))) {less(a, b)}) :pattern ({a}))))"]


def same(own, k, equal_v):
    has, get, s = op(own, "has"), op(own, "get"), op(own, "same")
    eq = equal_v(f"({get} a x)", f"({get} b x)")
    contents = f"(and (= ({has} a x) ({has} b x)) (=> ({has} a x) {eq}))"
    return [f"(declare-fun {s} ({own} {own}) Bool)",
            f"(assert (forall ((a {own}) (b {own})) (! (= ({s} a b) (forall ((x {k})) {contents})) :pattern (({s} a b)))))",
            f"(assert (forall ((a {own}) (b {own})) (! (=> ({s} a b) (= a b)) :pattern (({s} a b)))))"]


def maybe(v, name):
    return [f"(declare-datatypes (({name} 0)) ((({name}.None) ({name}.Some ({name}.value {v})))))"]


def write(name, lines, negated):
    text = "(set-option :produce-models true)\n(set-logic ALL)\n" + "\n".join(lines)
    text += f"\n(assert (not {negated}))\n(check-sat)\n"
    (out / f"{name}.smt2").write_text(text)


def consts(*pairs):
    return [f"(declare-const {n} {s})" for n, s in pairs]


# --- Generic prelude: K: Ord, V unconstrained, Map<K, V>, Maybe<V> -------
M, MB = "|Map<K, V>|", "MaybeV"
HAS, GET, INS, EMPTY, KEYS, SAME = (op(M, o) for o in ("has", "get", "insert", "empty", "keys", "same"))
NONE, SOME = f"{MB}.None", f"{MB}.Some"
generic = (["(declare-sort K 0)", "(declare-sort V 0)"] + ord_axioms("K")
           + keyed(M, "K", "V", lambda a, b: f"(K.< {a} {b})")
           + same(M, "K", lambda a, b: f"(= {a} {b})") + maybe("V", MB)
           + consts(("m", M), ("m2", M), ("k", "K"), ("j", "K"), ("v", "V"), ("w", "V"), ("fallback", "V")))


def find(mm, kk):
    """find<K: Ord, V>(map, key) -> Maybe<V>: guarded read."""
    return f"(ite ({HAS} {mm} {kk}) ({SOME} ({GET} {mm} {kk})) {NONE})"


def find_or(mm, kk, fb):
    """find_or<K: Ord, V>(map, key, fallback) -> V."""
    return f"(ite ({HAS} {mm} {kk}) ({GET} {mm} {kk}) {fb})"


# Consistency of the generic prelude, and a planted contradiction.
(out / "g00_prelude_consistent.sat.smt2").write_text(
    "(set-logic ALL)\n" + "\n".join(generic) + "\n(check-sat)\n")
(out / "g01_planted_contradiction.unsat.smt2").write_text(
    "(set-logic ALL)\n" + "\n".join(generic)
    + "\n(assert (forall ((x K) (y K)) (K.< x y)))\n(check-sat)\n")

# Contract of find, both directions.
write("g02_contract_present.unsat", generic, f"(=> ({HAS} m k) (= {find('m', 'k')} ({SOME} ({GET} m k))))")
write("g03_contract_missing.unsat", generic, f"(=> (not ({HAS} m k)) (= {find('m', 'k')} {NONE}))")
write("g04_none_iff_missing.unsat", generic, f"(= (= {find('m', 'k')} {NONE}) (not ({HAS} m k)))")
# Controls 1-4.
one = f"({INS} m k v)"
write("c01_present_value.unsat", generic, f"(= {find(one, 'k')} ({SOME} v))")
write("c02_present_absent_payload.unsat", generic,
      f"(not (= {find(f'({INS} {EMPTY} k ({GET} {EMPTY} k))', 'k')} {NONE}))")
write("c03_missing_key.unsat", generic, f"(=> (not (= j k)) (= {find(f'({INS} {EMPTY} k v)', 'j')} {NONE}))")
write("c04_empty_map.unsat", generic, f"(= {find(EMPTY, 'k')} {NONE})")
# Fallback design: presence is lost when the stored value equals the fallback.
write("f01_fallback_present.unsat", generic, f"(=> ({HAS} m k) (= {find_or('m', 'k', 'fallback')} ({GET} m k)))")
write("f02_fallback_means_missing.sat", generic, f"(=> (= {find_or('m', 'k', 'fallback')} fallback) (not ({HAS} m k)))")
# Content equality: equal maps give equal lookups (abstract V uses `=`).
write("g05_equal_maps_equal_lookup.unsat", generic, f"(=> ({SAME} m m2) (= {find('m', 'k')} {find('m2', 'k')}))")
# Controls 10-12.
first = f"(seq.nth ({KEYS} m) 0)"
wrong_read = f"(ite ({HAS} m k) ({SOME} ({GET} m {first})) {NONE})"
write("c10_wrong_key_read.sat", generic, f"(=> ({HAS} m k) (= {wrong_read} ({SOME} ({GET} m k))))")
wrong_missing = f"(ite ({HAS} m k) ({SOME} ({GET} m k)) ({SOME} ({GET} m k)))"
write("c11_wrong_missing_branch.sat", generic, f"(=> (not ({HAS} m k)) (= {wrong_missing} {NONE}))")
write("c12_caller_assumes_present.sat", generic, f"(not (= {find('m', 'k')} {NONE}))")
write("c12b_caller_with_precondition.unsat", generic, f"(=> ({HAS} m k) (not (= {find('m', 'k')} {NONE})))")
# Order-dependent claims, which need the Ord axioms together with keyed ones.
two = f"({INS} ({INS} {EMPTY} k v) j w)"
write("o01_two_keys_size.unsat", generic, f"(=> (not (= j k)) (= (seq.len ({op(M, 'keys')} {two})) 2))")
write("o02_two_keys_first.unsat", generic, f"(=> (K.< k j) (= (seq.nth ({KEYS} {two}) 0) k))")
write("o03_two_keys_first_wrong.sat", generic, f"(=> (K.< k j) (= (seq.nth ({KEYS} {two}) 0) j))")

# --- Control 5: V is itself a map, Map<K, Map<K, W>> ---------------------
I, O = "|Map<K, W>|", "|Map<K, Map<K, W>>|"
MO = "MaybeKW"
nested = (["(declare-sort K 0)", "(declare-sort W 0)"] + ord_axioms("K")
          + keyed(I, "K", "W", lambda a, b: f"(K.< {a} {b})") + same(I, "K", lambda a, b: f"(= {a} {b})")
          + keyed(O, "K", I, lambda a, b: f"(K.< {a} {b})")
          + same(O, "K", lambda a, b: f"({op(I, 'same')} {a} {b})") + maybe(I, MO)
          + consts(("m", O), ("m2", O), ("k", "K"), ("a", I), ("b", I)))


def nfind(mm, kk):
    return f"(ite ({op(O, 'has')} {mm} {kk}) ({MO}.Some ({op(O, 'get')} {mm} {kk})) {MO}.None)"


write("c05_nested_equal_lookup.unsat", nested, f"(=> ({op(O, 'same')} m m2) (= {nfind('m', 'k')} {nfind('m2', 'k')}))")
# Transfer condition: on the inner map, `=` and content equality coincide.
write("t01_map_same_implies_eq.unsat", nested, f"(=> ({op(I, 'same')} a b) (= a b))")
write("t02_map_eq_implies_same.unsat", nested, f"(=> (= a b) ({op(I, 'same')} a b))")

# --- Law transfer: each built-in key order is a strict total order with
# SMT `=` as its equivalence, so a proof over K: Ord applies to it. -------
point = ["(declare-datatypes ((Point 0)) (((Point.Point (Point.x Int) (Point.label String)))))",
         "(define-fun Point.< ((a Point) (b Point)) Bool (or (< (Point.x a) (Point.x b)) (and (= (Point.x a) (Point.x b)) (str.< (Point.label a) (Point.label b)))))"]
shape = ["(declare-datatypes ((Shape 0)) (((Shape.Dot) (Shape.Line (Shape.Line.len Int)) (Shape.Box (Shape.Box.w Int) (Shape.Box.h String)))))",
         "(define-fun Shape.rank ((s Shape)) Int (ite ((_ is Shape.Dot) s) 0 (ite ((_ is Shape.Line) s) 1 2)))",
         "(define-fun Shape.< ((a Shape) (b Shape)) Bool (or (< (Shape.rank a) (Shape.rank b)) (and (= (Shape.rank a) (Shape.rank b)) "
         "(ite ((_ is Shape.Line) a) (< (Shape.Line.len a) (Shape.Line.len b)) (ite ((_ is Shape.Box) a) (or (< (Shape.Box.w a) (Shape.Box.w b)) (and (= (Shape.Box.w a) (Shape.Box.w b)) (str.< (Shape.Box.h a) (Shape.Box.h b)))) false)))))"]
fault = ["(declare-datatypes ((Point 0)) (((Point.Point (Point.x Int) (Point.label String)))))",
         "(define-fun Point.< ((a Point) (b Point)) Bool (< (Point.x a) (Point.x b)))"]
le = ["(define-fun Le.< ((a Int) (b Int)) Bool (<= a b))"]
orders = {"bool": ("Bool", [], lambda a, b: f"(and (not {a}) {b})"),
          "int": ("Int", [], lambda a, b: f"(< {a} {b})"),
          "text": ("String", [], lambda a, b: f"(str.< {a} {b})"),
          "record": ("Point", point, lambda a, b: f"(Point.< {a} {b})"),
          "enum": ("Shape", shape, lambda a, b: f"(Shape.< {a} {b})"),
          "fault_record_ignores_field": ("Point", fault, lambda a, b: f"(Point.< {a} {b})"),
          "fault_non_strict": ("Int", le, lambda a, b: f"(Le.< {a} {b})")}
for name, (s, defs, lt) in orders.items():
    faulty = name.startswith("fault")
    base = defs + consts(("x", s), ("y", s), ("z", s))
    laws = {"irreflexive": f"(not {lt('x', 'x')})",
            "transitive": f"(=> (and {lt('x', 'y')} {lt('y', 'z')}) {lt('x', 'z')})",
            "trichotomy": f"(or {lt('x', 'y')} (= x y) {lt('y', 'x')})"}
    for law, claim in laws.items():
        expect = "unsat"
        if faulty and ((name == "fault_non_strict" and law == "irreflexive")
                       or (name == "fault_record_ignores_field" and law == "trichotomy")):
            expect = "sat"
        write(f"l_{name}_{law}.{expect}", base, claim)

# --- Control 7: Unicode text keys are compared by code point, unnormalized.
T = "|Map<Text, V>|"
text = (["(declare-sort V 0)"] + keyed(T, "String", "V", lambda a, b: f"(str.< {a} {b})")
        + consts(("v", "V")))
precomposed, decomposed = '"\\u{e9}"', '"e\\u{301}"'
write("c07_unicode_distinct_keys.unsat", text,
      f"(not ({op(T, 'has')} ({op(T, 'insert')} {op(T, 'empty')} {precomposed} v) {decomposed}))")

# --- Concrete baseline: Map<i64, i64>, as Accord verifies today ----------
C = "|Map<i64, i64>|"
CH, CG, CI, CE, CK = (op(C, o) for o in ("has", "get", "insert", "empty", "keys"))
concrete = keyed(C, "Int", "Int", lambda a, b: f"(< {a} {b})") + consts(("m", C), ("k", "Int"), ("j", "Int"), ("v", "Int"), ("w", "Int"))


def cfind(mm, kk, fb="0"):
    return f"(ite ({CH} {mm} {kk}) ({CG} {mm} {kk}) {fb})"


write("k02_contract_present.unsat", concrete, f"(=> ({CH} m k) (= {cfind('m', 'k')} ({CG} m k)))")
write("k03_contract_missing.unsat", concrete, f"(=> (not ({CH} m k)) (= {cfind('m', 'k')} 0))")
write("k02c_present_zero_looks_missing.sat", concrete, f"(=> (= {cfind(f'({CI} {CE} k 0)', 'k')} 0) (not ({CH} ({CI} {CE} k 0) k)))")
ctwo = f"({CI} ({CI} {CE} k v) j w)"
write("k_o02_two_keys_first.unsat", concrete, f"(=> (< k j) (= (seq.nth ({CK} {ctwo}) 0) k))")
write("k_o03_two_keys_first_wrong.sat", concrete, f"(=> (< k j) (= (seq.nth ({CK} {ctwo}) 0) j))")
