#!/usr/bin/env bash
# One exact strict soak release-gate invocation shared by Release and Mainnet.
# The workflows retain their own trust, cache, runner and artifact boundaries.
set -euo pipefail
if (( $# != 1 )); then
  echo 'usage: package-release-soak-gate.sh release|mainnet' >&2
  exit 2
fi
case "$1" in
  release|mainnet) profile="$1" ;;
  *) echo 'invalid soak release-gate profile' >&2; exit 2 ;;
esac
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"
exec ./scripts/release-gate.sh \
  --out-dir .tmp/release_gate_soak \
  --skip-ci-full \
  --skip-ci-full-reason "${profile}-workflow-runtime-shard-runs-ci-full" \
  --skip-sync \
  --skip-sync-reason "${profile}-workflow-sync-shards-run-wasm-sync" \
  --skip-web-strict \
  --skip-web-strict-reason "${profile}-workflow-web-shard-runs-web-strict"
