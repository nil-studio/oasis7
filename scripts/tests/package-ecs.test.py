#!/usr/bin/env python3
"""Exercise ECS compilation selection and real assembly without compiling Rust."""
import importlib.util
import argparse
import io
import json
import os
import re
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import textwrap
import unittest
from unittest.mock import Mock, patch

ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location("ecs", ROOT / "scripts/package-ecs.py")
ecs = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ecs)


def fake_bazel(source):
    """Fake only Bazel execution. Exercise real delivery and inventory validation."""
    def run(command, **kwargs):
        assert command[0:2] == [sys.executable, "-B"]
        assert command[2].endswith("/scripts/governance/bazel/ecs.py")
        assert command[3] == "build" and kwargs["check"]
        stage = Path(command[command.index("--output-dir") + 1])
        stage.mkdir()
        outputs = {}
        for index, arg in enumerate(command):
            if arg == "--target":
                name = command[index + 1]
                shutil.copy2(source / name, stage / name)
                outputs[name] = str(stage / name)
        return subprocess.CompletedProcess(command, 0, stdout=json.dumps(outputs))
    return run


class PackageTests(unittest.TestCase):
    def test_preview_rollback_cannot_silently_skip_publication_for_a_new_package(self):
        with self.assertRaisesRegex(ValueError, "rollback requires a retained release"):
            ecs.dispatch_plan(dict(package_profile="ecs", publish_preview=True, rollback_preview=True,
                                   retained_release=""))

    def test_tls_forwarder_clients_enforce_tls12_with_permissive_defaults(self):
        import ssl

        create_default_context = ssl.create_default_context
        wrapped_contexts = []

        def permissive_default(*args, **kwargs):
            context = create_default_context(*args, **kwargs)
            context.minimum_version = ssl.TLSVersion.MINIMUM_SUPPORTED
            wrap_socket = context.wrap_socket

            def verified_wrap(*args, **kwargs):
                self.assertEqual(context.minimum_version, ssl.TLSVersion.TLSv1_2)
                self.assertEqual(context.maximum_version, ssl.TLSVersion.MAXIMUM_SUPPORTED)
                self.assertEqual(context.verify_mode, ssl.CERT_REQUIRED)
                self.assertTrue(context.check_hostname)
                wrapped_contexts.append(context)
                return wrap_socket(*args, **kwargs)

            context.wrap_socket = verified_wrap
            return context

        # Exercise real HTTPS and raw framing clients with older platform defaults.
        with patch.object(ssl, "create_default_context", side_effect=permissive_default):
            self.test_tls_forwarder_reuses_verified_connection()
        self.assertEqual(len(wrapped_contexts), 5)

    def test_tls_forwarder_reuses_verified_connection(self):
        import http.client, http.server, ssl, threading, time
        spec = importlib.util.spec_from_file_location("reuse_fixture", ROOT / "scripts/package-ecs-cold-entry-smoke.py")
        module = importlib.util.module_from_spec(spec); spec.loader.exec_module(module)
        observed_auth = []
        class Upstream(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                observed_auth.append(self.headers.get("Cookie"))
                body = b"ok"; self.send_response(200 if self.headers.get("Cookie") == "session=authorized" else 403); self.send_header("Content-Length", "2"); self.end_headers(); self.wfile.write(body)
            def log_message(self, *_): pass
        upstream = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Upstream)
        threading.Thread(target=upstream.serve_forever, daemon=True).start()
        with tempfile.TemporaryDirectory() as directory:
            smoke = module.Smoke({}, Path(directory), time.monotonic()+30)
            module.generate_tls(smoke)
            server = module.forwarder(smoke, upstream.server_address)
            accepts = []; original = server.get_request
            def accept():
                result = original(); accepts.append(1); return result
            server.get_request = accept
            client_context = ssl.create_default_context(cafile=str(smoke.root/"root.crt"))
            client_context.minimum_version = ssl.TLSVersion.TLSv1_2
            client = http.client.HTTPSConnection("localhost", server.server_port, context=client_context, timeout=3)
            try:
                for cookie, status in [("session=authorized", 200), (None, 403), ("session=wrong", 403)]:
                    client.request("GET", "/capabilities", headers={"Cookie": cookie} if cookie else {})
                    reply=client.getresponse(); self.assertEqual(reply.status, status); self.assertEqual(reply.read(), b"ok")
                self.assertEqual(observed_auth, ["session=authorized", None, "session=wrong"])
                self.assertEqual(len(accepts), 1)
                # Request framing errors close the connection before upstream forwarding.
                for headers in ["Content-Length: 0\r\nContent-Length: 0", "Transfer-Encoding: chunked", "Content-Length: -1", "Content-Length: +1"]:
                    raw = client_context.wrap_socket(__import__('socket').create_connection(("localhost", server.server_port)), server_hostname="localhost")
                    raw.settimeout(2)
                    try:
                        raw.sendall(("POST /capabilities HTTP/1.1\r\nHost: localhost\r\n"+headers+"\r\n\r\nGET /capabilities HTTP/1.1\r\nHost: localhost\r\n\r\n").encode())
                        self.assertEqual(raw.recv(4096), b"")
                    finally: raw.close()
                for _ in range(29):
                    client.request("GET", "/capabilities"); reply=client.getresponse(); reply.read()
                self.assertEqual(reply.getheader("Connection"), "close")

            finally:
                client.close(); server.shutdown(); server.server_close(); upstream.shutdown(); upstream.server_close(); smoke.close()

    def test_canonical_probe_selects_longer_watchdog_without_retry(self):
        import time
        module_spec = importlib.util.spec_from_file_location(
            "ecs_probe_watchdog_selection", ROOT / "scripts/package-ecs-cold-entry-smoke.py")
        module = importlib.util.module_from_spec(module_spec)
        module_spec.loader.exec_module(module)
        with tempfile.TemporaryDirectory() as directory:
            smoke = module.Smoke({"canonical_probe": ["canonical"], "initial_probe": ["initial"]},
                                 Path(directory), time.monotonic() + 600)
            for name, seconds in [("canonical_probe", 130), ("initial_probe", 60)]:
                with self.subTest(probe=name), patch.object(smoke, "command", return_value=(0, b'{}')) as command:
                    self.assertEqual(smoke.probe(name, {}), {})
                    command.assert_called_once_with(smoke.fixture[name], private=name == "canonical_probe",
                                                    timeout_seconds=seconds)

    def test_canonical_probe_recovers_fresh_rate_limit_with_same_command(self):
        spec = importlib.util.spec_from_file_location("probe_rate_limit", ROOT / "scripts/package-ecs-cold-entry-smoke.py")
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        with tempfile.TemporaryDirectory() as directory:
            now = [0.0]
            argv = ["canonical", "same-vault", "same-executor-config"]
            smoke = module.Smoke({"canonical_probe": argv}, Path(directory), 600)
            calls = []
            def command(args, **kwargs):
                calls.append((list(args), now[0], kwargs))
                if len(calls) == 1:
                    smoke.observe_retry_after(429, "60")
                    return 1, b"rate_limited; retain original operation\n"
                return 0, b'{"canonical_verified":true}'
            with patch.object(module.time, "monotonic", side_effect=lambda: now[0]), \
                    patch.object(module.time, "sleep", side_effect=lambda n: now.__setitem__(0, now[0] + n)), \
                    patch.object(smoke, "command", side_effect=command):
                self.assertEqual(smoke.probe("canonical_probe", {"canonical_verified": True}), {"canonical_verified": True})
            self.assertEqual([c[0] for c in calls], [argv, argv])
            self.assertEqual([c[1] for c in calls], [0, 60])
            self.assertTrue(all(c[2] == {"private": True, "timeout_seconds": 130} for c in calls))
            self.assertEqual(smoke.deadline, 600)
            self.assertIsNone(smoke.probe_failure)

    def test_probe_rate_limit_recovery_requires_exact_error_and_fresh_429(self):
        spec = importlib.util.spec_from_file_location("probe_rate_limit_gate", ROOT / "scripts/package-ecs-cold-entry-smoke.py")
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        cases = [("initial_probe", 1, b"rate_limited; retain original operation\n", True),
                 ("canonical_probe", 2, b"rate_limited; retain original operation\n", True),
                 ("canonical_probe", 1, b"rate_limited; retain original operation\n", False),
                 ("canonical_probe", 1, b"rate_limited; retain original operation\n\n", True),
                 ("canonical_probe", 1, b"private-canary-message", True)]
        for name, rc, output, observed in cases:
            with self.subTest(name=name, rc=rc, output=output), tempfile.TemporaryDirectory() as directory:
                smoke = module.Smoke({name: ["same-command"]}, Path(directory), 600)
                now = [0.0]
                with patch.object(module.time, "monotonic", side_effect=lambda: now[0]), \
                        patch.object(module.time, "sleep", side_effect=lambda n: now.__setitem__(0, now[0] + n)):
                    smoke.observe_retry_after(429, "60")  # Wait, but old evidence cannot permit a retry.
                    def command(*args, **kwargs):
                        if observed:
                            smoke.observe_retry_after(429, "60")
                        return rc, output
                    with patch.object(smoke, "command", side_effect=command) as called:
                        with self.assertRaises(RuntimeError):
                            smoke.probe(name, {})
                    called.assert_called_once()
                    if name == "canonical_probe":
                        self.assertGreaterEqual(now[0], 60)  # Honor the old cooldown before the first call.
                if output.endswith(b"\n\n") or b"canary" in output:
                    self.assertEqual(smoke.probe_failure["category"], "unavailable")

    def test_probe_rate_limit_recovery_is_bounded_by_attempts_and_original_deadline(self):
        spec = importlib.util.spec_from_file_location("probe_rate_limit_bounds", ROOT / "scripts/package-ecs-cold-entry-smoke.py")
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        for deadline, wanted_calls in [(600, 3), (50, 1)]:
            with self.subTest(deadline=deadline), tempfile.TemporaryDirectory() as directory:
                now = [0.0]
                smoke = module.Smoke({"canonical_probe": ["same-command"]}, Path(directory), deadline)
                def command(*args, **kwargs):
                    smoke.observe_retry_after(429, "60")
                    return 1, b"rate_limited; retain original operation\n"
                with patch.object(module.time, "monotonic", side_effect=lambda: now[0]), \
                        patch.object(module.time, "sleep", side_effect=lambda n: now.__setitem__(0, now[0] + n)), \
                        patch.object(smoke, "command", side_effect=command) as called:
                    with self.assertRaises(RuntimeError):
                        smoke.probe("canonical_probe", {})
                self.assertEqual(called.call_count, wanted_calls)
                self.assertEqual(smoke.deadline, deadline)
                self.assertEqual(smoke.probe_failure["category"], "identity_rate_limited")

    def test_smoke_command_watchdogs_remain_capped_by_global_deadline(self):
        module_spec = importlib.util.spec_from_file_location(
            "ecs_probe_watchdog_deadline", ROOT / "scripts/package-ecs-cold-entry-smoke.py")
        module = importlib.util.module_from_spec(module_spec)
        module_spec.loader.exec_module(module)
        for seconds, remaining, wanted in [(130, 600, 130), (60, 600, 60), (None, 600, 60),
                                           (130, 25, 25), (60, 25, 25)]:
            with self.subTest(seconds=seconds, remaining=remaining), tempfile.TemporaryDirectory() as directory:
                smoke = module.Smoke({}, Path(directory), 100 + remaining)
                child = Mock(returncode=0)
                with patch.object(module.time, "monotonic", return_value=100), \
                        patch.object(module.subprocess, "Popen", return_value=child):
                    kwargs = {} if seconds is None else {"timeout_seconds": seconds}
                    self.assertEqual(smoke.command(["fixture"], **kwargs), (0, b""))
                child.communicate.assert_called_once_with(None, timeout=wanted)
        # The longer probe watchdog still terminates its one tracked child.
        with tempfile.TemporaryDirectory() as directory:
            smoke = module.Smoke({}, Path(directory), 700)
            child = Mock(pid=4242)
            child.communicate.side_effect = subprocess.TimeoutExpired("fixture", 130)
            with patch.object(module.time, "monotonic", return_value=100), \
                    patch.object(module.subprocess, "Popen", return_value=child) as spawn, \
                    patch.object(module.os, "killpg") as kill:
                with self.assertRaisesRegex(RuntimeError, "bounded child command timed out"):
                    smoke.command(["fixture"], timeout_seconds=130)
            spawn.assert_called_once()
            kill.assert_called_once_with(4242, module.signal.SIGKILL)
            child.wait.assert_called_once()

    def test_smoke_probe_failure_receipt_classifies_only_exact_safe_errors(self):
        import time
        module_spec = importlib.util.spec_from_file_location(
            "ecs_probe_diagnostics", ROOT / "scripts/package-ecs-cold-entry-smoke.py")
        module = importlib.util.module_from_spec(module_spec)
        module_spec.loader.exec_module(module)
        cases = [
            (1, b"rate_limited; retain original operation\n", "identity_rate_limited"),
            (1, b"rate_limited; retain original operation\r\n", "identity_rate_limited"),
            (1, b"rate_limited; retain original operation\n\n", "unavailable"),
            (1, b"context_prefix query transport; retain original operation\n", "context_prefix_query_transport"),
            (1, b"action rejected:conflict; retain original operation\n", "action_rejected_conflict"),
            (1, b"probe recovery deadline exhausted; retain original operation\n", "recovery_deadline"),
            (-9, b"", "unavailable"),
            (1, b"SECRET_KEY_CANARY owner=private-agent operation=private-id", "unavailable"),
            (1, b"SECRET_KEY_CANARY\naction rejected:conflict; retain original operation\n", "unavailable"),
            (1, b"action query transport; retain original operation SECRET_KEY_CANARY", "unavailable"),
            (1, b"\xffSECRET_KEY_CANARY", "unavailable"),
            (0, b"SECRET_KEY_CANARY" * 5000, "output_limit"),
        ]
        for code, output, category in cases:
            with self.subTest(category=category, code=code), tempfile.TemporaryDirectory() as directory:
                smoke = module.Smoke({"canonical_probe": ["unused"]}, Path(directory), time.monotonic() + 10)
                smoke.stage = "canonical_sdk_action"
                with patch.object(smoke, "command", return_value=(code, output)) as command:
                    with self.assertRaisesRegex(RuntimeError, "canonical_probe failed; inspect private process log"):
                        smoke.probe("canonical_probe", {"canonical_verified": True})
                    command.assert_called_once_with(["unused"], private=True, timeout_seconds=130)
                receipt = smoke.write_failure_receipt()
                self.assertEqual(receipt["probe_failure"], {
                    "rc": code, "output_bytes": len(output), "category": category})
                self.assertEqual(receipt["attempts"], 0)
                rendered = (Path(directory) / "receipt.json").read_text()
                for secret in ("SECRET_KEY_CANARY", "private-agent", "private-id", "retain original operation"):
                    self.assertNotIn(secret, rendered)
                self.assertEqual(json.loads(rendered), receipt)

    def test_smoke_probe_success_and_evidence_mismatch_do_not_reuse_old_failure(self):
        import time
        module_spec = importlib.util.spec_from_file_location(
            "ecs_probe_diagnostics_reset", ROOT / "scripts/package-ecs-cold-entry-smoke.py")
        module = importlib.util.module_from_spec(module_spec)
        module_spec.loader.exec_module(module)
        with tempfile.TemporaryDirectory() as directory:
            smoke = module.Smoke({"canonical_probe": ["unused"]}, Path(directory), time.monotonic() + 10)
            with patch.object(smoke, "command", return_value=(1, b"SDK task binding mismatch\n")):
                with self.assertRaises(RuntimeError):
                    smoke.probe("canonical_probe", {"canonical_verified": True})
            self.assertEqual(smoke.write_failure_receipt()["probe_failure"]["category"], "sdk_task_binding_mismatch")
            with patch.object(smoke, "command", return_value=(0, b'{"canonical_verified":true}')):
                self.assertEqual(smoke.probe("canonical_probe", {"canonical_verified": True}), {"canonical_verified": True})
            self.assertNotIn("probe_failure", smoke.write_failure_receipt())
            with patch.object(smoke, "command", return_value=(0, b'{"canonical_verified":false}')) as command:
                with self.assertRaisesRegex(RuntimeError, "missing required evidence: canonical_verified"):
                    smoke.probe("canonical_probe", {"canonical_verified": True})
                command.assert_called_once()
            self.assertNotIn("probe_failure", smoke.write_failure_receipt())

    def test_smoke_failure_receipt_projects_only_fixed_safe_values(self):
        import time
        module_spec = importlib.util.spec_from_file_location(
            "ecs_cold_entry_smoke_diagnostics_test", ROOT / "scripts/package-ecs-cold-entry-smoke.py")
        smoke_module = importlib.util.module_from_spec(module_spec)
        module_spec.loader.exec_module(smoke_module)
        with tempfile.TemporaryDirectory() as directory:
            smoke = smoke_module.Smoke({}, Path(directory), time.monotonic() + 10)
            smoke.stage = "cold_entry_response_loss_recovery"
            smoke.faults = [{"hit": True}, {"hit": False}]
            secret = "/private/secret-account-operation-body"
            smoke.begin_cold_entry_attempt()
            smoke.record_cold_entry_result(0, json.dumps({
                "stage": "executor_bind", "state": "unknown",
                "next_action": "query_original_owner_operation",
                "operation_id": secret, "error": secret}).encode())
            receipt = smoke.write_failure_receipt()
            self.assertEqual(receipt["last_result"], {
                "rc": 0, "stage": "executor_bind", "state": "unknown",
                "next_action": "query_original_owner_operation"})
            self.assertEqual(receipt["attempts"], 1)
            self.assertEqual(receipt["response_loss"], {"registration": True, "executor_bind": False})
            self.assertEqual(set(receipt), {"state", "failure_stage", "private_details_omitted",
                                          "attempts", "last_result", "response_loss"})
            self.assertNotIn(secret, json.dumps(receipt))
            self.assertEqual(json.loads((Path(directory) / "receipt.json").read_text()), receipt)
            smoke.stage = "committed_policy_chain_process_restart"
            self.assertEqual(smoke.write_failure_receipt()["failure_stage"],
                             "committed_policy_chain_process_restart")
            for code, output in [(0, json.dumps({"stage": secret, "state": secret,
                                                 "next_action": secret}).encode()),
                                 (1, json.dumps({"stage": "complete", "state": "confirmed",
                                                 "next_action": secret}).encode()),
                                 (0, b'private diagnostic\n{"stage":"complete"}'),
                                 (0, b'[]'), (0, b'{"stage":[]}')]:
                smoke.record_cold_entry_result(code, output)
                result = smoke.write_failure_receipt()
                self.assertEqual(result["last_result"], {
                    "rc": code, "stage": "unavailable", "state": "unavailable",
                    "next_action": "unavailable"})
                self.assertNotIn(secret, json.dumps(result))

    def test_smoke_owner_recovery_blocker_is_allowlisted_and_blocks_without_retry(self):
        import time
        module_spec = importlib.util.spec_from_file_location(
            "ecs_cold_entry_owner_blocker_test", ROOT / "scripts/package-ecs-cold-entry-smoke.py")
        module = importlib.util.module_from_spec(module_spec)
        module_spec.loader.exec_module(module)
        with tempfile.TemporaryDirectory() as directory:
            smoke = module.Smoke({}, Path(directory), time.monotonic() + 10)
            secret = "private-account/operation/secret"
            for reason, state in (
                ("owner_outcome_unknown", "unknown"),
                ("owner_rate_limited", "unknown"),
                ("owner_service_unavailable", "unknown"),
                ("owner_authentication_required", "action_required"),
                ("owner_request_refused", "blocked"),
                ("owner_receipt_validation_failed", "blocked"),
                ("owner_local_or_protocol_failure", "blocked"),
            ):
                next_action = ("explicit_fresh_login" if state == "action_required"
                               else "query_original_owner_operation")
                smoke.begin_cold_entry_attempt()
                smoke.record_cold_entry_result(0, json.dumps({
                    "stage": "starter", "state": state, "next_action": next_action,
                    "blocker": reason, "operation_id": secret, "error": secret}).encode())
                receipt = smoke.write_failure_receipt()
                self.assertEqual(receipt["last_result"]["owner_recovery_blocker"], reason)
                self.assertNotIn(secret, json.dumps(receipt))
            for code, stage, state, next_action, blocker in (
                (0, "starter", "blocked", "query_original_owner_operation", secret),
                (0, "starter", "blocked", "query_original_owner_operation", []),
                (0, "starter", "blocked", "query_original_owner_operation", "owner_receipt_validation_failed: " + secret),
                (0, "registration", "blocked", "query_original_owner_operation", "owner_receipt_validation_failed"),
                (0, "starter", "confirmed", "query_original_owner_operation", "owner_receipt_validation_failed"),
                (0, "starter", "blocked", "explicit_fresh_login", "owner_receipt_validation_failed"),
                (1, "starter", "blocked", "query_original_owner_operation", "owner_receipt_validation_failed"),
            ):
                smoke.record_cold_entry_result(code, json.dumps({
                    "stage": stage, "state": state, "next_action": next_action, "blocker": blocker}).encode())
                receipt = smoke.write_failure_receipt()
                self.assertNotIn("owner_recovery_blocker", receipt["last_result"])
                self.assertNotIn(secret, json.dumps(receipt))
            smoke.record_cold_entry_result(0, b'{"stage":"task","state":"blocked","next_action":"restore_original_history"}')
            self.assertEqual(smoke.last_result["next_action"], "restore_original_history")
            smoke.record_cold_entry_result(0, b'{"stage":"task","state":"blocked","next_action":"query_original_owner_operation","blocker":"owner_receipt_validation_failed"}')
            self.assertEqual(smoke.last_result["owner_recovery_blocker"], "owner_receipt_validation_failed")
            smoke.begin_cold_entry_attempt()
            self.assertNotIn("owner_recovery_blocker", smoke.last_result)
            with patch.object(smoke, "command", return_value=(
                0, b'{"stage":"starter","state":"blocked","next_action":"query_original_owner_operation","blocker":"owner_receipt_validation_failed"}')) as command:
                with self.assertRaisesRegex(RuntimeError, "requires explicit authorized action"):
                    smoke.recover_cold_entry(["same-original"])
                command.assert_called_once_with(["same-original"], private=True)
                self.assertEqual(smoke.write_failure_receipt()["last_result"]["owner_recovery_blocker"],
                                 "owner_receipt_validation_failed")

    def test_smoke_failure_receipt_resets_stale_result_and_counts_attempts(self):
        import time
        module_spec = importlib.util.spec_from_file_location(
            "ecs_cold_entry_smoke_attempts_test", ROOT / "scripts/package-ecs-cold-entry-smoke.py")
        smoke_module = importlib.util.module_from_spec(module_spec)
        module_spec.loader.exec_module(smoke_module)
        with tempfile.TemporaryDirectory() as directory:
            smoke = smoke_module.Smoke({}, Path(directory), time.monotonic() + 10)
            for _ in range(30):
                smoke.begin_cold_entry_attempt()
                smoke.record_cold_entry_result(0, b'{"stage":"login","state":"action_required",'
                                                   b'"next_action":"explicit_fresh_login"}')
            receipt = smoke.write_failure_receipt()
            self.assertEqual(receipt["attempts"], 30)
            self.assertEqual(receipt["last_result"]["state"], "action_required")
            self.assertEqual(receipt["response_loss"], {"registration": False, "executor_bind": False})
            # A command that times out before returning cannot inherit prior progress.
            smoke.begin_cold_entry_attempt()
            smoke.stage = "/private/arbitrary-stage"
            receipt = smoke.write_failure_receipt()
            self.assertEqual(receipt["failure_stage"], "unavailable")
            self.assertEqual(receipt["last_result"], {
                "rc": None, "stage": "unavailable", "state": "unavailable", "next_action": "unavailable"})

    def test_smoke_main_writes_sanitized_failure_receipt_before_cleanup(self):
        module_spec = importlib.util.spec_from_file_location(
            "ecs_cold_entry_smoke_finally_test", ROOT / "scripts/package-ecs-cold-entry-smoke.py")
        smoke_module = importlib.util.module_from_spec(module_spec)
        module_spec.loader.exec_module(smoke_module)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            fixture = root / "fixture.json"
            fixture.write_text(json.dumps({
                "client_binary": "unused", "setup_commands": [], "server_commands": [["unused"]],
                "plan_template": {}, "identity_upstream": ["127.0.0.1", 12345],
                "initial_probe": [], "canonical_probe": [],
                "binding_response_path": "/api/public/hosted-account/v2/entry-owner/control"}))
            fixture.chmod(0o600)
            evidence = root / "evidence"
            output = io.StringIO()
            with patch.object(sys, "argv", ["smoke", "--fixture", str(fixture),
                                            "--evidence-directory", str(evidence)]), \
                    patch.object(sys, "platform", "linux"), \
                    patch.object(smoke_module.os, "umask"), \
                    patch.object(smoke_module, "generate_tls", side_effect=RuntimeError("private secret")), \
                    patch.object(sys, "stderr", output):
                with self.assertRaises(RuntimeError):
                    smoke_module.main()
            receipt = json.loads((evidence / "receipt.json").read_text())
            self.assertEqual(json.loads(output.getvalue()), receipt)
            self.assertEqual(receipt["failure_stage"], "temporary_tls")
            self.assertNotIn("private secret", json.dumps(receipt))

    def test_smoke_cleanup_survives_receipt_print_and_server_errors(self):
        module_spec = importlib.util.spec_from_file_location(
            "ecs_cold_entry_smoke_cleanup_errors_test", ROOT / "scripts/package-ecs-cold-entry-smoke.py")
        smoke_module = importlib.util.module_from_spec(module_spec)
        module_spec.loader.exec_module(smoke_module)
        for failure in ("receipt", "print", "shutdown", "server_close"):
            with self.subTest(failure=failure), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                fixture = root / "fixture.json"
                fixture.write_text(json.dumps({
                    "client_binary": "unused", "setup_commands": [], "server_commands": [["unused"]],
                    "plan_template": {}, "identity_upstream": ["127.0.0.1", 12345],
                    "initial_probe": [], "canonical_probe": [],
                    "binding_response_path": "/api/public/hosted-account/v2/entry-owner/control"}))
                fixture.chmod(0o600)
                server = Mock(server_port=12345)
                if failure in ("shutdown", "server_close"):
                    getattr(server, failure).side_effect = OSError("injected cleanup I/O failure")
                with patch.object(sys, "argv", ["smoke", "--fixture", str(fixture),
                                                "--evidence-directory", str(root / "evidence")]), \
                        patch.object(sys, "platform", "linux"), patch.object(smoke_module.os, "umask"), \
                        patch.object(smoke_module, "generate_tls"), \
                        patch.object(smoke_module, "forwarder", return_value=server), \
                        patch.object(smoke_module.Smoke, "command", side_effect=RuntimeError("setup failed")), \
                        patch.object(smoke_module.Smoke, "close") as close, \
                        patch.object(smoke_module.Smoke, "write_failure_receipt", **(
                            {"side_effect": OSError("receipt I/O failed")} if failure == "receipt"
                            else {"return_value": {"state": "failed"}})), \
                        patch("builtins.print", **(
                            {"side_effect": OSError("print I/O failed")} if failure == "print" else {})):
                    with self.assertRaises(OSError):
                        smoke_module.main()
                    server.shutdown.assert_called_once_with()
                    server.server_close.assert_called_once_with()
                    close.assert_called_once_with()

    def test_smoke_recovery_obeys_server_backoff_and_deadline(self):
        module_spec = importlib.util.spec_from_file_location(
            "ecs_cold_entry_smoke_backoff_test", ROOT / "scripts/package-ecs-cold-entry-smoke.py")
        module = importlib.util.module_from_spec(module_spec)
        module_spec.loader.exec_module(module)
        with tempfile.TemporaryDirectory() as directory:
            now = [100.0]
            with patch.object(module.time, "monotonic", side_effect=lambda: now[0]), \
                    patch.object(module.time, "sleep", side_effect=lambda seconds: now.__setitem__(0, now[0] + seconds)) as sleep:
                smoke = module.Smoke({}, Path(directory), 300)
                smoke.observe_retry_after(200, "120")
                smoke.wait_recovery(1)
                self.assertEqual(now[0], 101)
                smoke.observe_retry_after(429, "60")
                smoke.observe_retry_after(429, "1")
                smoke.wait_recovery(1)
                self.assertEqual(now[0], 161)
                smoke.observe_retry_after(429, "invalid/private-header")
                smoke.deadline = 200
                sleep.reset_mock()
                with self.assertRaises(RuntimeError):
                    smoke.wait_recovery(1)
                sleep.assert_not_called()
                smoke.deadline = 400
                smoke.wait_recovery(1)
                self.assertEqual(now[0], 221)
                smoke.observe_retry_after(429, None)
                smoke.wait_recovery(4)
                self.assertEqual(now[0], 281)

    def test_smoke_recovery_reuses_original_command_and_stops_owner_actions(self):
        module_spec = importlib.util.spec_from_file_location(
            "ecs_cold_entry_smoke_recovery_test", ROOT / "scripts/package-ecs-cold-entry-smoke.py")
        module = importlib.util.module_from_spec(module_spec)
        module_spec.loader.exec_module(module)
        with tempfile.TemporaryDirectory() as directory:
            now = [0.0]
            argv = ["client", "cold-entry", "run", "--directory", "original-vault"]
            with patch.object(module.time, "monotonic", side_effect=lambda: now[0]), \
                    patch.object(module.time, "sleep", side_effect=lambda seconds: now.__setitem__(0, now[0] + seconds)) as sleep:
                smoke = module.Smoke({}, Path(directory), 200)
                responses = [(0, b'{"stage":"task","state":"unknown"}')] * 31
                responses.append((0, b'{"stage":"complete","state":"confirmed"}'))
                with patch.object(smoke, "command", side_effect=responses) as command:
                    smoke.recover_cold_entry(argv)
                self.assertEqual(smoke.attempts, 32)
                self.assertTrue(all(call.args == (argv,) and call.kwargs == {"private": True}
                                    for call in command.call_args_list))
                self.assertEqual([call.args[0] for call in sleep.call_args_list[:4]], [1, 2, 4, 4])
                for state in ("blocked", "action_required"):
                    smoke = module.Smoke({}, Path(directory), 300)
                    sleep.reset_mock()
                    with patch.object(smoke, "command", return_value=(0, json.dumps({
                            "stage": "login", "state": state}).encode())) as command:
                        with self.assertRaises(RuntimeError):
                            smoke.recover_cold_entry(argv)
                    command.assert_called_once_with(argv, private=True)
                    sleep.assert_not_called()

    def test_completed_restart_requires_confirmed_and_preserves_retry_after(self):
        spec = importlib.util.spec_from_file_location(
            "ecs_cold_entry_restart_test", ROOT / "scripts/package-ecs-cold-entry-smoke.py")
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        with tempfile.TemporaryDirectory() as directory:
            for deadline in (50, 200):
                now = [0.0]
                argv = ["client", "cold-entry", "run", "--directory", "original-vault"]
                with patch.object(module.time, "monotonic", side_effect=lambda: now[0]), \
                        patch.object(module.time, "sleep", side_effect=lambda seconds: now.__setitem__(0, now[0] + seconds)):
                    smoke = module.Smoke({}, Path(directory), deadline)
                    smoke.stage = "completed_workflow_restart"
                    responses = iter([
                        (1, b"private CLI error"),
                        (0, b'{"stage":"complete","state":"unknown"}'),
                        (0, b'{"stage":"complete","state":"confirmed"}'),
                    ])

                    def reply(*args, **kwargs):
                        if smoke.attempts == 1:
                            smoke.observe_retry_after(429, "60")
                        return next(responses)

                    with patch.object(smoke, "command", side_effect=reply) as command:
                        if deadline == 50:
                            with self.assertRaises(RuntimeError):
                                smoke.recover_cold_entry(argv)
                            self.assertEqual(command.call_count, 1)
                        else:
                            smoke.recover_cold_entry(argv)
                            self.assertEqual(command.call_count, 3)
                            self.assertGreaterEqual(now[0], 62)
                            self.assertEqual(smoke.last_result["state"], "confirmed")
                        self.assertTrue(all(call.args == (argv,) and call.kwargs == {"private": True}
                                            for call in command.call_args_list))

    def initial_resources_fixture(self, directory, counts):
        spec = importlib.util.spec_from_file_location("ecs_initial_resources", ROOT / "scripts/package-ecs-cold-entry-smoke.py")
        module = importlib.util.module_from_spec(spec); spec.loader.exec_module(module)
        root = Path(directory)
        prepared = root / "prepared.json"; prepared.write_text(json.dumps({"resource_counts": counts}))
        entry = {"world": {"world_id": "world", "genesis_digest": "genesis"}, "trusted_world_service_key": "service",
                 "identity": {"identity_service_id": "identity", "environment_id": "test"}, "identity_instance_epoch": "1"}
        fixture = {"initial_prepared": str(prepared), "server_commands": [["actual-server"]], "plan_template": {"entry": entry}}
        discovery = {"world": entry["world"], "world_service_public_key": "service",
                     "identity": {"service_id": "identity", "environment_id": "test", "instance_epoch": "1"},
                     "phase_capabilities": dict.fromkeys(("machine_registration", "participant_registration", "owner_control", "executor_control"), True)}
        smoke = module.Smoke({}, root, 1000); smoke.remaining = Mock(return_value=100)
        smoke.children = [Mock()]; smoke.children[0].poll.return_value = None
        return module, smoke, fixture, discovery

    def test_initial_seeded_baseline_succeeds_only_after_ready_discovery(self):
        with tempfile.TemporaryDirectory() as d:
            counts = {"agents": 2, "tasks": 0, "goals": 0, "grants": 0}
            m, smoke, fixture, ready = self.initial_resources_fixture(d, counts)
            unavailable = {**ready, "phase_capabilities": {}}
            reader = Mock(side_effect=[unavailable, ready])
            with patch.object(m.time, "sleep"):
                self.assertEqual(m.wait_initial_resources(smoke, fixture, reader), counts)
            self.assertEqual(reader.call_count, 2)

    def test_initial_bad_baseline_cannot_survive_later_discovery_failures(self):
        with tempfile.TemporaryDirectory() as d:
            m, smoke, fixture, ready = self.initial_resources_fixture(d, {"agents": 3, "tasks": 0, "goals": 0, "grants": 0})
            reader = Mock(side_effect=[ready] + [{**ready, "phase_capabilities": {}}] * 59)
            with patch.object(m.time, "sleep"), self.assertRaises(RuntimeError):
                m.wait_initial_resources(smoke, fixture, reader)

    def test_initial_seeded_baseline_rejects_wrong_counts_and_boolean_types(self):
        good = {"agents": 2, "tasks": 0, "goals": 0, "grants": 0}
        bad = [{}, {**good, "agents": 0}, {**good, "agents": 1}, {**good, "extra": 0}]
        for key in good:
            bad += [{**good, key: value} for value in (True, False, 0.0, "0", 3)]
        with tempfile.TemporaryDirectory() as d:
            for counts in bad:
                m, smoke, fixture, ready = self.initial_resources_fixture(d, counts)
                with self.subTest(counts=counts), patch.object(m.time, "sleep"), self.assertRaises(RuntimeError):
                    m.wait_initial_resources(smoke, fixture, Mock(return_value=ready))

    def test_initial_discovery_requires_exact_phase_booleans_and_all_trust_pins(self):
        with tempfile.TemporaryDirectory() as d:
            m, smoke, fixture, ready = self.initial_resources_fixture(d, {"agents": 2, "tasks": 0, "goals": 0, "grants": 0})
            bad = [{**ready, "world": {}}, {**ready, "world_service_public_key": "wrong"}, {**ready, "identity": {}}]
            for phase in ready["phase_capabilities"]:
                bad += [{**ready, "phase_capabilities": {**ready["phase_capabilities"], phase: value}} for value in (False, 1, "true", None)]
            for discovery in bad:
                with self.subTest(discovery=discovery), patch.object(m.time, "sleep"), self.assertRaises(RuntimeError):
                    m.wait_initial_resources(smoke, fixture, Mock(return_value=discovery))

    def test_initial_server_exit_blocks_even_with_valid_seeded_baseline(self):
        with tempfile.TemporaryDirectory() as d:
            m, smoke, fixture, ready = self.initial_resources_fixture(d, {"agents": 2, "tasks": 0, "goals": 0, "grants": 0})
            smoke.children[0].poll.return_value = 1
            with patch.object(m.time, "sleep"), self.assertRaisesRegex(RuntimeError, "server exited"):
                m.wait_initial_resources(smoke, fixture, Mock(return_value=ready))

    def test_initial_fallback_probe_keeps_zero_resource_contract(self):
        with tempfile.TemporaryDirectory() as d:
            m, smoke, fixture, ready = self.initial_resources_fixture(d, {})
            del fixture["initial_prepared"]
            zero = {"agents": 0, "tasks": 0, "goals": 0, "grants": 0}
            smoke.probe = Mock(return_value=zero)
            self.assertEqual(m.wait_initial_resources(smoke, fixture, Mock()), zero)
            smoke.probe.assert_called_once_with("initial_probe", zero)

    def test_initial_discovery_waits_for_first_policy_slot_within_bound(self):
        with tempfile.TemporaryDirectory() as d:
            m, smoke, fixture, ready = self.initial_resources_fixture(d, {"agents": 2, "tasks": 0, "goals": 0, "grants": 0})
            for ready_at in (15, 999):
                now = [0.0]; calls = [0]
                def reader(*args):
                    calls[0] += 1
                    return ready if now[0] >= ready_at else {**ready, "phase_capabilities": {}}
                with patch.object(m.time, "sleep", side_effect=lambda seconds: now.__setitem__(0, now[0] + seconds)):
                    if ready_at == 15:
                        self.assertEqual(m.wait_initial_resources(smoke, fixture, reader)["agents"], 2)
                        self.assertEqual(now[0], 15)
                    else:
                        with self.assertRaises(RuntimeError):m.wait_initial_resources(smoke, fixture, reader)
                        self.assertEqual(calls[0], 60); self.assertEqual(now[0], 60)

    def test_initial_subject_paths_must_all_remain_absent(self):
        with tempfile.TemporaryDirectory() as d:
            m, smoke, fixture, ready = self.initial_resources_fixture(d, {})
            root = Path(d)
            keys = ("orchestration_directory", "executor_vault_directory", "executor_state_directory", "executor_config_directory")
            plan = {key: str(root / key) for key in keys}
            plan["entry"] = {"identity": {"state_directory": str(root / "identity")}, "owner_state_directory": str(root / "owner")}
            m.require_fresh_subject_paths(plan)
            paths = [Path(plan[key]) for key in keys] + [root / "identity", root / "owner"]
            for path in paths:
                path.mkdir()
                with self.assertRaises(RuntimeError):m.require_fresh_subject_paths(plan)
                path.rmdir()
            paths[0].symlink_to(root / "absent-target")
            with self.assertRaises(RuntimeError):m.require_fresh_subject_paths(plan)

    def test_smoke_cleanup_does_not_signal_reaped_process_group_numbers(self):
        import time
        module_spec = importlib.util.spec_from_file_location(
            "ecs_cold_entry_smoke_cleanup_test", ROOT / "scripts/package-ecs-cold-entry-smoke.py")
        smoke_module = importlib.util.module_from_spec(module_spec)
        module_spec.loader.exec_module(smoke_module)
        with tempfile.TemporaryDirectory() as directory:
            smoke = smoke_module.Smoke({}, Path(directory), time.monotonic() + 10)
            result, _ = smoke.command([sys.executable, "-c", "pass"])
            self.assertEqual(result, 0)
            self.assertTrue(all(child.returncode is not None for child in smoke.children))
            with patch.object(smoke_module.os, "killpg") as signal_group:
                smoke.close()
                signal_group.assert_not_called()

    @unittest.skipUnless(shutil.which("openssl"), "actual TLS fixture requires OpenSSL")
    def test_fixture_uses_signed_server_leaf_and_independent_ca(self):
        import time
        module_spec = importlib.util.spec_from_file_location(
            "ecs_cold_entry_smoke_tls_test", ROOT / "scripts/package-ecs-cold-entry-smoke.py")
        smoke_module = importlib.util.module_from_spec(module_spec)
        module_spec.loader.exec_module(smoke_module)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            smoke = smoke_module.Smoke({}, root, time.monotonic() + 30)
            try:
                smoke_module.generate_tls(smoke)
                self.assertEqual(smoke.env["SSL_CERT_FILE"], str(root / "root.crt"))
                leaf = subprocess.check_output(["openssl", "x509", "-in", str(root / "server.crt"), "-noout", "-text"], text=True)
                self.assertIn("CA:FALSE", leaf)
                self.assertIn("TLS Web Server Authentication", leaf)
                self.assertIn("DNS:localhost", leaf)
                subprocess.run(["openssl", "verify", "-purpose", "sslserver", "-CAfile", str(root / "root.crt"), str(root / "server.crt")], check=True, capture_output=True)
                self.assertNotEqual((root / "root.crt").read_bytes(), (root / "server.crt").read_bytes())
                for name in ("root.key", "server.key"):
                    self.assertEqual((root / name).stat().st_mode & 0o777, 0o600)
            finally:
                smoke.close()

    @unittest.skipUnless(shutil.which("openssl"), "actual TLS fixture requires OpenSSL")
    def test_fixture_tls_proxy_enforces_tls12_and_trusted_ca(self):
        from contextlib import ExitStack
        import http.client
        import http.server
        import ssl
        import threading
        import time
        from types import SimpleNamespace

        module_spec = importlib.util.spec_from_file_location(
            "ecs_cold_entry_smoke_tls_transport_test", ROOT / "scripts/package-ecs-cold-entry-smoke.py")
        smoke_module = importlib.util.module_from_spec(module_spec)
        module_spec.loader.exec_module(smoke_module)
        discovery = {"transport_fixture": "verified TLS discovery"}
        requests = []

        class Upstream(http.server.BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def do_GET(self):
                requests.append(self.path)
                payload = json.dumps(discovery).encode()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)

        with tempfile.TemporaryDirectory() as directory, ExitStack() as cleanup:
            root = Path(directory)
            smoke = smoke_module.Smoke({}, root, time.monotonic() + 30)
            cleanup.callback(smoke.close)
            smoke_module.generate_tls(smoke)
            upstream = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Upstream)
            cleanup.callback(upstream.server_close)
            upstream_thread = threading.Thread(target=upstream.serve_forever, daemon=True)
            upstream_thread.start()
            cleanup.callback(upstream_thread.join, timeout=5)
            cleanup.callback(upstream.shutdown)

            def permissive_default(protocol):
                context = ssl.SSLContext(protocol)
                context.minimum_version = ssl.TLSVersion.MINIMUM_SUPPORTED
                return context

            # Override only this module's factory, not ssl.SSLContext itself:
            # its real property setters must continue to use the real class.
            facade = SimpleNamespace(SSLContext=permissive_default,
                                     PROTOCOL_TLS_SERVER=ssl.PROTOCOL_TLS_SERVER,
                                     TLSVersion=ssl.TLSVersion)
            with patch.object(smoke_module, "ssl", facade):
                proxy = smoke_module.forwarder(smoke, upstream.server_address)
            cleanup.callback(proxy.server_close)
            cleanup.callback(proxy.shutdown)
            self.assertEqual(proxy.socket.context.minimum_version, ssl.TLSVersion.TLSv1_2)
            self.assertEqual(proxy.socket.context.maximum_version, ssl.TLSVersion.MAXIMUM_SUPPORTED)

            port = proxy.server_address[1]
            smoke.variables["origin"] = f"https://localhost:{port}"
            self.assertEqual(smoke_module.read_initial_discovery(smoke, {}), discovery)
            self.assertEqual(requests, ["/api/public/hosted-account/v2/entry/discovery"])

            trusted = ssl.create_default_context(cafile=str(root / "root.crt"))
            trusted.maximum_version = ssl.TLSVersion.TLSv1_2
            client = http.client.HTTPSConnection("localhost", port, context=trusted, timeout=3)
            cleanup.callback(client.close)
            client.connect()
            self.assertEqual(client.sock.version(), "TLSv1.2")
            client.request("GET", "/tls12")
            self.assertEqual(json.loads(client.getresponse().read()), discovery)
            client.close()

            untrusted = http.client.HTTPSConnection(
                "localhost", port, context=ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT), timeout=3)
            cleanup.callback(untrusted.close)
            with self.assertRaises(ssl.SSLCertVerificationError):
                untrusted.connect()
            self.assertEqual(requests, ["/api/public/hosted-account/v2/entry/discovery", "/tls12"])

    def test_fixture_tls_proxy_supplies_one_actual_identity_source_ip(self):
        module_spec = importlib.util.spec_from_file_location(
            "ecs_cold_entry_smoke_headers_test", ROOT / "scripts/package-ecs-cold-entry-smoke.py")
        smoke = importlib.util.module_from_spec(module_spec)
        module_spec.loader.exec_module(smoke)
        from email.message import Message
        incoming = Message()
        for key, value in (("X-Real-IP", "203.0.113.9"), ("x-real-ip", "198.51.100.9"),
                           ("x-forwarded-proto", "http"), ("Host", "localhost:12345"),
                           ("Origin", "https://localhost:12345"), ("Cookie", "fixture-cookie")):
            incoming[key] = value
        headers = smoke.trusted_forward_headers(incoming, "127.0.0.1")
        self.assertEqual([(key, value) for key, value in headers.items() if key.lower() == "x-real-ip"],
                         [("X-Real-IP", "127.0.0.1")])
        self.assertEqual([(key, value) for key, value in headers.items() if key.lower() == "x-forwarded-proto"],
                         [("X-Forwarded-Proto", "https")])
        self.assertEqual(headers["Origin"], "https://localhost:12345")
        self.assertEqual(headers["Host"], "localhost:12345")
        self.assertEqual(headers["Cookie"], "fixture-cookie")
        with self.assertRaises(ValueError):
            smoke.trusted_forward_headers(incoming, "invalid-ip")

    def test_fixture_private_goal_storage_is_private_independent_and_exclusive(self):
        module_spec = importlib.util.spec_from_file_location(
            "ecs_cold_entry_fixture_goal_storage_test", ROOT / "scripts/package-ecs-cold-entry-fixture.py")
        fixture = importlib.util.module_from_spec(module_spec)
        module_spec.loader.exec_module(fixture)
        with tempfile.TemporaryDirectory() as directory:
            material = []
            for name in ("fixture-a", "fixture-b"):
                root = Path(directory) / name
                root.mkdir(mode=0o700)
                public_root = root / "preview"
                public_root.mkdir(mode=0o700)
                environment = fixture.private_goal_storage_environment(root)
                self.assertEqual(set(environment), {"OASIS7_PRIVATE_GOAL_DIR", "OASIS7_PRIVATE_GOAL_KEY_FILE"})
                store = Path(environment["OASIS7_PRIVATE_GOAL_DIR"])
                key = Path(environment["OASIS7_PRIVATE_GOAL_KEY_FILE"])
                self.assertTrue(store.is_dir())
                self.assertTrue(key.is_file())
                self.assertFalse(store.is_symlink())
                self.assertFalse(key.is_symlink())
                self.assertEqual(store.stat().st_mode & 0o777, 0o700)
                self.assertEqual(key.stat().st_mode & 0o777, 0o600)
                self.assertEqual(len(key.read_bytes()), 32)
                for path in (store, key):
                    self.assertEqual(path.parent.resolve(), root.resolve())
                    self.assertNotIn(public_root.resolve(), path.resolve().parents)
                original = key.read_bytes()
                with self.assertRaises(FileExistsError):
                    fixture.private_goal_storage_environment(root)
                self.assertTrue(key.read_bytes() == original)
                material.append(original)
            self.assertTrue(material[0] != material[1])

    def test_fixture_identity_http_does_not_target_runtime_websocket(self):
        module_spec = importlib.util.spec_from_file_location(
            "ecs_cold_entry_fixture_ports_test", ROOT / "scripts/package-ecs-cold-entry-fixture.py")
        fixture = importlib.util.module_from_spec(module_spec)
        module_spec.loader.exec_module(fixture)
        args = fixture.launcher_transport_args(4173, 5023, 5011)
        options = dict(zip(args[::2], args[1::2]))
        self.assertEqual(options["--viewer-port"], "4173")
        self.assertEqual(options["--viewer-host"], "127.0.0.1")
        self.assertEqual(options["--web-bind"], "127.0.0.1:5011")
        self.assertEqual(options["--live-bind"], "127.0.0.1:5023")
        for ports in ((4173, 5023, 4173), (0, 5023, 5011), (4173, 5023, 65536)):
            with self.assertRaises(ValueError):
                fixture.launcher_transport_args(*ports)

    def test_actual_fixture_isolates_required_hosted_issuer_and_ledgers(self):
        module_spec = importlib.util.spec_from_file_location(
            "ecs_cold_entry_fixture_test", ROOT / "scripts/package-ecs-cold-entry-fixture.py")
        fixture = importlib.util.module_from_spec(module_spec)
        module_spec.loader.exec_module(fixture)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            environment = fixture.hosted_startup_isolation(root)
            key = root / "hosted-registration-issuer.key"
            self.assertEqual(len(key.read_bytes()), 32)
            self.assertEqual(key.stat().st_mode & 0o777, 0o600)
            self.assertEqual(environment["OASIS7_HOSTED_REGISTRATION_ISSUER_PRIVATE_KEY"], key.read_bytes().hex())
            paths = [Path(environment[name]) for name in (
                "OASIS7_HOSTED_REGISTRATION_REPLAY_LEDGER_PATH", "OASIS7_HOSTED_PLAYER_SESSION_LEDGER_PATH")]
            self.assertEqual(len(set(paths)), 2)
            self.assertTrue(all(path.parent == root and not path.exists() for path in paths))
            self.assertNotIn("OASIS7_HOSTED_ACCOUNT_STORE_PATH", environment)
            with self.assertRaises(FileExistsError):
                fixture.hosted_startup_isolation(root)
            self.assertEqual(environment["OASIS7_HOSTED_REGISTRATION_ISSUER_PRIVATE_KEY"], key.read_bytes().hex())

    def test_cold_entry_packaging_tools_parse_and_expose_bounded_help(self):
        for name in ("package-ecs-cold-entry-smoke.py", "package-ecs-cold-entry-fixture.py"):
            path = ROOT / "scripts" / name
            compile(path.read_bytes(), str(path), "exec")
        result = subprocess.run(
            [sys.executable, str(ROOT / "scripts/package-ecs-cold-entry-smoke.py"), "--help"],
            text=True, capture_output=True, timeout=10,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        for option in ("--bundle", "--probe-binary", "--evidence-directory", "--timeout-seconds"):
            self.assertIn(option, result.stdout)

    def test_actual_cold_entry_gates_bundle_and_probe_stays_out_of_delivery(self):
        workflow = (ROOT / ".github/workflows/ecs-packages.yml").read_text()
        native = workflow.split("  native:\n", 1)[1].split("  native-trusted:\n", 1)[0]
        self.assertNotIn("ecs-workspace-cache", native)
        self.assertNotIn("--cache-state", native)
        self.assertNotIn("ci-ecs-cache.py", native)
        probe = native.split("      - name: Compile actual cold entry integration probe\n", 1)[1].split("      - name:", 1)[0]
        normalized_probe = " ".join(probe.replace("\\\n", " ").split())
        self.assertIn(
            'python3 scripts/package-ecs.py cold-entry-probe --bazel "$RUNNER_TEMP/bazel" '
            '--jobs "$ECS_BUILD_JOBS" --native-optimization "$ECS_OPTIMIZATION" '
            '--out "$RUNNER_TEMP/ecs-cold-entry-probe/cold_entry_probe"',
            normalized_probe,
        )
        self.assertNotIn("continue-on-error", probe)
        self.assertIn("ref: ${{ github.sha }}", native)
        self.assertIn("name: ecs-cold-entry-probe-stage", native)
        self.assertNotIn("cold_entry_probe", ecs.BINS)
        package = workflow.split("  package:\n", 1)[1]
        assembled = package.index("python3 scripts/package-ecs.py assemble")
        downloaded = package.index("name: ecs-cold-entry-probe-stage")
        verified = package.index("name: Verify assembled bundle through actual cold entry services")
        published = package.index("name: oasis7-ecs-linux-x64")
        self.assertLess(assembled, downloaded)
        self.assertLess(downloaded, verified)
        self.assertLess(verified, published)
        smoke = package[verified:].split("      - name: Upload public cold entry verification receipt", 1)[0]
        self.assertIn('scripts/package-ecs-cold-entry-smoke.py', smoke)
        self.assertIn('--bundle "$GITHUB_WORKSPACE/output/ecs"', smoke)
        self.assertIn('--probe-binary "$GITHUB_WORKSPACE/output/cold-entry-probe/cold_entry_probe"', smoke)
        self.assertNotIn("continue-on-error", smoke)
        self.assertEqual([line.strip() for line in smoke.splitlines() if "if:" in line],
                         ["if: needs.plan.outputs.smoke == 'true'"])
        self.assertIn("needs.plan.outputs.preview == 'true' && steps.cold_entry_smoke.outcome == 'success'", package)
        self.assertNotIn("|| true", smoke)
        self.assertIn("ref: ${{ github.sha }}", package)

    def test_bundle_delivers_cold_entry_client_with_the_server_revision(self):
        self.assertIn("oasis7_game_client", ecs.BINS)

    def test_cli_helper_imports_do_not_add_cache_source_inputs(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            scripts = root / "scripts"
            scripts.mkdir()
            for name in ("package-ecs.py", "package-ecs-skills.py", "ecs_preview_compatibility.py"):
                shutil.copyfile(ROOT / "scripts" / name, scripts / name)
            env = dict(os.environ)
            env.pop("PYTHONDONTWRITEBYTECODE", None)
            result = subprocess.run([sys.executable, str(scripts / "package-ecs.py"), "--help"],
                                    cwd=root, env=env, text=True, capture_output=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(set(path.name for path in scripts.iterdir()),
                             {"package-ecs.py", "package-ecs-skills.py", "ecs_preview_compatibility.py"})

    @unittest.skipUnless(sys.platform == "linux" and Path("/usr/bin/time").is_file(), "Linux ECS resource collection")
    def test_compile_step_preserves_build_status_and_stops_monitor(self):
        workflow = (ROOT / ".github/workflows/ecs-packages.yml").read_text()
        step = workflow.split("      - name: Compile ECS service and game client binaries\n", 1)[1].split("      - name:", 1)[0]
        script = textwrap.dedent(step.split("        run: |\n", 1)[1])
        # Execute the actual workflow shell with a short build fixture. A failed
        # observer must neither fail a good build nor hide a failed build.
        for build_status in (0, 7):
            for monitor_fails in (False, True):
                with self.subTest(build_status=build_status, monitor_fails=monitor_fails), tempfile.TemporaryDirectory() as directory:
                    root = Path(directory)
                    (root / "scripts").mkdir()
                    (root / "scripts/package-ecs.py").write_text(
                        f"import time; time.sleep(0.3); raise SystemExit({build_status})\n"
                    )
                    monitor = root / "scripts/package-ecs-resource-monitor.py"
                    if monitor_fails:
                        monitor.write_text("raise SystemExit(9)\n")
                    else:
                        shutil.copyfile(ROOT / "scripts/package-ecs-resource-monitor.py", monitor)
                    result = subprocess.run(
                        ["bash", "--noprofile", "--norc", "-eo", "pipefail", "-c", script],
                        cwd=root, env=dict(os.environ, ECS_BUILD_JOBS="2", ECS_PROFILE="ecs", ECS_COMPONENTS="web",
                                          ECS_OPTIMIZATION="speed", RUNNER_TEMP=str(root / "runner-temp")),
                        text=True, capture_output=True, timeout=10,
                    )
                    self.assertEqual(result.returncode, build_status, result.stdout + result.stderr)
                    self.assertTrue((root / "runner-temp/ecs-reports/ecs-time.txt").is_file())
                    if monitor_fails:
                        self.assertIn("::warning::ECS resource monitor", result.stdout)
                    else:
                        report = json.loads((root / "runner-temp/ecs-reports/ecs-resources.json").read_text())
                        self.assertTrue(report["complete"])

    def test_selection_matrix_and_preview_requirements(self):
        defaults = {"package_profile": "ecs", "publish_preview": False}
        for profile, names in (
            ("ecs", "chain_runtime,game_launcher,session_worker,game_client,web,skills"),
            ("ecs-lite", "chain_runtime,game_launcher,session_worker,game_client"),
            ("full", "chain_runtime,game_launcher,session_worker,game_client,web,skills"),
        ):
            plan = ecs.dispatch_plan(dict(defaults, package_profile=profile, include_web=False))
            self.assertEqual(plan["components"], names)
            self.assertTrue(plan["smoke"])
            self.assertEqual(plan["preview"], profile != "ecs-lite")
        for mask in range(1 << len(ecs.ALL)):
            flags = {"include_" + name: bool(mask & (1 << i)) for i, name in enumerate(ecs.ALL)}
            inputs = dict(defaults, package_profile="custom", **flags)
            if not mask:
                with self.assertRaises(ValueError):
                    ecs.dispatch_plan(inputs)
                continue
            names = [key[8:] for key, include in flags.items() if include]
            plan = ecs.dispatch_plan(inputs)
            self.assertEqual(plan["components"], ",".join(names))
            self.assertEqual(plan["web"], "web" in names)
            self.assertEqual(plan["native"], bool(set(names) & set(ecs.PACKAGES)))
            self.assertEqual(plan["smoke"], set(ecs.CORE) <= set(names))
            self.assertEqual(plan["standard_programs"], set(ecs.PACKAGES).intersection(names) == set(ecs.CORE))
            if plan["native"]:
                args = argparse.Namespace(bazel="bazel", jobs=4, native_optimization="speed", package_profile="custom")
                binaries = ["oasis7_" + n for n in names if n in ecs.PACKAGES]
                command = ecs.bazel_command(args, binaries, Path("stage"))
                self.assertEqual([command[i + 1] for i, v in enumerate(command) if v == "--target"], binaries)
                self.assertNotIn("--hosted", command)
                self.assertNotIn("cold_entry_probe", command)
                self.assertNotIn("--features", command)
            if set(ecs.PRESETS["ecs"]) <= set(names):
                self.assertTrue(ecs.dispatch_plan(dict(inputs, publish_preview=True))["preview"])
            else:
                with self.assertRaisesRegex(ValueError, "Preview requires"):
                    ecs.dispatch_plan(dict(inputs, publish_preview=True))
        self.assertTrue(ecs.dispatch_plan(dict(defaults, publish_preview=True))["preview"])
        for profile, parts in [("invalid", []), ("custom", ["oops"]), ("custom", ["viewer_live"]), ("custom", ["local_server"]), ("custom", ["web", "web"]),
                               ("ecs", ["web"]), ("full", ecs.CORE)]:
            with self.assertRaises(ValueError):
                ecs.selection(profile, parts)

    def test_hosted_is_explicit_and_keeps_cold_entry_without_preview_or_workspace_cache(self):
        inputs = dict(package_profile="ecs-hosted", include_session_worker=True,
                      include_web=True, publish_preview=False)
        plan = ecs.dispatch_plan(inputs)
        self.assertEqual(plan, dict(components="chain_runtime,game_launcher,session_worker,game_client",
                                    native=True, web=False, smoke=True, preview=False, standard_programs=False))
        with self.assertRaisesRegex(ValueError, "Preview requires"):
            ecs.dispatch_plan(dict(inputs, publish_preview=True))
        with self.assertRaisesRegex(ValueError, "does not match"):
            ecs.selection("ecs-hosted", [*ecs.CORE, "session_worker"])
        for profile in ("ecs", "ecs-lite"):
            self.assertTrue(ecs.dispatch_plan(dict(inputs, package_profile=profile))["standard_programs"])

    def test_reject_mislabeled_compiled_viewer(self):
        binary = Path("/build/oasis7_session_worker")
        banner = "ECS hosted Viewer requires authenticated World Service"
        for hosted in (True, False):
            def help_text(command, **_):
                profile = command[1]
                return f"Usage: oasis7_session_worker {profile} [options]\n" + (banner if hosted else "")

            with patch.object(subprocess, "check_output", side_effect=help_text) as invocation:
                ecs.check_viewer_mode(binary, hosted)
                self.assertEqual([call.args[0] for call in invocation.call_args_list], [
                    [str(binary), "--supervised", "--help"],
                ])
                with self.assertRaisesRegex(ValueError, "compiled Viewer mode"):
                    ecs.check_viewer_mode(binary, not hosted)
            with patch.object(subprocess, "check_output", return_value=banner):
                with self.assertRaisesRegex(ValueError, "compiled Viewer mode"):
                    ecs.check_viewer_mode(binary, hosted)

    def test_workflow_hosted_profile_and_refusal(self):
        workflow = (ROOT / ".github/workflows/ecs-packages.yml").read_text()
        self.assertIn("options: [ecs, ecs-lite, ecs-hosted, full, custom]", workflow)
        self.assertIn("if: inputs.package_profile == 'ecs-hosted'", workflow)
        self.assertIn("formal Viewer requires authenticated world service configuration", workflow)
        self.assertIn('timeout 10 "$server" --supervised', workflow)
        self.assertIn("for legacy in connect diagnose --profile=viewer", workflow)
        self.assertIn("for profile in implicit explicit", workflow)
        self.assertIn("args+=(--profile=local)", workflow)
        self.assertIn("ECS hosted Viewer requires authenticated World Service", workflow)
        self.assertIn("ECS hosted Viewer cannot start a local world", workflow)
        self.assertIn("session requires a Launcher supervision pipe", workflow)
        self.assertIn(r'child.stdin.write(b"OASIS7_SESSION_V1\n")', workflow)
        self.assertNotIn("include_viewer_live", workflow)
        self.assertNotIn("oasis7_viewer_live", workflow)

    def test_size_is_explicit_and_keeps_the_smoke_matrix(self):
        inputs = dict(native_optimization="size", publish_preview=False)
        for profile in ecs.PRESETS:
            plan = ecs.dispatch_plan(dict(inputs, package_profile=profile))
            self.assertTrue(plan["smoke"])
            self.assertFalse(plan["standard_programs"])
            self.assertFalse(plan["preview"])
            with self.assertRaisesRegex(ValueError, "Preview requires"):
                ecs.dispatch_plan(dict(inputs, package_profile=profile, publish_preview=True))
        flags = {"include_" + name: name == "web" for name in ecs.ALL}
        custom = dict(inputs, package_profile="custom", **flags)
        with self.assertRaisesRegex(ValueError, "native program"):
            ecs.dispatch_plan(custom)
        self.assertFalse(ecs.dispatch_plan(dict(custom, include_game_client=True))["smoke"])
        with self.assertRaisesRegex(ValueError, "unknown native optimization"):
            ecs.dispatch_plan(dict(custom, native_optimization="invalid"))

    def test_native_size_config_and_workflow(self):
        workflow = (ROOT / ".github/workflows/ecs-packages.yml").read_text()
        self.assertIn("options: [speed, size]", workflow)
        self.assertIn("default: speed", workflow)
        self.assertIn("options: ['1', '2', '4']", workflow)
        self.assertIn("default: '4'", workflow)
        self.assertIn("ECS_BUILD_JOBS: ${{ inputs.native_build_jobs || '4' }}", workflow)
        self.assertEqual(workflow.count('--bazel "$RUNNER_TEMP/bazel" --jobs "$ECS_BUILD_JOBS"'), 2)
        self.assertEqual(workflow.count('--native-optimization "$ECS_OPTIMIZATION"'), 3)
        for pkg in ecs.ECS_ORCHESTRATION_OPT2_PACKAGES:
            self.assertTrue((ROOT / "crates" / pkg / "Cargo.toml").is_file(), pkg)
        for hot_pkg in (
            "oasis7_runtime_kernel",
            "oasis7_distfs",
            "oasis7_client_storage",
            "oasis7_protected_bft",
            "oasis7_wasm_executor",
            "pixel_world_bridge",
            "oasis7_viewer_codec",
        ):
            self.assertNotIn(hot_pkg, ecs.ECS_ORCHESTRATION_OPT2_PACKAGES)

        for optimization in ecs.OPTIMIZATIONS:
            args = argparse.Namespace(bazel="/runner/bazel", jobs=4, native_optimization=optimization,
                                      package_profile="ecs-lite")
            main = ecs.bazel_command(args, ecs.BINS, Path("stage"))
            probe = ecs.bazel_command(args, ["cold_entry_probe"], Path("stage"))
            self.assertEqual(main[:main.index("--target")], probe[:probe.index("--target")])
            self.assertEqual(main[main.index("--optimization") + 1], optimization)
            self.assertEqual(probe[-2:], ["--target", "cold_entry_probe"])
            with self.assertRaises(ValueError):
                ecs.bazel_command(args, [*ecs.BINS, "cold_entry_probe"], Path("stage"))

    def test_independent_probe_is_explicit_and_never_reads_cargo_output(self):
        with tempfile.TemporaryDirectory() as directory:
            parent = Path(directory)
            source = parent / "cold_entry_probe"
            source.write_bytes(b"probe-binary")
            source.chmod(0o755)
            out = parent / "delivery/cold_entry_probe"
            argv = ["package-ecs.py", "cold-entry-probe", "--out", str(out),
                    "--bazel", "/runner/bazel", "--jobs", "1", "--native-optimization", "size"]
            with patch.object(sys, "argv", argv), patch.dict(os.environ, OASIS7_ECS_VIEWER_MODE="hosted",
                    RUSTC_WORKSPACE_WRAPPER="bad", AWS_ACCESS_KEY_ID="bad", CARGO_TARGET_DIR="stale"), \
                    patch.object(subprocess, "run", side_effect=fake_bazel(parent)) as call:
                ecs.main()
                self.assertEqual(out.read_bytes(), b"probe-binary")
                with self.assertRaises(FileExistsError):
                    ecs.main()
            call.assert_called_once()
            command = call.call_args.args[0]
            self.assertEqual(command[4:10], ["--bazel", "/runner/bazel", "--jobs", "1", "--optimization", "size"])
            self.assertEqual(command[-2:], ["--target", "cold_entry_probe"])
            self.assertNotIn("--hosted", command)
            for key in ["OASIS7_ECS_VIEWER_MODE", "RUSTC_WORKSPACE_WRAPPER", "AWS_ACCESS_KEY_ID", "CARGO_TARGET_DIR"]:
                self.assertNotIn(key, call.call_args.kwargs["env"])

    def test_failed_build_and_unsafe_inventory_never_publish_a_stage(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            name = "oasis7_game_client"
            source = root / name
            source.write_bytes(b"fixture")
            source.chmod(0o755)
            out = root / "stage"
            argv = ["ecs", "native", "--package-profile", "custom", "--components", "game_client", "--out", str(out)]
            for failure in ("build", "foreign", "alias", "extra", "mode"):
                def execute(command, **kwargs):
                    if failure == "build":
                        raise subprocess.CalledProcessError(7, command)
                    result = fake_bazel(root)(command, **kwargs)
                    file = Path(json.loads(result.stdout)[name])
                    if failure == "foreign":
                        result.stdout = json.dumps({name: str(source)})
                    elif failure == "alias":
                        file.unlink()
                        file.symlink_to(source)
                    elif failure == "extra":
                        (file.parent / "extra").touch()
                    else:
                        file.chmod(0o777)
                    return result
                with self.subTest(failure=failure), patch.object(sys, "argv", argv), \
                        patch.object(subprocess, "check_output", return_value="a" * 40), \
                        patch.object(subprocess, "run", side_effect=execute) as call:
                    with self.assertRaises(subprocess.CalledProcessError if failure == "build" else ValueError):
                        ecs.main()
                    call.assert_called_once()
                    self.assertFalse(out.exists())

    def test_bazel_serializes_chain_after_worker_and_never_exports_on_failure(self):
        spec = importlib.util.spec_from_file_location("ecs_bazel", ROOT / "scripts/governance/bazel/ecs.py")
        builder = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(builder)
        chain, worker, client = "oasis7_chain_runtime", "oasis7_session_worker", "oasis7_game_client"
        labels = {name: "//bin:" + name for name in (chain, worker, client)}
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for targets in ([chain], [worker, client], [chain, worker], [chain, worker, client]):
                selected = {key: labels[key] for key in targets}
                split = chain in targets and worker in targets
                with patch.object(builder, "execute_build") as run:
                    builder.build_selected(root, selected, jobs=4, bazel="/pinned/bazel")
                self.assertEqual(run.call_count, 2 if split else 1)
                commands = [call.args[0] for call in run.call_args_list]
                self.assertIn("--jobs=2", commands[0])
                if split:
                    self.assertNotIn(labels[chain], commands[0])
                    self.assertIn("--jobs=1", commands[1])
                    self.assertEqual(commands[1][-1], labels[chain])
                self.assertCountEqual([s for cmd in commands for s in cmd if s.startswith("//")],
                                      list(selected.values()))
            args = argparse.Namespace(action="build", target=list(labels), jobs=2, bazel="bazel")
            failure = subprocess.CalledProcessError(7, "bazel")
            for phases in ([failure], [None, failure]):
                with patch.object(subprocess, "check_output", return_value="bazel 9.3.3"), \
                        patch.object(builder, "execute_build", side_effect=phases) as run, \
                        patch.object(builder, "export_outputs") as export:
                    with self.assertRaises(subprocess.CalledProcessError):
                        builder.run_bazel(args, root, labels)
                    self.assertEqual(run.call_count, len(phases))
                    export.assert_not_called()

    def test_bazel_r2_channel_and_probe(self):
        def load(name):
            spec = importlib.util.spec_from_file_location(name, ROOT / f"scripts/governance/bazel/{name}.py")
            module = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(module)
            return module

        builder, cache = load("ecs"), load("r2")
        trusted = dict(GITHUB_JOB="native-trusted", GITHUB_REF="refs/heads/main",
                       GITHUB_REF_PROTECTED="true", GITHUB_REPOSITORY="nil-studio/oasis7",
                       OASIS7_ECS_BAZEL_CACHE="write")
        for key, value in (("GITHUB_JOB", "native"), ("GITHUB_REF", "refs/pull/1/merge"),
                           ("GITHUB_REF_PROTECTED", "false"), ("GITHUB_REPOSITORY", "fork/oasis7"),
                           ("OASIS7_ECS_BAZEL_CACHE", "https://other.invalid")):
            with patch.dict(os.environ, {**trusted, key: value}, clear=True):
                self.assertNotIn("--remote", " ".join(builder.bazel_args("build", ["//:a"])))
        for mode in ("write", "read"):
            with patch.dict(os.environ, {**trusted, "OASIS7_ECS_BAZEL_CACHE": mode}, clear=True):
                args = builder.bazel_args("build", ["//:a"])
                self.assertIn("--remote_cache=grpc://bazelcache:9092", args)
                self.assertIn("--remote_download_outputs=all", args)
                self.assertIn("--remote_verify_downloads", args)
                self.assertIn("--remote_upload_local_results=" + str(mode == "write").lower(), args)
                self.assertNotIn("--remote", " ".join(builder.bazel_args("query", ["//:a"])))
        with patch.object(cache.socket, "create_connection", return_value=unittest.mock.MagicMock()):
            for mode, responses, expected in (
                ("write", [(404, b""), (200, b"")], "cold"),
                ("write", [(404, b""), (403, b"")], "rejected"),
                ("read", [(404, b"")], "cold"),
                ("read", [(200, cache.WITNESS)], "warm"),
                ("write", [(200, b"corrupt")], "invalid"),
                ("read", [(403, b"")], "unavailable"),
            ):
                with patch.object(cache, "request", side_effect=responses) as request:
                    self.assertEqual(cache.probe(mode), expected)
                    self.assertEqual([c.args[0] for c in request.call_args_list],
                                     ["GET", "PUT"] if len(responses) == 2 else ["GET"])
        with tempfile.TemporaryDirectory() as directory:
            env = Path(directory) / "job"
            with patch("sys.stdout", io.StringIO()), patch.dict(os.environ, GITHUB_ENV=str(env)), patch.object(cache, "probe", side_effect=[
                TimeoutError(), "invalid", "rejected", "unavailable", "warm"
            ]):
                for _ in range(4):
                    cache.main("write")
                    self.assertFalse(env.exists())
                cache.main("read")
                self.assertEqual(env.read_text(), "OASIS7_ECS_BAZEL_CACHE=read\n")
            events = Path(directory) / "events"
            events.write_text(json.dumps({"buildMetrics": {"actionSummary": {"runnerCount": [
                {"name": "remote cache hit", "count": 75}, {"name": "action cache hit", "count": 982},
                {"name": "disk cache hit", "count": 6}, {"name": "secret", "count": 49}]}}}))
            self.assertEqual(builder.build_counters(events), {"remoteCacheHits": 75, "localCacheHits": 988})
        with patch.object(cache.http.client, "HTTPConnection") as conn:
            response = conn.return_value.getresponse.return_value
            response.status = 200
            response.read.return_value = b"bazel_remote_s3_cache_hits 18\nbazel_remote_s3_cache_misses 2\nprivate"
            self.assertEqual(cache.counters(), (18, 2))
            conn.return_value.close.assert_called_once()

    def test_bazel_weighted_hits_and_evidence(self):
        spec = importlib.util.spec_from_file_location("ecs_bazel", ROOT / "scripts/governance/bazel/ecs.py")
        builder = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(builder)
        metrics = builder.metrics_module()

        def spawn(output, seconds, runner="processwrapper-sandbox"):
            return {
                "runner": runner, "cacheHit": runner.endswith(" cache hit"), "exitCode": 0,
                "mnemonic": "Rustc", "listedOutputs": [output, "private.out"],
                "metrics": {"totalTime": seconds}, "targetLabel": "//crates/oasis7_client_api:lib",
                "commandArgs": ["--private"], "environmentVariables": [{"value": "private"}],
                "inputs": [{"path": "private"}],
            }

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "crates/oasis7_client_api").mkdir(parents=True)
            native = "bazel-native.json"
            cold, warm = root / "cold", root / "warm"
            cold.mkdir()
            warm.mkdir()

            def build(folder, log, *, targets=("oasis7_game_client",)):
                path = folder / native
                path.unlink(missing_ok=True)

                def run(command, **kwargs):
                    events = Path(command[-1].split("=", 1)[1])
                    spawns = Path(command[-2].split("=", 1)[1])
                    self.assertIn("--noexecution_log_sort", command)
                    self.assertTrue(command[-2].startswith("--execution_log_json_file="))
                    self.assertEqual(events.parent, spawns.parent)
                    self.assertNotIn(folder, spawns.parents)
                    events.write_text('{"buildMetrics":\n' + json.dumps({"buildMetrics": {
                        "timingMetrics": {"criticalPathTime": "9.001234567s"},
                        "actionSummary": {"runnerCount": [
                            {"name": "processwrapper-sandbox", "count": 1},
                            {"name": "worker", "count": 2},
                            {"name": "internal", "count": 31},
                            {"name": "private", "count": 100},
                        ]}}}))
                    spawns.write_text(log if isinstance(log, str) else
                                      "".join(json.dumps(row, indent=2) for row in log))
                    return subprocess.CompletedProcess(command, 0)

                with patch.dict(os.environ, OASIS7_ECS_REPORT_DIR=str(folder)), \
                        patch.object(subprocess, "run", side_effect=run), \
                        patch("sys.stderr", io.StringIO()) as err:
                    builder.execute_build(["bazel", "build", "--remote_cache=grpc://bazelcache:9092"],
                                          root, targets)
                self.assertNotIn("private", path.read_text() + err.getvalue())
                self.assertNotIn('"actions":', err.getvalue())
                report = json.loads(path.read_text())
                self.assertEqual(report["criticalPathMs"], 9001)
                self.assertEqual(report["localExecutions"], 3)
                return report["spawns"]

            def compare():
                return metrics.compare(cold / native, warm / native)

            slow, fast = spawn("slow", "9s"), spawn("fast", "1s")
            fast["commandArgs"] = ["private" * 16_384]
            local = spawn("reuse", "2s")
            remote = "remote cache hit"
            baseline = build(cold, [slow, fast, local])
            self.assertEqual(baseline["timedLocalMs"], 12000)
            self.assertEqual(baseline["expensive"][0]["crate"], "oasis7_client_api")
            self.assertEqual(baseline["expensive"][0]["ms"], 9000)
            self.assertEqual(metrics.compare(cold / native, cold / native)["weightedRemoteFraction"], 0)
            self.assertEqual(compare()["status"], "unavailable")
            hits = [spawn(name, "0.020s", remote) for name in ("slow", "fast", "reuse")]
            build(warm, hits)
            self.assertEqual(compare()["weightedRemoteFraction"], 1)
            self.assertEqual(compare()["baselineCostCoverage"], 1)
            self.assertEqual(compare()["actionCoverage"], 1)
            partial = build(warm, [slow, hits[1], spawn("reuse", "0s", "disk cache hit"),
                                   spawn("new", "0.01s", remote), spawn("unknown", "1s", "private")])
            self.assertEqual(partial["unknown"], 1)
            self.assertEqual(partial["local"], 1)
            self.assertEqual(partial["remote"], 2)
            result = compare()
            self.assertEqual(result["remoteFraction"], 0.666667)
            self.assertEqual(result["actionCoverage"], 0.666667)
            self.assertEqual(result["remoteBaselineMs"], 1000)
            self.assertEqual(result["matchedBaselineMs"], 10000)
            self.assertEqual(result["weightedRemoteFraction"], 0.1)
            self.assertEqual(result["baselineCostCoverage"], 0.833333)

            ambiguous = build(warm, [hits[0], slow, hits[1], hits[1], None, {}])
            self.assertEqual(ambiguous["duplicates"], 2)
            self.assertEqual(ambiguous["invalid"], 2)
            self.assertIsNone(compare()["weightedRemoteFraction"])
            self.assertIsNone(compare()["remoteFraction"])
            build(warm, hits, targets=("oasis7_chain_runtime",))
            self.assertEqual(compare()["status"], "different_targets")
            build(warm, [spawn("slow", "1s", "action cache hit")])
            self.assertEqual(compare()["status"], "no_matched_cost")
            build(warm, hits)
            build(cold, [spawn("slow", "private"), spawn("fast", "0s")])
            self.assertIsNone(compare()["weightedRemoteFraction"])
            self.assertIsNone(compare()["baselineCostCoverage"])
            self.assertEqual(build(cold, json.dumps(slow) + '{"private":')['status'], "invalid")
            self.assertEqual(compare()["status"], "unavailable")
            (cold / native).write_text("[]")
            self.assertEqual(compare()["status"], "unavailable")
            (cold / native).write_text("not json")
            self.assertEqual(compare()["status"], "unavailable")
            self.assertEqual(set(root.iterdir()), {cold, warm, root / "crates"})

    def test_bazel_metrics_failure_never_masks_exit_status(self):
        spec = importlib.util.spec_from_file_location("ecs_bazel", ROOT / "scripts/governance/bazel/ecs.py")
        builder = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(builder)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            with patch.dict(os.environ, OASIS7_ECS_REPORT_DIR=str(root)), \
                    patch.object(builder, "metrics_module", side_effect=RuntimeError("private")), \
                    patch.object(subprocess, "run") as run, patch("sys.stderr", io.StringIO()) as err:
                command = ["bazel", "build"]
                run.return_value = subprocess.CompletedProcess(command, 0)
                builder.execute_build(command, root / "workspace", {})
                run.return_value = subprocess.CompletedProcess(command, 42)
                with self.assertRaises(subprocess.CalledProcessError) as failure:
                    builder.execute_build(command, root / "workspace", {})
                self.assertEqual(failure.exception.returncode, 42)
                self.assertNotIn("private", err.getvalue())
                self.assertEqual(list(root.iterdir()), [])

    def test_bazel_reports_only_projected_metrics_and_preserves_failure(self):
        spec = importlib.util.spec_from_file_location("ecs_bazel", ROOT / "scripts/governance/bazel/ecs.py")
        builder = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(builder)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            reports = root / "reports"
            reports.mkdir()
            for status, kind, target in [(0, "native", "oasis7_game_client"), (7, "probe", "cold_entry_probe"),
                                         (0, "chain", "oasis7_chain_runtime")]:
                def execute(command, **kwargs):
                    events = Path(command[-1].split("=", 1)[1])
                    self.assertNotIn(reports, events.parents)
                    events.write_text(json.dumps({"buildMetrics": {
                        "actionSummary": {"actionsCreated": "36", "actionsExecuted": 17, "secret": "private"},
                        "timingMetrics": {"wallTimeInMs": "123", "cpuTimeInMs": "private"},
                        "environment": "private",
                    }}))
                    return subprocess.CompletedProcess(command, status)
                with patch.dict(os.environ, OASIS7_ECS_REPORT_DIR=str(reports)), \
                        patch.object(subprocess, "run", side_effect=execute):
                    if status:
                        with self.assertRaises(subprocess.CalledProcessError) as failure:
                            builder.execute_build(["bazel", "build"], root / "workspace", {target})
                        self.assertEqual(failure.exception.returncode, status)
                    else:
                        builder.execute_build(["bazel", "build"], root / "workspace", {target},
                                              chain_stage=kind == "chain")
                data = json.loads((reports / f"bazel-{kind}.json").read_text())
                self.assertEqual(data.pop("spawns"), {"status": "missing"})
                self.assertRegex(data.pop("scope"), "^[a-f0-9]{64}$")
                self.assertGreaterEqual(data.pop("elapsed_ms"), 0)
                self.assertEqual(data, {"schema": 1, "exit_code": status, "targets": 1, "actionsCreated": 36,
                                        "actionsExecuted": 17, "wallTimeInMs": 123})
                self.assertEqual(list(root.iterdir()), [reports])

    def test_selected_native_and_assembly_payloads(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            target = root / "target/ecs"
            target.mkdir(parents=True)
            for key in ecs.PACKAGES:
                binary = target / ("oasis7_" + key)
                binary.write_bytes(b"native fixture")
                binary.chmod(0o755)
            fixture = root / "source"
            (fixture / "scripts").mkdir(parents=True)
            for name in ("viewer-web-dist-contract.sh", *ecs.UPDATER_SCRIPTS):
                shutil.copy2(ROOT / "scripts" / name, fixture / "scripts" / name)
            contract = 'set -euo pipefail; source "$1/scripts/viewer-web-dist-contract.sh"; '
            web = root / "web"
            web.mkdir()
            for name in subprocess.check_output(
                ["bash", "-c", contract + "viewer_web_dist_required_files", "ecs-test", str(fixture)],
                text=True,
            ).splitlines():
                asset = web / name
                asset.parent.mkdir(parents=True, exist_ok=True)
                asset.write_bytes(b"Viewer")
            subprocess.check_call(
                ["bash", "-c", contract + 'viewer_web_dist_write_delivery_manifest "$1" "$2"', "ecs-test", str(fixture), str(web)]
            )

            def invoke(mode, out, profile, components, *stages):
                args = ["ecs", mode, "--out", str(out), "--package-profile", profile, *stages]
                if components:
                    args.extend(["--components", components])
                # Existing packages must ignore an inherited hosted selector.
                inherited = "" if profile == "ecs-hosted" else "hosted"

                def command_output(command, **_):
                    if command[0] == "git":
                        return "a" * 40
                    self.assertEqual(mode, "native")
                    banner = "ECS hosted Viewer requires authenticated World Service" if profile == "ecs-hosted" else ""
                    return f"Usage: oasis7_session_worker {command[1]} [options]\n{banner}"

                with patch.object(ecs, "ROOT", fixture), \
                        patch.object(sys, "argv", args), patch.dict(os.environ, OASIS7_ECS_VIEWER_MODE=inherited,
                                                                 RUNNER_TEMP=str(root),
                                                                 CARGO_TARGET_DIR=str(target.parent)), \
                        patch.object(subprocess, "check_output", side_effect=command_output), \
                        patch.object(ecs.compatibility, "source_evidence", return_value={}), \
                        patch.object(ecs.skills, "source_files", return_value={"SKILL.md": b"sample"}), \
                        patch.object(subprocess, "run", side_effect=fake_bazel(target)) as build:
                    ecs.main()
                    self.assertEqual(build.call_count, int(mode == "native"))
                    if mode == "native":
                        command = build.call_args.args[0]
                        self.assertEqual("--hosted" in command, profile == "ecs-hosted")
                        self.assertNotIn("OASIS7_ECS_VIEWER_MODE", build.call_args.kwargs["env"])
                        self.assertEqual(command[command.index("--optimization") + 1],
                                         "size" if "--native-optimization" in stages else "speed")

            expected_deployment = {*ecs.UPDATER_SCRIPTS, "ecs-skill-release.py"}
            for i, (profile, components) in enumerate([
                ("full", None), ("ecs-lite", None), ("custom", "web"), ("custom", "skills"),
                ("custom", "session_worker"), ("custom", "game_client,web"), ("custom", "web,skills"),
                ("ecs-hosted", None),
            ]):
                names = ecs.selection(profile, components.split(",") if components else None)
                bins = ["oasis7_" + name for name in names if name in ecs.PACKAGES]
                stage, out = root / f"stage{i}", root / f"bundle{i}"
                stages = []
                if bins:
                    invoke("native", stage, profile, components)
                    self.assertEqual({p.name for p in stage.iterdir()}, {*bins, "native.json"})
                    stages.extend(["--native", str(stage)])
                if "web" in names:
                    stages.extend(["--web", str(web)])
                invoke("assemble", out, profile, components, *stages)
                identity = json.loads((out / "manifest.json").read_text())
                self.assertEqual(identity["package_profile"], profile)
                self.assertEqual(identity.get("viewer_mode"), "hosted" if profile == "ecs-hosted" else None)
                if profile == "ecs-hosted":
                    self.assertIn("package_profile=ecs-hosted\n", (out / "BUILDINFO").read_text())
                    with self.assertRaisesRegex(ValueError, "identity mismatch"):
                        invoke("assemble", root / "wrong-lite", "ecs-lite", None, "--native", str(stage))
                    with self.assertRaisesRegex(ValueError, "identity mismatch"):
                        invoke("assemble", root / "wrong-hosted", "ecs-hosted", None, "--native", str(root / "stage1"))
                    retired = stage / "oasis7_service_gateway"
                    retired.symlink_to("missing")
                    with self.assertRaisesRegex(ValueError, "unexpected ECS native stage inventory"):
                        invoke("assemble", root / "mixed-retired", profile, None, "--native", str(stage))
                    retired.unlink()
                    manifest = json.loads((stage / "native.json").read_text())
                    del manifest["viewer_mode"]
                    (stage / "native.json").write_text(json.dumps(manifest))
                    with self.assertRaisesRegex(ValueError, "Viewer identity mismatch"):
                        invoke("assemble", root / "missing-mode", "ecs-hosted", None, "--native", str(stage))
                self.assertEqual(identity["components"], list(names))
                self.assertEqual(identity["binaries"], bins)
                self.assertEqual({p.name for p in (out / "bin").glob("*")}, set(bins))
                self.assertEqual((out / "web-dist/index.html").exists(), "web" in names)
                self.assertEqual((out / "web-dist/skills").exists(), "skills" in names)
                if "skills" in names:
                    skill_manifest = json.loads((out / "web-dist/skills/oasis7-play/manifest.json").read_text())
                    if "game_client" in names:
                        cb = out / "bin/oasis7_game_client"
                        self.assertEqual(skill_manifest["client_downloads"], {"linux-x64": {
                            "asset": ecs.skills.CLIENT_ASSET_LINUX_X64, "url": ecs.skills.client_download_url("a" * 40),
                            "bytes": cb.stat().st_size, "sha256": ecs.digest(cb)}})
                    else:
                        self.assertNotIn("client_downloads", skill_manifest)
                self.assertEqual({p.name for p in (out / "deployment").iterdir()}, expected_deployment)
                self.assertEqual((out / "compatibility-inputs.json").exists(), set(ecs.PRESETS["ecs"]) <= set(names))
                self.assertEqual((out / "web-dist").exists(), bool({"web", "skills"} & set(names)))
            for profile in ("ecs-lite", "ecs-hosted"):
                option = ["--native-optimization", "size"]
                compact_stage = root / f"{profile}-size-stage"
                compact_out = root / f"{profile}-size"
                invoke("native", compact_stage, profile, None, *option)
                native = ["--native", str(compact_stage)]
                invoke("assemble", compact_out, profile, None, *native, *option)
                manifest = json.loads((compact_out / "manifest.json").read_text())
                self.assertEqual(manifest["native_optimization"], "size")
                self.assertEqual(manifest["package_profile"], profile)
                self.assertIn("native_optimization=size\n", (compact_out / "BUILDINFO").read_text())
                with self.assertRaisesRegex(ValueError, "optimization mismatch"):
                    invoke("assemble", root / f"{profile}-wrong", profile, None, *native)
            with self.assertRaisesRegex(ValueError, "optimization mismatch"):
                invoke("assemble", root / "wrong-size", "ecs-lite", None, "--native", str(root / "stage1"), *option)
            with self.assertRaisesRegex(ValueError, "identity mismatch"):
                invoke("assemble", root / "mixed", "ecs", None, "--native", str(root / "stage1"), "--web", str(web))
            (web / "skills").mkdir()
            with self.assertRaisesRegex(ValueError, "ECS-owned"):
                invoke("assemble", root / "stale", "custom", "web", "--web", str(web))

    def test_build_assembly_and_rejection(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            target = root / "target/ecs"
            target.mkdir(parents=True)
            for name in ecs.BINS:
                (target / name).write_bytes(b"ELF fixture")
                (target / name).chmod(0o755)
            fixture = root / "source"
            (fixture / "scripts").mkdir(parents=True)
            for name in ("viewer-web-dist-contract.sh", *ecs.UPDATER_SCRIPTS):
                shutil.copy2(ROOT / "scripts" / name, fixture / "scripts" / name)
            contract = 'set -euo pipefail; source "$1/scripts/viewer-web-dist-contract.sh"; '
            stage, web = root / "native", root / "web"
            web.mkdir()
            (web / "index.html").write_text("<html>Viewer</html>")
            (web / "viewer-optional-payload").mkdir()
            (web / "viewer-optional-payload/payload.wasm").write_bytes(b"wasm")
            for name in subprocess.check_output(
                ["bash", "-c", contract + "viewer_web_dist_required_files", "ecs-test", str(fixture)],
                text=True,
            ).splitlines():
                path = web / name
                path.parent.mkdir(parents=True, exist_ok=True)
                if not path.exists():
                    path.write_bytes(b"canonical asset")
            def seal():
                subprocess.check_call(["bash", "-c", contract + 'viewer_web_dist_write_delivery_manifest "$1" "$2"',
                                       "ecs-test", str(fixture), str(web)])
            seal()
            def command_output(command, **_):
                if command[0] == "git":
                    return "a" * 40
                return f"Usage: oasis7_session_worker {command[1]} [options]"

            with patch.object(subprocess, "check_output", side_effect=command_output), patch.dict(os.environ, {"CARGO_TARGET_DIR": str(target.parent), "RUSTC_WRAPPER": "wrong"}), patch.object(subprocess, "run", side_effect=fake_bazel(target)) as build:
                with patch.object(sys, "argv", ["ecs", "native", "--out", str(stage)]):
                    ecs.main()
                command = build.call_args.args[0]
                self.assertEqual([command[i + 1] for i, arg in enumerate(command) if arg == "--target"], list(ecs.BINS))
                self.assertNotIn("RUSTC_WRAPPER", build.call_args.kwargs["env"])
                self.assertNotIn("CARGO_TARGET_DIR", build.call_args.kwargs["env"])
                self.assertEqual(command[4:10], ["--bazel", "bazel", "--jobs", "4", "--optimization", "speed"])
            original = (stage / "native.json").read_text()
            self.assertEqual(json.loads(original)["profile"], "ecs")

            def assemble(output, *extra):
                with patch.object(ecs, "ROOT", fixture), patch.object(ecs.compatibility, "source_evidence", return_value={"schema_version": 1, "source_sha": "a" * 40, "fixture": "proof independently tested by compatibility tests"}), patch.object(ecs.skills, "source_files", return_value={name: (ROOT / "skills/oasis7-play" / name).read_bytes() for name in ("SKILL.md", "references/identity-entry.md")}), patch.object(subprocess, "check_output", return_value="a" * 40), patch.object(sys, "argv", ["ecs", "assemble", "--native", str(stage), "--web", str(web), "--out", str(output), *extra]), patch.object(subprocess, "run", side_effect=AssertionError("assembly must not compile")):
                    ecs.main()

            out = root / "bundle"
            assemble(out)
            self.assertEqual(set(path.name for path in (out / "bin").iterdir()), set(ecs.BINS))
            self.assertIn("profile=ecs\n", (out / "BUILDINFO").read_text())
            self.assertTrue((out / "web-dist/viewer-optional-payload/payload.wasm").is_file())
            skill = out / "web-dist/skills/oasis7-play"
            self.assertEqual((skill / "SKILL.md").read_bytes(), (ROOT / "skills/oasis7-play/SKILL.md").read_bytes())
            skill_manifest = json.loads((skill / "manifest.json").read_text())
            self.assertEqual(skill_manifest["source"], "a" * 40)
            cb, expected_url = out / "bin/oasis7_game_client", f"https://github.com/nil-studio/oasis7/releases/download/game-client-{'a' * 12}/oasis7_game_client-linux-x64"
            self.assertEqual(skill_manifest["client_downloads"], {"linux-x64": {"asset": "oasis7_game_client-linux-x64", "url": expected_url, "bytes": cb.stat().st_size, "sha256": ecs.digest(cb)}})
            self.assertIn(expected_url, (out / "web-dist/skills/index.html").read_text())
            self.assertTrue((skill / "references/identity-entry.md").is_file())
            _, pub = ecs.skills.checked_release(out, "a" * 40)
            self.assertFalse(any("oasis7_game_client" in u or "bin/" in str(p) for u, p in pub.items()))
            self.assertNotIn("oasis7_game_client", ecs.skills.nginx_config(pub).decode())
            installer_spec = importlib.util.spec_from_file_location("bundled_installer", out / "deployment/ecs-preview-install.py")
            bundled_installer = importlib.util.module_from_spec(installer_spec)
            installer_spec.loader.exec_module(bundled_installer)
            self.assertEqual(set(ecs.UPDATER_SCRIPTS), {"ecs-preview-install.py", *bundled_installer.FILES})
            self.assertEqual({p.name for p in (out / "deployment").iterdir()}, {*ecs.UPDATER_SCRIPTS, "ecs-skill-release.py"})
            for script in (out / "deployment").iterdir():
                self.assertEqual(script.stat().st_mode & 0o7022, 0)
            self.assertEqual((out / "deployment/ecs-skill-release.py").read_bytes(),
                             (out / "deployment/package-ecs-skills.py").read_bytes())
            isolated = subprocess.run(
                [sys.executable, "-I", "-c",
                 "import importlib.util, pathlib, sys; "
                 "p = pathlib.Path(sys.argv[1]); "
                 "s = importlib.util.spec_from_file_location('inst', p); "
                 "m = importlib.util.module_from_spec(s); s.loader.exec_module(m); "
                 "u = m.updater_module(); "
                 "assert pathlib.Path(u.__file__).parent == p.parent",
                 str(out / "deployment/ecs-preview-install.py")],
                cwd=root, check=True, capture_output=True, text=True,
            )
            self.assertEqual(isolated.returncode, 0)
            for line in (out / "SHA256SUMS").read_text().splitlines():
                sha, path = line.split("  ", 1)
                self.assertEqual(sha, ecs.digest(out / path))
            with self.assertRaises(FileExistsError):
                assemble(out)
            for key in ("source", "profile", "platform", "binaries", "package_profile", "components"):
                bad = json.loads(original)
                bad[key] = "wrong"
                (stage / "native.json").write_text(json.dumps(bad))
                with self.assertRaises(ValueError):
                    assemble(root / ("bad-" + key))
            (stage / "native.json").write_text(original)
            binary = stage / ecs.BINS[0]
            binary.write_bytes(b"tampered")
            with self.assertRaises(ValueError):
                assemble(root / "tampered")
            binary.write_bytes(b"ELF fixture")
            binary.chmod(0o644)
            with self.assertRaises(ValueError):
                assemble(root / "bad-mode")
            binary.chmod(0o755)
            (web / "link").symlink_to(web / "index.html")
            with self.assertRaises(ValueError):
                assemble(root / "symlink")
            (web / "link").unlink()

            # Default assembly now enforces the canonical-only Viewer contract directly.
            canonical = root / "canonical"
            assemble(canonical)
            self.assertTrue((canonical / "web-dist/skills/oasis7-play/SKILL.md").is_file())
            self.assertTrue((canonical / "web-dist/viewer.js").is_file())
            for name in ("software_safe.html", "software_safe.js.gz",
                         "software_safe_first_agent_claim_evidence.html.br"):
                with self.subTest(retired=name):
                    alias = web / name
                    alias.write_bytes(b"retired")
                    seal()  # Even a correctly resealed alias must fail by default.
                    rejected = root / ("reject-" + name)
                    with self.assertRaises(subprocess.CalledProcessError):
                        assemble(rejected)
                    self.assertFalse((rejected / "web-dist").exists())
                    alias.unlink()
            seal()
            extra = web / "unlisted.txt"
            extra.write_bytes(b"unlisted")
            with self.assertRaises(subprocess.CalledProcessError):
                assemble(root / "unlisted")
            extra.unlink()
            (web / "viewer.js").unlink()
            seal()
            with self.assertRaises(subprocess.CalledProcessError):
                assemble(root / "missing-required")

    def test_workflow_parallel_join_and_trust(self):
        workflow = ROOT / ".github/workflows/ecs-packages.yml"
        # Use the same YAML parser as the repository workflow contracts.
        text = workflow.read_text()
        self.assertNotIn("ref_or_sha", text)
        gateway = text.split("  native-trusted:\n", 1)[1].split("    container: *ecs-native-container", 1)[0]
        self.assertIn("environment: ecs-bazel-r2", gateway)
        self.assertIn("    services:\n      bazelcache:", gateway)
        self.assertIn("github.ref_protected &&", gateway)
        self.assertRegex(gateway, r"buchgr/bazel-remote-cache@sha256:[a-f0-9]{64}")
        self.assertIn("env.RUST_ECS_COMPILE_ABI", gateway)
        self.assertIn("vars.ECS_BAZEL_R2_MODE == 'write' && '6' || '0'", gateway)
        self.assertNotRegex(gateway, r"ports:|volumes:|--privileged|--network")
        self.assertNotIn("secrets.", text.replace(gateway, ""))
        service = gateway.split("      bazelcache:", 1)[1].split("        env:\n", 1)[1]
        self.assertEqual(set(re.findall(r"secrets\.(\w+)", service)),
                         {"R2_ENDPOINT", "R2_ACCESS_KEY_ID", "R2_SECRET_ACCESS_KEY"})
        for key in ("ENDPOINT", "ACCESS_KEY_ID", "SECRET_ACCESS_KEY"):
            self.assertIn("BAZEL_REMOTE_S3_" + key + ": ${{ secrets.R2_" + key + " }}", service)
        self.assertIn("github.job == 'native-trusted' && github.ref_protected && job.services.bazelcache.id", text)
        before_gh, gh_section = text.split("  prepare-game-client-tag:\n", 1)
        prep_tag, gh_rel = gh_section.split("  publish-game-client-github-release:\n", 1)
        self.assertNotIn("contents: write", before_gh)
        self.assertIn("    permissions:\n      contents: write\n", prep_tag)
        for forbidden in ("id-token:", "packages:", "environment:", "aliyun/", "secrets.", "actions/checkout", "await-preview-full"):
            self.assertNotIn(forbidden, prep_tag)
        for required in ("needs: plan", "needs.plan.result == 'success' && needs.plan.outputs.preview == 'true'", "inputs.retained_release == '' && !inputs.rollback_preview", "github.ref == 'refs/heads/main' && github.workflow_sha == github.sha", 'git/ref/tags/$tag', 'git/refs'):
            self.assertIn(required, prep_tag)
        self.assertIn("    permissions:\n      contents: write\n      actions: read\n", gh_rel)
        for forbidden in ("id-token:", "packages:", "environment:", "aliyun/", "secrets.", "--clobber", "await-preview-full"):
            self.assertNotIn(forbidden, gh_rel)
        for required in ("needs: [prepare-game-client-tag, package, native-trusted]", "needs.prepare-game-client-tag.result == 'success'", "inputs.retained_release == '' && !inputs.rollback_preview", "github.ref == 'refs/heads/main' && github.workflow_sha == github.sha", "actions/download-artifact@9000827ccba6bdab643e8b6fd33ac0654aef8333", "--verify-tag"):
            self.assertIn(required, gh_rel)
        self.assertIn("needs: [plan, web, native, native-trusted]", text)
        self.assertIn("--web output/web", text)
        self.assertNotIn("canonical_only_web", text)
        assemble_step = text.split("      - name: Assemble versioned ECS bundle\n", 1)[1].split("      - name:", 1)[0]
        self.assertNotIn("--canonical-only", assemble_step)
        self.assertIn("--out output/ecs\n", assemble_step)
        self.assertNotIn("build-game-launcher-bundle", text)
        self.assertNotIn("crates/oasis7_client_launcher", text)
        candidate = text.split("  native:\n", 1)[1].split("  native-trusted:\n", 1)[0]
        self.assertIn("cache-mode: none", candidate)
        self.assertIn("contents: read\n      actions: read\n      packages: read", candidate)
        self.assertIn("options: --user 1001:1001 --init", candidate)
        socket = candidate.split("Reject Docker daemon access in candidate native build", 1)[1].split("      - name:", 1)[0]
        self.assertIn("if: github.job == 'native'", socket)
        self.assertIn('test -z "${DOCKER_HOST:-}"', socket)
        self.assertIn("test ! -w /var/run/docker.sock", socket)
        self.assertIn("test ! -w /run/docker.sock", socket)
        trusted = text.split("  native-trusted:\n", 1)[1].split("  package:\n", 1)[0]
        for job in (candidate, trusted):
            self.assertIn("cache-mode: none", job)
            self.assertIn("contents: read\n      actions: read\n      packages: read", job)
            for old in ("ecs-cache-", "ci-ecs-cache.py", "ECS_NATIVE_DEPENDENCY_NAMESPACE",
                        "ci-rust-cache-admission.py", "rust-cache@", "actions/cache@", "GH_TOKEN"):
                self.assertNotIn(old, job)
        self.assertIn("steps: *native-steps", trusted)
        self.assertIn("github.ref == 'refs/heads/main' && github.workflow_sha == github.sha", trusted)
        self.assertIn("github.ref != 'refs/heads/main' || github.workflow_sha != github.sha", candidate)
        self.assertIn("sha256sum --check -", candidate)
        self.assertIn("scripts/governance/bazel/.bazelversion", candidate)
        self.assertIn("bazel-native.json", candidate)
        self.assertIn("bazel-probe.json", candidate)
        self.assertNotIn("build_event_json_file", candidate)
        abi_hex = "55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e"
        self.assertRegex(candidate, r"ci-rust-build@sha256:[0-9a-f]{64}")
        self.assertNotIn("RUST_ECS_NATIVE_IMAGE:", candidate)
        self.assertIn("OASIS7_ECS_NATIVE_IMAGE: *ecs-native-trusted-image", candidate)
        self.assertIn(f"RUST_ECS_COMPILE_ABI: sha256:{abi_hex}", candidate)
        self.assertIn("python3 scripts/ci-release-web-image.py --verify-compile-abi rust-build", candidate)
        self.assertIn("container: *ecs-native-container", trusted)
        self.assertIn("env: *ecs-native-image-environment", trusted)
        self.assertIn("!cancelled() && needs.plan.result == 'success'", text)
        self.assertIn("needs.plan.outputs.web == 'true' && needs.web.result == 'success'", text)
        self.assertIn("needs.plan.outputs.web == 'false' && needs.web.result == 'skipped'", text)
        self.assertIn("needs.plan.outputs.native == 'false' && needs.native.result == 'skipped' && needs.native-trusted.result == 'skipped'", text)
        self.assertIn("needs.native.result == 'success' && needs.native-trusted.result == 'skipped'", text)
        self.assertIn("needs.native.result == 'skipped' && needs.native-trusted.result == 'success'", text)
        for section in (text.split("  web:\n", 1)[1].split("  native:", 1)[0], text.split("  native:\n", 1)[1].split("  native-trusted:", 1)[0]):
            self.assertIn("needs: plan", section)
        self.assertEqual(text.count("ref: ${{ github.sha }}"), 6)
        waiter = text.split("  await-preview-full:\n", 1)[1].split("  publish-preview:\n", 1)[0]
        self.assertIn("ref: ${{ github.sha }}", waiter)
        self.assertIn("persist-credentials: false", waiter)
        self.assertNotIn("  cache-maintenance:", text)
        self.assertNotIn("ci-cache-maintenance.py", text)
        self.assertNotIn("actions: write", text)
        package_header = text.split("  package:\n", 1)[1].split("    steps:", 1)[0]
        self.assertIn("needs: [plan, web, native, native-trusted]", package_header)
        self.assertNotIn("cache-maintenance", package_header)



class SkillReleaseTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name).resolve()
        self.source = "a" * 40
        self.files = {"SKILL.md": b"# Game Skill\n[Identity](references/identity-entry.md)\n",
                      "references/identity-entry.md": b"# Identity\n"}
        self.release = self.root / "release"
        self.web = self.release / "web-dist"
        self.web.mkdir(parents=True)
        with patch.object(ecs.skills, "source_files", return_value=self.files):
            ecs.skills.package(ROOT, self.source, self.web)
        (self.release / "manifest.json").write_text(json.dumps({"source": self.source, "profile": "ecs", "platform": "linux-x64"}))
        (self.release / "bin").mkdir()
        (self.release / "bin/oasis7_game_launcher").write_bytes(b"launcher")
        self.seal()

    def seal(self):
        (self.release / "SHA256SUMS").write_text("".join(
            f"{ecs.digest(path)}  {path.relative_to(self.release).as_posix()}\n"
            for path in sorted(self.release.rglob("*")) if path.is_file() and path.name != "SHA256SUMS"))

    def checked(self):
        return ecs.skills.checked_release(self.release, self.source)[1]

    def test_committed_source_excludes_dirty_and_untracked_files(self):
        repo = self.root / "repo"
        repo.mkdir()
        subprocess.run(["git", "init", "-q", str(repo)], check=True)
        for name, data in self.files.items():
            path = repo / "skills/oasis7-play" / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
        subprocess.run(["git", "add", "."], cwd=repo, check=True)
        subprocess.run(["git", "-c", "user.name=Test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgsign=false", "commit", "-qm", "Fixture"], cwd=repo, check=True)
        source = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=repo, text=True).strip()
        (repo / "skills/oasis7-play/SKILL.md").write_bytes(b"dirty")
        (repo / "skills/oasis7-play/private.md").write_bytes(b"private fixture")
        self.assertEqual(ecs.skills.source_files(repo, source), self.files)
        (repo / "skills/oasis7-play/SKILL.md").write_bytes(self.files["SKILL.md"])
        (repo / "skills/oasis7-play/references/identity-entry.md").unlink()
        subprocess.run(["git", "add", "-u"], cwd=repo, check=True)
        subprocess.run(["git", "-c", "user.name=Test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgsign=false", "commit", "-qm", "Missing reference"], cwd=repo, check=True)
        with self.assertRaisesRegex(ValueError, "unpublished Skill reference"):
            ecs.skills.source_files(repo, "HEAD")

    def test_version_tamper_symlink_and_unsealed_index_reject(self):
        self.checked()
        with self.assertRaisesRegex(ValueError, "identity mismatch"):
            ecs.skills.checked_release(self.release, "b" * 40)
        path = self.web / "skills/oasis7-play/references/identity-entry.md"
        path.write_bytes(b"tampered")
        with self.assertRaisesRegex(ValueError, "file mismatch"):
            self.checked()
        path.write_bytes(self.files["references/identity-entry.md"])
        path.unlink()
        source = self.root / "ref.md"
        source.write_bytes(self.files["references/identity-entry.md"])
        path.symlink_to(source)
        with self.assertRaisesRegex(ValueError, "symbolic"):
            self.checked()
        path.unlink()
        path.write_bytes(source.read_bytes())
        (self.web / "skills/index.html").write_bytes(b"wrong version index")
        with self.assertRaisesRegex(ValueError, "bundle checksums"):
            self.checked()

    @unittest.skipUnless(hasattr(os, "mkfifo"), "POSIX FIFO rejection")
    def test_non_regular_payload_is_rejected_before_reading(self):
        path = self.web / "skills/oasis7-play/references/identity-entry.md"
        path.unlink()
        os.mkfifo(path)
        with self.assertRaisesRegex(ValueError, "non-regular"):
            self.checked()

    def test_mutable_publication_files_and_ancestors_are_rejected(self):
        protected = Path("/opt/preview/releases/v1/web-dist/skills/SKILL.md")
        def stat_for(bad_path=None, owner=0, mode=0o100644):
            def stat(path):
                return argparse.Namespace(st_uid=owner if path == bad_path else 0,
                                          st_mode=mode if path == bad_path else 0o100755)
            return stat
        for target in (protected, protected.parent, Path("/opt")):
            for owner, mode in ((1000, 0o100644), (0, 0o100664), (0, 0o100646)):
                with self.subTest(target=target, owner=owner, mode=mode), patch.object(Path, "lstat", stat_for(target, owner, mode)), patch.object(Path, "is_symlink", return_value=False):
                    with self.assertRaisesRegex(ValueError, "root-owned"):
                        ecs.skills.require_root_owned([protected])
        with patch.object(Path, "lstat", stat_for()), patch.object(Path, "is_symlink", return_value=False):
            ecs.skills.require_root_owned([protected])

    def test_activation_rejects_mutable_paths_before_any_service_call(self):
        include = self.root / "skills.conf"
        include.write_bytes(b"old")
        args = argparse.Namespace(release=self.release, origin="https://game.invalid", player_service="fixture",
                                  nginx_include=include, lock_file=self.root / "deploy.lock")
        with patch.object(ecs.skills, "require_root_owned", side_effect=ValueError("root-owned path required")), patch.object(subprocess, "check_output") as command:
            with self.assertRaisesRegex(ValueError, "root-owned"):
                ecs.skills.activate(args, self.checked())
            command.assert_not_called()
        self.assertEqual(include.read_bytes(), b"old")

    def test_tampered_launcher_cannot_bind_another_runtime_version(self):
        (self.release / "bin/oasis7_game_launcher").write_bytes(b"old running launcher")
        with self.assertRaisesRegex(ValueError, "bundle checksums"):
            self.checked()

    def test_client_downloads_validation_and_tamper_rejection(self):
        data, client_path = b"ELF game client binary", self.release / "bin/oasis7_game_client"
        client_path.write_bytes(data)
        dl = {"linux-x64": {"asset": ecs.skills.CLIENT_ASSET_LINUX_X64, "url": ecs.skills.client_download_url(self.source), "bytes": len(data), "sha256": ecs.skills.sha256(data)}}
        shutil.rmtree(self.web / "skills")
        with patch.object(ecs.skills, "source_files", return_value=self.files):
            ecs.skills.package(ROOT, self.source, self.web, client_downloads=dl)
        self.seal(); pub = self.checked()
        self.assertFalse(any("oasis7_game_client" in u or "bin/" in str(p) for u, p in pub.items()))
        self.assertNotIn("oasis7_game_client", ecs.skills.nginx_config(pub).decode())
        self.assertIn(ecs.skills.client_download_url(self.source), (self.web / "skills/index.html").read_text())
        mpath = self.web / "skills/oasis7-play/manifest.json"; orig = json.loads(mpath.read_text())
        for label, mutated, pat in (
            ("sha", {"linux-x64": {**dl["linux-x64"], "sha256": "0" * 64}}, "metadata mismatch"),
            ("url", {"linux-x64": {**dl["linux-x64"], "url": "https://evil.invalid/oasis7_game_client-linux-x64"}}, "metadata mismatch"),
            ("asset", {"linux-x64": {**dl["linux-x64"], "asset": "other-bin"}}, "metadata mismatch"),
            ("bool", {"linux-x64": {**dl["linux-x64"], "bytes": True}}, "linux-x64 entry"),
            ("extra", {**dl, "darwin-arm64": dl["linux-x64"]}, "invalid client_downloads"),
        ):
            with self.subTest(case=label):
                mpath.write_text(json.dumps({**orig, "client_downloads": mutated}, indent=2) + "\n"); self.seal()
                with self.assertRaisesRegex(ValueError, pat): self.checked()
        mpath.write_text(json.dumps(orig, indent=2) + "\n"); self.seal(); self.checked()
        client_path.write_bytes(b"tampered")
        with self.assertRaisesRegex(ValueError, "bundle checksums"): self.checked()

    def test_exact_nginx_routes_preserve_api_boundary(self):
        config = ecs.skills.nginx_config(self.checked()).decode()
        self.assertIn("location = /skills/oasis7-play/SKILL.md", config)
        self.assertIn("location = /skills/references/identity-entry.md", config)
        self.assertIn("return 302 /skills/index.html", config)
        self.assertNotIn("location ~", config)
        self.assertNotIn("proxy_pass", config)
        self.assertNotIn("/api/", config)
        self.assertIn("expires -1", config)
        self.assertNotIn("add_header", config)  # preserve server security headers

    def test_public_bytes_must_match_and_redirects_are_rejected(self):
        public = self.checked()
        class Response(io.BytesIO):
            status = 200
        def fetch(url, timeout):
            response = Response(public[url.removeprefix("https://game.invalid")].read_bytes())
            response.url = url
            return response
        opener = unittest.mock.Mock()
        opener.open.side_effect = fetch
        with patch("urllib.request.build_opener", return_value=opener):
            ecs.skills.verify(public, "https://game.invalid")
            def bad_fetch(url, timeout):
                response = Response(b"wrong")
                response.url = url
                return response
            opener.open.side_effect = bad_fetch
            with self.assertRaises(ValueError):
                ecs.skills.verify(public, "https://game.invalid")
        self.assertIsNone(ecs.skills.NoRedirect().redirect_request(None, None, 302, None, None, "http://other.invalid"))
        for origin in ("http://game.invalid", "https://user:secret@game.invalid", "https://game.invalid/path"):
            with self.assertRaises(ValueError):
                ecs.skills.verify(public, origin)

    @unittest.skipUnless(os.name == "posix", "ECS wall-clock deadline requires POSIX")
    def test_reload_verification_restarts_the_complete_set_after_old_worker(self):
        public = self.checked()
        paths = list(public)
        calls = []
        now = [0.0]
        class Response(io.BytesIO):
            status = 200
        def fetch(url, timeout):
            path = url.removeprefix("https://game.invalid")
            calls.append(path)
            body = b"old worker" if len(calls) == 2 else public[path].read_bytes()
            response = Response(body)
            response.url = url
            return response
        opener = unittest.mock.Mock()
        opener.open.side_effect = fetch
        with patch("urllib.request.build_opener", return_value=opener), patch.object(ecs.skills.time, "monotonic", side_effect=lambda: now[0]), patch.object(ecs.skills.time, "sleep", side_effect=lambda seconds: now.__setitem__(0, now[0] + seconds)):
            ecs.skills.verify(public, "https://game.invalid", after_reload=True)
        self.assertEqual(calls, paths[:2] + paths)
        self.assertGreater(now[0], 0)
        self.assertLessEqual(now[0], 20)

    @unittest.skipUnless(os.name == "posix", "ECS wall-clock deadline requires POSIX")
    def test_reload_verification_expires_without_accepting_partial_matches(self):
        public = self.checked()
        now = [0.0]
        class Response(io.BytesIO):
            status = 200
        def fetch(url, timeout):
            response = Response(b"old worker")
            response.url = url
            return response
        opener = unittest.mock.Mock()
        opener.open.side_effect = fetch
        with patch("urllib.request.build_opener", return_value=opener), patch.object(ecs.skills.time, "monotonic", side_effect=lambda: now[0]), patch.object(ecs.skills.time, "sleep", side_effect=lambda seconds: now.__setitem__(0, now[0] + seconds)):
            with self.assertRaises(TimeoutError):
                ecs.skills.verify(public, "https://game.invalid", after_reload=True)
        self.assertEqual(now[0], 20)

    @unittest.skipUnless(os.name == "posix", "ECS wall-clock deadline requires POSIX")
    def test_reload_deadline_interrupts_a_slow_body_and_restores_signal(self):
        public = self.checked()
        completed = []
        previous = ecs.skills.signal.getsignal(ecs.skills.signal.SIGALRM)
        class Response(io.BytesIO):
            status = 200
            url = "https://game.invalid/skills/index.html"
            def read(self, size):
                ecs.skills.time.sleep(2)
                completed.append(True)
                return super().read(size)
        opener = unittest.mock.Mock()
        opener.open.return_value = Response(b"old worker")
        with patch("urllib.request.build_opener", return_value=opener), patch.object(ecs.skills, "RELOAD_VERIFY_SECONDS", 0.03):
            with self.assertRaises(TimeoutError):
                ecs.skills.verify(public, "https://game.invalid", after_reload=True)
        self.assertEqual(completed, [])
        self.assertEqual(ecs.skills.signal.getsignal(ecs.skills.signal.SIGALRM), previous)
        self.assertEqual(ecs.skills.signal.getitimer(ecs.skills.signal.ITIMER_REAL), (0, 0))

    @unittest.skipUnless(os.name == "posix", "ECS wall-clock deadline requires POSIX")
    def test_reload_does_not_retry_terminal_http_or_transport_errors(self):
        public = self.checked()
        errors = [ecs.skills.urllib.error.HTTPError("https://game.invalid", code, "failure", {}, None)
                  for code in (301, 302, 403, 404)]
        errors.append(ecs.skills.urllib.error.URLError("certificate verification failed"))
        for error in errors:
            with self.subTest(error=error):
                opener = unittest.mock.Mock()
                opener.open.side_effect = error
                with patch("urllib.request.build_opener", return_value=opener), patch.object(ecs.skills.time, "sleep") as sleep:
                    with self.assertRaises(type(error)):
                        ecs.skills.verify(public, "https://game.invalid", after_reload=True)
                    sleep.assert_not_called()
                self.assertEqual(opener.open.call_count, 1)

    @unittest.skipUnless(os.name == "posix", "ECS wall-clock deadline requires POSIX")
    def test_reload_retries_only_transient_http_then_verifies_all_files(self):
        public = self.checked()
        class Response(io.BytesIO):
            status = 200
        for code in (502, 503, 504):
            calls = []
            def fetch(url, timeout):
                calls.append(url)
                if len(calls) == 1:
                    raise ecs.skills.urllib.error.HTTPError(url, code, "reload", {}, None)
                response = Response(public[url.removeprefix("https://game.invalid")].read_bytes())
                response.url = url
                return response
            opener = unittest.mock.Mock()
            opener.open.side_effect = fetch
            with self.subTest(code=code), patch("urllib.request.build_opener", return_value=opener), patch.object(ecs.skills.time, "sleep"):
                ecs.skills.verify(public, "https://game.invalid", after_reload=True)
            self.assertEqual(calls[1:], ["https://game.invalid" + path for path in public])

    @unittest.skipUnless(os.name == "posix", "ECS wall-clock deadline requires POSIX")
    def test_reload_does_not_replace_an_existing_timer(self):
        with patch.object(ecs.skills.signal, "getitimer", return_value=(5, 0)), patch.object(ecs.skills.signal, "signal") as signal_handler, patch.object(ecs.skills.signal, "setitimer") as timer:
            with self.assertRaisesRegex(ValueError, "unused POSIX"):
                ecs.skills.verify(self.checked(), "https://game.invalid", after_reload=True)
            signal_handler.assert_not_called()
            timer.assert_not_called()

    @unittest.skipUnless(os.name == "posix", "ECS deployment requires flock and /proc")
    def test_failed_publication_restores_previous_nginx_include(self):
        include = self.root / "skills.conf"
        include.write_bytes(b"# previous version\n")
        args = argparse.Namespace(release=self.release, origin="https://game.invalid", player_service="fixture",
                                  nginx_include=include, lock_file=self.root / "deploy.lock")
        public = self.checked()
        real_read = Path.read_bytes
        def read(path):
            if str(path) == "/proc/123/exe":
                return b"launcher"
            if str(path) == "/proc/123/cmdline":
                return b"oasis7_game_launcher\0--viewer-port\0004173\0"
            return real_read(path)
        def output(command, **kwargs):
            return "123\n" if command[0] == "systemctl" else f"include {include};\n"
        with patch.object(ecs.skills, "require_root_owned"), patch.object(Path, "read_bytes", read), patch.object(subprocess, "check_output", side_effect=output), patch.object(subprocess, "run") as run, patch.object(ecs.skills, "verify", side_effect=ValueError("public mismatch")):
            with self.assertRaisesRegex(ValueError, "public mismatch"):
                ecs.skills.activate(args, public)
        self.assertEqual(include.read_bytes(), b"# previous version\n")
        self.assertEqual(include.with_name("skills.conf.previous").read_bytes(), include.read_bytes())
        self.assertEqual([call.args[0] for call in run.call_args_list],
                         [["nginx", "-t"], ["systemctl", "reload", "nginx"], ["nginx", "-t"], ["systemctl", "reload", "nginx"]])

    @unittest.skipUnless(os.name == "posix", "ECS deployment requires flock and /proc")
    def test_wrong_running_version_does_not_touch_nginx(self):
        include = self.root / "skills.conf"
        include.write_bytes(b"old")
        args = argparse.Namespace(release=self.release, origin="https://game.invalid", player_service="fixture",
                                  nginx_include=include, lock_file=self.root / "deploy.lock")
        public = self.checked()
        real_read = Path.read_bytes
        def read(path):
            return b"different launcher" if str(path) == "/proc/123/exe" else real_read(path)
        with patch.object(ecs.skills, "require_root_owned"), patch.object(Path, "read_bytes", read), patch.object(subprocess, "check_output", return_value="123\n"), patch.object(subprocess, "run") as run:
            with self.assertRaisesRegex(ValueError, "running launcher"):
                ecs.skills.activate(args, public)
            run.assert_not_called()
        self.assertEqual(include.read_bytes(), b"old")

    def test_managed_ops_log_nginx_routes_and_upstream_validation(self):
        rendered = ecs.skills.nginx_config(
            self.checked(),
            ops_logs_upstream="http://127.0.0.1:4173",
            ops_logs_req_zone=True,
            ops_logs_conn_zone=True,
        ).decode()
        self.assertIn("location = /api/ops/logs/sources {", rendered)
        self.assertIn("location = /api/ops/logs/download {", rendered)
        self.assertIn('if ($request_method != "GET") { return 405; }', rendered)
        self.assertIn("proxy_pass http://127.0.0.1:4173;", rendered)
        self.assertIn("limit_req zone=oasis7_ops_logs_req burst=2 nodelay;", rendered)
        self.assertIn("limit_conn oasis7_ops_logs_conn 1;", rendered)
        self.assertIn("limit_rate 2m;", rendered)
        self.assertIn("proxy_buffering off;", rendered)
        self.assertIn('proxy_set_header X-Forwarded-For "";', rendered)
        self.assertNotIn("add_header", rendered)
        self.assertNotIn("location /api/", rendered)
        for bad in ("http://0.0.0.0:4173", "http://localhost:4173", "https://127.0.0.1:4173",
                    "http://127.0.0.1:0", "http://127.0.0.1:70000", "http://127.0.0.1:4173/api"):
            with self.subTest(bad=bad), self.assertRaisesRegex(ValueError, "numeric loopback"):
                ecs.skills.nginx_config(self.checked(), ops_logs_upstream=bad)

    def test_resolve_ops_logs_routing_cmdline_zones_and_outer_override(self):
        include = self.root / "oasis7-skills.conf"
        include.write_text("location = /api/ops/logs/sources { proxy_pass http://127.0.0.1:4173; }\n")
        dump_with_zones = (
            "# configuration file /etc/nginx/nginx.conf:\n"
            "http {\n"
            "  limit_req_zone $binary_remote_addr zone=oasis7_ops_logs_req:1m rate=6r/m;\n"
            "  # limit_conn_zone $binary_remote_addr zone=oasis7_ops_logs_conn:1m;\n"
            "  server {\n"
            f"    include {include};\n"
            "    location = /api/ops/logs/sources.json { return 404; }\n"
            "  }\n"
            "}\n"
            f"# configuration file {include}:\n"
            "location = /api/ops/logs/sources { proxy_pass http://127.0.0.1:4173; }\n"
            "location = /api/ops/logs/download { proxy_pass http://127.0.0.1:4173; }\n"
        )
        cmdline = [b"oasis7_game_launcher\0--viewer-host\0::1\0--viewer-port\0004280\0"]
        real_read = Path.read_bytes
        def read(path):
            return cmdline[0] if str(path) == "/proc/321/cmdline" else real_read(path)
        with patch.object(Path, "read_bytes", read):
            plan = ecs.skills.resolve_ops_logs_routing("321", dump_with_zones, include)
            self.assertEqual(plan, {"upstream": "http://[::1]:4280", "req_zone": True,
                                    "conn_zone": False, "verify_public": True,
                                    "probe_addr": ("::1", 4280)})
            cmdline[0] = b"oasis7_game_launcher\0--enable-log-download\0--disable-log-download\0"
            self.assertEqual(ecs.skills.resolve_ops_logs_routing("321", dump_with_zones, include),
                             {"upstream": None, "req_zone": False, "conn_zone": False,
                              "verify_public": False, "probe_addr": None})
            cmdline[0] = b"oasis7_game_launcher\0--disable-log-download\0--enable-log-download\0"
            self.assertEqual(ecs.skills.resolve_ops_logs_routing("321", f"include {include};\n", include)["upstream"],
                             "http://127.0.0.1:4173")
            outer_manual = (
                f"server {{ include {include};\n"
                "  location = /api/ops/logs/sources{ proxy_pass http://127.0.0.1:4173; }\n"
                "  location = /api/ops/logs/download { proxy_pass http://127.0.0.1:4173; }\n}\n"
            )
            self.assertEqual(ecs.skills.resolve_ops_logs_routing("321", outer_manual, include),
                             {"upstream": None, "req_zone": False, "conn_zone": False,
                              "verify_public": True, "probe_addr": ("127.0.0.1", 4173)})
            unrelated_vhost = (
                "server {\n"
                "  server_name other.invalid;\n"
                "  location = /api/ops/logs/sources { return 404; }\n"
                "}\n"
                f"server {{ server_name game.invalid; include {include}; }}\n"
            )
            self.assertEqual(ecs.skills.resolve_ops_logs_routing("321", unrelated_vhost, include)["upstream"],
                             "http://127.0.0.1:4173")
            partial_outer = f"server {{ include {include}; location = /api/ops/logs/sources {{ return 404; }} }}\n"
            with self.assertRaisesRegex(ValueError, "only one /api/ops/logs"):
                ecs.skills.resolve_ops_logs_routing("321", partial_outer, include)
            cmdline[0] = b"oasis7_game_launcher\0--viewer-host\0000.0.0.0\0"
            with self.assertRaisesRegex(ValueError, "numeric loopback"):
                ecs.skills.resolve_ops_logs_routing("321", f"include {include};\n", include)

    @unittest.skipUnless(os.name == "posix", "ECS deployment requires flock, /proc and ITIMER_REAL")
    def test_activate_verifies_ops_logs_route_modes_startup_wait_and_rollback(self):
        include = self.root / "skills.conf"
        include.write_bytes(b"# previous snippet\n")
        args = argparse.Namespace(release=self.release, origin="https://game.invalid", player_service="fixture",
                                  nginx_include=include, lock_file=self.root / "deploy.lock")
        public = self.checked()
        real_read = Path.read_bytes
        def read(path):
            if str(path) == "/proc/123/exe":
                return b"launcher"
            if str(path) == "/proc/123/cmdline":
                return b"oasis7_game_launcher\0"
            return real_read(path)
        def output(command, **kwargs):
            return "123\n" if command[0] == "systemctl" else f"include {include};\n"

        class Response(io.BytesIO):
            status = 200
            def __init__(self, body, url, content_type="application/json; charset=utf-8"):
                super().__init__(body)
                self.url = url
                self.headers = {"Content-Type": content_type}

        for mode in ("tokenless_200", "bearer_401", "launcher_429_rate",
                     "launcher_429_lockout", "legacy_launcher_404", "startup_wait_and_edge_429"):
            ops_calls, tcp_probes = [], []
            def connect(addr, timeout=None):
                tcp_probes.append(addr)
                if mode == "startup_wait_and_edge_429" and len(tcp_probes) < 3:
                    raise ConnectionRefusedError("launcher still starting")
                return ecs.skills.contextlib.nullcontext()
            def fetch(url, timeout):
                rel = url.removeprefix("https://game.invalid")
                if rel in public:
                    return Response(public[rel].read_bytes(), url, "text/markdown")
                self.assertEqual(rel, "/api/ops/logs/sources")
                ops_calls.append(url)
                if mode == "tokenless_200":
                    return Response(b'{"ok":true,"auth_required":false,"sources":[]}', url)
                if mode == "bearer_401":
                    raise ecs.skills.urllib.error.HTTPError(
                        url, 401, "Unauthorized", {"Content-Type": "application/json"},
                        io.BytesIO(b'{"ok":false,"error_code":"unauthorized"}'),
                    )
                if mode in ("launcher_429_rate", "launcher_429_lockout"):
                    code = "ip_rate_limited" if mode == "launcher_429_rate" else "ip_locked_out"
                    raise ecs.skills.urllib.error.HTTPError(
                        url, 429, "Too Many Requests", {"Content-Type": "application/json"},
                        io.BytesIO(f'{{"ok":false,"error_code":"{code}","retry_after_secs":12}}'.encode()),
                    )
                if mode == "startup_wait_and_edge_429":
                    if len(ops_calls) == 1:
                        raise ecs.skills.urllib.error.HTTPError(
                            url, 429, "Too Many Requests", {"Content-Type": "text/html"},
                            io.BytesIO(b"<html>429 Too Many Requests</html>"),
                        )
                    return Response(b'{"ok":true,"auth_required":false,"sources":[]}', url)
                raise ecs.skills.urllib.error.HTTPError(
                    url, 404, "Not Found", {"Content-Type": "text/plain"},
                    io.BytesIO(b"Not Found"),
                )
            opener = unittest.mock.Mock()
            opener.open.side_effect = fetch
            with self.subTest(mode=mode), patch.object(ecs.skills, "require_root_owned"), \
                 patch.object(Path, "read_bytes", read), \
                 patch.object(subprocess, "check_output", side_effect=output), \
                 patch.object(subprocess, "run"), \
                 patch.object(ecs.skills.socket, "create_connection", side_effect=connect), \
                 patch.object(ecs.skills.time, "sleep"), \
                 patch("urllib.request.build_opener", return_value=opener):
                ecs.skills.activate(args, public)
                self.assertEqual(len(ops_calls), 2 if mode == "startup_wait_and_edge_429" else 1)
                self.assertEqual(len(tcp_probes), 3 if mode == "startup_wait_and_edge_429" else 1)
                self.assertIn(b"location = /api/ops/logs/download", include.read_bytes())

        include.write_bytes(b"# clean baseline\n")
        now = [0.0]
        def nginx_html_404(url, timeout):
            rel = url.removeprefix("https://game.invalid")
            if rel in public:
                return Response(public[rel].read_bytes(), url, "text/markdown")
            raise ecs.skills.urllib.error.HTTPError(
                url, 404, "Not Found", {"Content-Type": "text/html"},
                io.BytesIO(b"<html><head><title>404 Not Found</title></head></html>"),
            )
        opener = unittest.mock.Mock()
        opener.open.side_effect = nginx_html_404
        with patch.object(ecs.skills, "require_root_owned"), \
             patch.object(Path, "read_bytes", read), \
             patch.object(subprocess, "check_output", side_effect=output), \
             patch.object(subprocess, "run"), \
             patch.object(ecs.skills.socket, "create_connection", return_value=ecs.skills.contextlib.nullcontext()), \
             patch("urllib.request.build_opener", return_value=opener), \
             patch.object(ecs.skills.time, "monotonic", side_effect=lambda: now[0]), \
             patch.object(ecs.skills.time, "sleep", side_effect=lambda s: now.__setitem__(0, now[0] + s)):
            with self.assertRaises(TimeoutError):
                ecs.skills.activate(args, public)
        self.assertEqual(include.read_bytes(), b"# clean baseline\n")


class MaintenanceLockTests(unittest.TestCase):
    @unittest.skipUnless(os.name == "posix", "flock requires POSIX")
    def test_coordinator_passes_one_lock_without_unlocking_it(self):
        import fcntl
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "lock"
            with ecs.skills.maintenance_lock(path) as fd:
                with ecs.skills.maintenance_lock(path, fd):
                    pass
                with path.open("a") as other:
                    with self.assertRaises(BlockingIOError):
                        fcntl.flock(other, fcntl.LOCK_EX | fcntl.LOCK_NB)
            with ecs.skills.maintenance_lock(path):
                pass

    @unittest.skipUnless(os.name == "posix", "flock requires POSIX")
    def test_unheld_or_different_descriptor_is_rejected(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "lock"
            with path.open("a") as unheld:
                with self.assertRaisesRegex(ValueError, "not held"):
                    with ecs.skills.maintenance_lock(path, unheld.fileno()):
                        self.fail("unheld lock accepted")
            with ecs.skills.maintenance_lock(Path(root) / "other") as wrong:
                with self.assertRaisesRegex(ValueError, "identity mismatch"):
                    with ecs.skills.maintenance_lock(path, wrong):
                        self.fail("wrong lock accepted")


def load_tests(loader, tests, pattern):
    """Keep the production-restart guard in the standard packaging CI entry."""
    restart_spec = importlib.util.spec_from_file_location(
        "ecs_cold_entry_restart_tests", ROOT / "scripts/tests/package-ecs-cold-entry-restart.test.py")
    restart = importlib.util.module_from_spec(restart_spec)
    restart_spec.loader.exec_module(restart)
    tests.addTests(loader.loadTestsFromModule(restart))
    return tests


if __name__ == "__main__":
    unittest.main()
