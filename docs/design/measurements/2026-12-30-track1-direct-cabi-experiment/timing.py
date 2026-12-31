"""With a scratch root, measure once. Without arguments, rescore saved rows."""
import csv
from pathlib import Path
from statistics import median
import subprocess
import sys

path = Path(__file__).with_name("pairs.csv")
if len(sys.argv) == 2:
    root = Path(sys.argv[1])
    path = root / "pairs.csv"
    with path.open("x") as out:
        print("run,bytes,direct_ns,adapter_ns", file=out)
        for run in range(1, 6):
            rows = subprocess.check_output([root / "bench/target/release/probe.exe", "bench"])
            for row in rows.decode().splitlines():
                print(f"{run},{row}", file=out)
            out.flush()

with path.open() as data:
    rows = list(csv.reader(data))[1:]
assert len(rows) == 320
for size in (32, 1048576):
    for run in [1, 2, 3, 4, 5, None]:
        pairs = [(float(a), float(b)) for r, n, a, b in rows
                 if int(n) == size and (run is None or int(r) == run)]
        assert len(pairs) == (32 if run else 160)
        delta = [b-a if size == 32 else 100*(b/a-1) for a, b in pairs]
        print(size, run, *map(median, zip(*pairs)), median(delta), min(delta), max(delta))
