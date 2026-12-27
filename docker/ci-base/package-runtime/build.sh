#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
python3 prepare.test.py
image=oasis7-ci-rust-package-runtime:candidate
export DOCKER_CONFIG
DOCKER_CONFIG=$(mktemp -d)
trap 'rm -rf -- "$DOCKER_CONFIG"' EXIT
printf '%s' "$GHCR_TOKEN" | docker login ghcr.io -u "$GITHUB_ACTOR" --password-stdin
unset GHCR_TOKEN
docker build --platform linux/amd64 --target rust-package-runtime \
  --label "org.opencontainers.image.revision=$(git rev-parse HEAD)" \
  --label org.opencontainers.image.source=https://github.com/nil-studio/oasis7 \
  --tag "$image" .
abi_probe=$(cd ../../.. && pwd)/scripts/ci-release-web-image.py
compile_abi_digest=$(docker run --rm --platform linux/amd64 --network none --user 1001:1001 \
  --env HOME=/tmp --mount "type=bind,src=$abi_probe,dst=/abi-probe.py,readonly" \
  --entrypoint /usr/bin/python3 "$image" -I /abi-probe.py --print-compile-abi)
[[ "$compile_abi_digest" =~ ^sha256:[0-9a-f]{64}$ ]]
printf 'FROM %s\nLABEL org.oasis7.ci.compile-abi.digest=%s\n' "$image" "$compile_abi_digest" \
  | docker build --platform linux/amd64 --tag "$image" -
test "$(docker image inspect --format '{{index .Config.Labels "org.oasis7.ci.compile-abi.digest"}}' "$image")" = "$compile_abi_digest"
echo "Measured rust-package-runtime compile_abi_digest=$compile_abi_digest"
docker run --rm --platform linux/amd64 --network none --user 1001:1001 \
  --env HOME=/tmp --env PYTHONDONTWRITEBYTECODE=1 \
  "$image" python3 /opt/oasis7-package-proof/smoke.py
