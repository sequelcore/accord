"""Summarizes coverage.json: TypeScript builds against native builds."""
import collections, json, re, sys
rows = json.load(open(sys.argv[1], encoding="utf-8"))
ts_ok = [r for r in rows if r["typescript"]["exit"] == 0]
both = [r for r in ts_ok if r["native"]["exit"] == 0]
print(f"{len(rows)} targets; TypeScript builds {len(ts_ok)}; native builds {len(both)} of those")
print("native-only builds:", [r["target"] for r in rows if r["native"]["exit"] == 0 and r["typescript"]["exit"] != 0])
why = collections.Counter()
for r in ts_ok:
    if r["native"]["exit"] != 0:
        first = r["native"]["first"] or ",".join(r["native"]["codes"]) or "exit %d" % r["native"]["exit"]
        m = re.search(r"doesn't build (?:yet )?(.*)", first)
        why[(m.group(1) if m else first)[:90]] += 1
for k, v in why.most_common():
    print(f"{v:4} {k}")
by = collections.Counter(r["target"].split("/")[0] for r in ts_ok)
nb = collections.Counter(r["target"].split("/")[0] for r in both)
for k in by:
    print(f"{k}: {nb[k]} of {by[k]}")
