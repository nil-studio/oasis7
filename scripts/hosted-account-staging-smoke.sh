#!/usr/bin/env bash
set -euo pipefail

repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$repo_root"
source "$repo_root/scripts/cargo-dev-lib.sh"
source "$repo_root/scripts/release-web-fixture-lib.sh"

usage() {
  cat <<'USAGE'
Usage: ./scripts/hosted-account-staging-smoke.sh [options]

Exercise Identity v2 email login twice against a loopback Launcher, restarting
it with the same store. Check server-side session revocation immediately after
each logout and again after restart, before the next login.
The check does not join a world. Use hosted-passkey-world-runtime-smoke.mjs
for registration, world entry and player-slot checks.

Both modes need configured SMTP delivery, an explicit test mailbox and an
OTP command printing the six-digit code for the current challenge. Local mode
creates an isolated v2 store and a signed loopback World Service test fixture.
Staging uses the supplied staging-only Identity v2 store and authenticated World
Service. Set OASIS7_HOSTED_IDENTITY_ENVIRONMENT=staging and matching world IDs.
Never point this test at production.

Options:
  --mode <local|staging>         Smoke mode (default: local)
  --login-handle <email>         Login handle for both passes
  --otp-fetch-command <cmd>      Command that prints the latest OTP for the
                                 current challenge from the cloud delivery lane
  --otp-timeout <secs>           Wait timeout for OTP fetch command (default: 90)
  --startup-timeout <secs>       Wait timeout for launcher HTTP listener (default: 120)
  --out-dir <path>               Artifact root (default: output/playwright/hosted-account)
  --viewer-host 127.0.0.1         Loopback-only viewer HTTP bind
  --check-browser-continue       Verify Viewer Continue pins before and after login, including default-off
  --viewer-port <port>           Viewer HTTP port (default: 6411)
  --web-bind <host:port>         Viewer WS bind (default: 127.0.0.1:6412)
  --live-bind <host:port>        Runtime live bind (default: 127.0.0.1:6413)
  --viewer-static-dir <path>     Viewer static dir (default: crates/oasis7_viewer)
  --store-backend <mode>         Override hosted account store backend.
                                 Defaults: local=file, staging=inherit
  --launcher-bin <path>          Reuse an existing launcher binary
  --local-server-bin <path>       Reuse an existing oasis7_local_server binary
  --world-fixture-bin <path>     Local only, prebuilt test_tier_full chain runtime
                                 libtest executable (required for local --skip-build)
  --check-model-management       Verify the retired hosted model path without any provider key
  --skip-build                   Do not build launcher before smoke
  -h, --help                     Show this help

Examples:
  ./scripts/hosted-account-staging-smoke.sh --login-handle qa@example.org --otp-fetch-command ./read-otp.sh
  ./scripts/hosted-account-staging-smoke.sh --mode staging \
    --login-handle qa-staging@example.com \
    --otp-fetch-command 'scripts/read-staging-otp.sh'
USAGE
}

wait_for_tcp_listener() {
  local host=$1
  local port=$2
  local timeout_secs=${3:-20}
  local step
  for step in $(seq 1 "$timeout_secs"); do
    if python3 - "$host" "$port" <<'PY'
import socket
import sys

host = sys.argv[1]
port = int(sys.argv[2])
try:
    with socket.create_connection((host, port), timeout=1):
        pass
except OSError:
    raise SystemExit(1)
raise SystemExit(0)
PY
    then
      return 0
    fi
    sleep 1
  done
  return 1
}

is_tcp_listener_open() {
  local host=$1
  local port=$2
  wait_for_tcp_listener "$host" "$port" 1
}

require_tool() {
  local tool=$1
  command -v "$tool" >/dev/null 2>&1 || {
    echo "error: required tool is missing: $tool" >&2
    exit 1
  }
}

