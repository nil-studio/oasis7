#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT_DIR"

tmp_dir="${TMPDIR:-/tmp}/oasis7-run-launcher-stack-hosted-local-mock-funding-$$"
mkdir -p "$tmp_dir"
trap 'rm -rf "$tmp_dir"' EXIT

config_json="$tmp_dir/provider-config.json"
unset OASIS7_LOCAL_WORLD_DIR OASIS7_LOCAL_NODE_CONFIG
export OASIS7_WORLD_SERVICE_ENDPOINT=http://127.0.0.1:5842
base_args=(
  --deployment-mode hosted_public_join
  --chain-disable
  --agent-decision-source provider_backed
  --agent-provider-lane local-mock
  --agent-provider-transport loopback_http
  --agent-provider-url http://127.0.0.1:5841
  --agent-execution-lane player_parity
  --print-agent-provider-config
)

OASIS7_AGENT_PROVIDER_BACKEND=provider_local_mock \
OASIS7_AGENT_PROVIDER_CONTRACT=worldsim_provider_v1 \
  ./scripts/run-launcher-stack.sh "${base_args[@]}" >"$config_json"
python3 - "$config_json" <<'PY'
import json
import sys
from pathlib import Path

payload = json.loads(Path(sys.argv[1]).read_text())
assert payload["deployment_mode"] == "hosted_public_join"
assert payload["agent_decision_source"] == "provider_backed"
assert payload["agent_provider_lane"] == "local-mock"
assert payload["agent_provider_backend"] == "provider_local_mock"
assert payload["agent_provider_contract"] == "worldsim_provider_v1"
assert payload["agent_provider_transport"] == "loopback_http"
assert payload["agent_provider_url"] == "http://127.0.0.1:5841"
assert payload["agent_execution_lane"] == "player_parity"
assert payload["world_service_mode"] == "external"
assert not any(key.startswith("local_test_provider_") for key in payload)
PY

# Neither provider lane can provision funds or start a second writer.
for deployment in hosted_public_join trusted_local_only; do
  for flag in --provider-bootstrap-authority --chain-enable --chain-local-standalone-test --chain-node-validator \
      --chain-status-bind --chain-execution-world-dir --local-test-provider-authority \
      --local-test-provider-wasm --local-test-provider-metadata --local-test-provider-agent-id \
      --local-test-provider-owner-binding --local-test-provider-finality-block-hash \
      --local-test-provider-session-mode; do
    if ./scripts/run-launcher-stack.sh --deployment-mode "$deployment" --print-agent-provider-config \
        "$flag" fixture >"$tmp_dir/stdout" 2>"$tmp_dir/stderr"; then
      echo "retired flag accepted: $flag" >&2
      exit 1
    fi
    grep -Fq "retired launcher option $flag" "$tmp_dir/stderr"
  done
done

mkdir -p "$tmp_dir/bundle/bin"
touch "$tmp_dir/bundle/run-game.sh"
for retired in oasis7_service_gateway oasis7_service_gateway.exe; do
  ln -s missing "$tmp_dir/bundle/bin/$retired"
  if ./scripts/run-launcher-stack.sh --bundle-dir "$tmp_dir/bundle" --allow-stale-bundle \
      --print-agent-provider-config >"$tmp_dir/stdout" 2>"$tmp_dir/stderr"; then
    echo "stale bundle bypassed retirement: $retired" >&2
    exit 1
  fi
  grep -Fq "retired bundle executable: $retired" "$tmp_dir/stderr"
  rm "$tmp_dir/bundle/bin/$retired"
done

# Exercise the real source-mode launcher up to its Cargo call. The fake build
# records argv and stops before any binaries or services are started.
mkdir -p "$tmp_dir/fake-bin" "$tmp_dir/static"
cat >"$tmp_dir/fake-bin/cargo" <<'SH'
#!/usr/bin/env bash
case "$1" in
  metadata) python3 -c 'import json, os; print(json.dumps({"target_directory": os.environ["FIXTURE_TARGET_DIR"]}))' ;;
  build) printf '%s\0' "$@" >"$FIXTURE_CARGO_ARGS"; exit 47 ;;
  *) exit 48 ;;
esac
SH
# No listener will be started; avoid depending on host port availability.
printf '#!/bin/sh\nexit 1\n' >"$tmp_dir/fake-bin/lsof"
chmod +x "$tmp_dir/fake-bin/"*

capture_build() {
  local label="$1" launcher_bash="$2" status=0
  shift 2
  local args_file="$tmp_dir/$label.cargo-args"
  PATH="$tmp_dir/fake-bin:$PATH" \
    OASIS7_FORCE_RAW_CARGO=1 \
    OASIS7_RUN_LAUNCHER_STACK_SKIP_SOURCE_BUILD=0 \
    OASIS7_AGENT_PROVIDER_BACKEND=provider_local_mock \
    OASIS7_AGENT_PROVIDER_CONTRACT=worldsim_provider_v1 \
    FIXTURE_TARGET_DIR="$tmp_dir/target" FIXTURE_CARGO_ARGS="$args_file" \
    "$launcher_bash" ./scripts/run-launcher-stack.sh \
      --viewer-static-dir "$tmp_dir/static" --output-dir "$tmp_dir/$label" \
      "$@" >"$tmp_dir/$label.stdout" 2>"$tmp_dir/$label.stderr" || status=$?
  if [[ "$status" != 47 || ! -s "$args_file" ]]; then
    cat "$tmp_dir/$label.stderr" >&2
    echo "expected $label to reach the fake source-mode Cargo build, got $status" >&2
    return 1
  fi
  python3 - "$args_file" <<'PYBUILD'
import sys
from pathlib import Path

raw = Path(sys.argv[1]).read_bytes()
assert raw.endswith(b"\0"), raw
args = raw[:-1].split(b"\0")
assert args[0] == b"build", args
assert b"test_tier_required" not in args
bins = [args[i+1] for i, arg in enumerate(args) if arg == b"--bin"]
assert b"oasis7_session_worker" in bins and b"oasis7_runtime_host" in args
assert b"oasis7_local_server" not in bins and b"oasis7_chain_runtime" not in bins, bins
PYBUILD
}

hosted_build_args=()
for arg in "${base_args[@]}"; do
  [[ "$arg" == "--print-agent-provider-config" ]] || hosted_build_args+=("$arg")
done
capture_build hosted-external "$BASH" "${hosted_build_args[@]}"

# No provider authority arguments in this ordinary source-mode case. Running
# the real path (rather than demanding that the shell itself fails an empty
# array reproducer) also protects Bash 3.2 on macOS.
ordinary_build_args=(
  --deployment-mode trusted_local_only
  --allow-trusted-local-playtest
  --chain-disable
  --agent-decision-source provider_backed
)
capture_build ordinary "$BASH" "${ordinary_build_args[@]}"
if [[ "$OSTYPE" == darwin* && "$BASH" != /bin/bash ]]; then
  capture_build ordinary-macos-system-bash /bin/bash "${ordinary_build_args[@]}"
fi

echo "run-launcher-stack Hosted local-mock funding contract: passed"
