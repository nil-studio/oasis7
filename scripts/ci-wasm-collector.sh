#!/usr/bin/env bash
set -euo pipefail
[[ "$MODULE_SET" =~ ^m[145]$ && "$RUNNER_LABEL" == linux-x86_64 ]]
test "$(id -u):$(id -g)" = 1001:1001
test "$(id -G | tr ' ' '\n' | sort -u)" = "$(printf '1001\n%s\n' "$COLLECTOR_SOCKET_GID" | sort -u)"
test -d "$HOME" && test -w "$HOME"
test -f "$GITHUB_OUTPUT" && test ! -L "$GITHUB_OUTPUT" && test -w "$GITHUB_OUTPUT"
python3 -I - <<'PY'
from pathlib import Path
s = dict(line.split(":", 1) for line in Path("/proc/self/status").read_text().splitlines())
assert all(int(s[k].strip(), 16) == 0 for k in ("CapInh", "CapPrm", "CapEff", "CapBnd", "CapAmb"))
assert s["NoNewPrivs"].strip() == "1"
PY
git config --global --add safe.directory "$PWD"
python3 .github/actions/setup-linux-mold/setup.py --install-dir "$PWD/.tmp/mold"
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER="$PWD/.tmp/mold/bin/oasis7-mold-gcc"
rustc +"$RUST_TOOLCHAIN" -vV
rustc +"$OASIS7_WASM_TOOLCHAIN" -vV
rustup target list --installed --toolchain "$RUST_TOOLCHAIN" | grep -Fx wasm32-unknown-unknown
rustup component list --installed --toolchain "$OASIS7_WASM_TOOLCHAIN" | grep -Fx rust-src
rustup target list --installed --toolchain "$OASIS7_WASM_TOOLCHAIN" | grep -Fx "$OASIS7_WASM_TARGET"
docker info >/dev/null
./scripts/ci-m1-wasm-summary.sh --baseline-kind candidate-build \
  --module-set "${MODULE_SET}" \
  --runner-label "${RUNNER_LABEL}" \
  --out "output/ci/${MODULE_SET}-wasm-summary/${RUNNER_LABEL}.json"
printf 'collected=true\n' >> "$GITHUB_OUTPUT"
cmd=(
  ./scripts/stage-wasm-summary-imports.sh
  --module-set "${MODULE_SET}"
  --local-summary-dir "output/ci/${MODULE_SET}-wasm-summary"
  --out-dir "output/ci/${MODULE_SET}-staged-wasm-summary"
)
if [[ -n "$EXTERNAL_WASM_SUMMARY_BUNDLE_URL" ]]; then
  # This path only verifies/imports external darwin-arm64 evidence.
  # GitHub-hosted CI remains Linux-hosted and cannot by itself claim WDBP-3.2 closure.
  cmd+=(
    --external-summary-bundle "$EXTERNAL_WASM_SUMMARY_BUNDLE_URL"
    --expected-external-runner "$EXTERNAL_WASM_SUMMARY_RUNNER_LABEL"
  )
fi
"${cmd[@]}"
./scripts/wasm-release-evidence-report.sh \
  --module-sets "${MODULE_SET}" \
  --skip-collect \
  --summary-import-dir "output/ci/${MODULE_SET}-staged-wasm-summary" \
  --out-dir "output/ci/${MODULE_SET}-wasm-release-evidence" \
  --required-runners linux-x86_64 \
  --expected-runners linux-x86_64,darwin-arm64
summary_json="$(find "output/ci/${MODULE_SET}-wasm-release-evidence" -name summary.json | sort | tail -n 1)"
test -n "$summary_json"
jq -e '.purpose == "candidate-build"
  and (.baseline_sha256 | test("^[0-9a-f]{64}$"))
  and .stable_gate_passed == true
  and (.gate_result == "conditional-go" or .gate_result == "cross-host-closed")' "$summary_json"
