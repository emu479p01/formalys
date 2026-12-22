#!/usr/bin/env bash
# The Rust checks of .github/workflows/ci.yml. CI runs only on develop and master,
# so run this on every other branch before you merge it.
#   scripts/check.sh lint           formatting and clippy: before every commit
#   scripts/check.sh test [ARGS]    workspace tests: before a merge into develop
#   scripts/check.sh all            both
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."

lint() {
  cargo fmt --all -- --check
  cargo clippy --locked --workspace --all-targets -- -D warnings
}

case "${1:-all}" in
  lint) lint ;;
  test) cargo test --locked --workspace "${@:2}" ;;
  all) lint; cargo test --locked --workspace ;;
  *) echo "usage: scripts/check.sh [lint|test|all]" >&2; exit 2 ;;
esac
