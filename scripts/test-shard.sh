#!/usr/bin/env bash
# Partition cargo test --workspace --locked across the three CI jobs.
set -euo pipefail

case "${1:-}" in
  lib)
    cargo test --locked -p accord --lib
    ;;
  conformance)
    cargo test --locked -p accord --test conformance
    ;;
  integration)
    # Cargo discovers both tests/name.rs and tests/name/main.rs.
    shopt -s nullglob
    tests=()
    for file in crates/accord/tests/*.rs crates/accord/tests/*/main.rs; do
      name=${file#crates/accord/tests/}
      name=${name%/main.rs}
      name=${name%.rs}
      if [[ $name != conformance ]]; then tests+=(--test "$name"); fi
    done
    cargo test --locked -p accord --bins "${tests[@]}"
    cargo test --locked -p accord --doc
    cargo test --locked --workspace --exclude accord
    ;;
  *)
    echo "usage: bash scripts/test-shard.sh {lib|conformance|integration}" >&2
    exit 2
    ;;
esac
