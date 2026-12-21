#!/usr/bin/env bash
# ci-driver-library: functions-v1
# Sourcing loads definitions only; execute this file to initialize and dispatch CI.

usage() {
  cat <<'USAGE'
Usage: ./scripts/ci-tests.sh [commit|required|full|full-standard|full-extended|full-core|full-support] [--repo-root PATH] [--group NAME] [--plan PATH] [--ordinary-partition NAME] [--support-plan-file PATH|--support-plan JSON|--support-profiles JSON] [--support-partition NAME] [--support-execution all|host|image|image-action-seed|image-rest] [--full-support-phase before-cross-uid|after-cross-uid] [--rust-baseline-phase checks]

  commit        Run explicit local diagnostics; the ordinary pre-commit hook remains a no-op.
  required      Run the explicit heavier required gate for local validation and PR gate.
  full          Run required checks plus all extended feature/integration tests.
  full-standard Run full checks excluding the independent formal-process suites.
  full-extended Run only extensions; hosted full must also run every required group and platform.
  full-core     Run doc/fmt plus the heaviest `oasis7 --tests` full-tier shard.
  full-support  Run the remaining support crates/viewer shard plus `oasis7 --lib --bins`.

Requires Python 3.11 or newer with the standard-library tomllib module.
The runner discovers a supported interpreter on PATH.

Default: none (explicit tier required)
USAGE
}

