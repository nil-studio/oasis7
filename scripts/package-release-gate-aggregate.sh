#!/usr/bin/env bash
# Single strict result aggregate; workflow jobs retain their own permissions and identity.
set -euo pipefail
if (( $# != 0 )); then echo 'usage: package-release-gate-aggregate.sh (no arguments)' >&2; exit 2; fi
test "${RUNTIME_SYNC_PURPOSE:-}" = current-source-freshness
test "${RUNTIME_SYNC_MODULE_COUNT:-}" = 37
test "${RUNTIME_SYNC_LEGACY_INTEGRITY:-}" = true
test "${RUNTIME_SYNC_RELEASE_IDENTITY_GENERATED:-}" = false
failed=0
for gate in runtime_core runtime_support runtime_sync web soak; do
  upper_name=$(printf '%s' "$gate" | tr '[:lower:]' '[:upper:]')
  result_var="${upper_name}_RESULT"
  result=${!result_var:-}
  echo "${gate}: ${result}"
  if [[ "$result" != "success" ]]; then failed=1; fi
done
if [[ "$failed" -ne 0 ]]; then echo "error: one or more release sub-gates failed" >&2; exit 1; fi
