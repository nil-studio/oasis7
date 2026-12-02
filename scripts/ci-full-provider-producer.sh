#!/usr/bin/env bash
# Build the canonical Provider as UID 1001 inside the trusted hosted job container.
set -euo pipefail

verify_provider_job() {
  local job=full-regression-provider
  if [[ "${2:-provider}" == builtins ]]; then job=full-regression-builtins; fi
  [[ "${GITHUB_ACTIONS:-}" == true &&
     "${GITHUB_REPOSITORY:-}" == nil-studio/oasis7 &&
     "${GITHUB_REF:-}" == refs/heads/main &&
     ( "${GITHUB_WORKFLOW_REF:-}" == nil-studio/oasis7/.github/workflows/rust.yml@refs/heads/main ||
       "${GITHUB_WORKFLOW_REF:-}" == nil-studio/oasis7/.github/workflows/rust-full.yml@refs/heads/main ) &&
     "${GITHUB_JOB:-}" == "$job" &&
     "${GITHUB_SHA:-}" == "${GITHUB_WORKFLOW_SHA:-}" &&
     "$1" =~ ^[0-9a-f]{40}$ && "$1" == "${GITHUB_SHA:-}" &&
     "${RUNNER_ENVIRONMENT:-}/${RUNNER_OS:-}/${RUNNER_ARCH:-}" == github-hosted/Linux/X64 ]] || return 1
  case "${GITHUB_EVENT_NAME:-}" in
    schedule) ;;
    workflow_dispatch)
      python3 -I - "$GITHUB_EVENT_PATH" <<'PY_DISPATCH'
import json, pathlib, sys
path = pathlib.Path(sys.argv[1])
assert path.is_absolute() and not path.is_symlink() and path.stat().st_size <= 1024 * 1024
inputs = json.loads(path.read_text())['inputs']
assert inputs.get('run_mode') == 'full'
PY_DISPATCH
      ;;
    *) return 1 ;;
  esac
}

verify_candidate_provider_job() {
  local job=candidate-full-regression-provider
  if [[ "${2:-candidate-provider}" == candidate-builtins ]]; then job=candidate-full-regression-builtins; fi
  [[ "${GITHUB_ACTIONS:-}" == true &&
     "${GITHUB_REPOSITORY:-}" == nil-studio/oasis7 &&
     "${GITHUB_EVENT_NAME:-}" == workflow_dispatch &&
     "${GITHUB_JOB:-}" == "$job" &&
     "$1" =~ ^[0-9a-f]{40}$ &&
     "${RUNNER_ENVIRONMENT:-}/${RUNNER_OS:-}/${RUNNER_ARCH:-}" == github-hosted/Linux/X64 ]] || return 1
  python3 -I - "$GITHUB_EVENT_PATH" <<'PY_DISPATCH'
import json, pathlib, sys
path = pathlib.Path(sys.argv[1])
assert path.is_absolute() and not path.is_symlink() and path.stat().st_size <= 1024 * 1024
inputs = json.loads(path.read_text())['inputs']
assert inputs.get('run_mode') == 'full'
PY_DISPATCH
}

