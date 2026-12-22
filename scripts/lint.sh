#!/usr/bin/env bash
# The format and clippy checks of CI, on stable and on the minimum Rust (`rust-version` in Cargo.toml).
# The two toolchains run at the same time, each in its own folder under target/.
#
#   bash scripts/lint.sh
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

msrv=$(sed -n 's/^rust-version = "\(.*\)"$/\1/p' Cargo.toml)
rustup run "$msrv" cargo clippy --version >/dev/null 2>&1 ||
  { echo "Rust $msrv with clippy is required: rustup toolchain install $msrv --profile minimal --component clippy" >&2; exit 2; }

run() {
  echo "== $*" >&2
  "$@"
}

run cargo +stable fmt --check
run cargo +stable fmt --check --manifest-path fuzz/Cargo.toml

log=$(mktemp)
trap 'rm -f "$log"' EXIT
run cargo "+$msrv" clippy --target-dir target/lint-msrv --workspace --all-targets --all-features --locked \
  -- -D warnings >"$log" 2>&1 &
msrv_lints=$!

failed=0
{
  run cargo +stable clippy --target-dir target/lint --workspace --all-targets --all-features -- -D warnings &&
    run cargo +stable clippy --target-dir target/lint --workspace --all-targets --no-default-features -- -D warnings
} || failed=1
wait "$msrv_lints" || failed=1
cat "$log" >&2
exit "$failed"
