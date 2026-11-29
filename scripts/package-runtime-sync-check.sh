#!/usr/bin/env bash
set -euo pipefail

[[ $# == 1 && "$1" =~ ^[0-9a-f]{40}$ ]] || exit 2
source_sha="$1"
export RUSTUP_AUTO_INSTALL=0
test "$(git rev-parse HEAD)" = "$source_sha"
tools=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)
root=$(git rev-parse --show-toplevel)
cd -- "$root"
test ! -L .tmp
mkdir -p .tmp
output=.tmp/release_gate_runtime_sync
test ! -L "$output"
mkdir -p "$output"
for group in m1 m4 m5; do
  test ! -e "$output/$group-summary.json" && test ! -L "$output/$group-summary.json"
done
test ! -e "$output/current-source-freshness.json" && test ! -L "$output/current-source-freshness.json"
metadata=$(mktemp -d "$root/.tmp/runtime-sync-current.XXXXXX")
# Keep partial real material on failure for the bounded runner's diagnostics.
# The original entrypoint runs the native candidate-baseline checker after each
# complete group build; a shell-only --candidate-check is not sufficient.
for group in m1 m4 m5; do
  ./scripts/ci-m1-wasm-summary.sh --baseline-kind candidate-build \
    --module-set "$group" --runner-label linux-x86_64 \
    --metadata-dir "$metadata" --out "$output/$group-summary.json"
done
python3 "$tools/package-release-runtime-sync-container.py" report "$source_sha" \
  --output "$output" --metadata "$metadata"
