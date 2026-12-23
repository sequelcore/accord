"""What each program must write, worked out without Accord.

Texts written by hand are the language reference applied by hand. The
histories come from Python dictionaries copied whole at every step, so no
version shares anything with another. Nothing here reads a compiler's output.
"""
import random
import re

DIGITS = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ-+"

LOW, HIGH = -(2**63), 2**63 - 1

OPERATIONS = (
    # Each version of the integer map, then four membership tests.
    "0:;" "1:3=three,;" "2:1=one,3=three,;" "3:1=one,2=2,3=three,;"
    "3:1=uno,2=2,3=three,;"
    f"4:{LOW}=min,1=uno,2=2,3=three,;"
    f"5:{LOW}=min,1=uno,2=2,3=three,{HIGH}=max,;"
    "FFFT\n"
    # Equality by contents, then inside lists, records and variants.
    "TFFFTFTTFF" "TFTFTFTF\n"
    # Bytes, `false` before `true`, code points rather than UTF-16 units,
    # variants as declared, records and variants field by field.
    "7,200,255,;FT0,1," ",B,b,ba,\ufffd,\U0001f600,;" "SHC;"
    "Sz3,H54,Ha2,Hb1,;" "dot,1/z,2/a,ring1,;4\n"
    # Nested maps: the old outer map, the new one, what they share.
    "nine,;7,ten,;7,7,;nine,;none,;FTTp,q,;\n"
    # Quantifiers over the keys.
    "TF2\n"
)

# Left to right for every operator, membership included, as native.md says.
EFFECTS = "MKV SE MK LR ZY KM ES ok\n"
# What the original compiler gives instead: it swaps the operands of map and
# set membership. Kept as history, not as what a compiler should give.
EFFECTS_SWAPPED = "MKV SE MK LR ZY MK SE ok\n"

OPERAND = "TF\n"

# What planted faults must give, worked out by hand like the rest: the other
# map read, every operation's operands from last to first, and every list of
# keys from its greatest to its least.
OPERAND_SWAPPED = "FT\n"
EFFECTS_REVERSED = "VKM ES KM LR ZY MK SE ok\n"
OPERATIONS_REVERSED = (
    "0:;" "1:3=three,;" "2:3=three,1=one,;" "3:3=three,2=2,1=one,;"
    "3:3=three,2=2,1=uno,;"
    f"4:3=three,2=2,1=uno,{LOW}=min,;"
    f"5:{HIGH}=max,3=three,2=2,1=uno,{LOW}=min,;"
    "FFFT\n"
    "TFFFTFTTFF" "TFTFTFTF\n"
    "255,200,7,;FT0,1," "\U0001f600,\ufffd,ba,b,B,,;" "CHS;"
    "Hb1,Ha2,H54,Sz3,;" "ring1,2/a,1/z,dot,;4\n"
    "nine,;7,ten,;7,7,;nine,;none,;FTTq,p,;\n"
    "TF2\n"
)


def lost(want, got):
    """Whether a history first goes wrong at a map that misses entries, and
    whose size counts only those left."""
    lines = next((pair for pair in zip(want.split("\n"), got.split("\n")) if pair[0] != pair[1]), None)
    maps = lines and [re.fullmatch(r"(.*)#(\d+) (.*)", line) for line in lines]
    if not maps or not all(maps) or maps[0][1] != maps[1][1]:
        return False
    (all_of, whole), (left, part) = ((int(m[2]), m[3].split(";")[:-1]) for m in maps)
    return left == len(part) < all_of == len(whole) and set(part) < set(whole)


def skipped(want, got):
    """Whether each wrong comparison of `shapes.accord` is of a map with a
    version that shares storage with it, and finds them equal."""
    rows, found = want.split(" "), got.split(" ")
    # The last two places compare `b` with `last` and `c` with `first`.
    return len(rows) == len(found) and all(
        len(a) == len(b) and all(x == y or (k in (9, 10) and (x, y) == ("F", "T")) for k, (x, y) in enumerate(zip(a, b)))
        for a, b in zip(rows, found))

NAME = "stops.accord"
OVER = {"l": "`l + 1` overflows `i64`", "r": "`r + 1` overflows `i64`", "t": "`t + 1` overflows `i64`"}
ABSENT = "`m[k]` looks up a key the map doesn't hold"
STOPS = {
    "insert": OVER["r"], "value": OVER["t"], "has": OVER["l"], "get": OVER["l"],
    "missing": ABSENT, "empty": ABSENT, "present": None,
}

OWNERSHIP = "\n".join([
    "#2 1:7,7, 2:9,9, ",
    "#2 1:7,7, 2:9,9, ", "#2 1:7,7, 2:7,7, ",
    "#2 1:7,7, 2:9,9, ", "#2 1:7,7, 2:7,7, ", "#3 1:7,7, 2:7,7, 5:(1=7,2=9,) ",
    "#2 1:7,7, 2:7,7, ", "#3 1:7,7, 2:7,7, 5:(1=7,2=9,) ", "#3 1:7,7, 2:7,7, 5:(1=9,2=9,) ",
    "#3 1:7,7, 2:7,7, 5:(1=9,2=9,) ", "#3 1:nothing 2:7,7, 5:(1=9,2=9,) ",
    "#4 1:nothing 2:7,7, 5:(1=9,2=9,) 7:7,end, ",
]) + "\n"


