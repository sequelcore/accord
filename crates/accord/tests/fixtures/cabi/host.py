"""A Python process that loads the library through its generated binding.

host.py <library> vectors <file> | guards | memory | fault | latency
"""

import ctypes
import os
import sys
import time

library = os.path.abspath(sys.argv[1])
sys.path.insert(0, os.path.dirname(library))
import refund  # noqa: E402

lib = refund.Library(library)
OK = refund.STATUS_OK
NOTE = "The café page charged me 2 ×"


def line(name, args):
    """The line every caller prints for a vector."""
    if name == "quote":
        status, r = lib.quote(int(args[0]), int(args[1]), int(args[2]))
        shown = r and (*r[:4], int(r[4]))
    elif name == "spend":
        status, r = lib.spend(*map(int, args))
        shown = (r,)
    elif name == "classify":
        note = bytes.fromhex(args[1]).decode("utf-8")
        status, shown = lib.classify(
            int(args[0]), note, int(args[2]), int(args[3]), int(args[4])
        )
    else:
        status, r = lib.plan_for(int(args[0]))
        shown = (r,)
    assert status == OK, (name, args, status)
    return "|".join(map(str, (name, *shown))) + "\n"


def vectors(path):
    with open(path, encoding="utf-8") as file:
        rows = [row.rstrip("\n").split("\t") for row in file]
    out = "".join(line(name, args) for name, *args in rows)
    sys.stdout.buffer.write(out.encode("utf-8"))


def works():
    """The library still gives a right answer after a refusal."""
    assert lib.quote(100, 7, 0) == (OK, (900000, 100000, 7, 0, False))
    assert lib.classify(1, "legal ✓", 5, 0, 0) == (OK, (1, "review: legal ✓", 50000))
    assert lib.live() == 0


def refused(call, struct, args, status):
    """A raw call, with a result of ones, which a refusal must zero."""
    out = struct()
    ctypes.memset(ctypes.byref(out), 0xFF, ctypes.sizeof(out))
    got = call(*args, ctypes.byref(out))
    assert got == status, (args, got, status)
    assert bytes(out) == bytes(ctypes.sizeof(out)), args
    works()


class Wide(int):
    """An integer that says it fits any range."""

    def __ge__(self, other):
        return True

    __gt__ = __le__ = __lt__ = __ge__

    def __index__(self):
        return 1


class Longer(bytes):
    """Bytes that claim more than they hold, which C would read past."""

    def __len__(self):
        return 200


class Shorter(bytes):
    """Bytes that hide what they end with."""

    def __len__(self):
        return 2


class Other(str):
    """A text that encodes as another."""

    def encode(self, *_):
        return Longer(b"note")


def guards():
    R = refund
    count = 0
    quotes = [
        ((-1, 0, 0), R.STATUS_REQUIRES),
        ((900000000000001, 0, 0), R.STATUS_REQUIRES),
        ((2**63 - 1, 0, 0), R.STATUS_REQUIRES),
        ((1, -1, 0), R.STATUS_REQUIRES),
        ((1, 0, 256), R.STATUS_RANGE),
        ((1, 0, -1), R.STATUS_RANGE),
        ((1, 0, 2**63 - 1), R.STATUS_RANGE),
        ((1, 2**31, 0), R.STATUS_RANGE),
        ((1, -(2**31) - 1, 0), R.STATUS_RANGE),
        ((1, 2**32, 0), R.STATUS_RANGE),
    ]
    for args, status in quotes:
        refused(lib._quote, R.quote_t, args, status)
        assert lib.quote(*args) == (status, None)
        count += 1
    spends = [
        ((0, -1, 0), R.STATUS_REQUIRES),
        ((5, 6, 0), R.STATUS_REQUIRES),
        # The clause itself can't be computed in 64 bits.
        ((-(2**63), 1, 0), R.STATUS_STOPPED),
    ]
    for args, status in spends:
        refused(lib._spend, ctypes.c_int64, args, status)
        assert lib.spend(*args) == (status, None)
        count += 1
    good = b"note"
    notes = [
        (None, 0, R.STATUS_POINTER),
        (None, 4, R.STATUS_POINTER),
        (b"\x80", 1, R.STATUS_ENCODING),
        (b"\xc0\xaf", 2, R.STATUS_ENCODING),
        (b"\xe2\x82", 2, R.STATUS_ENCODING),
        (b"\xed\xa0\x80", 3, R.STATUS_ENCODING),
        (b"\xf4\x90\x80\x80", 4, R.STATUS_ENCODING),
        (b"ok\xff", 3, R.STATUS_ENCODING),
        ("\U00030000".encode(), 4, R.STATUS_CHARACTER),
        (good, 2**64 - 1, R.STATUS_CHARACTER),
        (b"a" * 281, 281, R.STATUS_REQUIRES),
    ]
    for note, length, status in notes:
        refused(lib._classify, R.ruling_t, (0, note, length, 0, 0, 0), status)
        count += 1
    for args, status in [
        ((3, good, 4, 0, 0, 0), R.STATUS_VARIANT),
        ((-1, good, 4, 0, 0, 0), R.STATUS_VARIANT),
        ((2**32, good, 4, 0, 0, 0), R.STATUS_VARIANT),
        ((0, good, 4, -1, 0, 0), R.STATUS_REQUIRES),
        ((0, good, 4, 0, 256, 0), R.STATUS_RANGE),
        ((0, good, 4, 0, 0, 2), R.STATUS_RANGE),
    ]:
        refused(lib._classify, R.ruling_t, args, status)
        count += 1
    # Python's own integers and texts, which only the binding sees.
    for args in [(2**63, 0, 0), (-(2**63) - 1, 0, 0), (2**64 + 1, 0, 0), (1, 0, 2**64)]:
        assert lib.quote(*args) == (R.STATUS_RANGE, None), args
        works()
        count += 1
    for args in [(1.0, 0, 0), ("1", 0, 0), (None, 0, 0)]:
        assert lib.quote(*args) == (R.STATUS_RANGE, None), args
        works()
        count += 1
    assert lib.plan_for(2**63) == (R.STATUS_RANGE, None)
    assert lib.classify(0, "\ud800", 0, 0, 0) == (R.STATUS_ENCODING, None)
    assert lib.classify(0, None, 0, 0, 0) == (R.STATUS_POINTER, None)
    count += 3
    # Subclasses of Python's own types, which can lie about what they hold.
    for wide in [Wide(2**64 + 1), Wide(1)]:
        assert lib.quote(wide, 0, 0) == (R.STATUS_RANGE, None)
        works()
        count += 1
    for note in [Longer(b"note"), Shorter(b"ok\xff"), Other("note"), 7]:
        assert lib.classify(0, note, 0, 0, 0) == (R.STATUS_ENCODING, None)
        works()
        count += 1
    # Where the result goes.
    buffer = ctypes.create_string_buffer(64)
    unaligned = ctypes.cast(
        (ctypes.addressof(buffer) | 7) - 2, ctypes.POINTER(R.quote_t)
    )
    assert lib._quote(1, 0, 0, None) == R.STATUS_POINTER
    assert lib._quote(1, 0, 0, unaligned) == R.STATUS_POINTER
    assert bytes(buffer) == bytes(64)
    works()
    # Buffers the library didn't give, or that are freed.
    assert lib._free(ctypes.addressof(buffer)) == R.STATUS_FOREIGN
    out = R.ruling_t()
    assert lib._classify(0, good, 4, 0, 200, 0, ctypes.byref(out)) == OK
    assert lib._free(out.reason.data) == OK
    assert lib._free(out.reason.data) == R.STATUS_FOREIGN
    works()
    count += 4
    print(f"refused {count}")
    # Not a guard: what `ctypes` alone does with an integer too wide for C.
    out = R.quote_t()
    status = lib._quote(2**64 + 1, 0, 0, ctypes.byref(out))
    print(f"raw ctypes 2**64 + 1: status {status}, refund {out.refund}")
    hidden = [
        "accord_alloc", "accord_free", "accord_stop", "accord_start",
        "accord_cabi_call", "accord_cabi_text", "accord_cabi_give",
        "accord_cabi_free", "accord_cabi_live", "sqlite3_open", "malloc",
    ]  # fmt: skip
    exports = ctypes.CDLL(library)
    for name in hidden if os.name == "nt" else hidden[:-1]:
        assert not hasattr(exports, name), name


