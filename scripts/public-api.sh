#!/usr/bin/env bash
# Usage: scripts/public-api.sh update | check
set -euo pipefail

NIGHTLY=nightly-2026-11-26
TOOL_VERSION=0.53.0

mode=${1:-}
case "$mode" in update | check) ;; *)
    echo "usage: $0 update | check" >&2
    exit 2
    ;;
esac

cd "$(dirname "$0")/.."

if [ "$(cargo public-api --version 2>/dev/null)" != "cargo-public-api $TOOL_VERSION" ]; then
    echo "cargo-public-api $TOOL_VERSION is required: cargo install cargo-public-api --version =$TOOL_VERSION --locked" >&2
    exit 2
fi
rustup toolchain list | grep -q "^$NIGHTLY" ||
    { echo "toolchain $NIGHTLY is required: rustup toolchain install $NIGHTLY --profile minimal" >&2; exit 2; }
export RUSTUP_TOOLCHAIN=$NIGHTLY

api() {
    cargo public-api --package "$1" --all-features -sss | tr -d '\r'
}

out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT

for dir in crates/*/; do
    crate=$(basename "$dir")
    {
        api "$crate"
        if [ "$crate" = crabode ]; then
            for dep in crabode-client crabode-runtime crabode-mqtt; do
                printf '\n# re-exported from %s\n\n' "$dep"
                api "$dep"
            done
        fi
    } >"$out/$crate.txt"
done

if [ "$mode" = update ]; then
    mkdir -p .github/public-api
    cp "$out"/*.txt .github/public-api/
    wc -l .github/public-api/*.txt
else
    diff -ru .github/public-api "$out" ||
        { echo "public API differs from .github/public-api/: run scripts/public-api.sh update and commit the result" >&2; exit 1; }
    echo "public API snapshots match"
fi
