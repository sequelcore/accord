#!/usr/bin/env bash
# Partition cargo test --workspace --locked across the CI jobs.
set -euo pipefail

# Compares every conformance program's functions with the interpreter. With
# the other library tests it exceeded the 30-minute limit on Windows. If it
# is renamed, it runs with them again rather than nowhere.
native_differential=native::differential::functions_and_machines_agree_with_the_interpreter

case "${1:-}" in
  lib)
    cargo test --locked -p accord --lib -- --skip "$native_differential"
    ;;
  native-differential)
    # The interpreter makes each of these calls too. Optimizing it leaves the
    # profile's overflow checks and assertions on.
    export CARGO_PROFILE_DEV_OPT_LEVEL=2 CARGO_PROFILE_TEST_OPT_LEVEL=2
    cargo test --locked -p accord --lib -- --exact "$native_differential"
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
    echo "usage: bash scripts/test-shard.sh {lib|native-differential|conformance|integration}" >&2
    exit 2
    ;;
esac
