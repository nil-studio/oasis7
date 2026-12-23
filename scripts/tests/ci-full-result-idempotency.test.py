#!/usr/bin/env python3
"""Idempotency, failure circuit-breaker, and health freshness contracts for periodic full CI (#8041)."""
import copy
from datetime import datetime, timedelta, timezone
import importlib.util
from pathlib import Path
import sys
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
_BASE_PATH = Path(__file__).with_name("ci-full-result.test.py").resolve()
_base = sys.modules.get("ci_full_result_active_base") or next(
    (m for m in list(sys.modules.values())
     if getattr(m, "__file__", None) and Path(m.__file__).resolve() == _BASE_PATH),
    None,
)
if _base is None:
    _BASE_SPEC = importlib.util.spec_from_file_location("ci_full_result_test_base", _BASE_PATH)
    _base = importlib.util.module_from_spec(_BASE_SPEC)
    sys.modules["ci_full_result_test_base"] = _base
    _BASE_SPEC.loader.exec_module(_base)

from contextlib import redirect_stderr, redirect_stdout
from http.server import BaseHTTPRequestHandler, HTTPServer
import io
import json
import os
import subprocess
import tempfile
import threading
import urllib.error
import urllib.parse
import urllib.request
import zipfile

for _k, _v in list(_base.__dict__.items()):
    if not _k.startswith("__"):
        globals().setdefault(_k, _v)


def load_tests(loader, tests, pattern):
    suite = unittest.TestSuite()
    for _cls in list(globals().values()):
        if isinstance(_cls, type) and issubclass(_cls, unittest.TestCase) and _cls is not unittest.TestCase and _cls.__module__ == __name__:
            suite.addTests(loader.loadTestsFromTestCase(_cls))
    return suite


