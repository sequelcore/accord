#!/usr/bin/env bash
# Stage 12's check against uutils coreutils: its tests of `wc`, run once
# against uutils' own `wc` and once against the module `accord build` writes
# from conformance/programs/wc, run in Node. The port's run may fail only the
# tests listed in conformance/programs/wc/uutils-failures, each for the reason
# given there, and must pass every other; a listed test that passes is an error
# too, so the list can't go stale.
#
# Usage: scripts/check-wc.sh <empty folder> [coreutils repository]
# It needs Linux, git, a Rust toolchain and C linker that build uutils, Node 22.6
# or later (its --experimental-strip-types runs the generated TypeScript),
# network access, and the solvers (ACCORD_Z3 and ACCORD_CVC5). Both runs'
# output is kept in the folder.
set -euo pipefail

work="${1:?usage: scripts/check-wc.sh <empty folder> [coreutils repository]}"
repository="${2:-https://github.com/uutils/coreutils}"
commit=2a072db2938ee1b697459886ffd171a0f5fd064c
root="$(cd "$(dirname "$0")/.." && pwd)"
port="$root/conformance/programs/wc"
repo="$work/coreutils"

if [ -e "$work" ] && [ -n "$(ls -A "$work")" ]; then
  echo "$work: not empty" >&2
  exit 2
fi
mkdir -p "$work"
work="$(cd "$work" && pwd)"
repo="$work/coreutils"
git -c core.autocrlf=false clone --quiet --no-checkout "$repository" "$repo"
git -C "$repo" -c core.autocrlf=false checkout --quiet "$commit"

(cd "$root" && cargo run --release --quiet -- build "$port" --out "$work/generated")
# uutils' tests run `<binary> wc <arguments>` in a folder of their own, the
# binary named by UUTESTS_BINARY_PATH.
mkdir -p "$work/bin"
cat > "$work/bin/coreutils" <<EOF
#!/bin/sh
[ "\$1" = wc ] && shift
exec node --experimental-strip-types --disable-warning=ExperimentalWarning "$work/generated/accord-main.ts" "\$@"
EOF
chmod +x "$work/bin/coreutils"

run() { # label [binary]
  local log="$work/$1.log" status=0
  (
    cd "$repo"
    if [ -n "${2:-}" ]; then export UUTESTS_BINARY_PATH="$2"; fi
    cargo test --quiet --no-default-features --features wc --test tests -- test_wc::
  ) > "$log" 2>&1 || status=$?
  # The harness lists each failed test, indented, after the line `failures:`.
  { grep -E '^    test_wc::' "$log" || true; } | sed 's/^    test_wc:://' | sort > "$work/$1.failed"
  local result; result="$(grep -E '^test result:' "$log" || true)"
  echo "$1: ${result:-no result} (output in $log)"
  if [ -z "$result" ]; then
    echo "$1: the tests didn't run (exit $status)" >&2
    return 1
  fi
}

failed=0
run original || failed=1
if [ -s "$work/original.failed" ]; then
  echo "original: uutils fails its own tests:" >&2
  cat "$work/original.failed" >&2
  failed=1
fi

run generated "$work/bin/coreutils" || failed=1
grep -vE '^(#|$)' "$port/uutils-failures" | cut -d' ' -f1 | sort > "$work/expected.failed"
unexpected="$(comm -23 "$work/generated.failed" "$work/expected.failed")"
stale="$(comm -13 "$work/generated.failed" "$work/expected.failed")"
if [ -n "$unexpected" ]; then
  echo "generated: failed, though uutils-failures doesn't list them:" >&2
  echo "$unexpected" >&2
  failed=1
fi
if [ -n "$stale" ]; then
  echo "generated: passed, though uutils-failures lists them:" >&2
  echo "$stale" >&2
  failed=1
fi
exit "$failed"
