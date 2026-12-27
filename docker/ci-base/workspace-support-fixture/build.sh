#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../../.."
image=oasis7-ci-workspace-support-fixture:candidate
export DOCKER_CONFIG
DOCKER_CONFIG=$(mktemp -d)
proof=$(mktemp)
trap 'rm -rf -- "$DOCKER_CONFIG"; rm -f -- "$proof"' EXIT
printf '%s' "$GHCR_TOKEN" | docker login ghcr.io -u "$GITHUB_ACTOR" --password-stdin
unset GHCR_TOKEN
git archive HEAD docker/ci-base/workspace-support-fixture/Dockerfile \
  docker/ci-base/workspace-support-fixture/service.py \
  crates/oasis7_game_client/tests/fixtures/dev_test_local_linux.py | \
docker build --platform linux/amd64 \
  --file docker/ci-base/workspace-support-fixture/Dockerfile \
  --label "org.opencontainers.image.revision=$(git rev-parse HEAD)" \
  --label org.opencontainers.image.source=https://github.com/nil-studio/oasis7 \
  --tag "$image" -
compile_abi_digest=$(docker run --rm --read-only --network none --user 1001:1001 \
  --tmpfs /tmp:rw,noexec,nosuid,nodev \
  --mount "type=bind,src=$PWD/scripts/ci-release-web-image.py,dst=/abi-probe.py,readonly" \
  --entrypoint /usr/bin/python3 "$image" -I /abi-probe.py --print-compile-abi)
[[ "$compile_abi_digest" =~ ^sha256:[0-9a-f]{64}$ ]]
printf 'FROM %s\nLABEL org.oasis7.ci.compile-abi.digest=%s\n' "$image" "$compile_abi_digest" \
  | docker build --platform linux/amd64 --tag "$image" -
test "$(docker image inspect --format '{{index .Config.Labels "org.oasis7.ci.compile-abi.digest"}}' "$image")" = "$compile_abi_digest"
echo "Measured workspace-support-fixture compile_abi_digest=$compile_abi_digest"
docker run --rm --read-only --init --network none --user 0:1001 \
  --cap-drop ALL --cap-add KILL --cap-add SETUID --cap-add SETGID \
  --security-opt no-new-privileges \
  --tmpfs /tmp:rw,exec,nosuid,nodev --tmpfs /run:rw,noexec,nosuid,nodev \
  --mount "type=bind,src=$PWD/docker/ci-base/workspace-support-fixture,dst=/proof,readonly" \
  --entrypoint /usr/bin/python3 "$image" /proof/service-test.py -v 2>&1 | tee "$proof"
grep -Eq '^Ran 3 tests in ' "$proof"
grep -Fxq 'OK' "$proof"
if grep -Eq 'skipped=|\.\.\. skipped ' "$proof"; then exit 1; fi
