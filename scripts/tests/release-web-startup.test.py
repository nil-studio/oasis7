#!/usr/bin/env python3
"""Behavioral startup regressions; no Cargo or browser dependencies."""
import pathlib
import subprocess
import time
import tempfile
import json
import functools
import sys
import os
import shutil
import http.server
import threading
import unittest
import socket
import urllib.error
import urllib.request
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = pathlib.Path(__file__).resolve().parents[2]

class StartupTests(unittest.TestCase):

    def test_email_smoke_replays_revoked_cookie_before_second_login(self):
        runner = (ROOT / "scripts/hosted-account-staging-smoke.sh").read_text()
        # Exercise both real login rounds and the pipe between them, with a
        # loopback responder and simulated restart instead of a one-minute wait.
        code = """set -euo pipefail
run_dir=$1 viewer_port=$2 otp_timeout_secs=3 login_handle=qa@example.test
otp_fetch_command='echo 009876' check_browser_continue=0
export OASIS7_HOSTED_WEBAUTHN_ORIGINS=https://smoke.example.org
start_launcher() { :; }
stop_launcher() { :; }
sleep() { test "$1" == 61; }
release_web_check_startup() { :; }
""" + runner[runner.index("login_round() {"):]

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                path = self.path.split("/v2/")[-1]
                paths.append(path)
                response = dict(api_version=2, ok=True)
                cookie, status = None, 200
                if path == "/v1/agent-client/capabilities":
                    response = dict(ok=True, enabled=False, authenticated=False, executor_available=False,
                                    reason="deployment_unavailable")
                elif path == "/v1/agent-client/model-connections":
                    status = 404
                    response = dict(ok=False, error_code="not_found")
                elif path == "capabilities":
                    response.update(email={"available": True}, csrf_token="csrf")
                elif path == "email/login/options":
                    response.update(otp_id="otp")
                elif path == "logout":
                    cookie = ""
                elif path == "session" and paths.count("logout") == paths.count("email/login/complete"):
                    replays.append(self.headers.get("Cookie"))
                    status = 200 if failure == len(replays) else 401
                    response.update(ok=False, error_code="session_expired")
                else:
                    response.update(phase="authenticated", account={"account_id": "mail-account"},
                                    authentication={"state": "authenticated", "method": "email"},
                                    world={"state": "not_requested"})
                    if path == "email/login/complete":
                        cookie = "private-" + str(paths.count(path))
                self.send_response(status)
                if cookie is not None:
                    self.send_header("Set-Cookie", "__Host-oasis7_sid=" + cookie + "; Path=/; Secure")
                self.end_headers()
                self.wfile.write(json.dumps(response).encode())

            do_POST = do_GET

        with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            try:
                for failure in (1, 2, 3, None):
                    with self.subTest(replay=failure), tempfile.TemporaryDirectory() as tmp:
                        paths, replays = [], []
                        result = subprocess.run(["bash", "-c", code, "_", tmp, str(server.server_port)],
                                                text=True, capture_output=True, timeout=10)
                        summary = Path(tmp, "hosted-account-smoke-summary.json")
                        self.assertNotIn("private-", result.stdout + result.stderr)
                        self.assertEqual(replays, ["__Host-oasis7_sid=private-" + n
                                                  for n in ("1", "1", "2")[:failure]])
                        if failure:
                            self.assertNotEqual(result.returncode, 0)
                            self.assertIn("expected 401", result.stderr)
                            self.assertFalse(summary.exists())
                            self.assertEqual(paths.count("capabilities"), 1 if failure < 3 else 2)
                        else:
                            self.assertEqual(result.returncode, 0, result.stderr)
                            self.assertTrue(json.loads(summary.read_text())["revoked_after_restart"])
                            self.assertTrue(json.loads(summary.read_text())["hosted_model_routes_retired"])
                            self.assertEqual(paths.count("/v1/agent-client/capabilities"), 4)
                            self.assertEqual(paths.count("/v1/agent-client/model-connections"), 8)
                            self.assertNotIn("private-", summary.read_text())
            finally:
                server.shutdown()
                thread.join()

    def test_email_smoke_checks_continue_against_independent_service_pins(self):
        source = (ROOT / "scripts/hosted-account-staging-smoke.sh").read_text()
        probe = "def verify_continue():" + source.split("def verify_continue():", 1)[1].split("\nverify_continue()", 1)[0]
        world = {"world_id": "world", "genesis_digest": "root"}
        pins = {"world": world, "servicePublicKey": "ab" * 32}
        runtime = {"deploymentMode": "hosted_public_join"}
        env = {"OASIS7_HOSTED_WORLD_ID": "world", "OASIS7_WORLD_SERVICE_WORLD_ID": "world",
               "OASIS7_WORLD_SERVICE_GENESIS_DIGEST": "root", "OASIS7_WORLD_SERVICE_PUBLIC_KEY": "ab" * 32,
               "OASIS7_HOSTED_PARTICIPANT_ENTRY_TRUST": json.dumps({"world": world, "service_public_key": "ab" * 32})}
        code = """import json, os, re, sys
check_continue = "1"
def exchange(path, *, html):
    return ('<script id="oasis7-viewer-runtime-config" type="application/json">' + sys.argv[1] + '</script>').encode()
""" + probe + "\nverify_continue()"

        def check(success):
            result = subprocess.run([sys.executable, "-c", code, json.dumps(runtime)], env=env,
                                    text=True, capture_output=True, timeout=10)
            self.assertEqual(result.returncode, 0 if success else 1, result.stderr)
            if not success:
                self.assertIn("Continue", result.stderr)

        check(True)
        runtime["orthogonalContinue"] = pins
        check(False)
        env["OASIS7_BROWSER_ORTHOGONAL_CONTINUE_ENABLED"] = "1"
        check(True)
        for key in ("WORLD_ID", "GENESIS_DIGEST", "PUBLIC_KEY"):
            name = "OASIS7_WORLD_SERVICE_" + key
            original = env[name]
            env[name] = "bc" * 32
            check(False)
            env[name] = original

    def test_retention_sample_requires_canonical_viewer_and_labels_test_api_evidence(self):
        runner = ROOT / "scripts/collect-active-llm-retention-sample.sh"
        source = runner.read_text()
        # Exercise the production shell predicate, without launching a browser.
        predicate = source.split("\nrequire_canonical_viewer_state() {\n", 1)[1].split("\n}\n", 1)[0]
        predicate = "require_canonical_viewer_state() {\n" + predicate + "\n}"
        self.assertLess(source.index('require_canonical_viewer_state "$initial_state"'),
                        source.index('log_note step8'))
        for mode in ("viewer", "software_safe", "observer", None):
            state = {} if mode is None else {"renderMode": mode}
            run = subprocess.run(
                ["bash", "-c", 'source "$1"; eval "$2"; require_canonical_viewer_state "$3"',
                 "_", str(ROOT / "scripts/agent-browser-lib.sh"), predicate, json.dumps(state)],
                capture_output=True, text=True, timeout=10,
            )
            self.assertEqual(run.returncode, 0 if mode == "viewer" else 1, run.stderr)
        # Exercise the production sample projection, timeline writer and summary
        # writer together. Passing full state directly to the summary would
        # conceal a dropped renderMode in the real sampling path.
        # This is a test-API contract, not a playtest.
        serializer = source.split('python3 - "$elapsed_ms" "$sample_state" <<\'PY\' >>"$play_samples_jsonl_path"\n', 1)[1].split("\nPY\n", 1)[0]
        timeline_writer = source.split('"$final_state" <<\'PY\'\n', 1)[1].split("\nPY\n", 1)[0]
        writer = source.split('"$console_errors_log" <<\'PY\'\n', 1)[1].split("\nPY\n", 1)[0]
        state = {
            "renderMode": "viewer", "connectionStatus": "connected",
            "selectedKind": "agent", "selectedId": "agent-1", "logicalTime": 8,
            "lastControlFeedback": {"stage": "completed_advanced"},
            "gameplaySummary": {"stageId": "post_onboarding",
                                "goalId": "post_onboarding.choose_midloop_path",
                                "progressPercent": 50},
        }
        advanced = dict(state, logicalTime=12,
                        gameplaySummary=dict(state["gameplaySummary"], progressPercent=95))
        for mode in ("viewer", "software_safe", None):
            with self.subTest(mode=mode), tempfile.TemporaryDirectory() as temp:
                root = pathlib.Path(temp)
                sample = dict(advanced)
                if mode is None:
                    sample.pop("renderMode")
                else:
                    sample["renderMode"] = mode
                # An earlier canonical observation must not hide later drift.
                sample_lines = []
                for elapsed, observed in ((100, state), (200, sample)):
                    projected = subprocess.run(
                        [sys.executable, "-c", serializer, str(elapsed), json.dumps(observed)],
                        capture_output=True, text=True, timeout=10,
                    )
                    self.assertEqual(projected.returncode, 0, projected.stderr)
                    record = json.loads(projected.stdout)
                    self.assertEqual(record["marker"], "play_sample")
                    self.assertIn("renderMode", record["state"])
                    self.assertEqual(record["state"]["renderMode"], observed.get("renderMode"))
                    sample_lines.append(projected.stdout)
                (root / "samples").write_text("".join(sample_lines))
                timeline = subprocess.run(
                    [sys.executable, "-c", timeline_writer, str(root / "samples"),
                     str(root / "timeline"), "200", "200", "100", "{}",
                     json.dumps(state), json.dumps(advanced), "{}", json.dumps(advanced)],
                    capture_output=True, text=True, timeout=10,
                )
                self.assertEqual(timeline.returncode, 0, timeline.stderr)
                payloads = {
                    "browser": {"state": state}, "initial": state, "step8": state,
                    "entry": state,
                }
                for name, payload in payloads.items():
                    (root / name).write_text(json.dumps(payload))
                summary, markdown = root / "summary.json", root / "summary.md"
                run = subprocess.run(
                    [sys.executable, "-c", writer, str(summary), str(markdown),
                     "http://localhost/viewer.html?test_api=1", "",
                     *[str(root / name) for name in ("browser", "initial", "step8",
                         "entry", "timeline", "samples", "entry-body", "final-body",
                         "initial-shot", "entry-shot", "final-shot", "console", "errors")]],
                    capture_output=True, text=True, timeout=10,
                )
                self.assertEqual(run.returncode, 0, run.stderr)
                result = json.loads(summary.read_text())
                expected = "pass" if mode == "viewer" else "watch"
                self.assertEqual(result["trustGateResult"], expected)
                self.assertEqual(result["firstCapabilityResult"], expected)
                self.assertEqual(result["driver"], "explicit_test_api")
                self.assertIs(result["playerL4L5Eligible"], False)
                self.assertIn("not player L4/L5 or RC", markdown.read_text())

    def test_explicit_canonical_only_viewer_server_uses_real_http_404(self):
        # Only a localhost serving/route contract; not public Pages/CDN or L4.
        with tempfile.TemporaryDirectory(prefix="viewer-canonical-http-") as temp:
            root = pathlib.Path(temp)
            scripts = root / "scripts"
            scripts.mkdir()
            viewer_dist = root / "crates/oasis7_viewer/dist"
            viewer_dist.mkdir(parents=True)
            shutil.copyfile(ROOT / "scripts/run-viewer-web.sh", scripts / "run-viewer-web.sh")
            builder = scripts / "build-viewer-software-safe.sh"
            builder.write_text("""#!/usr/bin/env bash
set -euo pipefail
: > "$BUILD_ARGS_LOG"
if (( $# > 0 )); then
  printf '%s\n' "$@" > "$BUILD_ARGS_LOG"
fi
dist="$(cd "$(dirname "$0")/.." && pwd)/crates/oasis7_viewer/dist"
mkdir -p "$dist"
printf '<!doctype html><script type="module" src="./viewer.js"></script>\n' > "$dist/index.html"
cp "$dist/index.html" "$dist/viewer.html"
printf 'canonical js\n' > "$dist/viewer.js"
printf 'canonical claim\n' > "$dist/viewer_first_agent_claim_evidence.html"
if (( $# == 0 )); then
  printf 'legacy alias\n' > "$dist/software_safe.html"
  printf 'legacy js\n' > "$dist/software_safe.js"
  printf 'legacy claim\n' > "$dist/software_safe_first_agent_claim_evidence.html"
else
  [[ $# == 1 && "$1" == --canonical-only ]]
  rm -f "$dist/software_safe.html" "$dist/software_safe.js" \
    "$dist/software_safe_first_agent_claim_evidence.html"
fi
""")
            builder.chmod(0o755)
            copier = scripts / "copy-viewer-web-dist.sh"
            copier.write_text("""#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "$@" > "$COPY_ARGS_LOG"
""")
            copier.chmod(0o755)
            stub_bin = root / "bin"
            stub_bin.mkdir()
            npm = stub_bin / "npm"
            npm.write_text("#!/bin/sh\nexit 0\n")
            npm.chmod(0o755)
            build_args = root / "build-args"
            copy_args = root / "copy-args"
            env = dict(os.environ, PATH=str(stub_bin) + os.pathsep + os.environ["PATH"],
                       BUILD_ARGS_LOG=str(build_args), COPY_ARGS_LOG=str(copy_args))

            duplicate = subprocess.run(
                ["bash", str(scripts / "run-viewer-web.sh"),
                 "--canonical-only", "--canonical-only"],
                env=env, capture_output=True, text=True, timeout=5,
            )
            self.assertEqual(duplicate.returncode, 2, duplicate.stderr)
            self.assertFalse(build_args.exists())

            for canonical in (False, True):
                with self.subTest(canonical=canonical):
                    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
                        sock.bind(("127.0.0.1", 0))
                        port = sock.getsockname()[1]
                    opts = ["--canonical-only"] if canonical else []
                    server = subprocess.Popen(
                        ["bash", str(scripts / "run-viewer-web.sh"),
                         "--address", "127.0.0.1", "--port", str(port), *opts],
                        env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
                        text=True,
                    )
                    try:
                        origin = f"http://127.0.0.1:{port}"
                        deadline = time.monotonic() + 10
                        while True:
                            if server.poll() is not None:
                                self.fail(f"Viewer server exited before serving: {server.stderr.read()}")
                            try:
                                with urllib.request.urlopen(origin + "/viewer.html", timeout=1) as response:
                                    self.assertEqual(response.status, 200)
                                    self.assertIn(b"viewer.js", response.read())
                                break
                            except urllib.error.URLError:
                                if time.monotonic() >= deadline:
                                    self.fail("Viewer loopback server did not start")
                                time.sleep(0.1)
                        for name in ("index.html", "viewer.js",
                                     "viewer_first_agent_claim_evidence.html"):
                            with urllib.request.urlopen(origin + "/" + name, timeout=2) as response:
                                self.assertEqual(response.status, 200)
                        for name in ("software_safe.html", "software_safe.js",
                                     "software_safe_first_agent_claim_evidence.html"):
                            if canonical:
                                with self.assertRaises(urllib.error.HTTPError) as error:
                                    urllib.request.urlopen(origin + "/" + name, timeout=2)
                                self.assertEqual(error.exception.code, 404)
                            else:
                                with urllib.request.urlopen(origin + "/" + name, timeout=2) as response:
                                    self.assertEqual(response.status, 200)
                        self.assertEqual(build_args.read_text().splitlines(), opts)
                        self.assertEqual(copy_args.read_text().splitlines(),
                                         ["--dist-dir", str(viewer_dist), *opts])
                    finally:
                        server.terminate()
                        try:
                            server.wait(timeout=5)
                        except subprocess.TimeoutExpired:
                            server.kill()
                            server.wait(timeout=5)
                        if server.stderr:
                            server.stderr.close()

    def test_pure_api_preview_probes_the_registered_agent_without_guessing_a_version(self):
        script = ROOT / "scripts/oasis7-pure-api-parity-smoke.sh"
        flag = "--check-prompt-preview"
        for flags in ([flag], [flag, "-1"], [flag, str(2**64)], [flag, "0", flag, "1"]):
            result = subprocess.run(["bash", script, *flags, "--help"], capture_output=True, text=True)
            self.assertEqual(result.returncode, 2, result.stderr)
        source = script.read_text()
        start = source.index("verify_prompt_profile() {")
        probe = source[start:source.index('\nfi\n', start) + 4]
        fixture = """
set -eu
out_dir=$1
registration_path=$out_dir/registration.json
client_bin=fake_client
preview_version=$2
target_agent_id=bound
probe_live_addr=127.0.0.1:5023
client_timeout_ms=1000
player_id=player
private_key_hex=fixture
public_key_hex=public
run_id=probe
fake_client() {
  printf '%s\\n' "$@" >"$out_dir/args"
  cat "$out_dir/after.json"
}
"""
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory)
            args = path / "args"

            def run(before, after, expected="3"):
                args.unlink(missing_ok=True)
                for name, version in (("registration", before), ("after", after)):
                    profile = (version if isinstance(version, (dict, list)) else
                               {"bound": {"agent_id": "bound", "version": version}, "other": {"version": 8}})
                    snapshot = {"model": {"agent_prompt_profiles": profile}}
                    (path / (name + ".json")).write_text(json.dumps({"latest_snapshot": snapshot}))
                return subprocess.run(["bash", "-c", fixture + probe, "_", directory, expected],
                                      capture_output=True, text=True, timeout=10)

            self.assertEqual(run(3, 3, "").returncode, 0)
            self.assertFalse(args.exists())
            for missing in (None, False, -1, "0", 4, [], {"bound": {"agent_id": "wrong", "version": 3}}):
                self.assertNotEqual(run(missing, missing).returncode, 0)
                self.assertFalse(args.exists())
            self.assertEqual(run({}, {}, "0").returncode, 0)
            self.assertIn("prompt-preview", args.read_text())
            self.assertIn("profile changed", run({}, 0, "0").stderr)
            self.assertIn("profile changed", run(3, {}).stderr)
            for version in (0, 3):
                result = run(version, version, str(version))
                self.assertEqual(result.returncode, 0, result.stderr)
                argv = args.read_text().splitlines()
                self.assertIn("prompt-preview", argv)
                self.assertIn("--with-snapshot", argv)
                for flag, expected in (("--agent-id", "bound"), ("--request-id", "preview-probe"),
                                       ("--session-receipt-file", str(path / "registration.json")),
                                       ("--expected-version", str(version))):
                    self.assertEqual(argv[argv.index(flag) + 1], expected)
            self.assertIn("profile changed", run(3, 4).stderr)

    def test_pure_api_smoke_reports_protocol_only_evidence(self):
        source = (ROOT / "scripts/oasis7-pure-api-parity-smoke.sh").read_text()
        summary = source.split("summary = {", 1)[1].split("\nsummary_json_path.write_text", 1)[0]
        self.assertIn('"evidence_scope": "pure_api_protocol_l1_l3"', summary)
        self.assertIn('"player_l4_l5_accepted": False', summary)
        self.assertIn("Viewer is the technical-preview player acceptance surface", summary)
        self.assertIn("Active LLM access is required for this protocol smoke", summary)
        self.assertIn("summary['evidence_scope']", source)
        self.assertIn("summary['player_l4_l5_accepted']", source)
        self.assertNotIn("Formal pure_api parity is only valid", source)
        self.assertNotIn("software_safe answers the same player-readable questions", source)
        manual = (ROOT / "doc/testing/manual/testing-manual-core-and-viewer-suites.manual.md").read_text()
        self.assertIn("任何协议 PASS 均不代签 Viewer L4/L5", manual)
        self.assertNotIn("active LLM access 下的正式可玩性", manual)

    def test_player_regressions_require_canonical_viewer(self):
        for name in ("viewer-software-safe-chat-regression.sh", "viewer-pixel-world-wasm-regression.sh"):
            source = (ROOT / "scripts" / name).read_text()
            start = source.index('[[ "$render_mode" ==')
            end = source.index("}", start) + 1
            # The diagnostics contain no shell parameter expansion with braces.
            guard = source[start:end]
            for mode, expected in (("viewer", 0), ("software_safe", 1), ("observer", 1), ("", 1)):
                with self.subTest(script=name, mode=mode):
                    result = subprocess.run(
                        ["bash", "-c", 'render_mode="$1"; ' + guard, "bash", mode],
                        capture_output=True, text=True, timeout=5,
                    )
                    self.assertEqual(result.returncode, expected, result.stderr)

    def test_ab_requires_canonical_viewer_on_all_renderers(self):
        source = (ROOT / "scripts/run-game-test-ab.sh").read_text()
        start = source.index("fail_if_software_renderer() {")
        end = source.index("\n}\n", start) + 2
        function = source[start:end]
        stubs = """
browser_env() { printf 'fixture'; }
json_to_file() { :; }
json_get() { printf 'fixture'; }
ab_browser_args() { printf 'fixture'; }
state_render_mode() { printf '%s' "$MODE"; }
state_software_safe_reason() { printf 'fixture'; }
renderer_is_software() { [[ "$RENDERER" == "software" ]]; }
BROWSER_ENV_JSON=/dev/null
HEADED=0
MODE="$1"
RENDERER="$2"
"""
        for renderer in ("software", "hardware"):
            for mode, expected in (("viewer", 0), ("software_safe", 1), ("observer", 1), ("", 1)):
                with self.subTest(renderer=renderer, mode=mode):
                    result = subprocess.run(
                        ["bash", "-c", stubs + function + "\nfail_if_software_renderer", "bash", mode, renderer],
                        capture_output=True, text=True, timeout=5,
                    )
                    self.assertEqual(result.returncode, expected, result.stderr)

    def test_l4b_ready_url_uses_only_owned_canonical_producer_handoff(self):
        source = (ROOT / "scripts/run-playability-l4b-agent.sh").read_text()
        start = source.index("extract_ready_url() {")
        end = source.index("\nPY\n}\n", start) + len("\nPY\n}")
        function = source[start:end]
        prefix = "info: opening headed browser session 'owned' -> "
        canonical = "http://127.0.0.1:4173/?ws=ws://127.0.0.1:5011&test_api=1"
        other = "http://127.0.0.1:4273/viewer.html?render_mode=viewer"
        old = "http://127.0.0.1:4173/software_safe.html"
        cases = (
            ("URL without producer handoff", f"legacy URL: {old}\n", 0, ""),
            ("different session", f"info: opening headed browser session 'other' -> {canonical}\n", 0, ""),
            ("owned root", f"legacy URL: {old}\n{prefix}{canonical}\n", 0, canonical),
            ("explicit canonical", f"{prefix}{other}\n", 0, other),
            ("duplicate identical handoff", f"{prefix}{canonical}\n{prefix}{canonical}\n", 0, canonical),
            ("legacy route", f"{prefix}{old}\n", 1, ""),
            ("legacy mode", f"{prefix}{canonical}&render_mode=software_safe\n", 1, ""),
            ("duplicate mode", f"{prefix}{canonical}&render_mode=viewer&render_mode=auto\n", 1, ""),
            ("non-Viewer path", f"{prefix}http://127.0.0.1:4173/api\n", 1, ""),
            ("conflicting owned URLs", f"{prefix}{canonical}\n{prefix}{other}\n", 1, ""),
        )
        with tempfile.TemporaryDirectory() as tmp:
            log = pathlib.Path(tmp) / "producer.log"
            for name, content, code, expected in cases:
                with self.subTest(name=name):
                    log.write_text(content)
                    result = subprocess.run(
                        ["bash", "-c", 'WRAPPER_LOG="$1"; PRIMARY_SESSION="$2";\n'
                         + function + "\nextract_ready_url", "bash", str(log), "owned"],
                        capture_output=True, text=True, timeout=5,
                    )
                    self.assertEqual(result.returncode, code, result.stderr)
                    self.assertEqual(result.stdout.strip(), expected)

    def test_l4b_actual_render_mode_must_be_canonical(self):
        source = (ROOT / "scripts/run-playability-l4b-agent.sh").read_text()
        start = source.index("require_l4b_viewer_mode() {")
        end = source.index("\n}\n", start) + 2
        function = source[start:end]
        for mode, code in (("viewer", 0), ("software_safe", 1), ("observer", 1), ("", 1)):
            with self.subTest(mode=mode):
                result = subprocess.run(
                    ["bash", "-c", function + '\nrequire_l4b_viewer_mode "$1"', "bash", mode],
                    capture_output=True, text=True, timeout=5,
                )
                self.assertEqual(result.returncode, code, result.stderr)

    def test_launcher_exit_interrupts_primary_port_wait(self):
        source = (ROOT / "scripts/viewer-primary-web-entry-regression.sh").read_text()
        functions = source[source.index("wait_for_port() {"):source.index("normalize_eval_token() {")]
        library = ROOT / "scripts/release-web-fixture-lib.sh"
        script = f"source {library};\n" if library.exists() else ""
        script += functions + "\n( exit 37 ) & launcher_pid=$!; launcher_log=/dev/null; sleep .1; wait_for_port 127.0.0.1 1 5"
        started = time.monotonic()
        result = subprocess.run(["bash", "-c", script], capture_output=True, text=True, timeout=8)
        self.assertLess(time.monotonic() - started, 3, "dead launcher consumed readiness deadline")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("status=37", result.stderr)

    def test_email_smoke_requires_explicit_world_service_and_staging_environment(self):
        smoke = ROOT / "scripts/hosted-account-staging-smoke.sh"
        args = ["bash", str(smoke), "--skip-build", "--login-handle", "qa@example.invalid",
                "--otp-fetch-command", "false"]
        env = {"PATH": os.environ["PATH"], "OASIS7_HOSTED_IDENTITY_V2_ENABLED": "1",
               "OASIS7_HOSTED_EMAIL_ENABLED": "1", "OASIS7_HOSTED_WORLD_ID": "qa",
               "OASIS7_HOSTED_WEBAUTHN_ORIGINS": "https://qa.example.invalid",
               "OASIS7_HOSTED_IDENTITY_ENVIRONMENT": "staging"}
        staging = ["--mode", "staging"]
        for extra, overrides, error in [
            ([], {}, "--world-fixture-bin"),
            (["--web-bind", "0.0.0.0:1234"], {}, "127.0.0.1"),
            (["--live-bind", "localhost:1234"], {}, "127.0.0.1"),
            (staging, {"OASIS7_HOSTED_IDENTITY_ENVIRONMENT": "production"}, "ENVIRONMENT=staging"),
            (staging, {}, "OASIS7_WORLD_SERVICE_ENDPOINT"),
            (staging, {"OASIS7_WORLD_SERVICE_" + k: "other" for k in (
                "ENDPOINT", "PUBLIC_KEY", "WORLD_ID", "GENESIS_DIGEST", "SCOPE", "READ_PRIVATE_KEY"
            )}, "identities differ"),
        ]:
            with self.subTest(args=extra, error=error):
                result = subprocess.run(args + extra, env={**env, **overrides},
                                        text=True, capture_output=True, timeout=5)
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertIn(error, result.stderr)

    def test_email_smoke_uses_owned_signed_fixture_and_cleans_up_on_launcher_exit(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            launcher = root / "launcher"
            fixture = root / "fixture"
            launcher.write_text("""#!/usr/bin/env bash
set -eu
test "$OASIS7_HOSTED_LOGIN_SMTP_PASSWORD" = "mock"
test "$OASIS7_WORLD_SERVICE_WORLD_ID" = "qa"
test "$OASIS7_HOSTED_WORLD_ID" = "$OASIS7_WORLD_SERVICE_WORLD_ID"
test "$OASIS7_WORLD_SERVICE_ENDPOINT" = http://127.0.0.1:1234
test -z "${OASIS7_LOCAL_WORLD_DIR:-}${OASIS7_WORLD_SERVICE_FORMAL_TRUST_FILE:-}"
printf '%s' "$OASIS7_RELEASE_WEB_FIXTURE_CONFIG" > "$TMPDIR/started"
exit 38
""")
            fixture.write_text("""#!/usr/bin/env python3
import json, os, pathlib, sys, time
assert not os.environ.get("OASIS7_HOSTED_LOGIN_SMTP_PASSWORD")
assert not os.environ.get("OASIS7_HOSTED_IDENTITY_SESSION_KEY")
if sys.argv[1] == "--list":
    print("qa_conformance::release_web_fixture::serve_release_web_fixture: test")
    sys.exit(0)
config = pathlib.Path(os.environ["OASIS7_RELEASE_WEB_FIXTURE_CONFIG"])
data = dict(ENDPOINT="http://127.0.0.1:1234", SCOPE="public", WORLD_ID="qa",
            GENESIS_DIGEST="mock", PUBLIC_KEY="mock", READ_PRIVATE_KEY="mock")
config.write_text(json.dumps({"OASIS7_WORLD_SERVICE_"+k:v for k,v in data.items()}))
while not pathlib.Path(os.environ["OASIS7_RELEASE_WEB_FIXTURE_STOP"]).exists():
    time.sleep(.05)
pathlib.Path(os.environ["TMPDIR"], "stopped").touch()
""")
            for path in (launcher, fixture):
                path.chmod(0o700)
            with socket.socket() as listener:
                listener.bind(("127.0.0.1", 0))
                port = listener.getsockname()[1]
            result = subprocess.run([
                "bash", str(ROOT / "scripts/hosted-account-staging-smoke.sh"), "--skip-build",
                "--login-handle", "qa@example.invalid", "--otp-fetch-command", "false",
                "--world-fixture-bin", str(fixture), "--launcher-bin", str(launcher),
                "--service-gateway-bin", str(launcher), "--out-dir", tmp, "--viewer-port", str(port),
            ], env={"PATH": os.environ["PATH"], "TMPDIR": tmp, "OASIS7_LOCAL_WORLD_DIR": "ambient",
                    "OASIS7_WORLD_SERVICE_ENDPOINT": "invalid", "OASIS7_WORLD_SERVICE_FORMAL_TRUST_FILE": "ambient",
                    "OASIS7_HOSTED_LOGIN_SMTP_PASSWORD": "mock"},
                capture_output=True, text=True, timeout=20)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("launcher exited", result.stderr)
            self.assertTrue((root / "stopped").exists(), result.stderr)
            self.assertFalse(Path((root / "started").read_text()).parent.exists())

    def test_fixture_early_exit_is_reported(self):
        library = ROOT / "scripts/release-web-fixture-lib.sh"
        result = subprocess.run(["bash", "-c", f"source {library}; (exit 23) & release_web_fixture_pid=$!; sleep .1; release_web_check_startup"], capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("fixture process exited: status=23", result.stderr)

    def test_fixture_build_selects_the_full_tier_chain_runtime_test_elf(self):
        library = ROOT / "scripts/release-web-fixture-lib.sh"
        script = """
source "$1"
oasis7_cargo_dev() {
  if [[ "$*" != "test -p oasis7_chain_runtime --lib --features test_tier_full --no-run --message-format=json" ]]; then
    printf 'unexpected Cargo arguments: %s\n' "$*" >&2
    return 29
  fi
  printf '%s\n' '{"reason":"compiler-artifact","target":{"name":"oasis7_chain_runtime"},"profile":{"test":false},"executable":"/fixture/ordinary"}'
  printf '%s\n' '{"reason":"compiler-artifact","target":{"name":"oasis7_chain_runtime"},"profile":{"test":true},"executable":"/fixture/chain-runtime-test"}'
}
release_web_fixture_build "$2" || exit $?
test "$release_web_fixture_bin" = /fixture/chain-runtime-test
"""
        with tempfile.TemporaryDirectory() as directory:
            manifest = pathlib.Path(directory) / "fixture-build.json"
            result = subprocess.run(
                ["bash", "-c", script, "bash", str(library), str(manifest)],
                capture_output=True, text=True, timeout=10,
            )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_configuration_rejects_unsafe_scope_and_permissions_without_key_leak(self):
        library = ROOT / "scripts/release-web-fixture-lib.sh"
        names = ('ENDPOINT', 'PUBLIC_KEY', 'WORLD_ID', 'GENESIS_DIGEST', 'SCOPE', 'READ_PRIVATE_KEY')
        data = {'OASIS7_WORLD_SERVICE_' + key: 'secret-test-value' for key in names}
        data['OASIS7_WORLD_SERVICE_ENDPOINT'] = 'http://127.0.0.1:1234'
        with tempfile.TemporaryDirectory() as directory:
            path = pathlib.Path(directory) / 'config.json'
            for mode, scope in [(0o644, 'public'), (0o600, 'engineering')]:
                data['OASIS7_WORLD_SERVICE_SCOPE'] = scope
                path.write_text(json.dumps(data))
                path.chmod(mode)
                result = subprocess.run(['bash', '-c', f'source {library}; release_web_fixture_import "$1"', 'bash', str(path)], capture_output=True, text=True)
                self.assertNotEqual(result.returncode, 0)
                self.assertNotIn('secret-test-value', result.stdout + result.stderr)
            data['OASIS7_WORLD_SERVICE_SCOPE'] = 'public'
            path.write_text(json.dumps(data))
            path.chmod(0o600)
            result = subprocess.run(['bash', '-c', f'source {library}; release_web_fixture_import "$1"; [[ "$OASIS7_WORLD_SERVICE_SCOPE" == public ]]', 'bash', str(path)], capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout, '')

    def test_owned_process_deadline_terminates_hung_child(self):
        with tempfile.TemporaryDirectory() as directory:
            pidfile = pathlib.Path(directory) / 'pid'
            stop = pathlib.Path(directory) / 'stop'
            code = "import os,signal,time,pathlib; pathlib.Path(%r).write_text(str(os.getpid())); signal.signal(signal.SIGTERM,signal.SIG_IGN); time.sleep(60)" % str(pidfile)
            started = time.monotonic()
            result = subprocess.run(['python3', str(ROOT / 'scripts/release-web-fixture-process.py'), str(stop), '1', 'python3', '-c', code], capture_output=True, text=True, timeout=12)
            self.assertLess(time.monotonic() - started, 10)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('process deadline exceeded', result.stderr)
            with self.assertRaises(ProcessLookupError):
                os.kill(int(pidfile.read_text()), 0)

    def test_deadline_is_failure_even_when_child_stops_cleanly(self):
        with tempfile.TemporaryDirectory() as directory:
            stop = pathlib.Path(directory) / 'stop'
            code = "import pathlib,time; p=pathlib.Path(%r); exec('while not p.exists(): time.sleep(.05)')" % str(stop)
            result = subprocess.run(['python3', str(ROOT / 'scripts/release-web-fixture-process.py'), str(stop), '1', 'python3', '-c', code], capture_output=True, text=True, timeout=5)
            self.assertEqual(result.returncode, 124)

    def test_fixture_rejects_external_url(self):
        result = subprocess.run(['bash', str(ROOT / 'scripts/viewer-software-safe-step-regression.sh'), '--release-web-fixture', '--url', 'http://127.0.0.1:1'], capture_output=True, text=True)
        self.assertEqual(result.returncode, 2)
        self.assertIn('cannot be used with --url', result.stderr)

    def test_fixture_rejects_external_chain_before_runtime(self):
        result = subprocess.run(['bash', str(ROOT / 'scripts/viewer-software-safe-step-regression.sh'), '--release-web-fixture', '--chain-status-bind', '127.0.0.1:1'], capture_output=True, text=True)
        self.assertEqual(result.returncode, 2)
        self.assertIn('--chain-status-bind was retired', result.stderr)

    def test_primary_rejects_scenario_before_runtime(self):
        result = subprocess.run(['bash', str(ROOT / 'scripts/viewer-primary-web-entry-regression.sh'), '--scenario', 'llm_bootstrap'], capture_output=True, text=True)
        self.assertEqual(result.returncode, 2)
        self.assertIn('unknown option: --scenario', result.stderr)

    def test_default_artifact_build_failure_prevents_process_start(self):
        self.check_primary_artifact_build(custom=False)

    def test_explicit_artifact_directory_is_preserved(self):
        self.check_primary_artifact_build(custom=True)

    def test_canonical_index_alias_preserves_built_visual_test_bundle(self):
        self.check_primary_artifact_build(custom=False, succeed=True)

    def check_primary_artifact_build(self, custom, succeed=False):
        with tempfile.TemporaryDirectory() as directory:
            repo = pathlib.Path(directory)
            scripts = repo / 'scripts'
            scripts.mkdir()
            for name in ('viewer-primary-web-entry-regression.sh', 'release-web-fixture-lib.sh', 'viewer-web-dist-contract.sh'):
                shutil.copyfile(ROOT / 'scripts' / name, scripts / name)
            (scripts / 'agent-browser-lib.sh').write_text('ab_require() { :; }\nab_cmd() { :; }\nresolve_viewer_static_dir_for_web_closure() { printf "%s\\n" "$2"; }\n')
            (scripts / 'cargo-dev-lib.sh').write_text('oasis7_cargo_dev() { echo cargo >> "$TEST_TRACE_PATH"; return 42; }\n')
            (scripts / 'hosted-login-gate-env-lib.sh').write_text('oasis7_hosted_login_gate_env_defaults() { :; }\n')
            (scripts / 'viewer-dependency-preflight.sh').write_text('viewer_dependency_preflight() { echo preflight >> "$TEST_TRACE_PATH"; }\n')
            ensure = scripts / 'ensure-wasm-bindgen-cli.sh'
            ensure.write_text('#!/bin/sh\necho ensure >> "$TEST_TRACE_PATH"\necho /fixture/wasm-bindgen\n')
            ensure.chmod(0o700)
            bin_dir = repo / 'bin'
            bin_dir.mkdir()
            npm = bin_dir / 'npm'
            npm.write_text('#!/bin/sh\necho "npm $*" >> "$TEST_TRACE_PATH"\necho "controlled real-builder command failure" >&2\nexit 42\n')
            if succeed:
                npm.write_text('#!/bin/sh\necho "npm $*" >> "$TEST_TRACE_PATH"\nmkdir -p "$FAKE_VIEWER_OUTPUT"\nprintf "canonical HTML" > "$FAKE_VIEWER_OUTPUT/viewer.html"\nprintf "compiled visual-test JS" > "$FAKE_VIEWER_OUTPUT/viewer.js"\n')
            npm.chmod(0o700)
            trace = repo / 'trace'
            output = repo / 'evidence'
            command = ['bash', str(scripts / 'viewer-primary-web-entry-regression.sh'), '--out-dir', str(output)]
            if custom:
                artifact = repo / 'caller-artifacts'
                artifact.mkdir()
                command += ['--viewer-static-dir', str(artifact)]
            env = dict(os.environ, TEST_TRACE_PATH=str(trace), FAKE_VIEWER_OUTPUT=str(repo / 'crates/oasis7_viewer/.viewer-test-dist'), PATH=str(bin_dir) + os.pathsep + os.environ['PATH'])
            result = subprocess.run(command, env=env, capture_output=True, text=True, timeout=8)
            self.assertNotEqual(result.returncode, 0)
            commands = trace.read_text().splitlines()
            if custom:
                self.assertEqual(commands, ['cargo'], 'caller artifacts unexpectedly rebuilt or replaced')
            else:
                self.assertEqual(commands[:2], ['preflight', 'ensure'])
                self.assertIn('run build:viewer:visual-test', commands[2])
                if succeed:
                    self.assertEqual(commands[-1], 'cargo')
                    output_dist = repo / 'crates/oasis7_viewer/.viewer-test-dist'
                    self.assertEqual((output_dist / 'index.html').read_bytes(), (output_dist / 'viewer.html').read_bytes())
                    self.assertEqual((output_dist / 'viewer.js').read_text(), 'compiled visual-test JS')
                else:
                    self.assertNotIn('cargo', commands, 'artifact build failure reached runtime prebuild/start')
                    self.assertIn('visual-test artifact build failed', result.stderr)
            self.assertEqual(list(output.glob('*/signed-world-service-fixture.log')), [])

    def test_release_fixture_public_projection_rejects_wrong_identity_or_renderer(self):
        source = (ROOT / 'scripts/viewer-software-safe-step-regression.sh').read_text()
        predicate = source.split("# Hosted guests see", 1)[1].split('wait_for_js_true "', 1)[1].split('" 6000', 1)[0]
        predicate = predicate.replace('${agent_id_json}', '"agent-a"')
        import json
        state = dict(selectedKind='agent', selectedId='agent-a', selectedAgentDebug=dict(environment_class='runtime_live', provider_config_ref='provider://loopback-http/runtime-live/agent-a'), pixelWorldRuntimeStatus='ready', pixelWorldRuntimeSource='wasm_bindgen_runtime')
        for field, value in ((None, None), ('selectedId', 'foreign'), ('pixelWorldRuntimeStatus', 'unavailable'), ('pixelWorldRuntimeSource', 'fixture_mock')):
            candidate = dict(state)
            if field:
                candidate[field] = value
            script = 'global.window={__AW_TEST__:{getState:()=>('+json.dumps(candidate)+')}}; process.exit(('+predicate+') === '+str(field is None).lower()+' ? 0 : 1)'
            result = subprocess.run(['node', '-e', script], capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)

    def test_owned_http_404_interrupts_readiness_deadline(self):
        class NotFound(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                self.send_response(404)
                self.end_headers()
            def log_message(self, *args):
                pass
        server = http.server.HTTPServer(('127.0.0.1', 0), NotFound)
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            source = (ROOT / 'scripts/viewer-primary-web-entry-regression.sh').read_text()
            functions = source[source.index('wait_for_http() {'):source.index('print_launcher_failure_context() {')]
            script = f'source {ROOT / "scripts/release-web-fixture-lib.sh"};\n' + functions + '\nwait_for_http "$1" 5'
            started = time.monotonic()
            result = subprocess.run(['bash', '-c', script, 'bash', f'http://127.0.0.1:{server.server_port}/'], capture_output=True, text=True, timeout=8)
            self.assertLess(time.monotonic() - started, 3)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('HTTP 404', result.stderr)
        finally:
            server.shutdown()
            server.server_close()
            worker.join(timeout=2)


    def test_qa_login_defaults_supply_only_a_missing_registration_issuer(self):
        helper = ROOT / "scripts/hosted-login-gate-env-lib.sh"
        key = "OASIS7_HOSTED_REGISTRATION_ISSUER_PRIVATE_KEY"
        for issuer in (None, "  ", "configured"):
            env = {"PATH": os.environ["PATH"]}
            if issuer is not None:
                env[key] = issuer
            output = subprocess.check_output(
                ["bash", "-euc", 'source "$1"; oasis7_hosted_login_gate_env_defaults',
                 "test", str(helper)], env=env, text=True, timeout=5,
            )
            if issuer == "configured":
                self.assertEqual(output, "")
            else:
                self.assertRegex(output, "^" + key + r"=[0-9a-f]{64}\n\Z")

    def test_launcher_metadata_and_ready_json_use_only_canonical_viewer_urls(self):
        """Execute the production metadata writer and ready JSON emitter without a live stack."""
        source = (ROOT / "scripts/run-launcher-stack.sh").read_text()
        meta_start = source.index("write_session_meta() {")
        meta_end = source.index("\n}\n", meta_start) + len("\n}\n")
        url_start = source.index("set_launcher_urls() {")
        url_end = source.index("\n}\n", url_start) + len("\n}\n")
        json_start = source.index('if [[ "$JSON_READY" == "1" ]]; then', url_end)
        json_end = source.index("\nfi\n", json_start) + len("\nfi\n")
        metadata_writer = source[meta_start:meta_end]
        url_assignments = source[url_start:url_end]
        ready_json = source[json_start:json_end]

        with tempfile.TemporaryDirectory(prefix="oasis7-launcher-ready-") as tmp:
            meta_path = pathlib.Path(tmp) / "session.meta"
            env = dict(os.environ, **{
                "META_FILE": str(meta_path), "OUTPUT_DIR": tmp,
                "RUN_ID": "canonical-ready", "LAUNCHER_PID": "123",
                "LAUNCHER_PGID": "123", "LAUNCHER_IDENTITY": "fixture",
                "LIVE_BIND_ADDR": "127.0.0.1:5023",
                "WEB_BRIDGE_ADDR": "127.0.0.1:5011",
                "VIEWER_HOST": "127.0.0.1", "VIEWER_PORT": "4173",
                "WEB_BRIDGE_HOST": "127.0.0.1",
                "WEB_BRIDGE_PORT": "5011", "WORLD_SERVICE_MODE": "external",
                "DEPLOYMENT_MODE": "hosted_public_join",
                "LAUNCH_MODE": "bundle", "LAUNCH_CMD": "fixture-launcher",
                "BUNDLE_DIR": tmp, "SKIP_LLM_PROVIDER_PREFLIGHT": "1",
                "LLM_PROVIDER_PROBE_JSON": "{}", "LLM_PROVIDER_PROBE_LOG": "",
                "JSON_READY": "1",
            })
            shell = (
                "set -euo pipefail\n"
                "wh_atomic_write() { printf '%s' \"$2\" > \"$1\"; }\n"
                + metadata_writer
                + "\nwrite_session_meta 0\ncp \"$META_FILE\" \"$META_FILE.before\"\n"
                + url_assignments + "\nset_launcher_urls\nwrite_session_meta 1\n" + ready_json
            )
            result = subprocess.run(
                ["bash", "-c", shell], env=env,
                capture_output=True, text=True, timeout=10,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            lines = result.stdout.splitlines()
            self.assertEqual(len(lines), 1, result.stdout)
            payload = json.loads(lines[0])

            def parse_meta(path):
                raw = path.read_text()
                self.assertTrue(raw.endswith("\n"), raw)
                return dict(line.split("=", 1) for line in raw.splitlines() if "=" in line)

            before = parse_meta(pathlib.Path(str(meta_path) + ".before"))
            values = parse_meta(meta_path)
            self.assertNotIn("HOSTED_ACCOUNT_STORE_PATH", before)
            self.assertNotIn("HOSTED_ACCOUNT_STORE_PATH", values)
            self.assertEqual(before["STACK_READY"], "0")
            self.assertNotIn("GAME_URL", before)
            self.assertEqual(values["STACK_READY"], "1")
            self.assertEqual(payload["game_url"], values["GAME_URL"])
            self.assertEqual(payload["viewer_url_zh"], values["VIEWER_URL_ZH"])
            self.assertEqual(payload["viewer_url_en"], values["VIEWER_URL_EN"])
            self.assertEqual(payload["meta_file"], str(meta_path))
            self.assertEqual(payload["viewer_port"], 4173)
            self.assertEqual(payload["launcher_pid"], 123)
            self.assertEqual(payload["world_service_mode"], "external")
            self.assertIn("render_mode=viewer", payload["viewer_url_zh"])
            self.assertIn("render_mode=viewer", payload["viewer_url_en"])
            self.assertIn("locale=zh", payload["viewer_url_zh"])
            self.assertIn("locale=en", payload["viewer_url_en"])
            legacy_json_prefix = "software" + "_safe_compat_viewer_url_"
            legacy_meta_prefix = "SOFTWARE_" + "SAFE_VIEWER_URL_"
            self.assertFalse(any(key.startswith(legacy_json_prefix) for key in payload), payload)
            self.assertFalse(any(key.startswith(legacy_meta_prefix) for key in values), values)
            self.assertNotIn(legacy_meta_prefix, source)

            env["WORLD_SERVICE_MODE"] = "managed"
            result = subprocess.run(["bash", "-c", shell], env=env,
                                    capture_output=True, text=True, timeout=10, check=True)
            managed = json.loads(result.stdout)
            self.assertEqual(managed["live_bind_addr"], "")
            self.assertEqual(managed["web_bridge_addr"], "")
            for name in ("game_url", "viewer_url_zh", "viewer_url_en"):
                self.assertEqual(managed[name], "https://127.0.0.1:4173/")
            self.assertEqual(parse_meta(meta_path)["GAME_URL"], managed["game_url"])


CANONICAL_ASSETS = (
    "index.html",
    "viewer.html",
    "viewer.js",
    "viewer_first_agent_claim_evidence.html",
    "viewer_base.css",
    "viewer_base_tokens.css",
    "viewer_terminal_shell.css",
    "favicon.ico",
    "pixel-world-bridge/pixel_world_bridge.js",
    "browser-game-client/oasis7_browser_game_client.js",
    "browser-game-client/oasis7_browser_game_client_bg.wasm",
)
RETIRED_ALIASES = (
    "software_safe.html",
    "software_safe.js",
    "software_safe_first_agent_claim_evidence.html",
)


class SilentHandler(SimpleHTTPRequestHandler):
    def log_message(self, format, *args):  # noqa: A002
        pass


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, request, fp, code, msg, headers, newurl):
        return None


def require(condition: bool, reason: str) -> None:
    if not condition:
        raise AssertionError(reason)


def check_dist(dist: Path) -> None:
    require(dist.is_dir(), f"missing compiled Viewer dist: {dist}")
    manifest_file = dist / ".oasis7-viewer-dist-manifest.json"
    manifest = json.loads(manifest_file.read_text(encoding="utf-8"))
    inventory = manifest.get("distFiles")
    require(isinstance(inventory, dict) and bool(inventory),
            "compiled canonical dist has no file inventory")
    paths = [path for path in dist.rglob("*") if path.is_file() or path.is_symlink()]
    symlinks = sorted(path.relative_to(dist).as_posix()
                      for path in paths if path.is_symlink())
    require(not symlinks, f"compiled canonical dist contains symlinks: {symlinks}")
    actual = {path.relative_to(dist).as_posix()
              for path in paths if path != manifest_file}
    require(actual == set(inventory),
            f"canonical inventory differs: extra={sorted(actual - set(inventory))}, "
            f"missing={sorted(set(inventory) - actual)}")

    for name in CANONICAL_ASSETS:
        data = (dist / name).read_bytes()
        require(bool(data), f"compiled canonical asset is empty: {name}")
        require(inventory.get(name, {}).get("size") == len(data),
                f"compiled canonical manifest size mismatch: {name}")
    wasm_name = "browser-game-client/oasis7_browser_game_client_bg.wasm"
    require((dist / wasm_name).read_bytes().startswith(b"\0asm\x01\0\0\0"),
            "real browser game client WASM is not a valid compiled module")
    require(b'./viewer.js' in (dist / "index.html").read_bytes(),
            "canonical index does not reference viewer.js")
    require((dist / "index.html").read_bytes() == (dist / "viewer.html").read_bytes(),
            "compiled index/viewer entrypoints are not the same canonical page")
    claim = (dist / "viewer_first_agent_claim_evidence.html").read_text(encoding="utf-8")
    require('src="./viewer.html?' in claim and "software_safe.html" not in claim,
            "compiled claim fixture points to a retired/other Web entry")

    for alias in RETIRED_ALIASES:
        for suffix in ("", ".gz", ".br"):
            name = alias + suffix
            require(name not in actual and not (dist / name).is_symlink(),
                    f"retired alias remains in compiled dist: {name}")

    opener = urllib.request.build_opener(NoRedirect())
    handler = functools.partial(SilentHandler, directory=str(dist))
    with ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        base_url = f"http://127.0.0.1:{server.server_port}"
        try:
            for name in ("", *CANONICAL_ASSETS):
                expected = (dist / (name or "index.html")).read_bytes()
                with opener.open(base_url + "/" + name, timeout=5) as response:
                    require(response.status == 200,
                            f"canonical HTTP route {name!r} returned {response.status}")
                    require(response.read() == expected,
                            f"canonical HTTP route {name!r} differs from compiled bytes")
            for alias in RETIRED_ALIASES:
                for suffix in ("", ".gz", ".br"):
                    name = alias + suffix
                    try:
                        with opener.open(base_url + "/" + name, timeout=5) as response:
                            raise AssertionError(
                                f"retired compiled Viewer URL served HTTP {response.status}: {name}"
                            )
                    except urllib.error.HTTPError as error:
                        require(error.code == 404,
                                f"retired compiled Viewer URL returned {error.code}: {name}")
        finally:
            server.shutdown()
            worker.join(timeout=5)
    print("viewer canonical compiled dist HTTP smoke: OK "
          "(12 canonical 200 + 9 retired 404, real bytes/WASM/manifest)")
    # The local-check supervisor requires machine-verifiable evidence for each
    # executed .test.py command, not a successful exit with decorative text.
    print(json.dumps({"expected_count": 21, "count_ok": True, "passed": True}))



if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--compiled-viewer-dist":
        check_dist(Path(sys.argv[2]).resolve())
    else:
        unittest.main()