run_id="hosted-account-smoke-$(date +%Y%m%d-%H%M%S)"
mode="local"
login_handle="${OASIS7_HOSTED_ACCOUNT_SMOKE_LOGIN_HANDLE:-}"
otp_fetch_command="${OASIS7_HOSTED_ACCOUNT_OTP_FETCH_COMMAND:-}"
otp_timeout_secs=90
startup_timeout_secs=120
out_root="output/playwright/hosted-account"
viewer_host="127.0.0.1"
check_browser_continue=0
viewer_port="6411"
web_bind="127.0.0.1:6412"
live_bind="127.0.0.1:6413"
viewer_static_dir="crates/oasis7_viewer"
store_backend=""
launcher_bin=""
local_server_bin=""
skip_build=0
release_web_fixture_bin=""
check_model_management=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --mode)
      mode="${2:-}"
      shift 2
      ;;
    --login-handle)
      login_handle="${2:-}"
      shift 2
      ;;
    --otp-fetch-command)
      otp_fetch_command="${2:-}"
      shift 2
      ;;
    --otp-timeout)
      otp_timeout_secs="${2:-}"
      shift 2
      ;;
    --startup-timeout)
      startup_timeout_secs="${2:-}"
      shift 2
      ;;
    --out-dir)
      out_root="${2:-}"
      shift 2
      ;;
    --viewer-host)
      viewer_host="${2:-}"
      shift 2
      ;;
    --check-browser-continue)
      check_browser_continue=1
      shift
      ;;
    --viewer-port)
      viewer_port="${2:-}"
      shift 2
      ;;
    --web-bind)
      web_bind="${2:-}"
      shift 2
      ;;
    --live-bind)
      live_bind="${2:-}"
      shift 2
      ;;
    --viewer-static-dir)
      viewer_static_dir="${2:-}"
      shift 2
      ;;
    --store-backend)
      store_backend="${2:-}"
      shift 2
      ;;
    --launcher-bin)
      launcher_bin="${2:-}"
      shift 2
      ;;
    --local-server-bin)
      local_server_bin="${2:-}"
      shift 2
      ;;
    --world-fixture-bin)
      release_web_fixture_bin="${2:-}"
      shift 2
      ;;
    --check-model-management)
      check_model_management=1
      shift
      ;;
    --skip-build)
      skip_build=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "error: unknown option $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

[[ "$mode" == "local" || "$mode" == "staging" ]] || {
  echo "error: --mode must be local or staging" >&2
  exit 2
}
[[ "$viewer_host" == "127.0.0.1" ]] || {
  echo "error: Identity v2 smoke requires --viewer-host 127.0.0.1" >&2
  exit 2
}
[[ "$otp_timeout_secs" =~ ^[0-9]+$ ]] && [[ "$otp_timeout_secs" -gt 0 ]] || {
  echo "error: --otp-timeout must be a positive integer" >&2
  exit 2
}
[[ "$startup_timeout_secs" =~ ^[0-9]+$ ]] && [[ "$startup_timeout_secs" -gt 0 ]] || {
  echo "error: --startup-timeout must be a positive integer" >&2
  exit 2
}
[[ "$viewer_port" =~ ^[0-9]+$ ]] && [[ "$viewer_port" -gt 0 ]] || {
  echo "error: --viewer-port must be a positive integer" >&2
  exit 2
}
for address in "$web_bind" "$live_bind"; do
  [[ "$address" =~ ^127\.0\.0\.1:([1-9][0-9]{0,4})$ && "${BASH_REMATCH[1]}" -le 65535 ]] || {
    echo "error: smoke bind addresses must use 127.0.0.1 and a valid port" >&2
    exit 2
  }
done
[[ -n "$login_handle" ]] || {
  echo "error: --login-handle cannot be empty" >&2
  exit 2
}

if [[ -z "$store_backend" ]]; then
  if [[ "$mode" == "local" ]]; then
    store_backend="file"
  else
    store_backend="inherit"
  fi
fi

