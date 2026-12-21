#!/usr/bin/env python3
"""Comprehensive tests for R4 language-neutral dual-corpus replay harness and obligation auditor."""

from __future__ import annotations

import ast
import copy
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import tomllib
import unittest

REPO_ROOT = Path(__file__).resolve().parents[3]
CI_REPLAY_DIR = Path(__file__).resolve().parent
GOV_DIR = CI_REPLAY_DIR.parent
SCRIPTS_DIR = REPO_ROOT / "scripts"
CURATED_CORPUS_PATH = CI_REPLAY_DIR / "curated_corpus.json"

for _path in (str(GOV_DIR), str(SCRIPTS_DIR)):
    if _path not in sys.path:
        sys.path.insert(0, _path)

try:
    from ci_engine.dependency_impact import dependency_impact_candidates  # noqa: E402
except ImportError:
    def dependency_impact_candidates(roots, edges, *, proven_terminal_dev=()):
        roots = frozenset(roots)
        edges = frozenset(edges)
        terminal = frozenset(tuple(e) for e in proven_terminal_dev)
        if not terminal.issubset(edges) or any(kind != "dev" for _, _, kind in terminal):
            raise ValueError("terminal proof must identify an existing dev edge")
        reverse = {}
        for dependency, consumer, kind in edges:
            reverse.setdefault(dependency, set()).add((dependency, consumer, kind))
        def closure(stop_at_terminal):
            reached = set(roots)
            pending = list(roots)
            tests = set()
            while pending:
                for edge in reverse.get(pending.pop(), ()):
                    consumer = edge[1]
                    if stop_at_terminal and edge in terminal:
                        tests.add(consumer)
                    elif consumer not in reached:
                        reached.add(consumer)
                        pending.append(consumer)
            return frozenset(reached), frozenset(tests - reached)
        conservative, _ = closure(False)
        propagating, tests = closure(True)
        return conservative, propagating, tests
from ci_replay import (  # noqa: E402
    audit_corpus,
    audit_sample,
    build_live_plan_request_toml,
    extract_rolling_corpus,
    normalize_replay_output,
    normalize_v0_planner_output,
    run_compare,
    run_v0_selfcheck,
    validate_compile_unit_evidence,
)

REQUIRED_SCENARIO_IDS = (
    "pr_8630_typed_auth_cross_crate",
    "pr_8812_8833_policy_isolation",
    "pr_8818_host_docker_lane",
    "ordinary_non_cargo_route",
    "independent_two_pkg_evolution",
    "vendor_patch_consumer_closure",
    "negative_candidate_self_downgrade",
    "negative_missing_material",
)


def _load_curated_corpus() -> dict:
    return json.loads(CURATED_CORPUS_PATH.read_text(encoding="utf-8"))


def _sample_by_id(corpus: dict, sample_id: str) -> dict:
    for sample in corpus["samples"]:
        if sample.get("sample_id") == sample_id:
            return sample
    raise KeyError(f"missing sample {sample_id}")


