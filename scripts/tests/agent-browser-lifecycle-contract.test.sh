#!/usr/bin/env bash
set -euo pipefail

# TDD RED contract for the shared agent-browser lifecycle.  This file is
# intentionally tests-only: production scripts and manuals must satisfy the
# contract before the lifecycle refactor can be considered complete.

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
LIB="$ROOT_DIR/scripts/agent-browser-lib.sh"
PROMPT_SCRIPT="$ROOT_DIR/scripts/viewer-prompt-control-regression.sh"
PRODUCER_SCRIPT="$ROOT_DIR/scripts/run-producer-playtest.sh"
LAUNCHER_SCRIPT="$ROOT_DIR/scripts/run-launcher-stack.sh"
MANUAL="$ROOT_DIR/doc/testing/manual/web-ui-agent-browser-closure-manual.manual.md"
MANUAL_PRD="$ROOT_DIR/doc/testing/manual/web-ui-agent-browser-closure-manual.prd.md"

failures=0

fail() {
  printf 'FAIL: %s\n' "$1" >&2
  failures=$((failures + 1))
}

assert_contains() {
  local path=$1
  local pattern=$2
  local label=$3
  if ! grep -Fq -- "$pattern" "$path"; then
    fail "$label: missing '$pattern' in $path"
  fi
}

assert_not_contains() {
  local path=$1
  local pattern=$2
  local label=$3
  if grep -Fq -- "$pattern" "$path"; then
    fail "$label: forbidden '$pattern' remains in $path"
  fi
}

assert_function() {
  local path=$1
  local name=$2
  if ! grep -Eq "^${name}[[:space:]]*\\(\\)" "$path"; then
    fail "shared lifecycle API '$name' is not defined in $path"
  fi
}

if [[ ! -f "$LIB" ]]; then
  fail "shared agent-browser library is missing: $LIB"
else
  assert_contains "$LIB" 'agent-browser@0.37.1' \
    "npx fallback pins the supported agent-browser version"

  # Public lifecycle contract.  The implementation may add helpers, but these
  # five entry points are the minimum required by every browser runner.
  assert_function "$LIB" ab_session_id
  assert_function "$LIB" ab_session_begin
  assert_function "$LIB" ab_session_cleanup
  assert_function "$LIB" ab_capture_diagnostics
  assert_function "$LIB" ab_read_retry

  # ab_open must not destroy a session it did not explicitly acquire.  A
  # scoped cleanup belongs in ab_session_cleanup, not in every open.
  open_body=$(sed -n '/^ab_open[[:space:]]*()/,/^}/p' "$LIB")
  if grep -Eq 'ab_run[[:space:]].*([[:space:]]|\")close([[:space:]]|\")' <<<"$open_body"; then
    fail "ab_open implicitly closes the session before opening it"
  fi
fi

# Prompt-control is a standalone browser runner and therefore must close the
# exact session it owns, while using the current wait API spelling.
assert_contains "$PROMPT_SCRIPT" 'ab_cmd "$SESSION" close' \
  "prompt-control cleanup closes its owned session"
assert_contains "$PROMPT_SCRIPT" 'wait --load domcontentloaded' \
  "prompt-control uses the current wait load option"
assert_not_contains "$PROMPT_SCRIPT" '--load-state networkidle' \
  "prompt-control does not use the removed wait load-state option"

