#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"
source "$ROOT_DIR/scripts/cargo-dev-lib.sh"

TIER="${1:-required}"

usage() {
  cat <<'USAGE'
Usage: scripts/main-token-regression.sh [required|full]

Runs main-token and NodePoints-bridge focused regression suites.
USAGE
}

run() (
  local tier_feature="$1" selector="$2" log
  local -a cmd=(oasis7_cargo_dev test -p oasis7_runtime --lib --features "$tier_feature"
    "$selector" -- --format pretty --color never)
  if [[ "${GITHUB_ACTIONS:-}" == true &&
        ( "${GITHUB_JOB:-}" == candidate-full-regression || "${GITHUB_JOB:-}" == full-regression ) &&
        "${TIER}" == full ]]; then
    export CARGO_BUILD_JOBS=1
  fi
  log="$(mktemp)" || exit 1
  trap 'rm -f -- "$log"' EXIT
  echo "+ ${cmd[*]}"
  "${cmd[@]}" 2>&1 | tee "$log" || exit "$?"
  python3 "$ROOT_DIR/scripts/ci-local-check-command.py" --verify-libtest contains "$selector" "$log"
)

case "${TIER}" in
  required|full) ;;
  *)
    usage
    exit 1
    ;;
esac

# The selectors define the focused coverage; both modules now compile only
# with test_tier_full, which already includes test_tier_required.
run test_tier_full tests::main_token::
run test_tier_full tests::reward_asset_settlement_action::
if [[ "$TIER" == full ]]; then
  run test_tier_full tests::reward_asset::
fi
