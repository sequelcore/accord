#!/usr/bin/env bash
# Checks each conformance target stage 11 added or changed with Z3 replaced by
# capture.cmd, so every query Accord sends is saved under <out>/<target>/.
#
# Usage: ACCORD_Z3=<real z3> ACCORD_CVC5=<cvc5> capture.sh <accord> <conformance> <out> <base commit>
set -euo pipefail
accord=$1 conformance=$2 out=$3 base=$4
here="$(cd "$(dirname "$0")" && pwd)"
export REAL_Z3="$ACCORD_Z3" ACCORD_Z3="$here/capture.cmd"
work=$(mktemp -d)
cp -r "$conformance" "$work/conformance"
find "$work/conformance" -name .accord -prune -exec rm -rf {} +
git -C "$conformance" diff --name-only "$base" HEAD -- cases programs |
  sed -E 's#^conformance/(programs/[^/]+)/.*#\1#; s#^conformance/##' | sort -u |
  while read -r target; do
    case "$target" in *.expect|*README*) continue ;; esac
    path="$work/conformance/$target"
    [ -e "$path" ] || continue
    if [ -f "$path" ] && [ "$(head -n 1 "$path" | tr -d '\r')" = "// expect: error" ]; then continue; fi
    name=$(echo "$target" | tr / _)
    CAPTURE_DIR="$out/$name" "$accord" check "$path" --json > "$out/$name.json" || true
    echo "$target $(ls "$out/$name" 2>/dev/null | wc -l) queries"
  done
rm -rf "$work"
