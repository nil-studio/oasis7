#!/usr/bin/env bash
# Use only the immutable verifier shipped by the pinned image, never a workspace build.
set -euo pipefail
bins=(/opt/oasis7-ci/*/bin/oasis7-ci)
if [[ ${#bins[@]} != 1 || ! -x "${bins[0]}" || -w "${bins[0]}" ]]; then
  echo 'Expected one read-only, preinstalled oasis7-ci in the publisher image' >&2
  exit 1
fi
usage=$("${bins[0]}" full-result --help)
[[ "$usage" == *definition-digest* && "$usage" == *verify-receipt* ]] || {
  echo 'The publisher image lacks Full result verification support' >&2
  exit 1
}
printf 'OASIS7_CI_BIN=%s\n' "${bins[0]}"