require_tool python3
[[ -n "$otp_fetch_command" ]] || { echo "error: an OTP fetch command is required" >&2; exit 2; }
[[ "$mode" != local || "$store_backend" == file ]] || {
  echo "error: local mode requires an isolated file store" >&2; exit 2
}
# Hosted smoke never starts a managed writer or delegates Agent operations.
unset OASIS7_LOCAL_WORLD_DIR OASIS7_LOCAL_NODE_CONFIG OASIS7_LOCAL_NODE_ID
unset OASIS7_WORLD_SERVICE_AGENT_PRIVATE_KEY OASIS7_WORLD_SERVICE_AGENT_DELEGATION_GENERATION
if [[ "$mode" == local ]]; then
  # Only the signed fixture may provide service credentials in local mode.
  for name in "${!OASIS7_WORLD_SERVICE_@}"; do unset "$name"; done
  unset OASIS7_AGENT_CLIENT_CONFIG OASIS7_HOSTED_RUNTIME_LIVE_BIND
  if [[ "$skip_build" == 1 && -z "$release_web_fixture_bin" ]]; then
    echo "error: local --skip-build requires --world-fixture-bin" >&2
    exit 2
  fi
  if [[ -n "$release_web_fixture_bin" && ! -x "$release_web_fixture_bin" ]]; then
    echo "error: missing executable --world-fixture-bin" >&2
    exit 2
  fi
else
  [[ -z "$release_web_fixture_bin" ]] || {
    echo "error: --world-fixture-bin is for local mode only" >&2; exit 2
  }
  [[ "${OASIS7_HOSTED_IDENTITY_ENVIRONMENT:-}" == staging ]] || {
    echo "error: staging requires OASIS7_HOSTED_IDENTITY_ENVIRONMENT=staging" >&2; exit 2
  }
  [[ "${OASIS7_HOSTED_IDENTITY_V2_ENABLED:-}" == 1 && "${OASIS7_HOSTED_EMAIL_ENABLED:-}" == 1 ]] || {
    echo "error: staging requires configured Identity v2 and email delivery" >&2; exit 2
  }
  for name in OASIS7_WORLD_SERVICE_{ENDPOINT,PUBLIC_KEY,WORLD_ID,GENESIS_DIGEST,SCOPE,READ_PRIVATE_KEY} \
      OASIS7_HOSTED_WORLD_ID OASIS7_HOSTED_WEBAUTHN_ORIGINS; do
    [[ "${!name:-}" == *[![:space:]]* ]] || {
      echo "error: staging requires $name" >&2; exit 2
    }
  done
  [[ "$OASIS7_WORLD_SERVICE_WORLD_ID" == "$OASIS7_HOSTED_WORLD_ID" ]] || {
    echo "error: hosted and staging World Service identities differ" >&2; exit 2
  }
fi

umask 077
mkdir -p "$out_root"
run_dir="$(mktemp -d "$out_root/$run_id.XXXXXXXX")"
unset OASIS7_HOSTED_ACCOUNT_OTP_FETCH_COMMAND OASIS7_HOSTED_ACCOUNT_SMOKE_LOGIN_HANDLE
if [[ "$mode" == local ]]; then
  # Keep one namespace and one set of keys across the restart.
  random_key() { python3 -c 'import secrets; print(secrets.token_hex(32))'; }
  export OASIS7_HOSTED_IDENTITY_V2_ENABLED=1 OASIS7_HOSTED_EMAIL_ENABLED=1
  export OASIS7_HOSTED_ACCOUNT_REGISTRATION_ENABLED=1
  export OASIS7_HOSTED_IDENTITY_SERVICE_ID=smoke OASIS7_HOSTED_IDENTITY_ENVIRONMENT=local
  export OASIS7_HOSTED_IDENTITY_INSTANCE_EPOCH=1 OASIS7_HOSTED_WORLD_IDENTITY_SCOPE=smoke
  export OASIS7_HOSTED_WEBAUTHN_RP_ID=smoke.example.org
  export OASIS7_HOSTED_WEBAUTHN_ORIGINS=https://smoke.example.org
  export OASIS7_HOSTED_WORLD_ADMISSION_MODE=open_preview
  export OASIS7_HOSTED_IDENTITY_SESSION_KEY OASIS7_HOSTED_IDENTITY_EMAIL_KEY
  export OASIS7_HOSTED_REGISTRATION_ISSUER_PRIVATE_KEY OASIS7_HOSTED_AUTHORIZATION_ISSUER_PRIVATE_KEY
  OASIS7_HOSTED_IDENTITY_SESSION_KEY="$(random_key)"
  OASIS7_HOSTED_IDENTITY_EMAIL_KEY="$(random_key)"
  OASIS7_HOSTED_REGISTRATION_ISSUER_PRIVATE_KEY="$(random_key)"
  OASIS7_HOSTED_AUTHORIZATION_ISSUER_PRIVATE_KEY="$(random_key)"
