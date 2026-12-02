#!/usr/bin/env bash
# Fixed shell entrypoint: keep candidate code away from the control UID.
set -euo pipefail
root=/home/runner/work/oasis7/oasis7
socket=/var/run/docker.sock
test "$(id -u):$(id -g)" = 0:0
test -S "$socket" && test ! -L "$socket"
test -z "${DOCKER_HOST:-}${DOCKER_CONTEXT:-}${DOCKER_TLS_VERIFY:-}${DOCKER_CERT_PATH:-}${DOCKER_CONFIG:-}"
gid=$(stat -c %g "$socket")
[[ "$gid" =~ ^[1-9][0-9]*$ ]]
cd -- "$root"
export PWD="$root" GITHUB_WORKSPACE="$root"
export HOME="$root/.tmp/collector-home" CARGO_HOME="$root/.tmp/collector-home/cargo"
export COLLECTOR_SOCKET_GID="$gid"
exec setpriv --reuid 1001 --regid 1001 --groups "$gid" --inh-caps=-all --ambient-caps=-all --bounding-set=-all --no-new-privs bash --noprofile --norc -euo pipefail "$1"
