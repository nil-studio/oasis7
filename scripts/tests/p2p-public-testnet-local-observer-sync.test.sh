#!/usr/bin/env bash
set -Eeuo pipefail
trap 'printf "observer-sync test failed: case=%s line=%s command=%s\n" "${test_case:-initializing}" "$LINENO" "$BASH_COMMAND" >&2' ERR

repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
cd "$repo_root"
source "$repo_root/config/chain-pos-defaults.env"

test_case=${OASIS7_OBSERVER_SYNC_TEST_CASE:-all}
if [[ "$test_case" == "all" ]]; then
  for test_case in \
    canonical_layout \
    governance_refs_localized \
    governance_missing_source_no_mutation \
    governance_basename_collision_no_mutation \
    runtime_ref_escape_no_mutation \
    reset_owned_restore_retry \
    reset_owned_restore_retry_path_shim \
    corrupt_file_metadata \
    corrupt_tree_metadata \
    corrupt_tree_file_count \
    corrupt_tree_total_bytes \
    legacy_manifest \
    completed_backup_reuse_fails_closed \
    seed_from_remote_rejects_cross_surface_checkpoint_drift \
    triad_rollout_requires_validator_truth; do
    OASIS7_OBSERVER_SYNC_TEST_CASE="$test_case" bash "$0"
  done
  echo "ok: local observer sync accepts sequencer/storage validator env pair"
  exit 0
fi
if [[ "$test_case" != "canonical_layout" \
  && "$test_case" != "governance_refs_localized" \
  && "$test_case" != "governance_missing_source_no_mutation" \
  && "$test_case" != "governance_basename_collision_no_mutation" \
  && "$test_case" != "runtime_ref_escape_no_mutation" \
  && "$test_case" != "reset_owned_restore_retry" \
  && "$test_case" != "reset_owned_restore_retry_path_shim" \
  && "$test_case" != "corrupt_file_metadata" \
  && "$test_case" != "corrupt_tree_metadata" \
  && "$test_case" != "corrupt_tree_file_count" \
  && "$test_case" != "corrupt_tree_total_bytes" \
  && "$test_case" != "legacy_manifest" \
  && "$test_case" != "completed_backup_reuse_fails_closed" \
  && "$test_case" != "seed_from_remote_rejects_cross_surface_checkpoint_drift" \
  && "$test_case" != "triad_rollout_requires_validator_truth" ]]; then
  echo "unknown observer sync test case: $test_case" >&2
  exit 2
fi

tmp_dir=$(mktemp -d "${TMPDIR:-/tmp}/oasis7-local-observer-sync.XXXXXX")
cleanup() {
  rm -rf "$tmp_dir"
}
trap cleanup EXIT

if [[ "$test_case" == "seed_from_remote_rejects_cross_surface_checkpoint_drift" ]]; then
  local_stack="$tmp_dir/local-stack"
  remote_stack="$tmp_dir/remote-stack"
  fake_bin="$tmp_dir/fake-bin"
  real_python3=$(command -v python3)
  mkdir -p \
    "$local_stack/world" \
    "$local_stack/execution-records" \
    "$local_stack/store/blobs" \
    "$local_stack/runtime-root" \
    "$local_stack/replication-root" \
    "$remote_stack/data/world" \
    "$remote_stack/data/execution-records" \
    "$remote_stack/data/store/blobs" \
    "$remote_stack/data/runtime-root" \
    "$remote_stack/data/replication-root" \
    "$fake_bin"

  cat >"$tmp_dir/local.env" <<EOF
STACK_ROOT=$local_stack
NODE_ID=local-observer
EXECUTION_WORLD_DIR=\$STACK_ROOT/world
EXECUTION_RECORDS_DIR=\$STACK_ROOT/execution-records
STORAGE_ROOT=\$STACK_ROOT/store
RUNTIME_ROOT=\$STACK_ROOT/runtime-root
REPLICATION_ROOT=\$STACK_ROOT/replication-root
EOF
  cat >"$tmp_dir/remote.env" <<EOF
STACK_ROOT=$remote_stack
NODE_ID=remote-storage
EXECUTION_WORLD_DIR=\$STACK_ROOT/data/world
EXECUTION_RECORDS_DIR=\$STACK_ROOT/data/execution-records
STORAGE_ROOT=\$STACK_ROOT/data/store
RUNTIME_ROOT=\$STACK_ROOT/data/runtime-root
REPLICATION_ROOT=\$STACK_ROOT/data/replication-root
EOF

  printf '{"checkpoint_height":8399,"state":{"height":8399}}\n' >"$remote_stack/data/world/snapshot.json"
  printf '[]\n' >"$remote_stack/data/world/journal.json"
  printf '{"height":8399,"execution_state_root":"state-h8399"}\n' >"$remote_stack/data/execution-records/latest.json"
  printf '{"committed_height":8399,"execution_state_root":"state-h8399"}\n' >"$remote_stack/data/replication-root/node_pos_state.json"
  printf '{"height":8399,"execution_state_root":"state-h8399"}\n' >"$remote_stack/data/runtime-root/reward-runtime-execution-bridge-state.json"
  printf 'seed-h8399\n' >"$remote_stack/data/store/blobs/seed.blob"
  printf '{"checkpoint_height":100}\n' >"$local_stack/world/snapshot.json"
  printf '{"height":100}\n' >"$local_stack/execution-records/latest.json"
  cp "$local_stack/world/snapshot.json" "$tmp_dir/local-world-before.json"
  cp "$local_stack/execution-records/latest.json" "$tmp_dir/local-record-before.json"

  cat >"$fake_bin/sshpass" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
[[ "${1:-}" == "-e" ]] && shift
exec "$@"
EOF
  cat >"$fake_bin/ssh" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
while [[ "${1:-}" == -* ]]; do
  if [[ "$1" == "-o" ]]; then shift 2; else shift; fi
done
shift # fake remote host
if [[ "$#" -eq 1 ]]; then
  exec bash -c "$1"
fi
exec "$@"
EOF
  cat >"$fake_bin/scp" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
while [[ "${1:-}" == -* ]]; do
  if [[ "$1" == "-o" ]]; then shift 2; else shift; fi
