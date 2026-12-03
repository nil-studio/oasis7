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
_base = next(
    (m for m in list(sys.modules.values())
     if getattr(m, "__file__", None) and Path(m.__file__).resolve() == _BASE_PATH),
    None,
)
if _base is None:
    _BASE_SPEC = importlib.util.spec_from_file_location("ci_full_result_test_base", _BASE_PATH)
    _base = importlib.util.module_from_spec(_BASE_SPEC)
    sys.modules["ci_full_result_test_base"] = _base
    _BASE_SPEC.loader.exec_module(_base)

A = _base.A
B = _base.B
CONFIG = _base.CONFIG
History = _base.History
fixture = _base.fixture
module = _base.module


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


if __name__ == "__main__":
    unittest.main()
