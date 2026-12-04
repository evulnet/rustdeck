#!/usr/bin/env bash
# gate.sh — pre-push / pre-handoff gate for this Rust workspace.
# Every step must pass. A step that cannot run must SKIP loudly, not silently.
set -uo pipefail
cd "$(dirname "$0")/.."
fail=0
step() { printf '\n=== %s ===\n' "$*"; }

step "fmt check"
cargo fmt --all --check || fail=1

step "clippy (deny warnings)"
cargo clippy --all-targets --all-features -- -D warnings || fail=1

step "hermetic tests"
cargo test --workspace || fail=1

step "secret scan"
scripts/secret-scan.sh || fail=1

printf '\n'
if [ "$fail" -ne 0 ]; then
  echo "GATE FAILED — do not push." >&2
  exit 1
fi
echo "GATE PASSED."