fi
if [[ "$check_model_management" == 1 ]]; then
  OASIS7_AGENT_CLIENT_CONFIG="$(cd "$run_dir" && pwd -P)/model-management.toml"
  export OASIS7_AGENT_CLIENT_CONFIG
  python3 - "$OASIS7_AGENT_CLIENT_CONFIG" <<'PY_CONFIG'
import json
import os
import sys
from pathlib import Path

origin = os.environ["OASIS7_HOSTED_WEBAUTHN_ORIGINS"].split(",")[0].strip()
Path(sys.argv[1]).write_text(f"""enabled = true
public_origin = {json.dumps(origin, ensure_ascii=False)}
display_name = "Hosted smoke"
location = "Loopback"
memory_only_controls_confirmed = true

[limits]
max_calls = 1
max_tokens = 1000
max_input_tokens = 512
max_output_tokens = 256
max_concurrent = 1
lease_ms = 120000
absolute_ms = 120000
renew_interval_ms = 30000

[[presets]]
id = "management-smoke"
provider = "deepseek"
protocol = "chat_completions"
model = "deepseek-chat"
routes = []
revision = 1

[presets.limits]
max_input_bytes = 8192
max_response_bytes = 2097152
max_output_tokens = 256
timeout_ms = 30000
""", encoding="utf-8")
PY_CONFIG
fi
if [[ "$store_backend" != inherit ]]; then
  export OASIS7_HOSTED_ACCOUNT_STORE_BACKEND="$store_backend"
fi

if [[ -z "$launcher_bin" ]]; then
  launcher_bin="$(oasis7_cargo_dev_debug_bin_dir "$repo_root")/oasis7_game_launcher"
fi
if [[ -z "$local_server_bin" ]]; then
  local_server_bin="$(oasis7_cargo_dev_debug_bin_dir "$repo_root")/oasis7_local_server"
fi

if [[ "$skip_build" != "1" ]]; then
  OASIS7_CARGO_DEV_REPO_ROOT="$repo_root" oasis7_cargo_dev build -q -p oasis7_launcher_backend -p oasis7_chain_runtime --features oasis7_chain_runtime/legacy-viewer-host --bin oasis7_game_launcher --bin oasis7_local_server
fi

[[ -x "$launcher_bin" ]] || {
  echo "error: expected launcher binary at $launcher_bin" >&2
  exit 1
}
[[ -x "$local_server_bin" ]] || {
  echo "error: expected local_server binary at $local_server_bin" >&2
  exit 1
}
[[ -d "$viewer_static_dir" ]] || {
  echo "error: viewer static dir does not exist: $viewer_static_dir" >&2
  exit 1
}

start_local_world_service() {
  # The World Service test process needs no SMTP or account credentials.
  # Shadow the exported values only for the duration of build and startup.
  local name
  for name in "${!OASIS7_HOSTED_@}"; do
    case "$name" in
      *_PASSWORD|*_KEY|*_SECRET|*_TOKEN) local "$name=" ;;
    esac
  done
  if [[ -z "$release_web_fixture_bin" ]]; then
    release_web_fixture_build "$run_dir/fixture-build.json"
  fi
  release_web_fixture_start "$run_dir"
}

launcher_pid=""
cleanup() {
  local exit_code=$?
  trap - EXIT INT TERM
  if [[ -n "$launcher_pid" ]] && kill -0 "$launcher_pid" >/dev/null 2>&1; then
    kill "$launcher_pid" >/dev/null 2>&1 || true
    wait "$launcher_pid" >/dev/null 2>&1 || true
  fi
  release_web_fixture_stop
  if [[ -n "$local_state" ]]; then rm -rf -- "$local_state"; fi
  exit "$exit_code"
}
local_state=""
trap cleanup EXIT INT TERM
if [[ "$mode" == local ]]; then
  start_local_world_service
  export OASIS7_HOSTED_WORLD_ID="$OASIS7_WORLD_SERVICE_WORLD_ID"
  local_state="$(mktemp -d)"
  export OASIS7_HOSTED_REGISTRATION_REPLAY_LEDGER_PATH="$local_state/replay.json"
  export OASIS7_HOSTED_PLAYER_SESSION_LEDGER_PATH="$local_state/sessions.json"
  export OASIS7_HOSTED_IDENTITY_SQLITE_PATH="$local_state/identity.sqlite"
