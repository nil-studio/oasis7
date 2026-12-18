import copy
import importlib.util
import json
import subprocess
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]
SCOPE_CONFIG = REPO_ROOT / "scripts/ci-required-scope.json"
import sys, tempfile
sys.path.insert(0, str(Path(__file__).resolve().parent))
from gate_policy import dump_gate_policy_json

sys.path.insert(0, str(REPO_ROOT / "scripts/governance"))
from ci_gate.full_result_policy import load_native_legacy_shim
legacy_gate = load_native_legacy_shim("ci-required-result")


class VerifyGateParityTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        subprocess.run(
            ["cargo", "build", "--locked", "--offline", "--manifest-path", str(REPO_ROOT / "tools/oasis7-ci/Cargo.toml")],
            check=True,
        )
        cls.bin_path = REPO_ROOT / "tools/oasis7-ci/target/debug/oasis7-ci"
        cls.config_doc = json.loads(SCOPE_CONFIG.read_text(encoding="utf-8"))
        cls._tmp = tempfile.TemporaryDirectory(prefix="oasis7-ci-gate-pol-")
        cls.gate_policy_path = Path(cls._tmp.name) / "gate_policy.json"
        cls.gate_policy_path.write_text(dump_gate_policy_json(), encoding="utf-8")

    @classmethod
    def tearDownClass(cls) -> None:
        cls._tmp.cleanup()

    def _run_both_required(self, plan: dict, needs: dict) -> tuple[bool, bool]:
        py_ok = False
        try:
            jobs = legacy_gate.configured_group_jobs(self.config_doc, plan)
            retired = {j for j in legacy_gate.retired_group_jobs(self.config_doc, plan) if j in needs}
            legacy_gate.validate(plan, needs, jobs, retired_jobs=retired, config_doc=self.config_doc)
            py_ok = True
        except ValueError:
            py_ok = False

        proc = subprocess.run(
            [
                str(self.bin_path),
                "verify-gate",
                "--plan",
                json.dumps(plan),
                "--needs",
                json.dumps(needs),
                "--config",
                str(SCOPE_CONFIG),
                "--gate-policy",
                str(self.gate_policy_path),
                "--json",
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        rust_ok = proc.returncode == 0
        self.assertEqual(rust_ok, py_ok, f"mismatch for plan={plan}: py={py_ok}, rust={rust_ok}, out={proc.stdout} {proc.stderr}")
        return py_ok, rust_ok

    def test_v6_targeted_and_failure_matrix_parity(self) -> None:
        base_plan = {
            "scope": "targeted",
            "groups": ["baseline", "rust_baseline", "oasis7_required", "workspace_support"],
            "contract_job_consolidation_version": 6,
            "command_center_offline_version": 1,
            "workspace_support_direct_gate_version": 3,
            "workspace_support_partition_version": 1,
            "workspace_support_partitions": ["other"],
            "native_domain_consolidation_version": 1,
        }
        jobs = legacy_gate.configured_group_jobs(self.config_doc, base_plan)
        retired = legacy_gate.retired_group_jobs(self.config_doc, base_plan)
        needs = {"select": {"result": "success"}}
        for job in set(jobs.values()):
            sel = any(g in base_plan["groups"] for g, j in jobs.items() if j == job)
            needs[job] = {"result": "success" if sel else "skipped"}
        for rjob in retired:
            needs[rjob] = {"result": "skipped"}

        py_ok, _ = self._run_both_required(base_plan, needs)
        self.assertTrue(py_ok)

        # Selected job skipped -> both fail
        bad1 = copy.deepcopy(needs)
        bad1["oasis7-required"] = {"result": "skipped"}
        py_ok, _ = self._run_both_required(base_plan, bad1)
        self.assertFalse(py_ok)

        # Retired job succeeded instead of skipped -> both fail
        bad2 = copy.deepcopy(needs)
        bad2["consensus"] = {"result": "success"}
        py_ok, _ = self._run_both_required(base_plan, bad2)
        self.assertFalse(py_ok)

        # Extra dependency skipped -> both fail; succeeded -> both pass
        bad3 = copy.deepcopy(needs)
        bad3["rust-architecture"] = {"result": "skipped"}
        py_ok, _ = self._run_both_required(base_plan, bad3)
        self.assertFalse(py_ok)
        bad3["rust-architecture"] = {"result": "success"}
        py_ok, _ = self._run_both_required(base_plan, bad3)
        self.assertTrue(py_ok)

    def test_explicit_full_gate_schedule_and_candidate_parity(self) -> None:
        wf_sha = "a" * 40
        cand_sha = "b" * 40
        all_groups = list(self.config_doc["groups"])
        for is_cand in (False, True):
            src_sha = cand_sha if is_cand else wf_sha
            plan = {
                "scope": "explicit-full",
                "execution_profile": "candidate-full" if is_cand else "periodic-full",
                "check_inventory_version": 1,
                "source_sha": src_sha,
                "tested_sha": src_sha,
                "policy_sha": wf_sha,
                "groups": all_groups,
                "contract_job_consolidation_version": 6,
                "command_center_offline_version": 1,
                "workspace_support_direct_gate_version": 3,
                "workspace_support_partition_version": 1,
                "workspace_support_partitions": ["other"],
                "native_domain_consolidation_version": 1,
            }
            jobs = legacy_gate.configured_group_jobs(self.config_doc, plan)
            retired = legacy_gate.retired_group_jobs(self.config_doc, plan)
            needs = {"select": {"result": "success"}}
            for job in set(jobs.values()):
                needs[job] = {"result": "success"}
            for rjob in retired:
                needs[rjob] = {"result": "skipped"}
            needs["oasis7-test-build-candidate"] = {"result": "success" if is_cand else "skipped"}
            needs["oasis7-test-build-trusted"] = {"result": "skipped" if is_cand else "success"}
            needs["full-regression"] = {"result": "skipped" if is_cand else "success"}
            needs["candidate-full-regression"] = {"result": "success" if is_cand else "skipped"}

            event = "workflow_dispatch" if is_cand else "schedule"
            ref = "refs/heads/feature" if is_cand else "refs/heads/main"
            run_mode = "full" if is_cand else ""

            self.assertTrue(
                legacy_gate.validate_full(
                    plan,
                    needs,
                    jobs,
                    event_name=event,
                    ref=ref,
                    workflow_sha=wf_sha,
                    source_sha=src_sha,
                    run_mode=run_mode,
                    retired_jobs=retired,
                )
            )
            proc = subprocess.run(
                [
                    str(self.bin_path),
                    "verify-gate",
                    "--full",
                    "--plan",
                    json.dumps(plan),
                    "--needs",
                    json.dumps(needs),
                    "--config",
                    str(SCOPE_CONFIG),
                    "--gate-policy",
                    str(self.gate_policy_path),
                    "--event-name",
                    event,
                    "--ref",
                    ref,
                    "--workflow-sha",
                    wf_sha,
                    "--source-sha",
                    src_sha,
                    "--run-mode",
                    run_mode,
                    "--json",
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)




class TrustedBaselineContractsTests(unittest.TestCase):
    def test_fixed_tests_exist_in_repository_and_detect_tampered_candidate(self) -> None:
        from ci_gate import trusted_baseline_contracts as tbc

        for rel, methods in sorted(tbc.FIXED_TESTS.items()):
            target = REPO_ROOT / rel
            self.assertTrue(target.is_file(), f"missing FIXED_TESTS suite: {rel}")
            kind, ids = tbc.test_inventory(target.read_text(encoding="utf-8"))
            self.assertEqual(kind, "unittest")
            missing = sorted(set(methods) - set(ids))
            self.assertEqual(missing, [], f"missing FIXED_TESTS methods in {rel}: {missing}")

        with tempfile.TemporaryDirectory(prefix="tbc-synth-") as td:
            repo = Path(td)
            subprocess.run(["git", "init", "-q", "-b", "main", str(repo)], check=True)
            subprocess.run(["git", "-C", str(repo), "config", "user.name", "T"], check=True)
            subprocess.run(["git", "-C", str(repo), "config", "user.email", "t@example.invalid"], check=True)
            (repo / "scripts/tests").mkdir(parents=True)
            (repo / "scripts/impl.py").write_text("VALUE = 7\n", encoding="utf-8")
            (repo / "scripts/tests/impl.test.py").write_text(
                "import unittest, impl\n"
                "class T(unittest.TestCase):\n"
                "    def test_val(self): self.assertEqual(impl.VALUE, 7)\n",
                encoding="utf-8",
            )
            cfg = {
                "groups": ["baseline", "workflow_governance"],
                "workflow_governance_python_tests": ["scripts/tests/impl.test.py"],
                "python_control_contracts": {"scripts/impl.py": {"group": "workflow_governance", "tests": ["scripts/tests/impl.test.py"]}},
                "scoped_control_paths": {"scripts/impl.py": ["workflow_governance"]},
            }
            (repo / "scripts/ci-required-scope.json").write_text(json.dumps(cfg), encoding="utf-8")
            subprocess.run(["git", "-C", str(repo), "add", "."], check=True)
            subprocess.run(["git", "-C", str(repo), "commit", "-qm", "base"], check=True)
            base_sha = subprocess.check_output(["git", "-C", str(repo), "rev-parse", "HEAD"], text=True).strip()

            # Candidate breaks implementation AND tries to weaken test in candidate worktree
            (repo / "scripts/impl.py").write_text("VALUE = 99\n", encoding="utf-8")
            (repo / "scripts/tests/impl.test.py").write_text(
                "import unittest, impl\n"
                "class T(unittest.TestCase):\n"
                "    def test_val(self): self.assertEqual(impl.VALUE, 99)\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "-C", str(repo), "commit", "-qam", "cand"], check=True)
            cand_sha = subprocess.check_output(["git", "-C", str(repo), "rev-parse", "HEAD"], text=True).strip()

            plan = {
                "scope": "targeted",
                "execution_profile": "pr-fast",
                "groups": ["baseline", "workflow_governance"],
                "source_sha": cand_sha,
                "tested_sha": cand_sha,
                "policy_sha": base_sha,
                "python_control_tests": {"workflow_governance": ["scripts/tests/impl.test.py"]},
            }
            orig_fixed = dict(tbc.FIXED_TESTS)
            try:
                tbc.FIXED_TESTS.clear()
                with self.assertRaises(RuntimeError):
                    tbc.run_trusted_baseline_contracts(repo, base_sha, plan)
                (repo / "scripts/impl.py").write_text("VALUE = 7\n", encoding="utf-8")
                self.assertEqual(tbc.run_trusted_baseline_contracts(repo, base_sha, plan), 1)
            finally:
                tbc.FIXED_TESTS.clear()
                tbc.FIXED_TESTS.update(orig_fixed)


if __name__ == "__main__":

    unittest.main()
