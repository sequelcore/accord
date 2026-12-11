#!/usr/bin/env bash
# Checkpoint after 14a-f: the native wc port's `-c -l` against GNU wc.
# Usage: checkpoint.sh <native wc executable> <work folder>
set -uo pipefail
exe="$1"; work="$2"
rm -rf "$work"; mkdir -p "$work"; cd "$work"

: > empty
printf 'no newline' > no-newline
printf 'a\nb\nc\n' > three-lines
printf 'a\r\nb\r\n' > crlf
printf '\n\n\n\n' > only-newlines
printf 'h\xc3\xa9llo w\xc3\xb6rld\n\xe2\x82\xac\xf0\x9f\x98\x80\n' > utf8
printf 'bad \xff\xfe utf8\n\x80\n' > invalid-utf8
head -c 1000000 /dev/urandom > random-1m
# Straddles the runtime's 64 KiB chunk: newlines at both sides of a boundary.
{ head -c 65535 /dev/zero | tr '\0' 'x'; printf '\n\n'; head -c 65534 /dev/zero | tr '\0' 'y'; printf '\n'; } > chunk-edge
seq 1 3000000 > seq-3m
files=(empty no-newline three-lines crlf only-newlines utf8 invalid-utf8 random-1m chunk-edge seq-3m)

fail=0; n=0
check() { # label, then the wc arguments
  local label="$1"; shift
  n=$((n + 1))
  local want got
  want="$(wc "$@" 2>&1)"; got="$("$exe" "$@" 2>&1)"
  # GNU pads its columns to the widest count; compare the numbers and names.
  if [ "$(echo "$want" | tr -s ' ' | sed 's/^ //')" != "$(echo "$got" | tr -s ' ' | sed 's/^ //')" ]; then
    echo "DIFFER $label"; echo "  gnu:    $want"; echo "  native: $got"; fail=1
  fi
}
for f in "${files[@]}"; do
  check "$f -c -l" -c -l "$f"
  check "$f -l" -l "$f"
  check "$f -c" -c "$f"
done
check "all files, totals" -c -l "${files[@]}"
n=$((n + 1))
want="$(wc -c -l < seq-3m)"; got="$("$exe" -c -l < seq-3m)"
[ "$(echo $want)" = "$(echo $got)" ] || { echo "DIFFER stdin: gnu '$want' native '$got'"; fail=1; }
echo "$n comparisons, $( [ $fail = 0 ] && echo all agree || echo some differ )"
exit $fail
