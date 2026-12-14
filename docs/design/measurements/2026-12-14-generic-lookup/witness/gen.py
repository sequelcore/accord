"""Writes one Accord program per concrete (key, value) instantiation of the
generic lookup, as a compiler would monomorphize it for a counterexample
search. Usage: py -3 -I gen.py OUT_DIR"""
import pathlib
import sys

out = pathlib.Path(sys.argv[1])
out.mkdir(parents=True, exist_ok=True)

TEMPLATE = """enum Found {{ Absent, Present(value: {V}) }}

fn find(m: Map<{K}, {V}>, k: {K}) -> Found
    ensures (k in m) implies result == Present(value: m[k])
    ensures not (k in m) implies result == Absent
{{
    if k in m {{ Present(value: m[k]) }} else {{ Absent }}
}}

fn wrong_key_read(m: Map<{K}, {V}>, k: {K}) -> Found
    ensures (k in m) implies result == Present(value: m[k])
{{
    if k in m {{ Present(value: m[keys(m)[0]]) }} else {{ Absent }}
}}

fn wrong_missing_branch(m: Map<{K}, {V}>, k: {K}, other: {V}) -> Found
    ensures not (k in m) implies result == Absent
{{
    if k in m {{ Present(value: m[k]) }} else {{ Present(value: other) }}
}}

fn find_or(m: Map<{K}, {V}>, k: {K}, fallback: {V}) -> {V}
    ensures result == fallback implies not (k in m)
{{
    if k in m {{ m[k] }} else {{ fallback }}
}}

fn caller_assumes_present(m: Map<{K}, {V}>, k: {K}) -> Bool
    ensures result
{{
    find(m: m, k: k) != Absent
}}
"""

for name, k, v in [("i64_bool", "i64", "Bool"), ("i64_i64", "i64", "i64"),
                   ("bool_bool", "Bool", "Bool"), ("text_i64", "Text", "i64"),
                   ("u8_u8", "u8", "u8")]:
    (out / f"{name}.accord").write_text(TEMPLATE.format(K=k, V=v))
