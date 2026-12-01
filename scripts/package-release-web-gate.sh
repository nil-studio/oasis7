#!/usr/bin/env bash
# C3d: shared strict Web release-gate argv. Workflows retain xvfb, source, cache, permissions and artifacts.
set -euo pipefail
if (( $# != 1 )); then
  echo 'usage: package-release-web-gate.sh release|mainnet' >&2
  exit 2
fi
case "$1" in
  release|mainnet) profile="$1" ;;
  *) echo 'invalid Web release-gate profile' >&2; exit 2 ;;
esac
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"
exec ./scripts/release-gate.sh \
  --out-dir .tmp/release_gate_web \
  --skip-ci-full \
  --skip-ci-full-reason "${profile}-workflow-runtime-shard-runs-ci-full" \
  --skip-sync \
  --skip-sync-reason "${profile}-workflow-sync-shards-run-wasm-sync" \
  --skip-s9 \
  --skip-s9-reason "${profile}-workflow-soak-shard-runs-s9" \
  --skip-s10 \
  --skip-s10-reason "${profile}-workflow-soak-shard-runs-s10" \
  --web-headed