class SameShaIdempotencyAndCircuitBreakerTests(unittest.TestCase):
    def setUp(self):
        self.base_time = datetime(2026, 10, 30, 0, 0, 0, tzinfo=timezone.utc)
        self.clock = mock.patch.object(module, "datetime", wraps=datetime)
        self.clock_mock = self.clock.start()
        self.clock_mock.now.return_value = self.base_time + timedelta(hours=6)
        self.addCleanup(self.clock.stop)
        self.receipt, run, _ = fixture()
        self.green = dict(
            run, id=40, run_attempt=1, workflow_id=8, path=module.FULL_WORKFLOW,
            created_at=self.base_time.isoformat(),
            run_started_at=self.base_time.isoformat(),
            updated_at=(self.base_time + timedelta(minutes=30)).isoformat(),
        )
        self.receipt["context"].update(
            run_id=40, run_attempt=1,
            workflow_ref=f"nil-studio/oasis7/{module.FULL_WORKFLOW}@refs/heads/main",
        )
        self.api = History(
            [self.green],
            artifacts={40: [{"id": 4001, "name": "ci-full-result-40-1", "expired": False}]},
            payloads={4001: self.receipt},
            jobs={(40, 1): [
                dict(name="select", status="completed", conclusion="success", run_attempt=1,
                     started_at=self.base_time.isoformat()),
                dict(name="explicit-full-gate", status="completed", conclusion="success", run_attempt=1),
            ]},
            full_workflow_id=8,
        )

    def context(self, run):
        return dict(
            repository=self.api.repository, event_name="schedule", ref="refs/heads/main",
            workflow_sha=run["head_sha"], source_sha=run["head_sha"],
            workflow_ref=f"{self.api.repository}/{run['path']}@refs/heads/main",
            run_id=run["id"], run_attempt=run["run_attempt"],
        )

    def add_schedule_run(self, run_id, when, *, head_sha=A, status="completed", conclusion="success",
                         workflow_id=8, path=module.FULL_WORKFLOW):
        run = dict(
            self.green, id=run_id, head_sha=head_sha, workflow_id=workflow_id, path=path,
            status=status, conclusion=conclusion,
            created_at=when.isoformat(), run_started_at=when.isoformat(),
            updated_at=(when + timedelta(minutes=1)).isoformat(),
        )
        self.api.runs.append(run)
        return run

    def test_same_sha_verified_suppresses_within_24h_and_keeps_health_green_beyond_5h(self):
        for hours in (6, 18):
            now = self.base_time + timedelta(hours=hours)
            self.clock_mock.now.return_value = now
            tick = self.add_schedule_run(100 + hours, now, status="in_progress", conclusion=None)
            decision = module.admit_periodic(self.api, self.context(tick), now, digest="definition")
            self.assertFalse(decision["run_full"])
            self.assertEqual(decision["reason"], "same_sha_verified")
            self.assertEqual(decision["freshness_seconds"], module.SAME_SHA_FRESHNESS_SECONDS)
            self.assertEqual(decision["verification_identity"], {
                "source_sha": A, "policy_sha": A, "definition_sha256": "definition", "workflow_id": 8,
            })
            tick.update(status="completed", conclusion="success")
            self.api.jobs[(tick["id"], 1)] = [
                dict(name="periodic-admission", status="completed", conclusion="success", run_attempt=1),
                dict(name="select", status="completed", conclusion="skipped", run_attempt=1),
                dict(name="explicit-full-gate", status="completed", conclusion="skipped", run_attempt=1),
            ]
            self.api.artifacts[tick["id"]] = [{
                "id": tick["id"] * 10, "name": f"ci-periodic-admission-{tick['id']}-1", "expired": False,
            }]
            self.api.payloads[tick["id"] * 10] = decision
            report = module.periodic_health(self.api, now + timedelta(minutes=10))
            self.assertTrue(report["same_sha_verified"])
            self.assertEqual(report["last_successful_sha"], A)
            self.assertEqual(report["start_age_seconds"], hours * 3600 + 600)

        # If observations stop for >5h, health() must still report stale.
        with self.assertRaisesRegex(ValueError, "missing or stale"):
            module.periodic_health(self.api, self.base_time + timedelta(hours=23, minutes=30))

    def test_verify_never_accepts_same_sha_verified_observation_as_release_qualification(self):
        now = self.base_time + timedelta(hours=6)
        self.clock_mock.now.return_value = now
        tick = self.add_schedule_run(106, now, status="in_progress", conclusion=None)
        decision = module.admit_periodic(self.api, self.context(tick), now, digest="definition")
        tick.update(status="completed", conclusion="success")
        self.api.jobs[(106, 1)] = [
            dict(name="periodic-admission", status="completed", conclusion="success", run_attempt=1),
            dict(name="select", status="completed", conclusion="skipped", run_attempt=1),
            dict(name="explicit-full-gate", status="completed", conclusion="skipped", run_attempt=1),
        ]
        self.api.artifacts[106] = [{"id": 1060, "name": "ci-periodic-admission-106-1", "expired": False}]
        self.api.payloads[1060] = decision
        # Exact run_id pointing to the same_sha_verified observation must fail closed.
        with self.assertRaisesRegex(ValueError, "no full result for its current attempt"):
            module.find_verified(self.api, A, CONFIG, "definition", run_id=106)
        # Without any real ci-full-result/v1 receipt, the observation alone cannot qualify A.
        self.api.runs = [tick]
        with self.assertRaisesRegex(ValueError, "no complete trusted full result"):
            module.find_verified(self.api, A, CONFIG, "definition")

    def test_freshness_expiry_or_identity_change_retriggers_full(self):
        # >24h freshness expiry re-triggers.
        expired_now = self.base_time + timedelta(hours=24, seconds=1)
        tick_expired = self.add_schedule_run(124, expired_now, status="in_progress", conclusion=None)
        decision_expired = module.admit_periodic(self.api, self.context(tick_expired), expired_now, digest="definition")
        self.assertTrue(decision_expired["run_full"])
        self.assertEqual(decision_expired["reason"], "due")
        self.api.runs.remove(tick_expired)

        # definition_digest change re-triggers.
        within_now = self.base_time + timedelta(hours=6)
        tick_digest = self.add_schedule_run(125, within_now, status="in_progress", conclusion=None)
        decision_digest = module.admit_periodic(self.api, self.context(tick_digest), within_now, digest="new-definition")
        self.assertTrue(decision_digest["run_full"])
        self.assertEqual(decision_digest["reason"], "due")
        self.api.runs.remove(tick_digest)

        # source_sha / policy_sha change re-triggers.
        tick_sha = self.add_schedule_run(126, within_now, head_sha=B, status="in_progress", conclusion=None)
        decision_sha = module.admit_periodic(self.api, self.context(tick_sha), within_now, digest="definition")
        self.assertTrue(decision_sha["run_full"])
        self.assertEqual(decision_sha["reason"], "due")
        self.api.runs.remove(tick_sha)

        # workflow_id change re-triggers.
        tick_wf = self.add_schedule_run(
            127, within_now, status="in_progress", conclusion=None, workflow_id=7, path=module.WORKFLOW,
        )
        decision_wf = module.admit_periodic(self.api, self.context(tick_wf), within_now, digest="definition")
        self.assertTrue(decision_wf["run_full"])
        self.assertEqual(decision_wf["reason"], "due")

    def test_deterministic_failure_circuit_breaks_while_health_and_verify_remain_red(self):
        fail_time = self.base_time + timedelta(hours=4)
        self.add_schedule_run(50, fail_time, status="completed", conclusion="failure")
        self.api.jobs[(50, 1)] = [
            dict(name="select", status="completed", conclusion="success", run_attempt=1,
                 started_at=fail_time.isoformat()),
            dict(name="full-regression", status="completed", conclusion="failure", run_attempt=1,
                 steps=[dict(name="Run tests", status="completed", conclusion="failure")]),
            dict(name="explicit-full-gate", status="completed", conclusion="failure", run_attempt=1,
                 steps=[dict(name="Gate", status="completed", conclusion="failure")]),
        ]
        later = fail_time + timedelta(hours=4)
        self.clock_mock.now.return_value = later
        tick = self.add_schedule_run(150, later, status="in_progress", conclusion=None)
        decision = module.admit_periodic(self.api, self.context(tick), later, digest="definition")
        self.assertFalse(decision["run_full"])
        self.assertEqual(decision["reason"], "deterministic_failure_circuit_break")
        tick.update(status="completed", conclusion="success")
        self.api.jobs[(150, 1)] = [
            dict(name="periodic-admission", status="completed", conclusion="success", run_attempt=1),
            dict(name="select", status="completed", conclusion="skipped", run_attempt=1),
            dict(name="explicit-full-gate", status="completed", conclusion="skipped", run_attempt=1),
        ]
        self.api.artifacts[150] = [{"id": 1500, "name": "ci-periodic-admission-150-1", "expired": False}]
        self.api.payloads[1500] = decision
        with self.assertRaises(ValueError):
            module.periodic_health(self.api, later + timedelta(minutes=10))
        with self.assertRaisesRegex(ValueError, "newer full attempt"):
            module.find_verified(self.api, A, CONFIG, "definition")
        # A new commit on main clears the circuit-breaker once due.
        tick_new = self.add_schedule_run(151, later + timedelta(minutes=20), head_sha=B, status="in_progress", conclusion=None)
        decision_new = module.admit_periodic(self.api, self.context(tick_new), later + timedelta(minutes=20), digest="definition")
        self.assertTrue(decision_new["run_full"])
        self.assertEqual(decision_new["reason"], "due")

    def test_transient_failure_allows_bounded_single_retry_before_circuit_breaking(self):
        for failure_setup in ("timed_out_job", "runner_lost_empty_steps"):
            with self.subTest(failure_setup=failure_setup):
                self.setUp()
                t1 = self.base_time + timedelta(hours=4)
                self.add_schedule_run(60, t1, status="completed", conclusion="failure")
                self.api.jobs[(60, 1)] = [
                    dict(name="select", status="completed", conclusion="success", run_attempt=1, started_at=t1.isoformat()),
                    dict(
                        name="full-regression", status="completed",
                        conclusion="timed_out" if failure_setup == "timed_out_job" else "failure",
                        run_attempt=1, steps=[] if failure_setup == "runner_lost_empty_steps" else [
                            dict(name="Run", status="completed", conclusion="cancelled"),
                        ],
                    ),
                    dict(name="explicit-full-gate", status="completed", conclusion="failure", run_attempt=1,
                         steps=[dict(name="Gate", status="completed", conclusion="failure")]),
                ]
                # First transient failure -> bounded single retry allowed.
                t2 = t1 + timedelta(hours=4)
                tick1 = self.add_schedule_run(160, t2, status="in_progress", conclusion=None)
                d1 = module.admit_periodic(self.api, self.context(tick1), t2, digest="definition")
                self.assertTrue(d1["run_full"])
                self.assertEqual(d1["reason"], "due")

                # Suppose the single retry also fails transiently -> circuit-break next tick.
                tick1.update(status="completed", conclusion="timed_out")
                self.api.jobs[(160, 1)] = [
                    dict(name="periodic-admission", status="completed", conclusion="success", run_attempt=1),
                    dict(name="select", status="completed", conclusion="success", run_attempt=1, started_at=t2.isoformat()),
                    dict(name="explicit-full-gate", status="completed", conclusion="cancelled", run_attempt=1, steps=[]),
                ]
                self.api.artifacts[160] = [{"id": 1600, "name": "ci-periodic-admission-160-1", "expired": False}]
                self.api.payloads[1600] = d1
                t3 = t2 + timedelta(hours=4)
                tick2 = self.add_schedule_run(161, t3, status="in_progress", conclusion=None)
                d2 = module.admit_periodic(self.api, self.context(tick2), t3, digest="definition")
                self.assertFalse(d2["run_full"])
                self.assertEqual(d2["reason"], "transient_failure_circuit_break")

    def test_validate_admission_rejects_invalid_suppression_receipts(self):
        now = self.base_time + timedelta(hours=6)
        tick = self.add_schedule_run(170, now, status="in_progress", conclusion=None)
        valid = module.admit_periodic(self.api, self.context(tick), now, digest="definition")
        for mutator in (
            lambda r: r.pop("verification_identity"),
            lambda r: r["verification_identity"].update(workflow_id=999),
            lambda r: r["verification_identity"].update(definition_sha256=""),
            lambda r: r.update(freshness_seconds=module.CADENCE_SECONDS - 1),
            lambda r: r.update(freshness_seconds=3600),
            lambda r: r["previous_full"].update(conclusion="failure"),
            lambda r: r.update(reason="deterministic_failure_circuit_break"),
        ):
            broken = copy.deepcopy(valid)
            mutator(broken)
            with self.assertRaises(ValueError):
                module.validate_admission(broken, tick, self.api.repository, {module.FULL_WORKFLOW: 8, module.WORKFLOW: 7})

    def test_trusted_main_workflow_dispatch_restores_health_and_feeds_same_sha_idempotency(self):
        self.api.runs = []
        dispatch_time = self.base_time + timedelta(hours=1)
        manual = dict(
            self.green, id=77, event="workflow_dispatch", head_branch="main", head_sha=A,
            created_at=dispatch_time.isoformat(), run_started_at=dispatch_time.isoformat(),
            updated_at=(dispatch_time + timedelta(minutes=25)).isoformat(),
            status="completed", conclusion="success",
        )
        manual_receipt = copy.deepcopy(self.receipt)
        manual_receipt["context"].update(
            run_id=77, run_attempt=1, event_name="workflow_dispatch", workflow_sha=A,
            workflow_ref=f"nil-studio/oasis7/{module.FULL_WORKFLOW}@refs/heads/main",
        )
        manual_receipt["plan"].update(
            source_sha=A, tested_sha=A, policy_sha=A, execution_profile="candidate-full",
        )
        selection_payload = {
            "scope": "explicit-full", "execution_profile": "candidate-full",
            "source_sha": A, "tested_sha": A, "policy_sha": A,
        }
        self.api.runs.append(manual)
        self.api.jobs[(77, 1)] = [
            dict(name="select", status="completed", conclusion="success", run_attempt=1,
                 started_at=dispatch_time.isoformat(),
                 completed_at=(dispatch_time + timedelta(minutes=1)).isoformat()),
            dict(name="explicit-full-gate", status="completed", conclusion="success", run_attempt=1),
        ]
        self.api.artifacts[77] = [
            {"id": 7701, "name": "ci-selection-77-1", "expired": False},
            {"id": 7702, "name": "ci-full-result-77-1", "expired": False},
        ]
        self.api.payloads[7701] = selection_payload
        self.api.payloads[7702] = manual_receipt

        report = module.periodic_health(self.api, dispatch_time + timedelta(minutes=30))
        self.assertEqual(report["run_id"], 77)
        self.assertEqual(report["last_successful_sha"], A)
        self.assertEqual(report["latest_observation"]["run_id"], 77)

        later = dispatch_time + timedelta(hours=6)
        self.clock_mock.now.return_value = later
        tick = self.add_schedule_run(177, later, status="in_progress", conclusion=None)
        decision = module.admit_periodic(self.api, self.context(tick), later, digest="definition")
        self.assertFalse(decision["run_full"])
        self.assertEqual(decision["reason"], "same_sha_verified")
        self.assertEqual(decision["previous_full"]["id"], 77)

    def test_candidate_or_unselected_workflow_dispatch_never_pollutes_main_health_or_admission(self):
        # Direct health() calls reject unverified workflow_dispatch records.
        raw_dispatch = dict(
            id=81, event="workflow_dispatch", head_branch="main", head_sha=A,
            created_at=self.base_time.isoformat(), status="completed", conclusion="success",
        )
        with self.assertRaisesRegex(ValueError, "no scheduled full run"):
            module.health([raw_dispatch], self.base_time + timedelta(minutes=10))

        # Candidate source_ref failure, active candidate dispatch, and pre-selection failure
        # must not poison green main health or block periodic admission.
        cand_time = self.base_time + timedelta(minutes=20)
        cand_failed = dict(
            self.green, id=82, event="workflow_dispatch", head_branch="main", head_sha=A,
            created_at=cand_time.isoformat(), run_started_at=cand_time.isoformat(),
            updated_at=(cand_time + timedelta(minutes=15)).isoformat(),
            status="completed", conclusion="failure",
        )
        self.api.runs.append(cand_failed)
        self.api.jobs[(82, 1)] = [
            dict(name="select", status="completed", conclusion="success", run_attempt=1,
                 started_at=cand_time.isoformat(),
                 completed_at=(cand_time + timedelta(minutes=1)).isoformat()),
            dict(name="explicit-full-gate", status="completed", conclusion="skipped", run_attempt=1),
        ]
        self.api.artifacts[82] = [{"id": 8201, "name": "ci-selection-82-1", "expired": False}]
        self.api.payloads[8201] = {
            "scope": "explicit-full", "execution_profile": "candidate-full",
            "source_sha": B, "tested_sha": B, "policy_sha": A,
        }

        unselected_active = dict(
            self.green, id=83, event="workflow_dispatch", head_branch="main", head_sha=A,
            created_at=(cand_time + timedelta(minutes=5)).isoformat(),
            run_started_at=(cand_time + timedelta(minutes=5)).isoformat(),
            updated_at=(cand_time + timedelta(minutes=6)).isoformat(),
            status="in_progress", conclusion=None,
        )
        self.api.runs.append(unselected_active)
        self.api.jobs[(83, 1)] = [
            dict(name="select", status="in_progress", conclusion=None, run_attempt=1,
                 started_at=(cand_time + timedelta(minutes=5)).isoformat()),
        ]
        self.api.artifacts[83] = []

        report = module.periodic_health(self.api, self.base_time + timedelta(hours=1))
        self.assertEqual(report["run_id"], 40)
        self.assertEqual(report["latest_observation"]["run_id"], 40)
        self.assertEqual(report["last_successful_sha"], A)

        due_time = self.base_time + timedelta(hours=5)
        self.clock_mock.now.return_value = due_time
        tick = self.add_schedule_run(184, due_time, head_sha=B, status="in_progress", conclusion=None)
        decision = module.admit_periodic(self.api, self.context(tick), due_time, digest="definition")
        self.assertTrue(decision["run_full"])
        self.assertEqual(decision["reason"], "due")
        self.assertEqual(decision["active_full_run_ids"], [])

    def test_older_manual_full_rerun_is_retained_for_failure_and_recovery(self):
        self.api.runs = []
        created = self.base_time - timedelta(days=3)
        rerun_start = self.base_time + timedelta(hours=1)
        manual = dict(
            self.green, id=85, run_attempt=2, event="workflow_dispatch", head_branch="main", head_sha=A,
            created_at=created.isoformat(), run_started_at=rerun_start.isoformat(),
            updated_at=(rerun_start + timedelta(minutes=20)).isoformat(),
            status="completed", conclusion="failure",
        )
        selection_payload = {
            "scope": "explicit-full", "execution_profile": "candidate-full",
            "source_sha": A, "tested_sha": A, "policy_sha": A,
        }
        self.api.runs.append(manual)
        self.api.jobs[(85, 2)] = [
            dict(name="select", status="completed", conclusion="success", run_attempt=2,
                 started_at=rerun_start.isoformat(),
                 completed_at=(rerun_start + timedelta(minutes=1)).isoformat()),
            dict(name="explicit-full-gate", status="completed", conclusion="failure", run_attempt=2,
                 steps=[{"name": "Validate all expected results", "conclusion": "failure"}]),
        ]
        self.api.artifacts[85] = [{"id": 8501, "name": "ci-selection-85-2", "expired": False}]
        self.api.payloads[8501] = selection_payload

        with self.assertRaisesRegex(ValueError, "latest scheduled full did not succeed"):
            module.periodic_health(self.api, rerun_start + timedelta(minutes=30))
        later = rerun_start + timedelta(hours=4)
        self.clock_mock.now.return_value = later
        tick = self.add_schedule_run(185, later, status="in_progress", conclusion=None)
        failed_decision = module.admit_periodic(self.api, self.context(tick), later, digest="definition")
        self.assertFalse(failed_decision["run_full"])
        self.assertEqual(failed_decision["reason"], "deterministic_failure_circuit_break")
        self.api.runs.remove(tick)

        rerun_ok = rerun_start + timedelta(hours=2)
        manual.update(run_attempt=3, run_started_at=rerun_ok.isoformat(),
                      updated_at=(rerun_ok + timedelta(minutes=25)).isoformat(), conclusion="success")
        manual_receipt = copy.deepcopy(self.receipt)
        manual_receipt["context"].update(
            run_id=85, run_attempt=3, event_name="workflow_dispatch", workflow_sha=A,
            workflow_ref=f"nil-studio/oasis7/{module.FULL_WORKFLOW}@refs/heads/main",
        )
        manual_receipt["plan"].update(
            source_sha=A, tested_sha=A, policy_sha=A, execution_profile="candidate-full",
        )
        self.api.jobs[(85, 3)] = [
            dict(name="select", status="completed", conclusion="success", run_attempt=3,
                 started_at=rerun_ok.isoformat(),
                 completed_at=(rerun_ok + timedelta(minutes=1)).isoformat()),
            dict(name="explicit-full-gate", status="completed", conclusion="success", run_attempt=3),
        ]
        self.api.artifacts[85] = [
            {"id": 8502, "name": "ci-selection-85-3", "expired": False},
            {"id": 8503, "name": "ci-full-result-85-3", "expired": False},
        ]
        self.api.payloads[8502] = selection_payload
        self.api.payloads[8503] = manual_receipt

        recovered = module.periodic_health(self.api, rerun_ok + timedelta(minutes=30))
        self.assertEqual(recovered["run_id"], 85)
        self.assertEqual(recovered["last_successful_sha"], A)


