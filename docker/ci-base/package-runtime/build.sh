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
docker run --rm --platform linux/amd64 --network none --user 1001:1001 \
  --env HOME=/tmp --env PYTHONDONTWRITEBYTECODE=1 \
  "$image" python3 /opt/oasis7-package-proof/smoke.py