run_provider_in_image() (
  set -euo pipefail
  local source_sha=${1:?expected trusted source} material=${2:-provider}
  local root=/home/runner/work/oasis7/oasis7 temp=/home/runner/work/_temp
  local socket=/var/run/docker.sock gid scratch entry tree_sha
  local provider_manifest_parent="$root/crates/oasis7_builtin_wasm_modules/local_test_provider"
  local provider_target="$provider_manifest_parent/target"
  local output=target/full-provider-transport/provider.tar module manifest extra
  local -a owned_targets=() required_targets=("$provider_target")
  if [[ "$material" == builtins || "$material" == candidate-builtins ]]; then output=target/full-builtins-transport/builtins.tar; fi
  test "$(id -u):$(id -g)" = 0:0
  test -z "${DOCKER_HOST:-}${DOCKER_CONTEXT:-}${DOCKER_TLS_VERIFY:-}${DOCKER_CERT_PATH:-}${DOCKER_CONFIG:-}"
  test -S "$socket"
  test ! -L "$socket"
  gid=$(stat -c %g "$socket")
  [[ "$gid" =~ ^[1-9][0-9]*$ ]]
  test "$(stat -c '%d:%i' "$GITHUB_WORKSPACE")" = "$(stat -c '%d:%i' "$root")"
  test "$(stat -c '%d:%i' "$RUNNER_TEMP")" = "$(stat -c '%d:%i' "$temp")"
  command -v setpriv >/dev/null
  test "$(realpath -e "$temp")" = "$temp"
  cd "$root"
  test "$(pwd -P)" = "$root"
  test "$(git -c safe.directory="$root" rev-parse HEAD)" = "$source_sha"
  test -z "$(git -c safe.directory="$root" status --porcelain)"
  tree_sha=$(git -c safe.directory="$root" rev-parse 'HEAD^{tree}')
  test -d "$root/.git"
  test "$(realpath -e "$root/.git")" = "$root/.git"
  # Protect the checkout entrypoints without changing tracked file ownership.
  chown 0:0 "$root" "$root/.git"
  chmod go-w "$root" "$root/.git"

  scratch=$(mktemp -d "$temp/provider.XXXXXX")
  trap 'rm -rf -- "$scratch"' EXIT
  if [[ "$material" == builtins || "$material" == candidate-builtins ]]; then
    required_targets=()
    while read -r module manifest extra; do
      [[ "$module" =~ ^m[145]\.[a-z0-9._-]+$ && -z "$extra" &&
         "$manifest" =~ ^crates/oasis7_builtin_wasm_modules/[a-z0-9_]+/Cargo.toml$ ]] || exit 1
      test -f "$root/$manifest" && test ! -L "$root/$manifest"
      required_targets+=("$root/${manifest%/*}/target")
    done < crates/oasis7_runtime/src/world/artifacts/builtin_module_manifest_map.txt
    test "${#required_targets[@]}" = 37
    test "$(printf '%s\n' "${required_targets[@]}" | sort -u | wc -l)" -eq 37
  fi
  for entry in "$root/target" "$root/.tmp" "${required_targets[@]}"; do
    test ! -e "$entry"
    test ! -L "$entry"
    test "$(realpath -e "$(dirname "$entry")")" = "$(dirname "$entry")"
  done
  trap 'rm -rf -- "$scratch" "${owned_targets[@]}"' EXIT
  for entry in "${required_targets[@]}"; do
    install -d -m 0755 -o 1001 -g 1001 "$entry"
    owned_targets+=("$entry")
  done
  install -d -m 0755 -o 1001 -g 1001 target .tmp "${output%/*}"
  if [[ "$material" == builtins || "$material" == candidate-builtins ]]; then
    # The shared candidate summary creates this directory unconditionally,
    # then exits before hydration. Keep its empty path root-owned.
    test ! -e "$root/.distfs" && test ! -L "$root/.distfs" || exit 1
    install -d -m 0755 -o 0 -g 0 "$root/.distfs/builtin_wasm/blobs"
    owned_targets+=("$root/.distfs")
  fi
  chown 1001:1001 "$scratch"
  # The quoted program is evaluated only by the reduced-privilege shell.
  # shellcheck disable=SC2016
  env -i SOCKET_GID="$gid" PATH=/opt/oasis7-rust/bin:/usr/local/bin:/usr/bin:/bin RUSTUP_HOME=/opt/oasis7-rust/rustup \
    HOME="$scratch" TMPDIR="$scratch" CARGO_HOME="$scratch/cargo" \
    GIT_OPTIONAL_LOCKS=0 MATERIAL_KIND="$material" MATERIAL_OUTPUT="$output" \
    SOURCE_SHA="$source_sha" ORIGIN_RUN="$GITHUB_RUN_ID" ORIGIN_ATTEMPT="$GITHUB_RUN_ATTEMPT" \
    WORKSPACE_ID="$(stat -c '%d:%i' "$root")" \
    CARGO_INCREMENTAL="$CARGO_INCREMENTAL" CARGO_PROFILE_DEV_DEBUG="$CARGO_PROFILE_DEV_DEBUG" \
    CARGO_PROFILE_TEST_DEBUG="$CARGO_PROFILE_TEST_DEBUG" CARGO_TERM_COLOR="$CARGO_TERM_COLOR" \
    CARGO_NET_RETRY="$CARGO_NET_RETRY" CARGO_REGISTRIES_CRATES_IO_PROTOCOL="$CARGO_REGISTRIES_CRATES_IO_PROTOCOL" \
    setpriv --reuid 1001 --regid 1001 --groups "$gid" --inh-caps=-all --ambient-caps=-all \
      --bounding-set=-all --no-new-privs bash -euo pipefail -c '
    test "$(stat -c "%d:%i" "$PWD")" = "$WORKSPACE_ID"
    test "$(id -u):$(id -g)" = 1001:1001
    test ! -w "$PWD"
    test ! -w "$PWD/.git"
    test "$(id -G | tr " " "\n" | sort -u)" = "$(printf "1001\n%s\n" "$SOCKET_GID" | sort -u)"
    python3 -I - <<PY_CAPS
from pathlib import Path
status = dict(line.split(":", 1) for line in Path("/proc/self/status").read_text().splitlines())
for name in ("CapInh", "CapPrm", "CapEff", "CapBnd", "CapAmb"):
    if int(status[name].strip(), 16):
        raise SystemExit("canonical Provider must run without Linux capabilities")
if status["NoNewPrivs"].strip() != "1":
    raise SystemExit("canonical Provider must prohibit new privileges")
print("provider_privileges=uid1001,gid1001,socket-group,no-caps,no-new-privs")
PY_CAPS
    docker info --format "{{.ServerVersion}}" >/dev/null
    git config --global --add safe.directory "$PWD"
    test "$(git rev-parse HEAD)" = "$SOURCE_SHA"
    test -z "$(git status --porcelain)"
    python3 .github/actions/setup-linux-mold/setup.py --install-dir "$TMPDIR/mold"
    export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER="$TMPDIR/mold/bin/oasis7-mold-gcc"
    if [[ "$MATERIAL_KIND" == builtins || "$MATERIAL_KIND" == candidate-builtins ]]; then
      exec python3 scripts/ci-trusted-full-builtins.py build --root "$PWD" \
        --source "$SOURCE_SHA" --run-id "$ORIGIN_RUN" --attempt "$ORIGIN_ATTEMPT" \
        --archive "$MATERIAL_OUTPUT"
    fi
    bundle=$(mktemp -d "$PWD/target/full-provider-build.XXXXXX")
    cleanup_bundle() { rm -rf -- "$bundle"; }
    trap cleanup_bundle EXIT
    python3 scripts/ci-test-artifacts.py prepare-provider --repo-root "$PWD" --bundle "$bundle" --output "$bundle/environment.sh"
    python3 scripts/ci-trusted-full-provider.py pack --root "$PWD" --bundle "$bundle" \
      --source "$SOURCE_SHA" --run-id "$ORIGIN_RUN" --attempt "$ORIGIN_ATTEMPT" \
      --archive target/full-provider-transport/provider.tar
    '
  test "$(stat -c '%d:%i' "$GITHUB_WORKSPACE")" = "$(stat -c '%d:%i' "$root")"
  test "$(stat -c '%d:%i' "$RUNNER_TEMP")" = "$(stat -c '%d:%i' "$temp")"
  test "$(git -c safe.directory="$root" rev-parse HEAD)" = "$source_sha"
  test "$(git -c safe.directory="$root" rev-parse 'HEAD^{tree}')" = "$tree_sha"
  test -z "$(git -c safe.directory="$root" status --porcelain)"
  digest=$(sha256sum "$output" | cut -d ' ' -f1)
  printf 'digest=%s\nattempt=%s\nsource=%s\n' "$digest" "$GITHUB_RUN_ATTEMPT" "$source_sha" >>"$GITHUB_OUTPUT"
)

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
  case "${2:-provider}" in
    provider|builtins)
      verify_provider_job "${1:?expected trusted source}" "${2:-provider}"
      ;;
    candidate-provider|candidate-builtins)
      verify_candidate_provider_job "${1:?expected candidate source}" "${2:-provider}"
      ;;
    *) exit 2 ;;
  esac
  run_provider_in_image "$1" "${2:-provider}"
fi