fi

start_launcher() {
  local log_path=$1
  release_web_check_process "$release_web_fixture_pid" fixture "${release_web_fixture_log:-/dev/null}"
  is_tcp_listener_open "$viewer_host" "$viewer_port" && {
    echo "error: launcher HTTP port is already in use before start: ${viewer_host}:${viewer_port}" >&2
    return 1
  }

  OASIS7_LOCAL_SERVER_BIN="$local_server_bin" \
    "$launcher_bin" \
    --deployment-mode hosted_public_join \
    --viewer-static-dir "$viewer_static_dir" \
    --viewer-host "$viewer_host" \
    --viewer-port "$viewer_port" \
    --web-bind "$web_bind" \
    --live-bind "$live_bind" \
    --chain-disable \
    --no-open-browser >"$log_path" 2>&1 &
  launcher_pid=$!
  local step
  for step in $(seq 1 "$startup_timeout_secs"); do
    if ! kill -0 "$launcher_pid" >/dev/null 2>&1; then
      echo "error: launcher exited before opening ${viewer_host}:${viewer_port}" >&2
      tail -n 120 "$log_path" >&2 || true
      return 1
    fi
    if is_tcp_listener_open "$viewer_host" "$viewer_port"; then
      release_web_check_startup
      return 0
    fi
    sleep 1
  done

  echo "error: timeout waiting for launcher HTTP listener on ${viewer_host}:${viewer_port}" >&2
  tail -n 120 "$log_path" >&2 || true
  return 1
}

stop_launcher() {
  if [[ -n "$launcher_pid" ]] && kill -0 "$launcher_pid" >/dev/null 2>&1; then
    kill "$launcher_pid" >/dev/null 2>&1 || true
    wait "$launcher_pid" >/dev/null 2>&1 || true
  fi
  launcher_pid=""
}

