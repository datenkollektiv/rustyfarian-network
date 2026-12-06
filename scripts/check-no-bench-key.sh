#!/usr/bin/env bash
set -euo pipefail
# check-no-bench-key.sh — fail when a publish configuration enables the bench-only NVS key feature
# Usage: scripts/check-no-bench-key.sh
#
# `nvs-encryption-bench-key` (ADR 029, decision 9) builds a throwaway key from `NVS_BENCH_KEY` into the image.
# It must never reach a published crate's default build, its docs.rs build or a real `cargo publish` line.
#
# A publish configuration is:
#   1. each crate's `default` feature list, followed transitively through its own features;
#   2. the feature graph of each crate as the release recipes publish it (default features, every target);
#   3. the docs.rs metadata: its `features` list, and `all-features`, which the tier crates must not set;
#   4. every real `cargo publish` line of the justfile and scripts/release-*.sh (no `--all-features`, no bench key).
#
# Not counted, because they build to verify and publish nothing:
#   - `cargo publish --dry-run -p juggler --all-features` (`just release-dry-run`, scripts/release-validate.sh);
#   - `just check-idf-all` (`cargo check --all-features` of the ESP-IDF crate) and the bench examples' builds.
# juggler's docs.rs metadata keeps `all-features = true`; the bench-key items are `#[doc(hidden)]` there, which step 3 checks.

FEATURE="nvs-encryption-bench-key"
CRATES=(juggler rustyfarian-esp-idf-network rustyfarian-esp-hal-network)
TIER_CRATES=(rustyfarian-esp-idf-network rustyfarian-esp-hal-network)

mkdir -p tmp
fail=0

cargo metadata --format-version 1 --no-deps >tmp/check-no-bench-key-metadata.json

# Steps 1 and 3 (metadata only): the default closure and the docs.rs feature list of each crate.
if ! python3 -I - "$FEATURE" tmp/check-no-bench-key-metadata.json "${TIER_CRATES[@]}" <<'EOF'
import json
import sys

feature, path, *tier_crates = sys.argv[1:]
packages = {p["name"]: p for p in json.load(open(path))["packages"]}
failed = False


def closure(features, start):
    seen, todo = set(), list(start)
    while todo:
        name = todo.pop()
        if name in seen or name not in features:
            seen.add(name)
            continue
        seen.add(name)
        todo.extend(e for e in features[name] if "/" not in e and not e.startswith("dep:"))
    return seen


for name in ("juggler", "rustyfarian-esp-idf-network", "rustyfarian-esp-hal-network"):
    package = packages[name]
    features = package["features"]
    if feature in closure(features, features.get("default", [])):
        print(f"ERROR: {name}: the `default` feature list enables {feature}")
        failed = True
    docs = ((package.get("metadata") or {}).get("docs.rs")) or {}
    if feature in closure(features, docs.get("features", [])):
        print(f"ERROR: {name}: the docs.rs `features` list enables {feature}")
        failed = True
    if docs.get("all-features") and name in tier_crates:
        print(f"ERROR: {name}: docs.rs `all-features = true` would enable {feature}")
        failed = True
    print(f"  ok  {name}: default and docs.rs feature lists")

sys.exit(1 if failed else 0)
EOF
then
    fail=1
fi

# Step 3 (juggler's docs.rs `all-features`): every public bench-key item must be hidden from the rendered docs.
hidden_check=$(awk '
    /#\[doc\(hidden\)\]/ { hidden = NR }
    /^[[:space:]]*(pub fn (from_bench_env|bench_key_into)\(|BenchKey,)/ {
        if (hidden != NR - 1 && hidden != NR - 2) print FILENAME ":" NR ": not #[doc(hidden)]"
    }
' crates/juggler/src/nvs/*.rs)
if [ -n "$hidden_check" ]; then
    echo "$hidden_check"
    echo "ERROR: juggler's docs.rs build uses all-features, so the bench-key items above must be #[doc(hidden)]"
    fail=1
else
    echo "  ok  juggler: bench-key items are #[doc(hidden)] for the docs.rs all-features build"
fi

# No raw-key API (ADR 029, decision 13): the hex parser behind `from_bench_env` stays private to its module.
raw_key_api=$(grep -nE '^[[:space:]]*pub(\([a-z]+\))? fn from_bench_hex\(' crates/juggler/src/nvs/*.rs || true)
if [ -n "$raw_key_api" ]; then
    echo "$raw_key_api"
    echo "ERROR: from_bench_hex builds keys from any runtime string and must stay private"
    fail=1
else
    echo "  ok  juggler: from_bench_hex is private, no raw-key constructor"
fi

# Step 2: the feature graph of each crate as published (default features), over every target.
# A package's own features appear in `cargo tree` only inverted (`-i`), so juggler and the crate itself are inverted.
for crate in "${CRATES[@]}"; do
    : >tmp/check-no-bench-key-tree.txt
    tree_failed=0
    for root in juggler "$crate"; do
        if ! cargo tree -p "$crate" --target all -e normal,build,features -i "$root" --prefix none \
            >>tmp/check-no-bench-key-tree.txt 2>tmp/check-no-bench-key-tree.err; then
            cat tmp/check-no-bench-key-tree.err
            tree_failed=1
        fi
    done
    if [ "$tree_failed" -ne 0 ]; then
        echo "ERROR: $crate: cargo tree failed"
        fail=1
    elif grep -F "feature \"$FEATURE\"" tmp/check-no-bench-key-tree.txt | sort -u | grep .; then
        echo "ERROR: $crate: the published feature graph enables $FEATURE"
        fail=1
    elif ! grep -q 'feature "default"' tmp/check-no-bench-key-tree.txt; then
        echo "ERROR: $crate: cargo tree printed no feature graph"
        fail=1
    else
        echo "  ok  $crate: published feature graph"
    fi
done

# Step 4: real publish lines (not --dry-run) must not enable every feature or the bench key.
publish_lines=$(grep -HnE 'cargo( \+esp)? publish' justfile scripts/release-*.sh \
    | grep -E '^[^:]+:[0-9]+:[[:space:]]*(if )?cargo( \+esp)? publish' | grep -v -- '--dry-run' || true)
bad_lines=$(printf '%s\n' "$publish_lines" | grep -E -- "--all-features|$FEATURE" || true)
if [ -n "$bad_lines" ]; then
    echo "$bad_lines"
    echo "ERROR: a real cargo publish line enables --all-features or $FEATURE"
    fail=1
else
    echo "  ok  real cargo publish lines ($(printf '%s\n' "$publish_lines" | grep -c . || true)) enable neither --all-features nor $FEATURE"
fi
echo "  --  not counted (verification builds): juggler's --all-features publish dry-run, just check-idf-all"

if [ "$fail" -ne 0 ]; then
    echo "check-no-bench-key: FAILED"
    exit 1
fi
echo "check-no-bench-key: OK"
