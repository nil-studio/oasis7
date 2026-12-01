#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT_DIR"

sandbox_root=""

cleanup() {
  [[ -z "$sandbox_root" ]] || rm -rf "$sandbox_root"
}
trap cleanup EXIT

assert_fails_with() {
  local expected="$1"
  shift
  local status=0
  local output
  output="$("$@" 2>&1)" || status=$?
  if [[ "$status" -eq 0 ]]; then
    echo "expected command to fail: $*" >&2
    printf '%s\n' "$output" >&2
    exit 1
  fi
  if [[ "$output" != *"$expected"* ]]; then
    echo "expected failure output to contain: $expected" >&2
    printf '%s\n' "$output" >&2
    exit 1
  fi
}

make_sandbox() {
  [[ -z "$sandbox_root" ]] || rm -rf "$sandbox_root"
  sandbox_root="$(mktemp -d)"
  mkdir -p "$sandbox_root/scripts" "$sandbox_root/doc/testing/templates" "$sandbox_root/doc/p2p"
  cp ./scripts/unified-world-code-terminology-scan.sh "$sandbox_root/scripts/"
}

./scripts/unified-world-code-terminology-scan.sh >/dev/null

# A clean checkout needs no frozen document snapshots or compatibility stub.
make_sandbox
"$sandbox_root/scripts/unified-world-code-terminology-scan.sh" >/dev/null

legacy_content="shared""_network should not re-enter active templates"
content_probe="doc/testing/templates/terminology-probe.template.tsv"
printf 'mode\tclaim\nprobe\t%s\n' "$legacy_content" > "$sandbox_root/$content_probe"
assert_fails_with "$content_probe" "$sandbox_root/scripts/unified-world-code-terminology-scan.sh"
assert_fails_with "$legacy_content" "$sandbox_root/scripts/unified-world-code-terminology-scan.sh"
rm -f "$sandbox_root/$content_probe"

path_probe="doc/testing/templates/shared""-network-regression-probe.template.tsv"
printf 'mode\tclaim\nprobe\tclean contents\n' > "$sandbox_root/$path_probe"
assert_fails_with "$path_probe: legacy terminology in path name" "$sandbox_root/scripts/unified-world-code-terminology-scan.sh"
rm -f "$sandbox_root/$path_probe"

# Existing compatibility diagnostics and historical boundary explanations remain
# valid only on their specific surfaces; they do not exempt arbitrary scripts.
legacy_devnet="shared""-devnet"
legacy_devnet_u="shared""_devnet"
allowed_surface="scripts/network-tier-manifest.sh"
compatibility_line="${legacy_devnet_u} is no longer a manifest tier"
printf '%s\n' "$compatibility_line" > "$sandbox_root/$allowed_surface"
printf 'legacy %s\n' "$legacy_content" > "$sandbox_root/doc/p2p/prd.md"
"$sandbox_root/scripts/unified-world-code-terminology-scan.sh" >/dev/null
printf '%s\n' "$compatibility_line" > "$sandbox_root/scripts/unrelated.sh"
assert_fails_with "scripts/unrelated.sh" "$sandbox_root/scripts/unified-world-code-terminology-scan.sh"
rm -f "$sandbox_root/scripts/unrelated.sh"
printf '%s\n' "$legacy_content" > "$sandbox_root/$allowed_surface"
assert_fails_with "$allowed_surface" "$sandbox_root/scripts/unified-world-code-terminology-scan.sh"
rm -f "$sandbox_root/$allowed_surface"
retired_wrapper="scripts/${legacy_devnet}-rehearsal.sh"
printf '%s\n' "${legacy_devnet}-rehearsal.sh is a legacy compatibility wrapper" > "$sandbox_root/$retired_wrapper"
assert_fails_with "$retired_wrapper: legacy terminology in path name" "$sandbox_root/scripts/unified-world-code-terminology-scan.sh"
rm -f "$sandbox_root/$retired_wrapper"
printf '%s\n' "$legacy_content" > "$sandbox_root/doc/p2p/prd.md"
assert_fails_with "doc/p2p/prd.md" "$sandbox_root/scripts/unified-world-code-terminology-scan.sh"

# The moved manual remains in the active scan with only the original field exception.
make_sandbox
manual_volume="doc/testing/manual/testing-manual-longrun-and-distributed-suites.manual.md"
mkdir -p "$sandbox_root/doc/testing/manual"
allowed_field="evidence_contract.claim_readiness.shared""_network_pass_blockers"
printf '%s\n' "$allowed_field" > "$sandbox_root/$manual_volume"
"$sandbox_root/scripts/unified-world-code-terminology-scan.sh" >/dev/null
printf '%s\n' "$legacy_content" >> "$sandbox_root/$manual_volume"
assert_fails_with "$manual_volume" "$sandbox_root/scripts/unified-world-code-terminology-scan.sh"
rm -f "$sandbox_root/$manual_volume"
printf '%s\n' "$allowed_field" > "$sandbox_root/testing-manual.md"
assert_fails_with "testing-manual.md" "$sandbox_root/scripts/unified-world-code-terminology-scan.sh"

# A fixed historical heading URL is allowed, not other terminology on its line.
make_sandbox
legacy_anchor='<a id="network-tiers--shared'"-network-evidence"'"></a>'
printf '%s\n' "$legacy_anchor" > "$sandbox_root/testing-manual.md"
"$sandbox_root/scripts/unified-world-code-terminology-scan.sh" >/dev/null
printf '%s %s\n' "$legacy_anchor" "$legacy_content" > "$sandbox_root/testing-manual.md"
assert_fails_with "testing-manual.md" "$sandbox_root/scripts/unified-world-code-terminology-scan.sh"
rm -f "$sandbox_root/testing-manual.md"
printf '%s\n' "$legacy_anchor" > "$sandbox_root/scripts/unrelated.sh"
assert_fails_with "scripts/unrelated.sh" "$sandbox_root/scripts/unified-world-code-terminology-scan.sh"

# Former snapshot and policy paths no longer have content exemptions.
make_sandbox
mkdir -p "$sandbox_root/scripts/fixtures/document-corpus-v3/legacy"
printf '{"historical_claim":"%s"}\n' "$legacy_content" > \
  "$sandbox_root/scripts/fixtures/document-corpus-v3/legacy/inventory.json"
assert_fails_with "scripts/fixtures/document-corpus-v3/legacy/inventory.json" \
  "$sandbox_root/scripts/unified-world-code-terminology-scan.sh"

make_sandbox
misused_reference="doc/testing/evidence/shared""-network-"
printf 'unexpected_active_reference = "%s"\n' "$misused_reference" > \
  "$sandbox_root/scripts/document_evidence_policy.py"
assert_fails_with "unexpected_active_reference" \
  "$sandbox_root/scripts/unified-world-code-terminology-scan.sh"

echo "unified-world-code-terminology-scan.test: OK"
