#!/bin/sh
# The Scarab versions build.yaml declares are the versions CI tests. Fails
# unless three versions are the same:
#
#   - the lower bound of build.yaml's `requires.scarab` (its `>=` part);
#   - the lowest `tag=v…` entry of the test matrix in .github/workflows/ci.yml;
#   - the tag of the `scarab-pipeline` dev-dependency in Cargo.toml, which a
#     local `cargo test` uses and which keeps Cargo.lock.
#
# Run it from the repository root. It reads the three files only: no cargo,
# no network.
set -eu

fail() {
    echo "check-requires: $*" >&2
    exit 1
}

# The `scarab:` line under the top-level `requires:`.
range=$(awk '
    /^requires:/ { inside = 1; next }
    /^[^ #]/ { inside = 0 }
    inside && /^  scarab:/ { sub(/^  scarab:[ ]*/, ""); gsub(/"/, ""); print; exit }
' build.yaml)
[ -n "$range" ] || fail "build.yaml has no requires.scarab"

lower=$(printf '%s\n' "$range" | sed -n 's/.*>=[ ]*\([0-9][0-9]*\.[0-9][0-9]*\.[0-9][0-9]*\).*/\1/p')
[ -n "$lower" ] || fail "requires.scarab \"$range\" has no lower bound written as >=X.Y.Z"
[ "$(printf '%s\n' "$range" | grep -o '>=' | wc -l)" -eq 1 ] ||
    fail "requires.scarab \"$range\" has more than one >= bound"

lowest=$(sed -n 's/^ *- tag=\(v[0-9][0-9.]*\) *$/\1/p' .github/workflows/ci.yml | sort -V | head -n 1)
[ -n "$lowest" ] || fail ".github/workflows/ci.yml's matrix has no tag=vX.Y.Z entry"

pinned=$(sed -n 's/^scarab-pipeline = {.* tag = "\([^"]*\)".*/\1/p' Cargo.toml)
[ -n "$pinned" ] || fail "Cargo.toml's scarab-pipeline names no tag"

[ "$lowest" = "v$lower" ] ||
    fail "build.yaml requires Scarab $range, but the matrix's lowest version is $lowest; test v$lower"
[ "$pinned" = "v$lower" ] ||
    fail "build.yaml requires Scarab $range, but Cargo.toml pins scarab-pipeline at $pinned; pin v$lower"

echo "check-requires: requires.scarab \"$range\"; the matrix and Cargo.toml start at v$lower"