login_round() {
  SMOKE_MAILBOX="$login_handle" SMOKE_OTP_COMMAND="$otp_fetch_command" \
    python3 - "$viewer_port" "$otp_timeout_secs" "$1" "$run_dir" "$check_model_management" "$check_browser_continue" <<'PY'
import http.client
import json
import os
import re
import subprocess
import sys
import time
from http.cookies import SimpleCookie

port, timeout, attempt, directory, check_management, check_continue = sys.argv[1:]
origin = os.environ["OASIS7_HOSTED_WEBAUTHN_ORIGINS"].split(",")[0].strip()
cookies = SimpleCookie()
csrf = None

def exchange(path, payload=None, *, status=200, cookie_header=None, html=False):
    # Only send cookies back to this one local launcher. Never follow redirects.
    connection = http.client.HTTPConnection("127.0.0.1", int(port), timeout=30)
    headers = {"Origin": origin, "Sec-Fetch-Site": "same-origin"}
    if cookie_header is not None:
        headers["Cookie"] = cookie_header
    elif cookies:
        headers["Cookie"] = "; ".join(k + "=" + v.value for k, v in cookies.items())
    if payload is not None:
        headers.update({"Content-Type": "application/json", "X-Oasis7-CSRF": csrf})
    try:
        connection.request("GET" if payload is None else "POST",
                           path,
                           None if payload is None else json.dumps(payload), headers)
        reply = connection.getresponse()
        if reply.status != status:
            raise SystemExit(f"{attempt}: {path} returned HTTP {reply.status}; expected {status}")
        if cookie_header is None:
            for value in reply.headers.get_all("Set-Cookie", []):
                cookies.load(value)
        result = reply.read() if html else json.load(reply)
    finally:
        connection.close()
    return result

def request(path, payload=None):
    global csrf
    result = exchange("/api/public/hosted-account/v2" + path, payload)
    if result.get("api_version") != 2 or result.get("ok") is not True:
        raise SystemExit(f"{attempt}: invalid Identity v2 reply for {path}")
    csrf = result.get("csrf_token", csrf)
    return result

def verify_revoked(cookie):
    denied = exchange("/api/public/hosted-account/v2/session", status=401, cookie_header=cookie)
    if (denied.get("api_version") != 2 or denied.get("ok") is not False
            or denied.get("error_code") != "session_expired"
            or any(key in denied for key in ("account", "authentication", "grant", "world"))):
        raise SystemExit(f"{attempt}: missing explicit Identity v2 session revocation")

if attempt == "second":
    with os.fdopen(3, "r") as previous:
        previous_account, previous_cookie = json.load(previous)
    verify_revoked(previous_cookie)

def verify_continue():
    if check_continue != "1":
        return
    # Confirm that neither the URL nor an authenticated cookie can select
    # a different world, signing service or upstream in the injected config.
    enabled = os.environ.get("OASIS7_BROWSER_ORTHOGONAL_CONTINUE_ENABLED", "0")
    if enabled not in ("0", "1"):
        raise SystemExit("invalid Continue opt-in")
    path = "/viewer.html?orthogonalContinue=" + ("0" if enabled == "1" else "1")
    html = exchange(path + "&endpoint=https://other.example&world_id=other", html=True)
    nodes = re.findall(rb'<script id="oasis7-viewer-runtime-config" type="application/json">([^<]*)</script>', html)
    if len(nodes) != 1:
        raise SystemExit("expected exactly one Viewer runtime config")
    config = json.loads(nodes[0])
    if config.get("deploymentMode") != "hosted_public_join":
        raise SystemExit("Viewer is not using the hosted deployment")
    if enabled == "0":
        if "orthogonalContinue" in config:
            raise SystemExit("Continue exposed without opt-in")
        return
    trust = json.loads(os.environ["OASIS7_HOSTED_PARTICIPANT_ENTRY_TRUST"])
    # Compare against the independent World Service config: comparing only
    # the participant trust used by the Launcher would accept a wrong deployment.
    expected = {"world": {"world_id": os.environ["OASIS7_WORLD_SERVICE_WORLD_ID"],
                          "genesis_digest": os.environ["OASIS7_WORLD_SERVICE_GENESIS_DIGEST"]},
                "servicePublicKey": os.environ["OASIS7_WORLD_SERVICE_PUBLIC_KEY"]}
    if (expected["world"]["world_id"] != os.environ["OASIS7_HOSTED_WORLD_ID"]
            or expected != {"world": trust["world"], "servicePublicKey": trust["service_public_key"]}
            or config.get("orthogonalContinue") != expected):
        raise SystemExit("Continue deployment pins mismatch")

verify_continue()
if not request("/capabilities")["email"]["available"] or not csrf:
    raise SystemExit("Identity v2 email unavailable")
mailbox = os.environ["SMOKE_MAILBOX"]
options = request("/email/login/options", {"email": mailbox})
challenge = options["otp_id"]
# Exclude launcher-only configuration from the operator's mailbox reader.
env = {key: val for key, val in os.environ.items()
       if not key.startswith(("OASIS7_HOSTED_", "OASIS7_WORLD_SERVICE_", "OASIS7_RELEASE_WEB_FIXTURE_", "SMOKE_"))
       and key != "OASIS7_AGENT_CLIENT_CONFIG"}
env.update(HOSTED_ACCOUNT_LOGIN_HANDLE=mailbox, HOSTED_ACCOUNT_CHALLENGE_ID=challenge,
           HOSTED_ACCOUNT_LOGIN_ATTEMPT=attempt, HOSTED_ACCOUNT_SMOKE_RUN_DIR=directory)
deadline = time.monotonic() + int(timeout)
while time.monotonic() < deadline:
    try:
        fetch = subprocess.run(["bash", "-c", os.environ["SMOKE_OTP_COMMAND"]],
                               env=env, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                               timeout=max(0.01, deadline - time.monotonic()), text=True)
    except subprocess.TimeoutExpired:
        break
    if fetch.returncode == 0 and re.fullmatch(r"[0-9]{6}", fetch.stdout.strip()):
        break
    time.sleep(1)
if time.monotonic() >= deadline:
    raise SystemExit("OTP delivery timed out")
result = request("/email/login/complete", {"otp_id": challenge, "operation_id": challenge,
                                           "code": fetch.stdout.strip()})
identity = result["account"]["account_id"]
if result["phase"] != "authenticated" or not isinstance(identity, str) or not re.fullmatch(r"[A-Za-z0-9_-]{1,128}", identity):
    raise SystemExit("login did not produce an authenticated account")
if result["world"]["state"] != "not_requested" or "grant" in result:
    raise SystemExit("email login must not grant world access")
session = request("/session")
if session["authentication"]["state"] != "authenticated" or session["authentication"]["method"] != "email" \
        or session["account"]["account_id"] != identity:
    raise SystemExit("unexpected session identity")
if session["world"]["state"] != "not_requested" or "grant" in session:
    raise SystemExit("session read must not grant world access")
if not cookies.get("__Host-oasis7_sid") or not re.fullmatch(r"[A-Za-z0-9_-]{1,128}", cookies["__Host-oasis7_sid"].value):
    raise SystemExit("missing authenticated session cookie")
retired_session = "__Host-oasis7_sid=" + cookies["__Host-oasis7_sid"].value
if attempt == "second" and (previous_account != identity or previous_cookie == retired_session):
    raise SystemExit("restart must preserve the account and issue a distinct session")
verify_continue()
model_base = "/v1/agent-client"
if check_management == "1":
    capability = exchange(f"{model_base}/capabilities")
    if (capability.get("ok") is not True or capability.get("enabled") is not True
            or capability.get("authenticated") is not True
            or capability.get("legacy_execution_policy") != "management_only"
            or capability.get("executor_available") is not False):
        raise SystemExit(f"{attempt}: hosted model management capability missing")
    before = exchange(f"{model_base}/model-connections")
    denied = exchange(f"{model_base}/model-connections",
                      {"preset_id": "management-smoke", "consent": True}, status=409)
    if (denied.get("ok") is not False
            or denied.get("error_code") != "legacy_execution_disabled"):
        raise SystemExit(f"{attempt}: hosted model creation did not fail closed")
    after = exchange(f"{model_base}/model-connections")
    if before.get("ok") is not True or before.get("connections") != [] or before != after:
        raise SystemExit(f"{attempt}: rejected creation changed the connection list")

request("/logout", {})
if cookies.get("__Host-oasis7_sid") and cookies["__Host-oasis7_sid"].value:
    raise SystemExit("logout did not clear the session")
verify_revoked(retired_session)
if check_management == "1":
    unavailable = exchange(f"{model_base}/capabilities", cookie_header=retired_session)
    if (unavailable.get("enabled") is not False or unavailable.get("authenticated") is not False
            or unavailable.get("reason") != "authentication_required"):
        raise SystemExit(f"{attempt}: logged-out session still has model management capability")
    denied = exchange(f"{model_base}/model-connections", status=401, cookie_header=retired_session)
    if denied.get("error_code") != "session_expired":
        raise SystemExit(f"{attempt}: logged-out session still has model management access")
if attempt == "first":
    # This stream goes only to the second verification process via an anonymous pipe.
    print(json.dumps([identity, retired_session]))
PY
}

start_launcher "$run_dir/launcher-first.log"
# Carry only the already-revoked cookie and account ID across the restart.
# Never put either in argv, shell variables, environment or report files.
exec 3< <(login_round first)
wait "$!"
stop_launcher 3<&-
# The durable per-address delivery limit is one OTP per minute.
sleep 61 3<&-
start_launcher "$run_dir/launcher-second.log" 3<&-
login_round second
exec 3<&-
release_web_check_startup
stop_launcher
if [[ "$check_model_management" == 1 ]]; then
  echo '{"api_version":2,"ok":true,"same_account":true,"logout":true,"revoked_after_restart":true,"hosted_model_management":true}'
else
  echo '{"api_version":2,"ok":true,"same_account":true,"logout":true,"revoked_after_restart":true}'
fi > "$run_dir/hosted-account-smoke-summary.json"
echo "Identity v2 email continuity passed. Report in $run_dir"
