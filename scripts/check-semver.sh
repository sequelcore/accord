#!/usr/bin/env bash
# Stage 11's check against node-semver: its tests of version comparison, run
# once as released and once with its SemVer class comparing through the
# module `accord build` writes from conformance/programs/semver, through
# adapter.patch.
#
# Usage: scripts/check-semver.sh <empty folder> [node-semver repository]
# It needs git, Node 22.13 or later (its `module.stripTypeScriptTypes` turns
# the generated module into JavaScript, which node-semver's CommonJS loads
# with `require`), npm with network access, and the solvers (ACCORD_Z3 and
# ACCORD_CVC5). Both runs' output is kept in the folder.
set -euo pipefail

work="${1:?usage: scripts/check-semver.sh <empty folder> [node-semver repository]}"
repository="${2:-https://github.com/npm/node-semver}"
commit=b37b033b585ad5e575afeccadb426ea41bc6cea4
root="$(cd "$(dirname "$0")/.." && pwd)"
port="$root/conformance/programs/semver"
repo="$work/node-semver"
# The test files that exercise only comparison: the functions built on
# `compare`, `compareBuild` and the SemVer class's own tests.
tests="test/functions/compare.js test/functions/compare-build.js test/functions/compare-loose.js
test/functions/rcompare.js test/functions/cmp.js test/functions/eq.js test/functions/neq.js
test/functions/gt.js test/functions/gte.js test/functions/lt.js test/functions/lte.js
test/functions/sort.js test/functions/rsort.js test/classes/semver.js"

if [ -e "$work" ] && [ -n "$(ls -A "$work")" ]; then
  echo "$work: not empty" >&2
  exit 2
fi
git -c core.autocrlf=false clone --quiet --no-checkout "$repository" "$repo"
git -C "$repo" -c core.autocrlf=false checkout --quiet "$commit"
# node-semver ships no lockfile, so its dev dependencies (tap ^16) are the
# latest that match at the time of the run.
(cd "$repo" && npm install --ignore-scripts --no-audit --no-fund --no-package-lock > "$work/npm.log" 2>&1)

run() { # label
  local log="$work/$1.log" status=0
  # shellcheck disable=SC2086
  (cd "$repo" && npx tap --no-coverage --reporter=tap $tests) > "$log" 2>&1 || status=$?
  echo "$1: $(grep -cE '^ok ' "$log") test files passed, $(grep -cE '^not ok ' "$log") failed (output in $log)"
  if [ "$status" -ne 0 ] || grep -qE '^not ok ' "$log" || ! grep -qE '^ok ' "$log"; then
    echo "$1: failed (exit $status)" >&2
    return 1
  fi
}

failed=0
run original || failed=1

(cd "$root" && cargo run --release --quiet -- build "$port" --out "$work/generated")
# tap's require hooks compile a `.mts` file as CommonJS, so the module is
# loaded as JavaScript, its types stripped by Node itself.
node --no-warnings -e 'const fs = require("fs"); fs.writeFileSync(process.argv[2], require("node:module").stripTypeScriptTypes(fs.readFileSync(process.argv[1], "utf8")))' \
  "$work/generated/compare.ts" "$repo/classes/compare.mjs"
git -C "$repo" apply "$port/adapter.patch"
git -C "$repo" status --short
run generated || failed=1
exit "$failed"
