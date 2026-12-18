#!/usr/bin/env bash
# Runs every ignored test that needs a throwaway Home Assistant and broker, then records the
# conformance cases from those instances into a temporary folder and compares the fakes with that
# fresh recording. The committed recordings are not touched.
#
#   eval "$(bash scripts/throwaway.sh env)"
#   bash scripts/real-world-tests.sh
set -euo pipefail

: "${CRABODE_TEST_HA_URL:?run \`eval \"\$(bash scripts/throwaway.sh env)\"\` first}"
: "${CRABODE_TEST_MQTT_BROKER:?run \`eval \"\$(bash scripts/throwaway.sh env)\"\` first}"

cd "$(dirname "${BASH_SOURCE[0]}")/.."
fresh="$(mktemp -d)"
trap 'rm -rf "$fresh"' EXIT
export CRABODE_CONFORMANCE_DIR="$fresh"

suites=()
while IFS= read -r file; do
  suites+=("$file")
done < <(grep -l 'ignore = "needs a throwaway' crates/*/tests/*.rs | sort)

for file in "${suites[@]}"; do
  crate="$(basename "$(dirname "$(dirname "$file")")")"
  test="$(basename "$file" .rs)"
  echo "== $crate $test (ignored tests)" >&2
  cargo test -p "$crate" --all-features --test "$test" -- --ignored --test-threads=1
  if [[ "$test" == conformance ]]; then
    echo "== $crate $test (the fake against this recording)" >&2
    cargo test -p "$crate" --all-features --test "$test"
  fi
done
