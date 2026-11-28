"""Stands in for Z3 while `accord check` runs, and keeps every query it is sent.

Accord pipes each query to Z3 and cvc5 on standard input. Pointed to by
ACCORD_Z3 (through capture.cmd on Windows), this script saves the query as
<CAPTURE_DIR>/<sha256>.smt2, then runs the real Z3 (REAL_Z3) with the same
arguments and the same input, and passes its output and exit status back, so
the check runs as it would without it. cvc5 gets the same queries, so it
isn't wrapped.
"""
import hashlib
import os
import subprocess
import sys

query = sys.stdin.buffer.read()
folder = os.environ["CAPTURE_DIR"]
os.makedirs(folder, exist_ok=True)
path = os.path.join(folder, hashlib.sha256(query).hexdigest()[:16] + ".smt2")
if not os.path.exists(path):
    with open(path, "wb") as f:
        f.write(query)
done = subprocess.run([os.environ["REAL_Z3"], *sys.argv[1:]], input=query, capture_output=True)
sys.stdout.buffer.write(done.stdout)
sys.stderr.buffer.write(done.stderr)
sys.exit(done.returncode)
