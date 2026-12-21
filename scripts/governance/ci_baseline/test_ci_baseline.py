#!/usr/bin/env python3
"""Unit tests for Phase 1 Python v0.x manifest, JSON replay contracts, and cost telemetry."""

from __future__ import annotations

import copy
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

_GOVERNANCE_DIR = Path(__file__).resolve().parents[1]
if str(_GOVERNANCE_DIR) not in sys.path:
    sys.path.insert(0, str(_GOVERNANCE_DIR))

from ci_baseline import (  # noqa: E402
    FROZEN_V0_CONTROL_PATHS,
    build_v0_manifest,
    canonical_json_dumps,
    canonical_json_loads,
    resolve_v0_control_paths,
    validate_audit_report,
    validate_compile_unit_evidence,
    validate_replay_input,
    validate_replay_output,
    verify_v0_manifest,
)

REPO_ROOT = Path(__file__).resolve().parents[3]


def _make_synthetic_repo(root: Path, *, ci_engine_files: tuple[str, ...] = ("__init__.py", "capability_schema.py")) -> None:
    for rel in FROZEN_V0_CONTROL_PATHS:
        target = root / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(f"# synthetic {rel}\n", encoding="utf-8")
    for name in ci_engine_files:
        target = root / "scripts/ci_engine" / name
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(f"# synthetic ci_engine/{name}\n", encoding="utf-8")


def _resign_manifest(manifest: dict) -> dict:
    signed = copy.deepcopy(manifest)
    unsigned = {k: v for k, v in signed.items() if k != "manifest_sha256"}
    signed["manifest_sha256"] = hashlib.sha256(canonical_json_dumps(unsigned).encode("utf-8")).hexdigest()
    return signed


def _valid_compile_unit(**overrides) -> dict:
    base = {
        "package": "oasis7_runtime",
        "target_kind": "lib",
        "target_name": "oasis7_runtime",
        "compile_context": "target:x86_64-unknown-linux-gnu",
        "execution_mode": "check",
        "profile": "dev",
        "default_features": False,
        "features": ["test_tier_required"],
        "input_fingerprint": "a" * 64,
        "satisfied_by": None,
    }
    base.update(overrides)
    return base


