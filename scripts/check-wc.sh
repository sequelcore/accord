#!/usr/bin/env bash
# Stage 12's check against uutils coreutils: its tests of `wc`, run against
# uutils' own `wc`, then against the port in conformance/programs/wc three
# times: under `accord run`, as the module `accord build` writes, run in Node,
# and as the executable `accord build --target native` writes.
# Each run of the port may fail only the tests listed for it in
# conformance/programs/wc/uutils-failures and must pass every other; a listed
# test that passes is an error too, so the list can't go stale.
#
# Usage: scripts/check-wc.sh <empty folder> [coreutils repository]
# It needs Linux, git, a Rust toolchain and C linker that build uutils, Node 22.6
# or later (its --experimental-strip-types runs the generated TypeScript),
# clang for an LLVM version native code is tested with (on the PATH, or named
# by ACCORD_CLANG), network access, and the solvers (ACCORD_Z3 and
# ACCORD_CVC5). Every run's output is kept in the folder.
set -euo pipefail

work="${1:?usage: scripts/check-wc.sh <empty folder> [coreutils repository]}"
repository="${2:-https://github.com/uutils/coreutils}"
commit=2a072db2938ee1b697459886ffd171a0f5fd064c
root="$(cd "$(dirname "$0")/.." && pwd)"
failures="$root/conformance/programs/wc/uutils-failures"

if [ -e "$work" ] && [ -n "$(ls -A "$work")" ]; then
  echo "$work: not empty" >&2
  exit 2
fi
mkdir -p "$work"
work="$(cd "$work" && pwd)"
repo="$work/coreutils"
git -c core.autocrlf=false clone --quiet --no-checkout "$repository" "$repo"
git -C "$repo" -c core.autocrlf=false checkout --quiet "$commit"

(cd "$root" && cargo build --release --quiet)
accord="${CARGO_TARGET_DIR:-$root/target}/release/accord"
# The copies keep their places in conformance, since wc's accord.toml names
# the widths package by a relative path.
port="$work/programs/wc"
widths=packages/wc-data/widths
mkdir -p "$port" "$work/$widths"
cp "$root"/conformance/programs/wc/{accord.toml,*.accord} "$port/"
cp "$root/conformance/$widths"/{accord.toml,*.accord} "$work/$widths/"
# Prime the interpreter's proof ledger on empty input before the tests run
# concurrently. This needs the proofs for execution, without the separate
# mutation analysis that `accord check` performs.
"$accord" run "$port" -c </dev/null > "$work/empty.out"
if [ "$(cat "$work/empty.out")" != 0 ]; then
  echo "wc -c on empty input must print 0" >&2
  exit 1
fi
"$accord" build "$port" --out "$work/generated"
"$accord" build "$port" --target native --out "$work/native"

# uutils' tests run `<binary> wc <arguments>` in a folder of their own, the
# binary named by UUTESTS_BINARY_PATH, with an environment they clear, so the
# stand-in names the solvers `accord run` looks for, and Node by its path.
stand_in() { # name command...
  mkdir -p "$work/$1"
  {
    echo '#!/bin/sh'
    echo "export ACCORD_Z3='${ACCORD_Z3:?}' ACCORD_CVC5='${ACCORD_CVC5:?}'"
    echo '[ "$1" = wc ] && shift'
    echo "exec $2 \"\$@\""
  } > "$work/$1/coreutils"
  chmod +x "$work/$1/coreutils"
}
stand_in interpreter "'$accord' run '$port'"
node="$(command -v node)" || { echo "node: not on the PATH" >&2; exit 2; }
stand_in node "'$node' --experimental-strip-types --disable-warning=ExperimentalWarning '$work/generated/accord-main.ts'"
stand_in native "'$work/native/wc'"

run() { # label [binary]
  local log="$work/$1.log" status=0
  (
    cd "$repo"
    if [ -n "${2:-}" ]; then export UUTESTS_BINARY_PATH="$2"; fi
    cargo test --no-default-features --features wc --test tests -- --format pretty test_wc::
  ) > "$log" 2>&1 || status=$?
  # The harness lists each failed test, indented, after the line `failures:`.
  { grep -E '^    test_wc::' "$log" || true; } | sed 's/^    test_wc:://' | sort > "$work/$1.failed"
  local result; result="$(grep -E '^test result:' "$log" || true)"
  echo "$1: ${result:-no result} (output in $log)"
  # The pinned Linux suite has 68 tests. A missing or ignored test must
  # not turn into a pass just because it isn't on the failure list.
  sed -n 's/^test test_wc::\(.*\) \.\.\. ok$/\1/p' "$log" | sort > "$work/$1.passed"
  sort -u "$work/$1.passed" "$work/$1.failed" > "$work/$1.ran"
  if [ -z "$result" ] || [ "$(wc -l < "$work/$1.ran")" -ne 68 ] ||
     { [ "$status" -ne 0 ] && [ ! -s "$work/$1.failed" ]; }; then
    echo "$1: incomplete wc test run (exit $status, see $log)" >&2
    return 1
  fi
  if [ "$1" != original ]; then
    diff -u "$work/original.ran" "$work/$1.ran"
  fi
}

# The tests uutils-failures lists for a run: a line names a test, the runs it
# fails in, separated by commas, then why.
listed() { # label
  grep -vE '^(#|$)' "$failures" | awk -v run="$1" '{ n = split($2, runs, ","); for (i = 1; i <= n; i++) if (runs[i] == run) print $1 }' | sort
}

compare() { # label
  listed "$1" > "$work/$1.expected"
  local unexpected stale
  unexpected="$(comm -23 "$work/$1.failed" "$work/$1.expected")"
  stale="$(comm -13 "$work/$1.failed" "$work/$1.expected")"
  if [ -n "$unexpected" ]; then
    echo "$1: failed, though uutils-failures doesn't list them:" >&2
    echo "$unexpected" >&2
  fi
  if [ -n "$stale" ]; then
    echo "$1: passed, though uutils-failures lists them:" >&2
    echo "$stale" >&2
  fi
  [ -z "$unexpected" ] && [ -z "$stale" ]
}

# A run uutils-failures names that isn't one of these would never be checked.
unknown="$(grep -vE '^(#|$)' "$failures" | awk '{ n = split($2, runs, ","); for (i = 1; i <= n; i++) if (runs[i] !~ /^(interpreter|node|native)$/) print $1 ": " runs[i] }')"
if [ -n "$unknown" ]; then
  echo "uutils-failures names a run that doesn't exist:" >&2
  echo "$unknown" >&2
  exit 2
fi

failed=0
run original || failed=1
if [ -s "$work/original.failed" ]; then
  echo "original: uutils fails its own tests:" >&2
  cat "$work/original.failed" >&2
  failed=1
fi
for executor in interpreter node native; do
  if run "$executor" "$work/$executor/coreutils"; then
    compare "$executor" || failed=1
  else
    failed=1
  fi
done
if [ -f "$work/interpreter.passed" ] && [ -f "$work/native.passed" ]; then
  missed="$(comm -23 "$work/interpreter.passed" "$work/native.passed")"
  if [ -n "$missed" ]; then
    echo "native missed tests the interpreter passed:" >&2
    echo "$missed" >&2
    failed=1
  fi
fi
exit "$failed"