def memory():
    calls = 0
    for n in range(2000):
        assert lib.classify(n % 3, NOTE, n, n % 256, n % 2)[0] == OK
        assert lib.quote(n, n, n % 256)[0] == OK
        assert lib.classify(n % 3, NOTE, -1, 0, 0)[0] == refund.STATUS_REQUIRES
        assert lib.classify(n % 3, b"\xff", 0, 0, 0)[0] == refund.STATUS_ENCODING
        assert lib.spend(-(2**63), 1, 0)[0] == refund.STATUS_STOPPED
        calls += 5
    live = lib.live()
    out = refund.ruling_t()
    assert lib._classify(0, b"", 0, 0, 0, 0, ctypes.byref(out)) == OK
    control = lib.live()
    assert lib._free(out.reason.data) == OK
    print(f"calls {calls} live {live} control {control} after {lib.live()}")


def fault():
    """A library whose `classify` never releases its result."""
    for _ in range(3):
        out = refund.ruling_t()
        ctypes.memset(ctypes.byref(out), 0xFF, ctypes.sizeof(out))
        got = lib._classify(0, b"note", 4, 0, 200, 0, ctypes.byref(out))
        zeroed = bytes(out) == bytes(ctypes.sizeof(out))
        print(f"status {got} zeroed {zeroed} live {lib.live()}")
        assert lib.classify(0, "note", 0, 200, 0) == (refund.STATUS_FAULT, None)
    assert lib.quote(100, 7, 0) == (OK, (900000, 100000, 7, 0, False))


def latency():
    def quote():
        status, result = lib.quote(125000, 9, 1)
        assert status == OK and result[1] == 125000000

    def classify():
        status, result = lib.classify(1, NOTE, 60000, 12, 0)
        assert status == OK and result[2] == 50000

    raw = lib._quote
    out = refund.quote_t()
    to = ctypes.byref(out)

    def quote_raw():
        assert raw(125000, 9, 1, to) == OK and out.fee == 125000000

    def floor():
        assert lib._free(None) == OK

    works = {
        "quote": quote,
        "classify": classify,
        "quote, raw ctypes": quote_raw,
        "free(null)": floor,
    }
    names = list(works)
    means = {name: [] for name in names}
    calls = 2000
    for turn in range(24):
        for at in range(len(names)):
            name = names[(turn + at) % len(names)]
            work = works[name]
            start = time.perf_counter_ns()
            for _ in range(calls):
                work()
            spent = time.perf_counter_ns() - start
            if turn >= 4:
                means[name].append(spent / calls)
    for name in names:
        ran = sorted(means[name])
        median = (ran[9] + ran[10]) / 2
        print(f"{name}\t{median:.0f}\t{ran[18]:.0f}\t{ran[0]:.0f}\t{ran[19]:.0f}")
    assert lib.live() == 0


assert len(NOTE) == 28
modes = [vectors, guards, memory, fault, latency]
{mode.__name__: mode for mode in modes}[sys.argv[2]](*sys.argv[3:])
