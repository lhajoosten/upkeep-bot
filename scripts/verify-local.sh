#!/usr/bin/env bash
# Run independent Linux checks even if one gate fails. Never run a stale binary.
set -euo pipefail
cd "$(dirname "$0")/.."
failures=()
check() {
  local name=$1
  shift
  if "$@"; then
    echo "PASS $name"
  else
    echo "FAIL $name" >&2
    failures+=("$name")
  fi
}
check formatting cargo fmt --all -- --check
check lint cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
check rust cargo test --workspace --all-features --locked
check python python3 -B -m unittest discover -s tests -p 'test_*.py'
check adapters python3 -B -m unittest discover -s scripts -p 'test_*.py'
if cargo build --locked --workspace --release; then
  echo "PASS release"
  cli="${CARGO_TARGET_DIR:-target}/release/upkeep"
  check executable "$cli" --version
  check advisories python3 -B scripts/check-azure-scheduled-advisories.py --cli "$cli"
  for job in azure-iteration-status runtime-drafts azure-active-receipt azure-coordination azure-capacity-stale; do
    check "$job" python3 -B "scripts/check-$job.py" "$cli"
  done
else
  echo 'FAIL release, skipping executable checks' >&2
  failures+=(release)
fi
check policy cargo deny --locked check
if ((${#failures[@]})); then
  echo "Failed layers: ${failures[*]}" >&2
  exit 1
fi