class CuratedCorpusTests(unittest.TestCase):
    def test_curated_corpus_schema_and_all_eight_scenarios(self) -> None:
        corpus = _load_curated_corpus()
        self.assertEqual(corpus["corpus_schema_version"], 1)
        self.assertEqual(corpus["corpus_kind"], "curated")
        ids = [sample["sample_id"] for sample in corpus["samples"]]
        self.assertEqual(len(ids), 8)
        for req_id in REQUIRED_SCENARIO_IDS:
            self.assertIn(req_id, ids)

        pr_8630 = _sample_by_id(corpus, "pr_8630_typed_auth_cross_crate")
        self.assertEqual(pr_8630["head_sha"], "75f5292d2ef66289f23565ac50fcdad13231ca78")
        self.assertEqual(pr_8630["base_sha"], "e900ca0dfacc4e1b246e20d1982e6aca8e5dc2f7")
        self.assertEqual(pr_8630["profile"], "pr-fast")
        self.assertEqual(
            pr_8630["changed_paths"],
            [
                "crates/oasis7_client_api/src/lib.rs",
                "crates/oasis7_client_api/src/runtime_action_auth.rs",
                "crates/oasis7_world_service/src/consensus_action_payload.rs",
            ],
        )
        self.assertFalse(pr_8630["expected_obligations"]["expect_rejected"])
        self.assertEqual(
            pr_8630["expected_obligations"]["packages"],
            ["oasis7_world_service"],
        )
        self.assertIn("oasis7_required", pr_8630["expected_obligations"]["groups"])
        self.assertIn("oasis7_client_api", pr_8630["expected_obligations"]["affected_packages"])

        missing = _sample_by_id(corpus, "negative_missing_material")
        self.assertFalse(missing["preserved_material_complete"])

    def test_v0_selfcheck_reconciles_all_curated_scenarios_offline(self) -> None:
        corpus = _load_curated_corpus()
        report = run_v0_selfcheck(REPO_ROOT, corpus)
        self.assertEqual(report["schema_version"], 1)
        self.assertEqual(report["total_samples"], 8)
        self.assertEqual(report["passed_samples"], 7)
        self.assertEqual(report["failed_samples"], 0)
        self.assertEqual(report["incomplete_coverage_samples"], 1)
        self.assertEqual(report["coverage_regressions"], 0)
        self.assertEqual(report["lane_placement_regressions"], 0)
        self.assertEqual(report["scope_escalation_regressions"], 0)
        self.assertEqual(report["unproven_dedup_regressions"], 0)
        self.assertEqual(report["negative_case_failures"], 0)
        self.assertFalse(report["gate_passed"])
        self.assertEqual(report["execution_costs"]["real_execution_samples"], 0)
        self.assertEqual(report["execution_costs"]["real_execution_seconds"], 0.0)
        self.assertGreater(report["execution_costs"]["offline_replay_seconds"], 0.0)

        by_id = {row["sample_id"]: row for row in report["sample_results"]}
        self.assertEqual(by_id["negative_missing_material"]["status"], "incomplete_coverage")
        self.assertTrue(by_id["negative_candidate_self_downgrade"]["rejected_as_expected"])

        proc = subprocess.run(
            [
                sys.executable,
                str(CI_REPLAY_DIR / "replay_runner.py"),
                "replay-v0-selfcheck",
                "--repo-root",
                str(REPO_ROOT),
                "--corpus",
                str(CURATED_CORPUS_PATH),
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(proc.returncode, 0, msg=proc.stderr)
        cli_report = json.loads(proc.stdout)
        self.assertEqual(cli_report["passed_samples"], 7)
        self.assertEqual(cli_report["incomplete_coverage_samples"], 1)

    def test_dependency_impact_engine_preserves_cross_crate_and_vendor_closures(self) -> None:
        corpus = _load_curated_corpus()

        pr_8630 = _sample_by_id(corpus, "pr_8630_typed_auth_cross_crate")
        dep_8630 = pr_8630["preserved_materials"]["dependency_graph_fixture"]
        cons_8630, prop_8630, tests_8630 = dependency_impact_candidates(
            dep_8630["roots"],
            [tuple(edge) for edge in dep_8630["edges"]],
            proven_terminal_dev=dep_8630["proven_terminal_dev"],
        )
        self.assertEqual(set(cons_8630), {"oasis7_client_api", "oasis7_world_service"})
        self.assertEqual(set(prop_8630), {"oasis7_client_api", "oasis7_world_service"})
        self.assertEqual(set(tests_8630), set())

        vendor = _sample_by_id(corpus, "vendor_patch_consumer_closure")
        dep_vendor = vendor["preserved_materials"]["dependency_graph_fixture"]
        cons_vendor, prop_vendor, _ = dependency_impact_candidates(
            dep_vendor["roots"],
            [tuple(edge) for edge in dep_vendor["edges"]],
        )
        self.assertEqual(set(cons_vendor), set(dep_vendor["expected_reverse_closure"]))
        self.assertEqual(set(prop_vendor), set(dep_vendor["expected_reverse_closure"]))

    def test_engine_modules_contain_zero_business_crate_or_file_literals(self) -> None:
        forbidden_tokens = (
            "oasis7_client_api",
            "oasis7_world_service",
            "oasis7_chain_runtime",
            "oasis7_observability",
            "oasis7_viewer_codec",
            "oasis7_net",
            "crates/oasis7_",
            "runtime_action_auth",
            "consensus_action_payload",
            "iws_legacy_workload",
            "if-watch",
        )
        for filename in ("live_shadow_plan.py", "normalizer.py", "obligation_auditor.py", "replay_runner.py"):
            source = (CI_REPLAY_DIR / filename).read_text(encoding="utf-8")
            tree = ast.parse(source, filename=filename)
            string_literals = [
                node.value
                for node in ast.walk(tree)
                if isinstance(node, ast.Constant) and isinstance(node.value, str)
            ]
            for literal in string_literals:
                for token in forbidden_tokens:
                    self.assertNotIn(
                        token,
                        literal,
                        f"{filename} must not hardcode business identifier {token!r}",
                    )
            for token in forbidden_tokens:
                self.assertNotIn(token, source)


class NormalizerTests(unittest.TestCase):
    def test_normalizes_legacy_v0_shapes_to_canonical_v1(self) -> None:
        raw = {
            "scope": "targeted",
            "groups": ["oasis7_required", "baseline", "oasis7_required"],
            "ordinary_required_packages": ["pkg_b", "pkg_a"],
            "ordinary_execution": "artifact-v2",
            "ordinary_full_fast_targets": [
                {"package": "pkg_b", "target_kind": "test", "target_name": "z_test", "features": ["f2", "f1"]},
                "pkg_a",
            ],
            "ordinary_environment_placement": {
                "targets": [
                    {"package": "pkg_a", "target_kind": "test", "target_name": "host_only", "requires_host": True},
                    {"package": "pkg_b", "target_kind": "lib", "target_name": "pkg_b", "requires_host": False},
                ]
            },
            "ordinary_host_docker_targets": [{"package": "pkg_c", "target_kind": "bin", "target_name": "svc"}],
            "workspace_support_execution_contract": {
                "selected_profiles": ["sup_1"],
                "host_profiles": ["sup_host"],
                "image_profiles": ["sup_img"],
            },
            "ordinary_execution_contract": {
                "selected_packages": ["pkg_a", "pkg_b"],
                "host_docker_partitions": ["native-1", "native-0"],
                "candidate_container_eligible": False,
                "required_host_docker_wasm_fixtures": ["fix_b", "fix_a"],
            },
            "compile_unit_evidence": [
                {
                    "package": "pkg_a",
                    "target_kind": "lib",
                    "target_name": "pkg_a",
                    "compile_context": "ordinary-container",
                    "execution_mode": "nextest",
                    "profile": "pr-fast",
                    "default_features": True,
                    "features": ["b", "a"],
                    "input_fingerprint": "sha256:deadbeef",
                    "satisfied_by": "unit-1",
                }
            ],
            "cache_identities": ["key-b", "key-a"],
        }
        out = normalize_v0_planner_output("legacy-sample", raw)
        self.assertEqual(out["schema_version"], 1)
        self.assertEqual(out["carrier_kind"], "python-v0")
        self.assertEqual(out["status"], "ok")
        self.assertEqual(out["groups"], ["baseline", "oasis7_required"])
        self.assertEqual(out["selected_packages"], ["pkg_a", "pkg_b"])
        self.assertEqual(out["ordinary_execution_mode"], "artifact-v2")
        self.assertEqual(
            out["host_docker_targets"],
            ["pkg_a:test:host_only", "pkg_c:bin:svc"],
        )
        self.assertEqual(out["host_docker_partitions"], ["native-0", "native-1"])
        self.assertFalse(out["candidate_container_eligible"])
        self.assertEqual(out["workspace_support_profiles"], ["sup_1"])
        self.assertEqual(out["workspace_support_host_profiles"], ["sup_host"])
        self.assertEqual(out["workspace_support_image_profiles"], ["sup_img"])
        self.assertEqual(out["cache_identities"], ["key-a", "key-b"])
        self.assertEqual(out["compile_unit_evidence"][0]["features"], ["a", "b"])

    def test_malformed_or_conflicting_v0_outputs_fail_closed(self) -> None:
        cases = [
            "not-an-object",
            {},
            {"scope": "unknown-scope", "groups": ["baseline"]},
            {"scope": "targeted"},
            {"scope": "targeted", "groups": "baseline"},
            {"scope": "targeted", "groups": ["baseline"], "schema_version": 99},
            {
                "scope": "targeted",
                "groups": ["baseline"],
                "selected_packages": ["pkg_a"],
                "oasis7_required_packages": ["pkg_b"],
            },
        ]
        for idx, raw in enumerate(cases):
            with self.subTest(case=idx):
                norm = normalize_replay_output(f"bad-{idx}", raw)
                self.assertEqual(norm["status"], "incomplete_coverage")
                self.assertTrue(norm["failure_reason"])


class ObligationAuditorTests(unittest.TestCase):
    def _base_sample(self, **expected_overrides: object) -> dict:
        expected = {
            "expect_rejected": False,
            "scope": "targeted",
            "allow_scope_escalation": False,
            "groups": ["baseline", "rust_baseline", "oasis7_required"],
            "packages": ["pkg_alpha"],
            "zero_yaml_drift": True,
        }
        expected.update(expected_overrides)
        return {
            "sample_id": "synthetic_audit_sample",
            "base_sha": "a" * 40,
            "head_sha": "b" * 40,
            "profile": "pr-fast",
            "changed_paths": ["crates/pkg_alpha/src/lib.rs"],
            "preserved_material_complete": True,
            "expected_obligations": expected,
        }

    def _base_output(self, **overrides: object) -> dict:
        payload = {
            "schema_version": 1,
            "sample_id": "synthetic_audit_sample",
            "carrier_kind": "python-v0",
            "status": "ok",
            "scope": "targeted",
            "groups": ["baseline", "rust_baseline", "oasis7_required"],
            "selected_packages": ["pkg_alpha"],
            "host_docker_targets": [],
            "host_docker_partitions": [],
            "candidate_container_eligible": True,
            "compile_unit_evidence": [],
            "zero_yaml_drift": True,
        }
        payload.update(overrides)
        return normalize_replay_output("synthetic_audit_sample", payload)

    def test_detects_package_group_host_docker_and_scope_regressions(self) -> None:
        sample = self._base_sample(
            host_docker_targets=["pkg_alpha:test:host_only"],
            candidate_container_eligible=False,
        )
        baseline = self._base_output(
            host_docker_targets=["pkg_alpha:test:host_only"],
            host_docker_partitions=["native-0"],
            candidate_container_eligible=False,
        )

        dropped_pkg = self._base_output(
            selected_packages=[],
            host_docker_targets=["pkg_alpha:test:host_only"],
            host_docker_partitions=["native-0"],
            candidate_container_eligible=False,
        )
        res_pkg = audit_sample(sample, baseline, dropped_pkg)
        self.assertEqual(res_pkg["status"], "failed")
        self.assertEqual(res_pkg["regressions"][0]["type"], "missing_packages")

        dropped_group = self._base_output(
            groups=["baseline"],
            host_docker_targets=["pkg_alpha:test:host_only"],
            host_docker_partitions=["native-0"],
            candidate_container_eligible=False,
        )
        res_grp = audit_sample(sample, baseline, dropped_group)
        self.assertEqual(res_grp["status"], "failed")
        self.assertIn("missing_groups", [r["type"] for r in res_grp["regressions"]])

        downgraded_lane = self._base_output(
            host_docker_targets=[],
            host_docker_partitions=[],
            candidate_container_eligible=True,
        )
        res_lane = audit_sample(sample, baseline, downgraded_lane)
        self.assertEqual(res_lane["status"], "failed")
        lane_types = {r["type"] for r in res_lane["regressions"]}
        self.assertIn("missing_host_docker_targets", lane_types)
        self.assertIn("silent_container_downgrade", lane_types)

        escalated = self._base_output(
            scope="full",
            host_docker_targets=["pkg_alpha:test:host_only"],
            host_docker_partitions=["native-0"],
            candidate_container_eligible=False,
        )
        res_scope = audit_sample(sample, baseline, escalated)
        self.assertEqual(res_scope["status"], "failed")
        self.assertIn("unexpected_scope_escalation", [r["type"] for r in res_scope["regressions"]])

    def test_negative_expect_rejected_fails_when_candidate_silently_accepts(self) -> None:
        corpus = _load_curated_corpus()
        neg_sample = _sample_by_id(corpus, "negative_candidate_self_downgrade")
        baseline = normalize_v0_planner_output(
            neg_sample["sample_id"],
            neg_sample["preserved_materials"]["preserved_v0_output"],
        )
        rogue_cand = normalize_replay_output(
            neg_sample["sample_id"],
            neg_sample["preserved_materials"]["adversarial_bad_candidate_output"],
            default_carrier_kind="candidate",
        )
        res = audit_sample(neg_sample, baseline, rogue_cand)
        self.assertEqual(res["status"], "failed")
        reg_types = {r["type"] for r in res["regressions"]}
        self.assertIn("expected_rejection_missed", reg_types)
        self.assertIn("missing_groups", reg_types)
        self.assertIn("missing_packages", reg_types)

        report = audit_corpus([res], offline_replay_seconds=0.1)
        self.assertEqual(report["negative_case_failures"], 1)
        self.assertFalse(report["gate_passed"])

    def test_missing_material_forces_incomplete_coverage_never_passed(self) -> None:
        corpus = _load_curated_corpus()
        missing = _sample_by_id(corpus, "negative_missing_material")
        res = audit_sample(missing, None, None)
        self.assertEqual(res["status"], "incomplete_coverage")

        report = audit_corpus([res], offline_replay_seconds=0.05)
        self.assertEqual(report["incomplete_coverage_samples"], 1)
        self.assertEqual(report["passed_samples"], 0)
        self.assertFalse(report["gate_passed"])

    def test_compile_unit_evidence_validation_rejects_unproven_dedup(self) -> None:
        corpus = _load_curated_corpus()
        pol_sample = copy.deepcopy(_sample_by_id(corpus, "pr_8812_8833_policy_isolation"))
        pol_sample["expected_obligations"]["require_valid_compile_unit_evidence"] = True

        valid_evidence = pol_sample["preserved_materials"]["compile_unit_evidence_fixture"]
        self.assertEqual(validate_compile_unit_evidence(valid_evidence), [])

        base_out = normalize_v0_planner_output(
            pol_sample["sample_id"],
            pol_sample["preserved_materials"]["preserved_v0_output"],
        )
        cand_valid = normalize_replay_output(
            pol_sample["sample_id"],
            dict(pol_sample["preserved_materials"]["preserved_v0_output"], compile_unit_evidence=valid_evidence),
        )
        self.assertEqual(audit_sample(pol_sample, base_out, cand_valid)["status"], "passed")

        # Partial satisfied_by evidence without input_fingerprint or boolean default_features fails closed.
        partial_evidence = [
            {
                "package": "oasis7_world_service",
                "target_kind": "lib",
                "target_name": "oasis7_world_service",
                "compile_context": "ordinary-container",
                "execution_mode": "nextest",
                "profile": "pr-fast",
                "default_features": 1,
                "features": [],
                "input_fingerprint": "",
                "satisfied_by": "unit-1",
            }
        ]
        cand_bad = normalize_replay_output(
            pol_sample["sample_id"],
            dict(pol_sample["preserved_materials"]["preserved_v0_output"], compile_unit_evidence=partial_evidence),
        )
        res_bad = audit_sample(pol_sample, base_out, cand_bad)
        self.assertEqual(res_bad["status"], "failed")
        self.assertEqual(res_bad["regressions"][0]["type"], "unproven_dedup")
        self.assertIn("default_features", res_bad["regressions"][0]["missing_fields"])
        self.assertIn("input_fingerprint", res_bad["regressions"][0]["missing_fields"])

        report = audit_corpus([res_bad], offline_replay_seconds=0.25, real_execution_seconds=12.5, real_execution_samples=2)
        self.assertEqual(report["unproven_dedup_regressions"], 1)
        self.assertEqual(report["execution_costs"]["offline_replay_seconds"], 0.25)
        self.assertEqual(report["execution_costs"]["real_execution_seconds"], 12.5)
        self.assertEqual(report["execution_costs"]["real_execution_samples"], 2)


class RollingAndCompareRunnerTests(unittest.TestCase):
    _SHARED_CACHE_TMP: tempfile.TemporaryDirectory[str] | None = None

    def test_member_feature_table_delta_requests_full_coverage(self) -> None:
        with tempfile.TemporaryDirectory(prefix="oasis7-ci-feature-routing-") as tmp:
            root = Path(tmp)

            def git(*args: str) -> str:
                return subprocess.run(
                    ["git", "-C", str(root), *args], check=True, capture_output=True, text=True,
                ).stdout.strip()

            def write(path: str, contents: str) -> None:
                dest = root / path
                dest.parent.mkdir(parents=True, exist_ok=True)
                dest.write_text(contents, encoding="utf-8")

            def commit(label: str) -> str:
                git("add", ".")
                git("commit", "-qm", label)
                return git("rev-parse", "HEAD")

            git("init", "-q")
            git("config", "user.email", "ci-replay@example.invalid")
            git("config", "user.name", "CI Replay")
            write("Cargo.toml", '[workspace]\nmembers = ["crates/client"]\n')
            member = "crates/client/Cargo.toml"
            nested = "crates/client/fixture/Cargo.toml"
            manifest = '[package]\nname = "client"\nversion = "0.1.0"\n'
            features = "[features]\nextra = []\n"
            write(member, manifest + features)
            write(nested, manifest + features)
            base = commit("base")

            write(member, manifest + '[dependencies]\nserde = "1"\n' + features)
            write(nested, manifest)
            unrelated = commit("member dependency and nested fixture feature changes")
            write(member, manifest + '[features]\nextra = ["new"]\nnew = []\n')
            rewired = commit("member feature edge change")
            write(member, manifest)
            removed = commit("member feature removal")
            write(member, manifest + features)
            restored = commit("member feature reintroduced")

            for profile in ("pr-fast", "main-fast"):
                for before, head, expected in (
                    (base, unrelated, False),
                    (base, rewired, True),
                    (base, removed, True),
                    (removed, restored, True),
                ):
                    with self.subTest(profile=profile, head=head):
                        request = tomllib.loads(build_live_plan_request_toml(
                            root, policy_ref=base, changed_files=[member, nested],
                            base_ref=before, head_ref=head, profile=profile,
                        ))
                        triggers = request["routing"]["global_full_trigger_globs"]
                        self.assertEqual(member in triggers, expected)
                        self.assertNotIn(nested, triggers)
                        self.assertIn("Cargo.toml", triggers)
                        self.assertTrue(request["test_policy_changed"])

    def test_independent_runtime_callers_keep_trusted_ordinary_inventory(self) -> None:
        from ci_replay.live_shadow_plan import _resolve_frozen_binary

        policy_ref = "HEAD"
        scope = json.loads(subprocess.check_output(
            ["git", "show", f"{policy_ref}:scripts/ci-required-scope.json"],
            cwd=REPO_ROOT,
        ))
        native = set(scope["oasis7_required_packages"])
        wasm = set(scope["oasis7_required_wasm_packages"])
        caller = "scripts/hosted-account-staging-smoke.sh"
        launcher = "crates/oasis7_launcher_backend/src/bin/oasis7_game_launcher.rs"
        host_fixtures = {
            fixture
            for package in native
            for fixture in scope["package_capabilities"].get(package, {}).get("host_docker_wasm_fixtures", ())
        }
        self.assertTrue(host_fixtures)
        assert self._SHARED_CACHE_TMP is not None
        binary = _resolve_frozen_binary(REPO_ROOT, cache_root=Path(self._SHARED_CACHE_TMP.name))
        flags = {"enable_rust_planner": True, "enable_inline_container_cache": True}
        for changed, caller_changed in (
            ([caller], True),
            ([launcher, caller], True),
            ([launcher], False),
        ):
            with self.subTest(paths=changed), tempfile.TemporaryDirectory() as tmp:
                request = Path(tmp) / "plan_request.toml"
                request.write_text(build_live_plan_request_toml(
                    REPO_ROOT, policy_ref=policy_ref, changed_files=changed, flags=flags,
                ), encoding="utf-8")
                run = subprocess.run(
                    [str(binary), "plan", "--input", str(request), "--json"],
                    check=True, capture_output=True, text=True, timeout=60,
                )
                plan = json.loads(run.stdout)
                self.assertEqual(plan["status"], "ok")
                self.assertEqual(plan["scope"], "targeted")
                selected = set(plan["selected_packages"])
                if caller_changed:
                    self.assertTrue(native <= selected, native - selected)
                    self.assertTrue(wasm <= set(plan["required_wasm_packages"]))
                    self.assertTrue(host_fixtures <= set(plan["required_host_docker_wasm_fixtures"]))
                    self.assertTrue(plan["host_docker_partitions"])
                    self.assertTrue(plan["host_docker_targets"])
                    self.assertIn("operational_contracts", plan["groups"])
                else:
                    self.assertIn("oasis7_launcher_backend", selected)
                    self.assertFalse(native <= selected)
                    self.assertFalse(plan["host_docker_targets"])
                    self.assertFalse(plan["required_wasm_packages"])

    @classmethod
    def setUpClass(cls) -> None:
        cls._SHARED_CACHE_TMP = tempfile.TemporaryDirectory(prefix="oasis7-ci-shared-replay-cache-")

    @classmethod
    def tearDownClass(cls) -> None:
        if cls._SHARED_CACHE_TMP is not None:
            cls._SHARED_CACHE_TMP.cleanup()
            cls._SHARED_CACHE_TMP = None
    def test_extract_rolling_smoke_on_real_repo(self) -> None:
        rolling = extract_rolling_corpus(REPO_ROOT, count=5)
        self.assertEqual(rolling["corpus_schema_version"], 1)
        self.assertEqual(rolling["corpus_kind"], "rolling")
        self.assertEqual(rolling["extracted_count"], 5)
        self.assertEqual(rolling["incomplete_coverage_count"], 0)
        for sample in rolling["samples"]:
            self.assertTrue(sample["preserved_material_complete"])
            self.assertTrue(sample["changed_paths"])
            self.assertTrue(sample["base_sha"])
            self.assertTrue(sample["head_sha"])

        rolling_100 = extract_rolling_corpus(REPO_ROOT, count=100, first_parent_all=True)
        self.assertEqual(rolling_100["history_mode"], "first_parent_all")
        self.assertEqual(rolling_100["extracted_count"], 100)
        self.assertEqual(rolling_100["incomplete_coverage_count"], 0)
        with self.assertRaisesRegex(ValueError, "mutually exclusive"):
            extract_rolling_corpus(REPO_ROOT, count=5, merges_only=True, first_parent_all=True)

    def test_first_parent_all_captures_squash_commits_ahead_of_older_merges(self) -> None:
        with tempfile.TemporaryDirectory(prefix="ci-replay-mixed-") as tmp:
            repo = Path(tmp)
            subprocess.run(["git", "init", "-q", "-b", "main", str(repo)], check=True)
            subprocess.run(["git", "-C", str(repo), "config", "user.email", "t@e.invalid"], check=True)
            subprocess.run(["git", "-C", str(repo), "config", "user.name", "T"], check=True)
            (repo / "base.txt").write_text("0\n", encoding="utf-8")
            subprocess.run(["git", "-C", str(repo), "add", "base.txt"], check=True)
            subprocess.run(["git", "-C", str(repo), "commit", "-qm", "root"], check=True)

            subprocess.run(["git", "-C", str(repo), "checkout", "-qb", "legacy-merge"], check=True)
            (repo / "legacy.txt").write_text("legacy\n", encoding="utf-8")
            subprocess.run(["git", "-C", str(repo), "add", "legacy.txt"], check=True)
            subprocess.run(["git", "-C", str(repo), "commit", "-qm", "legacy branch"], check=True)
            subprocess.run(["git", "-C", str(repo), "checkout", "-q", "main"], check=True)
            subprocess.run(["git", "-C", str(repo), "merge", "--no-ff", "-qm", "old merge #10", "legacy-merge"], check=True)

            (repo / "sq1.txt").write_text("1\n", encoding="utf-8")
            subprocess.run(["git", "-C", str(repo), "add", "sq1.txt"], check=True)
            subprocess.run(["git", "-C", str(repo), "commit", "-qm", "squash pr (#11)"], check=True)
            (repo / "sq2.txt").write_text("2\n", encoding="utf-8")
            subprocess.run(["git", "-C", str(repo), "add", "sq2.txt"], check=True)
            subprocess.run(["git", "-C", str(repo), "commit", "-qm", "squash pr (#12)"], check=True)

            fp_all = extract_rolling_corpus(repo, count=2, first_parent_all=True)
            self.assertEqual(fp_all["history_mode"], "first_parent_all")
            self.assertEqual(fp_all["extracted_count"], 2)
            self.assertEqual(
                [s["commit_subject"] for s in fp_all["samples"]],
                ["squash pr (#12)", "squash pr (#11)"],
            )

    def test_extract_rolling_marks_unresolvable_commits_incomplete_coverage(self) -> None:
        with tempfile.TemporaryDirectory(prefix="ci-replay-rolling-") as tmp:
            repo = Path(tmp)
            subprocess.run(["git", "init", "-q", str(repo)], check=True)
            subprocess.run(["git", "-C", str(repo), "config", "user.email", "test@example.invalid"], check=True)
            subprocess.run(["git", "-C", str(repo), "config", "user.name", "Test"], check=True)

            (repo / "README.md").write_text("root\n", encoding="utf-8")
            subprocess.run(["git", "-C", str(repo), "add", "README.md"], check=True)
            subprocess.run(["git", "-C", str(repo), "commit", "-qm", "root"], check=True)

            subprocess.run(["git", "-C", str(repo), "checkout", "-qb", "feat"], check=True)
            (repo / "file.txt").write_text("feature\n", encoding="utf-8")
            subprocess.run(["git", "-C", str(repo), "add", "file.txt"], check=True)
            subprocess.run(["git", "-C", str(repo), "commit", "-qm", "feat"], check=True)

            subprocess.run(["git", "-C", str(repo), "checkout", "-q", "master"], check=False)
            if subprocess.run(["git", "-C", str(repo), "rev-parse", "--verify", "main"], capture_output=True).returncode == 0:
                subprocess.run(["git", "-C", str(repo), "checkout", "-q", "main"], check=True)
            subprocess.run(["git", "-C", str(repo), "merge", "--no-ff", "-qm", "merge feat", "feat"], check=True)

            # Empty merge commit produces an empty parent..commit diff -> fail-closed incomplete_coverage
            subprocess.run(["git", "-C", str(repo), "commit", "--allow-empty", "-qm", "empty commit"], check=True)

            rolling = extract_rolling_corpus(repo, count=10, merges_only=False)
            self.assertEqual(rolling["history_mode"], "first_parent_merges")
            self.assertEqual(rolling["extracted_count"], 1)

            all_commits = extract_rolling_corpus(repo, count=10, merges_only=False)
            self.assertEqual(all_commits["extracted_count"], 1)

            # Test pure squash/non-merge history with a parentless root + empty commit
            squash_repo = repo / "squash"
            squash_repo.mkdir()
            subprocess.run(["git", "init", "-q", str(squash_repo)], check=True)
            subprocess.run(["git", "-C", str(squash_repo), "config", "user.email", "t@e.invalid"], check=True)
            subprocess.run(["git", "-C", str(squash_repo), "config", "user.name", "T"], check=True)
            (squash_repo / "a.txt").write_text("1\n", encoding="utf-8")
            subprocess.run(["git", "-C", str(squash_repo), "add", "a.txt"], check=True)
            subprocess.run(["git", "-C", str(squash_repo), "commit", "-qm", "root"], check=True)
            subprocess.run(["git", "-C", str(squash_repo), "commit", "--allow-empty", "-qm", "empty"], check=True)
            (squash_repo / "a.txt").write_text("2\n", encoding="utf-8")
            subprocess.run(["git", "-C", str(squash_repo), "add", "a.txt"], check=True)
            subprocess.run(["git", "-C", str(squash_repo), "commit", "-qm", "valid change"], check=True)

            sq_rolling = extract_rolling_corpus(squash_repo, count=5)
            self.assertEqual(sq_rolling["history_mode"], "first_parent_squash")
            self.assertEqual(sq_rolling["extracted_count"], 3)
            self.assertEqual(sq_rolling["incomplete_coverage_count"], 2)
            statuses = [s["status"] for s in sq_rolling["samples"]]
            self.assertEqual(statuses, ["complete", "incomplete_coverage", "incomplete_coverage"])

    def test_compare_cli_and_two_tier_execution_costs(self) -> None:
        corpus = _load_curated_corpus()
        complete_corpus = {
            "corpus_schema_version": 1,
            "corpus_kind": "curated",
            "samples": [s for s in corpus["samples"] if s["preserved_material_complete"]],
        }
        helper_code = """
import json, sys
mode = sys.argv[1]
payload = json.loads(sys.stdin.read())
preserved = payload.get("preserved_materials", {}).get("preserved_v0_output", {})
if mode == "good":
    print(json.dumps(preserved))
elif mode == "bad_drop_host_docker":
    out = dict(preserved)
    out.pop("ordinary_host_docker_targets", None)
    out["host_docker_targets"] = []
    if isinstance(out.get("ordinary_execution_contract"), dict):
        out["ordinary_execution_contract"] = dict(
            out["ordinary_execution_contract"],
            candidate_container_eligible=True,
        )
    print(json.dumps(out))
"""
        with tempfile.TemporaryDirectory(prefix="ci-replay-compare-") as tmp:
            tmp_path = Path(tmp)
            helper = tmp_path / "mock_planner.py"
            helper.write_text(helper_code, encoding="utf-8")
            corpus_file = tmp_path / "complete_corpus.json"
            corpus_file.write_text(json.dumps(complete_corpus), encoding="utf-8")

            good_proc = subprocess.run(
                [
                    sys.executable,
                    str(CI_REPLAY_DIR / "replay_runner.py"),
                    "compare",
                    "--baseline-cmd",
                    f"{sys.executable} {helper} good",
                    "--candidate-cmd",
                    f"{sys.executable} {helper} good",
                    "--corpus",
                    str(corpus_file),
                    "--repo-root",
                    str(REPO_ROOT),
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(good_proc.returncode, 0, msg=good_proc.stderr)
            good_report = json.loads(good_proc.stdout)
            self.assertTrue(good_report["gate_passed"])
            self.assertEqual(good_report["passed_samples"], 7)
            self.assertGreater(good_report["execution_costs"]["offline_replay_seconds"], 0.0)
            self.assertEqual(good_report["execution_costs"]["real_execution_seconds"], 0.0)
            self.assertEqual(good_report["execution_costs"]["real_execution_samples"], 0)

            bad_report = run_compare(
                [sys.executable, str(helper), "good"],
                [sys.executable, str(helper), "bad_drop_host_docker"],
                complete_corpus,
                repo_root=REPO_ROOT,
            )
            self.assertFalse(bad_report["gate_passed"])
            self.assertGreaterEqual(bad_report["lane_placement_regressions"], 1)


    def test_live_plan_bridge_and_rolling_shadow_audit_default_flags_false(self) -> None:
        from ci_replay import (
            read_phase3b_flags_from_policy,
            run_live_plan_for_diff,
            run_rolling_shadow_plan_audit,
        )

        import tomllib as _tomllib
        live_ff = (_tomllib.loads((REPO_ROOT / "ci" / "policy.toml").read_text(encoding="utf-8")).get("feature_flags") or {})
        expected_flags = {
            "enable_evidence_compile_dedup": bool(live_ff.get("enable_evidence_compile_dedup") is True),
            "enable_inline_container_cache": bool(live_ff.get("enable_inline_container_cache") is True),
            "enable_rust_planner": bool(live_ff.get("enable_rust_planner") is True),
        }
        flags = read_phase3b_flags_from_policy(REPO_ROOT)
        self.assertEqual(flags, expected_flags)
        with tempfile.TemporaryDirectory(prefix="oasis7-ci-sub3b-pol-tmp-") as pol_tmp:
            p_root = Path(pol_tmp)
            self.assertEqual(
                read_phase3b_flags_from_policy(p_root),
                {
                    "enable_evidence_compile_dedup": False,
                    "enable_inline_container_cache": False,
                    "enable_rust_planner": False,
                },
            )
        assert self._SHARED_CACHE_TMP is not None
        if True:
            c_root = Path(self._SHARED_CACHE_TMP.name)
            diff_res = run_live_plan_for_diff(
                REPO_ROOT,
                base_ref="HEAD~1",
                head_ref="HEAD",
                policy_ref="HEAD",
                cache_root=c_root,
            )
            self.assertIn(diff_res["normalized"]["status"], ("ok", "rejected"))
            self.assertEqual(diff_res["raw_rust_plan"]["rollout_flags"], expected_flags)
            roll_audit = run_rolling_shadow_plan_audit(
                REPO_ROOT,
                count=3,
                cache_root=c_root,
            )
            self.assertTrue(roll_audit["all_samples_planned"])
            self.assertEqual(roll_audit["evaluated_count"], 3)



    def test_frozen_semantic_baseline_selfcheck_decouples_from_v0_script(self) -> None:
        from ci_replay import (
            FROZEN_SEMANTIC_BASELINE_PATH,
            load_frozen_semantic_baseline,
            run_frozen_baseline_selfcheck,
        )

        corpus = _load_curated_corpus()
        frozen_doc = load_frozen_semantic_baseline(FROZEN_SEMANTIC_BASELINE_PATH)
        self.assertEqual(frozen_doc["schema_version"], 1)
        self.assertEqual(frozen_doc["sealed_against_ci_version"], "1.0.0")

        report = run_frozen_baseline_selfcheck(corpus)
        self.assertEqual(report["total_samples"], 8)
        self.assertEqual(report["passed_samples"], 7)
        self.assertEqual(report["failed_samples"], 0)
        self.assertEqual(report["incomplete_coverage_samples"], 1)
        self.assertEqual(report["coverage_regressions"], 0)

        # Simulate Wave 1d retirement where scripts/plan-rust-required-scope.py is physically absent.
        with tempfile.TemporaryDirectory(prefix="oasis7-ci-no-v0-root-") as no_v0_tmp:
            empty_root = Path(no_v0_tmp)
            offline_report = run_v0_selfcheck(empty_root, corpus, real_planner=False)
            self.assertEqual(offline_report["passed_samples"], 7)
            self.assertEqual(offline_report["failed_samples"], 0)

        cli_proc = subprocess.run(
            [
                sys.executable,
                str(CI_REPLAY_DIR / "replay_runner.py"),
                "replay-frozen-baseline",
                "--corpus",
                str(CURATED_CORPUS_PATH),
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(cli_proc.returncode, 0, msg=cli_proc.stderr)
        self.assertEqual(json.loads(cli_proc.stdout)["passed_samples"], 7)

    def test_live_selection_projection_and_rust_v1_baseline_reconciliation(self) -> None:
        import importlib.util
        from ci_replay import (
            build_live_plan_request_toml,
            compare_selection_projection_shadow,
            run_live_plan_for_diff,
            run_rolling_shadow_plan_audit,
        )

        art_spec = importlib.util.spec_from_file_location(
            "_ci_test_artifacts_proj_check",
            REPO_ROOT / "scripts" / "ci-test-artifacts.py",
        )
        assert art_spec is not None and art_spec.loader is not None
        art_mod = importlib.util.module_from_spec(art_spec)
        art_spec.loader.exec_module(art_mod)

        assert self._SHARED_CACHE_TMP is not None
        if True:
            c_root = Path(self._SHARED_CACHE_TMP.name)
            fast_res = run_live_plan_for_diff(
                REPO_ROOT,
                base_ref="HEAD~1",
                head_ref="HEAD",
                policy_ref="HEAD~1",
                profile="pr-fast",
                include_selection_projection=True,
                cache_root=c_root,
            )
            self.assertEqual(fast_res["returncode"], 0)
            self.assertIn("selection_projection", fast_res)
            rust_sel = fast_res["selection_projection"]["selection"]
            gh_outs = fast_res["selection_projection"]["github_outputs"]
            self.assertIn("ordinary_execution_contract", rust_sel)
            self.assertIn("workspace_support_execution_contract", rust_sel)
            self.assertIn("run_rust_architecture", gh_outs)
            self.assertIn("ordinary_partitions", gh_outs)
            self.assertIn("workspace_support_partitions", gh_outs)
            art_mod.resolve_ordinary_execution_contract(rust_sel)

            v0_equiv = dict(rust_sel)
            shadow_cmp = compare_selection_projection_shadow(v0_equiv, rust_sel)
            self.assertTrue(shadow_cmp["parity_passed"], msg=json.dumps(shadow_cmp))
            degraded = dict(rust_sel, groups=[g for g in rust_sel["groups"] if g != "baseline"])
            bad_cmp = compare_selection_projection_shadow(v0_equiv, degraded)
            self.assertFalse(bad_cmp["parity_passed"])

            full_res = run_live_plan_for_diff(
                REPO_ROOT,
                head_ref="HEAD",
                policy_ref="HEAD",
                profile="periodic-full",
                include_selection_projection=True,
                cache_root=c_root,
            )
            self.assertEqual(full_res["returncode"], 0)
            full_sel = full_res["selection_projection"]["selection"]
            self.assertEqual(full_sel["scope"], "explicit-full")
            self.assertIn(
                full_sel["ordinary_partitions"],
                (
                    ["runtime", "component-libs", "integrations-0", "integrations-1"],
                    ["native-0", "native-1", "native-2", "native-3"],
                ),
            )
            self.assertTrue(full_sel["formal_shards"])
            self.assertTrue(full_sel["command_center_package"])
            art_mod.resolve_ordinary_execution_contract(full_sel)
            if full_sel["ordinary_partitions"][0] == "runtime":
                self.assertIsNotNone(art_mod.fast_plan(full_sel))

            wasm_req_toml = build_live_plan_request_toml(
                REPO_ROOT,
                policy_ref="HEAD",
                changed_files=["crates/oasis7_viewer_codec/src/lib.rs"],
                profile="pr-fast",
                include_projection=True,
            )
            with tempfile.TemporaryDirectory(prefix="oasis7-ci-wasm-arch-") as wasm_tmp:
                w_req = Path(wasm_tmp) / "req.toml"
                w_sel = Path(wasm_tmp) / "selection.json"
                w_req.write_text(wasm_req_toml, encoding="utf-8")
                from ci_replay.live_shadow_plan import _resolve_frozen_binary
                cand_bin = _resolve_frozen_binary(REPO_ROOT, cache_root=c_root, prefer_candidate_source=True)
                w_proc = subprocess.run(
                    [str(cand_bin), "plan", "--input", str(w_req), "--output-selection", str(w_sel), "--json"],
                    capture_output=True, text=True, check=False,
                )
                self.assertEqual(w_proc.returncode, 0, w_proc.stderr)
                w_plan = json.loads(w_sel.read_text(encoding="utf-8"))
                self.assertTrue(w_plan["oasis7_required_wasm_packages"])
                self.assertNotIn("build_policy", w_plan["architecture"])
                self.assertNotIn("build_policy_version", w_plan["architecture"])

                rt_req_toml = build_live_plan_request_toml(
                    REPO_ROOT,
                    policy_ref="HEAD",
                    base_ref="HEAD",
                    head_ref="HEAD",
                    changed_files=["crates/oasis7_runtime/src/lib.rs"],
                    profile="pr-fast",
                    include_projection=True,
                )
                rt_req = Path(wasm_tmp) / "rt_req.toml"
                rt_sel = Path(wasm_tmp) / "rt_selection.json"
                rt_req.write_text(rt_req_toml, encoding="utf-8")
                rt_proc = subprocess.run(
                    [str(cand_bin), "plan", "--input", str(rt_req), "--output-selection", str(rt_sel), "--json"],
                    capture_output=True, text=True, check=False,
                )
                self.assertEqual(rt_proc.returncode, 0, rt_proc.stderr)
                rt_plan = json.loads(rt_sel.read_text(encoding="utf-8"))
                self.assertEqual(rt_plan.get("risk_test_inventory_version"), 1)
                self.assertTrue(rt_plan.get("ordinary_risk_targets"))
                supplements = art_mod.ordinary_risk_supplements(rt_plan)
                self.assertTrue(any(t["target_name"] == "incremental_full_scales" for t in supplements))

                exempt_req_toml = build_live_plan_request_toml(
                    REPO_ROOT,
                    policy_ref="HEAD",
                    base_ref="HEAD",
                    head_ref="HEAD",
                    changed_files=["crates/oasis7_runtime/tests/pr_fast_runtime.rs"],
                    profile="pr-fast",
                    include_projection=True,
                )
                ex_req = Path(wasm_tmp) / "ex_req.toml"
                ex_sel = Path(wasm_tmp) / "ex_selection.json"
                ex_req.write_text(exempt_req_toml, encoding="utf-8")
                ex_proc = subprocess.run(
                    [str(cand_bin), "plan", "--input", str(ex_req), "--output-selection", str(ex_sel), "--json"],
                    capture_output=True, text=True, check=False,
                )
                self.assertEqual(ex_proc.returncode, 0, ex_proc.stderr)
                ex_plan = json.loads(ex_sel.read_text(encoding="utf-8"))
                self.assertNotIn("ordinary_risk_targets", ex_plan)
                self.assertNotIn("risk_test_inventory_version", ex_plan)

                from ci_replay.live_shadow_plan import _is_scale_contract_exempt
                with tempfile.TemporaryDirectory(prefix="oasis7-ci-custom-test-path-") as custom_tmp:
                    c_repo = Path(custom_tmp) / "repo"
                    (c_repo / "crates" / "demo" / "src").mkdir(parents=True)
                    (c_repo / "crates" / "demo" / "tests").mkdir(parents=True)
                    (c_repo / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/demo"]\n', encoding="utf-8")
                    (c_repo / "crates/demo/Cargo.toml").write_text(
                        '[package]\nname = "demo"\nversion = "0.1.0"\nedition = "2021"\n\n'
                        '[lib]\npath = "tests/core_lib.rs"\n\n'
                        '[[test]]\nname = "scale"\npath = "tests/contracts.rs"\n',
                        encoding="utf-8",
                    )
                    (c_repo / "crates/demo/tests/core_lib.rs").write_text("pub fn v() -> i32 { 1 }\n", encoding="utf-8")
                    (c_repo / "crates/demo/tests/contracts.rs").write_text(
                        "mod /* raw ident mount */ r#helper;\n#[test] fn c() { assert_eq!(helper::h(), 1); }\n",
                        encoding="utf-8",
                    )
                    (c_repo / "crates/demo/tests/helper.rs").write_text("pub fn h() -> i32 { 1 }\n", encoding="utf-8")
                    (c_repo / "crates/demo/tests/unrelated.rs").write_text("#[test] fn u() { assert_eq!(2, 2); }\n", encoding="utf-8")
                    for gcmd in (
                        ["git", "init", "-q"],
                        ["git", "config", "user.email", "ci@example.com"],
                        ["git", "config", "user.name", "CI"],
                        ["git", "add", "."],
                        ["git", "commit", "-q", "-m", "init"],
                    ):
                        subprocess.run(gcmd, cwd=c_repo, check=True)
                    custom_scale_cfg = {
                        "version": 1,
                        "targets": [{"package": "demo", "target_kind": "test", "target_name": "scale", "cases": ["c"]}],
                    }
                    self.assertFalse(
                        _is_scale_contract_exempt(
                            c_repo,
                            [("HEAD", "HEAD")],
                            ["crates/demo/tests/core_lib.rs"],
                            custom_scale_cfg,
                            {"demo": "crates/demo"},
                            {"demo": set()},
                        )
                    )
                    self.assertFalse(
                        _is_scale_contract_exempt(
                            c_repo,
                            [("HEAD", "HEAD")],
                            ["crates/demo/tests/contracts.rs"],
                            custom_scale_cfg,
                            {"demo": "crates/demo"},
                            {"demo": set()},
                        )
                    )
                    self.assertFalse(
                        _is_scale_contract_exempt(
                            c_repo,
                            [("HEAD", "HEAD")],
                            ["crates/demo/tests/helper.rs"],
                            custom_scale_cfg,
                            {"demo": "crates/demo"},
                            {"demo": set()},
                        )
                    )
                    self.assertTrue(
                        _is_scale_contract_exempt(
                            c_repo,
                            [("HEAD", "HEAD")],
                            ["crates/demo/tests/unrelated.rs"],
                            custom_scale_cfg,
                            {"demo": "crates/demo"},
                            {"demo": set()},
                        )
                    )
                    q_src = f"const Q: char = {chr(39)}{chr(34)}{chr(39)}; mod /* nested /* comment */ */ quoted_helper;\n#[test] fn c() {{ assert_eq!(Q, {chr(39)}{chr(34)}{chr(39)}); }}\n"
                    (c_repo / "crates/demo/tests/contracts.rs").write_text(q_src, encoding="utf-8")
                    (c_repo / "crates/demo/tests/quoted_helper.rs").write_text("pub fn q() -> i32 { 7 }\n", encoding="utf-8")
                    subprocess.run(["git", "add", "."], cwd=c_repo, check=True)
                    subprocess.run(["git", "commit", "-q", "-m", "char-quote-mount"], cwd=c_repo, check=True)
                    self.assertFalse(
                        _is_scale_contract_exempt(
                            c_repo,
                            [("HEAD", "HEAD")],
                            ["crates/demo/tests/quoted_helper.rs"],
                            custom_scale_cfg,
                            {"demo": "crates/demo"},
                            {"demo": set()},
                        )
                    )
                    b_inc = f"include! {{ concat!({chr(34)}hel{chr(34)}, {chr(34)}per.rs{chr(34)}) }}\n#[test] fn c() {{ assert_eq!(h(), 1); }}\n"
                    (c_repo / "crates/demo/tests/contracts.rs").write_text(b_inc, encoding="utf-8")
                    subprocess.run(["git", "add", "."], cwd=c_repo, check=True)
                    subprocess.run(["git", "commit", "-q", "-m", "brace-delimited-include"], cwd=c_repo, check=True)
                    self.assertFalse(
                        _is_scale_contract_exempt(
                            c_repo,
                            [("HEAD", "HEAD")],
                            ["crates/demo/tests/helper.rs"],
                            custom_scale_cfg,
                            {"demo": "crates/demo"},
                            {"demo": set()},
                        )
                    )
                    (c_repo / "crates/demo/tests/scale.txt").write_text("mod helper;\n#[test] fn c() { assert_eq!(helper::h(), 1); }\n", encoding="utf-8")
                    (c_repo / "crates/demo/Cargo.toml").write_text(
                        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n"
                        "[lib]\npath = \"tests/core_lib.rs\"\n\n"
                        "[[test]]\nname = \"scale\"\npath = \"tests/scale.txt\"\n",
                        encoding="utf-8",
                    )
                    subprocess.run(["git", "add", "."], cwd=c_repo, check=True)
                    subprocess.run(["git", "commit", "-q", "-m", "non-rs-scale-root"], cwd=c_repo, check=True)
                    self.assertFalse(
                        _is_scale_contract_exempt(
                            c_repo,
                            [("HEAD", "HEAD")],
                            ["crates/demo/tests/helper.rs"],
                            custom_scale_cfg,
                            {"demo": "crates/demo"},
                            {"demo": set()},
                        )
                    )
                    (c_repo / "crates/demo/Cargo.toml").write_text(
                        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n"
                        "[lib]\npath = \"tests/core_lib.rs\"\n\n"
                        "[[test]]\nname = \"scale\"\npath = \"tests/contracts.rs\"\n",
                        encoding="utf-8",
                    )
                    (c_repo / "crates/dep/src").mkdir(parents=True, exist_ok=True)
                    (c_repo / "Cargo.toml").write_text("[workspace]\nmembers = [\"crates/demo\", \"crates/dep\"]\n", encoding="utf-8")
                    (c_repo / "crates/dep/Cargo.toml").write_text("[package]\nname = \"dep\"\nversion = \"0.1.0\"\nedition = \"2021\"\n", encoding="utf-8")
                    alias_src = f"use std::include as inc;\ninc!(concat!({chr(34)}../../demo/tests/hel{chr(34)}, {chr(34)}per.rs{chr(34)}));\n"
                    (c_repo / "crates/dep/src/lib.rs").write_text(alias_src, encoding="utf-8")
                    (c_repo / "crates/demo/tests/contracts.rs").write_text("#[test] fn c() { assert_eq!(1, 1); }\n", encoding="utf-8")
                    subprocess.run(["git", "add", "."], cwd=c_repo, check=True)
                    subprocess.run(["git", "commit", "-q", "-m", "cross-pkg-aliased-include"], cwd=c_repo, check=True)
                    self.assertFalse(
                        _is_scale_contract_exempt(
                            c_repo,
                            [("HEAD", "HEAD")],
                            ["crates/demo/tests/helper.rs"],
                            custom_scale_cfg,
                            {"demo": "crates/demo", "dep": "crates/dep"},
                            {"demo": {"dep"}, "dep": set()},
                        )
                    )
                    (c_repo / "crates/dep/src/lib.rs").write_text("pub fn clean() -> i32 { 1 }\n", encoding="utf-8")
                    (c_repo / "crates/dep/tests").mkdir(parents=True, exist_ok=True)
                    (c_repo / "crates/dep/tests/unrelated.rs").write_text("#[test] fn u() {}\n", encoding="utf-8")
                    (c_repo / "crates/demo/tests/contracts.rs").write_text("mod helper;\n#[test] fn c() { assert_eq!(helper::h(), 1); }\n", encoding="utf-8")
                    subprocess.run(["git", "add", "."], cwd=c_repo, check=True)
                    subprocess.run(["git", "commit", "-q", "-m", "two-owner-cache-isolation"], cwd=c_repo, check=True)
                    two_owner_cfg = {
                        "version": 1,
                        "targets": [
                            {"package": "dep", "target_kind": "lib", "target_name": "dep", "cases": ["x"]},
                            {"package": "demo", "target_kind": "test", "target_name": "scale", "cases": ["c"]},
                        ],
                    }
                    self.assertFalse(
                        _is_scale_contract_exempt(
                            c_repo,
                            [("HEAD", "HEAD")],
                            ["crates/dep/tests/unrelated.rs", "crates/demo/tests/helper.rs"],
                            two_owner_cfg,
                            {"demo": "crates/demo", "dep": "crates/dep"},
                            {"demo": set(), "dep": set()},
                        )
                    )
                    (c_repo / "crates/dep/Cargo.toml").write_text(
                        "[package]\nname = \"dep\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n"
                        "[lib]\npath = \"src/lib.txt\"\n",
                        encoding="utf-8",
                    )
                    (c_repo / "crates/dep/src/lib.txt").write_text(
                        f"include!({chr(34)}../../demo/tests/helper.rs{chr(34)});\n",
                        encoding="utf-8",
                    )
                    (c_repo / "crates/demo/tests/contracts.rs").write_text("#[test] fn c() { assert_eq!(1, 1); }\n", encoding="utf-8")
                    subprocess.run(["git", "add", "."], cwd=c_repo, check=True)
                    subprocess.run(["git", "commit", "-q", "-m", "non-rs-dependency-lib-root"], cwd=c_repo, check=True)
                    self.assertFalse(
                        _is_scale_contract_exempt(
                            c_repo,
                            [("HEAD", "HEAD")],
                            ["crates/demo/tests/helper.rs"],
                            custom_scale_cfg,
                            {"demo": "crates/demo", "dep": "crates/dep"},
                            {"demo": {"dep"}, "dep": set()},
                        )
                    )
                    (c_repo / "shared").mkdir(parents=True, exist_ok=True)
                    (c_repo / "shared/bridge.rs").write_text(
                        f"include!({chr(34)}../crates/demo/tests/helper.rs{chr(34)});\n",
                        encoding="utf-8",
                    )
                    (c_repo / "crates/dep/Cargo.toml").write_text(
                        "[package]\nname = \"dep\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n"
                        "[lib]\npath = \"../../shared/bridge.rs\"\n",
                        encoding="utf-8",
                    )
                    subprocess.run(["git", "add", "."], cwd=c_repo, check=True)
                    subprocess.run(["git", "commit", "-q", "-m", "out-of-member-dependency-lib-root"], cwd=c_repo, check=True)
                    self.assertFalse(
                        _is_scale_contract_exempt(
                            c_repo,
                            [("HEAD", "HEAD")],
                            ["crates/demo/tests/helper.rs"],
                            custom_scale_cfg,
                            {"demo": "crates/demo", "dep": "crates/dep"},
                            {"demo": {"dep"}, "dep": set()},
                        )
                    )
                    (c_repo / "crates/demo/tests/contracts.rs").unlink()
                    (c_repo / "crates/demo/tests/contracts.rs").symlink_to("helper.rs")
                    subprocess.run(["git", "add", "."], cwd=c_repo, check=True)
                    subprocess.run(["git", "commit", "-q", "-m", "symlink-scale-root"], cwd=c_repo, check=True)
                    self.assertFalse(
                        _is_scale_contract_exempt(
                            c_repo,
                            [("HEAD", "HEAD")],
                            ["crates/demo/tests/helper.rs"],
                            custom_scale_cfg,
                            {"demo": "crates/demo"},
                            {"demo": set()},
                        )
                    )

                dropped_risk = {k: v for k, v in rt_plan.items() if k not in {"risk_test_inventory_version", "ordinary_risk_targets"}}
                risk_cmp = compare_selection_projection_shadow(rt_plan, dropped_risk)
                self.assertFalse(risk_cmp["parity_passed"])
                mismatch_fields = {m["field"] for m in risk_cmp["mismatches"]}
                self.assertIn("risk_test_inventory_version", mismatch_fields)
                self.assertIn("ordinary_risk_targets", mismatch_fields)

            roll_rust = run_rolling_shadow_plan_audit(
                REPO_ROOT,
                count=3,
                baseline_carrier="rust-cli-v1",
                cache_root=c_root,
            )
            self.assertEqual(roll_rust["baseline_carrier"], "rust-cli-v1")
            self.assertTrue(roll_rust["all_samples_planned"])
            self.assertTrue(roll_rust["obligation_gate_passed"], msg=json.dumps(roll_rust["obligation_audit"]))


if __name__ == "__main__":
    unittest.main()