class V0ManifestTests(unittest.TestCase):
    def test_real_repo_build_and_verify_manifest(self):
        manifest = build_v0_manifest(REPO_ROOT, base_sha="b36fe63a")
        self.assertEqual(manifest["schema_version"], 1)
        self.assertEqual(manifest["carrier_kind"], "python-v0")
        self.assertEqual(manifest["engine_version"], "0.1.0")
        self.assertEqual(manifest["base_sha"], "b36fe63a")
        self.assertEqual(verify_v0_manifest(REPO_ROOT, manifest), [])

        expected_paths = resolve_v0_control_paths(REPO_ROOT)
        entry_paths = [entry["path"] for entry in manifest["entries"]]
        self.assertEqual(entry_paths, list(expected_paths))
        self.assertEqual(entry_paths, sorted(entry_paths))
        for required in FROZEN_V0_CONTROL_PATHS:
            self.assertIn(required, entry_paths)
        real_ci_engine = (
            sorted(f"scripts/ci_engine/{p.name}" for p in (REPO_ROOT / "scripts/ci_engine").glob("*.py"))
            if (REPO_ROOT / "scripts/ci_engine").is_dir()
            else []
        )
        for engine_file in real_ci_engine:
            self.assertIn(engine_file, entry_paths)

    def test_manifest_cli_generate_and_verify_round_trip(self):
        script = REPO_ROOT / "scripts/governance/ci_baseline/v0_manifest.py"
        with tempfile.TemporaryDirectory() as tmp:
            out_path = Path(tmp) / "manifest.json"
            gen = subprocess.run(
                [
                    sys.executable,
                    str(script),
                    "generate",
                    "--repo-root",
                    str(REPO_ROOT),
                    "--base-sha",
                    "b36fe63a",
                    "--output",
                    str(out_path),
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(gen.returncode, 0, gen.stderr)
            ver = subprocess.run(
                [
                    sys.executable,
                    str(script),
                    "verify",
                    "--repo-root",
                    str(REPO_ROOT),
                    "--manifest",
                    str(out_path),
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(ver.returncode, 0, ver.stdout + ver.stderr)
            self.assertTrue(json.loads(ver.stdout)["ok"])

            tampered = json.loads(out_path.read_text(encoding="utf-8"))
            tampered["schema_version"] = 2
            out_path.write_text(json.dumps(tampered), encoding="utf-8")
            bad = subprocess.run(
                [
                    sys.executable,
                    str(script),
                    "verify",
                    "--repo-root",
                    str(REPO_ROOT),
                    "--manifest",
                    str(out_path),
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(bad.returncode, 0)
            self.assertFalse(json.loads(bad.stdout)["ok"])

    def test_rejects_schema_carrier_tamper_unsorted_duplicate_missing_and_extra(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "repo"
            _make_synthetic_repo(root)
            baseline = build_v0_manifest(root, base_sha="deadbeef")
            self.assertEqual(verify_v0_manifest(root, baseline), [])

            for field, bad_val in (
                ("schema_version", 2),
                ("schema_version", True),
                ("schema_version", "1"),
                ("carrier_kind", "rust-cli-v1"),
                ("engine_version", "1.0.0"),
                ("manifest_sha256", "0" * 64),
            ):
                mutated = copy.deepcopy(baseline)
                mutated[field] = bad_val
                self.assertTrue(verify_v0_manifest(root, mutated), f"expected violation for {field}={bad_val!r}")

            # Tamper file contents on disk -> sha256 & size mismatch
            (root / "scripts/ci-tests.sh").write_text("#!/bin/sh\necho tampered\n", encoding="utf-8")
            violations = verify_v0_manifest(root, baseline)
            self.assertTrue(any("sha256 mismatch" in v for v in violations), violations)
            self.assertTrue(any("size_bytes mismatch" in v for v in violations), violations)
            # Restore original file content
            (root / "scripts/ci-tests.sh").write_text("# synthetic scripts/ci-tests.sh\n", encoding="utf-8")
            self.assertEqual(verify_v0_manifest(root, baseline), [])

            # Unsorted entries (even if manifest_sha256 is re-signed)
            unsorted_manifest = copy.deepcopy(baseline)
            unsorted_manifest["entries"] = list(reversed(unsorted_manifest["entries"]))
            unsorted_manifest = _resign_manifest(unsorted_manifest)
            self.assertTrue(
                any("sorted" in v for v in verify_v0_manifest(root, unsorted_manifest))
            )

            # Duplicate entry (even if re-signed)
            dup_manifest = copy.deepcopy(baseline)
            dup_manifest["entries"].append(copy.deepcopy(dup_manifest["entries"][0]))
            dup_manifest = _resign_manifest(dup_manifest)
            self.assertTrue(
                any("duplicate" in v for v in verify_v0_manifest(root, dup_manifest))
            )

            # Unexpected extra path (even if file exists on disk & manifest is re-signed)
            (root / "scripts/rogue_extra.py").write_text("# extra\n", encoding="utf-8")
            extra_manifest = copy.deepcopy(baseline)
            extra_bytes = (root / "scripts/rogue_extra.py").read_bytes()
            extra_manifest["entries"].append(
                {
                    "path": "scripts/rogue_extra.py",
                    "sha256": hashlib.sha256(extra_bytes).hexdigest(),
                    "size_bytes": len(extra_bytes),
                }
            )
            extra_manifest["entries"].sort(key=lambda e: e["path"])
            extra_manifest = _resign_manifest(extra_manifest)
            self.assertTrue(
                any("unexpected extra path" in v for v in verify_v0_manifest(root, extra_manifest))
            )
            (root / "scripts/rogue_extra.py").unlink()

            # Missing required entrypoint in entries (even if re-signed)
            missing_entry_manifest = copy.deepcopy(baseline)
            missing_entry_manifest["entries"] = [
                e for e in missing_entry_manifest["entries"] if e["path"] != "scripts/ci-tests.sh"
            ]
            missing_entry_manifest = _resign_manifest(missing_entry_manifest)
            self.assertTrue(
                any("missing required control path" in v for v in verify_v0_manifest(root, missing_entry_manifest))
            )

            # Missing file on disk
            (root / "scripts/check-local.py").unlink()
            self.assertTrue(
                any("missing control path" in v for v in verify_v0_manifest(root, baseline))
            )

            # Extra ci_engine file added on disk not present in manifest
            _make_synthetic_repo(root, ci_engine_files=("__init__.py", "capability_schema.py", "rogue_engine.py"))
            self.assertTrue(
                any("rogue_engine.py" in v for v in verify_v0_manifest(root, baseline))
            )

    def test_rejects_symlinks_at_leaf_intermediate_and_root_components(self):
        with tempfile.TemporaryDirectory() as tmp:
            base_dir = Path(tmp)
            outside = base_dir / "outside.py"
            outside.write_text("# outside\n", encoding="utf-8")

            # 1. Symlinked leaf file
            root_leaf = base_dir / "repo_leaf"
            _make_synthetic_repo(root_leaf)
            manifest = build_v0_manifest(root_leaf)
            leaf_path = root_leaf / "scripts/ci-tests.sh"
            leaf_path.unlink()
            leaf_path.symlink_to(outside)
            with self.assertRaisesRegex(ValueError, "symlink"):
                build_v0_manifest(root_leaf)
            violations = verify_v0_manifest(root_leaf, manifest)
            self.assertTrue(any("symlink" in v for v in violations), violations)

            # 2. Symlinked intermediate directory (scripts/ci_engine)
            root_dir_link = base_dir / "repo_dir_link"
            _make_synthetic_repo(root_dir_link)
            dir_manifest = build_v0_manifest(root_dir_link)
            real_engine = base_dir / "real_engine"
            real_engine.mkdir()
            for p in (root_dir_link / "scripts/ci_engine").iterdir():
                (real_engine / p.name).write_bytes(p.read_bytes())
                p.unlink()
            (root_dir_link / "scripts/ci_engine").rmdir()
            (root_dir_link / "scripts/ci_engine").symlink_to(real_engine)
            with self.assertRaisesRegex(ValueError, "symlink"):
                build_v0_manifest(root_dir_link)
            violations = verify_v0_manifest(root_dir_link, dir_manifest)
            self.assertTrue(any("symlink" in v for v in violations), violations)

            # 2b. Symlinked top-level intermediate directory (scripts)
            root_scripts_link = base_dir / "repo_scripts_link"
            _make_synthetic_repo(root_scripts_link)
            scripts_manifest = build_v0_manifest(root_scripts_link)
            real_scripts = base_dir / "real_scripts"
            (root_scripts_link / "scripts").rename(real_scripts)
            (root_scripts_link / "scripts").symlink_to(real_scripts)
            with self.assertRaisesRegex(ValueError, "symlink"):
                build_v0_manifest(root_scripts_link)
            violations = verify_v0_manifest(root_scripts_link, scripts_manifest)
            self.assertTrue(any("symlink" in v for v in violations), violations)

            # 3. Symlinked repo_root itself
            root_real = base_dir / "repo_real"
            _make_synthetic_repo(root_real)
            real_manifest = build_v0_manifest(root_real)
            root_symlink = base_dir / "repo_symlink"
            root_symlink.symlink_to(root_real)
            with self.assertRaisesRegex(ValueError, "symlink"):
                build_v0_manifest(root_symlink)
            violations = verify_v0_manifest(root_symlink, real_manifest)
            self.assertTrue(any("symlink" in v for v in violations), violations)


class ReplayContractTests(unittest.TestCase):
    def test_canonical_json_rejects_nan_and_infinity_and_enforces_format(self):
        dumped = canonical_json_dumps({"b": 2, "a": [1, {"z": True}]})
        self.assertEqual(dumped, '{"a":[1,{"z":true}],"b":2}')

        for bad in (
            {"x": float("nan")},
            {"x": float("inf")},
            {"nested": [{"y": float("-inf")}]},
            {1: "non-string-key"},
        ):
            with self.assertRaises(ValueError):
                canonical_json_dumps(bad)

        for bad_raw in ('{"x":NaN}', '{"x":Infinity}', '{"x":-Infinity}'):
            with self.assertRaises(ValueError):
                canonical_json_loads(bad_raw)

    def test_validate_replay_input_contracts(self):
        curated = {
            "schema_version": 1,
            "sample_id": "curated-pr-8630",
            "corpus_kind": "curated",
            "pr_number": 8630,
            "base_sha": "a" * 40,
            "head_sha": "b" * 40,
            "changed_paths": ["crates/oasis7_runtime/src/lib.rs"],
            "profile": "pr-fast",
            "expected_obligations": {"scope": "targeted", "groups": ["baseline", "oasis7_required"]},
            "metadata": {"defect_tag": "pr-8630"},
        }
        norm = validate_replay_input(curated)
        self.assertEqual(norm["pr_number"], 8630)

        rolling = dict(curated, sample_id="rolling-001", corpus_kind="rolling", pr_number=None)
        self.assertIsNone(validate_replay_input(rolling)["pr_number"])

        for mut in (
            {"schema_version": 2},
            {"schema_version": True},
            {"corpus_kind": "synthetic"},
            {"profile": "unknown-profile"},
            {"sample_id": "   "},
            {"pr_number": True},
            {"pr_number": 0},
            {"changed_paths": ["a.rs", "a.rs"]},
            {"changed_paths": [""]},
            {"expected_obligations": {"score": float("nan")}},
            {"metadata": None},
            {"unexpected_key": 1},
        ):
            bad = dict(curated, **mut)
            with self.assertRaises(ValueError, msg=f"expected failure for {mut!r}"):
                validate_replay_input(bad)

    def test_compile_unit_evidence_fail_closed_blocks_incomplete_satisfied_by(self):
        unit = _valid_compile_unit(satisfied_by="rust-architecture")
        norm = validate_compile_unit_evidence(unit)
        self.assertEqual(norm["satisfied_by"], "rust-architecture")

        # Fail-closed: if satisfied_by is set, omitting or emptying ANY identity field must fail
        for field in (
            "package",
            "target_kind",
            "target_name",
            "compile_context",
            "execution_mode",
            "profile",
            "input_fingerprint",
        ):
            for bad_val in ("", "  ", None):
                bad = _valid_compile_unit(satisfied_by="rust-architecture")
                if bad_val is None:
                    bad.pop(field)
                else:
                    bad[field] = bad_val
                with self.assertRaises(ValueError, msg=f"expected fail-closed rejection for {field}={bad_val!r}"):
                    validate_compile_unit_evidence(bad)

        with self.assertRaises(ValueError):
            validate_compile_unit_evidence(_valid_compile_unit(satisfied_by=""))
        with self.assertRaises(ValueError):
            validate_compile_unit_evidence(_valid_compile_unit(default_features=1))

    def test_validate_replay_output_and_incomplete_coverage(self):
        valid_ok = {
            "schema_version": 1,
            "carrier_kind": "python-v0",
            "engine_version": "0.1.0",
            "sample_id": "curated-pr-8630",
            "status": "ok",
            "scope": "targeted",
            "groups": ["workflow_governance", "baseline"],
            "ordinary_execution": "inline",
            "selected_packages": ["oasis7_runtime"],
            "host_docker_targets": [],
            "compile_unit_evidence": [_valid_compile_unit()],
            "cache_identities": [{"family": "ordinary-workspace-v1", "key": "abc"}],
            "failure_reason": None,
        }
        norm_ok = validate_replay_output(valid_ok)
        self.assertEqual(norm_ok["groups"], ["baseline", "workflow_governance"])

        incomplete = dict(
            valid_ok,
            carrier_kind="rust-cli-v1",
            status="incomplete_coverage",
            scope="full",
            failure_reason="missing preserved git bundle for sample",
        )
        self.assertEqual(validate_replay_output(incomplete)["status"], "incomplete_coverage")

        # incomplete_coverage / error require failure_reason; ok forbids failure_reason
        with self.assertRaises(ValueError):
            validate_replay_output(dict(incomplete, failure_reason=None))
        with self.assertRaises(ValueError):
            validate_replay_output(dict(valid_ok, status="error", failure_reason=""))
        with self.assertRaises(ValueError):
            validate_replay_output(dict(valid_ok, failure_reason="should not be set on ok"))
        with self.assertRaises(ValueError):
            validate_replay_output(dict(valid_ok, compile_unit_evidence=[_valid_compile_unit(target_name="")]))
        with self.assertRaises(ValueError):
            validate_replay_output(dict(valid_ok, cache_identities=[{}]))

    def test_validate_audit_report_contracts(self):
        report = {
            "schema_version": 1,
            "baseline_carrier": "python-v0",
            "candidate_carrier": "rust-cli-v1",
            "total_samples": 105,
            "passed_samples": 104,
            "incomplete_coverage_samples": 1,
            "failed_samples": 0,
            "coverage_regressions": [],
            "execution_costs": {
                "offline_replay_seconds": 12.5,
                "real_execution_seconds": 340.0,
                "real_execution_samples": 3,
            },
        }
        norm = validate_audit_report(report)
        self.assertEqual(norm["execution_costs"]["offline_replay_seconds"], 12.5)

        with self.assertRaises(ValueError):
            validate_audit_report(dict(report, passed_samples=105))  # sum != total
        with self.assertRaises(ValueError):
            validate_audit_report(dict(report, coverage_regressions=[{"sample_id": "x"}]))  # failed_samples == 0
        with self.assertRaises(ValueError):
            validate_audit_report(
                dict(
                    report,
                    execution_costs={
                        "offline_replay_seconds": float("nan"),
                        "real_execution_seconds": 0.0,
                        "real_execution_samples": 0,
                    },
                )
            )


class Phase4ReadinessAndControlPlaneAuditTests(unittest.TestCase):
    def test_five_surface_classification_and_dynamic_policy_exemption(self) -> None:
        from ci_baseline import (
            classify_ci_control_plane_surface,
            is_dynamic_only_policy_toml_change,
            parse_slice_from_subject,
        )

        self.assertEqual(parse_slice_from_subject("[Slice: Dark] feat: add logic"), "Dark")
        self.assertEqual(parse_slice_from_subject("[slice: ci-release] release 0.1.1"), "CI-Release")
        self.assertEqual(parse_slice_from_subject("ordinary unlabeled commit"), "Unlabeled")

        self.assertEqual(
            classify_ci_control_plane_surface(".github/workflows/rust.yml", "Dark"),
            "surface-1:generated-workflows",
        )
        self.assertEqual(
            classify_ci_control_plane_surface(".github/workflows/rust.yml", "CI-Release"),
            "",
        )
        self.assertEqual(
            classify_ci_control_plane_surface("third_party/oasis7-ci/Cargo.toml", "Chore"),
            "surface-2:frozen-ci-bundle",
        )
        self.assertEqual(
            classify_ci_control_plane_surface("tools/oasis7-ci/src/lib.rs", "Chore"),
            "",
        )
        self.assertEqual(
            classify_ci_control_plane_surface("tools/oasis7-ci/src/lib.rs", "Dark"),
            "surface-4:ci-engineering-assets",
        )
        self.assertEqual(
            classify_ci_control_plane_surface("scripts/check-pr-boundaries.sh", "Chore"),
            "surface-5:boundary-gate-self",
        )

        base_pol = 'ci_version = "0.1.1"\n[routing]\nmax_shard_slots = 4\n[package_overrides.alpha]\ncost_weight = 1\n'
        dyn_pol = 'ci_version = "0.1.1"\n[routing]\nmax_shard_slots = 8\n[package_overrides.alpha]\ncost_weight = 3\n'
        stat_pol = 'ci_version = "0.1.2"\n[routing]\nmax_shard_slots = 4\n[package_overrides.alpha]\ncost_weight = 1\n'
        ff_base = 'ci_version = "0.1.1"\n[feature_flags]\nshadow_reconcile = false\n[[transition_flags]]\nflag = "f1"\ntarget_version = "0.2.0"\nretire_by_version = "0.4.0"\nintroduced_pr = 1\n'
        ff_mut = 'ci_version = "0.1.1"\n[feature_flags]\nshadow_reconcile = true\n[[transition_flags]]\nflag = "f1"\ntarget_version = "0.2.0"\nretire_by_version = "0.4.0"\nintroduced_pr = 1\n'
        tf_mut = 'ci_version = "0.1.1"\n[feature_flags]\nshadow_reconcile = false\n[[transition_flags]]\nflag = "f2"\ntarget_version = "0.2.0"\nretire_by_version = "0.4.0"\nintroduced_pr = 2\n'
        self.assertTrue(is_dynamic_only_policy_toml_change(base_pol, dyn_pol))
        self.assertFalse(is_dynamic_only_policy_toml_change(base_pol, stat_pol))
        # Parity with scripts/check-pr-boundaries.sh: feature_flags and transition_flags are NOT dynamic-exempt.
        self.assertFalse(is_dynamic_only_policy_toml_change(ff_base, ff_mut))
        self.assertFalse(is_dynamic_only_policy_toml_change(ff_base, tf_mut))
        self.assertEqual(
            classify_ci_control_plane_surface("ci/policy.toml", "Dark", dynamic_only_policy_change=True),
            "",
        )
        self.assertEqual(
            classify_ci_control_plane_surface("ci/policy.toml", "Dark", dynamic_only_policy_change=False),
            "surface-3:policy-static-lock",
        )



class Tier2LivePartitionBridgeTests(unittest.TestCase):
    def test_live_tier2_extraction_and_frozen_oasis7_ci_partition_conservation(self) -> None:
        from ci_baseline import (
            extract_live_tier2_suites,
            read_tier2_dual_pool_flag,
            run_live_tier2_partition_bridge,
        )

        import tomllib as _tomllib
        repo_root = Path(__file__).resolve().parents[3]
        live_t2_active = bool(
            (_tomllib.loads((repo_root / "ci" / "policy.toml").read_text(encoding="utf-8")).get("feature_flags") or {}).get("enable_tier2_dual_pool") is True
        )
        self.assertEqual(read_tier2_dual_pool_flag(repo_root), live_t2_active)
        with tempfile.TemporaryDirectory(prefix="oasis7-ci-t2-pol-") as t2_tmp:
            self.assertFalse(read_tier2_dual_pool_flag(Path(t2_tmp)))

        suites = extract_live_tier2_suites(repo_root)
        self.assertGreaterEqual(len(suites), 10)
        self.assertTrue(any(s["timing_sensitive"] for s in suites))
        self.assertTrue(any(not s["timing_sensitive"] for s in suites))

        with tempfile.TemporaryDirectory(prefix="oasis7-ci-sub3c-test-cache-") as cache_tmp:
            c_root = Path(cache_tmp)
            dark_res = run_live_tier2_partition_bridge(
                repo_root,
                candidate_preview=False,
                cache_root=c_root,
            )
            dark_plan = dark_res["partition_plan"]
            self.assertTrue(dark_plan["valid"])
            self.assertEqual(dark_plan["active_cutover"], live_t2_active)
            self.assertTrue(dark_plan["conservation_verified"])
            self.assertTrue(dark_plan["disjointness_verified"])
            self.assertEqual(dark_plan["serial_timing_pool"]["cargo_test_args"], ["--test-threads=1"])
            self.assertGreaterEqual(dark_plan["serial_suite_count"], 1)
            self.assertEqual(
                dark_plan["serial_suite_count"] + dark_plan["parallel_suite_count"],
                dark_plan["discovered_suite_count"],
            )

            cand_res = run_live_tier2_partition_bridge(
                repo_root,
                candidate_preview=True,
                execution_mode="candidate-full",
                cache_root=c_root,
            )
            cand_plan = cand_res["partition_plan"]
            self.assertTrue(cand_plan["valid"])
            self.assertTrue(cand_plan["candidate_preview"])
            self.assertEqual(cand_plan["active_cutover"], live_t2_active)


if __name__ == "__main__":
    unittest.main()