class ReadRetries(unittest.TestCase):
    def error(self, api, code, path="actions/workflows/rust.yml"):
        return urllib.error.HTTPError(api.root + path, code, "fixture HTTP failure", {}, io.BytesIO(b"failure"))

    def test_transient_get_recovers_and_counts_every_attempt(self):
        for code in (502, 503, 504):
            for failures in (1, 2):
                with self.subTest(code=code, failures=failures):
                    api = module.GitHub("nil-studio/oasis7", "test-only")
                    deadline = api.deadline
                    errors = [self.error(api, code) for _ in range(failures)]
                    with mock.patch.object(api.opener, "open", side_effect=errors + [Response({"id": 7})]) as opened, \
                         mock.patch.object(module.time, "sleep") as slept:
                        self.assertEqual(api.get("actions/workflows/rust.yml"), {"id": 7})
                    self.assertEqual(api.requests, failures + 1)
                    self.assertEqual(opened.call_count, failures + 1)
                    self.assertEqual(slept.call_args_list, [mock.call(0.5), mock.call(1.0)][:failures])
                    self.assertEqual(api.deadline, deadline)
                    self.assertTrue(all(error.fp.closed for error in errors))
                    for call in opened.call_args_list:
                        self.assertEqual(call.args[0].get_method(), "GET")
                        self.assertEqual(call.args[0].full_url, api.root + "actions/workflows/rust.yml")

    def test_persistent_transient_failure_stops_after_three_attempts(self):
        for code in (502, 503, 504):
            with self.subTest(code=code):
                api = module.GitHub("nil-studio/oasis7", "test-only")
                errors = [self.error(api, code) for _ in range(3)]
                with mock.patch.object(api.opener, "open", side_effect=errors + [Response({"id": 7})]) as opened, \
                     mock.patch.object(module.time, "sleep") as slept:
                    with self.assertRaises(urllib.error.HTTPError) as caught:
                        api.get("actions/workflows/rust.yml")
                self.assertIs(caught.exception, errors[-1])
                self.assertEqual(api.requests, 3)
                self.assertEqual(opened.call_count, 3)
                self.assertEqual(slept.call_args_list, [mock.call(0.5), mock.call(1.0)])

    def test_other_http_transport_and_assertion_errors_are_not_retried(self):
        api = module.GitHub("nil-studio/oasis7", "test-only")
        failures = [self.error(api, code) for code in (301, 302, 307, 400, 401, 403, 404, 408, 429, 500, 501)]
        failures += [urllib.error.URLError("unknown transport failure"), TimeoutError("read timed out"),
                     OSError("unknown read failure"), AssertionError("contract failed")]
        for failure in failures:
            with self.subTest(failure=str(failure)):
                before = api.requests
                with mock.patch.object(api.opener, "open", side_effect=failure) as opened, \
                     mock.patch.object(module.time, "sleep") as slept:
                    with self.assertRaises(type(failure)) as caught:
                        api.get("actions/workflows/rust.yml")
                self.assertIs(caught.exception, failure)
                self.assertEqual(api.requests, before + 1)
                opened.assert_called_once()
                slept.assert_not_called()

    def test_malformed_or_incomplete_success_responses_are_not_retried(self):
        for response, collection in ((io.BytesIO(b"{"), False),
                                      (io.BytesIO(b'{"id":7,"id":8}'), False),
                                      (Response({"total_count": 1}), True),
                                      (Response({"total_count": 2, "jobs": [{"id": 1}]}), True)):
            with self.subTest(collection=collection):
                api = module.GitHub("nil-studio/oasis7", "test-only")
                with mock.patch.object(api.opener, "open", return_value=response) as opened, \
                     mock.patch.object(module.time, "sleep") as slept:
                    with self.assertRaises(ValueError):
                        api.pages("jobs", "jobs") if collection else api.get("workflow")
                self.assertEqual(api.requests, 1)
                opened.assert_called_once()
                slept.assert_not_called()

    def test_retry_cannot_reset_exhausted_request_budget(self):
        api = module.GitHub("nil-studio/oasis7", "test-only")
        api.requests = module.MAX_API_REQUESTS - 1
        with mock.patch.object(api.opener, "open", side_effect=self.error(api, 503)) as opened, \
             mock.patch.object(module.time, "sleep") as slept:
            with self.assertRaisesRegex(ValueError, "budget exhausted; history is unknown"):
                api.get("actions/workflows/rust.yml")
        self.assertEqual(api.requests, module.MAX_API_REQUESTS)
        opened.assert_called_once()
        slept.assert_not_called()

    def test_retry_backoff_must_fit_remaining_shared_deadline(self):
        api = module.GitHub("nil-studio/oasis7", "test-only")
        now = [api.deadline - 5]
        def failed(*args, **kwargs):
            now[0] = api.deadline - 0.25
            raise self.error(api, 502)
        with mock.patch.object(module.time, "monotonic", side_effect=lambda: now[0]), \
             mock.patch.object(api.opener, "open", side_effect=failed) as opened, \
             mock.patch.object(module.time, "sleep") as slept:
            with self.assertRaisesRegex(ValueError, "budget exhausted; history is unknown"):
                api.get("actions/workflows/rust.yml")
        opened.assert_called_once()
        self.assertEqual(api.requests, 1)
        slept.assert_not_called()

    def test_retry_timeout_uses_original_deadline_after_backoff(self):
        api = module.GitHub("nil-studio/oasis7", "test-only")
        now = [api.deadline - 2]
        deadline = api.deadline
        def delay(seconds):
            now[0] += seconds
        with mock.patch.object(module.time, "monotonic", side_effect=lambda: now[0]), \
             mock.patch.object(api.opener, "open", side_effect=[self.error(api, 504), Response({"id": 7})]) as opened, \
             mock.patch.object(module.time, "sleep", side_effect=delay):
            self.assertEqual(api.get("actions/workflows/rust.yml"), {"id": 7})
        self.assertEqual([call.kwargs["timeout"] for call in opened.call_args_list], [2, 1.5])
        self.assertEqual(api.deadline, deadline)
        self.assertEqual(api.requests, 2)

    def test_retry_rechecks_deadline_after_wait_before_opening(self):
        api = module.GitHub("nil-studio/oasis7", "test-only")
        now = [api.deadline - 2]
        def delayed_wakeup(seconds):
            now[0] = api.deadline
        with mock.patch.object(module.time, "monotonic", side_effect=lambda: now[0]), \
             mock.patch.object(api.opener, "open", side_effect=self.error(api, 502)) as opened, \
             mock.patch.object(module.time, "sleep", side_effect=delayed_wakeup) as slept:
            with self.assertRaisesRegex(ValueError, "budget exhausted; history is unknown"):
                api.get("actions/workflows/rust.yml")
        opened.assert_called_once()
        slept.assert_called_once_with(0.5)
        self.assertEqual(api.requests, 1)

    def test_parallel_retries_share_budget_without_holding_its_lock_during_io(self):
        api = module.GitHub("nil-studio/oasis7", "test-only")
        api.requests = module.MAX_API_REQUESTS - 6
        barrier, lock, attempts = threading.Barrier(4), threading.Lock(), {}
        def failed(request, **kwargs):
            with lock:
                attempts[request.full_url] = attempts.get(request.full_url, 0) + 1
                first = attempts[request.full_url] == 1
            if first:
                barrier.wait(timeout=5)
            raise self.error(api, 503)
        def read(index):
            try:
                api.get(f"actions/runs/{index}")
                return True
            except (ValueError, urllib.error.HTTPError):
                return False
        with mock.patch.object(api.opener, "open", side_effect=failed) as opened, \
             mock.patch.object(module.time, "sleep"), module.ThreadPoolExecutor(max_workers=4) as reader:
            self.assertEqual(list(reader.map(read, range(4))), [False] * 4)
        self.assertEqual(api.requests, module.MAX_API_REQUESTS)
        self.assertEqual(opened.call_count, 6)
        self.assertEqual(len(attempts), 4)
        self.assertLessEqual(max(attempts.values()), 3)

    def test_later_page_can_recover_without_restarting_complete_earlier_pages(self):
        api = module.GitHub("nil-studio/oasis7", "test-only")
        responses = [Response({"total_count": 2, "jobs": [{"id": 1}]},
                              f'<{api.root}page2>; rel="next"'),
                     self.error(api, 503, "page2"), Response({"total_count": 2, "jobs": [{"id": 2}]})]
        with mock.patch.object(api.opener, "open", side_effect=responses) as opened, \
             mock.patch.object(module.time, "sleep"):
            self.assertEqual(api.pages("page1", "jobs"), [{"id": 1}, {"id": 2}])
        self.assertEqual([call.args[0].full_url for call in opened.call_args_list],
                         [api.root + path for path in ("page1", "page2", "page2")])
        self.assertEqual(api.requests, 3)

    def test_failed_later_page_never_qualifies_a_green_prefix(self):
        api = module.GitHub("nil-studio/oasis7", "test-only")
        _, green, _ = fixture()
        responses = [self.error(api, 404, "actions/workflows/rust-full.yml"),
                     Response({"id": 7}),
                     Response({"total_count": 2, "workflow_runs": [green]}, f'<{api.root}page2>; rel="next"'),
                     *[self.error(api, 502, "page2") for _ in range(3)]]
        with mock.patch.object(api.opener, "open", side_effect=responses) as opened, \
             mock.patch.object(module.time, "sleep"), mock.patch.object(api, "artifact") as download:
            with self.assertRaises(urllib.error.HTTPError):
                module.find_verified(api, A, CONFIG, "definition")
        download.assert_not_called()
        self.assertEqual(opened.call_count, 6)
        self.assertEqual(api.requests, 6)
        self.assertEqual([call.args[0].full_url for call in opened.call_args_list[-3:]], [api.root + "page2"] * 3)

    def test_retry_failure_cannot_publish_admission_files_or_success_output(self):
        receipt, _, _ = fixture()
        environment = {"GITHUB_" + key.upper(): str(value) for key, value in receipt["context"].items()}
        environment.update(GITHUB_SHA=A, GH_TOKEN="test-only")
        for exhausted in (False, True):
            with self.subTest(exhausted=exhausted), tempfile.TemporaryDirectory() as directory:
                api = module.GitHub("nil-studio/oasis7", "test-only")
                if exhausted:
                    api.requests = module.MAX_API_REQUESTS - 1
                output, github_output = Path(directory) / "admission.json", Path(directory) / "outputs"
                argv = ["ci-full-result.py", "admit-periodic", "--output", str(output), "--github-output", str(github_output)]
                with mock.patch.dict(os.environ, environment), mock.patch.object(sys, "argv", argv), \
                     mock.patch.object(module, "GitHub", return_value=api), \
                     mock.patch.object(module, "definition_digest", return_value="definition"), \
                     mock.patch.object(api.opener, "open", side_effect=[self.error(api, 502) for _ in range(3)]), \
                     mock.patch.object(module.time, "sleep"), mock.patch("builtins.print") as printed:
                    with self.assertRaises(ValueError if exhausted else urllib.error.HTTPError):
                        module.main()
                self.assertFalse(output.exists())
                self.assertFalse(github_output.exists())
                printed.assert_not_called()
                self.assertEqual(api.requests, module.MAX_API_REQUESTS if exhausted else 3)

    def test_artifact_storage_transient_failure_is_not_retried(self):
        api = module.GitHub("nil-studio/oasis7", "test-only")
        location = "https://artifacts.example.invalid/receipt.zip?signature=fixture"
        redirect = urllib.error.HTTPError(api.root, 302, "Found", {"Location": location}, None)
        storage_error = urllib.error.HTTPError(location, 503, "fixture storage failure", {}, None)
        with mock.patch.object(api.opener, "open", side_effect=redirect) as authenticated, \
             mock.patch.object(module.urllib.request, "urlopen", side_effect=storage_error) as storage, \
             mock.patch.object(module.time, "sleep") as slept:
            with self.assertRaises(urllib.error.HTTPError) as caught:
                api.artifact(9)
        self.assertIs(caught.exception, storage_error)
        authenticated.assert_called_once()
        storage.assert_called_once()
        slept.assert_not_called()
        self.assertEqual(api.requests, 2)

    def test_real_http_get_recovers_from_transient_status_and_keeps_identity(self):
        observed = []
        class Handler(BaseHTTPRequestHandler):
            def do_GET(self):
                observed.append((self.command, self.path, self.headers.get("Authorization")))
                status = (502, 504, 200)[min(len(observed) - 1, 2)]
                body = b'{"id":7}' if status == 200 else b"temporary failure"
                self.send_response(status)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
            def log_message(self, *args):
                pass
        server = HTTPServer(("127.0.0.1", 0), Handler)
        thread = threading.Thread(target=server.serve_forever, kwargs={"poll_interval": 0.01}, daemon=True)
        thread.start()
        try:
            api = module.GitHub("nil-studio/oasis7", "test-only")
            api.root = f"http://127.0.0.1:{server.server_port}/"
            api.opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), module.NoRedirect)
            self.assertEqual(api.get("actions/workflows/rust.yml"), {"id": 7})
            self.assertEqual(api.requests, 3)
            self.assertEqual(observed, [("GET", "/actions/workflows/rust.yml", "Bearer test-only")] * 3)
        finally:
            server.shutdown()
            thread.join(timeout=5)
            server.server_close()
        self.assertFalse(thread.is_alive())