# A long runner/worktree prefix must not be passed through to the native
# agent-browser socket name.  The compact form must remain deterministic and
# distinguish different long prefixes so concurrent agents retain isolation.
lifecycle_tmp="$(mktemp -d)"
prefix_capture="$lifecycle_tmp/prefixes.txt"
prefix_fake_bin="$lifecycle_tmp/bin"
mkdir -p "$prefix_fake_bin"
cat >"$prefix_fake_bin/agent-browser" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
if [[ "${1:-}" == "session" && "${2:-}" == "id" ]]; then
  prefix=""
  while (($# > 0)); do
    if [[ "${1:-}" == "--prefix" ]]; then
      shift
      prefix="${1:-}"
    fi
    shift
  done
  printf '%s\n' "$prefix" >>"$AB_TEST_PREFIX_CAPTURE"
  printf '%s\n' 'prefix-regression-session'
  exit 0
fi
exit 0
EOF
chmod +x "$prefix_fake_bin/agent-browser"
long_prefix="$(printf '%180s' '' | tr ' ' 'x')"
PATH="$prefix_fake_bin:$PATH" AB_TEST_PREFIX_CAPTURE="$prefix_capture" \
  /bin/bash -c 'source "$1"; ab_session_id "$2" >/dev/null; ab_session_id "${2}b" >/dev/null' \
  _ "$LIB" "$long_prefix"
first_prefix="$(sed -n '1p' "$prefix_capture")"
second_prefix="$(sed -n '2p' "$prefix_capture")"
if [[ "${#first_prefix}" -gt 48 || "${#second_prefix}" -gt 48 ]]; then
  fail "long session prefix was not compacted below the socket-safe limit"
fi
if ! [[ "$first_prefix" =~ -[0-9a-f]{10}$ && "$second_prefix" =~ -[0-9a-f]{10}$ ]]; then
  fail "compacted session prefix does not carry the required short hash"
fi
if [[ "$first_prefix" == "$second_prefix" ]]; then
  fail "different long session prefixes collapsed to the same compact prefix"
fi

# Project-facing guidance must never ask a concurrent agent to terminate every
# browser session.  close-all is intentionally not searched in this test file.
assert_not_contains "$MANUAL" 'agent-browser close-all' \
  "Web manual does not perform global browser cleanup"
assert_not_contains "$MANUAL" 'agent-browser close --all' \
  "Web manual does not perform global browser cleanup"
assert_not_contains "$MANUAL_PRD" 'close-all' \
  "Web manual PRD does not prescribe global browser cleanup"
assert_not_contains "$MANUAL_PRD" 'close --all' \
  "Web manual PRD does not prescribe global browser cleanup"

# No live runner may use the stale wait spelling or global cleanup.  Keep this
# list explicit so the contract test cannot match its own assertions.
LIVE_BROWSER_SCRIPTS="
$ROOT_DIR/scripts/collect-active-llm-retention-sample.sh
$ROOT_DIR/scripts/run-game-test-ab.sh
$ROOT_DIR/scripts/run-playability-l4b-agent.sh
$ROOT_DIR/scripts/run-producer-playtest.sh
$ROOT_DIR/scripts/viewer-aw-test-completeness-playthrough.sh
$ROOT_DIR/scripts/viewer-gameplay-attraction-playthrough.sh
$ROOT_DIR/scripts/viewer-gameplay-attraction-ui-click-playthrough.sh
$ROOT_DIR/scripts/viewer-pixel-world-wasm-regression.sh
$ROOT_DIR/scripts/viewer-post-onboarding-qa.sh
$ROOT_DIR/scripts/viewer-primary-web-entry-regression.sh
$ROOT_DIR/scripts/viewer-prompt-control-regression.sh
$ROOT_DIR/scripts/viewer-software-safe-chat-regression.sh
$ROOT_DIR/scripts/viewer-software-safe-step-regression.sh
$ROOT_DIR/scripts/worktree-harness.sh
"
while IFS= read -r script_path; do
  [[ -n "$script_path" ]] || continue
  [[ -f "$script_path" ]] || continue
  assert_not_contains "$script_path" 'close-all' \
    "live runner avoids global browser cleanup"
  assert_not_contains "$script_path" 'close --all' \
    "live runner avoids global browser cleanup"
  assert_not_contains "$script_path" '--load-state networkidle' \
    "live runner uses current wait API"
done <<<"$LIVE_BROWSER_SCRIPTS"

# Fixed names are unsafe in a multi-agent worktree.  The producer runner must
# derive a scoped session, and the launcher usage example must not advertise a
# reusable global name.
assert_not_contains "$PRODUCER_SCRIPT" 'SESSION_NAME="producer-playtest"' \
  "producer playtest session is scoped/generated"
assert_not_contains "$LAUNCHER_SCRIPT" 'AGENT_BROWSER_SESSION=game-test-open' \
  "launcher browser example is scoped/generated"


# #7611: the real PostOnboarding summary writer must only claim QA PASS
# when every observed test-API snapshot has canonical renderMode=viewer.
# Use its existing --summary-fixture execution path, not a textual grep.
qa_dir="$lifecycle_tmp/post-onboarding"
mkdir -p "$qa_dir"
python3 - "$qa_dir" <<'PY'
import json
import pathlib
import sys

root = pathlib.Path(sys.argv[1])
fixtures = {
    "browser-env.json": {"renderer": "NVIDIA GeForce", "url": "http://127.0.0.1:4173/viewer.html?render_mode=viewer", "state": {"renderMode": "viewer"}},
    "state-initial.json": {"renderMode": "viewer", "connectionStatus": "connected"},
    "state-feedback.json": {
        "renderMode": "viewer",
        "lastControlFeedback": {"stage": "completed_advanced", "deltaLogicalTime": 1},
    },
    "state-post-onboarding-entry.json": {
        "renderMode": "viewer", "selectedKind": "agent", "selectedId": "agent-fixture",
    },
    "state-post-onboarding-followup.json": {
        "renderMode": "viewer",
        "lastControlFeedback": {"stage": "completed_advanced"},
        "lastError": None,
    },
}
for name, payload in fixtures.items():
    (root / name).write_text(json.dumps(payload) + "\n", encoding="utf-8")
PY
qa_runner="$ROOT_DIR/scripts/viewer-post-onboarding-qa.sh"
qa_out="$lifecycle_tmp/post-summary-pass"
if ! bash "$qa_runner" --summary-fixture "$qa_dir" --out-dir "$qa_out" --url "http://127.0.0.1:4173/viewer.html?render_mode=viewer" >"$lifecycle_tmp/qa-pass.log" 2>&1; then
  fail "canonical Viewer PostOnboarding fixture did not pass"
else
  python3 - "$qa_out" <<'PY'
import json, pathlib, sys
receipts = list(pathlib.Path(sys.argv[1]).glob("*/post-onboarding-summary.json"))
assert len(receipts) == 1, receipts
data = json.loads(receipts[0].read_text())
assert data["result"] == "pass" and data["checks"]["canonicalViewerMode"] and data["checks"]["canonicalViewerEntry"]
assert "canonicalViewerMode" not in data["failedChecks"]
PY
fi

# Each observed point is independently required. A missing mode must block as
# firmly as a retired alias or observer mode, even when all world deltas pass.
for qa_file in \
  browser-env.json state-initial.json state-feedback.json \
  state-post-onboarding-entry.json state-post-onboarding-followup.json; do
  cp "$qa_dir/$qa_file" "$qa_dir/$qa_file.clean"
  for qa_mode in software_safe observer missing; do
    python3 - "$qa_dir/$qa_file" "$qa_mode" <<'PY'
import json, pathlib, sys
path = pathlib.Path(sys.argv[1])
mode = sys.argv[2]
payload = json.loads(path.read_text())
target = payload["state"] if path.name == "browser-env.json" else payload
if mode == "missing":
    target.pop("renderMode", None)
else:
    target["renderMode"] = mode
path.write_text(json.dumps(payload) + "\n")
PY
    case_out="$lifecycle_tmp/qa-$qa_mode-$(basename "$qa_file" .json)"
    if bash "$qa_runner" --summary-fixture "$qa_dir" --out-dir "$case_out" --url "http://127.0.0.1:4173/viewer.html?render_mode=viewer" >"$lifecycle_tmp/qa-negative.log" 2>&1; then
      fail "PostOnboarding QA accepted noncanonical $qa_file renderMode=$qa_mode"
    else
      python3 - "$case_out" <<'PY'
import json, pathlib, sys
receipts = list(pathlib.Path(sys.argv[1]).glob("*/post-onboarding-summary.json"))
assert len(receipts) == 1, receipts
data = json.loads(receipts[0].read_text())
assert data["result"] == "block", data
assert data["checks"].get("canonicalViewerMode") is False, data
assert "canonicalViewerMode" in data["failedChecks"], data
PY
    fi
    cp "$qa_dir/$qa_file.clean" "$qa_dir/$qa_file"
  done
  rm "$qa_dir/$qa_file.clean"
done


# Old aliases and ambiguous query modes must never sign canonical player QA,
# even if a page internally reports renderMode=viewer.
qa_good_url="http://127.0.0.1:4173/viewer.html?render_mode=viewer"
url_cases=(
  "http://127.0.0.1:4173/software_safe.html"
  "http://127.0.0.1:4173/software_safe.js"
  "http://127.0.0.1:4173/software_safe_first_agent_claim_evidence.html"
  "http://127.0.0.1:4173/software_safe.html.gz"
  "http://127.0.0.1:4173/software_safe.html.br"
  "http://127.0.0.1:4173/%2573oftware_safe.html"
  "http://127.0.0.1:4173/viewer.html?render_mode=software_safe"
  "http://127.0.0.1:4173/viewer.html?render_mode=observer"
  "http://127.0.0.1:4173/viewer.html?render_mode=viewer&render_mode=viewer"
  "http://127.0.0.1:4173/viewer.html?renderMode=observer"
  "http://127.0.0.1:4173/viewer.html?render_mode="
)
for source in requested observed; do
  for i in "${!url_cases[@]}"; do
    bad_url="${url_cases[$i]}"
    if [[ "$source" == observed ]]; then
      python3 - "$qa_dir/browser-env.json" "$bad_url" <<'PY'
import json, pathlib, sys
path = pathlib.Path(sys.argv[1])
payload = json.loads(path.read_text())
payload["url"] = sys.argv[2]
path.write_text(json.dumps(payload) + "\n")
PY
      requested_url="$qa_good_url"
    else
      requested_url="$bad_url"
    fi
    case_out="$lifecycle_tmp/qa-legacy-url-$source-$i"
    if bash "$qa_runner" --summary-fixture "$qa_dir" --out-dir "$case_out" --url "$requested_url" >"$lifecycle_tmp/qa-url-negative.log" 2>&1; then
      fail "PostOnboarding QA accepted retired or ambiguous $source URL: $bad_url"
    else
      python3 - "$case_out" <<'PY'
import json, pathlib, sys
receipts = list(pathlib.Path(sys.argv[1]).glob("*/post-onboarding-summary.json"))
assert len(receipts) == 1, receipts
data = json.loads(receipts[0].read_text())
assert data["result"] == "block"
assert data["checks"]["canonicalViewerMode"] is True
assert data["checks"]["canonicalViewerEntry"] is False
assert "canonicalViewerEntry" in data["failedChecks"]
PY
    fi
    if [[ "$source" == observed ]]; then
      python3 - "$qa_dir/browser-env.json" "$qa_good_url" <<'PY'
import json, pathlib, sys
path = pathlib.Path(sys.argv[1])
payload = json.loads(path.read_text())
payload["url"] = sys.argv[2]
path.write_text(json.dumps(payload) + "\n")
PY
    fi
  done
done


# The two individually canonical URLs must also be bound to the same
# candidate origin. A redirect to another host/scheme/port cannot sign QA.
qa_origin_cases=(
  "http://127.0.0.2:4173/viewer.html?render_mode=viewer"
  "http://127.0.0.1:4174/viewer.html?render_mode=viewer"
  "https://127.0.0.1:4173/viewer.html?render_mode=viewer"
  "http://user@127.0.0.1:4173/viewer.html?render_mode=viewer"
)
for bad_url in "${qa_origin_cases[@]}"; do
  python3 - "$qa_dir/browser-env.json" "$bad_url" <<'PY'
import json, pathlib, sys
path = pathlib.Path(sys.argv[1])
data = json.loads(path.read_text())
data["url"] = sys.argv[2]
path.write_text(json.dumps(data) + "\n")
PY
  case_out="$lifecycle_tmp/qa-origin-${#bad_url}-$(echo "$bad_url" | sha256sum | cut -c1-12)"
  if bash "$qa_runner" --summary-fixture "$qa_dir" --out-dir "$case_out" --url "$qa_good_url" >"$lifecycle_tmp/qa-origin-negative.log" 2>&1; then
    fail "PostOnboarding QA accepted origin-drifted Viewer URL: $bad_url"
  else
    python3 - "$case_out" <<'PY'
import json, pathlib, sys
matches = list(pathlib.Path(sys.argv[1]).glob("*/post-onboarding-summary.json"))
assert len(matches) == 1, matches
receipt = json.loads(matches[0].read_text())
assert receipt["result"] == "block", receipt
assert receipt["checks"]["canonicalViewerMode"] is True, receipt
assert receipt["checks"]["canonicalViewerEntry"] is False, receipt
assert "canonicalViewerEntry" in receipt["failedChecks"], receipt
PY
  fi
done
python3 - "$qa_dir/browser-env.json" "$qa_good_url" <<'PY'
import json, pathlib, sys
path = pathlib.Path(sys.argv[1])
data = json.loads(path.read_text())
data["url"] = sys.argv[2]
path.write_text(json.dumps(data) + "\n")
PY
# The same origin with different supported canonical routes remains valid.
for compatible_path in "/" "/index.html?render_mode=auto"; do
  python3 - "$qa_dir/browser-env.json" "http://127.0.0.1:4173$compatible_path" <<'PY'
import json, pathlib, sys
path = pathlib.Path(sys.argv[1])
data = json.loads(path.read_text())
data["url"] = sys.argv[2]
path.write_text(json.dumps(data) + "\n")
PY
  pass_out="$lifecycle_tmp/qa-origin-canonical-${#compatible_path}"
  if ! bash "$qa_runner" --summary-fixture "$qa_dir" --out-dir "$pass_out" --url "$qa_good_url" >"$lifecycle_tmp/qa-origin-pass.log" 2>&1; then
    fail "PostOnboarding QA rejected same-origin canonical navigation: $compatible_path"
  else
    python3 - "$pass_out" <<'PY'
import json, pathlib, sys
receipts = list(pathlib.Path(sys.argv[1]).glob("*/post-onboarding-summary.json"))
assert len(receipts) == 1
data = json.loads(receipts[0].read_text())
assert data["result"] == "pass" and data["checks"]["canonicalViewerEntry"], data
PY
  fi
done


# Chromium URL serialization canonicalizes some valid same-origin host
# spellings before exposing location.href; those must not become blockers.
while IFS='|' read -r requested expected; do
  [[ -n "$requested" ]] || continue
  python3 - "$qa_dir/browser-env.json" "$expected" <<'PY'
import json, pathlib, sys
path = pathlib.Path(sys.argv[1])
data = json.loads(path.read_text())
data["url"] = sys.argv[2]
path.write_text(json.dumps(data) + "\n")
PY
  case_out="$lifecycle_tmp/qa-canonicalized-host-$(printf '%s' "$requested" | sha256sum | cut -c1-12)"
  if ! bash "$qa_runner" --summary-fixture "$qa_dir" --out-dir "$case_out" --url "$requested" >"$lifecycle_tmp/qa-host-pass.log" 2>&1; then
    fail "PostOnboarding QA rejected browser-normalized same-origin URL $requested => $expected"
  else
    python3 - "$case_out" <<'PY'
import json, pathlib, sys
receipts = list(pathlib.Path(sys.argv[1]).glob("*/post-onboarding-summary.json"))
assert len(receipts) == 1
data = json.loads(receipts[0].read_text())
assert data["result"] == "pass", data
assert data["checks"]["canonicalViewerMode"] and data["checks"]["canonicalViewerEntry"], data
PY
  fi
done <<'EOF'
http://127.1:4173/viewer.html?render_mode=viewer|http://127.0.0.1:4173/viewer.html?render_mode=viewer
http://0x7f.1:4173/viewer.html?render_mode=viewer|http://127.0.0.1:4173/viewer.html?render_mode=viewer
http://[0:0:0:0:0:0:0:1]:4173/viewer.html?render_mode=viewer|http://[::1]:4173/viewer.html?render_mode=viewer
EOF


# Origin identity must not merge an explicit port zero with the default
# HTTP port, nor fold Unicode IDNA2008 hosts through Python IDNA2003.
# These pairs were false PASS before the exact origin repairs.
while IFS='|' read -r requested observed; do
  [[ -n "$requested" ]] || continue
  python3 - "$qa_dir/browser-env.json" "$observed" <<'PY'
import json, pathlib, sys
path = pathlib.Path(sys.argv[1])
data = json.loads(path.read_text())
data["url"] = sys.argv[2]
path.write_text(json.dumps(data) + "\n")
PY
  case_out="$lifecycle_tmp/qa-origin-strict-$(printf '%s%s' "$requested" "$observed" | sha256sum | cut -c1-12)"
  if bash "$qa_runner" --summary-fixture "$qa_dir" --out-dir "$case_out" --url "$requested" >"$lifecycle_tmp/qa-origin-strict-negative.log" 2>&1; then
    fail "PostOnboarding QA accepted different browser origin: $requested -> $observed"
  else
    python3 - "$case_out" <<'PY'
import json, pathlib, sys
receipts = list(pathlib.Path(sys.argv[1]).glob("*/post-onboarding-summary.json"))
assert len(receipts) == 1
data = json.loads(receipts[0].read_text())
assert data["result"] == "block", data
assert data["checks"]["canonicalViewerMode"] is True, data
assert data["checks"]["canonicalViewerEntry"] is False, data
assert "canonicalViewerEntry" in data["failedChecks"], data
PY
  fi
done <<'EOF'
http://127.0.0.1:0/viewer.html?render_mode=viewer|http://127.0.0.1/viewer.html?render_mode=viewer
http://faß.de:4173/viewer.html?render_mode=viewer|http://fass.de:4173/viewer.html?render_mode=viewer
http://faß.de:4173/viewer.html?render_mode=viewer|http://xn--fa-hia.de:4173/viewer.html?render_mode=viewer
EOF

# ASCII punycode and explicitly equal non-default port remain supported.
while IFS='|' read -r requested observed; do
  [[ -n "$requested" ]] || continue
  python3 - "$qa_dir/browser-env.json" "$observed" <<'PY'
import json, pathlib, sys
path = pathlib.Path(sys.argv[1])
data = json.loads(path.read_text())
data["url"] = sys.argv[2]
path.write_text(json.dumps(data) + "\n")
PY
  case_out="$lifecycle_tmp/qa-origin-strict-positive-$(printf '%s%s' "$requested" "$observed" | sha256sum | cut -c1-12)"
  if ! bash "$qa_runner" --summary-fixture "$qa_dir" --out-dir "$case_out" --url "$requested" >"$lifecycle_tmp/qa-origin-strict-positive.log" 2>&1; then
    fail "PostOnboarding QA rejected valid same-origin canonical URL: $requested -> $observed"
  else
    python3 - "$case_out" <<'PY'
import json, pathlib, sys
receipts = list(pathlib.Path(sys.argv[1]).glob("*/post-onboarding-summary.json"))
assert len(receipts) == 1
data = json.loads(receipts[0].read_text())
assert data["result"] == "pass", data
assert data["checks"]["canonicalViewerMode"] and data["checks"]["canonicalViewerEntry"], data
PY
  fi
done <<'EOF'
http://xn--fa-hia.de:4173/viewer.html?render_mode=viewer|http://xn--fa-hia.de:4173/viewer.html?render_mode=viewer
http://127.0.0.1:0/viewer.html?render_mode=viewer|http://127.0.0.1:0/viewer.html?render_mode=viewer
EOF

if [[ "$failures" -ne 0 ]]; then
  printf 'agent-browser lifecycle contract: RED (%s failure(s))\n' "$failures" >&2
  exit 1
fi

printf 'agent-browser lifecycle contract: PASS\n'
