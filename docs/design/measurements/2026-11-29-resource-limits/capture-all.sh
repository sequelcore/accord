#!/usr/bin/env bash
# Captures every query `accord check` (with mutation analysis) sends to Z3 for
# every conformance case and program, using the stage 11 capture wrapper.
# Usage: capture-all.sh <accord> <repo> <out>
set -euo pipefail
accord=$1 repo=$2 out=$3
wrapper="$repo/docs/design/measurements/2026-11-28-stage-11-health/capture.cmd"
export REAL_Z3="$ACCORD_Z3" ACCORD_Z3="$wrapper"
work=$(mktemp -d)
cp -r "$repo/conformance" "$work/conformance"
find "$work/conformance" -name .accord -prune -exec rm -rf {} +
mkdir -p "$out"
{
  for f in "$work"/conformance/cases/*.accord; do echo "$f"; done
  for d in "$work"/conformance/programs/*/; do echo "${d%/}"; done
} | while read -r path; do
  if [ -f "$path" ] && [ "$(head -n 1 "$path" | tr -d '\r')" = "// expect: error" ]; then continue; fi
  rel=${path#"$work/conformance/"}
  name=$(echo "$rel" | tr / _)
  start=$(date +%s)
  CAPTURE_DIR="$out/$name" "$accord" check "$path" --json > "$out/$name.json" 2>/dev/null || true
  echo "$rel $(ls "$out/$name" 2>/dev/null | wc -l) queries $(( $(date +%s) - start ))s"
done
rm -rf "$work"
