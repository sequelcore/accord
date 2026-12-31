"""A Python process that calls `checkout.accord` through its generated binding.

checkout_host.py <library> vectors | guards | memory
"""

import ctypes
import os
import sys

library = os.path.abspath(sys.argv[1])
sys.path.insert(0, os.path.dirname(library))
import checkout as c  # noqa: E402

lib = c.Library(library)
OK = c.STATUS_OK
CASH = (c.PAYMENT_CASH,)

LINES = [
    ("té ☕", 3, c.SIZE_MEDIUM, True),
    ("", -(2**31), c.SIZE_SMALL, False),
    ("\0\U0002FFFF😀", 2**31 - 1, c.SIZE_LARGE, True),
]
PAYMENTS = [
    (c.PAYMENT_CARD, 2**31 - 1, "Zoë 😀"),
    CASH,
    (c.PAYMENT_CARD, -(2**31), ""),
    (c.PAYMENT_SPLIT, 255, -(2**63), True),
    (c.PAYMENT_SPLIT, 0, 2**63 - 1, False),
]
BASKET = (LINES, (c.PAYMENT_CARD, 7, "é"), ["", "ñandú", "x"])


def good(answer):
    status, given = answer
    assert status == OK, status
    return given


def cells(value):
    """What the driver writes for a value: a cell each, and one after a list."""
    if isinstance(value, bool):
        return f"{int(value)}|"
    if isinstance(value, (int, str)):
        return f"{value}|"
    return "".join(map(cells, value)) + (";|" if isinstance(value, list) else "")


def vectors():
    out = [
        cells(good(lib.settle(payment, amount))) + "\n"
        for payment, amount in [
            (CASH, 0),
            ((c.PAYMENT_CARD, 4242, "Zoë 😀"), 2**63 - 1),
            ((c.PAYMENT_CARD, -1, "界"), 5),
            ((c.PAYMENT_SPLIT, 255, 40, True), 100),
            ((c.PAYMENT_SPLIT, 2, 100, False), 100),
            ((c.PAYMENT_SPLIT, 0, -(2**63), True), 100),
        ]
    ]
    out.append(cells(good(lib.pack(BASKET, 3))) + "\n")
    out.append(cells(good(lib.pack(([], CASH, []), 1))) + "\n")
    out += [
        cells(good(answer))
        for answer in [
            lib.names(LINES),
            lib.sizes(LINES),
            lib.line_at(LINES, 2),
            lib.traced(PAYMENTS),
            lib.raised([0, -(2**63), 2**63 - 8], 7),
            lib.capped([0, 2**31 - 1, 7, -(2**31)], 7),
            lib.negative([-(2**31), 0, 2**31 - 1, -1]),
            lib.agreed([True, False, True]),
            lib.filled([["a", ""], [], ["界"]]),
        ]
    ]
    out.append("\n")
    out.append(cells(good(lib.first([]))) + "\n")
    out.append(cells(good(lib.first(["primero 😀", "b"]))) + "\n")
    sys.stdout.buffer.write("".join(out).encode("utf-8"))


def works():
    """The library still gives a right answer, and holds nothing."""
    assert lib.names(LINES) == (OK, [line[0] for line in LINES])
    assert lib.live() == 0


count = 0


def refused(call, struct, args, status):
    """A raw call, with a result of ones, which a refusal must zero."""
    global count
    out = struct()
    ctypes.memset(ctypes.byref(out), 0xFF, ctypes.sizeof(out))
    got = call(*args, ctypes.byref(out))
    assert got == status, (args, got, status)
    assert bytes(out) == bytes(ctypes.sizeof(out)), args
    works()
    count += 1


def text(value):
    return c.text_in_t(value, len(value or b""))


def card(digits=1, holder=b"ok"):
    given = c.payment_in_t(tag=c.PAYMENT_CARD)
    given.card.digits = digits
    given.card.holder = text(holder)
    return given


def split(parts=1, first=0, gift=0):
    given = c.payment_in_t(tag=c.PAYMENT_SPLIT)
    given.split.parts, given.split.first, given.split.gift = parts, first, gift
    return given


def line(sku=b"ok", units=1, size=0, fragile=0):
    return c.line_in_t(text(sku), units, size, fragile)


def unaligned(kind, buffer):
    at = (ctypes.addressof(buffer) | 7) - 2
    return ctypes.cast(at, ctypes.POINTER(kind))


class List(list):
    """A list that hides what it holds."""

    def __len__(self):
        return 0

    def __iter__(self):
        return iter(["other"])


