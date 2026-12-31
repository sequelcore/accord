"""Writes suite/faults from suite/valid: each fault is an exact edit."""

from pathlib import Path

HERE = Path(__file__).parent
FAULTS = {
    # Refunds what was deposited, forgetting what was already released.
    "escrow-refund": ("escrow", [(
        "    invariant conserved",
        "    event refund_rest()\n        requires held > 0\n    {\n"
        "        next { held: 0, refunded: deposited }\n    }\n\n"
        "    invariant conserved",
    )]),
    # Checks that the bucket has room, not room for the whole refill.
    "bucket-overfill": ("token-bucket", [
        ("tokens <= capacity - amount => ", "tokens < capacity => "),
        ("otherwise                   =>", "otherwise         =>"),
    ]),
    # Half-open admits a probe while another is running.
    "breaker-probes": ("breaker", [
        ("phase == HalfOpen and probes == 0", "phase == HalfOpen"),
        ("next { probes: 1 }", "next { probes: probes + 1 }"),
        ("phase == HalfOpen and probes == 1", "phase == HalfOpen and probes > 0"),
    ]),
    # A reader upgrades while other readers hold the lock.
    "lock-upgrade": ("lock", [
        ("readers == 1 and not writer", "readers >= 1 and not writer"),
        ("readers: 0, writer: true, writer_waits: false",
         "readers: readers - 1, writer: true, writer_waits: false"),
    ]),
    # Resuming a closed connection skips the certificate.
    "handshake-resume": ("handshake", [(
        "    invariant connected",
        "    event resume()\n        requires phase == Closed\n    {\n"
        "        next { phase: KeysDerived, keys: true }\n    }\n\n"
        "    invariant connected",
    )]),
}

(HERE / "faults").mkdir(exist_ok=True)
for name, (source, edits) in FAULTS.items():
    text = (HERE / "valid" / f"{source}.accord").read_text()
    for old, new in edits:
        assert text.count(old) == 1, (name, old)
        text = text.replace(old, new)
    (HERE / "faults" / f"{name}.accord").write_text(text, newline="\n")