class CollectionRecovery(unittest.TestCase):
    def client(self):
        return module.GitHub("nil-studio/oasis7", "fixture-api-secret", recover_collections=True)

    def facts(self, stderr):
        return [json.loads(line.split("collection read failed: ", 1)[1])
                for line in stderr.getvalue().splitlines()]

    def test_incomplete_default_collection_reports_only_bounded_context(self):
        api = module.GitHub("nil-studio/oasis7", "fixture-api-secret")
        stderr = io.StringIO()
        path = "actions/runs/42/attempts/2/jobs?private-query=fixture-secret"
        with mock.patch.object(api.opener, "open", return_value=Response({
                "total_count": 2, "jobs": [{"id": 1, "name": "private-response-body"}]})) as opened, \
             redirect_stderr(stderr):
            with self.assertRaisesRegex(ValueError, "API collection incomplete"):
                api.pages(path, "jobs")
        opened.assert_called_once()
        self.assertEqual(self.facts(stderr), [{
            "endpoint": "attempt_jobs", "collection": "jobs", "page": 1, "attempt": 1,
            "expected_count": 2, "reported_count": 2, "actual_count": 1, "has_next": False,
            "failure": "incomplete_count",
        }])
        for secret in ("fixture-api-secret", "private-query", "fixture-secret", "private-response-body", "https://"):
            self.assertNotIn(secret, stderr.getvalue())

    def test_count_recovery_restarts_every_page_without_retaining_a_green_prefix(self):
        for changed_count in (False, True):
            with self.subTest(changed_count=changed_count):
                api = self.client()
                path = "actions/workflows/7/runs?event=schedule&per_page=100"
                next_url = api.root + path + "&page=2"
                responses = [
                    Response({"total_count": 3, "workflow_runs": [{"id": 1, "conclusion": "success"}]},
                             f'<{next_url}>; rel="next"'),
                    Response({"total_count": 4 if changed_count else 3, "workflow_runs": [{"id": 2}]}),
                    Response({"total_count": 2, "workflow_runs": [{"id": 8, "conclusion": "failure"}]},
                             f'<{next_url}>; rel="next"'),
                    Response({"total_count": 2, "workflow_runs": [{"id": 9, "conclusion": "cancelled"}]}),
                ]
                stderr = io.StringIO()
                with mock.patch.object(api.opener, "open", side_effect=responses) as opened, redirect_stderr(stderr):
                    result = api.pages(path, "workflow_runs")
                self.assertEqual(result, [{"id": 8, "conclusion": "failure"}, {"id": 9, "conclusion": "cancelled"}])
                self.assertEqual([call.args[0].full_url for call in opened.call_args_list],
                                 [api.root + path, next_url, api.root + path, next_url])
                self.assertEqual(api.requests, 4)
                facts = self.facts(stderr)
                self.assertEqual(len(facts), 1)
                self.assertEqual(facts[0]["failure"], "changed_count" if changed_count else "incomplete_count")
                self.assertEqual((facts[0]["page"], facts[0]["actual_count"]), (2, 2))

    def test_persistent_count_mismatch_stops_after_three_complete_attempts(self):
        api = self.client()
        stderr = io.StringIO()
        responses = [Response({"total_count": 2, "artifacts": [{"id": 1}]}) for _ in range(3)]
        with mock.patch.object(api.opener, "open", side_effect=responses) as opened, redirect_stderr(stderr):
            with self.assertRaisesRegex(ValueError, "API collection incomplete"):
                api.pages("actions/runs/42/artifacts?per_page=100", "artifacts")
        self.assertEqual(opened.call_count, 3)
        self.assertEqual(api.requests, 3)
        self.assertEqual([fact["attempt"] for fact in self.facts(stderr)], [1, 2, 3])

    def test_read_bounded_reassembles_multi_record_socket_chunks_up_to_limit(self):
        class MultiChunkResponse:
            def __init__(self, chunks, content_length=None):
                self._chunks = list(chunks)
                self.headers = {"Link": ""}
                if content_length is not None:
                    self.headers["Content-Length"] = str(content_length)

            def __enter__(self):
                return self

            def __exit__(self, *args):
                return False

            def read(self, limit=None):
                if not self._chunks:
                    return b""
                head = self._chunks.pop(0)
                if limit is not None and len(head) > limit:
                    self._chunks.insert(0, head[limit:])
                    return head[:limit]
                return head

        body = json.dumps({"total_count": 2, "workflow_runs": [{"id": 1, "pad": "x" * 90000}, {"id": 2, "pad": "y" * 90000}]}).encode()
        chunks = [body[:65536], body[65536:131072], body[131072:]]
        api = self.client()
        with mock.patch.object(api.opener, "open", return_value=MultiChunkResponse(chunks, len(body))) as opened:
            runs = api.pages("actions/workflows/7/runs?per_page=100", "workflow_runs")
        opened.assert_called_once()
        self.assertEqual([r["id"] for r in runs], [1, 2])

    def test_truncated_stream_and_remote_disconnect_recover_when_enabled(self):
        class TruncatedStream:
            headers = {"Link": ""}

            def __enter__(self):
                return self

            def __exit__(self, *args):
                return False

            def read(self, _limit=None):
                import http.client
                raise http.client.IncompleteRead(b'{"total_count": 2')

        class RawResponse(io.BytesIO):
            def __init__(self, raw, headers=None):
                super().__init__(raw)
                self.headers = dict({"Link": ""}, **(headers or {}))

            def __enter__(self):
                return self

            def __exit__(self, *args):
                return False

        import http.client
        for mode, second_step, expected_failure in (
            ("incomplete_read", TruncatedStream(), "response_error"),
            ("short_content_length", RawResponse(b'{"total_count": 2}', {"Content-Length": "100"}), "response_error"),
            ("truncated_json", RawResponse(b'{"total_count": 2, "workflow_r'), "invalid_json"),
            ("remote_disconnected", http.client.RemoteDisconnected("closed"), "request_error"),
        ):
            with self.subTest(mode=mode):
                api = self.client()
                path = "actions/workflows/7/runs?event=schedule&per_page=1"
                next_url = api.root + path + "&page=2"
                responses = [
                    Response({"total_count": 2, "workflow_runs": [{"id": 1}]}, f'<{next_url}>; rel="next"'),
                    second_step,
                    Response({"total_count": 2, "workflow_runs": [{"id": 1}]}, f'<{next_url}>; rel="next"'),
                    Response({"total_count": 2, "workflow_runs": [{"id": 2}]}),
                ]
                stderr = io.StringIO()
                with mock.patch.object(api.opener, "open", side_effect=responses) as opened, \
                        mock.patch.object(module.time, "sleep") as slept, redirect_stderr(stderr):
                    items = api.pages(path, "workflow_runs")
                self.assertEqual([item["id"] for item in items], [1, 2])
                self.assertEqual(opened.call_count, 4)
                self.assertEqual(api.requests, 4)
                slept.assert_called_once_with(0.5)
                facts = self.facts(stderr)
                self.assertEqual(len(facts), 1)
                self.assertEqual((facts[0]["attempt"], facts[0]["page"], facts[0]["failure"]), (1, 2, expected_failure))

    def test_persistent_truncated_json_stops_after_three_attempts(self):
        class RawResponse(io.BytesIO):
            headers = {"Link": ""}

            def __init__(self):
                super().__init__(b'{"total_count": 1, "work')

            def __enter__(self):
                return self

            def __exit__(self, *args):
                return False

        api = self.client()
        stderr = io.StringIO()
        with mock.patch.object(api.opener, "open", side_effect=[RawResponse() for _ in range(3)]) as opened, \
                mock.patch.object(module.time, "sleep") as slept, redirect_stderr(stderr):
            with self.assertRaises(json.JSONDecodeError):
                api.pages("actions/workflows/7/runs?per_page=1", "workflow_runs")
        self.assertEqual(opened.call_count, 3)
        self.assertEqual(api.requests, 3)
        self.assertEqual([call.args[0] for call in slept.call_args_list], [0.5, 1.0])
        facts = self.facts(stderr)
        self.assertEqual([fact["attempt"] for fact in facts], [1, 2, 3])
        self.assertEqual([fact["failure"] for fact in facts], ["invalid_json"] * 3)

    def test_default_and_duplicate_json_key_do_not_enter_collection_recovery(self):
        class RawResponse(io.BytesIO):
            def __init__(self, raw):
                super().__init__(raw)
                self.headers = {"Link": ""}

            def __enter__(self):
                return self

            def __exit__(self, *args):
                return False

        api_default = module.GitHub("nil-studio/oasis7", "fixture-api-secret")
        stderr = io.StringIO()
        with mock.patch.object(api_default.opener, "open", return_value=RawResponse(b'{"total_count":')) as opened, \
                mock.patch.object(module.time, "sleep") as slept, redirect_stderr(stderr):
            with self.assertRaises(json.JSONDecodeError):
                api_default.pages("actions/runs/9/attempts/1/jobs?per_page=100", "jobs")
        opened.assert_called_once()
        slept.assert_not_called()

        api_recover = self.client()
        stderr_dup = io.StringIO()
        with mock.patch.object(
            api_recover.opener,
            "open",
            return_value=RawResponse(b'{"total_count": 1, "total_count": 1, "jobs": []}'),
        ) as opened_dup, mock.patch.object(module.time, "sleep") as slept_dup, redirect_stderr(stderr_dup):
            with self.assertRaisesRegex(ValueError, "duplicate JSON key"):
                api_recover.pages("actions/runs/9/attempts/1/jobs?per_page=100", "jobs")
        opened_dup.assert_called_once()
        slept_dup.assert_not_called()

    def test_invalid_fields_identities_and_links_do_not_enter_count_recovery(self):
        cases = [
            ({"total_count": True, "jobs": []}, ""),
            ({"total_count": -1, "jobs": []}, ""),
            ({"total_count": 2}, ""),
            ({"total_count": 3, "jobs": [{"id": 1}, {"id": 1}]}, ""),
            ({"total_count": 2, "jobs": [{"id": "1"}]}, ""),
            ({"total_count": 2, "jobs": [{"id": 1}]}, '<https://private.example.invalid/?secret=x>; rel="next"'),
        ]
        for data, link in cases:
            with self.subTest(data=data):
                api = self.client()
                stderr = io.StringIO()
                with mock.patch.object(api.opener, "open", return_value=Response(data, link)) as opened, \
                     redirect_stderr(stderr):
                    with self.assertRaises(ValueError):
                        api.pages("actions/runs/42/attempts/2/jobs", "jobs")
                opened.assert_called_once()
                self.assertEqual(len(self.facts(stderr)), 1)
                self.assertNotIn("private.example", stderr.getvalue())
                self.assertNotIn("secret=x", stderr.getvalue())

    def test_cycle_or_duplicate_identity_wins_over_a_concurrent_count_change(self):
        for invalid in ("cycle", "duplicate"):
            with self.subTest(invalid=invalid):
                api = self.client()
                path = "actions/workflows/7/runs?per_page=100"
                next_url = api.root + path + "&page=2"
                responses = [Response({"total_count": 2, "workflow_runs": [{"id": 1}]},
                                      f'<{next_url}>; rel="next"'),
                             Response({"total_count": 3, "workflow_runs": [{"id": 1 if invalid == "duplicate" else 2}]},
                                      f'<{api.root + path}>; rel="next"' if invalid == "cycle" else "")]
                with mock.patch.object(api.opener, "open", side_effect=responses) as opened, \
                     redirect_stderr(io.StringIO()):
                    with self.assertRaisesRegex(ValueError, "cycle" if invalid == "cycle" else "duplicate"):
                        api.pages(path, "workflow_runs")
                self.assertEqual(opened.call_count, 2)

    def test_count_recovery_and_http_retries_share_the_original_budget(self):
        api = self.client()
        deadline = api.deadline
        transient = urllib.error.HTTPError(api.root, 503, "fixture temporary error", {}, io.BytesIO(b"private-body"))
        responses = [Response({"total_count": 1, "jobs": []}), transient,
                     Response({"total_count": 1, "jobs": [{"id": 7}]})]
        with mock.patch.object(api.opener, "open", side_effect=responses) as opened, \
             mock.patch.object(module.time, "sleep") as slept, redirect_stderr(io.StringIO()):
            self.assertEqual(api.pages("actions/runs/42/attempts/2/jobs", "jobs"), [{"id": 7}])
        self.assertEqual((api.requests, opened.call_count, api.deadline), (3, 3, deadline))
        slept.assert_called_once_with(0.5)

    def test_count_recovery_cannot_restore_exhausted_requests_or_time(self):
        for limit in ("requests", "deadline"):
            with self.subTest(limit=limit):
                api = self.client()
                clock = [api.deadline - 1]
                if limit == "requests":
                    api.requests = module.MAX_API_REQUESTS - 1
                def read(*args, **kwargs):
                    return Response({"total_count": 1, "jobs": []})
                def record(*args, **kwargs):
                    if limit == "deadline":
                        clock[0] = api.deadline
                with mock.patch.object(api.opener, "open", side_effect=read) as opened, \
                     mock.patch.object(module.time, "monotonic", side_effect=lambda: clock[0]), \
                     mock.patch("builtins.print", side_effect=record):
                    with self.assertRaisesRegex(ValueError, "budget exhausted; history is unknown"):
                        api.pages("actions/runs/42/attempts/2/jobs", "jobs")
                opened.assert_called_once()
                self.assertEqual(api.requests, module.MAX_API_REQUESTS if limit == "requests" else 1)

    def test_parallel_collection_recovery_shares_one_request_limit(self):
        api = self.client()
        api.requests = module.MAX_API_REQUESTS - 6
        barrier, lock, seen = threading.Barrier(4), threading.Lock(), set()
        def incomplete(request, **kwargs):
            with lock:
                first = request.full_url not in seen
                seen.add(request.full_url)
            if first:
                barrier.wait(timeout=5)
            return Response({"total_count": 1, "jobs": []})
        def read(index):
            try:
                return api.pages(f"actions/runs/{index + 1}/attempts/1/jobs", "jobs")
            except ValueError:
                return None
        with mock.patch.object(api.opener, "open", side_effect=incomplete) as opened, \
             redirect_stderr(io.StringIO()), module.ThreadPoolExecutor(max_workers=4) as reader:
            self.assertEqual(list(reader.map(read, range(4))), [None] * 4)
        self.assertEqual((api.requests, opened.call_count), (module.MAX_API_REQUESTS, 6))

    def periodic_fixture(self):
        scenario = PeriodicAdmission()
        scenario.setUp()
        failed = scenario.add_run(41, scenario.now - timedelta(minutes=20), conclusion="failure")
        scenario.api.jobs[(41, 1)] = [scenario.job("periodic-admission", "failure"),
                                      scenario.job("select", "skipped"), scenario.job("explicit-full-gate", "skipped")]
        current = scenario.add_run(90, scenario.now, status="in_progress", conclusion=None)
        # Production pagination verifies numeric identities before classification.
        for (run_id, attempt), jobs in scenario.api.jobs.items():
            for index, job in enumerate(jobs):
                job["id"] = run_id * 100 + index
        return scenario, current

    def run_periodic_command(self, command, directory, *, persistent=False):
        scenario, current = self.periodic_fixture()
        if command == "health":
            scenario.api.runs.remove(current)
        context = scenario.context(current)
        environment = {"GITHUB_" + key.upper(): str(value) for key, value in context.items()}
        environment.update(GITHUB_SHA=A, GH_TOKEN="fixture-api-secret")
        output, github_output = Path(directory) / "admission.json", Path(directory) / "outputs"
        argv = ["ci-full-result.py", command]
        if command == "admit-periodic":
            argv += ["--output", str(output), "--github-output", str(github_output)]
        created, requests = [], []
        client_type = module.GitHub
        def factory(*args, **kwargs):
            api = client_type(*args, **kwargs)
            def opened(request, **options):
                path = request.full_url.removeprefix(api.root)
                requests.append(path)
                if path in {"actions/workflows/rust.yml", "actions/workflows/rust-full.yml"} or path == "actions/runs/90":
                    return Response(scenario.api.get(path))
                key = "workflow_runs" if path.startswith("actions/workflows/") else path.split("?", 1)[0].rsplit("/", 1)[1]
                entries = scenario.api.pages(path, key)
                previous = sum(item == path for item in requests)
                count = len(entries) + int(key == "workflow_runs" and "created=" in path and
                                           (persistent or previous == 1 and sum("created=" in item for item in requests) == 1))
                return Response({"total_count": count, key: entries})
            api.opener.open = mock.Mock(side_effect=opened)
            created.append(api)
            return api
        stdout, stderr = io.StringIO(), io.StringIO()
        with mock.patch.dict(os.environ, environment), mock.patch.object(sys, "argv", argv), \
             mock.patch.object(module, "GitHub", side_effect=factory), \
             mock.patch.object(module, "definition_digest", return_value=None), \
             mock.patch.object(module, "datetime", wraps=datetime) as date, \
             redirect_stdout(stdout), redirect_stderr(stderr):
            date.now.return_value = scenario.now
            error = None
            try:
                module.main()
            except ValueError as exc:
                error = exc
        return output, github_output, stdout, stderr, created[0], requests, error

    def test_periodic_cli_recovers_before_publishing_and_keeps_prior_control_failure(self):
        with tempfile.TemporaryDirectory() as directory:
            output, github_output, stdout, stderr, api, requests, error = self.run_periodic_command("admit-periodic", directory)
            self.assertIsNone(error)
            receipt = json.loads(output.read_text())
            self.assertTrue(receipt["run_full"])
            self.assertEqual(receipt["previous_full"]["id"], 40)
            self.assertEqual(receipt["control_failure_run_ids"], [41])
            self.assertEqual(receipt["start_gap_seconds"], 4 * 3600)
            self.assertEqual(github_output.read_text(), "run_full=true\nreason=due\n")
            self.assertEqual(json.loads(stdout.getvalue()), receipt)
            self.assertEqual(len(self.facts(stderr)), 1)
            self.assertEqual(api.requests, len(requests))

    def test_periodic_cli_exhaustion_never_writes_a_partial_admission(self):
        with tempfile.TemporaryDirectory() as directory:
            output, github_output, stdout, stderr, api, requests, error = self.run_periodic_command(
                "admit-periodic", directory, persistent=True)
            self.assertIsInstance(error, ValueError)
            self.assertIn("API collection incomplete", str(error))
            self.assertFalse(output.exists())
            self.assertFalse(github_output.exists())
            self.assertEqual(stdout.getvalue(), "")
            self.assertEqual(len(self.facts(stderr)), 3)
            self.assertEqual(api.requests, 6)  # current run + workflows + three complete collection attempts

    def test_health_cli_can_recover_reads_without_clearing_a_previous_failure(self):
        with tempfile.TemporaryDirectory() as directory:
            _, _, stdout, stderr, _, _, error = self.run_periodic_command("health", directory)
            self.assertIsInstance(error, ValueError)
            self.assertIn("periodic admission failed", str(error))
            self.assertEqual(stdout.getvalue(), "")
            self.assertEqual(len(self.facts(stderr)), 1)

    def test_verify_cli_keeps_its_single_collection_attempt(self):
        _, green, _ = fixture()
        clients = []
        client_type = module.GitHub
        def factory(*args, **kwargs):
            api = client_type(*args, **kwargs)
            api.opener.open = mock.Mock(side_effect=[
                urllib.error.HTTPError(api.root + "actions/workflows/rust-full.yml", 404, "Not Found", {}, io.BytesIO()),
                Response({"id": 7}),
                Response({"total_count": 2, "workflow_runs": [green]})])
            clients.append(api)
            return api
        environment = dict(GITHUB_REPOSITORY="nil-studio/oasis7", GH_TOKEN="fixture-api-secret", GITHUB_WORKFLOW_SHA=A)
        stdout, stderr = io.StringIO(), io.StringIO()
        with mock.patch.dict(os.environ, environment), \
             mock.patch.object(sys, "argv", ["ci-full-result.py", "verify", "--source", A]), \
             mock.patch.object(module, "GitHub", side_effect=factory), \
             mock.patch.object(module, "validate_publication_source"), \
             mock.patch.object(module, "require_default_ancestor"), \
             mock.patch.object(module, "definition_digest", return_value="definition"), \
             redirect_stdout(stdout), redirect_stderr(stderr):
            with self.assertRaisesRegex(ValueError, "API collection incomplete"):
                module.main()
        self.assertEqual(clients[0].requests, 3)
        self.assertEqual(clients[0].opener.open.call_count, 3)
        self.assertEqual(stdout.getvalue(), "")
        self.assertEqual([fact["attempt"] for fact in self.facts(stderr)], [1])

    def test_real_http_collection_recovers_only_after_a_complete_response(self):
        observed = []
        class Handler(BaseHTTPRequestHandler):
            def do_GET(self):
                observed.append((self.path, self.headers.get("Authorization")))
                body = json.dumps({"total_count": 1, "jobs": [] if len(observed) == 1 else [{"id": 7}]}).encode()
                self.send_response(200)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
            def log_message(self, *args):
                pass
        server = HTTPServer(("127.0.0.1", 0), Handler)
        thread = threading.Thread(target=server.serve_forever, kwargs={"poll_interval": 0.01}, daemon=True)
        thread.start()
        try:
            api = self.client()
            api.root = f"http://127.0.0.1:{server.server_port}/"
            api.opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), module.NoRedirect)
            stderr = io.StringIO()
            with redirect_stderr(stderr):
                self.assertEqual(api.pages("actions/runs/42/attempts/2/jobs", "jobs"), [{"id": 7}])
            self.assertEqual(api.requests, 2)
            self.assertEqual(observed, [("/actions/runs/42/attempts/2/jobs", "Bearer fixture-api-secret")] * 2)
            self.assertEqual(len(self.facts(stderr)), 1)
        finally:
            server.shutdown()
            thread.join(timeout=5)
            server.server_close()
        self.assertFalse(thread.is_alive())