class Tuple(tuple):
    """A tuple that says it holds what it is asked for."""

    def __len__(self):
        return 4

    def __getitem__(self, _):
        return 1


class Int(int):
    def __index__(self):
        return 1


class Str(str):
    def encode(self, *_):
        return b"other"


def guards():
    room = ctypes.create_string_buffer(256)
    for payment, status in [
        (None, c.STATUS_POINTER),
        (unaligned(c.payment_in_t, room), c.STATUS_POINTER),
        (c.payment_in_t(tag=3), c.STATUS_VARIANT),
        (c.payment_in_t(tag=-1), c.STATUS_VARIANT),
        (c.payment_in_t(tag=2**32), c.STATUS_VARIANT),
        (c.payment_in_t(tag=2**32 + 1), c.STATUS_VARIANT),
        (card(digits=2**31), c.STATUS_RANGE),
        (card(digits=-(2**31) - 1), c.STATUS_RANGE),
        (card(holder=None), c.STATUS_POINTER),
        (card(holder=b"\xff"), c.STATUS_ENCODING),
        (card(holder="\U00030000".encode()), c.STATUS_CHARACTER),
        (split(parts=256), c.STATUS_RANGE),
        (split(parts=-1), c.STATUS_RANGE),
        (split(gift=2), c.STATUS_RANGE),
    ]:
        at = payment
        if isinstance(payment, c.payment_in_t):
            at = ctypes.byref(payment)
        refused(lib._settle, c.outcome_t, (at, 5), status)
    refused(
        lib._settle, c.outcome_t, (ctypes.byref(card()), -1), c.STATUS_REQUIRES
    )
    # A struct's other members are never read, whatever they hold.
    cash = card(digits=2**40, holder=None)
    cash.tag = c.PAYMENT_CASH
    out = c.outcome_t()
    assert lib._settle(ctypes.byref(cash), 0, ctypes.byref(out)) == OK
    assert out.tag == c.OUTCOME_WAITING
    assert lib.live() == 0

    def row(*lines):
        return (c.line_in_t * len(lines))(*lines)

    for lines, length, status in [
        (None, 0, c.STATUS_POINTER),
        (None, 2, c.STATUS_POINTER),
        (unaligned(c.line_in_t, room), 1, c.STATUS_POINTER),
        (row(line()), 2**32, c.STATUS_LENGTH),
        (row(line()), 2**61, c.STATUS_LENGTH),
        (row(line()), 2**64 - 1, c.STATUS_LENGTH),
        # Each fails after a line, and its text, was already read.
        (row(line(), line(sku=None)), 2, c.STATUS_POINTER),
        (row(line(), line(sku=b"\xc0\xaf")), 2, c.STATUS_ENCODING),
        (row(line(), line(units=2**31)), 2, c.STATUS_RANGE),
        (row(line(), line(size=3)), 2, c.STATUS_VARIANT),
        (row(line(), line(size=-1)), 2, c.STATUS_VARIANT),
        (row(line(), line(fragile=2)), 2, c.STATUS_RANGE),
    ]:
        refused(lib._names, c.list_text_t, (lines, length), status)
    refused(lib._line_at, c.line_t, (row(line()), 1, 1), c.STATUS_REQUIRES)
    refused(lib._line_at, c.line_t, (row(line()), 1, -1), c.STATUS_REQUIRES)
    prices = (ctypes.c_int64 * 2)(0, 2**63 - 1)
    refused(lib._raised, c.list_i64_t, (prices, 2, 1), c.STATUS_REQUIRES)
    refused(lib._raised, c.list_i64_t, (prices, 2, -1), c.STATUS_REQUIRES)
    refused(
        lib._raised, c.list_i64_t, (unaligned(ctypes.c_int64, room), 1, 0),
        c.STATUS_POINTER,
    )  # fmt: skip
    votes = (ctypes.c_int64 * 2)(1, 2)
    refused(lib._agreed, ctypes.c_int64, (votes, 2), c.STATUS_RANGE)
    basket = c.basket_in_t(
        c.list_line_in_t(row(line()), 1), card(), c.list_text_in_t(None, 1)
    )
    refused(lib._pack, c.basket_t, (ctypes.byref(basket), 1), c.STATUS_POINTER)
    # Where the result goes.
    assert lib._names(row(line()), 1, None) == c.STATUS_POINTER
    at = unaligned(c.list_text_t, room)
    assert lib._names(row(line()), 1, at) == c.STATUS_POINTER
    assert bytes(room) == bytes(256)

    # What only the binding sees.
    for call, args, status in [
        (lib.settle, (None, 5), c.STATUS_TYPE),
        (lib.settle, ((), 5), c.STATUS_TYPE),
        (lib.settle, ([c.PAYMENT_CASH], 5), c.STATUS_TYPE),
        (lib.settle, (c.PAYMENT_CASH, 5), c.STATUS_TYPE),
        (lib.settle, ((c.PAYMENT_CASH, 1), 5), c.STATUS_TYPE),
        (lib.settle, ((c.PAYMENT_CARD, 1), 5), c.STATUS_TYPE),
        (lib.settle, (Tuple((c.PAYMENT_CARD, 1, "a")), 5), c.STATUS_TYPE),
        (lib.settle, ((3,), 5), c.STATUS_VARIANT),
        (lib.settle, ((2**64 + 1, 1, "a"), 5), c.STATUS_RANGE),
        (lib.settle, ((Int(1), 1, "a"), 5), c.STATUS_RANGE),
        (lib.settle, ((c.PAYMENT_CARD, 2**32, "a"), 5), c.STATUS_RANGE),
        (lib.settle, ((c.PAYMENT_CARD, 2**64, "a"), 5), c.STATUS_RANGE),
        (lib.settle, ((c.PAYMENT_CARD, 1, Str("a")), 5), c.STATUS_ENCODING),
        (lib.settle, ((c.PAYMENT_CARD, 1, "\ud800"), 5), c.STATUS_ENCODING),
        (lib.settle, ((c.PAYMENT_CARD, 1, None), 5), c.STATUS_POINTER),
        (lib.names, (None,), c.STATUS_TYPE),
        (lib.names, (tuple(LINES),), c.STATUS_TYPE),
        (lib.names, (List(LINES),), c.STATUS_TYPE),
        (lib.names, ([Tuple(LINES[0])],), c.STATUS_TYPE),
        (lib.names, ([list(LINES[0])],), c.STATUS_TYPE),
        (lib.names, ([LINES[0][:3]],), c.STATUS_TYPE),
        (lib.raised, ([1.0], 0), c.STATUS_RANGE),
        (lib.raised, ([Int(1)], 0), c.STATUS_RANGE),
        (lib.raised, ([2**63], 0), c.STATUS_RANGE),
        (lib.first, (["a", Str("b")],), c.STATUS_ENCODING),
        (lib.first, (["a", 7],), c.STATUS_ENCODING),
        (lib.filled, ([["a"], List(["b"])],), c.STATUS_TYPE),
        (lib.pack, ((LINES, CASH, List()), 1), c.STATUS_TYPE),
    ]:
        assert call(*args) == (status, None), (call, args)
        works()
        globals()["count"] += 1

    # A list's buffer is freed once, and takes what is inside with it.
    out = c.list_text_t()
    assert lib._names(row(line(), line()), 2, ctypes.byref(out)) == OK
    assert lib.live() == 1
    assert lib._free(out.data[0].data) == c.STATUS_FOREIGN
    assert lib._free(out.data) == OK
    assert lib._free(out.data) == c.STATUS_FOREIGN
    works()
    print(f"refused {count}")