run() {
  if [[ "$1" == python3 ]]; then
    shift
    set -- "$ci_python" "$@"
  fi
  echo "+ $*"
  if [[ "${OASIS7_LOCAL_CHECK:-0}" == 1 ]]; then
    if [[ "${OASIS7_LOCAL_CHECK_COMMAND_RUNNER:-}" != /* \
      || ! -f "${OASIS7_LOCAL_CHECK_COMMAND_RUNNER:-}" \
      || "${OASIS7_LOCAL_CHECK_RUN_DIR:-}" != /* \
      || ! -d "${OASIS7_LOCAL_CHECK_RUN_DIR:-}" ]]; then
      echo 'local check requires an absolute command runner and report directory' >&2
      return 2
    fi
    "$ci_python" "$OASIS7_LOCAL_CHECK_COMMAND_RUNNER" -- "$@"
  else
    "$@"
  fi
}

# Observation only, enabled solely by the workspace-support job. Keep stdout
# evidence usable even when ENOSPC prevents writing an artifact. Never wrap the
# test dispatcher in an if/|| context: doing so disables its errexit behavior.
support_capacity_snapshot() {
  [[ "${OASIS7_SUPPORT_CAPACITY:-0}" == 1 ]] || return 0
  if timeout 25s "${ci_python:-python3}" - "$1" <<'PY_CAPACITY'
import datetime
import json
import os
from pathlib import Path
import subprocess
import sys
import time

checkpoint = sys.argv[1][:160]
started = time.monotonic()
deadline = started + 20
root = Path.cwd()
cargo = Path(os.environ.get('CARGO_HOME', str(Path.home() / '.cargo')))
rustup = Path(os.environ.get('RUSTUP_HOME', str(Path.home() / '.rustup')))
temporary = Path(os.environ.get('RUNNER_TEMP', '/tmp'))


def emit(kind, **fields):
    print('SUPPORT_CAPACITY ' + json.dumps(dict(
        version=1, checkpoint=checkpoint, kind=kind, **fields), sort_keys=True), flush=True)


def path_status(path):
    # Do not traverse a symlink in an allowlisted root or one of its ancestors.
    if any(part.is_symlink() for part in (path, *path.parents)):
        return 'symlink'
    return 'present' if path.is_dir() else 'missing'


is_profile_checkpoint = checkpoint.startswith(('profile-before:', 'profile-after:'))
scan_mode = os.environ.get('OASIS7_SUPPORT_CAPACITY_DIRECTORY_SCAN', 'auto')
try:
    low_water_bytes = int(os.environ.get('OASIS7_SUPPORT_CAPACITY_LOW_WATER_BYTES', str(4 * 1024 * 1024 * 1024)))
except ValueError:
    low_water_bytes = 4 * 1024 * 1024 * 1024
try:
    low_water_inodes = int(os.environ.get('OASIS7_SUPPORT_CAPACITY_LOW_WATER_INODES', '100000'))
except ValueError:
    low_water_inodes = 100000
low_water = False

emit('identity', utc=datetime.datetime.now(datetime.timezone.utc).isoformat(),
     metadata={name: os.environ.get(name, '')[:160] for name in (
         'GITHUB_RUN_ID', 'GITHUB_RUN_ATTEMPT', 'GITHUB_JOB', 'ImageOS', 'ImageVersion',
         'RUNNER_OS', 'RUNNER_ARCH', 'OASIS7_SUPPORT_SOURCE_SHA',
         'OASIS7_SUPPORT_TESTED_SHA', 'OASIS7_SUPPORT_POLICY_SHA',
         'OASIS7_SUPPORT_RANGE_BASE', 'OASIS7_SUPPORT_JOB_STATUS')},
     cache_family=(os.environ.get('OASIS7_SUPPORT_CAPACITY_CACHE_FAMILY')
                   or 'ci-shared-native-trusted-v4'),
     directory_semantics='independent overlapping observations; do not sum; hardlinks counted once per directory')
for label, path in [('workspace', root), ('runner-temp', temporary), ('tmp', Path('/tmp'))]:
    try:
        status = path_status(path)
        if status != 'present':
            emit('filesystem', label=label, status=status)
            continue
        usage = os.statvfs(path)
        available_bytes = usage.f_bavail * usage.f_frsize
        available_inodes = usage.f_favail
        if label in ('workspace', 'runner-temp') and (
            available_bytes < low_water_bytes
            or (usage.f_files > 0 and available_inodes < low_water_inodes)
        ):
            low_water = True
        emit('filesystem', label=label, status='ok', device=os.stat(path).st_dev,
             total_bytes=usage.f_blocks * usage.f_frsize,
             available_bytes=available_bytes,
             free_bytes=usage.f_bfree * usage.f_frsize,
             total_inodes=usage.f_files, free_inodes=usage.f_ffree,
             available_inodes=available_inodes)
    except OSError as error:
        emit('filesystem', label=label, status='error', error=type(error).__name__)
if not is_profile_checkpoint:
    directory_scan = 'boundary'
elif scan_mode == 'always':
    directory_scan = 'forced'
elif low_water:
    directory_scan = 'low-water'
else:
    directory_scan = 'skipped-healthy'
if directory_scan != 'skipped-healthy':
    paths = [(name, root / name) for name in (
        'target', 'target/debug', 'target/debug/deps', 'target/debug/build',
        'target/debug/incremental', 'target/release',
        'target/wasm32-unknown-unknown/debug', 'target/wasm32-unknown-unknown/release')]
    paths += [('cargo/' + name, cargo / name) for name in ('registry', 'git', 'bin')]
    paths += [('rustup/toolchains', rustup / 'toolchains'), ('runner-temp', temporary), ('tmp', Path('/tmp'))]
    for label, path in paths:
        values = {}
        try:
            status = path_status(path)
            if status == 'present':
                for field, options in [('allocated_bytes', ['--block-size=1']),
                                       ('apparent_bytes', ['--bytes']), ('inodes', ['--inodes'])]:
                    remaining = deadline - time.monotonic()
                    if remaining <= 0:
                        status = 'timeout'
                        break
                    # GNU du does not follow directory symlinks; -x stays on this
                    # filesystem. Only aggregate numbers leave this subprocess.
                    result = subprocess.run(['du', '-sx', *options, '--', str(path)],
                                            text=True, stdout=subprocess.PIPE,
                                            stderr=subprocess.DEVNULL, timeout=remaining)
                    if result.returncode:
                        status = 'error'
                        break
                    values[field] = int(result.stdout.split('\t', 1)[0])
                else:
                    status = 'ok'
            emit('directory', label=label, status=status, **values)
        except subprocess.TimeoutExpired:
            emit('directory', label=label, status='timeout', **values)
        except (OSError, ValueError) as error:
            emit('directory', label=label, status='error', error=type(error).__name__, **values)
emit('complete', elapsed_seconds=round(time.monotonic() - started, 3), directory_scan=directory_scan)
PY_CAPACITY
  then
    :
  else
    printf 'SUPPORT_CAPACITY_WARNING checkpoint=%s observer_status=%s\n' "$1" "$?"
  fi
  return 0
}

run_cargo() {
  if [[ "${OASIS7_LOCAL_CHECK:-0}" == 1 ]]; then
    case "${1:-}" in
      build|check|clippy|fetch|metadata|run|test|tree)
        local argument locked=0
        for argument in "${@:2}"; do
          [[ "$argument" != -- ]] || break
          if [[ "$argument" == --locked ]]; then locked=1; fi
        done
        if [[ "$locked" == 0 ]]; then set -- "$1" --locked "${@:2}"; fi
        ;;
    esac
  fi
  local command=(env -u RUSTC_WRAPPER cargo)
  if [[ "${CI_VERBOSE:-}" == "1" ]]; then command+=(--verbose); fi
  if [[ "${OASIS7_LOCAL_CHECK:-0}" != 1 && "$*" == "test -p oasis7_proto --locked --doc" ]]; then
    run_proto_frame_doc_command "${command[@]}" "$@"
  else
    run "${command[@]}" "$@"
  fi
}

# Validate actual hosted Cargo execution, not the profile dispatcher or its
# command-recording fixture. The local command runner owns local receipts.
run_proto_frame_doc_command() {
  local log
  log=$(mktemp)
  if ! (set -o pipefail; run "$@" 2>&1 | tee "$log"); then
    rm -f "$log"
    return 1
  fi
  if ! awk '
    /^running [0-9]+ tests?$/ { declared += $2 }
    /^test result:/ {
      if ($3 != "ok." || $6 != 0 || $8 != 0) bad = 1
      passed += $4
      summaries++
    }
    END { exit !(summaries > 0 && !bad && declared == 6 && passed == 6) }
  ' "$log"; then
    echo "Proto rustdoc: expected six executed passing cases" >&2
    rm -f "$log"
    return 1
  fi
  rm -f "$log"
}

run_cargo_clippy() {
  # The required (all) artifact consumer must not rewrite Cargo.lock
  # after the verified provider checkout was sealed. Limit the extra lock to
  # that job; preserve the pre-existing CLI shape for other CI groups and
  # trusted-baseline command-contract fixtures.
  if [[ "${OASIS7_LOCAL_CHECK:-0}" == 1 ||
        ( "${GITHUB_ACTIONS:-}" == true && "${GITHUB_JOB:-}" == "oasis7-required" &&
          "${ordinary_partition:-}" == all ) ]]; then
    local argument locked=0
    for argument in "$@"; do
      [[ "$argument" != -- ]] || break
      if [[ "$argument" == --locked ]]; then locked=1; fi
    done
    if [[ "$locked" == 0 ]]; then set -- --locked "$@"; fi
  fi
  local lint_flags=(
    -D warnings
    -D clippy::correctness
    -D clippy::suspicious
  )
  if [[ "${CI_VERBOSE:-}" == "1" ]]; then
    run env -u RUSTC_WRAPPER cargo clippy --verbose "$@" -- "${lint_flags[@]}"
  else
    run env -u RUSTC_WRAPPER cargo clippy "$@" -- "${lint_flags[@]}"
  fi
}




build_oasis7_viewer_binary() {
  local features="$1"
  local viewer_manifest viewer_binary
  viewer_manifest="$(mktemp)"
  if run_cargo build -p oasis7_chain_runtime --bin oasis7_local_server \
    --features "$features" --message-format=json > "$viewer_manifest"; then
    :
  else
    local status=$?
    rm -f "$viewer_manifest"
    return "$status"
  fi
  if viewer_binary="$("$ci_python" - "$viewer_manifest" <<'PY_VIEWER'
import json, pathlib, sys
artifacts = []
for line in pathlib.Path(sys.argv[1]).read_text().splitlines():
    if not line.startswith('{'):
        continue
    value = json.loads(line)
    if value.get('reason') == 'compiler-artifact' and value.get('target', {}).get('name') == 'oasis7_local_server' and value.get('executable'):
        artifacts.append(value['executable'])
assert len(artifacts) == 1, artifacts
assert pathlib.Path(artifacts[0]).is_file(), artifacts
print(artifacts[0])
PY_VIEWER
  )"; then
    :
  else
    local status=$?
    rm -f "$viewer_manifest"
    return "$status"
  fi
  rm -f "$viewer_manifest"
  printf '%s\n' "$viewer_binary"
}

run_oasis7_package_tests() {
  local features="$1" raw_packages package package_args=() scope_config="${driver_dir:-scripts}/ci-required-scope.json"
  local includes_runtime=0 cargo_jobs=()
  shift
  raw_packages="$("${ci_python:-python3}" - "$scope_config" <<'PY_PACKAGES'
import json, pathlib, sys
data = json.loads(pathlib.Path(sys.argv[1]).read_text(encoding='utf-8'))
packages = data.get('oasis7_required_packages')
if (not isinstance(packages, list) or not packages
        or any(not isinstance(pkg, str) or not pkg or any(ch.isspace() for ch in pkg) for pkg in packages)
        or len(packages) != len(set(packages))):
    raise SystemExit('invalid oasis7_required_packages in ' + sys.argv[1])
for pkg in packages:
    print(pkg)
PY_PACKAGES
  )" || return
  while IFS= read -r package; do
    [[ -n "$package" ]] || continue
    package_args+=(-p "$package")
    if [[ "$package" == oasis7_runtime ]]; then
      includes_runtime=1
    fi
  done <<< "$raw_packages"
  if [[ ${#package_args[@]} -eq 0 ]]; then
    echo "Empty oasis7_required_packages in $scope_config" >&2
    return 2
  fi
  # Hosted Full regression banks share one Cargo invocation across many large
  # libtests on standard Ubuntu runners. Bound concurrent rustc work without
  # splitting features.
  if [[ "${GITHUB_ACTIONS:-}" == true &&
        ( "${GITHUB_JOB:-}" == candidate-full-regression || "${GITHUB_JOB:-}" == full-regression ) &&
        "${tier:-}" == full-extended &&
        "$includes_runtime" == 1 &&
        ( ( "$features" == test_tier_full,wasmtime,viewer_live_integration &&
            "$#" == 1 && "$1" == --tests ) ||
          ( "$features" == test_tier_required,wasmtime &&
            "$#" == 2 && "$1" == --lib && "$2" == --bins ) ) ]]; then
    cargo_jobs=(--jobs 1)
  fi
  run_cargo test "${package_args[@]}" "${cargo_jobs[@]}" "$@" --features "$features"
}

run_oasis7_test_tier_with_viewer() {
  local features="$1"
  shift
  if [[ "$#" -eq 0 ]]; then
    set -- --tests
  fi
  (
    local worker_environment viewer_binary
    worker_environment=$(mktemp) || return
    trap 'rm -f "$worker_environment"' EXIT
    # Direct Cargo tiers do not consume the ordinary executable bundle. Build
    # their declared Runtime worker before running the same real Raw banks.
    run python3 "$driver_dir/ci-test-artifacts.py" prepare-test-worker \
      --repo-root "$repo_root" --worker-env-file "$worker_environment" \
      --worker-features "$features" --worker-default-features || return
    source "$worker_environment" || return
    viewer_binary="$(build_oasis7_viewer_binary "$features")" || return
    PRE2_VIEWER_BINARY="$viewer_binary" run_oasis7_package_tests "$features" "$@"
  )
}

oasis7_execute_lane() {
  local ddir="${driver_dir:-scripts}" root="${repo_root:-${driver_dir:-scripts}/..}" mroot bin="" cand out pol_py pol_cache pol_tmp err_tmp rc=0 has_plan=0 arg prev=""
  for arg in "$@"; do
    if [[ "$prev" == "--plan" ]]; then
      [[ -f "$arg" ]] || { "${ci_python:-python3}" "$ddir/ci-test-artifacts.py" required-args --repo-root "$root" "$@"; return; }
      has_plan=1
    fi
    prev="$arg"
  done
  [[ -f "$ddir/ci-required-scope.json" && -f "$ddir/governance/ci_gate/execute_lane_policy.py" ]] || {
    "${ci_python:-python3}" "$ddir/ci-test-artifacts.py" required-args --repo-root "$root" "$@"; return
  }
  if [[ -n "${OASIS7_CI_BIN:-}" && -x "$OASIS7_CI_BIN" ]]; then
    out=$("$OASIS7_CI_BIN" execute-lane 2>&1)
    if [[ $? -ne 0 || -n "$out" ]]; then bin="$OASIS7_CI_BIN"; fi
  fi
  if [[ -z "$bin" ]]; then
    local ci_ver
    ci_ver=$(sed -n 's/^ci_version = "\([0-9][0-9]*\.[0-9][0-9]*\.[0-9][0-9]*\)"$/\1/p' "$ddir/../ci/policy.toml" 2>/dev/null | head -n 1 || true)
    [[ -n "$ci_ver" ]] || ci_ver="1.5.0"
    for cand in "/opt/oasis7-ci/${ci_ver}/bin/oasis7-ci" "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/oasis7-ci-${ci_ver}-${UID:-0}/release/oasis7-ci" "$ddir"/../tools/oasis7-ci/target/{release,debug}/oasis7-ci; do
      [[ -x "$cand" ]] && { bin="$cand"; break; }
    done
  fi
  [[ -n "$bin" ]] || { "${ci_python:-python3}" "$ddir/ci-test-artifacts.py" required-args --repo-root "$root" "$@"; return; }
  mroot="$root"
  [[ -f "$mroot/Cargo.toml" || ! -f "$ddir/../Cargo.toml" ]] || mroot="$ddir/.."
  pol_py="$ddir/governance/ci_gate/execute_lane_policy.py"
  pol_cache="${RUNNER_TEMP:-${TMPDIR:-/tmp}}/oasis7-execute-lane-policy-${UID:-0}.json"
  if [[ ! -s "$pol_cache" || "$pol_py" -nt "$pol_cache" ]]; then
    pol_tmp=$(mktemp "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/oasis7-lane-pol.XXXXXX") || return
    "${ci_python:-python3}" -I "$pol_py" >"$pol_tmp" && mv -f "$pol_tmp" "$pol_cache" || { rc=$?; rm -f "$pol_tmp"; return "$rc"; }
  fi
  local -a id_args=(--skip-identity-check)
  if [[ "$has_plan" == 1 ]]; then
    local head_sha
    head_sha=$(git -C "$root" rev-parse HEAD) || return
    id_args=(--head-sha "$head_sha")
  fi
  err_tmp=$(mktemp "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/oasis7-lane-err.XXXXXX") || return
  "$bin" execute-lane required-args --config "$ddir/ci-required-scope.json" --lane-policy "$pol_cache" \
    --repo-root "$mroot" "${id_args[@]}" "$@" 2>"$err_tmp" || rc=$?
  [[ ! -s "$err_tmp" ]] || sed -E 's/execution plan (tested|source) commit mismatch/execution plan identity mismatch: \1/g' "$err_tmp" >&2
  rm -f "$err_tmp"
  return "$rc"
}

run_oasis7_required_tier_tests() {
  local plan_args=() wasm_args=() partition_args=() argument selected wasm_owner=oasis7_required
  if [[ -n "${ordinary_partition:-}" && "$ordinary_partition" != all ]]; then
    partition_args=(--ordinary-partition "$ordinary_partition")
  fi
  if [[ -n "${required_plan:-}" ]]; then
    plan_args=(--plan "$required_plan")
    if [[ -n "${ordinary_partition:-}" ]]; then
      if declare -F oasis7_execute_lane >/dev/null; then
        oasis7_execute_lane "${plan_args[@]}" --phase partition --ordinary-partition "$ordinary_partition" || return
      else
        run python3 "$driver_dir/ci-test-artifacts.py" required-args --repo-root "$repo_root" "${plan_args[@]}" --phase partition --ordinary-partition "$ordinary_partition" || return
      fi
    fi
    if [[ "${tier:-}" == required ]]; then
      if declare -F oasis7_execute_lane >/dev/null; then
        wasm_owner=$(oasis7_execute_lane "${plan_args[@]}" --phase wasm-group) || return
      else
        wasm_owner=$("$ci_python" "$driver_dir/ci-test-artifacts.py" required-args --repo-root "$repo_root" "${plan_args[@]}" --phase wasm-group) || return
      fi
    fi
    case "${wasm_owner:-oasis7_required}" in
      'oasis7_required')
        if declare -F oasis7_execute_lane >/dev/null; then
          selected=$(oasis7_execute_lane "${plan_args[@]}" --phase wasm) || return
        else
          selected=$("$ci_python" "$driver_dir/ci-test-artifacts.py" required-args --repo-root "$repo_root" "${plan_args[@]}" --phase wasm) || return
        fi
        while IFS= read -r argument; do [[ -z "$argument" ]] || wasm_args+=("$argument"); done <<< "$selected"
        if [[ ${#wasm_args[@]} -gt 0 ]]; then run_cargo check "${wasm_args[@]}"; fi
        ;;
      'rust_baseline') ;;
      *) echo "Unknown ordinary WASM group: $wasm_owner" >&2; return 2 ;;
    esac
  elif declare -F oasis7_execute_lane >/dev/null; then
    selected=$(oasis7_execute_lane --phase wasm) || return
    while IFS= read -r argument; do [[ -z "$argument" ]] || wasm_args+=("$argument"); done <<< "$selected"
    if [[ ${#wasm_args[@]} -gt 0 ]]; then run_cargo check "${wasm_args[@]}"; fi
  else
    run_cargo check -p oasis7_agent_api -p oasis7_simulator -p oasis7_viewer_codec -p oasis7_viewer_runtime --lib --target wasm32-unknown-unknown --locked
  fi
  if [[ "${ordinary_partition:-}" == controls ]]; then return; fi
  if [[ -n "${OASIS7_CI_TEST_BUNDLE:-}" ]]; then
    local bundle_run_args=()
    if [[ "${OASIS7_LOCAL_CHECK:-0}" != 1 ]]; then bundle_run_args=(--parallel-ordinary); fi
    run python3 "$driver_dir/ci-test-artifacts.py" run --repo-root "$repo_root" --bundle "$OASIS7_CI_TEST_BUNDLE" --suite ordinary "${plan_args[@]}" "${partition_args[@]}" "${bundle_run_args[@]}"
    return
  fi
  if [[ -n "${required_plan:-}" ]]; then
    local temporary status=0
    temporary=$(mktemp -d)
    if run python3 "$driver_dir/ci-test-artifacts.py" build --repo-root "$repo_root" --scope ordinary --bundle "$temporary/bundle" "${plan_args[@]}" "${partition_args[@]}"; then
      run python3 "$driver_dir/ci-test-artifacts.py" run --repo-root "$repo_root" --bundle "$temporary/bundle" --suite ordinary "${plan_args[@]}" "${partition_args[@]}" || status=$?
    else
      status=$?
    fi
    rm -rf "$temporary"
    return "$status"
  fi
  run_oasis7_test_tier_with_viewer test_tier_required
}

run_scenario_regression_tests() {
  run_cargo test -p oasis7_simulator --test oasis7_init_demo --features test_tier_full oasis7_init_demo_runs_
}

run_oasis7_required_tier_clippy() {
  local selected argument args=()
  if [[ -n "${required_plan:-}" ]]; then
    if declare -F oasis7_execute_lane >/dev/null; then
      selected=$(oasis7_execute_lane --plan "$required_plan" --phase native-commands) || return
    else
      selected=$("$ci_python" "$driver_dir/ci-test-artifacts.py" required-args --repo-root "${repo_root:-$driver_dir/..}" --plan "$required_plan" --phase native-commands) || return
    fi
    selected=$("$ci_python" - "$selected" <<'PY_NATIVE_COMMANDS'
import json, sys
commands = json.loads(sys.argv[1])
if not isinstance(commands, list) or not commands:
    raise ValueError("missing native commands")
for command in commands:
    if not isinstance(command, list) or not command or any(not isinstance(a, str) or not a or "\n" in a or "\r" in a for a in command):
        raise ValueError("invalid native command")
    print("\n".join(command) + "\n")
PY_NATIVE_COMMANDS
    ) || return
    while IFS= read -r argument; do
      if [[ -n "$argument" ]]; then
        args+=("$argument")
      elif [[ ${#args[@]} -gt 0 ]]; then
        run_cargo_clippy "${args[@]}" || return
        args=()
      fi
    done <<< "$selected"
    [[ ${#args[@]} -eq 0 ]] || run_cargo_clippy "${args[@]}"
    return
  fi
  if declare -F oasis7_execute_lane >/dev/null; then
    selected=$(oasis7_execute_lane --phase native) || return
  else
    selected=$("$ci_python" "$driver_dir/ci-test-artifacts.py" required-args --repo-root "${repo_root:-$driver_dir/..}" --phase native) || return
  fi
  while IFS= read -r argument; do [[ -z "$argument" ]] || args+=("$argument"); done <<< "$selected"
  [[ ${#args[@]} -gt 0 ]] || { echo "Empty native required Clippy arguments" >&2; return 2; }
  run_cargo_clippy "${args[@]}"
}

run_oasis7_required_clippy_for_group() {
  local selected_group=oasis7_required wasm_group=oasis7_required selected argument wasm_args=()
  if [[ "$tier" == required && -n "${required_plan:-}" ]]; then
    if declare -F oasis7_execute_lane >/dev/null; then
      selected_group=$(oasis7_execute_lane --plan "$required_plan" --phase clippy-group) || return
      wasm_group=$(oasis7_execute_lane --plan "$required_plan" --phase wasm-group) || return
    else
      selected_group=$("$ci_python" "$driver_dir/ci-test-artifacts.py" required-args --repo-root "$repo_root" --plan "$required_plan" --phase clippy-group) || return
      wasm_group=$("$ci_python" "$driver_dir/ci-test-artifacts.py" required-args --repo-root "$repo_root" --plan "$required_plan" --phase wasm-group) || return
    fi
  fi
  case "$selected_group" in
    oasis7_required|rust_baseline) ;;
    *) echo "Unknown ordinary Clippy group: $selected_group" >&2; return 2 ;;
  esac
  case "${wasm_group:-oasis7_required}" in
    oasis7_required|rust_baseline) ;;
    *) echo "Unknown ordinary WASM group: $wasm_group" >&2; return 2 ;;
  esac
  if [[ "$selected_group" == "$1" ]]; then
    run_oasis7_required_tier_clippy || return
    if [[ -z "${required_plan:-}" ]] || "$ci_python" - "$required_plan" <<'PY_LAUNCHER_BACKEND'
import json, pathlib, sys
plan = json.loads(pathlib.Path(sys.argv[1]).read_text(encoding='utf-8'))
sys.exit(0 if 'oasis7_launcher_backend' in (plan.get('oasis7_required_packages') or ()) else 1)
PY_LAUNCHER_BACKEND
    then
      run_cargo check -p oasis7_launcher_backend --no-default-features --all-targets --locked
    fi
  fi
  if [[ "$1" == rust_baseline && "${wasm_group:-oasis7_required}" == rust_baseline && -n "${required_plan:-}" ]]; then
    if declare -F oasis7_execute_lane >/dev/null; then
      selected=$(oasis7_execute_lane --plan "$required_plan" --phase wasm) || return
    else
      selected=$("$ci_python" "$driver_dir/ci-test-artifacts.py" required-args --repo-root "$repo_root" --plan "$required_plan" --phase wasm) || return
    fi
    while IFS= read -r argument; do [[ -z "$argument" ]] || wasm_args+=("$argument"); done <<< "$selected"
    if [[ ${#wasm_args[@]} -gt 0 ]]; then run_cargo check "${wasm_args[@]}"; fi
  fi
}

run_oasis7_full_tier_tests() {
  if [[ "${agency_snapshot_bridge:-0}" != 1 ]]; then
    run_oasis7_test_tier_with_viewer "test_tier_full,wasmtime,viewer_live_integration"
    return
  fi
  (
    snapshot_dir=$(mktemp -d "$repo_root/target/ci-viewer-agency.XXXXXX")
    trap 'rm -rf -- "$snapshot_dir"' EXIT
    # Both Rust unit tests write their real snapshots in this existing run.
    OASIS7_AGENCY_TEST_SNAPSHOT_OUT="$snapshot_dir/restored.json" \
      OASIS7_AGENCY_STALE_SNAPSHOT_OUT="$snapshot_dir/stale.json" \
      run_oasis7_test_tier_with_viewer "test_tier_full,wasmtime,viewer_live_integration"
    run node "$repo_root/crates/oasis7_viewer/scripts/verify-agency-snapshot-bridge.mjs" "$snapshot_dir"
  )
}

run_oasis7_production_mock_guard() {
  local manifest
  manifest="$(mktemp)"
  if run_cargo build -p oasis7_chain_runtime -p oasis7_launcher_backend --bin oasis7_chain_runtime --bin oasis7_game_launcher --features wasmtime --message-format=json > "$manifest"; then
    :
  else
    local status=$?
    rm -f "$manifest"
    return "$status"
  fi
  if "$ci_python" "$repo_root/scripts/hosted-local-mock-production-guard.py" "$manifest"; then
    rm -f "$manifest"
  else
    local status=$?
    rm -f "$manifest"
    return "$status"
  fi
}

run_oasis7_consensus_tests() {
  run_cargo test -p oasis7_consensus --lib
}

run_oasis7_consensus_clippy() {
  run_cargo_clippy -p oasis7_consensus --lib
}

oasis7_distfs_industry_selection() {
  [[ -f "$repo_root/crates/oasis7_distfs/tests/incremental_industry_jobs.rs" ]] || { echo absent; return 0; }
  local selection=run plan="${required_plan:-${OASIS7_CI_DISTFS_PLAN_FILE:-}}"
  if [[ "${tier:-}" == required && -n "$plan" ]]; then
    if declare -F oasis7_execute_lane >/dev/null; then
      selection=$(oasis7_execute_lane --plan "$plan" --phase distfs-industry) || return
    else
      selection=$("$ci_python" "$driver_dir/ci-test-artifacts.py" required-args --repo-root "$repo_root" --plan "$plan" --phase distfs-industry) || return
    fi
  fi
  case "$selection" in
    skip|run) echo "$selection" ;;
    *) echo "Unknown industry selection: $selection" >&2; return 2 ;;
  esac
}

run_oasis7_distfs_industry() {
  local action="$1" selection
  selection=$(oasis7_distfs_industry_selection) || return
  case "$selection" in
    absent) return 0 ;;
    skip) echo '+ industry integration is not selected by the exact fast inventory'; return 0 ;;
    run) ;;
  esac
  case "$action" in
    test) run_cargo test -p oasis7_distfs --test incremental_industry_jobs ;;
    clippy) run_cargo_clippy -p oasis7_distfs --test incremental_industry_jobs ;;
    *) echo "Unknown industry check: $action" >&2; return 2 ;;
  esac
}

run_oasis7_distfs_tests() {
  run_cargo test -p oasis7_cas -p oasis7_formal_protocol -p oasis7_protected_bft --lib
  run_cargo test -p oasis7_distfs --lib --bin oasis7_durability_endpoint -- --skip controlled_authority::formal::transport::
  run_cargo test -p oasis7_distfs --lib controlled_authority::formal::transport:: -- --test-threads=1
  run_oasis7_distfs_industry test
}

run_oasis7_distfs_clippy() {
  local owner=distfs industry_selection lint_output
  if [[ "${tier:-}" == required && -n "${required_plan:-}" ]]; then
    if declare -F oasis7_execute_lane >/dev/null; then
      owner=$(oasis7_execute_lane --plan "$required_plan" --phase distfs-clippy-group) || return
    else
      owner=$("$ci_python" "$driver_dir/ci-test-artifacts.py" required-args --repo-root "$repo_root" --plan "$required_plan" --phase distfs-clippy-group) || return
    fi
  fi
  case "$owner" in
    rust_baseline) run_oasis7_distfs_industry clippy ;;
    distfs)
      industry_selection=$(oasis7_distfs_industry_selection) || return
      if declare -F oasis7_execute_lane >/dev/null; then
        lint_output=$(oasis7_execute_lane --phase distfs-clippy-commands) || return
      else
        lint_output=$("$ci_python" "$driver_dir/ci-test-artifacts.py" required-args --repo-root "$repo_root" --phase distfs-clippy-commands) || return
      fi
      local -a lint_lines=() lib_argv=() endpoint_argv=()
      mapfile -t lint_lines <<< "$lint_output"
      [[ ${#lint_lines[@]} -eq 2 ]] || { echo 'Invalid DistFS Clippy command inventory' >&2; return 2; }
      read -r -a lib_argv <<< "${lint_lines[0]}"
      read -r -a endpoint_argv <<< "${lint_lines[1]}"
      run_cargo_clippy "${lib_argv[@]}"
      case "$industry_selection" in
        run) run_cargo_clippy "${endpoint_argv[@]}" --test incremental_industry_jobs ;;
        skip) run_cargo_clippy "${endpoint_argv[@]}"; echo '+ industry integration is not selected by the exact fast inventory' ;;
        absent) run_cargo_clippy "${endpoint_argv[@]}" ;;
      esac
      ;;
    *) echo "Unknown DistFS Clippy group: $owner" >&2; return 2 ;;
  esac
}

run_oasis7_node_tests() {
  run_cargo test -p oasis7_node --lib
}

run_oasis7_node_clippy() {
  run_cargo_clippy -p oasis7_node --lib
}

run_oasis7_net_tests() {
  # Cargo defaults already enable the libp2p transport and its self-tests.
  run_cargo test -p oasis7_net --lib
}

run_oasis7_net_clippy() {
  run_cargo_clippy -p oasis7_net --lib
}

run_oasis7_net_libp2p_tests() {
  run python3 ./scripts/tests/libp2p-security-source.test.py
  # Preserve upstream Noise vectors and resolver feature combinations after
  # the Dalek migration; heavy compilation stays in the normal CI net group.
  run_cargo test --locked --manifest-path ./vendor/snow-0.10.0/Cargo.toml \
    --features ring-resolver,vector-tests --lib --tests
  run_cargo test --locked --manifest-path ./vendor/snow-0.10.0/Cargo.toml \
    --no-default-features --lib --tests
  run_cargo test --locked --manifest-path ./vendor/snow-0.10.0/Cargo.toml \
    --no-default-features --features default-resolver,use-curve25519,use-blake2,use-chacha20poly1305 --lib --tests
  if [[ "$(uname -s)" == Linux ]]; then
    # Unit tests avoid the upstream cdylib's un-hashed libif_watch.rlib
    # overwriting the workspace dependency build in the shared target directory.
    run_cargo test --locked --manifest-path ./vendor/if-watch-3.2.2/Cargo.toml \
      --target-dir ./target --all-features --lib
  fi
  # Preserve the standalone warm-contract reader; real groups already ran
  # the equivalent native library with default features.
  if [[ "${1:-}" != --skip-native ]]; then
    run_cargo test -p oasis7_net --features libp2p --lib
  fi
  if [[ "${GITHUB_ACTIONS:-}" == true && "${RUNNER_OS:-}" == Linux ]]; then
    run env -u RUSTC_WRAPPER RUSTUP_TOOLCHAIN="$OASIS7_WASM_TOOLCHAIN" \
      cargo test --locked --manifest-path ./vendor/snow-0.10.0/Cargo.toml --features vector-tests --lib --tests
    # Compile the repaired AVX-512 backend explicitly. Execute it only on a
    # runner advertising both required CPU flags; compilation is not execution.
    local avx_flags='--cfg curve25519_dalek_backend="avx512" -C target-feature=+avx512ifma,+avx512vl'
    # An explicit target keeps these flags off build scripts/proc macros, which
    # Cargo must execute on the runner even when the tests use --no-run.
    local avx_target
    avx_target="$(rustc -vV | sed -n 's/^host: //p')"
    [[ "$avx_target" == x86_64-unknown-linux-gnu ]] || die "AVX-512 checks require the Linux x86_64 target"
    local avx_run=(--no-run)
    if grep -qw avx512ifma /proc/cpuinfo && grep -qw avx512vl /proc/cpuinfo; then
      avx_run=()
    fi
    run env -u RUSTC_WRAPPER RUSTFLAGS="$avx_flags" cargo test --locked --target "$avx_target" \
      -p oasis7_custody_core --test ed25519_compat "${avx_run[@]}"
    run env -u RUSTC_WRAPPER RUSTUP_TOOLCHAIN="$OASIS7_WASM_TOOLCHAIN" RUSTFLAGS="$avx_flags" \
      cargo test --locked --target "$avx_target" --manifest-path ./vendor/snow-0.10.0/Cargo.toml \
      --features vector-tests --lib --tests "${avx_run[@]}"
    run env -u RUSTC_WRAPPER cargo check --locked --manifest-path ./vendor/snow-0.10.0/Cargo.toml \
      --target wasm32-unknown-unknown --no-default-features \
      --features default-resolver,use-curve25519,use-blake2,use-chacha20poly1305
    CC_wasm32_unknown_unknown=clang AR_wasm32_unknown_unknown=llvm-ar run_cargo check -p oasis7_net --no-default-features --target wasm32-unknown-unknown --locked
    run env -u RUSTC_WRAPPER CC_wasm32_unknown_unknown=clang AR_wasm32_unknown_unknown=llvm-ar \
      cargo check -p oasis7_node --features libp2p --target wasm32-unknown-unknown --locked
  fi
}

# The trusted image-cache contract still verifies this explicit warm tuple.
# Real groups compile the same default-feature library only once.
run_oasis7_net_libp2p_clippy() {
  run_cargo_clippy -p oasis7_net --features libp2p --lib
}

run_signed_read_protocol_contract_tests() {
  # Development-only tools; check never regenerates the committed bundle.
  run "$ci_python" crates/oasis7_agent_api/protocol_codegen/generate.py check
  run "$ci_python" -m unittest discover -s crates/oasis7_agent_api/protocol_codegen -p 'test_*.py'
  run npm ci --prefix crates/oasis7_agent_api/protocol_conformance --ignore-scripts
  run env PYTHON="$ci_python" npm test --prefix crates/oasis7_agent_api/protocol_conformance
}

run_game_client_cli_contracts() {
  local phase=all skip_dev_test_cli=false
  while [[ $# -gt 0 ]]; do
    case "$1" in
      --skip-dev-test-cli) skip_dev_test_cli=true ;;
      *) phase="$1" ;;
    esac
    shift
  done
  if [[ "$skip_dev_test_cli" != true ]]; then
    run_cargo test -p oasis7_game_client --test dev_test_cli --locked
  fi
  if [[ "${GITHUB_ACTIONS:-}" == true ]]; then
    if [[ "${RUNNER_OS:-}" != Linux || "${RUNNER_ENVIRONMENT:-}" != github-hosted ]]; then
      echo "game-client cross-UID fixture requires an isolated GitHub-hosted Linux runner" >&2
      return 2
    fi
    run_cargo build -p oasis7_game_client --bin oasis7_game_client --locked
    # The release orchestrator runs this one part on the original hosted runner.
    [[ "$phase" != before-cross-uid ]] || return 0
    if [[ -n "${OASIS7_WORKSPACE_SUPPORT_FIXTURE_CLIENT:-}" ]]; then
      run "$ci_python" -I "$OASIS7_WORKSPACE_SUPPORT_FIXTURE_CLIENT" --client
    else
      # Root timeout owns the entire inherited process group, including the
      # fixture's distinct-UID clients. Failure/cancellation never completes support.
      run sudo -n timeout --signal=TERM --kill-after=5s 60s "$ci_python" \
        crates/oasis7_game_client/tests/fixtures/dev_test_local_linux.py \
        target/debug/oasis7_game_client
    fi
  else
    echo "+ cross-UID fixture NOT EXECUTED locally; hosted Linux evidence still required" >&2
  fi
}

# Compatibility no-op stub kept for policy_sha compatibility with .github/workflows/rust.yml
# until #7315 removes the custody-* job shells.
if ! declare -F run_worker_wasm_compile_profiles >/dev/null; then
  run_worker_wasm_compile_profiles() {
    echo "+ worker wasm compile profiles offboarded"
  }
fi

run_dev_test_worker_checks() {
  if ! command -v worker-build >/dev/null || [[ "$(worker-build --version)" != "0.7.5" ]]; then
    run_cargo install worker-build --version 0.7.5 --locked
  fi
  run bash crates/oasis7_dev_test_worker/scripts/verify.sh
}

run_oasis7_workspace_support_crate_tests() {
  local phase=${1:-all}
  if [[ "$phase" != after-cross-uid ]]; then
    run_dev_test_worker_checks
    run_signed_read_protocol_contract_tests
    run_cargo_clippy -p oasis7_agent_api --all-targets
    run_cargo_clippy -p oasis7_agent_harness --all-targets
    run_cargo_clippy -p oasis7_client_storage -p oasis7_signer_protocol --all-targets
    run_cargo_clippy -p oasis7_browser_game_client --all-targets
    run_cargo_clippy -p oasis7_game_client --all-targets
    run_cargo check -p oasis7_game_client --no-default-features --all-targets --locked
    run_cargo_clippy -p oasis7_model_provider --all-targets
    run_cargo test -p oasis7_agent_api
    run_cargo test -p oasis7_agent_harness --lib
    run_cargo test -p oasis7_client_storage -p oasis7_signer_protocol --lib
    run_cargo test -p oasis7_domain_types --lib
    run_cargo test -p oasis7_game_client --lib
    if [[ "$phase" == before-cross-uid ]]; then
      run_game_client_cli_contracts before-cross-uid
      return
    fi
    run_game_client_cli_contracts
  fi
  run_cargo test -p oasis7_model_provider --all-targets
  run_cargo test \
    -p oasis7_browser_game_client \
    -p oasis7_client_api \
    -p oasis7_local_signer \
    -p oasis7_bft_protocol \
    -p oasis7_proto \
    -p oasis7_transport_storage \
    -p oasis7_formal_fixture_source \
    -p oasis7_formal_fixture_support \
    -p oasis7_wasm_abi \
    -p oasis7_wasm_build \
    -p oasis7_wasm_orchestrator \
    -p oasis7_wasm_rule_sdk \
    -p oasis7_wasm_router \
    -p oasis7_wasm_sdk \
    -p oasis7_wasm_store \
    -p pixel_world_bridge \
    --lib
  run_cargo test -p oasis7_proto --locked --doc
  # The native worker is an executable + integration-test contract, not only
  # the lib tests. --all-targets covers the library unit tests together with
  # the worker binary and process/FD/regex integration targets in one pass.
  run_cargo test -p oasis7_wasm_executor --features wasmtime --all-targets --locked
  run_cargo test -p oasis7_secure_envelope -p oasis7_context --all-targets --locked
  run_cargo test -p action_seed_codegen --all-targets --locked
  run_cargo_clippy -p action_seed_codegen --all-targets --locked
  run "$(cd "$driver_dir/.." && pwd)/tools/action_seed_codegen/check-json-features.py"
  run_cargo test -p oasis7_private_fs --all-targets --locked
  run_cargo_clippy -p oasis7_private_fs --all-targets --locked
  run_cargo test -p oasis7_local_wal --all-targets --locked
  run_cargo_clippy -p oasis7_local_wal --all-targets --locked
  run_cargo test -p oasis7_local_signer --test context_cli --locked
  # Native tool tests build the real template with the installed stable WASM target.
  OASIS7_WASM_BUILD_STD=0 run_cargo test -p wasm_build_suite -p wasm_module_observe
}

run_support_wasm_checks() {
  local profile=$1 encoded=$2 combination
  local -a combinations feature_args
  [[ -n "$encoded" ]] || return 0
  IFS=';' read -r -a combinations <<< "$encoded"
  for combination in "${combinations[@]}"; do
    feature_args=()
    if [[ "$combination" != - ]]; then feature_args=(--features "$combination"); fi
    CC_wasm32_unknown_unknown=clang AR_wasm32_unknown_unknown=llvm-ar run_cargo check -p "$profile" --target wasm32-unknown-unknown --no-default-features --locked "${feature_args[@]}"
  done
}

run_selected_workspace_support() {
  if [[ -z "$support_profiles" ]]; then
    run_oasis7_workspace_support_crate_tests
    return
  fi
  local selected profile expand_targets expanded_features wasm_checks dedup_mode json_features_tier complete_targets base_target_arg
  local -a expanded_args
  selected=$("$ci_python" - "$support_profiles" "$driver_dir" "${support_partition:-all}" "${support_execution:-all}" "${repo_root:-$PWD}" <<'PY'
import importlib.util, json, os, re, subprocess, sys
from pathlib import Path
driver_dir = Path(sys.argv[2])
git_root = Path(sys.argv[5])
local_check = os.environ.get('OASIS7_LOCAL_CHECK') == '1'
scope_json = driver_dir / 'ci-required-scope.json'
if scope_json.is_file():
    _caps = json.loads(scope_json.read_text(encoding='utf-8')).get('package_capabilities', {})
    candidate = {p: sp for p, e in _caps.items() if isinstance(sp := e.get('support_profile'), dict)}
    if any(sp.get('profile_id') != p or sp.get('partition') != 'other'
           or type(sp.get('requires_host_runner')) is not bool for p, sp in candidate.items()):
        raise SystemExit('invalid or unsupported candidate support profile')
    cand_profiles = sorted(candidate)
    cand_ordinary = {p for p, e in _caps.items() if isinstance(e, dict) and e.get('ordinary_package') is True}
    cand_host = frozenset(p for p, sp in candidate.items() if sp['requires_host_runner'])
    if not cand_profiles:
        raise SystemExit('ci-required-scope.json has no support_profile entries in package_capabilities')
elif local_check:
    candidate = {}
    cand_profiles = None
    cand_ordinary = set()
    cand_host = frozenset()
else:
    raise SystemExit('missing scripts/ci-required-scope.json for workspace support capabilities')

artifacts_module = None
def load_artifacts():
    global artifacts_module
    if artifacts_module is None:
        spec = importlib.util.spec_from_file_location('artifacts', driver_dir / 'ci-test-artifacts.py')
        artifacts_module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(artifacts_module)
        artifacts_module.ROOT = Path.cwd()
    return artifacts_module

raw = sys.argv[1]
contract = None
plan_input = raw.startswith(('plan:', 'plan-file:'))
host_profiles = cand_host
if plan_input:
    plan = (json.loads(Path(raw[len('plan-file:'):]).read_text(encoding='utf-8'))
            if raw.startswith('plan-file:') else json.loads(raw[5:]))
    if not isinstance(plan, dict) or 'workspace_support' not in plan.get('groups', []):
        raise SystemExit('support job missing from plan')
    contract = plan.get('workspace_support_execution_contract')
    if contract is not None:
        parts_map = contract.get('partitions') if isinstance(contract, dict) else None
        feats_map = contract.get('complete_features_by_profile') if isinstance(contract, dict) else None
        if (not isinstance(contract, dict) or type(contract.get('version')) is not int or contract['version'] != 1
                or not isinstance(contract.get('selected_profiles'), list)
                or not isinstance(contract.get('host_profiles'), list)
                or not isinstance(parts_map, dict)
                or not isinstance(feats_map, dict)
                or any(not isinstance(k, str) or not k or not isinstance(v, list)
                       or any(not isinstance(x, str) or not x for x in v) or len(set(v)) != len(v)
                       for k, v in [*parts_map.items(), *feats_map.items()])):
            raise SystemExit('invalid workspace_support_execution_contract')
        part_members = [x for v in parts_map.values() for x in v]
        if len(part_members) != len(set(part_members)) or set(part_members) != set(contract['selected_profiles']):
            raise SystemExit('workspace_support_execution_contract partitions do not cover selected_profiles exactly once')
        if 'workspace_support_profile_version' in plan and plan['workspace_support_profile_version'] != 1:
            raise SystemExit('unknown support profile plan version')
        if 'workspace_support_profiles' in plan and sorted(plan['workspace_support_profiles']) != sorted(contract['selected_profiles']):
            raise SystemExit('workspace_support_execution_contract conflicts with workspace_support_profiles')
        profiles = list(contract['selected_profiles'])
        hosts, images = contract['host_profiles'], contract.get('image_profiles')
        if (not isinstance(images, list) or any(not isinstance(p, str) for p in hosts + images)
                or len(set(hosts + images)) != len(hosts + images)
                or set(hosts + images) != set(profiles)
                or set(parts_map) != {'custody', 'other'}
                or not set(feats_map) <= set(profiles)):
            raise SystemExit('invalid support host/image or partition coverage')
        wasm_map = contract.get('wasm_compile_checks', {})
        if (not isinstance(wasm_map, dict) or not set(wasm_map) <= set(profiles)
                or any(not isinstance(v, list) or any(not isinstance(fs, list) for fs in v)
                       for v in wasm_map.values())):
            raise SystemExit('invalid support WASM checks')
        host_profiles = frozenset(hosts) | cand_host
    elif raw.startswith('plan-file:') and not local_check:
        raise SystemExit('missing required workspace_support_execution_contract v1 (S2 plans are unsupported in S5)')
    elif 'workspace_support_profile_version' not in plan:
        if cand_profiles is None:
            raise SystemExit('missing workspace_support_profile_version')
        profiles = list(cand_profiles)
    elif plan['workspace_support_profile_version'] != 1:
        raise SystemExit('unknown support profile plan version')
    else:
        profiles = plan.get('workspace_support_profiles')
else:
    profiles = json.loads(raw)
full_policy_transition = (
    plan_input and plan.get('test_policy_changed') is True and plan.get('scope') == 'full'
)
allowed_profiles = (
    set(cand_profiles) | (cand_ordinary if plan_input and plan.get('scope') == 'full' else set())
    if cand_profiles is not None else None
)
if (not isinstance(profiles, list) or not profiles or
        any(not isinstance(p, str) or not p for p in profiles) or
        len(set(profiles)) != len(profiles) or
        (not full_policy_transition and allowed_profiles is not None and not set(profiles).issubset(allowed_profiles))):
    raise SystemExit('invalid or missing workspace support profiles')
# Candidate configuration can add coverage, never erase trusted obligations.
# A missing profile is retired only when the tested workspace no longer owns it.
if plan_input and plan.get('scope') == 'full':
    if cand_profiles is None:
        raise SystemExit('missing scripts/ci-required-scope.json for full workspace support scope')
    if contract is not None and contract['partitions']['custody']:
        raise SystemExit('full support transition cannot remap a trusted custody partition')
    missing = set(profiles) - set(cand_profiles)
    if missing:
        manifests = load_artifacts().workspace_package_manifests()
        retired = missing - set(manifests)
        if retired.intersection(_caps):
            raise SystemExit('retired support profile still present in candidate registry')
        profiles = [p for p in profiles if p not in retired]
    profiles = sorted(set(profiles) | set(cand_profiles))
    # In a full transition both host and image lanes are provisioned. The
    # trusted host classification survives candidate downgrades.
    host_profiles |= cand_host
partition = sys.argv[3]
if plan_input and ('workspace_support_partition_version' in plan or 'workspace_support_partitions' in plan):
    if contract is not None and plan.get('scope') != 'full':
        expected_partitions = [sorted(k for k, v in contract['partitions'].items() if v)]
    else:
        expected_partitions = [
            ['other'] if profiles else [],
            sorted({'custody' if p == 'oasis7_custody_worker' else 'other' for p in profiles}),
        ]
    if (type(plan.get('workspace_support_partition_version')) is not int
            or plan['workspace_support_partition_version'] != 1
            or plan.get('workspace_support_partitions') not in expected_partitions
            or (partition != 'all' and partition not in plan['workspace_support_partitions'])):
        raise SystemExit('invalid complete workspace support partitions')
    if partition != 'all':
        if contract is not None and plan.get('scope') != 'full':
            allowed = set(contract['partitions'].get(partition, ()))
            profiles = [profile for profile in profiles if profile in allowed]
        else:
            profiles = [profile for profile in profiles if 'other' == partition]
elif partition != 'all':
    raise SystemExit('support partition requires a trusted capability')
execution = sys.argv[4]
if (contract is not None and plan.get('scope') != 'full' and execution != 'all'
        and set(profiles).intersection(cand_host) - set(contract['host_profiles'])):
    raise SystemExit('candidate host promotion requires full support scheduling')
if execution != 'all':
    if partition != 'other' or execution not in ('host', 'image', 'image-action-seed', 'image-rest'):
        raise SystemExit('support execution requires a trusted other partition')
    if execution == 'host':
        profiles = [profile for profile in profiles if profile in host_profiles]
    elif execution == 'image':
        profiles = [profile for profile in profiles if profile not in host_profiles]
    elif execution == 'image-action-seed':
        profiles = [profile for profile in profiles if profile not in host_profiles and profile == 'action_seed_codegen']
    else:
        profiles = [profile for profile in profiles if profile not in host_profiles and profile != 'action_seed_codegen']
expanded = plan_input and plan.get('fast_plan_version') == 1 and plan.get('test_policy_changed') is True
contract_features = contract['complete_features_by_profile'] if contract is not None else {}
contract_wasm = contract.get('wasm_compile_checks', {}) if contract is not None else {}

_JSON_FEATURES_LOCAL_MANIFESTS = frozenset(
    f'crates/{pkg}/Cargo.toml'
    for pkg in (
        'oasis7_agent_api', 'oasis7_bft_protocol', 'oasis7_cas',
        'oasis7_client_api', 'oasis7_domain_types', 'oasis7_formal_incremental', 'oasis7_formal_protocol',
        'oasis7_proto', 'oasis7_wasm_abi', 'oasis7_world_state',
    )
)
_JSON_FEATURES_DIRECT_EXACT_PATHS = frozenset((
    'Cargo.lock',
    'rust-toolchain.toml',
    '.cargo/config',
    '.cargo/config.toml',
    'build.rs',
    'scripts/ci-tests.sh',
    'scripts/ci-local-check-command.py',
    'scripts/check-local.py',
    'crates/oasis7_world_state/src/control_page_cbor.rs',
    'crates/oasis7_world_state/src/control_page_read.rs',
    'crates/oasis7_world_state/src/indexed_actions.rs',
    'crates/oasis7_world_state/src/world_event_reader.rs',
    'crates/oasis7_world_state/src/rules.rs',
))
_JSON_FEATURES_EXACT_PATHS = _JSON_FEATURES_DIRECT_EXACT_PATHS | frozenset((
    'Cargo.toml',
))
_JSON_FEATURES_DIRECT_PREFIXES = (
    'tools/action_seed_codegen/',
    'crates/oasis7_world_state/src/action_reader',
    'crates/oasis7_world_state/src/module_output_wire',
    'crates/oasis7_world_state/src/rule_json_reader',
    'crates/oasis7_agent_api/src/world_action/test_data/',
    'fixtures/action_serde_v2/',
)
_JSON_FEATURES_PREFIXES = _JSON_FEATURES_DIRECT_PREFIXES + (
    'scripts/',
    '.github/',
)

def _fallback_normalize_json_path(path):
    if not isinstance(path, str) or not path or any(0xDC80 <= ord(ch) <= 0xDCFF for ch in path):
        return None
    normalized = path.replace('\\', '/')
    if normalized.startswith('/') or '//' in normalized:
        return None
    while normalized.startswith('./'):
        normalized = normalized[2:]
    normalized = normalized.rstrip('/')
    if (not normalized or normalized in ('.', '..')
            or '/./' in f'/{normalized}/' or '/../' in f'/{normalized}/'):
        return None
    return normalized

def _fallback_requires_direct_full(path):
    normalized = _fallback_normalize_json_path(path)
    if normalized is None:
        return True
    if normalized in _JSON_FEATURES_DIRECT_EXACT_PATHS or normalized in _JSON_FEATURES_LOCAL_MANIFESTS:
        return True
    if normalized.endswith(('/Cargo.lock', '/build.rs')):
        return True
    return normalized.startswith(_JSON_FEATURES_DIRECT_PREFIXES)

def _fallback_requires_full(path):
    normalized = _fallback_normalize_json_path(path)
    if normalized is None:
        return True
    if normalized in _JSON_FEATURES_EXACT_PATHS or normalized in _JSON_FEATURES_LOCAL_MANIFESTS:
        return True
    if normalized.endswith(('/Cargo.lock', '/build.rs')):
        return True
    return normalized.startswith(_JSON_FEATURES_PREFIXES)

def _load_json_features_path_classifiers():
    runner_env = os.environ.get('OASIS7_LOCAL_CHECK_COMMAND_RUNNER', '')
    helper = Path(runner_env) if runner_env else (driver_dir / 'ci-local-check-command.py')
    if helper.is_file():
        spec = importlib.util.spec_from_file_location('local_cmd_helper', helper)
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        return (
            mod.requires_full_json_features_path,
            getattr(mod, 'requires_direct_full_json_features_path', _fallback_requires_direct_full),
        )
    return _fallback_requires_full, _fallback_requires_direct_full

_requires_full_json_features_path, _requires_direct_full_json_features_path = _load_json_features_path_classifiers()

def _git_out(args):
    return subprocess.check_output(
        ['git', '-C', str(git_root), '-c', 'core.quotePath=false', *args],
        stderr=subprocess.DEVNULL,
    )

def _is_ancestor(older, newer):
    return subprocess.run(
        ['git', '-C', str(git_root), 'merge-base', '--is-ancestor', older, newer],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    ).returncode == 0

def _resolve_json_features_tier():
    if 'action_seed_codegen' not in profiles:
        return 'full'
    if not plan_input or plan.get('scope') != 'targeted' or type(plan.get('test_policy_changed')) is not bool:
        return 'full'
    policy_changed = bool(expanded) or plan.get('test_policy_changed') is True
    exec_profile = plan.get('execution_profile')
    if policy_changed:
        if local_check or exec_profile != 'pr-fast':
            return 'full'
    else:
        allowed_exec = ('pr-fast', 'main-fast', None) if local_check else ('pr-fast', 'main-fast')
        if exec_profile not in allowed_exec:
            return 'full'
    sha_re = re.compile(r'^[0-9a-f]{40}$')
    try:
        changed = set()
        if local_check:
            if os.environ.get('OASIS7_LOCAL_ALLOW_REQUIRED_JSON_FEATURES') == '0':
                return 'full'
            base_ref = os.environ.get('OASIS7_PRODUCT_DOC_BASE', '')
            head_ref = os.environ.get('OASIS7_PRODUCT_DOC_HEAD', '')
            if not (sha_re.fullmatch(base_ref) and sha_re.fullmatch(head_ref)):
                return 'full'
            if not _is_ancestor(base_ref, head_ref):
                return 'full'
            git_queries = (
                ['diff', '--name-only', '--no-renames', '-z', base_ref, head_ref, '--'],
                ['diff', '--name-only', '--no-renames', '--cached', '-z', head_ref, '--'],
                ['diff', '--name-only', '--no-renames', '-z', '--'],
                ['ls-files', '--others', '--exclude-standard', '-z'],
            )
        else:
            base_ref = os.environ.get('OASIS7_SUPPORT_RANGE_BASE', '')
            head_ref = os.environ.get('OASIS7_SUPPORT_TESTED_SHA', '')
            raw_source = os.environ.get('OASIS7_SUPPORT_SOURCE_SHA')
            in_gha = os.environ.get('GITHUB_ACTIONS') == 'true'
            if not (sha_re.fullmatch(base_ref) and sha_re.fullmatch(head_ref)):
                return 'full'
            if raw_source is None or raw_source == '':
                if in_gha:
                    return 'full'
                source_ref = head_ref
            elif not sha_re.fullmatch(raw_source):
                return 'full'
            else:
                source_ref = raw_source
            if in_gha:
                head_actual = _git_out(['rev-parse', 'HEAD']).decode('utf-8', errors='replace').strip()
                if head_actual != head_ref:
                    return 'full'
            if source_ref != head_ref:
                parents = _git_out(['show', '-s', '--format=%P', head_ref]).decode('utf-8', errors='replace').split()
                if len(parents) != 2 or parents[1] != source_ref:
                    return 'full'
                target_ref = parents[0]
                if not _is_ancestor(base_ref, target_ref):
                    return 'full'
                bases = _git_out(['merge-base', '--all', target_ref, source_ref]).decode('utf-8', errors='replace').split()
                if len(bases) != 1 or not sha_re.fullmatch(bases[0]):
                    return 'full'
                source_base = bases[0]
                git_queries = (
                    ['diff', '--name-only', '--no-renames', '-z', source_base, source_ref, '--'],
                    ['diff', '--name-only', '--no-renames', '-z', target_ref, head_ref, '--'],
                )
            else:
                if not _is_ancestor(base_ref, head_ref):
                    return 'full'
                git_queries = (
                    ['diff', '--name-only', '--no-renames', '-z', base_ref, head_ref, '--'],
                )
        for query in git_queries:
            raw_out = _git_out(query)
            for entry in raw_out.split(b'\0'):
                if entry:
                    changed.add(entry.decode('utf-8', errors='surrogateescape'))
    except (OSError, subprocess.SubprocessError):
        return 'full'
    if not changed:
        return 'full'
    if not policy_changed and not any(_requires_full_json_features_path(p) for p in changed):
        return 'required'
    if (not local_check and exec_profile == 'pr-fast'
            and not any(_requires_direct_full_json_features_path(p) for p in changed)):
        return 'fast'
    return 'full'

resolved_json_features_tier = _resolve_json_features_tier()
for profile in sorted(profiles):
    json_features_tier = resolved_json_features_tier if profile == 'action_seed_codegen' else 'full'
    declared = candidate.get(profile, {})
    extra = contract_features.get(profile, []) + declared.get('extra_features', [])
    wasm = contract_wasm.get(profile, []) + declared.get('wasm_compile_feature_sets', [])
    features, checks = [], []
    if expanded or extra or wasm:
        artifacts = load_artifacts()
        if expanded:
            features = artifacts.package_features([profile], plan)
        extra, checks = artifacts.support_declared_features(profile, extra, wasm)
        features = list(dict.fromkeys(features + extra))
    dedup_mode = 'none'
    if plan_input and not local_check and not expanded and not extra and not wasm:
        plan_groups = plan.get('groups') if isinstance(plan.get('groups'), list) else []
        if profile == 'pixel_world_bridge' and 'pixel_world_bridge' in plan_groups:
            dedup_mode = 'pixel_group'
        elif (profile in ('oasis7_browser_game_client', 'oasis7_game_client')
              and profile in cand_ordinary
              and 'oasis7_required' in plan_groups
              and 'rust_baseline' in plan_groups
              and plan.get('ordinary_execution') != 'inline'
              and 'fast_execution_version' not in plan
              and 'ordinary_fast_targets' not in plan
              and 'fast_test_inventory_version' not in plan
              and 'ordinary_case_prefix_contract_version' not in plan
              and 'ordinary_unit_test_contract_version' not in plan):
            ord_partitions = plan.get('ordinary_partitions')
            clippy_covered = (
                (plan.get('ordinary_clippy_group') == 'rust_baseline'
                 and plan.get('ordinary_controls_in_rust_baseline_version') == 1)
                or ord_partitions is None
                or (isinstance(ord_partitions, list)
                    and (ord_partitions == ['all'] or 'controls' in ord_partitions))
            )
            ord_covered = (
                plan.get('scope') in ('full', 'explicit-full')
                or (isinstance(plan.get('oasis7_required_packages'), list)
                    and profile in plan['oasis7_required_packages'])
            )
            ord_contract = plan.get('ordinary_execution_contract')
            contract_ok = (
                ord_contract is None
                or (isinstance(ord_contract, dict)
                    and ord_contract.get('mode') in ('artifact-v1', 'artifact-v2')
                    and profile not in (ord_contract.get('deferred_cases') or {}))
            )
            if clippy_covered and ord_covered and contract_ok:
                dedup_mode = 'ordinary'
    encoded = ';'.join(dict.fromkeys(','.join(fs) or '-' for fs in checks))
    print(profile + '|' + ('true' if expanded or extra else 'false') + '|' + ','.join(features) + '|' + encoded + '|' + dedup_mode + '|' + json_features_tier)
PY
  ) || return 2
  [[ -n "$selected" ]] || return 0
  while IFS='|' read -r profile expand_targets expanded_features wasm_checks dedup_mode json_features_tier; do
    [[ "${OASIS7_SUPPORT_CAPACITY:-0}" != 1 ]] || support_capacity_snapshot "profile-before:$profile"
    echo "+ support profile: $profile"
    complete_targets=false
    base_target_arg=--lib
    if [[ "$expand_targets" == true && -z "$expanded_features" ]]; then
      base_target_arg=--all-targets
    fi
    case "$profile" in
      action_seed_codegen)
        run_cargo test -p "$profile" --all-targets --locked
        run_cargo_clippy -p "$profile" --all-targets --locked
        if [[ "$json_features_tier" == required ]]; then
          run "$(cd "$driver_dir/.." && pwd)/tools/action_seed_codegen/check-json-features.py" --tier required
        elif [[ "$json_features_tier" == fast ]]; then
          OASIS7_ACTION_JSON_FEATURES_VERIFIED_TIER=fast \
            run "$(cd "$driver_dir/.." && pwd)/tools/action_seed_codegen/check-json-features.py"
        else
          OASIS7_ACTION_JSON_FEATURES_VERIFIED_TIER=full \
            run "$(cd "$driver_dir/.." && pwd)/tools/action_seed_codegen/check-json-features.py"
        fi
        complete_targets=true
        ;;
      oasis7_agent_api) run_signed_read_protocol_contract_tests; run_cargo_clippy -p "$profile" --all-targets
        if [[ "$base_target_arg" == --all-targets ]]; then
          run_cargo test -p "$profile" --all-targets
          run_cargo test -p "$profile" --doc
          complete_targets=true
        else
          run_cargo test -p "$profile"
        fi ;;
      oasis7_client_api)
        run_cargo test -p "$profile" "$base_target_arg"
        [[ "$base_target_arg" != --all-targets ]] || complete_targets=true
        ;;
      oasis7_proto)
        run_cargo test -p "$profile" "$base_target_arg"
        [[ "$base_target_arg" != --all-targets ]] || complete_targets=true
        run_cargo test -p oasis7_proto --locked --doc
        ;;
      oasis7_model_provider) run_cargo_clippy -p "$profile" --all-targets; run_cargo test -p "$profile" --all-targets; complete_targets=true ;;
      oasis7_agent_harness) run_cargo_clippy -p "$profile" --all-targets; run_cargo test -p "$profile" "$base_target_arg"; [[ "$base_target_arg" != --all-targets ]] || complete_targets=true ;;
      oasis7_browser_game_client)
        if [[ "$dedup_mode" == ordinary ]]; then
          echo "+ support profile deduplicated ordinary tests/clippy via oasis7_required + rust_baseline: $profile"
          run_cargo_clippy -p "$profile" --examples
        else
          run_cargo_clippy -p "$profile" --all-targets
          run_cargo test -p "$profile" "$base_target_arg"
          [[ "$base_target_arg" != --all-targets ]] || complete_targets=true
        fi
        ;;
      oasis7_game_client)
        if [[ "$dedup_mode" == ordinary ]]; then
          echo "+ support profile deduplicated ordinary tests/clippy via oasis7_required + rust_baseline: $profile"
          run_cargo_clippy -p "$profile" --examples
          run_cargo check -p "$profile" --no-default-features --all-targets --locked
          run_game_client_cli_contracts --skip-dev-test-cli
        else
          run_cargo_clippy -p "$profile" --all-targets
          run_cargo check -p "$profile" --no-default-features --all-targets --locked
          run_cargo test -p "$profile" "$base_target_arg"
          [[ "$base_target_arg" != --all-targets ]] || complete_targets=true
          run_game_client_cli_contracts
        fi
        ;;
      oasis7_dev_test_worker) run_dev_test_worker_checks; complete_targets=true ;;
      oasis7_wasm_executor)
        # Run the actual Linux worker binary, process/FD and regex integration
        # tests alongside the library tests in a single --all-targets pass.
        # This crate's sole nondefault feature is wasmtime, so this is the
        # complete feature/target matrix.
        run_cargo test -p "$profile" --features wasmtime --all-targets --locked
        complete_targets=true
        if [[ "$expanded_features" == "$profile/wasmtime" ]]; then expand_targets=false; fi
        ;;
      oasis7_client_storage|oasis7_signer_protocol) run_cargo_clippy -p "$profile" --all-targets; run_cargo test -p "$profile" "$base_target_arg"; [[ "$base_target_arg" != --all-targets ]] || complete_targets=true ;;
      oasis7_secure_envelope|oasis7_context) run_cargo test -p "$profile" --all-targets --locked; complete_targets=true ;;
      oasis7_local_signer)
        run_cargo test -p "$profile" "$base_target_arg"
        if [[ "$base_target_arg" == --all-targets ]]; then
          complete_targets=true
        else
          run_cargo test -p "$profile" --test context_cli --locked
        fi
        ;;
      wasm_build_suite|wasm_module_observe)
        if [[ "$base_target_arg" == --all-targets ]]; then
          OASIS7_WASM_BUILD_STD=0 run_cargo test -p "$profile" --all-targets
          OASIS7_WASM_BUILD_STD=0 run_cargo test -p "$profile" --doc
          complete_targets=true
        else
          OASIS7_WASM_BUILD_STD=0 run_cargo test -p "$profile"
        fi
        ;;
      pixel_world_bridge)
        if [[ "$dedup_mode" == pixel_group ]]; then
          echo "+ support profile deduplicated lib tests via pixel_world_bridge group: $profile"
        else
          run_cargo test -p "$profile" "$base_target_arg"
          [[ "$base_target_arg" != --all-targets ]] || complete_targets=true
        fi
        ;;
      *) run_cargo test -p "$profile" "$base_target_arg"; [[ "$base_target_arg" != --all-targets ]] || complete_targets=true ;;
    esac
    if [[ "$expand_targets" == true && ( -n "$expanded_features" || "$complete_targets" != true ) ]]; then
      # A new target must run even when this package has no tier features.
      # Reuse only actual same-combination all-targets tests, never Clippy.
      expanded_args=()
      if [[ -n "$expanded_features" ]]; then expanded_args=(--features "$expanded_features"); fi
      case "$profile" in
        wasm_build_suite|wasm_module_observe) OASIS7_WASM_BUILD_STD=0 run_cargo test -p "$profile" --all-targets "${expanded_args[@]}" ;;
        *) run_cargo test -p "$profile" --all-targets "${expanded_args[@]}" ;;
      esac
    fi
    run_support_wasm_checks "$profile" "$wasm_checks"
    [[ "${OASIS7_SUPPORT_CAPACITY:-0}" != 1 ]] || support_capacity_snapshot "profile-after:$profile"
    echo "+ support profile completed: $profile"
  done <<< "$selected"
}

run_rustsec_advisory_check() {
  run ./scripts/tests/check-rustsec-ignore-baseline.test.sh
  run ./scripts/check-rustsec-ignore-baseline.sh
  if [[ "${OASIS7_LOCAL_CHECK:-0}" == 1 ]]; then
    # Reuse the existing no-install guard and the version checked by preflight.
    run env CI=true CARGO_DENY_VERSION=0.19.9 ./scripts/ensure-cargo-deny.sh
  else
    run ./scripts/ensure-cargo-deny.sh
  fi
  run cargo deny --locked --all-features check bans
  if [[ "${OASIS7_RUSTSEC_ADVISORY_NON_BLOCKING:-0}" == 1 && "${tier:-required}" == required ]]; then
    local advisory_rc=0
    run cargo deny --locked --all-features check advisories || advisory_rc=$?
    if (( advisory_rc != 0 )); then
      echo "::warning title=RustSec advisory check failed (non-blocking in PR CI)::cargo deny --locked --all-features check advisories exited with ${advisory_rc}; PR CI does not block on RustSec advisories, full CI remains blocking" >&2
    fi
  else
    run cargo deny --locked --all-features check advisories
  fi
}

run_oasis7_llm_baseline_fixture_smoke() {
  run ./scripts/llm-baseline-fixture-smoke.sh
}

run_provider_remote_https_smoke() {
  run ./scripts/provider-remote-https/provider-bridge-contract-smoke.test.sh
}

run_parallel_contract_commands() {
  local env_var_name="$1" prefix="$2" collector_fn="$3"
  local max_jobs="${!env_var_name:-}"
  if [[ -z "$max_jobs" ]]; then
    if [[ "${OASIS7_LOCAL_CHECK:-0}" == 1 ]]; then
      max_jobs=1
    else
      max_jobs="$(nproc 2>/dev/null || getconf _NPROCESSORS_ONLN 2>/dev/null || echo 1)"
      if [[ "$max_jobs" =~ ^[0-9]+$ ]] && (( max_jobs > 4 )); then
        max_jobs=4
      fi
    fi
  fi
  if [[ ! "$max_jobs" =~ ^[0-9]+$ ]] || (( max_jobs < 1 )); then
    echo "invalid ${env_var_name}: $max_jobs" >&2
    return 2
  fi
  if (( max_jobs == 1 )); then
    local OASIS7_PARALLEL_CONTRACT_COLLECTING=1
    "$collector_fn"
    return $?
  fi

  local pool_tmp orig_run_def pool_total=0 worker_count w i rc first_rc=0 next_flush=0 alive
  local -a worker_pids=()
  pool_tmp="$(mktemp -d "${TMPDIR:-/tmp}/oasis7-${prefix}-contracts.XXXXXX")"
  orig_run_def="$(declare -f run)"
  run() {
    printf '%s\0' "$@" >"$pool_tmp/cmd-$pool_total"
    pool_total=$((pool_total + 1))
  }
  local OASIS7_PARALLEL_CONTRACT_COLLECTING=1
  "$collector_fn"
  eval "$orig_run_def"
  OASIS7_PARALLEL_CONTRACT_COLLECTING=0

  worker_count="$max_jobs"
  if (( pool_total < worker_count )); then
    worker_count="$pool_total"
  fi
  for (( w = 0; w < worker_count; w++ )); do
    (
      set +e
      local idx task_rc arg
      local -a cmd_args
      for (( idx = 0; idx < pool_total; idx++ )); do
        [[ ! -f "$pool_tmp/stop" ]] || exit 0
        mkdir "$pool_tmp/claim-$idx" 2>/dev/null || continue
        cmd_args=()
        while IFS= read -r -d '' arg; do
          cmd_args+=("$arg")
        done <"$pool_tmp/cmd-$idx"
        (
          set -euo pipefail
          run "${cmd_args[@]}"
        ) >"$pool_tmp/out-$idx" 2>"$pool_tmp/err-$idx"
        task_rc=$?
        printf '%s\n' "$task_rc" >"$pool_tmp/rc-$idx.tmp"
        mv "$pool_tmp/rc-$idx.tmp" "$pool_tmp/rc-$idx"
        if (( task_rc != 0 )); then
          : >"$pool_tmp/stop"
          exit 0
        fi
      done
    ) &
    worker_pids+=("$!")
  done

  while (( next_flush < pool_total )); do
    while (( next_flush < pool_total )) && [[ -f "$pool_tmp/rc-$next_flush" ]]; do
      cat "$pool_tmp/out-$next_flush"
      cat "$pool_tmp/err-$next_flush" >&2
      next_flush=$((next_flush + 1))
    done
    alive=0
    for pid in "${worker_pids[@]}"; do
      if kill -0 "$pid" 2>/dev/null; then
        alive=1
        break
      fi
    done
    (( alive == 1 )) || break
    sleep 0.05
  done

  for pid in "${worker_pids[@]}"; do
    wait "$pid" || first_rc=$?
  done

  for (( i = 0; i < pool_total; i++ )); do
    if [[ -f "$pool_tmp/rc-$i" ]]; then
      if (( i >= next_flush )); then
        cat "$pool_tmp/out-$i"
        cat "$pool_tmp/err-$i" >&2
      fi
      rc="$(<"$pool_tmp/rc-$i")"
      if (( rc != 0 && first_rc == 0 )); then
        first_rc="$rc"
      fi
    elif (( first_rc == 0 )); then
      echo "missing ${prefix} contract result for task $i" >&2
      first_rc=1
    fi
  done

  rm -rf "$pool_tmp"
  return "$first_rc"
}

run_doc_checker_contract_tests() {
  if [[ "${OASIS7_PARALLEL_CONTRACT_COLLECTING:-0}" != 1 ]]; then
    run_parallel_contract_commands OASIS7_DOC_CHECKER_CONTRACT_JOBS doc-checker run_doc_checker_contract_tests
    return $?
  fi
  run bash ./scripts/tests/doc-governance-check.test.sh
  run bash ./scripts/tests/testing-manual-active-contract.test.sh
  run_procedural_doc_contract scripts/tests/product-doc-content-check.test.py
  run_procedural_doc_contract scripts/tests/product-doc-governance-check.test.py
  run python3 ./scripts/tests/doc-governance-scope.test.py
  run_system_design_traceability_tests
  run bash ./scripts/tests/product-doc-content-callers.test.sh
  run python3 ./scripts/tests/doc-content-warnings.test.py
  run python3 ./scripts/tests/doc-core-content-check.test.py
  run python3 ./scripts/tests/resolve-product-doc-ci-range.test.py
  run bash ./scripts/tests/find-python-with-module.test.sh
  run python3 ./scripts/tests/document-corpus-inventory-check.test.py
}

run_procedural_doc_contract() {
  if [[ "${OASIS7_LOCAL_CHECK:-0}" == 1 ]]; then
    run python3 "${OASIS7_LOCAL_CHECK_COMMAND_RUNNER:-./scripts/ci-local-check-command.py}" --procedural-contract "$1"
  else
    run python3 "./$1"
  fi
}

run_cargo_tooling_baseline_contract_tests() {
  run python3 ./scripts/tests/ci-bin-ownership.test.py
  run bash ./scripts/tests/cargo-dev-windows-toolchain.test.sh
  run bash ./scripts/tests/cargo-dev-worktree-isolation.test.sh
  run bash ./scripts/tests/new-task-worktree.test.sh
  run bash ./scripts/tests/check-launcher-p2p-dependency-surface.test.sh
  run python3 ./scripts/governance/ci_architecture/test_ci_architecture.py
}

run_cargo_tooling_contract_tests() {
  run_cargo_tooling_baseline_contract_tests
  run python3 ./scripts/tests/runtime-module-routing-perf-harness.test.py
  run bash ./scripts/tests/cargo-dev-lib.test.sh
  run bash ./scripts/tests/check-standalone-tool-lockfiles.test.sh
  run ./scripts/check-standalone-tool-lockfiles.sh
}

run_engineering_telemetry_contract_tests() {
  # Register before the feature lands; a partial installation must fail closed.
  local path present=0
  local paths=(
    scripts/engineering_telemetry.py
    scripts/engineering_telemetry_adapters.py
    scripts/tests/fixtures/engineering-telemetry/input.json
    scripts/tests/test_engineering_telemetry.py
    scripts/tests/test_engineering_telemetry_adapters.py
  )
  for path in "${paths[@]}"; do
    if [[ -e "$path" || -L "$path" ]]; then present=1; fi
  done
  if [[ "$present" == 0 ]]; then
    echo "engineering telemetry contracts: not introduced; no tests run"
    return 0
  fi
  for path in "${paths[@]}"; do
    if [[ ! -f "$path" || -L "$path" ]]; then
      echo "engineering telemetry requires a regular source, fixture and test file: $path" >&2
      return 1
    fi
  done
  run python3 - <<'PY_TELEMETRY'
import unittest

import sys

class ContractResult(unittest.TextTestResult):
    def __init__(self, *args, **kwargs):
        super().__init__(*args, **kwargs)
        self.passed_suites = set()
        self.current_suite = None

    def addSuccess(self, test):
        super().addSuccess(test)
        self.passed_suites.add(self.current_suite)

class ContractSuite(unittest.TestSuite):
    def __init__(self, name, tests):
        super().__init__([tests])
        self.name = name

    def run(self, result, debug=False):
        result.current_suite = self.name
        return super().run(result, debug)

names = ('test_engineering_telemetry.py', 'test_engineering_telemetry_adapters.py')
suite = unittest.TestSuite()
for name in names:
    tests = unittest.defaultTestLoader.discover('scripts/tests', pattern=name)
    if tests.countTestCases() == 0:
        raise SystemExit('engineering telemetry: no tests in ' + name)
    suite.addTest(ContractSuite(name, tests))

result = unittest.TextTestRunner(verbosity=2, resultclass=ContractResult).run(suite)
missing = [name for name in names if name not in result.passed_suites]
for name in missing:
    print('engineering telemetry: no passing tests in ' + name, file=sys.stderr)
raise SystemExit(bool(missing) or not result.wasSuccessful())
PY_TELEMETRY
}

run_workflow_governance_baseline_contract_tests() {
  run python3 ./scripts/tests/test_stage_s1_memory_sample.py
  run node ./scripts/tests/cache-permission-probe.test.cjs
  run bash ./scripts/tests/plan-wasm-determinism-scope.test.sh
  run bash ./scripts/tests/ensure-wasm-bindgen-cli.test.sh
  run bash ./scripts/tests/rust-full-tier-trunk-prerequisite-contract.test.sh
  run bash ./scripts/tests/worktree-gc-report.test.sh
  run python3 ./scripts/tests/resource-cleanup-executor.test.py
  run python3 ./scripts/ci-contract-jobs.py --check
}

run_workflow_governance_operational_contract_tests() {
  run python3 ./scripts/security/codeql-rust-production.test.py
  run python3 ./scripts/security/codeql-plan.test.py
  run python3 ./scripts/security/codeql-workflow.test.py
  run python3 ./scripts/security/codeql-rust-model-diagnostic.test.py
  run python3 ./scripts/security/viewer-browser-install-diagnostic.test.py
  run python3 ./scripts/security/test_check_pr_boundaries.py
}

_collect_workflow_governance_remaining_parallel_tests() {
  run_workflow_governance_operational_contract_tests
  run_workflow_governance_baseline_contract_tests
  run python3 ./scripts/tests/package-source-plan.test.py
  run python3 ./scripts/tests/safe-git-archive.test.py
}

run_workflow_governance_remaining_contract_tests() {
  run_engineering_telemetry_contract_tests
  if declare -F run_parallel_contract_commands >/dev/null && declare -F _collect_workflow_governance_remaining_parallel_tests >/dev/null; then
    run_parallel_contract_commands OASIS7_WORKFLOW_GOVERNANCE_REMAINING_JOBS workflow-governance-remaining _collect_workflow_governance_remaining_parallel_tests
    return $?
  fi
  run_workflow_governance_baseline_contract_tests
  run_workflow_governance_operational_contract_tests
  run python3 ./scripts/tests/package-source-plan.test.py
  run python3 ./scripts/tests/safe-git-archive.test.py
}

run_workflow_governance_contract_tests() {
  run python3 - "$repo_root" "${required_plan:-}" "${RUNNER_TEMP:-}" <<'PY_WORKFLOW_GOV' || return $?
from concurrent.futures import ThreadPoolExecutor, as_completed
import json, os, subprocess, sys, threading
from pathlib import Path

root = Path(sys.argv[1]).resolve()
plan_arg = sys.argv[2] if len(sys.argv) > 2 else ''
rtemp_arg = sys.argv[3] if len(sys.argv) > 3 else ''
cfg = json.loads((root / 'scripts/ci-required-scope.json').read_text(encoding='utf-8'))
paths = list(cfg.get('workflow_governance_python_tests', ()))
if not paths:
    raise SystemExit('invalid empty workflow_governance_python_tests inventory')
seen = set(paths)
def _add_valid_test(rel):
    if (isinstance(rel, str) and rel not in seen and rel.startswith(('scripts/', 'crates/'))
            and rel.endswith('.test.py') and '..' not in rel.split('/') and '\\' not in rel
            and (root / rel).is_file()):
        paths.append(rel)
        seen.add(rel)
for spec in (cfg.get('python_control_contracts') or {}).values():
    if isinstance(spec, dict) and spec.get('group') == 'workflow_governance':
        for t in (spec.get('tests') or ()):
            _add_valid_test(t)
plan_candidates = []
if plan_arg:
    plan_candidates.append(Path(plan_arg))
if rtemp_arg:
    plan_candidates.extend((Path(rtemp_arg) / 'ci-control-selection' / 'selection.json', Path(rtemp_arg) / 'selection.json'))
for pc in plan_candidates:
    if pc.is_file():
        try:
            pdoc = json.loads(pc.read_text(encoding='utf-8'))
        except ValueError:
            pdoc = {}
        pct = pdoc.get('python_control_tests')
        if isinstance(pct, dict):
            for tlist in pct.values():
                if isinstance(tlist, list):
                    for t in tlist:
                        _add_valid_test(t)
        break
workers = 1 if os.environ.get('OASIS7_LOCAL_CHECK') == '1' else min(max(os.cpu_count() or 2, 2), 8, len(paths))
if workers <= 1:
    for rel in paths:
        comp = subprocess.run([sys.executable, str(root / rel)], cwd=root)
        if comp.returncode != 0:
            raise SystemExit(comp.returncode if comp.returncode > 0 else 128 - comp.returncode)
else:
    stop_event = threading.Event()
    results = {}
    def _invoke(idx, rel):
        if stop_event.is_set():
            return
        comp = subprocess.run([sys.executable, str(root / rel)], cwd=root, capture_output=True, text=True)
        results[idx] = comp
        if comp.returncode != 0:
            stop_event.set()
    with ThreadPoolExecutor(max_workers=workers) as pool:
        futs = [pool.submit(_invoke, i, rel) for i, rel in enumerate(paths)]
        for fut in as_completed(futs):
            fut.result()
    first_err = None
    for i, rel in enumerate(paths):
        comp = results.get(i)
        if comp is None:
            continue
        if comp.stdout:
            sys.stdout.write(comp.stdout)
        if comp.stderr:
            sys.stderr.write(comp.stderr)
        if comp.returncode != 0 and first_err is None:
            first_err = comp.returncode if comp.returncode > 0 else 128 - comp.returncode
    sys.stdout.flush()
    sys.stderr.flush()
    if first_err is not None:
        raise SystemExit(first_err)
PY_WORKFLOW_GOV
  run_workflow_governance_remaining_contract_tests
}

run_packaging_artifact_contract_tests() {
  run bash ./scripts/tests/build-wasm-module.test.sh
  run python3 ./scripts/tests/package-source-plan.test.py
  run python3 ./scripts/tests/package-release-version.test.py
  run python3 ./scripts/tests/safe-git-archive.test.py
  run bash ./scripts/tests/native-packaging-contract.test.sh
  run bash ./scripts/tests/packaging-artifact-size-contract.test.sh
  run bash ./scripts/tests/package-workflow-cache-reuse-contract.test.sh
  run python3 ./scripts/tests/package-ecs.test.py
  run python3 ./scripts/tests/ecs-preview-release.test.py
  run python3 ./scripts/tests/ecs-preview-update.test.py
  run python3 ./scripts/tests/ecs-preview-install.test.py
  run python3 ./scripts/tests/ecs-preview-compatibility.test.py
  run python3 ./scripts/tests/ci-ecs-cache.test.py
  run python3 ./scripts/tests/package-ecs-resource-monitor.test.py
  run bash ./scripts/tests/copy-viewer-web-dist.test.sh
}

run_packaging_contract_tests() {
  if [[ "${OASIS7_PARALLEL_CONTRACT_COLLECTING:-0}" != 1 ]] && declare -F run_parallel_contract_commands >/dev/null; then
    run_parallel_contract_commands OASIS7_PACKAGING_CONTRACT_JOBS packaging run_packaging_contract_tests
    return $?
  fi
  run_packaging_artifact_contract_tests
  run python3 ./scripts/ci-local-signer-tests.py
}

run_operational_identity_contract_tests() {
  run python3 ./scripts/tests/p2p-public-testnet-full-network-clean-room-adapter.test.py
  run python3 ./scripts/tests/p2p-public-testnet-full-network-clean-room-adapter-core-part1.test.py
  run python3 ./scripts/tests/p2p-public-testnet-full-network-clean-room-adapter-core-part2.test.py
  run python3 ./scripts/tests/p2p-public-testnet-full-network-clean-room-adapter-boundaries.test.py
  run python3 ./scripts/tests/p2p-public-testnet-full-network-clean-room-adapter-formal-findings.test.py
  run python3 ./scripts/tests/p2p-public-testnet-full-network-clean-room-adapter-storage-adapter-red.test.py
  run python3 ./scripts/tests/p2p-public-testnet-full-network-clean-room-adapter-storage-red.test.py
  run python3 ./scripts/tests/p2p-public-testnet-full-network-clean-room-adapter-adversarial-part1.test.py
  run python3 ./scripts/tests/p2p-public-testnet-full-network-clean-room-adapter-adversarial-part2.test.py
  run python3 ./scripts/tests/p2p-public-testnet-full-network-clean-room-adapter-adversarial-part3.test.py
  run python3 ./scripts/tests/p2p-public-testnet-full-network-clean-room-adapter-blockchain-p1.test.py
  run python3 ./scripts/tests/p2p-public-testnet-full-network-clean-room.test.py
  run python3 ./scripts/tests/p2p-public-testnet-identity-v2-cli-bridge.test.py
  run python3 ./scripts/tests/p2p-public-testnet-identity-v2-signing-tool.test.py
  run python3 ./scripts/tests/p2p-public-testnet-identity-v2-evidence-aggregate.test.py
  run python3 ./scripts/tests/p2p-public-testnet-peer-registry.test.py
}

run_operational_node_contract_tests() {
  run bash ./scripts/tests/traffic-monitor-summary.test.sh
  run bash ./scripts/tests/p2p-real-env-observability-monitor.test.sh
  run ./scripts/tests/game-world-state-sync-commit-module-required.test.sh
  run ./scripts/tests/state-sync-closure-evidence-template.test.sh
  run ./scripts/tests/s10-five-node-game-soak-summary.test.sh
  run ./scripts/tests/release-gate-bash-preflight.test.sh
  run bash ./scripts/release-candidate-bundle-smoke.sh
  run python3 ./scripts/tests/release-web-startup.test.py
  run bash ./scripts/tests/p2p-public-testnet-local-observer-sync.test.sh
  run bash ./scripts/tests/build-game-launcher-bundle-dev-cache.test.sh
  run bash ./scripts/tests/build-game-launcher-bundle-ops-default.test.sh
  run bash ./scripts/tests/build-game-launcher-bundle-macos-bash3.test.sh
  run bash ./scripts/tests/testnet-packages-linux-bundle-bootstrap-contract.test.sh
  run bash ./scripts/tests/testnet-packages-windows-governed-closure.test.sh
  run_provider_remote_https_smoke
  run bash ./scripts/tests/p2p-public-testnet-bootstrap-fresh-validator-host.test.sh
  run bash ./scripts/tests/p2p-public-testnet-service-readback.test.sh
  run bash ./scripts/tests/p2p-public-testnet-package-node-upgrade.test.sh
  run bash ./scripts/tests/p2p-public-testnet-package-node-operation-transaction.test.sh
  run bash ./scripts/tests/p2p-public-testnet-package-node-upgrade-health.test.sh
  run bash ./scripts/tests/p2p-public-testnet-package-node-upgrade-order.test.sh
  run bash ./scripts/tests/p2p-public-testnet-package-node-upgrade-rollback-contract.test.sh
  run bash ./scripts/tests/p2p-observer-checkpoint-closure-probe.test.sh
  run python3 ./scripts/tests/p2p-observer-checkpoint-closure-probe-safety.test.py
}

run_operational_contract_tests() {
  local max_jobs="${OASIS7_OPERATIONAL_CONTRACT_JOBS:-}"
  if [[ -z "$max_jobs" ]]; then
    if [[ "${OASIS7_LOCAL_CHECK:-0}" == 1 ]]; then
      max_jobs=1
    else
      max_jobs="$(nproc 2>/dev/null || getconf _NPROCESSORS_ONLN 2>/dev/null || echo 1)"
      if [[ "$max_jobs" =~ ^[0-9]+$ ]] && (( max_jobs > 4 )); then
        max_jobs=4
      fi
    fi
  fi
  if [[ ! "$max_jobs" =~ ^[0-9]+$ ]] || (( max_jobs < 1 )); then
    echo "invalid OASIS7_OPERATIONAL_CONTRACT_JOBS: $max_jobs" >&2
    return 2
  fi
  if (( max_jobs == 1 )); then
    run python3 ./scripts/tests/oasis7-runtime-finality-baseline.test.py
    run_operational_identity_contract_tests
    run_operational_node_contract_tests
    return 0
  fi

  local op_tmp orig_run_def op_total=0 worker_count w i rc first_rc=0 next_flush=0 alive
  local -a worker_pids=()
  op_tmp="$(mktemp -d "${TMPDIR:-/tmp}/oasis7-op-contracts.XXXXXX")"
  orig_run_def="$(declare -f run)"
  run() {
    printf '%s\0' "$@" >"$op_tmp/cmd-$op_total"
    op_total=$((op_total + 1))
  }
  run_operational_identity_contract_tests
  run python3 ./scripts/tests/oasis7-runtime-finality-baseline.test.py
  run_operational_node_contract_tests
  eval "$orig_run_def"

  worker_count="$max_jobs"
  if (( op_total < worker_count )); then
    worker_count="$op_total"
  fi
  for (( w = 0; w < worker_count; w++ )); do
    (
      set +e
      local idx task_rc arg
      local -a cmd_args
      for (( idx = 0; idx < op_total; idx++ )); do
        [[ ! -f "$op_tmp/stop" ]] || exit 0
        mkdir "$op_tmp/claim-$idx" 2>/dev/null || continue
        cmd_args=()
        while IFS= read -r -d '' arg; do
          cmd_args+=("$arg")
        done <"$op_tmp/cmd-$idx"
        (
          set -euo pipefail
          run "${cmd_args[@]}"
        ) >"$op_tmp/out-$idx" 2>"$op_tmp/err-$idx"
        task_rc=$?
        printf '%s\n' "$task_rc" >"$op_tmp/rc-$idx.tmp"
        mv "$op_tmp/rc-$idx.tmp" "$op_tmp/rc-$idx"
        if (( task_rc != 0 )); then
          : >"$op_tmp/stop"
          exit 0
        fi
      done
    ) &
    worker_pids+=("$!")
  done

  while (( next_flush < op_total )); do
    while (( next_flush < op_total )) && [[ -f "$op_tmp/rc-$next_flush" ]]; do
      cat "$op_tmp/out-$next_flush"
      cat "$op_tmp/err-$next_flush" >&2
      next_flush=$((next_flush + 1))
    done
    alive=0
    for pid in "${worker_pids[@]}"; do
      if kill -0 "$pid" 2>/dev/null; then
        alive=1
        break
      fi
    done
    (( alive == 1 )) || break
    sleep 0.05
  done

  for pid in "${worker_pids[@]}"; do
    wait "$pid" || first_rc=$?
  done

  for (( i = 0; i < op_total; i++ )); do
    if [[ -f "$op_tmp/rc-$i" ]]; then
      if (( i >= next_flush )); then
        cat "$op_tmp/out-$i"
        cat "$op_tmp/err-$i" >&2
      fi
      rc="$(<"$op_tmp/rc-$i")"
      if (( rc != 0 && first_rc == 0 )); then
        first_rc="$rc"
      fi
    elif (( first_rc == 0 )); then
      echo "missing operational contract result for task $i" >&2
      first_rc=1
    fi
  done

  rm -rf "$op_tmp"
  return "$first_rc"
}



run_all_required_gate_capability_contract_tests() {
  run_doc_checker_contract_tests
  run_cargo_tooling_contract_tests
  run_workflow_governance_contract_tests
  run_packaging_contract_tests
  run_operational_contract_tests

  run_codex_agent_config_validation
  run_compile_metrics_contract_tests
  run bash ./scripts/tests/viewer-performance-report-only-contract.test.sh
}

run_provider_bridge_live_gate() {
  run ./scripts/provider-remote-https/provider-bridge-live-gate.sh
}

run_oasis7_viewer_software_safe_feedback_contract_tests() {
  run ./scripts/tests/viewer-dependency-preflight.test.sh
  run bash ./scripts/tests/ensure-wasm-bindgen-cli.test.sh
  viewer_dependency_preflight "$repo_root" test
  run npm --prefix crates/oasis7_viewer run test:frontend-structure
  if [[ "${OASIS7_LOCAL_CHECK:-0}" == 1 ]]; then
    run node --test --test-reporter=tap crates/oasis7_viewer/scripts/software-safe-feedback-contract.test.mjs
    run node --test --test-reporter=tap crates/oasis7_viewer/scripts/gameplay-attraction-scenario.test.mjs
  else
    run npm --prefix crates/oasis7_viewer run test:feedback-contract
    run node crates/oasis7_viewer/scripts/gameplay-attraction-scenario.test.mjs
  fi
  run python3 scripts/tests/test_industrial_starter_evidence.py
  run ./scripts/tests/copy-viewer-web-dist.test.sh
  run ./scripts/agent-browser-viewer-dist-freshness-test.sh
  run bash ./scripts/tests/agent-browser-lifecycle-contract.test.sh
  run bash ./scripts/tests/viewer-prompt-control-regression.test.sh
  run bash ./scripts/tests/viewer-prompt-control-race.test.sh
  run bash ./scripts/tests/viewer-prompt-control-race-identity.test.sh
  if [[ "${OASIS7_LOCAL_CHECK:-0}" == 1 ]]; then
    run node --test --test-reporter=tap crates/oasis7_viewer/scripts/agent-browser-visual-runner-lifecycle.test.mjs
  else
    run node --test crates/oasis7_viewer/scripts/agent-browser-visual-runner-lifecycle.test.mjs
  fi
  run ./scripts/tests/bundle-freshness-lib.test.sh
  if [[ "${1:-}" != --source-only ]]; then
    run npm --prefix crates/oasis7_viewer run test:ui
  fi
}

resolve_oasis7_viewer_js_tiers() {
  if [[ "${tier:-required}" != required || "${OASIS7_FORCE_FULL_VIEWER_TIER:-0}" == 1 ]]; then
    printf 'full|full||\n'
    return 0
  fi
  if [[ "${OASIS7_LOCAL_CHECK:-0}" == 1 ]]; then
    if [[ "${OASIS7_LOCAL_ALLOW_REQUIRED_VIEWER_TIER:-0}" != 1 ]]; then
      printf 'full|full||\n'
      return 0
    fi
  elif [[ "${GITHUB_ACTIONS:-}" != true || "${CI_SCOPE:-}" != targeted ]]; then
    printf 'full|full||\n'
    return 0
  fi
  local resolved
  if ! resolved="$("${OASIS7_VIEWER_TIER_PYTHON:-python3}" - "$driver_dir" "$repo_root" <<'PY_VIEWER_TIER'
import importlib.util
import json
import os
from pathlib import Path
import re
import subprocess
import sys

driver_dir = Path(sys.argv[1]).resolve()
git_root = Path(sys.argv[2]).resolve()
FULL = 'full|full||'
sha_re = re.compile(r'^[0-9a-fA-F]{40}$')


def valid_oid(val):
    return isinstance(val, str) and bool(sha_re.fullmatch(val)) and val != '0' * 40


def git_out(args):
    return subprocess.check_output(
        ['git', '-C', str(git_root), '-c', 'core.quotePath=false', *args],
        stderr=subprocess.DEVNULL,
    )


def is_ancestor(older, newer):
    return subprocess.run(
        ['git', '-C', str(git_root), 'merge-base', '--is-ancestor', older, newer],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    ).returncode == 0


try:
    runner_env = os.environ.get('OASIS7_LOCAL_CHECK_COMMAND_RUNNER', '')
    helper = Path(runner_env) if runner_env else (driver_dir / 'ci-local-check-command.py')
    if not helper.is_file():
        print(FULL)
        raise SystemExit(0)
    spec = importlib.util.spec_from_file_location('viewer_tier_helper', helper)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)

    local_check = os.environ.get('OASIS7_LOCAL_CHECK') == '1'
    base_ref = os.environ.get('OASIS7_PRODUCT_DOC_BASE', '').strip().lower()
    head_ref = os.environ.get('OASIS7_PRODUCT_DOC_HEAD', '').strip().lower()
    if not (valid_oid(base_ref) and valid_oid(head_ref)):
        print(FULL)
        raise SystemExit(0)

    changed = set()
    if local_check:
        if os.environ.get('OASIS7_LOCAL_ALLOW_REQUIRED_VIEWER_TIER') != '1':
            print(FULL)
            raise SystemExit(0)
        if not is_ancestor(base_ref, head_ref):
            print(FULL)
            raise SystemExit(0)
        git_queries = (
            ['diff', '--name-only', '--no-renames', '-z', base_ref, head_ref, '--'],
            ['diff', '--name-only', '--no-renames', '--cached', '-z', head_ref, '--'],
            ['diff', '--name-only', '--no-renames', '-z', '--'],
            ['ls-files', '--others', '--exclude-standard', '-z'],
        )
    else:
        if os.environ.get('GITHUB_ACTIONS') != 'true' or os.environ.get('CI_SCOPE') != 'targeted':
            print(FULL)
            raise SystemExit(0)
        actual_head = git_out(['rev-parse', '--verify', 'HEAD^{commit}']).decode('utf-8', errors='replace').strip().lower()
        if actual_head != head_ref:
            print(FULL)
            raise SystemExit(0)
        event_name = os.environ.get('GITHUB_EVENT_NAME', '')
        event_path = os.environ.get('GITHUB_EVENT_PATH', '')
        if not event_path or not Path(event_path).is_file():
            print(FULL)
            raise SystemExit(0)
        event = json.loads(Path(event_path).read_text(encoding='utf-8'))
        if not isinstance(event, dict):
            print(FULL)
            raise SystemExit(0)
        if event_name == 'pull_request':
            pr = event.get('pull_request')
            if not isinstance(pr, dict) or not isinstance(pr.get('head'), dict) or not isinstance(pr.get('base'), dict):
                print(FULL)
                raise SystemExit(0)
            pr_base = str(pr['base'].get('sha', '')).lower()
            source_ref = str(pr['head'].get('sha', '')).lower()
            if not (valid_oid(pr_base) and valid_oid(source_ref)):
                print(FULL)
                raise SystemExit(0)
            parents = git_out(['show', '-s', '--format=%P', head_ref]).decode('utf-8', errors='replace').lower().split()
            if len(parents) != 2 or parents[1] != source_ref:
                print(FULL)
                raise SystemExit(0)
            target_ref = parents[0]
            if not (is_ancestor(base_ref, target_ref) and is_ancestor(pr_base, target_ref)):
                print(FULL)
                raise SystemExit(0)
            bases = git_out(['merge-base', '--all', target_ref, source_ref]).decode('utf-8', errors='replace').lower().split()
            if len(bases) != 1 or not valid_oid(bases[0]):
                print(FULL)
                raise SystemExit(0)
            source_base = bases[0]
            git_queries = (
                ['diff', '--name-only', '--no-renames', '-z', source_base, source_ref, '--'],
                ['diff', '--name-only', '--no-renames', '-z', target_ref, head_ref, '--'],
            )
        elif event_name == 'push':
            before_ref = str(event.get('before', '')).lower()
            after_ref = str(event.get('after', '')).lower()
            if not (valid_oid(before_ref) and valid_oid(after_ref)) or after_ref != head_ref:
                print(FULL)
                raise SystemExit(0)
            if not (is_ancestor(base_ref, before_ref) and is_ancestor(base_ref, head_ref)):
                print(FULL)
                raise SystemExit(0)
            git_queries = (
                ['diff', '--name-only', '--no-renames', '-z', base_ref, head_ref, '--'],
            )
        else:
            print(FULL)
            raise SystemExit(0)

    for query in git_queries:
        raw_out = git_out(query)
        for entry in raw_out.split(b'\0'):
            if entry:
                changed.add(entry.decode('utf-8', errors='surrogateescape'))
    if not changed:
        print(FULL)
        raise SystemExit(0)
    raw_policy_changed = (
        os.environ.get('OASIS7_CI_TEST_POLICY_CHANGED')
        if 'OASIS7_CI_TEST_POLICY_CHANGED' in os.environ
        else os.environ.get('CI_TEST_POLICY_CHANGED', '')
    ).strip().lower()
    if raw_policy_changed in ('1', 'true'):
        test_policy_changed = True
    elif raw_policy_changed in ('0', 'false'):
        test_policy_changed = False
    elif raw_policy_changed != '':
        print(FULL)
        raise SystemExit(0)
    elif not local_check and any(p.replace('\\', '/').endswith('.rs') for p in changed):
        # Under scope=targeted, plan-rust-required-scope.py can set
        # test_policy_changed=true on .rs #[test]/#[ignore]/target changes
        # without exporting selection.json to viewer-js-required. Fail closed.
        test_policy_changed = True
    else:
        test_policy_changed = False
    tiers = mod.resolve_viewer_js_tiers(
        {'scope': 'targeted', 'test_policy_changed': test_policy_changed, 'execution_profile': 'pr-fast'},
        changed,
    )
    print(f"{tiers['orthogonal']}|{tiers['bfr']}|{mod.REQUIRED_VIEWER_BFR_CASES_CSV}|{mod.REQUIRED_VIEWER_BFR_VIEWPORTS_CSV}")
except Exception:
    print(FULL)
PY_VIEWER_TIER
)"; then
    printf 'full|full||\n'
    return 0
  fi
  case "$resolved" in
    full\|full\|*|full\|required\|*|deferred\|full\|*|deferred\|required\|*)
      printf '%s\n' "$resolved"
      ;;
    *)
      printf 'full|full||\n'
      ;;
  esac
}

run_oasis7_viewer_software_safe_build() {
  if [[ "${1:-}" == --with-ui ]]; then
    run_oasis7_viewer_software_safe_build_with_ui
  else
    run ./scripts/build-viewer-software-safe.sh
  fi
}

run_oasis7_viewer_software_safe_build_with_ui() {
  # UI reads source/fixtures; the build alone writes the generated bundle/dist.
  # Supervise their shared process tree so failure, cancellation, or leftover
  # descendants cannot cross the browser-security build barrier.
  local supervisor=(run "$ci_python")
  # The inner run calls record the actual UI and build commands. Recording the
  # orchestration process as a second test command would count the UI twice.
  if [[ "${OASIS7_LOCAL_CHECK:-0}" == 1 ]]; then supervisor=("$ci_python"); fi
  "${supervisor[@]}" - "$driver_dir" "$repo_root" <<'PY_VIEWER_PARALLEL'
import os
from pathlib import Path
import sys
import tempfile

driver, root = map(Path, sys.argv[1:])
sys.path.insert(0, str(driver))
from ci_process_runner import run

command = ['bash', '-c', '''set -euo pipefail
driver_dir="$1"; repo_root="$2"; ci_python="$3"
source "$driver_dir/ci-tests.sh"
ui_args=()
if [[ "${OASIS7_LOCAL_CHECK:-0}" == 1 ]]; then ui_args=(-- --reporter=tap-flat); fi
run npm --prefix crates/oasis7_viewer run test:ui "${ui_args[@]}" &
ui_pid=$!
run_oasis7_viewer_software_safe_build &
build_pid=$!
wait "$ui_pid"
wait "$build_pid"
''', 'viewer-ui-and-build', str(driver), str(root), sys.executable]
with tempfile.TemporaryDirectory(prefix='oasis7-viewer-checks-') as temporary:
    result = run(command, root, os.environ, 'viewer_js_required', 'ui-and-production-build',
                 Path(temporary) / 'results.jsonl', timeout_seconds=2400)
if not result['passed']:
    raise SystemExit(1)
PY_VIEWER_PARALLEL
  local orthogonal_tier _unused_bfr _unused_cases _unused_viewports
  IFS='|' read -r orthogonal_tier _unused_bfr _unused_cases _unused_viewports <<< "$(resolve_oasis7_viewer_js_tiers)"
  if [[ "$orthogonal_tier" == deferred ]]; then
    echo "+ viewer_js_required: deferring orthogonal native fixture builds and browser-orthogonal suites to full CI"
  else
    run env -u RUSTC_WRAPPER cargo build --locked -p oasis7_browser_game_client --example orthogonal_browser_fixture --example orthogonal_session_fixture
    run env -u RUSTC_WRAPPER cargo build --locked -p oasis7_world_service --no-default-features --example orthogonal_browser_blob_fixture
    run node --test --test-reporter=tap crates/oasis7_viewer/scripts/browser-orthogonal-outbox.test.mjs crates/oasis7_viewer/scripts/browser-orthogonal-sender.test.mjs crates/oasis7_viewer/scripts/browser-orthogonal-session.test.mjs crates/oasis7_viewer/scripts/browser-orthogonal-blob.test.mjs
  fi
}

run_pixel_world_bridge_lib_tests() {
  run_cargo test -p pixel_world_bridge --lib
}

run_pixel_world_bridge_wasm_check() {
  run_cargo check -p pixel_world_bridge --target wasm32-unknown-unknown
}

run_oasis7_viewer_browser_functional_regression() {
  local _unused_orth bfr_tier bfr_cases bfr_viewports
  local -a bfr_tier_args=()
  IFS='|' read -r _unused_orth bfr_tier bfr_cases bfr_viewports <<< "$(resolve_oasis7_viewer_js_tiers)"
  if [[ "$bfr_tier" == required && -n "$bfr_cases" && -n "$bfr_viewports" ]]; then
    bfr_tier_args=(--cases "$bfr_cases" --viewports "$bfr_viewports")
  fi
  if [[ "${OASIS7_LOCAL_CHECK:-0}" == 1 ]]; then
    # The production bundle belongs to the completed real build above. Build
    # only its test-mode counterpart and let every browser consumer reuse it.
    run npm --prefix crates/oasis7_viewer run build:viewer:bundle -- --mode visual-test
    run node crates/oasis7_viewer/scripts/browser-functional-regression.mjs --skip-build "${bfr_tier_args[@]}"
  else
    AGENT_BROWSER_BIN="${AGENT_BROWSER_BIN:-agent-browser}" run node crates/oasis7_viewer/scripts/browser-functional-regression.mjs "${bfr_tier_args[@]}"
  fi
}

run_oasis7_viewer_visual_test_build() {
  local bindgen_bin
  local bindgen_args=(--print-bin)
  if [[ "${OASIS7_LOCAL_CHECK:-0}" == 1 ]]; then bindgen_args+=(--check); fi
  bindgen_bin="$(./scripts/ensure-wasm-bindgen-cli.sh "${bindgen_args[@]}")"
  run env WASM_BINDGEN_BIN="$bindgen_bin" npm --prefix crates/oasis7_viewer run build:viewer:visual-test
}

run_oasis7_viewer_canonical_compiled_http_smoke() {
  # Run after all release/browser consumers; the opt-in conversion deliberately
  # removes old aliases from the existing REAL compiled release dist. This
  # verifies actual produced bytes, not the stub used by local HTTP fixtures.
  local release_dist="$repo_root/crates/oasis7_viewer/dist"
  if [[ "${OASIS7_LOCAL_CHECK:-0}" == 1 ]]; then
    release_dist="$(node "$repo_root/crates/oasis7_viewer/scripts/viewer-local-output.mjs" dist release)" || return
  fi
  run ./scripts/build-viewer-software-safe.sh --canonical-only
  run python3 scripts/tests/release-web-startup.test.py --compiled-viewer-dist "$release_dist"
}

run_oasis7_viewer_performance_smoke_report_only() {
  run ./scripts/viewer-performance-report-only.sh
}

run_hosted_account_local_smoke() {
  run bash ./scripts/hosted-account-staging-smoke.sh --mode local
}

run_codex_agent_config_validation() {
  run python3 ./scripts/validate-codex-agent-config.py
}

run_compile_metrics_contract_tests() {
  if [[ "${OASIS7_PARALLEL_CONTRACT_COLLECTING:-0}" != 1 ]]; then
    run_parallel_contract_commands OASIS7_COMPILE_METRICS_CONTRACT_JOBS compile-metrics run_compile_metrics_contract_tests
    return $?
  fi
  run bash ./scripts/tests/ci-compile-metrics-contract.test.sh
  run python3 ./scripts/tests/ci-ecs-cache.test.py
}

run_oasis7_client_launcher_web_build() {
  echo "+ launcher_web retired (no-op compatibility stub)"
}

run_site_contract_tests() {
  run ./scripts/site-link-check.sh
  run ./scripts/site-homepage-claim-check.sh
  run ./scripts/site-manual-sync-check.sh
  run ./scripts/site-download-check.sh
  run bash ./scripts/tests/site-checks-contract.test.sh
  run env OASIS7_SITE_QA_HEADLESS=1 node ./scripts/tests/site-deck-security-browser.test.cjs
}

run_system_design_traceability_tests() {
  run_procedural_doc_contract scripts/tests/system-design-traceability-check.test.py
}



product_doc_range() {
  local base_oid="${OASIS7_PRODUCT_DOC_BASE:-}"
  local head_oid="${OASIS7_PRODUCT_DOC_HEAD:-}"
  if [[ -n "$base_oid" || -n "$head_oid" ]]; then
    [[ -n "$base_oid" && -n "$head_oid" ]] || {
      echo "product-doc-content: explicit base/head must be supplied together" >&2
      return 1
    }
    printf '%s\n%s\n' "$base_oid" "$head_oid"
    return 0
  fi
  if [[ -n "${GITHUB_EVENT_PATH:-}" ]]; then
    if [[ ! -f "$GITHUB_EVENT_PATH" ]]; then
      echo "product-doc-content: CI event path is missing or unreadable" >&2
      return 1
    fi
    python3 - "$GITHUB_EVENT_PATH" "${GITHUB_EVENT_NAME:-}" "${GITHUB_SHA:-}" <<'PY'
import json
import re
import sys

event_path, event_name, default_head = sys.argv[1:]
try:
    with open(event_path, encoding="utf-8") as handle:
        payload = json.load(handle)
except (OSError, ValueError) as exc:
    raise SystemExit(f"product-doc-content: malformed CI event: {exc}")
if event_name == "pull_request":
    base = ((payload.get("pull_request") or {}).get("base") or {}).get("sha")
    head = ((payload.get("pull_request") or {}).get("head") or {}).get("sha")
elif event_name == "push":
    base = payload.get("before")
    head = payload.get("after")
else:
    raise SystemExit(f"product-doc-content: unsupported CI event range: {event_name or '<empty>'}")
if not isinstance(base, str) or not isinstance(head, str) or not base or not head:
    raise SystemExit("product-doc-content: CI event did not provide both base/head OIDs")
if not re.fullmatch(r"[0-9a-fA-F]{40}", base) or not re.fullmatch(r"[0-9a-fA-F]{40}", head):
    raise SystemExit("product-doc-content: CI event base/head must be full 40-character OIDs")
print(base)
print(head)
PY
    return $?
  fi
  if [[ "${CI:-}" == "true" || "${GITHUB_ACTIONS:-}" == "true" ]]; then
    echo "product-doc-content: CI requires explicit base/head OIDs or a valid event payload" >&2
    return 1
  fi
}

run_product_doc_governance_check() {
  local range
  range="$(product_doc_range)" || return 1
  if [[ -n "$range" ]]; then
    local base_oid head_oid
    base_oid="$(printf '%s\n' "$range" | sed -n '1p')"
    head_oid="$(printf '%s\n' "$range" | sed -n '2p')"
    [[ -n "$base_oid" && -n "$head_oid" ]] || {
      echo "product-doc-content: event did not provide explicit base/head" >&2
      return 1
    }
    local corpus_args=()
    if [[ "$tier" != required || "${OASIS7_CI_PROFILE:-}" == periodic-full || "${OASIS7_CI_PROFILE:-}" == candidate-full ]]; then
      corpus_args=(--full-corpus)
    fi
    export OASIS7_PRODUCT_DOC_BASE="$base_oid" OASIS7_PRODUCT_DOC_HEAD="$head_oid"
    run ./scripts/doc-governance-check.sh "${corpus_args[@]}"
  else
    run ./scripts/doc-governance-check.sh --full-corpus
  fi
}

run_standalone_tool_lockfiles_checks() {
  run bash ./scripts/tests/check-standalone-tool-lockfiles.test.sh
  run ./scripts/check-standalone-tool-lockfiles.sh
}



run_required_gate_checks() {
  if [[ "${OASIS7_LOCAL_CHECK:-0}" != 1 && "${OASIS7_PARALLEL_CONTRACT_COLLECTING:-0}" != 1 ]] && declare -F run_parallel_contract_commands >/dev/null; then
    run_parallel_contract_commands OASIS7_REQUIRED_GATE_JOBS required-gate run_required_gate_checks
    return $?
  fi
  run ./scripts/tests/unified-world-code-terminology-scan.test.sh
  run_product_doc_governance_check
  run ./scripts/lint-skills.sh
  run ./scripts/check-windows-paths.sh
  run bash ./scripts/check-script-executable-bits.sh
  run python3 ./scripts/check-ci-scope-paths.py
  run python3 ./scripts/tests/check-governance-hygiene.test.py
  if [[ -n "${OASIS7_PRODUCT_DOC_BASE:-}" && -n "${OASIS7_PRODUCT_DOC_HEAD:-}" ]]; then
    run "$ci_python" -I "$driver_dir/check-governance-hygiene-whitespace.py" \
      "$OASIS7_PRODUCT_DOC_BASE" "$OASIS7_PRODUCT_DOC_HEAD"
  else
    run git diff --check
  fi
  if [[ "${OASIS7_LOCAL_CHECK:-0}" == 1 ]]; then
    # Keep each origin: a staged edit can be cancelled by the worktree.
    run git diff --check --no-ext-diff --no-textconv --cached
    run git diff --check --no-ext-diff --no-textconv
    run "$ci_python" - <<'PY_LOCAL_WHITESPACE'
import os
from pathlib import Path
import subprocess

paths = subprocess.check_output(['git', 'ls-files', '--others', '--exclude-standard', '-z'])
for raw in paths.split(b'\0'):
    if not raw:
        continue
    path = os.fsdecode(raw)
    target = Path(path)
    if target.is_symlink() or not target.is_file():
        raise SystemExit(f'unsupported untracked whitespace input: {path!r}')
    # --no-index returns 1 for an ordinary addition and 3 for whitespace errors.
    # Binary detection and whitespace policy remain Git's, just as for tracked files.
    result = subprocess.run(['git', 'diff', '--no-index', '--check', '--no-ext-diff',
                             '--no-textconv', '--', os.devnull, path])
    if result.returncode not in (0, 1):
        raise SystemExit(result.returncode)
print('ok: checked nonignored untracked files for whitespace errors')
PY_LOCAL_WHITESPACE
  fi
  run python3 ./scripts/validate-codex-agent-config.py
}



run_commit_gate_checks() {
  run_required_gate_checks
  run_oasis7_consensus_tests
  run_oasis7_distfs_tests
  run_oasis7_viewer_software_safe_feedback_contract_tests
}

run_full_core_tier_tests() {
  run_required_gate_checks
  run_all_required_gate_capability_contract_tests
  run_oasis7_full_tier_tests
}

run_full_support_leading_checks() {
  [[ "$1" != after-cross-uid ]] || return 0
  run_all_required_gate_capability_contract_tests
  run_oasis7_consensus_tests
  run_oasis7_distfs_tests
  run_oasis7_node_tests
  run_oasis7_net_tests
  run_oasis7_net_libp2p_tests --skip-native
}

run_full_support_tier_tests() {
  local phase=${1:-all}
  run_full_support_leading_checks "$phase"
  run_oasis7_workspace_support_crate_tests "$phase"
  [[ "$phase" != before-cross-uid ]] || return 0
  run_oasis7_llm_baseline_fixture_smoke
  run_oasis7_viewer_software_safe_feedback_contract_tests
  run_oasis7_viewer_software_safe_build
  run_oasis7_test_tier_with_viewer wasmtime --lib --bins
}

run_full_required_superset() {
  local -x OASIS7_FORCE_FULL_VIEWER_TIER=1
  run bash ./scripts/tests/testnet-packages-macos-arm64-contract.test.sh
  run_required_gate_checks
  run_all_required_gate_capability_contract_tests
  run_site_contract_tests
  run_oasis7_required_tier_clippy
  run_cargo check -p oasis7_launcher_backend --no-default-features --all-targets --locked
  run_oasis7_required_tier_tests
  run_cargo test -p oasis7_legacy_viewer_host --lib snapshot_progress::
  run_cargo test -p oasis7_runtime_host --lib snapshot_player_gameplay_execution_state_backfills_from_legacy_fields
  run_scenario_regression_tests
  run_group consensus
  run_group distfs
  run_group node
  run_group net
  run_oasis7_viewer_software_safe_feedback_contract_tests --source-only
  run_oasis7_viewer_software_safe_build --with-ui
  run node crates/oasis7_viewer/scripts/viewer-auth-browser-security-smoke.mjs
  run_oasis7_viewer_visual_test_build
  run_oasis7_viewer_browser_functional_regression
  # The full driver is a strict superset of every locally supported required
  # group, including the actual compiled canonical Viewer HTTP witness.
  run_oasis7_viewer_canonical_compiled_http_smoke
  run_oasis7_viewer_performance_smoke_report_only
  run_group pixel_world_bridge
  run_oasis7_client_launcher_web_build
  run_oasis7_workspace_support_crate_tests
}

run_workspace_support_full_feature_tests() {
  local selected profile features wasm_checks
  local -a feature_args
  selected=$("$ci_python" - "$driver_dir" <<'PY'
import importlib.util, json, sys
from pathlib import Path
driver_dir = Path(sys.argv[1])
spec = importlib.util.spec_from_file_location('ci-test-artifacts', driver_dir / 'ci-test-artifacts.py')
artifacts = importlib.util.module_from_spec(spec)
spec.loader.exec_module(artifacts)
artifacts.ROOT = Path.cwd()
caps = json.loads((driver_dir / 'ci-required-scope.json').read_text(encoding='utf-8')).get('package_capabilities', {})
for package, entry in sorted(caps.items()):
    profile = entry.get('support_profile')
    if profile is None:
        continue
    features = artifacts.package_features([package], include_full=True)
    extra, checks = artifacts.support_declared_features(
        package, profile['extra_features'], profile['wasm_compile_feature_sets'])
    features = list(dict.fromkeys(features + extra))
    encoded = ';'.join(dict.fromkeys(','.join(fs) or '-' for fs in checks))
    print(package + '|' + ','.join(features) + '|' + encoded)
PY
  ) || return 2
  while IFS='|' read -r profile features wasm_checks; do
    [[ -n "$profile" ]] || continue
    echo "+ complete support features: $profile"
    feature_args=()
    if [[ -n "$features" ]]; then feature_args=(--features "$features"); fi
    case "$profile" in
      wasm_build_suite|wasm_module_observe) OASIS7_WASM_BUILD_STD=0 run_cargo test -p "$profile" --all-targets "${feature_args[@]}" ;;
      *) run_cargo test -p "$profile" --all-targets "${feature_args[@]}" ;;
    esac
    run_support_wasm_checks "$profile" "$wasm_checks"
  done <<<"$selected"
}

prepare_full_provider_artifact() {
  local provider_bundle provider_env
  mkdir -p "$repo_root/target"
  provider_bundle=$(mktemp -d "$repo_root/target/ci-preview-provider.XXXXXX")
  provider_env="$provider_bundle/environment.sh"
  if [[ -n "${OASIS7_TRUSTED_FULL_PROVIDER_ARCHIVE:-}" ]]; then
    local -a candidate_args=()
    if [[ "${OASIS7_FULL_PROVIDER_CANDIDATE:-0}" == 1 || "${GITHUB_JOB:-}" == candidate-full-regression ]]; then
      candidate_args=(--candidate)
    fi
    run "$ci_python" "$driver_dir/ci-trusted-full-provider.py" consume \
      "${candidate_args[@]}" \
      --root "$repo_root" --bundle "$provider_bundle/imported" \
      --archive "$OASIS7_TRUSTED_FULL_PROVIDER_ARCHIVE" --source "${SOURCE_SHA:?}" \
      --run-id "${GITHUB_RUN_ID:?}" --attempt "${GITHUB_RUN_ATTEMPT:?}" \
      --artifact-id "${OASIS7_TRUSTED_FULL_PROVIDER_ARTIFACT_ID:?}" \
      --producer-attempt "${OASIS7_TRUSTED_FULL_PROVIDER_ATTEMPT:?}" \
      --sha256 "${OASIS7_TRUSTED_FULL_PROVIDER_SHA256:?}" --output "$provider_env" || return
  else
    run "$ci_python" "$driver_dir/ci-test-artifacts.py" prepare-provider --repo-root "$repo_root" \
      --bundle "$provider_bundle" --output "$provider_env" || return
  fi
  source "$provider_env"
}

run_full_extended_tier_tests() {
  local shard=all
  if [[ "${tier:-}" == full-extended && "${GITHUB_JOB:-}" == full-regression ]]; then
    shard=${OASIS7_FULL_SHARD:?missing trusted Full shard}
  fi
  case "$shard" in
    core|support|wasmtime|all) ;;
    *) echo "unknown Full shard" >&2; return 2 ;;
  esac
  if [[ "$shard" == core || "$shard" == all ]]; then
    run_oasis7_full_tier_tests
  fi
  if [[ "$shard" == support || "$shard" == all ]]; then
    run_workspace_support_full_feature_tests
  fi
  if [[ "$shard" == wasmtime || "$shard" == all ]]; then
    run_oasis7_llm_baseline_fixture_smoke
    run_oasis7_production_mock_guard
    run_oasis7_test_tier_with_viewer "test_tier_required,wasmtime" --lib --bins
  fi
}

run_rust_baseline() {
  local extra_checks='standalone_tool_lockfiles' check
  if [[ "$tier" == required && -n "${required_plan:-}" ]]; then
    if declare -F oasis7_execute_lane >/dev/null; then
      extra_checks=$(oasis7_execute_lane --plan "$required_plan" --phase baseline-checks) || return
    else
      extra_checks=$("$ci_python" "$driver_dir/ci-test-artifacts.py" required-args --repo-root "$repo_root" --plan "$required_plan" --phase baseline-checks) || return
    fi
  fi
  if [[ "${OASIS7_SKIP_RUSTFMT:-0}" != 1 ]]; then
    run "$ci_python" -I "$driver_dir/ci-workspace-rustfmt.py" --repo-root "$repo_root"
  fi
  # Explicit preparation for the locked offline architecture inspector. A
  # restored cache is optional and cannot stand in for dependency availability.
  run_cargo fetch --locked
  if [[ "${tier:-}" == required && "${group:-}" == rust_baseline && "$(uname -s)" == Linux && -f "$repo_root/vendor/rustls-0.23.46/Cargo.toml" ]]; then
    (
      unset GITHUB_TOKEN GH_TOKEN
      cd "$repo_root"
      stage=$(mktemp -d)
      trap 'rm -rf -- "$stage"' EXIT
      python3 -I ./scripts/ci-prepare-linux-gateway-rustls-fixtures.py "$stage"
      export CARGO_TARGET_DIR="$repo_root/target/rustls-0.23.46-qualification"
      cd "$stage"
      env -u RUSTC_WRAPPER cargo test --locked --manifest-path ./vendor/rustls-0.23.46/Cargo.toml --no-default-features --features std,ring,tls12 --lib
      env -u RUSTC_WRAPPER cargo build --locked --release --manifest-path ./vendor/rustls-0.23.46/Cargo.toml --no-default-features --features std,ring --lib
      env -u RUSTC_WRAPPER cargo check --locked --manifest-path ./vendor/rustls-0.23.46/Cargo.toml --no-default-features --features std,ring --lib
      env -u RUSTC_WRAPPER cargo check --locked --manifest-path ./vendor/rustls-0.23.46/Cargo.toml --no-default-features --lib
    )
  fi
  if [[ "${tier:-}" == required && "${group:-}" == rust_baseline && "$(uname -s)" == Linux && -f "$repo_root/vendor/ring-0.17.14/Cargo.toml" ]]; then
    (
      unset GITHUB_TOKEN GH_TOKEN RING_PREGENERATE_ASM RUSTC_WRAPPER
      cd "$repo_root"
      stage=$(mktemp -d)
      trap 'rm -rf -- "$stage"' EXIT
      python3 -I ./scripts/ci-prepare-linux-gateway-ring-fixtures.py "$stage"
      export CARGO_TARGET_DIR="$stage/target"
      cd "$stage"
      cargo fetch --locked --manifest-path ./vendor/ring-0.17.14/Cargo.toml
      cargo test --locked --manifest-path ./vendor/ring-0.17.14/Cargo.toml --lib --release
      cargo build --locked --release --manifest-path ./vendor/ring-0.17.14/Cargo.toml --lib
      if [[ -f ./dual-link/Cargo.toml ]]; then
        cargo fetch --locked --manifest-path ./dual-link/Cargo.toml
        cargo run --locked --offline --release --manifest-path ./dual-link/Cargo.toml
        binary="$CARGO_TARGET_DIR/release/gateway-ring-dual-link-proof"
        readelf -h "$binary"
        nm --defined-only "$binary" > "$stage/ring-symbols"
        grep -E '[[:space:]][tT][[:space:]]ring_core_0_17_14__bn_mul_mont_nohw$' "$stage/ring-symbols"
        grep -E '[[:space:]][tT][[:space:]]oasis7_ring_rsa_core_0_17_14__bn_mul_mont_nohw$' "$stage/ring-symbols"
      fi
    )
  fi
  if [[ "${tier:-}" == required && "${group:-}" == rust_baseline && "$(uname -s)" == Linux && -f "$repo_root/vendor/h2-0.4.15/Cargo.toml" ]]; then
    (
      unset GITHUB_TOKEN GH_TOKEN
      cd "$repo_root"
      stage=$(mktemp -d)
      trap 'rm -rf -- "$stage"' EXIT
      python3 -I ./scripts/ci-prepare-linux-gateway-h2-fixtures.py "$stage"
      export CARGO_TARGET_DIR="$repo_root/target/h2-0.4.15-qualification"
      cd "$stage"
      env -u RUSTC_WRAPPER cargo test --locked --manifest-path ./vendor/h2-0.4.15/Cargo.toml --no-default-features --lib
      env -u RUSTC_WRAPPER cargo build --locked --release --manifest-path ./vendor/h2-0.4.15/Cargo.toml --no-default-features --lib
    )
  fi
  if [[ "${rust_baseline_phase:-all}" == all ]]; then
    local architecture_args=()
    if [[ "$tier" == required && -n "${required_plan:-}" ]]; then
      architecture_args=(--plan-file "$required_plan")
    elif [[ "$tier" == required && -n "${OASIS7_CI_ARCHITECTURE_PLAN_FILE:-}" ]]; then
      architecture_args=(--plan-file "$OASIS7_CI_ARCHITECTURE_PLAN_FILE")
    elif [[ "$tier" == required && -n "${OASIS7_CI_ARCHITECTURE_PLAN:-}" ]]; then
      architecture_args=(--plan "$OASIS7_CI_ARCHITECTURE_PLAN")
    fi
    (
      supplement_tmp=""
      cleanup_sup() { [[ -z "$supplement_tmp" ]] || unlink "$supplement_tmp" 2>/dev/null || true; }
      trap cleanup_sup EXIT
      check_args=(--repo-root "$repo_root" --architecture-rules "$repo_root/scripts/cargo-dev-architecture.json")
      if [[ -f "$driver_dir/governance/ci_architecture/supplement_policy.py" ]]; then
        supplement_tmp="$(mktemp "${TMPDIR:-/tmp}/oasis7-ci-arch-supplement.XXXXXX.json")"
        "${ci_python:-python3}" -I "$driver_dir/governance/ci_architecture/supplement_policy.py" >"$supplement_tmp"
        check_args+=(--architecture-supplement "$supplement_tmp")
      fi
      ci_ver=$(sed -n 's/^ci_version = "\([0-9][0-9]*\.[0-9][0-9]*\.[0-9][0-9]*\)"$/\1/p' "$repo_root/ci/policy.toml" 2>/dev/null | head -n 1 || true)
      [[ -n "$ci_ver" ]] || ci_ver="1.5.0"
      if [[ -n "${OASIS7_CI_BIN:-}" && -x "$OASIS7_CI_BIN" ]]; then
        run "$OASIS7_CI_BIN" check-graph "${check_args[@]}" "${architecture_args[@]}"
      elif [[ -x "/opt/oasis7-ci/${ci_ver}/bin/oasis7-ci" ]]; then
        run "/opt/oasis7-ci/${ci_ver}/bin/oasis7-ci" check-graph "${check_args[@]}" "${architecture_args[@]}"
      elif [[ -x "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/oasis7-ci-${ci_ver}-${UID:-0}/release/oasis7-ci" ]]; then
        run "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/oasis7-ci-${ci_ver}-${UID:-0}/release/oasis7-ci" check-graph "${check_args[@]}" "${architecture_args[@]}"
      elif command -v oasis7-ci >/dev/null 2>&1; then
        run oasis7-ci check-graph "${check_args[@]}" "${architecture_args[@]}"
      else
        run python3 "$driver_dir/governance/ci_launcher/oasis7_ci_launcher.py" exec --bundle-dir "$repo_root/third_party/oasis7-ci" -- check-graph "${check_args[@]}" "${architecture_args[@]}"
      fi
    )
  fi
  run_rustsec_advisory_check
  run ./scripts/tests/check-rust-file-size.test.sh
  run ./scripts/check-rust-file-size.sh
  local rust_hygiene_args=()
  if [[ -n "${OASIS7_PRODUCT_DOC_BASE:-}" && -n "${OASIS7_PRODUCT_DOC_HEAD:-}" ]]; then
    rust_hygiene_args=(--base "$OASIS7_PRODUCT_DOC_BASE" --head "$OASIS7_PRODUCT_DOC_HEAD")
    if [[ "${GITHUB_ACTIONS:-}" == "true" && -n "${GITHUB_REPOSITORY:-}" ]]; then
      rust_hygiene_args+=(--check-github-issues --github-repo "$GITHUB_REPOSITORY")
    fi
  fi
  run python3 ./scripts/check-rust-hygiene.py "${rust_hygiene_args[@]}"
  unset GITHUB_TOKEN GH_TOKEN
  run_oasis7_required_clippy_for_group rust_baseline
  while IFS= read -r check; do
    case "$check" in
      standalone_tool_lockfiles) run_standalone_tool_lockfiles_checks ;;
      '') ;;
      *) echo "Unknown Rust baseline check: $check" >&2; return 2 ;;
    esac
  done <<< "$extra_checks"
}

run_group() {
  case "$1" in
    baseline) run_required_gate_checks ;;
    rust_baseline) run_rust_baseline ;;
    oasis7_required)
      if [[ -n "${ordinary_partition:-}" ]]; then
        if declare -F oasis7_execute_lane >/dev/null; then
          oasis7_execute_lane --plan "$required_plan" --phase partition --ordinary-partition "$ordinary_partition" || return
        else
          run "$ci_python" "$driver_dir/ci-test-artifacts.py" required-args --repo-root "$repo_root" --plan "$required_plan" --phase partition --ordinary-partition "$ordinary_partition" || return
        fi
      fi
      case "${ordinary_partition:-all}" in
        runtime|component-libs|integrations-0|integrations-1|native-[0-3])
          [[ -n "${OASIS7_CI_TEST_BUNDLE:-}" ]] || { echo 'Complete ordinary partition requires the shared artifact' >&2; return 2; }
          run "$ci_python" "$driver_dir/ci-test-artifacts.py" run --repo-root "$repo_root" \
            --bundle "$OASIS7_CI_TEST_BUNDLE" --suite ordinary --plan "$required_plan" --ordinary-partition "$ordinary_partition"
          ;;
        *)
          if [[ -z "${OASIS7_CI_PROFILE:-}" && -n "${required_plan:-}" ]]; then
            local plan_profile
            plan_profile=$("$ci_python" -c 'import json, sys; p = json.load(open(sys.argv[1])); print(p["execution_profile"] if isinstance(p, dict) and isinstance(p.get("execution_profile"), str) else "")' "$required_plan") || return
            if [[ -n "$plan_profile" ]]; then
              export OASIS7_CI_PROFILE="$plan_profile"
            fi
          fi
          run_oasis7_required_clippy_for_group oasis7_required
          run_oasis7_required_tier_tests
          if [[ -z "${OASIS7_CI_TEST_BUNDLE:-}" && -z "${required_plan:-}" ]]; then
            run_cargo test -p oasis7_legacy_viewer_host --lib snapshot_progress::
            run_cargo test -p oasis7_runtime_host --lib snapshot_player_gameplay_execution_state_backfills_from_legacy_fields
          fi
          ;;
      esac
      ;;
    formal_process) run bash "$driver_dir/formal-live-local-tests.sh" "$repo_root" ;;
    consensus) run_oasis7_consensus_clippy; run_oasis7_consensus_tests ;;
    distfs) run_oasis7_distfs_clippy; run_oasis7_distfs_tests ;;
    node) run_oasis7_node_clippy; run_oasis7_node_tests ;;
    net) run_oasis7_net_clippy; run_oasis7_net_tests; run_oasis7_net_libp2p_tests --skip-native ;;
    viewer_js_required) run_oasis7_viewer_software_safe_feedback_contract_tests --source-only; run_oasis7_viewer_software_safe_build --with-ui; run_oasis7_viewer_browser_functional_regression; run node crates/oasis7_viewer/scripts/viewer-auth-browser-security-smoke.mjs; run_oasis7_viewer_canonical_compiled_http_smoke ;;
    viewer_performance_report) run bash ./scripts/tests/viewer-performance-report-only-contract.test.sh; run_oasis7_viewer_software_safe_build; run_oasis7_viewer_visual_test_build; run_oasis7_viewer_performance_smoke_report_only ;;
    pixel_world_bridge) run_pixel_world_bridge_lib_tests; run_pixel_world_bridge_wasm_check ;;
    launcher_web) run_oasis7_client_launcher_web_build ;;
    workspace_support) run_selected_workspace_support ;;
    scenario_regression) run_scenario_regression_tests ;;
    operational_contracts) run_operational_contract_tests ;;
    packaging_contracts) run_packaging_contract_tests ;;
    workflow_governance) run_workflow_governance_contract_tests ;;
    codex_agent_config_validation) run_codex_agent_config_validation ;;
    compile_metrics) run_compile_metrics_contract_tests ;;
    site_quality) run_site_contract_tests ;;
    doc_checker_contracts) run_doc_checker_contract_tests ;;
    cargo_tooling_contracts) run_cargo_tooling_contract_tests ;;
    *) echo "Unknown CI group: $1" >&2; return 2 ;;
  esac
}

# Keep the source interface free of CLI setup and process-wide side effects.
if [[ "${BASH_SOURCE[0]}" != "$0" ]]; then return 0; fi

set -euo pipefail

driver_dir=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
repo_root=$(cd "$driver_dir/.." && pwd)

tier="${1:-}"

if [[ $# -eq 0 ]]; then
  usage
  exit 2
fi

case "$tier" in
  commit|required|full|full-standard|full-extended|full-core|full-support) ;;
  *)
    usage
    exit 1
    ;;
esac

shift
group=""
support_profiles=""
required_plan=""
ordinary_partition=""
support_partition="all"
support_execution="all"
full_support_phase="all"
rust_baseline_phase="all"
while [[ $# -gt 0 ]]; do
  case "$1" in
    --repo-root)
      [[ $# -ge 2 && -n "$2" ]] || { usage; exit 1; }
      repo_root=$(cd "$2" && pwd)
      shift 2
      ;;
    --group)
      [[ $# -ge 2 && -n "$2" ]] || { usage; exit 1; }
      group="$2"
      shift 2
      ;;
    --support-profiles)
      [[ $# -ge 2 && -n "$2" ]] || { usage; exit 2; }
      support_profiles="$2"
      shift 2
      ;;
    --support-plan)
      [[ $# -ge 2 && -n "$2" ]] || { usage; exit 2; }
      support_profiles="plan:$2"
      shift 2
      ;;
    --support-plan-file)
      [[ $# -ge 2 && -n "$2" ]] || { usage; exit 2; }
      support_profiles="plan-file:$2"
      shift 2
      ;;
    --plan)
      [[ $# -ge 2 && -n "$2" ]] || { usage; exit 2; }
      required_plan="$2"
      shift 2
      ;;
    --support-partition)
      [[ $# -ge 2 && -n "$2" ]] || { usage; exit 2; }
      support_partition="$2"
      shift 2
      ;;
    --support-execution)
      [[ $# -ge 2 && -n "$2" ]] || { usage; exit 2; }
      support_execution="$2"
      shift 2
      ;;
    --full-support-phase)
      [[ $# -ge 2 && "$full_support_phase" == all && ( "$2" == before-cross-uid || "$2" == after-cross-uid ) ]] || { usage; exit 2; }
      full_support_phase="$2"
      shift 2
      ;;
    --rust-baseline-phase)
      [[ $# -ge 2 && "$rust_baseline_phase" == all && "$2" == checks ]] || { usage; exit 2; }
      rust_baseline_phase="$2"
      shift 2
      ;;
    --ordinary-partition)
      [[ $# -ge 2 && -n "$2" && -z "$ordinary_partition" ]] || { usage; exit 2; }
      ordinary_partition="$2"
      shift 2
      ;;
    *)
      usage
      exit 1
      ;;
  esac
done

ci_python="$(bash "$driver_dir/find-python-with-module.sh" tomllib)"
cd "$repo_root"
# Keep sourced driver definitions with the driver, even when the tested tree differs.
source "$driver_dir/viewer-dependency-preflight.sh"

echo "+ ci test tier: $tier"
if [[ -n "$support_profiles" && ( "$tier" != required || "$group" != workspace_support ) ]]; then
  echo '--support-profiles requires required --group workspace_support' >&2
  exit 2
fi
if [[ "$support_partition" != all && ( "$tier" != required || "$group" != workspace_support || -z "$support_profiles" ) ]]; then
  echo '--support-partition requires required --group workspace_support --support-plan' >&2
  exit 2
fi
if [[ "$support_execution" != all && ( "$support_partition" != other || ( "$support_execution" != host && "$support_execution" != image && "$support_execution" != image-action-seed && "$support_execution" != image-rest ) ) ]]; then
  echo '--support-execution requires --support-partition other and host, image, image-action-seed or image-rest' >&2
  exit 2
fi
if [[ "$full_support_phase" != all &&
      ( "$tier" != full-support || "${GITHUB_ACTIONS:-}" != true ||
        "${RUNNER_OS:-}" != Linux || "${RUNNER_ENVIRONMENT:-}" != github-hosted ) ]]; then
  echo '--full-support-phase requires full-support on GitHub-hosted Linux' >&2
  exit 2
fi
if [[ -n "$required_plan" && ( "$tier" != required || ( "$group" != oasis7_required && "$group" != rust_baseline && "$group" != distfs ) ) ]]; then
  echo '--plan requires required --group oasis7_required, rust_baseline or distfs' >&2
  exit 2
fi
if [[ "$rust_baseline_phase" != all && ( "$tier" != required || "$group" != rust_baseline || -z "$required_plan" ) ]]; then
  echo '--rust-baseline-phase requires required --group rust_baseline --plan' >&2
  exit 2
fi
if [[ -n "$ordinary_partition" && ( "$tier" != required || "$group" != oasis7_required || -z "$required_plan" ) ]]; then
  echo '--ordinary-partition requires required --group oasis7_required --plan' >&2
  exit 2
fi
if [[ -z "$group" ]]; then
  case "$tier" in
    full|full-standard|full-extended|full-core) prepare_full_provider_artifact ;;
  esac
fi
# Exercise the focused entry itself, in full tiers only.
case "$tier:$group" in
  full:|full-standard:|full-extended:)
    if [[ "$tier" != full-extended || "${GITHUB_JOB:-}" != full-regression || "${OASIS7_FULL_SHARD:-}" == core ]]; then
      run bash "$repo_root/scripts/main-token-regression.sh" full
    fi
    ;;
esac

# Only the full extension dispatch opts into exporting Rust owner snapshots.
agency_snapshot_bridge=0
case "$tier:$group" in
  full:|full-standard:|full-extended:) agency_snapshot_bridge=1 ;;
esac

if [[ -n "$group" ]]; then
  [[ "$tier" == required ]] || { echo '--group requires required tier' >&2; exit 2; }
  run_group "$group"
else
  case "$tier" in
    commit) run_commit_gate_checks ;;
    required)
      for group in baseline rust_baseline oasis7_required consensus distfs node net viewer_js_required pixel_world_bridge workspace_support scenario_regression operational_contracts packaging_contracts workflow_governance codex_agent_config_validation compile_metrics site_quality doc_checker_contracts cargo_tooling_contracts; do run_group "$group"; done
      ;;
    full|full-standard) run_full_required_superset; run_rust_baseline; run_full_extended_tier_tests; if [[ "$tier" == full ]]; then run_group formal_process; fi ;;
    full-extended) run_full_extended_tier_tests ;;
    full-core) run_full_core_tier_tests ;;
    full-support)
      case "$full_support_phase" in
        before-cross-uid) run_full_support_tier_tests before-cross-uid; exit ;;
        *) run_full_support_tier_tests "$full_support_phase" ;;
      esac
      ;;
  esac
fi

if [[ "${OASIS7_CI_RUN_PROVIDER_LIVE_GATE:-false}" == true ]]; then run_provider_bridge_live_gate; fi
if [[ "${OASIS7_CI_RUN_HOSTED_ACCOUNT_SMOKE:-false}" == true ]]; then run_hosted_account_local_smoke; fi