class HealthAndConsumers(unittest.TestCase):
    def test_no_run_stale_and_failed_are_visible(self):
        now = datetime(2026, 10, 30, 12, tzinfo=timezone.utc)
        run = dict(id=42, event="schedule", head_branch="main", head_sha=A,
                   created_at=(now - timedelta(minutes=10)).isoformat(), status="completed", conclusion="success")
        self.assertEqual(42, module.health([run], now)["run_id"])
        for runs in ([], [dict(run, conclusion="failure")],
                     [dict(run, created_at=(now - timedelta(hours=8)).isoformat())]):
            with self.assertRaises(ValueError):
                module.health(runs, now)

    def test_health_reports_recent_start_terminal_and_last_success_separately(self):
        now = datetime(2026, 10, 30, 12, tzinfo=timezone.utc)
        success = dict(id=40, event="schedule", head_branch="main", head_sha=A,
                       created_at="2026-10-30T08:00:00Z", updated_at="2026-10-30T09:00:00Z",
                       status="completed", conclusion="success")
        active = dict(success, id=41, head_sha=B, created_at="2026-10-30T11:50:00Z",
                      updated_at="2026-10-30T11:51:00Z", status="in_progress", conclusion=None)
        report = module.health([success, active], now)
        self.assertEqual(report["latest_start"]["run_id"], 41)
        self.assertEqual(report["latest_terminal"]["run_id"], 40)
        self.assertEqual(report["last_successful_run"]["run_id"], 40)
        self.assertEqual(report["last_successful_sha"], A)
        self.assertEqual(report["commit_range"], {"base": A, "head": B})
        self.assertEqual(report["overdue_run_ids"], [])
        with self.assertRaisesRegex(ValueError, "no successful scheduled run"):
            module.health([active], now)

    def test_new_pending_run_cannot_hide_an_older_overdue_scheduled_run(self):
        now = datetime(2026, 10, 30, 12, tzinfo=timezone.utc)
        success = dict(id=40, event="schedule", head_branch="main", head_sha=A,
                       created_at="2026-10-30T08:00:00Z", updated_at="2026-10-30T09:00:00Z",
                       status="completed", conclusion="success")
        pending = dict(success, id=42, head_sha=B, created_at="2026-10-30T11:50:00Z",
                       updated_at="2026-10-30T11:50:00Z", status="queued", conclusion=None)
        for status in ("in_progress", "queued"):
            overdue = dict(success, id=39, created_at="2026-10-30T06:00:00Z",
                           updated_at="2026-10-30T11:59:00Z", status=status, conclusion=None)
            with self.subTest(status=status), self.assertRaisesRegex(ValueError, "execution budget") as caught:
                module.health([success, overdue, pending], now)
            report = json.loads(str(caught.exception).split("; schedule facts: ", 1)[1])
            self.assertEqual(report["overdue_run_ids"], [39])
            self.assertEqual(report["latest_start"]["run_id"], 42)

    def test_failed_terminal_remains_visible_until_a_later_success(self):
        now = datetime(2026, 10, 30, 12, tzinfo=timezone.utc)
        success = dict(id=40, event="schedule", head_branch="main", head_sha=A,
                       created_at="2026-10-30T04:00:00Z", updated_at="2026-10-30T05:00:00Z",
                       status="completed", conclusion="success")
        failed = dict(success, id=41, head_sha=B, created_at="2026-10-30T08:00:00Z",
                      updated_at="2026-10-30T10:00:00Z", conclusion="failure")
        pending = dict(success, id=42, head_sha="c" * 40, created_at="2026-10-30T11:50:00Z",
                       updated_at="2026-10-30T11:50:00Z", status="queued", conclusion=None)
        with self.assertRaisesRegex(ValueError, "has not restored health") as caught:
            module.health([success, failed, pending], now)
        report = json.loads(str(caught.exception).split("; schedule facts: ", 1)[1])
        self.assertEqual(report["latest_terminal"]["run_id"], 41)
        self.assertEqual(report["last_successful_sha"], A)
        recovered = dict(pending, status="completed", conclusion="success", updated_at="2026-10-30T11:59:00Z")
        restored = module.health([success, failed, recovered], now)
        self.assertEqual(restored["last_successful_run"]["run_id"], 42)
        self.assertEqual(restored["last_successful_sha"], recovered["head_sha"])

    def test_health_cli_limits_history_and_does_not_qualify_a_release(self):
        now = datetime(2026, 10, 30, 12, tzinfo=timezone.utc)
        _, run, jobs = fixture()
        run.update(
                   created_at="2026-10-30T11:00:00Z", updated_at="2026-10-30T11:30:00Z",
                   status="completed", conclusion="success")
        api = History([run], artifacts={42: [{"id": 4202, "name": "ci-full-result-42-2", "expired": False}]},
                      jobs={(42, 2): jobs})
        with mock.patch.object(sys, "argv", ["ci-full-result.py", "health"]), \
             mock.patch.dict(os.environ, GITHUB_REPOSITORY="nil-studio/oasis7", GH_TOKEN="test-only"), \
             mock.patch.object(module, "GitHub", return_value=api), \
             mock.patch.object(module, "datetime", wraps=datetime) as clock, \
             mock.patch.object(module, "find_verified") as qualifier, mock.patch("builtins.print") as printed:
            clock.now.return_value = now
            module.main()
        query = urllib.parse.parse_qs(urllib.parse.urlsplit(api.queries[0]).query)
        self.assertEqual(query["created"], [">=2026-10-28T12:00:00Z"])
        self.assertEqual(query["event"], ["schedule"])
        self.assertEqual(query["branch"], ["main"])
        self.assertEqual(json.loads(printed.call_args.args[0])["last_successful_sha"], A)
        qualifier.assert_not_called()
        self.assertEqual(api.downloads, [])

    def test_retained_rollback_keeps_recovery_and_normal_promotion_checks_retained_source(self):
        sys.path.insert(0, str(ROOT / "scripts"))
        spec = importlib.util.spec_from_file_location("ecs_cli_for_full_tests", ROOT / "scripts/ecs-preview-release.py")
        ecs = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(ecs)
        with mock.patch.object(ecs.subprocess, "run") as runner:
            ecs.verify_full_for_publish(B, rollback=True)
            runner.assert_not_called()
            ecs.verify_full_for_publish(B)
            self.assertEqual(["verify", "--source", B], runner.call_args.args[0][-3:])
            self.assertTrue(runner.call_args.kwargs["check"])
        with mock.patch.object(ecs.subprocess, "run", side_effect=subprocess.CalledProcessError(1, [])):
            with self.assertRaises(subprocess.CalledProcessError):
                ecs.verify_full_for_publish(B)

    def test_ecs_publisher_checks_retained_manifest_before_any_publish(self):
        sys.path.insert(0, str(ROOT / "scripts"))
        spec = importlib.util.spec_from_file_location("ecs_publish_boundary", ROOT / "scripts/ecs-preview-release.py")
        ecs = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(ecs)
        release = B + "/10-1"
        manifest = dict(schema_version=1, release_id=release, source_sha=B,
                        archive_key="preview/releases/" + release + "/bundle.tar.gz", archive_sha256="c" * 64,
                        platform="linux-x64", components=["player"],
                        compatibility=dict(program_contract="v1", persistence_contract="v1", identity_contract="v1"))
        environment = dict(GITHUB_EVENT_NAME="workflow_dispatch", GITHUB_REF="refs/heads/main",
                           GITHUB_WORKFLOW_SHA=A, GITHUB_SHA=A, GITHUB_REPOSITORY="nil-studio/oasis7",
                           GITHUB_RUN_ID="100", GITHUB_RUN_NUMBER="100")
        argv = ["ecs-preview-release.py", "--endpoint", "https://oss.example.invalid", "--bucket", "fixture",
                "--prefix", "preview", "--retained-release", release]
        store = mock.Mock(spec=ecs.OssStore)
        store.get.return_value = json.dumps(manifest)
        events = []
        def verified(command, *, check):
            self.assertEqual(command[-3:], ["verify", "--source", B])
            self.assertTrue(check)
            events.append("verified retained source")
        def published(*args):
            self.assertEqual(args[1]["source_sha"], B)
            events.append("published")
            return {}
        with mock.patch.dict(os.environ, environment), mock.patch.object(sys, "argv", argv), \
             mock.patch.object(ecs, "OssStore", return_value=store), mock.patch("builtins.print"), \
             mock.patch.object(ecs, "publish", side_effect=published) as publish, \
             mock.patch.object(ecs.subprocess, "run", side_effect=verified) as verify:
            ecs.main()
            self.assertEqual(events, ["verified retained source", "published"])
            publish.reset_mock()
            verify.side_effect = subprocess.CalledProcessError(1, [])
            with self.assertRaises(subprocess.CalledProcessError):
                ecs.main()
            publish.assert_not_called()
            verify.reset_mock()
            with mock.patch.object(sys, "argv", argv + ["--rollback"]):
                ecs.main()
            verify.assert_not_called()
            self.assertTrue(publish.call_args.args[-1])


class MainFastRangeRecoveryTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.repo = Path(self.temp.name) / "repo"
        self.repo.mkdir()
        self.git("init", "-q", "-b", "main")
        self.git("config", "user.name", "Fixture")
        self.git("config", "user.email", "fixture@example.invalid")
        self.commits = []
        for idx in range(5):
            (self.repo / "file.txt").write_text(f"step {idx}\n", encoding="utf-8")
            self.git("add", ".")
            self.git("commit", "-qm", f"m{idx}")
            self.commits.append(self.git("rev-parse", "HEAD"))

    def git(self, *args):
        return subprocess.check_output(
            ["git", "-C", str(self.repo), *args], text=True, stderr=subprocess.PIPE
        ).strip()

    def make_api(self, runs, deferred_run_ids=()):
        deferred_ids = set(deferred_run_ids)
        api = mock.Mock()
        def fake_get(path):
            if path == "actions/workflows/rust.yml":
                return {"id": 7}
            if path.startswith("actions/workflows/7/runs?"):
                query = urllib.parse.parse_qs(path.split("?", 1)[1])
                page = int(query["page"][0])
                batch = runs[(page - 1) * 100: page * 100]
                return {"total_count": len(runs), "workflow_runs": batch}
            if path.startswith("actions/runs/") and path.endswith("/artifacts?per_page=100"):
                run_id = int(path.split("/")[2])
                if run_id in deferred_ids:
                    return {"total_count": 1, "artifacts": [{"name": f"{module.MAIN_FAST_DEFERRED_ARTIFACT_PREFIX}{run_id}-1"}]}
                return {"total_count": 0, "artifacts": []}
            raise AssertionError(f"unexpected path: {path}")
        api.get.side_effect = fake_get
        return api

    def run_item(self, run_id, sha, status="completed", conclusion="success", *, event="push", branch="main", updated_at="2026-11-24T08:00:00Z"):
        return {
            "id": run_id, "workflow_id": 7, "path": module.WORKFLOW,
            "event": event, "head_branch": branch, "head_sha": sha,
            "status": status, "conclusion": conclusion, "updated_at": updated_at,
        }

    def test_keeps_before_when_immediate_prior_push_succeeded_or_history_pruned(self):
        m0, m1, m2, _, _ = self.commits
        api_green = self.make_api([self.run_item(11, m1, "completed", "success")])
        self.assertEqual(module.resolve_main_fast_base(api_green, self.repo, m1, m2), m1)
        # Empty / 90-day-pruned history must not widen falsely past event.before.
        api_empty = self.make_api([])
        self.assertEqual(module.resolve_main_fast_base(api_empty, self.repo, m1, m2), m1)

    def test_widens_across_cancelled_failed_in_progress_and_intermediate_commits(self):
        m0, m1, m2, m3, m4 = self.commits
        # m0 succeeded, m1 had no run (multi-commit push with m2), m2 cancelled, m3 in_progress, m4 current
        runs = [
            self.run_item(40, m4, "in_progress", None),
            self.run_item(30, m3, "in_progress", None),
            self.run_item(20, m2, "completed", "cancelled"),
            self.run_item(10, m0, "completed", "success"),
        ]
        api = self.make_api(runs)
        self.assertEqual(
            module.resolve_main_fast_base(api, self.repo, m3, m4, current_run_id=40),
            m0,
        )
        # When m1 was cancelled and m0 has no recorded run (initial push), widen to m0 (parent of m1).
        api_initial = self.make_api([self.run_item(21, m1, "completed", "cancelled")])
        self.assertEqual(module.resolve_main_fast_base(api_initial, self.repo, m1, m2), m0)

    def test_widens_across_cooldown_deferred_main_fast_runs(self):
        m0, m1, m2, m3, _ = self.commits
        # m2 completed with success ONLY because main-fast-admission deferred it; m0 was the real verified run.
        runs = [
            self.run_item(30, m2, "completed", "success", updated_at="2026-11-24T09:00:00Z"),
            self.run_item(20, m1, "completed", "cancelled", updated_at="2026-11-24T08:30:00Z"),
            self.run_item(10, m0, "completed", "success", updated_at="2026-11-24T08:00:00Z"),
        ]
        api = self.make_api(runs, deferred_run_ids={30})
        self.assertEqual(module.resolve_main_fast_base(api, self.repo, m2, m3), m0)

    def test_admit_main_fast_enforces_cooldown_ignores_deferred_and_allows_failure_recovery(self):
        m0, m1, m2, _, _ = self.commits
        now = datetime(2026, 11, 24, 9, 30, 0, tzinfo=timezone.utc)
        # Last verified green run completed 90 min ago (< 120 min cooldown), newer deferred & cancelled runs ignored.
        runs_active = [
            self.run_item(30, m2, "completed", "success", updated_at="2026-11-24T09:10:00Z"),
            self.run_item(25, m1, "completed", "cancelled", updated_at="2026-11-24T08:50:00Z"),
            self.run_item(10, m0, "completed", "success", updated_at="2026-11-24T08:00:00Z"),
        ]
        decision = module.admit_main_fast(self.make_api(runs_active, deferred_run_ids={30}), now)
        self.assertFalse(decision["run_main_fast"])
        self.assertEqual(decision["reason"], "cooldown_active")
        self.assertEqual(decision["last_verified_run_id"], 10)
        self.assertEqual(decision["elapsed_seconds"], 5400)
        self.assertEqual(decision["remaining_seconds"], 1800)

        # Once 120 min have elapsed, admit immediately.
        now_elapsed = datetime(2026, 11, 24, 10, 0, 0, tzinfo=timezone.utc)
        decision_ok = module.admit_main_fast(self.make_api(runs_active, deferred_run_ids={30}), now_elapsed)
        self.assertTrue(decision_ok["run_main_fast"])
        self.assertEqual(decision_ok["reason"], "cooldown_elapsed")

        # When the most recent executed run failed, bypass cooldown so fixes verify promptly.
        runs_failed = [
            self.run_item(20, m1, "completed", "failure", updated_at="2026-11-24T09:20:00Z"),
            self.run_item(10, m0, "completed", "success", updated_at="2026-11-24T08:00:00Z"),
        ]
        decision_recover = module.admit_main_fast(self.make_api(runs_failed), now)
        self.assertTrue(decision_recover["run_main_fast"])
        self.assertEqual(decision_recover["reason"], "recover_after_non_success")

        # Empty history admits immediately.
        decision_empty = module.admit_main_fast(self.make_api([]), now)
        self.assertTrue(decision_empty["run_main_fast"])
        self.assertEqual(decision_empty["reason"], "no_recent_executed_main_fast")

    def test_admit_main_fast_bypasses_cooldown_on_cache_rotation_files_only(self):
        m0, m1, _, _, _ = self.commits
        now = datetime(2026, 11, 24, 9, 30, 0, tzinfo=timezone.utc)
        runs = [self.run_item(10, m0, "completed", "success", updated_at="2026-11-24T08:00:00Z")]

        # Ordinary source change between m0 and m1 keeps cooldown active.
        decision_normal = module.admit_main_fast(self.make_api(runs), now, repo_root=self.repo, head_sha=m1)
        self.assertFalse(decision_normal["run_main_fast"])
        self.assertEqual(decision_normal["reason"], "cooldown_active")
        # Missing/unfetched commit falls back safely to cooldown_active.
        decision_missing = module.admit_main_fast(self.make_api(runs), now, repo_root=self.repo, head_sha="f" * 40)
        self.assertFalse(decision_missing["run_main_fast"])
        self.assertEqual(decision_missing["reason"], "cooldown_active")
        # Cache-rotating file changes bypass cooldown immediately.
        for rel in ("Cargo.lock", "rust-toolchain.toml", ".cargo/config.toml", "scripts/ci-workspace-cache.py",
                    "scripts/ci-rust-cache-admission.py", ".github/workflows/_reusable-rust-ordinary-builds.yml"):
            with self.subTest(path=rel):
                target = self.repo / rel
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_text(f"updated {rel}\n")
                self.git("add", rel)
                self.git("commit", "-m", f"update {rel}")
                head = self.git("rev-parse", "HEAD")
                decision = module.admit_main_fast(self.make_api(runs), now, repo_root=self.repo, head_sha=head)
                self.assertTrue(decision["run_main_fast"])
                self.assertEqual(decision["reason"], "cache_rotation_bypass")
                self.assertIn(rel, decision["cache_rotation_files"])
                self.git("reset", "--hard", m1)

    def test_rejects_non_ancestor_before_and_never_narrows_wide_push(self):
        import inspect
        self.assertEqual(
            inspect.signature(module.resolve_main_fast_base).parameters["max_commits"].default,
            160,
        )
        m0, m1, m2, m3, m4 = self.commits
        api = self.make_api([self.run_item(30, m3, "completed", "success")])
        # Push already spans m1..m4 (> max_commits=2): must keep m1, never narrow to m3!
        self.assertEqual(module.resolve_main_fast_base(api, self.repo, m1, m4, max_commits=2), m1)
        with self.assertRaisesRegex(ValueError, "not an ancestor"):
            module.resolve_main_fast_base(api, self.repo, m4, m2)

    def test_cli_reads_main_fast_base_token_and_validates_capability_digest(self):
        m0, m1, m2, _, _ = self.commits
        api = self.make_api([
            self.run_item(20, m1, "completed", "cancelled"),
            self.run_item(10, m0, "completed", "success"),
        ])
        env = dict(GITHUB_REPOSITORY="nil-studio/oasis7", MAIN_FAST_BASE_TOKEN="tok", GITHUB_RUN_ID="99")
        argv = ["ci-full-result.py", "resolve-main-fast-base",
                "--repo-root", str(self.repo), "--before", m1, "--head", m2]
        out = io.StringIO()
        with mock.patch.dict(os.environ, env, clear=False), \
             mock.patch.object(sys, "argv", argv), \
             mock.patch.object(module, "GitHub", return_value=api) as gh_cls, \
             redirect_stdout(out):
            module.main()
        self.assertEqual(out.getvalue().strip(), m0)
        gh_cls.assert_called_once_with("nil-studio/oasis7", "tok")
        # Also verify admit-main-fast CLI output + github-output wiring.
        receipt_path = Path(self.temp.name) / "main-fast-admission.json"
        gh_out_path = Path(self.temp.name) / "gh-output.txt"
        gh_out_path.write_text("", encoding="utf-8")
        admit_argv = ["ci-full-result.py", "admit-main-fast",
                      "--output", str(receipt_path), "--github-output", str(gh_out_path),
                      "--cooldown-seconds", "0"]
        out2 = io.StringIO()
        with mock.patch.dict(os.environ, env, clear=False), \
             mock.patch.object(sys, "argv", admit_argv), \
             mock.patch.object(module, "GitHub", return_value=api), \
             mock.patch.object(module, "datetime", wraps=datetime) as clock, \
             redirect_stdout(out2):
            clock.now.return_value = datetime(2026, 11, 24, 10, tzinfo=timezone.utc)
            module.main()
        self.assertIn("run_main_fast=true\n", gh_out_path.read_text(encoding="utf-8"))
        self.assertTrue(json.loads(receipt_path.read_text(encoding="utf-8"))["run_main_fast"])
        for bad_field in ("main_fast_range_recovery_version", "main_fast_coalesce_concurrency_version",
                          "draft_pr_heavy_ci_skip_version",
                          "auxiliary_workflow_consolidation_version",
                          "ordinary_dynamic_partition_version", "contract_job_consolidation_version",
                          "ordinary_scope_config_slice_version", "standalone_cargo_manifest_scope_version",
                          "workspace_member_cargo_manifest_scope_version", "scoped_production_cfg_version",
                          "ordinary_controls_in_rust_baseline_version",
                          "workspace_support_direct_gate_version",
                          "custody_node_shards_version",
                          "command_center_offline_version"):
            bad_cfg = json.dumps(dict(CONFIG, **{bad_field: 9})).encode()
            def fake_check_output(cmd, **_kwargs):
                target = cmd[-1]
                if target.endswith(":scripts/ci-required-scope.json"):
                    return bad_cfg
                return (ROOT / target.split(":", 1)[1]).read_bytes()
            with mock.patch.object(module.subprocess, "check_output", side_effect=fake_check_output):
                with self.assertRaisesRegex(ValueError, f"invalid trusted .*{bad_field}"):
                    module.definition_digest(self.repo, A)

    def test_consolidated_full_receipt_requires_skipped_retired_jobs_and_direct_producer_xor(self):
        receipt, run, jobs = fixture()
        receipt["plan"]["contract_job_consolidation_version"] = CONFIG["contract_job_consolidation_version"]
        receipt["plan"]["command_center_offline_version"] = CONFIG["command_center_offline_version"]
        del receipt["needs"]["oasis7-test-build"]
        receipt["needs"]["oasis7-test-build-candidate"] = {"result": "skipped"}
        receipt["needs"]["oasis7-test-build-trusted"] = {"result": "success"}
        for group in CONFIG["group_jobs"]:
            receipt["needs"][group.replace("_", "-")] = {"result": "skipped"}
        verified = module.verify_receipt(receipt, run, jobs, source=A, repository="nil-studio/oasis7",
                                         workflow_id=7, config=CONFIG, digest="definition")
        self.assertEqual(verified, receipt)
        for retired_job in ("command-center", "compile-metrics", "consensus", "pixel-world-bridge",
                            "viewer-performance-report", "packaging-contracts",
                            "cargo-tooling-contracts", "windows-rollout",
                            "operational-contracts"):
            broken = copy.deepcopy(receipt)
            broken["needs"][retired_job] = {"result": "success"}
            with self.subTest(retired_job=retired_job), self.assertRaises(ValueError):
                module.verify_receipt(broken, run, jobs, source=A, repository="nil-studio/oasis7",
                                      workflow_id=7, config=CONFIG, digest="definition")

    def test_consolidation_v6_full_receipt_allows_removed_retired_jobs(self):
        v6_cfg = copy.deepcopy(CONFIG)
        v6_cfg["contract_job_consolidation_version"] = 6
        v6_cfg["group_jobs"]["launcher_web"] = "baseline"
        receipt, run, jobs = fixture()
        receipt["plan"]["contract_job_consolidation_version"] = 6
        receipt["plan"]["command_center_offline_version"] = CONFIG["command_center_offline_version"]
        del receipt["needs"]["oasis7-test-build"]
        receipt["needs"]["oasis7-test-build-candidate"] = {"result": "skipped"}
        receipt["needs"]["oasis7-test-build-trusted"] = {"result": "success"}
        for group in v6_cfg["group_jobs"]:
            receipt["needs"][group.replace("_", "-")] = {"result": "skipped"}
        for removed_job in ("launcher-web", "operational-contracts", "packaging-contracts"):
            receipt["needs"].pop(removed_job, None)
        verified = module.verify_receipt(receipt, run, jobs, source=A, repository="nil-studio/oasis7",
                                         workflow_id=7, config=v6_cfg, digest="definition")
        self.assertEqual(verified, receipt)
        broken = copy.deepcopy(receipt)
        broken["needs"]["workflow-governance"] = {"result": "cancelled"}
        with self.assertRaises(ValueError):
            module.verify_receipt(broken, run, jobs, source=A, repository="nil-studio/oasis7",
                                  workflow_id=7, config=v6_cfg, digest="definition")