def memory():
    calls = 0
    for n in range(500):
        basket = (LINES * (n % 3), PAYMENTS[n % 5], ["é"] * (n % 4))
        for answer, status in [
            (lib.pack(basket, 1), OK),
            (lib.pack(basket, 0), c.STATUS_REQUIRES),
            (lib.settle(PAYMENTS[n % 5], n), OK),
            (lib.traced(PAYMENTS), OK),
            (lib.filled([["a", "b"], [], ["c"]]), OK),
            (lib.first(["a"] * (n % 3)), OK),
            (lib.names([*LINES, (b"\xff", 1, 0, 0)]), c.STATUS_ENCODING),
            (lib.sizes([*LINES, ("a", 1, 3, 0)]), c.STATUS_VARIANT),
        ]:
            assert answer[0] == status, answer
            calls += 1
    live = lib.live()
    out = c.list_list_text_t()
    texts = (c.text_in_t * 1)(text(b"a"))
    rows = (c.list_text_in_t * 1)(c.list_text_in_t(texts, 1))
    assert lib._filled(rows, 1, ctypes.byref(out)) == OK
    control = lib.live()
    assert lib._free(out.data) == OK
    print(f"calls {calls} live {live} control {control} after {lib.live()}")


{"vectors": vectors, "guards": guards, "memory": memory}[sys.argv[2]]()
