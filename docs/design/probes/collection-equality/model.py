"""Checks the finite-map model of guarded collection equality on a finite
universe: keys {0, 1, 2}, values {False, True}, every map over them, and a
fixed payload `DEFAULT` at absent keys. It checks each keyed.rs axiom, the
guarded `same` axioms, and a free and a junk `remove`, by enumeration.
This is a sanity check of the model argument, not a proof over Int keys.
Usage: py -3 -I model.py"""
import itertools

KEYS, VALUES, DEFAULT = (0, 1, 2), (False, True), False
# A map is a sorted tuple of (key, value) pairs, each key once.
MAPS = [tuple((k, v) for k, v in zip(KEYS, choice) if v is not None)
        for choice in itertools.product((None, *VALUES), repeat=len(KEYS))]


def has(m, x): return any(k == x for k, _ in m)
def get(m, x): return next((v for k, v in m if k == x), DEFAULT)
def keys(m): return [k for k, _ in m]
def insert(m, k, v): return tuple(sorted({**dict(m), k: v}.items()))
def remove(m, k): return tuple((a, b) for a, b in m if a != k)
def same(a, b): return all(has(a, x) == has(b, x) and (not has(a, x) or get(a, x) == get(b, x)) for x in KEYS)


failures = []
def check(name, holds):
    if not holds:
        failures.append(name)


for m, k, v, x in itertools.product(MAPS, KEYS, VALUES, KEYS):
    g = insert(m, k, v)
    check("get-insert", get(g, x) == (v if x == k else get(m, x)))
    check("has-insert", has(g, x) == (x == k or has(m, x)))
    check("len-insert", len(keys(g)) == (len(keys(m)) if has(m, k) else len(keys(m)) + 1))
    check("free-remove get", x == k or get(remove(m, k), x) == get(m, x))
for m, x in itertools.product(MAPS, KEYS):
    check("has-keys", has(m, x) == (x in keys(m)))
    check("sorted", all(a < b for a, b in zip(keys(m), keys(m)[1:])))
check("empty", not any(has((), x) for x in KEYS) and keys(()) == [])
for a, b in itertools.product(MAPS, MAPS):
    check("same => =", not same(a, b) or a == b)
    check("= => same", a != b or same(a, b))
# The junk remove axiom asks get(remove(m, k), k) == get(m, k): in this
# model the removed key reads DEFAULT, so it fails for any stored non-DEFAULT.
junk = all(get(remove(m, k), k) == get(m, k) for m in MAPS for k in KEYS)

print(f"{len(MAPS)} maps; failures: {sorted(set(failures)) or 'none'}; junk remove holds: {junk}")