class DualWorkflowIdentityTests(unittest.TestCase):
    def test_resolve_verify_and_merge_dual_workflows(self):
        self.assertEqual(module.resolve_full_workflows(History([])), {module.WORKFLOW: 7})
        self.assertEqual(module.resolve_full_workflows(History([], full_workflow_id=8)),
                         {module.FULL_WORKFLOW: 8, module.WORKFLOW: 7})
        receipt, run, jobs = fixture()
        valid, ref = {module.WORKFLOW: 7, module.FULL_WORKFLOW: 8}, lambda wf: f"nil-studio/oasis7/{wf}@refs/heads/main"
        run.update(id=88, workflow_id=8, path=module.FULL_WORKFLOW, created_at="2026-10-30T10:00:00Z",
                   run_started_at="2026-10-30T10:00:00Z", updated_at="2026-10-30T10:30:00Z")
        receipt["context"].update(run_id=88, workflow_ref=ref(module.FULL_WORKFLOW))
        kw = dict(source=A, repository="nil-studio/oasis7", valid_workflows=valid, config=CONFIG, digest="definition")
        self.assertEqual(module.verify_receipt(receipt, run, jobs, **kw), receipt)
        mismatch = copy.deepcopy(receipt)
        mismatch["context"]["workflow_ref"] = ref(module.WORKFLOW)
        with self.assertRaises(ValueError):
            module.verify_receipt(mismatch, run, jobs, **kw)
        adm_ctx = dict(receipt["context"], source_sha=A)
        module.validate_admission_context(adm_ctx, run, "nil-studio/oasis7", valid)
        with self.assertRaises(ValueError):
            module.validate_admission_context(dict(adm_ctx, workflow_ref=ref(module.WORKFLOW)), run, "nil-studio/oasis7", valid)
        now = datetime(2026, 10, 30, 12, tzinfo=timezone.utc)
        api = History([run], artifacts={88: [{"id": 8802, "name": "ci-full-result-88-2", "expired": False}]},
                      payloads={8802: receipt}, jobs={(88, 2): jobs}, full_workflow_id=8)
        with mock.patch.object(module, "datetime", wraps=datetime) as clock:
            clock.now.return_value = now
            self.assertEqual(module.find_verified(api, A, CONFIG, "definition")["context"]["run_id"], 88)
        history, observed, resolved = module.periodic_history(api, now)
        self.assertEqual(resolved, {module.FULL_WORKFLOW: 8, module.WORKFLOW: 7})
        self.assertEqual(([i["run"]["id"] for i in history], [i["id"] for i in observed]), ([88], [88]))


for _cls_name in ("SameShaIdempotencyAndCircuitBreakerTests", "ReadRetries", "CollectionRecovery", "HealthAndConsumers", "MainFastRangeRecoveryTests", "DualWorkflowIdentityTests"):
    setattr(_base, _cls_name, globals()[_cls_name])


if __name__ == "__main__":
    unittest.main()