done
remote_spec=$1
local_path=$2
remote_path=${remote_spec#*:}
if [[ -d "$remote_path" ]]; then
  cp -R "$remote_path" "$local_path"
else
  mkdir -p "$(dirname "$local_path")"
  cp "$remote_path" "$local_path"
fi
EOF
  cat >"$fake_bin/python3" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
if [[ "${1:-}" == "-" && -n "${REMOTE_STACK_ROOT:-}" ]]; then
  source_file=$(mktemp "${TMPDIR:-/tmp}/oasis7-observer-stage-source.XXXXXX")
  transformed_file=$(mktemp "${TMPDIR:-/tmp}/oasis7-observer-stage-transformed.XXXXXX")
  trap 'rm -f "$source_file" "$transformed_file"' EXIT
  cat >"$source_file"
  "$OASIS7_TEST_REAL_PYTHON3" - "$source_file" "$transformed_file" <<'PY'
import pathlib
import sys

source = pathlib.Path(sys.argv[1]).read_text(encoding="utf-8")
needle = '''        copy_file(
            os.path.join(execution_world_dir, "journal.json"),
            os.path.join(execution_world_stage, "journal.json"),
        )
'''
mutation = '''        # Deterministic test hook: source advances after snapshot capture.
        with open(os.path.join(execution_records_dir, "latest.json"), "w", encoding="utf-8") as fh:
            json.dump({"height": 8435, "execution_state_root": "state-h8435"}, fh)
        with open(os.path.join(replication_root, "node_pos_state.json"), "w", encoding="utf-8") as fh:
            json.dump({"committed_height": 8435, "execution_state_root": "state-h8435"}, fh)
        with open(bridge_state_path, "w", encoding="utf-8") as fh:
            json.dump({"height": 8435, "execution_state_root": "state-h8435"}, fh)
        with open(os.path.join(storage_root, "blobs", "seed.blob"), "w", encoding="utf-8") as fh:
            fh.write("seed-h8435\\n")
'''
if source.count(needle) != 1:
    raise SystemExit("test hook could not find unique post-snapshot staging point")
pathlib.Path(sys.argv[2]).write_text(source.replace(needle, mutation + needle), encoding="utf-8")
PY
  exec "$OASIS7_TEST_REAL_PYTHON3" "$transformed_file"
fi
exec "$OASIS7_TEST_REAL_PYTHON3" "$@"
EOF
  chmod +x "$fake_bin/sshpass" "$fake_bin/ssh" "$fake_bin/scp" "$fake_bin/python3"

  if PATH="$fake_bin:$PATH" \
    OASIS7_TEST_REAL_PYTHON3="$real_python3" \
    SSHPASS=fixture-password \
    ./scripts/p2p-public-testnet-local-observer-sync.sh seed-from-remote \
      --local-env "$tmp_dir/local.env" \
      --remote-host fixture@remote \
      --remote-env "$tmp_dir/remote.env" \
      --backup-dir "$tmp_dir/backup" \
      >"$tmp_dir/seed.stdout" 2>"$tmp_dir/seed.stderr"; then
    jq -e '.checkpoint_height == 8399' "$local_stack/world/snapshot.json" >/dev/null
    jq -e '.height == 8435' "$local_stack/execution-records/latest.json" >/dev/null
    echo "expected seed-from-remote to reject state_sync_checkpoint_drift after source advances between persistence surfaces" >&2
    exit 1
  fi

  grep -q 'state_sync_checkpoint_drift' "$tmp_dir/seed.stderr"
  cmp -s "$tmp_dir/local-world-before.json" "$local_stack/world/snapshot.json"
  cmp -s "$tmp_dir/local-record-before.json" "$local_stack/execution-records/latest.json"
  test ! -e "$tmp_dir/backup"
  echo "ok: observer seed rejects cross-surface checkpoint drift"
  exit 0
fi

if [[ "$test_case" == "triad_rollout_requires_validator_truth" ]]; then
  exec bash "$repo_root/scripts/tests/p2p-public-testnet-observer-triad-rollout.test.sh"
fi

if [[ "$test_case" == "reset_owned_restore_retry_path_shim" ]]; then
  stable_python3=$(python3 -c 'import os, sys; print(os.path.realpath(sys.executable))')
  shim_bin="$tmp_dir/path-sensitive-shim-bin"
  mkdir -p "$shim_bin"
  cat >"$shim_bin/python3" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail

if [[ -n "${OASIS7_REAL_PYTHON3:-}" ]]; then
  exec python3 "$@"
fi
exec "${OASIS7_TEST_STABLE_PYTHON3:?}" "$@"
EOF
  chmod +x "$shim_bin/python3"

  "$stable_python3" - "$repo_root/scripts/tests/p2p-public-testnet-local-observer-sync.test.sh" "$shim_bin" "$stable_python3" <<'PY'
import os
import signal
import subprocess
import sys

script_path, shim_bin, stable_python3 = sys.argv[1:4]
env = os.environ.copy()
env["PATH"] = os.pathsep.join((shim_bin, env["PATH"]))
env["OASIS7_OBSERVER_SYNC_TEST_CASE"] = "reset_owned_restore_retry"
env["OASIS7_TEST_STABLE_PYTHON3"] = stable_python3
process = subprocess.Popen(
    ["bash", script_path],
    env=env,
    stdout=subprocess.PIPE,
    stderr=subprocess.PIPE,
    text=True,
    start_new_session=True,
)
try:
    stdout, stderr = process.communicate(timeout=30)
except subprocess.TimeoutExpired:
    os.killpg(process.pid, signal.SIGKILL)
    stdout, stderr = process.communicate()
    sys.stdout.write(stdout)
    sys.stderr.write(stderr)
    raise SystemExit(
        "path-sensitive python3 shim case did not complete within 30 seconds; "
        "possible restore wrapper recursion/hang"
    )
if process.returncode != 0:
    sys.stdout.write(stdout)
    sys.stderr.write(stderr)
    raise SystemExit(
        f"path-sensitive python3 shim restore regression failed with exit {process.returncode}"
    )
PY
  echo "ok: observer reset case $test_case"
  exit 0
fi

local_stack="$tmp_dir/local-stack"
manifest_path="$local_stack/manifest.json"
bundle_path="$local_stack/governed-bundle.json"
mkdir -p "$local_stack"

if [[ "$test_case" == "legacy_manifest" \
  || "$test_case" == "completed_backup_reuse_fails_closed" ]]; then
  cat >"$tmp_dir/local.env" <<EOF
STACK_ROOT=$local_stack
NODE_ID=triad-testnet-local
EXECUTION_WORLD_DIR=\$STACK_ROOT/world
EXECUTION_RECORDS_DIR=\$STACK_ROOT/execution-records
STORAGE_ROOT=\$STACK_ROOT/store
RUNTIME_ROOT=\$STACK_ROOT/runtime-root
REPLICATION_ROOT=\$STACK_ROOT/replication-root
NETWORK_TIER_MANIFEST_PATH=$manifest_path
EOF
  cat >"$manifest_path" <<'EOF'
{
  "network_id": "public_testnet",
  "runtime_refs": {
    "release_candidate_bundle_ref": "legacy-bundle.json"
  }
}
EOF
  mkdir -p "$local_stack/world" "$local_stack/execution-records" "$local_stack/store"
  printf '{"height":1233}\n' >"$local_stack/world/snapshot.json"
  ./scripts/p2p-public-testnet-local-observer-sync.sh reset-state \
    --local-env "$tmp_dir/local.env" \
    --backup-dir "$tmp_dir/reset-backup"
  test -f "$tmp_dir/reset-backup/execution-world/snapshot.json"
  test ! -e "$local_stack/world"

  if [[ "$test_case" == "completed_backup_reuse_fails_closed" ]]; then
    mkdir -p "$local_stack/world"
    printf 'new live state\n' >"$local_stack/world/new-live-marker"
    reuse_stderr="$tmp_dir/reuse.stderr"
    reuse_failed=0
    if ./scripts/p2p-public-testnet-local-observer-sync.sh reset-state \
      --local-env "$tmp_dir/local.env" \
      --backup-dir "$tmp_dir/reset-backup" \
      >"$tmp_dir/reuse.stdout" 2>"$reuse_stderr"; then
      echo "expected completed backup reuse to fail closed" >&2
      reuse_failed=1
    fi
    if [[ ! -f "$local_stack/world/new-live-marker" ]]; then
      echo "completed backup reuse deleted newly created live state" >&2
      reuse_failed=1
    fi
    if [[ ! -f "$tmp_dir/reset-backup/execution-world/snapshot.json" ]]; then
      echo "completed backup reuse damaged the original backup" >&2
      reuse_failed=1
    fi
    if [[ "$reuse_failed" -ne 0 ]]; then
      exit 1
    fi
    grep -q 'refusing to overwrite existing backup' "$reuse_stderr"
  fi

  echo "ok: observer reset case $test_case"
  exit 0
fi

if [[ "$test_case" == "canonical_layout" \
  || "$test_case" == "governance_refs_localized" \
  || "$test_case" == "governance_missing_source_no_mutation" \
  || "$test_case" == "governance_basename_collision_no_mutation" \
  || "$test_case" == "runtime_ref_escape_no_mutation" ]]; then
  sidecar_ref="generated-world/generated-scenario-world"
  provenance_ref="generated-world/world-generation-provenance.json"
else
  sidecar_ref="world/generated-scenario-world"
  provenance_ref="world/world-generation-provenance.json"
fi
sidecar_path="$local_stack/$sidecar_ref"
provenance_path="$local_stack/$provenance_ref"

cat >"$tmp_dir/local.env" <<EOF
HOST_LABEL=local-a
SERVICE_NAME=triad-testnet-local
STACK_ROOT=$local_stack
NODE_ID=triad-testnet-local
WORLD_ID=oasis7-public-testnet-governed-20260606
NODE_ROLE=observer
STATUS_BIND=127.0.0.1:19082
NODE_GOSSIP_BIND=0.0.0.0:19385
NODE_AUTO_ATTEST_FLAG=--node-no-auto-attest-all
CONFIG_PATH=\$STACK_ROOT/config.toml
EXECUTION_WORLD_DIR=\$STACK_ROOT/world
EXECUTION_RECORDS_DIR=\$STACK_ROOT/execution-records
STORAGE_ROOT=\$STACK_ROOT/store
RUNTIME_ROOT=\$STACK_ROOT/runtime-root
REPLICATION_ROOT=\$STACK_ROOT/replication-root
REPLICATION_NETWORK_LISTEN_ADDRS_CSV=/ip4/0.0.0.0/tcp/19375
TRAFFIC_PROFILE=triad_low_traffic
TRAFFIC_MONITOR_ENABLE=0
TRAFFIC_MONITOR_INTERVAL_SECS=30
TRAFFIC_MONITOR_WINDOW_MINUTES=10
TRAFFIC_MONITOR_TOP_N=5
TRAFFIC_MONITOR_OUTPUT_DIR=\$STACK_ROOT/output/traffic-monitor
P2P_NODE_ROLE=observer_light
NETWORK_TIER_MANIFEST_PATH=$manifest_path
EOF

cat >"$tmp_dir/sequencer.env" <<EOF
WORLD_ID=oasis7-public-testnet-governed-20260606
NODE_ROLE=sequencer
STORAGE_PROFILE=dev_local
NODE_GOSSIP_PEERS_CSV=39.104.205.67:6732
REPLICATION_NETWORK_BOOTSTRAP_PEERS_CSV=/ip4/39.104.204.172/tcp/6831/p2p/12D3KooWMyPapumCaTABq27umWdHqXDr8AoTse21eMVnXeJEsbNp
REPLICATION_FETCH_REQUESTERS_CSV=aa,bb
POS_SLOT_CLOCK_GENESIS_UNIX_MS=1779068751846
POS_ADAPTIVE_TICK_SCHEDULER=0
NODE_TICK_MS=200
POS_SLOT_DURATION_MS=${POS_SLOT_DURATION_MS}
POS_TICKS_PER_SLOT=${POS_TICKS_PER_SLOT}
POS_PROPOSAL_TICK_PHASE=${POS_PROPOSAL_TICK_PHASE}
POS_MAX_PAST_SLOT_LAG=${POS_MAX_PAST_SLOT_LAG}
REWARD_RUNTIME_ENABLE=1
REWARD_RUNTIME_EPOCH_DURATION_SECS=60
REWARD_POINTS_PER_CREDIT=100
REWARD_RUNTIME_AUTO_REDEEM=0
NODE_VALIDATORS_CSV=triad-testnet-sequencer:100,triad-testnet-storage:50
NODE_VALIDATOR_SIGNERS_CSV=triad-testnet-sequencer:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa,triad-testnet-storage:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb
EOF

cat >"$tmp_dir/storage.env" <<EOF
WORLD_ID=oasis7-public-testnet-governed-20260606
NODE_ROLE=storage
STORAGE_PROFILE=dev_local
NODE_GOSSIP_PEERS_CSV=39.104.204.172:6731
REPLICATION_NETWORK_BOOTSTRAP_PEERS_CSV=/ip4/39.104.205.67/tcp/6832/p2p/12D3KooWAuNCCEDu7CdUUDwALuAhuLekZHgVWxAYp4Ag5ti79fJj
REPLICATION_FETCH_REQUESTERS_CSV=bb,cc
POS_SLOT_CLOCK_GENESIS_UNIX_MS=1779068751846
POS_ADAPTIVE_TICK_SCHEDULER=0
NODE_TICK_MS=200
POS_SLOT_DURATION_MS=${POS_SLOT_DURATION_MS}
POS_TICKS_PER_SLOT=${POS_TICKS_PER_SLOT}
POS_PROPOSAL_TICK_PHASE=${POS_PROPOSAL_TICK_PHASE}
POS_MAX_PAST_SLOT_LAG=${POS_MAX_PAST_SLOT_LAG}
REWARD_RUNTIME_ENABLE=1
REWARD_RUNTIME_EPOCH_DURATION_SECS=60
REWARD_POINTS_PER_CREDIT=100
REWARD_RUNTIME_AUTO_REDEEM=0
NODE_VALIDATORS_CSV=triad-testnet-sequencer:100,triad-testnet-storage:50
NODE_VALIDATOR_SIGNERS_CSV=triad-testnet-sequencer:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa,triad-testnet-storage:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb
EOF

authority_registry_path="$local_stack/config/genesis-validator-registry.json"
mkdir -p "$local_stack/config"
python3 - "$authority_registry_path" <<'PY'
import json
import pathlib
import sys

registry_path = pathlib.Path(sys.argv[1])
validators = [
    {
        "node_id": "triad-testnet-sequencer",
        "scheme": "ed25519",
        "finality_signer_public_key": "a" * 64,
        "stake": 100,
    },
    {
        "node_id": "triad-testnet-storage",
        "scheme": "ed25519",
        "finality_signer_public_key": "b" * 64,
        "stake": 50,
    },
]
registry_path.write_text(
    json.dumps(
        {
            "slot_id": "governance.finality.v1",
            "threshold": 2,
            "threshold_bps": 0,
            "validators": validators,
        },
        ensure_ascii=True,
        indent=2,
        sort_keys=True,
    )
    + "\n",
    encoding="utf-8",
)
PY
authority_registry_sha=$(shasum -a 256 "$authority_registry_path" | awk '{print $1}')
authority_registry_semantic_sha=$(python3 - "$authority_registry_path" <<'PY'
import hashlib
import json
import pathlib
import sys

registry = json.loads(pathlib.Path(sys.argv[1]).read_text(encoding="utf-8"))
canonical = {
    "signer_bindings": {
        f"governance.finality.v1.{item['node_id']}": str(item["finality_signer_public_key"]).lower()
        for item in registry["validators"]
    },
    "slot_id": registry["slot_id"],
    "threshold": registry["threshold"],
    "threshold_bps": registry["threshold_bps"],
    "validator_stakes": {
        f"governance.finality.v1.{item['node_id']}": item["stake"]
        for item in registry["validators"]
    },
}
print(hashlib.sha256(json.dumps(canonical, sort_keys=True, separators=(",", ":")).encode()).hexdigest())
PY
)

cat >"$manifest_path" <<EOF
{
  "schema_version": "oasis7.network_tier_manifest.v1",
  "tier": "public_testnet",
  "network_id": "oasis7-public-testnet-governed-20260606",
  "chain_id": "oasis7-public-testnet-governed-20260606",
  "validator_policy": {
    "target_validator_count": 2,
    "allow_observer_nodes": true
  },
  "deployment_validator_registry": {
    "ref": "config/genesis-validator-registry.json",
    "sha256": "$authority_registry_sha",
    "semantic_sha256": "$authority_registry_semantic_sha"
  },
  "runtime_refs": {
    "release_candidate_bundle_ref": "governed-bundle.json",
    "generated_world_sidecar_ref": "$sidecar_ref",
    "world_generation_provenance_ref": "$provenance_ref"
  }
}
EOF

cat >"$bundle_path" <<EOF
{
  "generated_world_sidecar": {
    "kind": "directory",
    "ref": "$sidecar_ref",
    "resolved_path": "$sidecar_path"
  },
  "world_generation_provenance": {
    "kind": "file",
    "ref": "$provenance_ref",
    "resolved_path": "$provenance_path"
  }
}
EOF

rendered_env="$tmp_dir/rendered.env"
./scripts/p2p-public-testnet-local-observer-sync.sh render \
  --local-env "$tmp_dir/local.env" \
  --sequencer-env "$tmp_dir/sequencer.env" \
  --storage-env "$tmp_dir/storage.env" \
  --manifest-path "$manifest_path" \
  --out "$rendered_env"

grep -q '^WORLD_ID=oasis7-public-testnet-governed-20260606$' "$rendered_env"
grep -q '^NODE_ROLE=observer$' "$rendered_env"
grep -Eq '^RUNTIME_ROOT=.*/runtime-root$' "$rendered_env"
grep -Eq '^REPLICATION_ROOT=.*/replication-root$' "$rendered_env"
grep -q '^NODE_GOSSIP_PEERS_CSV=39.104.204.172:6731,39.104.205.67:6732$' "$rendered_env"
grep -q '^REPLICATION_NETWORK_BOOTSTRAP_PEERS_CSV=/ip4/39.104.205.67/tcp/6832/p2p/12D3KooWAuNCCEDu7CdUUDwALuAhuLekZHgVWxAYp4Ag5ti79fJj,/ip4/39.104.204.172/tcp/6831/p2p/12D3KooWMyPapumCaTABq27umWdHqXDr8AoTse21eMVnXeJEsbNp$' "$rendered_env"
grep -q '^REPLICATION_FETCH_REQUESTERS_CSV=bb,cc,aa$' "$rendered_env"
# Existing deployed env files use the old spelling; render canonical output.
sed 's/REPLICATION_FETCH_REQUESTERS_CSV=/REPLICATION_REMOTE_WRITERS_CSV=/' "$tmp_dir/storage.env" >"$tmp_dir/old-storage.env"
./scripts/p2p-public-testnet-local-observer-sync.sh render \
  --local-env "$tmp_dir/local.env" --sequencer-env "$tmp_dir/sequencer.env" \
  --storage-env "$tmp_dir/old-storage.env" --manifest-path "$manifest_path" \
  --out "$tmp_dir/legacy-rendered.env" 2>"$tmp_dir/requester-warning"
grep -q '^REPLICATION_FETCH_REQUESTERS_CSV=bb,cc,aa$' "$tmp_dir/legacy-rendered.env"
grep -q 'deprecated REPLICATION_REMOTE_WRITERS_CSV' "$tmp_dir/requester-warning"
printf 'REPLICATION_FETCH_REQUESTERS_CSV=dd\n' >>"$tmp_dir/old-storage.env"
if ./scripts/p2p-public-testnet-local-observer-sync.sh render \
  --local-env "$tmp_dir/local.env" --sequencer-env "$tmp_dir/sequencer.env" \
  --storage-env "$tmp_dir/old-storage.env" --manifest-path "$manifest_path" \
  --out "$tmp_dir/conflict-rendered.env" >"$tmp_dir/requester-conflict" 2>&1; then
  echo "observer sync must reject conflicting requester names" >&2
  exit 1
fi
grep -q 'conflicting replication fetch requester names' "$tmp_dir/requester-conflict"

grep -q "^GENESIS_VALIDATOR_REGISTRY_PATH=$authority_registry_path$" "$rendered_env"
grep -q "^GENESIS_VALIDATOR_REGISTRY_SHA256=$authority_registry_sha$" "$rendered_env"
grep -q "^GENESIS_VALIDATOR_REGISTRY_SEMANTIC_SHA256=$authority_registry_semantic_sha$" "$rendered_env"
if grep -q '^DEPLOYMENT_INVENTORY_PATH=' "$rendered_env"; then
  echo "registry-only observer render must not emit deployment inventory" >&2
  exit 1
fi

apply_backup="$tmp_dir/apply-backup"
expected_registry_path="$tmp_dir/expected-registry.json"
cp "$authority_registry_path" "$expected_registry_path"
./scripts/p2p-public-testnet-local-observer-sync.sh apply \
  --local-env "$tmp_dir/local.env" \
  --sequencer-env "$tmp_dir/sequencer.env" \
  --storage-env "$tmp_dir/storage.env" \
  --manifest-path "$manifest_path" \
  --backup-dir "$apply_backup" >/dev/null
grep -q "^GENESIS_VALIDATOR_REGISTRY_PATH=$authority_registry_path$" "$tmp_dir/local.env"
if grep -q '^DEPLOYMENT_INVENTORY_PATH=' "$tmp_dir/local.env"; then
  echo "registry-only observer apply must not emit deployment inventory" >&2
  exit 1
fi
cmp -s "$expected_registry_path" "$authority_registry_path"
python3 - "$manifest_path" "$authority_registry_sha" "$authority_registry_semantic_sha" <<'PY'
import json
import pathlib
import sys

manifest = json.loads(pathlib.Path(sys.argv[1]).read_text(encoding="utf-8"))
assert manifest["deployment_validator_registry"] == {
    "ref": "config/genesis-validator-registry.json",
    "sha256": sys.argv[2],
    "semantic_sha256": sys.argv[3],
}
PY

sync_help="$tmp_dir/observer-sync-help.txt"
./scripts/p2p-public-testnet-local-observer-sync.sh render --help >"$sync_help"
grep -q 'signed replication checkpoint sync' "$sync_help"
for removed_raw_seed_helper in \
  stage_remote_seed_tree \
  sshpass_scp_from_remote \
  stream_remote_tar_contents_to_local; do
  if grep -Eq "^${removed_raw_seed_helper}\\(\\)" scripts/p2p-public-testnet-local-observer-sync.sh; then
    echo "unsafe raw remote-seed helper remains enabled: $removed_raw_seed_helper" >&2
    exit 1
  fi
done
grep -q 'generated_world_sidecar_ref' scripts/p2p-public-testnet-local-observer-sync.sh
grep -q 'world_generation_provenance_ref' scripts/p2p-public-testnet-local-observer-sync.sh
grep -q 'def confined_manifest_target_ref(raw_ref, key):' scripts/p2p-public-testnet-local-observer-sync.sh
grep -q 'manifest runtime ref escapes localization root for {key}: {raw_ref}' scripts/p2p-public-testnet-local-observer-sync.sh
grep -q 'generated_runtime_ref_preflight\[key\] = (source, target_ref, target)' scripts/p2p-public-testnet-local-observer-sync.sh
grep -q 'ref source and localized target must differ' scripts/p2p-public-testnet-local-observer-sync.sh
grep -q 'bundle\["generated_world_sidecar"\]\["resolved_path"\]' scripts/p2p-public-testnet-local-observer-sync.sh

mkdir -p \
  "$local_stack/world" \
  "$sidecar_path" \
  "$local_stack/world-simulator-mirror" \
  "$local_stack/execution-records" \
  "$local_stack/store/blobs" \
  "$local_stack/runtime-root" \
  "$local_stack/replication-root"
printf '{"height":1233}\n' >"$local_stack/world/snapshot.json"
printf '{"generated":"snapshot"}\n' >"$sidecar_path/snapshot.json"
printf '{"generated":"journal"}\n' >"$sidecar_path/journal.json"
printf '{"generated":"complete-tree-member"}\n' >"$sidecar_path/bootstrap-metadata.json"
printf '{"scenario_id":"asteroid_fragment_bootstrap"}\n' >"$provenance_path"
cp "$sidecar_path/snapshot.json" "$tmp_dir/expected-generated-snapshot.json"
cp "$sidecar_path/journal.json" "$tmp_dir/expected-generated-journal.json"
cp "$sidecar_path/bootstrap-metadata.json" "$tmp_dir/expected-bootstrap-metadata.json"
cp "$provenance_path" "$tmp_dir/expected-world-generation-provenance.json"
printf '{"mirror":"old"}\n' >"$local_stack/world-simulator-mirror/snapshot.json"
printf '{"height":1233}\n' >"$local_stack/execution-records/latest.json"
printf 'old blob\n' >"$local_stack/store/blobs/old"
printf '{"runtime":"old"}\n' >"$local_stack/runtime-root/reward-runtime-execution-bridge-state.json"
printf '{"committed_height":1233}\n' >"$local_stack/replication-root/node_pos_state.json"

python3 - "$bundle_path" "$sidecar_path" "$provenance_path" <<'PY'
import hashlib
import json
import pathlib
import sys

bundle_path, sidecar_path, provenance_path = map(pathlib.Path, sys.argv[1:4])

def file_sha256(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()

combined = hashlib.sha256()
file_count = 0
total_bytes = 0
for child in sorted(path for path in sidecar_path.rglob("*") if path.is_file()):
    relative = child.relative_to(sidecar_path).as_posix()
    digest = file_sha256(child)
    size = child.stat().st_size
    combined.update(relative.encode("utf-8"))
    combined.update(b"\0")
    combined.update(digest.encode("ascii"))
    combined.update(b"\0")
    combined.update(str(size).encode("ascii"))
    combined.update(b"\n")
    file_count += 1
    total_bytes += size

bundle = json.loads(bundle_path.read_text(encoding="utf-8"))
bundle["generated_world_sidecar"].update(
    {
        "sha256_tree": combined.hexdigest(),
        "file_count": file_count,
        "total_bytes": total_bytes,
    }
)
bundle["world_generation_provenance"].update(
    {
        "sha256": file_sha256(provenance_path),
        "size_bytes": provenance_path.stat().st_size,
    }
)
bundle_path.write_text(json.dumps(bundle, indent=2) + "\n", encoding="utf-8")
PY

if [[ "$test_case" == "governance_refs_localized" \
  || "$test_case" == "governance_missing_source_no_mutation" \
  || "$test_case" == "governance_basename_collision_no_mutation" \
  || "$test_case" == "runtime_ref_escape_no_mutation" ]]; then
  build_worktree="$tmp_dir/build-worktree"
  build_config="$build_worktree/config"
  build_evidence="$build_worktree/doc/testing/evidence"
  localized_config="$tmp_dir/localized-observer/config"
  mkdir -p "$build_config" "$build_evidence" "$localized_config"
  cp "$authority_registry_path" "$build_config/genesis-validator-registry.json"
  cp "$bundle_path" "$build_config/governed-bundle.json"
  mkdir -p "$build_config/$(dirname "$sidecar_ref")" "$build_config/$(dirname "$provenance_ref")"
  cp -R "$sidecar_path" "$build_config/$sidecar_ref"
  cp "$provenance_path" "$build_config/$provenance_ref"

  for evidence_name in \
    governance-public-signers.json \
    liveops-public-signers.json \
    signer-truth-binding.md \
    genesis-validator-registry.json \
    governed-bootstrap-topology.md; do
    printf 'governed evidence: %s\n' "$evidence_name" >"$build_evidence/$evidence_name"
  done

  cat >"$build_config/genesis.json" <<EOF
{
  "schema_version": "test",
  "governance_bootstrap_refs": {
    "governance_public_manifest_ref": "$build_evidence/governance-public-signers.json",
    "liveops_public_manifest_ref": "$build_evidence/liveops-public-signers.json",
    "binding_notes_ref": "$build_evidence/signer-truth-binding.md",
    "genesis_validator_registry_ref": "$build_evidence/genesis-validator-registry.json",
    "topology_ref": "$build_evidence/governed-bootstrap-topology.md"
  }
}
EOF
  cat >"$build_config/manifest.json" <<EOF
{
  "schema_version": "oasis7.network_tier_manifest.v1",
  "tier": "public_testnet",
  "network_id": "oasis7-public-testnet-governed-20260606",
  "chain_id": "oasis7-public-testnet-governed-20260606",
  "validator_policy": {
    "target_validator_count": 2,
    "allow_observer_nodes": true
  },
  "deployment_validator_registry": {
    "ref": "genesis-validator-registry.json",
    "sha256": "$authority_registry_sha",
    "semantic_sha256": "$authority_registry_semantic_sha"
  },
  "runtime_refs": {
    "release_candidate_bundle_ref": "governed-bundle.json",
    "genesis_ref": "genesis.json",
    "generated_world_sidecar_ref": "$sidecar_ref",
    "world_generation_provenance_ref": "$provenance_ref"
  }
}
EOF
  python3 - "$build_config/governed-bundle.json" "$sidecar_ref" "$provenance_ref" "$build_config" <<'PY'
import json
import pathlib
import sys

bundle_path, sidecar_ref, provenance_ref, build_config = sys.argv[1:]
bundle = json.loads(pathlib.Path(bundle_path).read_text(encoding="utf-8"))
bundle["generated_world_sidecar"].update(
    {"ref": sidecar_ref, "resolved_path": str(pathlib.Path(build_config, sidecar_ref))}
)
bundle["world_generation_provenance"].update(
    {"ref": provenance_ref, "resolved_path": str(pathlib.Path(build_config, provenance_ref))}
)
pathlib.Path(bundle_path).write_text(json.dumps(bundle, indent=2) + "\n", encoding="utf-8")
PY

  localized_manifest="$localized_config/manifest.json"
  if [[ "$test_case" == "governance_missing_source_no_mutation" ]]; then
    rm "$build_evidence/liveops-public-signers.json"
  elif [[ "$test_case" == "governance_basename_collision_no_mutation" ]]; then
    collision_source="$build_worktree/collision/governance-public-signers.json"
    mkdir -p "$(dirname "$collision_source")"
    printf 'different governed evidence\n' >"$collision_source"
    python3 - "$build_config/genesis.json" "$collision_source" <<'PY'
from pathlib import Path
import json
import sys

path = Path(sys.argv[1])
data = json.loads(path.read_text(encoding="utf-8"))
data["governance_bootstrap_refs"]["liveops_public_manifest_ref"] = sys.argv[2]
path.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
PY
  elif [[ "$test_case" == "runtime_ref_escape_no_mutation" ]]; then
    escaped_sidecar="$build_worktree/escaped-sidecar"
    escaped_provenance="$build_worktree/escaped-provenance.json"
    mkdir -p "$escaped_sidecar"
    printf '{"escaped":true}\n' >"$escaped_sidecar/snapshot.json"
    printf '{"escaped":true}\n' >"$escaped_provenance"
    python3 - "$build_config/manifest.json" <<'PY'
from pathlib import Path
import json
import sys

path = Path(sys.argv[1])
data = json.loads(path.read_text(encoding="utf-8"))
refs = data["runtime_refs"]
refs["generated_world_sidecar_ref"] = "../escaped-sidecar"
refs["world_generation_provenance_ref"] = "../escaped-provenance.json"
path.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
PY
  fi

  apply_localization() {
    ./scripts/p2p-public-testnet-local-observer-sync.sh apply \
      --local-env "$tmp_dir/local.env" \
      --sequencer-env "$tmp_dir/sequencer.env" \
      --storage-env "$tmp_dir/storage.env" \
      --manifest-path "$localized_manifest" \
      --manifest-source "$build_config/manifest.json" \
      --manifest-dest "$localized_manifest" \
      --start-script-dest "$tmp_dir/localized-observer/bin/start-node.sh" \
      --backup-dir "$tmp_dir/localization-backup" >/dev/null
  }

  if [[ "$test_case" == "governance_missing_source_no_mutation" \
    || "$test_case" == "governance_basename_collision_no_mutation" \
    || "$test_case" == "runtime_ref_escape_no_mutation" ]]; then
    registry_path="$local_stack/config/genesis-validator-registry.json"
    start_script_path="$tmp_dir/localized-observer/bin/start-node.sh"
    mkdir -p "$(dirname "$registry_path")" "$(dirname "$start_script_path")"
    printf 'original manifest\n' >"$localized_manifest"
    printf 'original registry\n' >"$registry_path"
    printf 'original start script\n' >"$start_script_path"
    local_env_sha=$(shasum -a 256 "$tmp_dir/local.env" | awk '{print $1}')
    manifest_sha=$(shasum -a 256 "$localized_manifest" | awk '{print $1}')
    registry_sha=$(shasum -a 256 "$registry_path" | awk '{print $1}')
    start_script_sha=$(shasum -a 256 "$start_script_path" | awk '{print $1}')

    if apply_localization >"$tmp_dir/preflight.stdout" 2>"$tmp_dir/preflight.stderr"; then
      echo "expected observer runtime-ref confinement preflight failure before mutation" >&2
      exit 1
    fi
    if [[ "$test_case" == "governance_missing_source_no_mutation" ]]; then
      grep -q 'missing genesis governance ref source' "$tmp_dir/preflight.stderr"
    elif [[ "$test_case" == "governance_basename_collision_no_mutation" ]]; then
      grep -q 'genesis governance refs collide at localized target' "$tmp_dir/preflight.stderr"
    else
      grep -q 'manifest runtime ref escapes localization root' "$tmp_dir/preflight.stderr"
    fi
    mutation_detected=0
    if [[ "$(shasum -a 256 "$tmp_dir/local.env" | awk '{print $1}')" != "$local_env_sha" ]]; then
      echo "observer preflight failure mutated node.env" >&2
      mutation_detected=1
    fi
    if [[ "$(shasum -a 256 "$localized_manifest" | awk '{print $1}')" != "$manifest_sha" ]]; then
      echo "observer preflight failure mutated manifest config" >&2
      mutation_detected=1
    fi
    if [[ "$(shasum -a 256 "$registry_path" | awk '{print $1}')" != "$registry_sha" ]]; then
      echo "observer preflight failure mutated genesis validator registry" >&2
      mutation_detected=1
    fi
    if [[ "$(shasum -a 256 "$start_script_path" | awk '{print $1}')" != "$start_script_sha" ]]; then
      echo "observer preflight failure mutated start script" >&2
      mutation_detected=1
    fi
    if [[ -e "$tmp_dir/localization-backup" ]]; then
      echo "observer preflight failure created backup/mutation staging" >&2
      mutation_detected=1
    fi
    if [[ -e "$localized_config/doc/testing/evidence" ]]; then
      echo "observer preflight failure partially copied governed evidence" >&2
      mutation_detected=1
    fi
    if [[ -e "$tmp_dir/localized-observer/escaped-sidecar" \
      || -e "$tmp_dir/localized-observer/escaped-provenance.json" ]]; then
      echo "observer runtime-ref preflight failure wrote outside manifest_dir" >&2
      mutation_detected=1
    fi
    if [[ "$mutation_detected" -ne 0 ]]; then
      exit 1
    fi
    echo "ok: observer sync $test_case rejects before mutation"
    exit 0
  fi

  apply_localization
  localized_genesis="$localized_config/genesis.json"
  localized_registry="$localized_config/genesis-validator-registry.json"
  cmp -s "$authority_registry_path" "$localized_registry"
  python3 - "$localized_config/manifest.json" "$authority_registry_sha" "$authority_registry_semantic_sha" <<'PY'
import json
import pathlib
import sys

manifest = json.loads(pathlib.Path(sys.argv[1]).read_text(encoding="utf-8"))
assert manifest["deployment_validator_registry"] == {
    "ref": "config/genesis-validator-registry.json",
    "sha256": sys.argv[2],
    "semantic_sha256": sys.argv[3],
}
PY
  first_sha=$(shasum -a 256 "$localized_genesis" | awk '{print $1}')
  apply_localization
  test "$(shasum -a 256 "$localized_genesis" | awk '{print $1}')" = "$first_sha"

  python3 - "$localized_genesis" "$localized_config" "$build_worktree" <<'PY'
from pathlib import Path
import json
import sys

genesis_path = Path(sys.argv[1])
config_dir = Path(sys.argv[2])
build_worktree = sys.argv[3]
genesis = json.loads(genesis_path.read_text(encoding="utf-8"))
refs = genesis["governance_bootstrap_refs"]
expected_names = {
    "governance_public_manifest_ref": "governance-public-signers.json",
    "liveops_public_manifest_ref": "liveops-public-signers.json",
    "binding_notes_ref": "signer-truth-binding.md",
    "genesis_validator_registry_ref": "genesis-validator-registry.json",
    "topology_ref": "governed-bootstrap-topology.md",
}
assert set(refs) == set(expected_names), f"unexpected governed ref keys: {sorted(refs)}"
for key, name in expected_names.items():
    expected = config_dir / "doc" / "testing" / "evidence" / name
    assert refs[key] == str(expected), f"{key} was not localized: {refs[key]!r}"
    assert expected.is_file(), f"localized governed evidence missing: {expected}"
assert build_worktree not in genesis_path.read_text(encoding="utf-8"), (
    "build-worktree absolute governance ref survived observer sync"
)
assert not genesis_path.read_bytes().startswith(b"\xef\xbb\xbf"), (
    "localized observer genesis must be UTF-8 without BOM"
)
PY
  echo "ok: observer sync localizes governed bootstrap refs idempotently"
  exit 0
fi

if [[ "$test_case" == "corrupt_file_metadata" \
  || "$test_case" == "corrupt_tree_metadata" \
  || "$test_case" == "corrupt_tree_file_count" \
  || "$test_case" == "corrupt_tree_total_bytes" ]]; then
  original_sha256_tree=$(jq -r '.generated_world_sidecar.sha256_tree' "$bundle_path")
  if [[ "$test_case" == "corrupt_file_metadata" ]]; then
    jq '.world_generation_provenance.sha256 = ("0" * 64)' "$bundle_path" >"$bundle_path.tmp"
    expected_failure='world_generation_provenance sha256 drift'
  elif [[ "$test_case" == "corrupt_tree_metadata" ]]; then
    jq '.generated_world_sidecar.sha256_tree = ("0" * 64)' "$bundle_path" >"$bundle_path.tmp"
    expected_failure='generated_world_sidecar sha256_tree drift'
  elif [[ "$test_case" == "corrupt_tree_file_count" ]]; then
    jq '.generated_world_sidecar.file_count += 1' "$bundle_path" >"$bundle_path.tmp"
    expected_failure='generated_world_sidecar file_count drift'
  else
    jq '.generated_world_sidecar.total_bytes += 1' "$bundle_path" >"$bundle_path.tmp"
    expected_failure='generated_world_sidecar total_bytes drift'
  fi
  mv "$bundle_path.tmp" "$bundle_path"
  if [[ "$test_case" == "corrupt_tree_file_count" \
    || "$test_case" == "corrupt_tree_total_bytes" ]]; then
    jq -e \
      --arg expected "$original_sha256_tree" \
      '.generated_world_sidecar.sha256_tree == $expected' \
      "$bundle_path" >/dev/null
  fi
  reset_stderr="$tmp_dir/reset.stderr"
  if ./scripts/p2p-public-testnet-local-observer-sync.sh reset-state \
    --local-env "$tmp_dir/local.env" \
    --backup-dir "$tmp_dir/reset-backup" \
    >"$tmp_dir/reset.stdout" 2>"$reset_stderr"; then
    echo "expected corrupt governed artifact metadata to reject reset" >&2
    exit 1
  fi
  grep -q "$expected_failure" "$reset_stderr"
  test -f "$local_stack/world/snapshot.json"
  test ! -e "$tmp_dir/reset-backup/execution-world"
  echo "ok: observer reset case $test_case"
  exit 0
fi

jq -e \
  --arg sidecar "$sidecar_path" \
  --arg provenance "$provenance_path" \
  '.generated_world_sidecar.resolved_path == $sidecar
    and .world_generation_provenance.resolved_path == $provenance' \
  "$bundle_path" >/dev/null
test -f "$sidecar_path/snapshot.json"
test -f "$sidecar_path/journal.json"
test -f "$provenance_path"

reset_backup="$tmp_dir/reset-backup"

if [[ "$test_case" == "reset_owned_restore_retry" ]]; then
  real_python3=$(python3 -c 'import os, sys; print(os.path.realpath(sys.executable))')
  fake_bin="$tmp_dir/fake-bin"
  restore_failure_marker="$tmp_dir/restore-copy-failed-once"
  mkdir -p "$fake_bin"
  cat >"$fake_bin/python3" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail

if [[ "${OASIS7_TEST_FAIL_RESTORE_COPY_ONCE:-0}" == "1" \
  && "${1:-}" == "-" \
  && "${2:-}" == "restore" \
  && ! -e "${OASIS7_TEST_RESTORE_FAILURE_MARKER:?}" ]]; then
  touch "$OASIS7_TEST_RESTORE_FAILURE_MARKER"
  exec "${OASIS7_REAL_PYTHON3:?}" -c '
import shutil
import sys

source = sys.stdin.read()
original_copy2 = shutil.copy2
copy_count = 0

def fail_second_copy(src, dst, *args, **kwargs):
    global copy_count
    copy_count += 1
    if copy_count == 2:
        raise OSError("forced governed bootstrap restore copy failure")
    return original_copy2(src, dst, *args, **kwargs)

shutil.copy2 = fail_second_copy
sys.argv = sys.argv[1:]
exec(compile(source, "<observer-sync-restore>", "exec"))
' "$@"
fi

exec "${OASIS7_REAL_PYTHON3:?}" "$@"
EOF
  chmod +x "$fake_bin/python3"

  first_reset_stdout="$tmp_dir/first-reset.stdout"
  first_reset_stderr="$tmp_dir/first-reset.stderr"
  set +e
  PATH="$fake_bin:$PATH" \
    OASIS7_REAL_PYTHON3="$real_python3" \
    OASIS7_TEST_FAIL_RESTORE_COPY_ONCE=1 \
    OASIS7_TEST_RESTORE_FAILURE_MARKER="$restore_failure_marker" \
    ./scripts/p2p-public-testnet-local-observer-sync.sh reset-state \
      --local-env "$tmp_dir/local.env" \
      --backup-dir "$reset_backup" \
      >"$first_reset_stdout" 2>"$first_reset_stderr"
  first_reset_rc=$?
  set -e

  if [[ "$first_reset_rc" -eq 0 ]]; then
    echo "expected forced governed bootstrap restore copy failure" >&2
    exit 1
  fi
  if ! grep -q 'forced governed bootstrap restore copy failure' "$first_reset_stderr"; then
    echo "expected injected restore-copy failure signature" >&2
    cat "$first_reset_stderr" >&2
    exit 1
  fi
  test -f "$reset_backup/execution-world/generated-scenario-world/snapshot.json"
  test -f "$reset_backup/execution-world/generated-scenario-world/journal.json"
  test -f "$reset_backup/execution-world/world-generation-provenance.json"

  retry_contract_failed=0
  if [[ -e "$sidecar_path" || -e "$provenance_path" ]]; then
    echo "expected failed governed bootstrap restore to leave no partial live target" >&2
    retry_contract_failed=1
  fi

  retry_stdout="$tmp_dir/retry.stdout"
  retry_stderr="$tmp_dir/retry.stderr"
  set +e
  PATH="$fake_bin:$PATH" \
    OASIS7_REAL_PYTHON3="$real_python3" \
    OASIS7_TEST_FAIL_RESTORE_COPY_ONCE=1 \
    OASIS7_TEST_RESTORE_FAILURE_MARKER="$restore_failure_marker" \
    ./scripts/p2p-public-testnet-local-observer-sync.sh reset-state \
      --local-env "$tmp_dir/local.env" \
      --backup-dir "$reset_backup" \
      >"$retry_stdout" 2>"$retry_stderr"
  retry_rc=$?
  set -e
  if [[ "$retry_rc" -ne 0 ]]; then
    echo "expected same-command retry to restore from complete retained backup" >&2
    cat "$retry_stderr" >&2
    retry_contract_failed=1
  fi
  if [[ "$retry_contract_failed" -ne 0 ]]; then
    exit 1
  fi
else
  ./scripts/p2p-public-testnet-local-observer-sync.sh reset-state \
    --local-env "$tmp_dir/local.env" \
    --backup-dir "$reset_backup"
fi

if [[ "$test_case" == "canonical_layout" ]]; then
  test ! -e "$reset_backup/execution-world/generated-scenario-world"
  test ! -e "$reset_backup/execution-world/world-generation-provenance.json"
else
  test -f "$reset_backup/execution-world/generated-scenario-world/snapshot.json"
  test -f "$reset_backup/execution-world/generated-scenario-world/journal.json"
  test -f "$reset_backup/execution-world/world-generation-provenance.json"
fi

test -f "$reset_backup/execution-world/snapshot.json"
test -f "$reset_backup/execution-world-simulator-mirror/snapshot.json"
test -f "$reset_backup/execution-records/latest.json"
test -f "$reset_backup/storage/blobs/old"
test -f "$reset_backup/runtime-root/reward-runtime-execution-bridge-state.json"
test -f "$reset_backup/replication-root/node_pos_state.json"
test ! -e "$local_stack/world/snapshot.json"
test ! -e "$local_stack/world-simulator-mirror/snapshot.json"
test ! -e "$local_stack/execution-records/latest.json"
test ! -e "$local_stack/store/blobs/old"
test ! -e "$local_stack/runtime-root/reward-runtime-execution-bridge-state.json"
test ! -e "$local_stack/replication-root/node_pos_state.json"

if [[ ! -d "$sidecar_path" ]]; then
  echo "expected reset-state to restore governed generated_world_sidecar directory" >&2
  exit 1
fi
for required_sidecar_file in snapshot.json journal.json; do
  if [[ ! -f "$sidecar_path/$required_sidecar_file" ]]; then
    echo "expected reset-state to restore governed generated_world_sidecar/$required_sidecar_file" >&2
    exit 1
  fi
done
if [[ ! -f "$sidecar_path/bootstrap-metadata.json" ]]; then
  echo "expected reset-state to restore complete governed generated_world_sidecar tree" >&2
  exit 1
fi
if [[ ! -f "$provenance_path" ]]; then
  echo "expected reset-state to restore governed world_generation_provenance" >&2
  exit 1
fi
if [[ "$test_case" == "reset_owned_restore_retry" ]]; then
  cmp -s \
    "$reset_backup/execution-world/generated-scenario-world/snapshot.json" \
    "$sidecar_path/snapshot.json"
  cmp -s \
    "$reset_backup/execution-world/generated-scenario-world/journal.json" \
    "$sidecar_path/journal.json"
  cmp -s \
    "$reset_backup/execution-world/generated-scenario-world/bootstrap-metadata.json" \
    "$sidecar_path/bootstrap-metadata.json"
  cmp -s \
    "$reset_backup/execution-world/world-generation-provenance.json" \
    "$provenance_path"
else
  cmp -s "$tmp_dir/expected-generated-snapshot.json" "$sidecar_path/snapshot.json"
  cmp -s "$tmp_dir/expected-generated-journal.json" "$sidecar_path/journal.json"
  cmp -s "$tmp_dir/expected-bootstrap-metadata.json" "$sidecar_path/bootstrap-metadata.json"
  cmp -s "$tmp_dir/expected-world-generation-provenance.json" "$provenance_path"
fi
jq -e \
  --arg sidecar "$sidecar_path" \
  --arg provenance "$provenance_path" \
  '.generated_world_sidecar.resolved_path == $sidecar
    and .world_generation_provenance.resolved_path == $provenance' \
  "$bundle_path" >/dev/null

echo "ok: observer reset case $test_case"
