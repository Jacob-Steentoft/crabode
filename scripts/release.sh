#!/usr/bin/env bash
# Prepares release X.Y.Z on the current branch: the workspace version, the versions of the internal
# dependencies, Cargo.lock, and the CHANGELOG's [Unreleased] entries as a dated [X.Y.Z] section.
#
#   scripts/release.sh 0.2.0
#
# Commit the result in a pull request. After it is merged, tag the merge commit on main:
#
#   git tag -a v0.2.0 -m "crabode 0.2.0" && git push origin v0.2.0
#
# The tag starts .github/workflows/release.yml.
set -euo pipefail

new=${1:-}
if [[ ! $new =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
    echo "usage: scripts/release.sh X.Y.Z" >&2
    exit 2
fi
cd "$(dirname "$0")/.."

old=$(perl -ne 'if (/^\[workspace\.package\]/) { $in = 1 } elsif (/^\[/) { $in = 0 } elsif ($in && /^version = "([^"]+)"/) { print $1; exit }' Cargo.toml)
if [[ -z $old ]]; then
    echo "no version in [workspace.package] of Cargo.toml" >&2
    exit 1
fi
if [[ $old == "$new" ]]; then
    echo "the workspace is at $new already" >&2
    exit 1
fi
if git rev-parse -q --verify "refs/tags/v$new" >/dev/null; then
    echo "the tag v$new exists already" >&2
    exit 1
fi

unreleased=$(perl -ne 'if (/^## \[Unreleased\]/) { $in = 1; next } if (/^## \[/ || /^\[Unreleased\]:/) { $in = 0 } print if $in && /\S/' CHANGELOG.md)
if [[ -z $unreleased ]]; then
    echo "CHANGELOG.md has nothing under [Unreleased]: write what changed first" >&2
    exit 1
fi

OLD=$old NEW=$new perl -0pi -e 's/(\[workspace\.package\][^\[]*?\nversion = ")\Q$ENV{OLD}\E"/$1$ENV{NEW}"/' Cargo.toml
for manifest in crates/*/Cargo.toml; do
    OLD=$old NEW=$new perl -pi -e 's/^(crabode[-a-z]* = \{ version = ")\Q$ENV{OLD}\E(", path = )/$1$ENV{NEW}$2/' "$manifest"
done
cargo update --workspace --quiet

repository=https://github.com/Jacob-Steentoft/crabode
today=$(date -u +%Y-%m-%d)
OLD=$old NEW=$new TODAY=$today REPO=$repository perl -0pi -e '
    s/^## \[Unreleased\]\n/## [Unreleased]\n\n## [$ENV{NEW}] - $ENV{TODAY}\n/m;
    s/^\[Unreleased\]: .*\n/[Unreleased]: $ENV{REPO}\/compare\/v$ENV{NEW}...HEAD\n[$ENV{NEW}]: $ENV{REPO}\/compare\/v$ENV{OLD}...v$ENV{NEW}\n/m;
' CHANGELOG.md

left=$(git grep -n -F "version = \"$old\", path" -- 'crates/*/Cargo.toml' || true)
if [[ -n $left ]]; then
    echo "these internal dependencies still name $old:" >&2
    echo "$left" >&2
    exit 1
fi

echo "crabode $old -> $new, CHANGELOG section [$new] - $today."
if [[ ${old%.*} != "${new%.*}" ]]; then
    echo "A new minor version: the docs that name \"${old%.*}\" (README, getting-started, the crate READMEs) need the new one."
fi
git status --short
