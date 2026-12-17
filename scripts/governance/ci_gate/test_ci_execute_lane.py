"""Cross-parity tests verifying oasis7-ci execute-lane matches ci-formal-plan.py and ci-test-artifacts.py."""
from __future__ import annotations

import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

REPO_ROOT = Path(__file__).resolve().parents[3]
if str(REPO_ROOT / "scripts/governance") not in sys.path:
    sys.path.insert(0, str(REPO_ROOT / "scripts/governance"))

from ci_gate.execute_lane_policy import dump_execute_lane_policy_json  # noqa: E402


def _load_module(name: str, path: Path):
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def _ensure_oasis7_ci_bin() -> Path:
    bin_path = REPO_ROOT / "tools/oasis7-ci/target/debug/oasis7-ci"
    subprocess.run(
        [
            "cargo",
            "build",
            "--manifest-path",
            str(REPO_ROOT / "tools/oasis7-ci/Cargo.toml"),
            "--locked",
            "--offline",
        ],
        check=True,
        capture_output=True,
        text=True,
    )
    return bin_path


class ExecuteLaneParityTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.bin = _ensure_oasis7_ci_bin()
        cls.formal_mod = _load_module("ci_formal_plan", REPO_ROOT / "scripts/ci-formal-plan.py")
        cls.artifacts_mod = _load_module("ci_test_artifacts", REPO_ROOT / "scripts/ci-test-artifacts.py")
        cls.scope_path = REPO_ROOT / "scripts/ci-required-scope.json"
        cls.formal_suites_path = REPO_ROOT / "scripts/ci-formal-process-suites.json"
        cls.head_sha = subprocess.check_output(
            ["git", "-C", str(REPO_ROOT), "rev-parse", "HEAD"], text=True
        ).strip()

    def test_formal_plan_shards_and_all_required_args_phases_match_python(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            tmp = Path(td)
            pol_path = tmp / "lane_policy.json"
            pol_path.write_text(dump_execute_lane_policy_json(), encoding="utf-8")

            scope_doc = json.loads(self.scope_path.read_text(encoding="utf-8"))
            anchor_pkg = next(iter(sorted(self.artifacts_mod._UNIVERSAL_V2_ANCHORS)))
            wasm_pkgs = list(self.artifacts_mod.PORTABLE_REQUIRED_PACKAGES)

            targeted_plan = {
                "fast_plan_version": 1,
                "execution_profile": "pr-fast",
                "scope": "targeted",
                "groups": ["rust_baseline", "oasis7_required"],
                "test_policy_changed": False,
                "oasis7_required_packages": [anchor_pkg],
                "oasis7_required_wasm_packages": wasm_pkgs[:1],
                "formal_full_profiles_only_version": 1,
                "formal_suites": [],
                "formal_shards": [],
                "ordinary_artifact_partition_version": 2,
                "ordinary_artifact_delivery_version": 2,
                "ordinary_controls_in_rust_baseline_version": 1,
                "ordinary_clippy_group": "rust_baseline",
                "ordinary_wasm_group": "rust_baseline",
                "ordinary_partitions": ["native-0", "native-1", "native-2", "native-3"],
                "ordinary_artifact_partitions": ["native-0", "native-1", "native-2", "native-3"],
                "source_sha": self.head_sha,
                "tested_sha": self.head_sha,
                "architecture": {"source": self.head_sha, "tested": self.head_sha},
                "ordinary_execution_contract": {
                    "version": 1,
                    "mode": "artifact-v2",
                    "candidate_container_eligible": True,
                    "supports_universal_v2": False,
                    "logical_harness_aliases": {},
                    "artifact_partitions": ["native-0", "native-1", "native-2", "native-3"],
                    "partitions": ["native-0", "native-1", "native-2", "native-3"],
                    "required_wasm_packages": wasm_pkgs[:1],
                    "required_host_docker_wasm_fixtures": [],
                    "delegated_clippy": [],
                    "deferred_cases": {},
                },
            }
            plan_path = tmp / "targeted_plan.json"
            plan_path.write_text(json.dumps(targeted_plan), encoding="utf-8")

            # 1. formal-plan selection & aggregation parity
            py_sel = self.formal_mod.selected(targeted_plan, scope_doc["groups"])
            rs_sel = json.loads(
                subprocess.check_output(
                    [
                        str(self.bin),
                        "execute-lane",
                        "formal-plan",
                        "--plan-file",
                        str(plan_path),
                        "--config",
                        str(self.scope_path),
                        "--lane-policy",
                        str(pol_path),
                        "--json",
                    ],
                    text=True,
                )
            )["selected"]
            self.assertEqual(rs_sel, py_sel)

            for sel_bool, needs in (
                (
                    True,
                    {
                        "select": {"result": "success"},
                        "formal-test-build": {"result": "success"},
                        "formal-test-build-trusted": {"result": "skipped"},
                        "formal-process-tests": {"result": "success"},
                    },
                ),
                (
                    False,
                    {
                        "select": {"result": "success"},
                        "formal-test-build": {"result": "skipped"},
                        "formal-test-build-trusted": {"result": "skipped"},
                        "formal-process-tests": {"result": "skipped"},
                    },
                ),
            ):
                py_agg = self.formal_mod.aggregate(sel_bool, needs)
                rs_agg = subprocess.check_output(
                    [
                        str(self.bin),
                        "execute-lane",
                        "formal-plan",
                        "--lane-policy",
                        str(pol_path),
                        "--selected",
                        str(sel_bool).lower(),
                        "--needs",
                        json.dumps(needs),
                    ],
                    text=True,
                ).strip()
                self.assertEqual(rs_agg, py_agg)

            # 2. shards parity (unplanned complete + targeted empty)
            self.assertEqual(
                json.loads(
                    subprocess.check_output(
                        [
                            str(self.bin),
                            "execute-lane",
                            "shards",
                            "--formal-config",
                            str(self.formal_suites_path),
                            "--lane-policy",
                            str(pol_path),
                        ],
                        text=True,
                    )
                ),
                self.artifacts_mod.formal_shards(None),
            )
            self.assertEqual(
                json.loads(
                    subprocess.check_output(
                        [
                            str(self.bin),
                            "execute-lane",
                            "shards",
                            "--plan-file",
                            str(plan_path),
                            "--config",
                            str(self.scope_path),
                            "--formal-config",
                            str(self.formal_suites_path),
                            "--lane-policy",
                            str(pol_path),
                        ],
                        text=True,
                    )
                ),
                self.artifacts_mod.formal_shards(targeted_plan),
            )

            # 3. required-args parity across all phases (both plan=None and targeted_plan)
            env = dict(os.environ, SOURCE_SHA=self.head_sha)
            for current_plan, p_args in ((None, []), (targeted_plan, ["--plan-file", str(plan_path)])):
                for phase in (
                    "native",
                    "wasm",
                    "wasm-group",
                    "packages",
                    "baseline-checks",
                    "clippy-group",
                    "distfs-clippy-group",
                    "distfs-industry",
                ):
                    py_out = "\n".join(self.artifacts_mod.required_arguments(current_plan, phase))
                    rs_out = subprocess.check_output(
                        [
                            str(self.bin),
                            "execute-lane",
                            "required-args",
                            "--phase",
                            phase,
                            "--config",
                            str(self.scope_path),
                            "--lane-policy",
                            str(pol_path),
                            "--repo-root",
                            str(REPO_ROOT),
                            *p_args,
                        ],
                        env=env,
                        text=True,
                    ).rstrip("\n")
                    self.assertEqual(rs_out, py_out, f"mismatch on phase={phase}, plan={current_plan is not None}")

                py_cmds = self.artifacts_mod.required_native_commands(current_plan)
                rs_cmds = json.loads(
                    subprocess.check_output(
                        [
                            str(self.bin),
                            "execute-lane",
                            "required-args",
                            "--phase",
                            "native-commands",
                            "--config",
                            str(self.scope_path),
                            "--lane-policy",
                            str(pol_path),
                            "--repo-root",
                            str(REPO_ROOT),
                            *p_args,
                        ],
                        env=env,
                        text=True,
                    )
                )
                self.assertEqual(rs_cmds, py_cmds)

            py_dc = "\n".join(" ".join(c) for c in self.artifacts_mod.load_distfs_clippy_commands())
            rs_dc = subprocess.check_output(
                [
                    str(self.bin),
                    "execute-lane",
                    "required-args",
                    "--phase",
                    "distfs-clippy-commands",
                    "--config",
                    str(self.scope_path),
                    "--lane-policy",
                    str(pol_path),
                    "--repo-root",
                    str(REPO_ROOT),
                ],
                env=env,
                text=True,
            ).rstrip("\n")
            self.assertEqual(rs_dc, py_dc)

    def test_complete_profile_rejects_deferred_ordinary_cases(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            pol_path = Path(td) / "lane-policy.json"
            pol_path.write_text(dump_execute_lane_policy_json(), encoding="utf-8")
            complete_plan = {
                "fast_plan_version": 1,
                "formal_full_profiles_only_version": 1,
                "execution_profile": "periodic-full",
                "scope": "explicit-full",
                "groups": ["oasis7_required", "formal_process"],
                "formal_suites": [
                    "runtime-protocol",
                    "world-history",
                    "healthy-set",
                    "storage-recovery",
                    "lifecycle-cli",
                ],
                "formal_shards": [
                    "runtime-protocol",
                    "world-history",
                    "healthy-set",
                    "storage-recovery",
                    "lifecycle-cli",
                ],
                "formal_deferred_ordinary_cases": {"runtime-tests": ["tests::example"]},
                "ordinary_execution_contract": {
                    "version": 1,
                    "mode": "artifact-v2",
                    "candidate_container_eligible": True,
                    "supports_universal_v2": False,
                    "logical_harness_aliases": {},
                    "artifact_partitions": [],
                    "partitions": ["all"],
                    "required_wasm_packages": [],
                    "required_host_docker_wasm_fixtures": [],
                    "delegated_clippy": [],
                    "deferred_cases": {"runtime-tests": ["tests::example"]},
                },
            }
            with self.assertRaisesRegex(ValueError, "invalid deferred ordinary Formal inventory"):
                self.artifacts_mod.fast_plan(complete_plan)

            plan_path = Path(td) / "complete-deferred.json"
            plan_path.write_text(json.dumps(complete_plan), encoding="utf-8")
            res = subprocess.run(
                [
                    str(self.bin),
                    "execute-lane",
                    "required-args",
                    "--phase",
                    "partition",
                    "--ordinary-partition",
                    "all",
                    "--config",
                    str(self.scope_path),
                    "--lane-policy",
                    str(pol_path),
                    "--repo-root",
                    str(REPO_ROOT),
                    "--plan-file",
                    str(plan_path),
                    "--json",
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(res.returncode, 1)
            self.assertIn("invalid deferred ordinary Formal inventory", res.stderr)


if __name__ == "__main__":
    unittest.main()