def history(kind, seed, length, keys):
    """A history's arguments and what running it must write."""
    draw = random.Random(f"{kind}/{seed}/{length}/{keys}")
    args = [kind]
    versions = {}
    out = []

    def value(old, v):
        if kind == "ints":
            return v
        if kind == "rows":
            return [str(v)] * 2 if v < 20 else [] if v < 40 else [str(v), "x", str(v)]
        return {**(old or {}), v: str(v)}

    def key(k):
        if kind == "ints":
            return k
        if kind == "rows":
            return str(k)
        # `Left` is declared before `Right`; names compare as texts.
        return (1, str(k)) if k < 32 else (0, str(k - 32))

    def inner(m):
        return "".join(f"{k}={m[k]}," for k in sorted(m)) + ";"

    def show(m):
        body = ""
        for k in sorted(m):
            if kind == "ints":
                body += f"{k}={m[k]},"
            elif kind == "rows":
                body += k + "," + "".join(t + "," for t in m[k]) + ";"
            else:
                body += "LR"[k[0]] + k[1] + "," + inner(m[k])
        return f"#{len(m)} {body}\n"

    n = 0
    for _ in range(length):
        op = draw.choices("pge", (6, 3, 1))[0]
        back, k = min(draw.randrange(64), draw.randrange(8) if draw.random() < 0.8 else 63), draw.randrange(keys)
        v = draw.randrange(64)
        args.append(op + DIGITS[back] + DIGITS[k] + DIGITS[v])
        base = versions.get(n - back, {})
        at = key(k)
        if op == "p":
            fresh = dict(base)
            fresh[at] = value(base.get(at), v)
            out.append(show(fresh) + show(base))
            n += 1
            versions[n] = fresh
        elif op == "e":
            out.append("T\n" if base == versions.get(n - v, {}) else "F\n")
        else:
            out.append("T\n" if at in base else "F\n")
            if kind == "ints":
                out.append(f"#{base.get(at, -1)} ")
            elif kind == "rows":
                out.append("".join(t + "," for t in base.get(at, [])) + ";")
            else:
                out.append(inner(base.get(at, {})))
    out.extend(show(versions[k]) for k in sorted(versions))
    return args, "".join(out)


# The workloads: keys step round the integers below a prime.

PRIME, STEP, FIRST = 1000003, 618034, 13


def mixed(a, v):
    return (2 * a + v) % PRIME


def workload(name, size, n):
    """What `workloads.accord` writes for a map of `size` keys and `n` runs."""
    keys = [(FIRST + STEP * k) % PRIME for k in range(size)]
    m = {k: i for i, k in enumerate(keys)}

    def look(m, order, n, a=0):
        for k in range(n):
            a = mixed(a, m.get(order[k % len(order)], 7))
        return a

    def total(m):
        return look(m, keys, len(m), len(m))

    def same(value):
        a = 0
        for _ in range(n):
            a = mixed(a, value)
        return a

    if name == "grow":
        return total(m)
    if name == "small":
        return same(m[FIRST])
    if name == "duos":
        a = 0
        for k in range(size):
            a = mixed(a, len(str(k)))
        return a
    if name == "replace":
        for k in range(n):
            m[keys[k % size]] = k
        return total(m)
    if name == "versions":
        m[keys[0]] = 0
        return total(m)
    if name == "hits":
        return look(m, keys, n)
    if name == "misses":
        return look(m, [(FIRST + STEP * (size + k)) % PRIME for k in range(size)], n)
    if name in ("apart", "shared"):
        return same(1)
    if name == "keys":
        return same(min(keys))
    return same(size)


EVENTS = ("compared", "visited", "copied", "retained", "released", "allocated", "bytes", "freed", "rotated", "matched")


def laws(name, layout, size, n, c):
    """What the layout's definition makes of the counters, as named truths.

    `put` and the lookups take a map they own, so a map still needed is
    counted once more for the call: one count for a tree, two for the two
    arrays. The run itself is such a call, for each map it is given. The
    program lets go of its arguments, a list of three texts, during the run.
    A count beyond these is an extra one, as is any allocation.
    """
    split = layout == "split"
    roots = 2 if split else 1
    args = 4
    if name == "grow":
        if split:
            return {"copies every entry": c["copied"] == size * (size - 1),
                    "two arrays a version": c["allocated"] == 2 * size, "no retain": c["retained"] == 0}
        extra = c["allocated"] - size - c["visited"]
        return {"copies a path": c["rotated"] <= extra <= 2 * c["rotated"]}
    if name == "replace":
        if split:
            return {"copies the other values": c["copied"] == n * (size - 1),
                    "one array a version": c["allocated"] == n, "keys shared": c["retained"] == n + roots}
        return {"copies a path": c["allocated"] == c["visited"], "no rotation": c["rotated"] == 0}
    if name in ("hits", "misses"):
        return {"allocates nothing": c["allocated"] == 0 == c["copied"],
                "counts only the call": c["retained"] == roots * (n + 1) == c["released"] - args,
                "frees nothing": c["freed"] == args}
    if name in ("apart", "shared"):
        entries = {("apart", True): 2 * size, ("shared", True): size, ("apart", False): size}.get((name, split))
        matched = c["matched"] == n * entries if entries else c["matched"] <= n * 3 * size.bit_length()
        return {"allocates nothing": c["allocated"] == 0 == c["copied"], "counts only the run": c["retained"] == 2 * roots == c["released"] - args,
                "compares what isn't shared": matched}
    if name == "keys":
        if split:
            return {"shares the keys": c["allocated"] == 0 == c["copied"] and c["retained"] == n + roots}
        return {"copies the keys": c["allocated"] == n and c["copied"] == n * size}
    if name == "sizes":
        return {"counts only the run": c["retained"] == roots == c["released"] - args
                and c["freed"] == args and sum(c.values()) == 2 * (roots + args)}
    return {}
