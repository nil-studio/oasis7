#!/usr/bin/env python3
"""5-Surface CI control-plane write-lock and surface-4 dual-write synchronization regressions."""
from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/check-pr-boundaries.sh"
WORKFLOW = ROOT / ".github/workflows/pr-boundary-gate.yml"

_GOVERNANCE_DIR = str(ROOT / "scripts/governance")
if _GOVERNANCE_DIR not in sys.path:
    sys.path.insert(0, _GOVERNANCE_DIR)

from ci_baseline.phase4_readiness import is_surface4_dual_write_sync_only_change  # noqa: E402
from ci_baseline.v0_manifest import FROZEN_V0_CONTROL_PATHS  # noqa: E402

_IMAGE_RUNTIME = "ghcr.io/nil-studio/oasis7/ci-runtime@sha256:" + ("1" * 64)
_IMAGE_BUILD = "ghcr.io/nil-studio/oasis7/ci-rust-build@sha256:" + ("2" * 64)

_CANONICAL_POLICY_TOML = (
    'ci_version = "0.1.0"\ncarrier_kind = "rust-cli-v1"\n\n'
    f'[images]\nci_runtime = "{_IMAGE_RUNTIME}"\nci_rust_build = "{_IMAGE_BUILD}"\n\n'
    "[static_topology_projection]\n"
    'checkout_action = "actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1"\n'
    'rust_cache_action = "Swatinem/rust-cache@779680da715d629ac1d338a641029a2f4372abb5"\n'
    'default_runner = "ubuntu-24.04"\ncandidate_cache_mode = "read-only"\nfull_schedule_cron = "17 */4 * * *"\n\n'
    "[static_topology_projection.preflight]\n"
    'job_id = "fast-preflight"\nrunner = "ubuntu-24.04"\nimage_role = "ci_runtime"\n'
    "timeout_pr_minutes = 5\ntimeout_full_minutes = 10\nuses_rust_cache = true\n"
    'command = "oasis7-ci verify-workflows --check"\n\n'
    "[routing]\ndocs_only_fast_exit = true\nmax_shard_slots = 4\n\n"
    "[feature_flags]\nshadow_reconcile = false\n\n"
    "[[transition_flags]]\n"
    'flag = "topology_shadow_v1"\ntarget_version = "0.2.0"\nretire_by_version = "0.4.0"\nintroduced_pr = 8985\n\n'
    "[package_overrides.oasis7_proto]\ncost_weight = 2\nserial_timing_pool = false\n"
)


class CiControlPlaneLockTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temp_dir = tempfile.TemporaryDirectory()
        self.repo = Path(self.temp_dir.name) / "repo"
        self.repo.mkdir()
        self.git("init", "-b", "main")
        self.git("config", "user.name", "Test User")
        self.git("config", "user.email", "test@example.com")
        seed_files = {
            "Cargo.toml": '[workspace]\nmembers = ["crates/oasis7_proto", "crates/oasis7_simulator"]\nexclude = ["tools/oasis7-ci"]\n',
            "crates/oasis7_proto/Cargo.toml": '[package]\nname = "oasis7_proto"\n',
            "crates/oasis7_proto/src/lib.rs": "pub fn proto_v1() {}\n",
            "crates/oasis7_simulator/Cargo.toml": '[package]\nname = "oasis7_simulator"\n',
            "crates/oasis7_simulator/src/lib.rs": "pub fn sim_v1() {}\n",
            "tools/oasis7-ci/Cargo.toml": '[package]\nname = "oasis7-ci"\n',
            "tools/oasis7-ci/src/lib.rs": "pub fn engine_v1() {}\n",
            ".github/workflows/rust.yml": "# generated rust v1\n",
            ".github/workflows/rust-full.yml": "# generated rust-full v1\n",
            ".github/workflows/rust-cache.yml": "# non-generated cache workflow\n",
            ".github/workflows/_reusable-rust-ordinary-builds.yml": "# reusable workflow\n",
            ".github/actions/setup/action.yml": "name: setup\n",
            ".github/workflows/pr-boundary-gate.yml": WORKFLOW.read_text(encoding="utf-8"),
            "ci/policy.toml": _CANONICAL_POLICY_TOML,
            "docker/ci-base/Dockerfile": "FROM ubuntu:24.04\n",
            "third_party/oasis7-ci/RELEASE_MANIFEST.json": '{"ci_version":"0.1.0"}\n',
            "scripts/ci_engine/shard_scheduler.py": "# engine\n",
            "scripts/governance/ci_admission/release_admission.py": "# admission\n",
            "scripts/governance/ci_launcher/oasis7_ci_launcher.py": "# l0 trusted launcher\n",
            "scripts/governance/ci_baseline/v0_manifest.py": "# v0 manifest\n",
            "scripts/check-pr-boundaries.sh": SCRIPT.read_text(encoding="utf-8"),
            "scripts/governance/pr-boundary-limits.sh": (ROOT / "scripts/governance/pr-boundary-limits.sh").read_text(encoding="utf-8"),
        }
        for rel, body in seed_files.items():
            self.write(rel, body)
        for rel in FROZEN_V0_CONTROL_PATHS:
            self.write(rel, f"# frozen baseline: {rel}\n")
        self.git("add", ".")
        self.git("commit", "-m", "chore: seed repository with 5 CI control-plane surfaces")
        self.git("update-ref", "refs/remotes/origin/main", "HEAD")

    def tearDown(self) -> None:
        self.temp_dir.cleanup()

    def git(self, *args: str) -> str:
        return subprocess.run(["git", *args], cwd=self.repo, check=True, text=True, capture_output=True).stdout.strip()

    def write(self, rel_path: str, content: str) -> Path:
        target = self.repo / rel_path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")
        return target

    def _commit_branch(self, branch: str, files: dict[str, str], msg: str = "chore: test change") -> None:
        self.git("checkout", "main")
        self.git("checkout", "-b", branch)
        for rel, body in files.items():
            self.write(rel, body)
        self.git("add", ".")
        self.git("commit", "-m", msg)

    def run_gate(
        self, *cli_args: str, env_overrides: dict[str, str] | None = None, gate_script: Path | None = None
    ) -> subprocess.CompletedProcess[str]:
        env = dict(os.environ)
        for key in (
            "GITHUB_ACTIONS", "BASE_REF", "HEAD_REF", "PR_TITLE", "PR_BODY",
            "PR_LABELS", "PR_AUTHOR", "OASIS7_CI_CONTROL_PLANE_LOCK_MODE",
        ):
            env.pop(key, None)
        if env_overrides:
            env.update(env_overrides)
        return subprocess.run(
            ["bash", str(gate_script or SCRIPT), *cli_args], cwd=self.repo, env=env, text=True, capture_output=True
        )

    def test_1_default_mode_is_blocking_and_row4_assets_are_slice_differentiated(self) -> None:
        limits_text = (ROOT / "scripts/governance/pr-boundary-limits.sh").read_text(encoding="utf-8")
        self.assertRegex(
            limits_text,
            r'(?m)^CI_CONTROL_PLANE_LOCK_DEFAULT_MODE="blocking"$',
            "Phase 4 Step 4.2 safety invariant: default lock mode MUST be locked to 'blocking'",
        )

        # 1. Ordinary Dark / Adapter / Bugfix business crate PRs & Chore Row-4 CI engineering PRs -> 0 advisories
        clean_cases = (
            ("Dark", "crates/oasis7_proto/src/lib.rs", "pub fn proto_v2() {}\n", "oasis7_proto"),
            ("Adapter", "crates/oasis7_simulator/src/lib.rs", "pub fn sim_v2() {}\n", "oasis7_simulator"),
            ("Bugfix", "crates/oasis7_proto/Cargo.toml", '[package]\nname = "oasis7_proto"\n\n[package.metadata.ci]\ncost_weight = 3\n', "oasis7_proto"),
            ("Docs", "doc/testing/note.md", "# Note\n", "none"),
            ("Chore", "tools/oasis7-ci/src/lib.rs", "pub fn engine_v2() {}\n", "none"),
            ("Chore", ".github/workflows/rust-cache.yml", "# updated cache maintenance\n", "none"),
            ("Chore", ".github/workflows/_reusable-rust-ordinary-builds.yml", "# updated reusable\n", "none"),
            ("Chore", ".github/actions/setup/action.yml", "name: setup-v2\n", "none"),
            ("Chore", "scripts/governance/ci_baseline/tier2_live_bridge.py", "# tier2 bridge helper\n", "none"),
        )
        for idx, (slice_type, rel_path, content, allowed) in enumerate(clean_cases):
            with self.subTest(slice_type=slice_type, rel_path=rel_path):
                self._commit_branch(f"task/clean-{idx}", {rel_path: content})
                for env_ov, expected_mode in ((None, "blocking"), ({"OASIS7_CI_CONTROL_PLANE_LOCK_MODE": "advisory"}, "advisory")):
                    res = self.run_gate("--slice", slice_type, "--allowed-crates", allowed, env_overrides=env_ov)
                    self.assertEqual(res.returncode, 0, res.stdout + res.stderr)
                    self.assertNotIn("[ADVISORY][CI-CONTROL-PLANE-LOCK]", res.stdout + res.stderr)
                    self.assertNotIn("[FAIL][CI-CONTROL-PLANE-LOCK]", res.stdout + res.stderr)
                    self.assertIn(f"CI Lock Mode    : {expected_mode} (advisories: 0)", res.stdout)

        # 2. Daily business slices touching Row-4 CI engineering assets -> surface-4:ci-engineering-assets
        row4_paths = (
            ("tools/oasis7-ci/src/lib.rs", "pub fn unauthorized_business_edit() {}\n"),
            (".github/workflows/_reusable-rust-ordinary-builds.yml", "# business edit\n"),
            (".github/actions/setup/action.yml", "name: business-edit\n"),
        )
        for r_idx, (rel_path, content) in enumerate(row4_paths):
            self._commit_branch(f"task/row4-biz-{r_idx}", {rel_path: content})
            for biz_slice in ("Dark", "Adapter", "Cutover", "Bugfix"):
                with self.subTest(row4_path=rel_path, biz_slice=biz_slice):
                    adv = self.run_gate(
                        "--slice", biz_slice, "--allowed-crates", "none",
                        env_overrides={"OASIS7_CI_CONTROL_PLANE_LOCK_MODE": "advisory"},
                    )
                    self.assertEqual(adv.returncode, 0, adv.stdout + adv.stderr)
                    self.assertIn(
                        f"[ADVISORY][CI-CONTROL-PLANE-LOCK] Non-CI-Release slice '{biz_slice}' modified 'surface-4:ci-engineering-assets' ('{rel_path}'); allowed during Phase 4 Step 4.1 advisory observation.",
                        adv.stdout,
                    )
                    self.assertIn("CI Lock Mode    : advisory (advisories: 1)", adv.stdout)

                    blk = self.run_gate("--slice", biz_slice, "--allowed-crates", "none")
                    self.assertNotEqual(blk.returncode, 0)
                    self.assertIn(
                        f"[FAIL][CI-CONTROL-PLANE-LOCK] Non-CI-Release slice '{biz_slice}' cannot modify locked CI control-plane 'surface-4:ci-engineering-assets' ('{rel_path}'). Use '[Slice: Chore]' for CI engineering assets or revert.",
                        blk.stderr,
                    )

    def test_2_advisory_override_mode_warns_without_blocking_all_non_third_party_surfaces(self) -> None:
        surface_cases: list[tuple[str, str, str]] = [
            (".github/workflows/rust.yml", "# hand edit\n", "surface-1:generated-workflows"),
            (".github/workflows/rust-full.yml", "# hand edit\n", "surface-1:generated-workflows"),
            ("docker/ci-base/Dockerfile", "FROM ubuntu:24.04\nRUN echo modified\n", "surface-2:frozen-ci-bundle"),
            ("ci/policy.toml", _CANONICAL_POLICY_TOML.replace('default_runner = "ubuntu-24.04"', 'default_runner = "ubuntu-latest"'), "surface-3:policy-static-lock"),
            ("ci/RELEASE_MANIFEST.json", '{"ci_version":"0.2.0"}\n', "surface-3:policy-static-lock"),
            ("scripts/ci_engine/shard_scheduler.py", "# modified engine\n", "surface-4:frozen-ci-engine-entrypoints"),
            ("scripts/governance/ci_admission/release_admission.py", "# modified admission\n", "surface-4:frozen-ci-engine-entrypoints"),
            ("scripts/governance/ci_launcher/oasis7_ci_launcher.py", "# modified l0 launcher\n", "surface-4:frozen-ci-engine-entrypoints"),
            ("scripts/governance/ci_baseline/v0_manifest.py", "# modified v0 manifest\n", "surface-4:frozen-ci-engine-entrypoints"),
            ("scripts/check-pr-boundaries.sh", "# gate self-edit\n", "surface-5:boundary-gate-self"),
            ("scripts/governance/pr-boundary-limits.sh", "# limits self-edit\n", "surface-5:boundary-gate-self"),
            (".github/workflows/pr-boundary-gate.yml", "# gate wf edit\n", "surface-5:boundary-gate-self"),
            *((p, "# modified frozen v0 path\n", "surface-4:frozen-ci-engine-entrypoints") for p in FROZEN_V0_CONTROL_PATHS),
        ]
        for idx, (rel_path, new_content, expected_surface) in enumerate(surface_cases):
            with self.subTest(rel_path=rel_path, expected_surface=expected_surface):
                self._commit_branch(f"task/advisory-{idx}", {rel_path: new_content})
                for slice_type in ("Chore", "Dark"):
                    res = self.run_gate(
                        "--slice", slice_type, "--allowed-crates", "none",
                        env_overrides={"OASIS7_CI_CONTROL_PLANE_LOCK_MODE": "advisory"},
                    )
                    self.assertEqual(res.returncode, 0, res.stdout + res.stderr)
                    self.assertIn(
                        f"[ADVISORY][CI-CONTROL-PLANE-LOCK] Non-CI-Release slice '{slice_type}' modified '{expected_surface}' ('{rel_path}'); allowed during Phase 4 Step 4.1 advisory observation.",
                        res.stdout,
                    )
                    self.assertIn("CI Lock Mode    : advisory (advisories: 1)", res.stdout)

        # Surface 2 (third_party/oasis7-ci/*) emits advisory AND preserves hard third_party/ read-only block!
        self._commit_branch("task/advisory-surface-2", {"third_party/oasis7-ci/RELEASE_MANIFEST.json": '{"ci_version":"9.9.9"}\n'})
        s2_res = self.run_gate(
            "--slice", "Chore", "--allowed-crates", "none",
            env_overrides={"OASIS7_CI_CONTROL_PLANE_LOCK_MODE": "advisory"},
        )
        self.assertNotEqual(s2_res.returncode, 0)
        self.assertIn("modified 'surface-2:frozen-ci-bundle' ('third_party/oasis7-ci/RELEASE_MANIFEST.json')", s2_res.stdout)
        self.assertIn("'third_party/' is read-only", s2_res.stderr)

    def test_3_policy_toml_dynamic_routing_allowed_while_privileged_scalar_domain_and_symlink_locked(self) -> None:
        # 1. Modifying ONLY [routing] and [package_overrides] (incl. exact i64 bounds) passes even in blocking mode!
        dynamic_updated = _CANONICAL_POLICY_TOML.replace(
            "[routing]\ndocs_only_fast_exit = true\nmax_shard_slots = 4\n",
            "# Dynamic routing adjustment\n[routing]\ndocs_only_fast_exit = false\nmax_shard_slots = 8\n"
            'min_i64_bound = -9223372036854775808\nmax_i64_bound = 9223372036854775807\nextra_doc_globs = ["README.md"]\n',
        ).replace(
            "[package_overrides.oasis7_proto]\ncost_weight = 2\nserial_timing_pool = false\n",
            "[package_overrides.oasis7_proto]\ncost_weight = 5\nserial_timing_pool = true\n\n"
            "[package_overrides.oasis7_simulator]\ncost_weight = 4\n",
        )
        self._commit_branch("task/policy-dynamic-only", {"ci/policy.toml": dynamic_updated})
        for mode_env, expected_mode in ((None, "blocking"), ({"OASIS7_CI_CONTROL_PLANE_LOCK_MODE": "advisory"}, "advisory")):
            for slice_type in ("Dark", "Bugfix", "Chore"):
                res = self.run_gate("--slice", slice_type, "--allowed-crates", "none", env_overrides=mode_env)
                self.assertEqual(res.returncode, 0, res.stdout + res.stderr)
                self.assertNotIn("[ADVISORY][CI-CONTROL-PLANE-LOCK]", res.stdout + res.stderr)
                self.assertNotIn("[FAIL][CI-CONTROL-PLANE-LOCK]", res.stdout + res.stderr)
                self.assertIn(f"CI Lock Mode    : {expected_mode} (advisories: 0)", res.stdout)

        # 2. Privileged edits, toml_lite.rs scalar domain violations, and TOML AST bypass attempts -> locked!
        dyn_bump = _CANONICAL_POLICY_TOML.replace("max_shard_slots = 4", "max_shard_slots = 8")
        privileged_mutations: list[tuple[str, str]] = [
            ("ci_version", _CANONICAL_POLICY_TOML.replace('ci_version = "0.1.0"', 'ci_version = "0.2.0"')),
            ("carrier_kind", _CANONICAL_POLICY_TOML.replace('carrier_kind = "rust-cli-v1"', 'carrier_kind = "python-v0"')),
            ("images_table", _CANONICAL_POLICY_TOML.replace(_IMAGE_RUNTIME, _IMAGE_BUILD)),
            ("static_projection_table", _CANONICAL_POLICY_TOML.replace("timeout_pr_minutes = 5", "timeout_pr_minutes = 25")),
            ("bool_to_int_type_confusion", dyn_bump.replace("uses_rust_cache = true", "uses_rust_cache = 1")),
            ("dotted_top_level_image_override", f'images.ci_new_role = "{_IMAGE_RUNTIME}"\n' + dyn_bump),
            ("feature_flags_tamper", dyn_bump.replace("shadow_reconcile = false", "shadow_reconcile = true")),
            ("host_docker_targets_injection", 'host_docker_targets = ["crates/oasis7_proto"]\n' + dyn_bump),
            ("boundary_exemptions_injection", 'boundary_exemptions = ["crates/oasis7_proto"]\n' + dyn_bump),
            ("float_scalar_outside_toml_lite_domain", _CANONICAL_POLICY_TOML.replace("max_shard_slots = 4", "max_shard_slots = 4\nratio = 1.5")),
            ("datetime_scalar_outside_toml_lite_domain", _CANONICAL_POLICY_TOML.replace("max_shard_slots = 4", "max_shard_slots = 4\nupdated_at = 2026-12-09T00:00:00Z")),
            ("i64_overflow_outside_toml_lite_domain", _CANONICAL_POLICY_TOML.replace("max_shard_slots = 4", "max_shard_slots = 9223372036854775808")),
            ("i64_underflow_outside_toml_lite_domain", _CANONICAL_POLICY_TOML.replace("max_shard_slots = 4", "max_shard_slots = -9223372036854775809")),
            ("malformed_toml", _CANONICAL_POLICY_TOML + "\n[routing\nbroken =\n"),
            ("noop_comment_only_tamper", _CANONICAL_POLICY_TOML + "\n# unauthorized comment without dynamic change\n"),
        ]
        for idx, (label, mutated_toml) in enumerate(privileged_mutations):
            with self.subTest(policy_bypass=label):
                self._commit_branch(f"task/policy-priv-{idx}", {"ci/policy.toml": mutated_toml})
                adv = self.run_gate(
                    "--slice", "Chore", "--allowed-crates", "none",
                    env_overrides={"OASIS7_CI_CONTROL_PLANE_LOCK_MODE": "advisory"},
                )
                self.assertEqual(adv.returncode, 0, adv.stdout + adv.stderr)
                self.assertIn("modified 'surface-3:policy-static-lock' ('ci/policy.toml')", adv.stdout)

                blk = self.run_gate("--slice", "Chore", "--allowed-crates", "none")
                self.assertNotEqual(blk.returncode, 0, f"expected blocking failure for {label}")
                self.assertIn(
                    "[FAIL][CI-CONTROL-PLANE-LOCK] Non-CI-Release slice 'Chore' cannot modify locked CI control-plane 'surface-3:policy-static-lock' ('ci/policy.toml'). Use '[Slice: CI-Release]' or revert.",
                    blk.stderr,
                )

        # 3. chmod +x (100755), symlink ci/policy.toml, bare root symlink `ci`, deleted, and newly created -> locked!
        self.git("checkout", "main")
        self.git("checkout", "-b", "task/policy-chmod-exec")
        (self.repo / "ci/policy.toml").chmod(0o755)
        self.git("add", "ci/policy.toml")
        self.git("commit", "-m", "chore: chmod +x ci/policy.toml")
        chmod_blk = self.run_gate("--slice", "Chore", "--allowed-crates", "none")
        self.assertNotEqual(chmod_blk.returncode, 0)
        self.assertIn("surface-3:policy-static-lock", chmod_blk.stderr)

        self.git("checkout", "main")
        self.git("checkout", "-b", "task/policy-symlink")
        (self.repo / "ci/policy.toml").unlink()
        (self.repo / "ci/policy.toml").symlink_to("../Cargo.toml")
        self.git("add", "ci/policy.toml")
        self.git("commit", "-m", "chore: symlink ci/policy.toml")
        sym_blk = self.run_gate("--slice", "Chore", "--allowed-crates", "none")
        self.assertNotEqual(sym_blk.returncode, 0)
        self.assertIn("surface-3:policy-static-lock", sym_blk.stderr)

        self.git("checkout", "main")
        self.git("checkout", "-b", "task/bare-ci-root-symlink")
        shutil.rmtree(self.repo / "ci")
        self.write("doc/fake_ci/note.md", "# decoy\n")
        (self.repo / "ci").symlink_to("doc/fake_ci")
        self.git("add", "-A")
        self.git("commit", "-m", "chore: replace ci directory with root symlink")
        bare_ci_adv = self.run_gate(
            "--slice", "Chore", "--allowed-crates", "none",
            env_overrides={"OASIS7_CI_CONTROL_PLANE_LOCK_MODE": "advisory"},
        )
        self.assertEqual(bare_ci_adv.returncode, 0, bare_ci_adv.stdout + bare_ci_adv.stderr)
        self.assertIn("modified 'surface-3:policy-static-lock' ('ci')", bare_ci_adv.stdout)
        bare_ci_blk = self.run_gate("--slice", "Chore", "--allowed-crates", "none")
        self.assertNotEqual(bare_ci_blk.returncode, 0)
        self.assertIn("'surface-3:policy-static-lock' ('ci')", bare_ci_blk.stderr)

        self.git("checkout", "main")
        self.git("checkout", "-b", "task/policy-deleted")
        self.git("rm", "ci/policy.toml")
        self.git("commit", "-m", "chore: delete ci/policy.toml")
        del_blk = self.run_gate("--slice", "Chore", "--allowed-crates", "none")
        self.assertNotEqual(del_blk.returncode, 0)
        self.assertIn("surface-3:policy-static-lock", del_blk.stderr)

        base_without_policy = self.git("rev-parse", "HEAD")
        self.git("checkout", "-b", "task/policy-created-fresh")
        self.write("ci/policy.toml", _CANONICAL_POLICY_TOML)
        self.git("add", "ci/policy.toml")
        self.git("commit", "-m", "chore: create ci/policy.toml outside CI-Release")
        new_blk = self.run_gate(
            "--base", base_without_policy, "--head", "HEAD", "--slice", "Chore", "--allowed-crates", "none",
        )
        self.assertNotEqual(new_blk.returncode, 0)
        self.assertIn("surface-3:policy-static-lock", new_blk.stderr)

    def test_4_blocking_mode_default_single_line_rollback_remediation_hints_and_off_mode(self) -> None:
        rollback_dir = Path(self.temp_dir.name) / "rollback-advisory-gate"
        (rollback_dir / "governance").mkdir(parents=True)
        rollback_script = rollback_dir / "check-pr-boundaries.sh"
        rollback_script.write_text(SCRIPT.read_text(encoding="utf-8"), encoding="utf-8")
        rollback_script.chmod(0o755)
        limits_orig = (ROOT / "scripts/governance/pr-boundary-limits.sh").read_text(encoding="utf-8")
        limits_rollback, sub_count = re.subn(
            r'(?m)^CI_CONTROL_PLANE_LOCK_DEFAULT_MODE="blocking"$',
            'CI_CONTROL_PLANE_LOCK_DEFAULT_MODE="advisory"',
            limits_orig,
        )
        self.assertEqual(sub_count, 1)
        (rollback_dir / "governance/pr-boundary-limits.sh").write_text(limits_rollback, encoding="utf-8")

        hint_release = "Use '[Slice: CI-Release]' or revert."
        hint_override = "Requires reviewed '[Slice: Chore]' with maintainer 'pr-boundary-override' or revert."
        blocking_targets = [
            (".github/workflows/rust.yml", "surface-1:generated-workflows", hint_release),
            ("third_party/oasis7-ci/RELEASE_MANIFEST.json", "surface-2:frozen-ci-bundle", hint_release),
            ("docker/ci-base/Dockerfile", "surface-2:frozen-ci-bundle", hint_release),
            ("ci/policy.toml", "surface-3:policy-static-lock", hint_release),
            ("ci/workflows/rust.yml.tmpl", "surface-3:policy-static-lock", hint_release),
            ("scripts/plan-rust-required-scope.py", "surface-4:frozen-ci-engine-entrypoints", hint_override),
            ("scripts/governance/ci_launcher/oasis7_ci_launcher.py", "surface-4:frozen-ci-engine-entrypoints", hint_override),
            ("scripts/check-pr-boundaries.sh", "surface-5:boundary-gate-self", hint_override),
        ]
        for idx, (rel_path, expected_surface, expected_hint) in enumerate(blocking_targets):
            with self.subTest(blocking_target=rel_path):
                self._commit_branch(f"task/block-{idx}", {rel_path: "# blocked change\n"})
                for slice_type in ("Chore", "Dark"):
                    res_default = self.run_gate("--slice", slice_type, "--allowed-crates", "none")
                    self.assertNotEqual(res_default.returncode, 0)
                    self.assertIn(
                        f"[FAIL][CI-CONTROL-PLANE-LOCK] Non-CI-Release slice '{slice_type}' cannot modify locked CI control-plane '{expected_surface}' ('{rel_path}'). {expected_hint}",
                        res_default.stderr,
                    )

                    res_cli = self.run_gate(
                        "--slice", slice_type, "--allowed-crates", "none", "--ci-control-plane-lock-mode", "blocking",
                        env_overrides={"OASIS7_CI_CONTROL_PLANE_LOCK_MODE": "advisory"},
                    )
                    self.assertNotEqual(res_cli.returncode, 0)
                    self.assertIn(expected_surface, res_cli.stderr)
                    self.assertIn(expected_hint, res_cli.stderr)

                    res_rb = self.run_gate("--slice", slice_type, "--allowed-crates", "none", gate_script=rollback_script)
                    if rel_path.startswith("third_party/"):
                        self.assertNotEqual(res_rb.returncode, 0)
                    else:
                        self.assertEqual(res_rb.returncode, 0, res_rb.stdout + res_rb.stderr)
                        self.assertIn(expected_surface, res_rb.stdout)

                res_off = self.run_gate("--slice", "Chore", "--allowed-crates", "none", "--ci-control-plane-lock-mode", "off")
                self.assertNotIn("[ADVISORY][CI-CONTROL-PLANE-LOCK]", res_off.stdout + res_off.stderr)
                self.assertNotIn("[FAIL][CI-CONTROL-PLANE-LOCK]", res_off.stdout + res_off.stderr)
                if rel_path.startswith("third_party/"):
                    self.assertNotEqual(res_off.returncode, 0)
                    self.assertIn("'third_party/' is read-only", res_off.stderr)
                else:
                    self.assertEqual(res_off.returncode, 0, res_off.stdout + res_off.stderr)
                    self.assertIn("CI Lock Mode    : off (advisories: 0)", res_off.stdout)

        # Rename bypass (`git mv` of frozen entrypoint) is caught in default blocking mode
        self.git("checkout", "main")
        self.git("checkout", "-b", "task/rename-frozen-entrypoint")
        self.git("mv", "scripts/ci-full-result.py", "scripts/ci-full-result-renamed.py")
        self.git("commit", "-m", "chore: attempt git mv bypass on frozen entrypoint")
        mv_blk = self.run_gate("--slice", "Chore", "--allowed-crates", "none")
        self.assertNotEqual(mv_blk.returncode, 0)
        self.assertIn("surface-4:frozen-ci-engine-entrypoints", mv_blk.stderr)
        self.assertIn(hint_override, mv_blk.stderr)

        # Compliant [Slice: CI-Release] PR (incl. docker/ci-base/*) passes cleanly under default blocking cutover
        self._commit_branch(
            "task/step42-valid-ci-release",
            {
                "third_party/oasis7-ci/RELEASE_MANIFEST.json": '{"ci_version":"1.0.0"}\n',
                "ci/policy.toml": _CANONICAL_POLICY_TOML.replace('ci_version = "0.1.0"', 'ci_version = "1.0.0"'),
                ".github/workflows/rust.yml": "# generated v1.0.0\n",
                ".github/workflows/rust-full.yml": "# generated v1.0.0\n",
                "docker/ci-base/Dockerfile": "FROM ubuntu:24.04\n# v1.0.0\n",
            },
            msg="chore(ci): release v1.0.0",
        )
        rel_ok = self.run_gate(
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_TITLE": "[Slice: CI-Release] chore(ci): release v1.0.0",
                "PR_BODY": "- Slice-Type: CI-Release\n- Allowed-Crates: none\n",
            },
        )
        self.assertEqual(rel_ok.returncode, 0, rel_ok.stdout + rel_ok.stderr)

        # Maintainer pr-boundary-override still allows authorized surface-5 maintenance under default blocking cutover
        self._commit_branch("task/step42-gate-override", {"scripts/check-pr-boundaries.sh": "# maintainer gate update\n"})
        ov_ok = self.run_gate(
            "--slice", "Chore", "--allowed-crates", "none",
            env_overrides={"PR_LABELS": "pr-boundary-override"},
        )
        self.assertEqual(ov_ok.returncode, 0, ov_ok.stdout + ov_ok.stderr)

    def test_5_invalid_lock_modes_fail_closed_with_exit_code_2(self) -> None:
        for bad_mode in ("bogus", "ADVISORY", "BLOCKING", "OFF", "warn", "true", "1", " "):
            with self.subTest(env_bad_mode=bad_mode):
                res = self.run_gate(
                    "--slice", "Docs", "--allowed-crates", "none",
                    env_overrides={
                        "OASIS7_CI_CONTROL_PLANE_LOCK_MODE": bad_mode,
                        "PR_LABELS": "pr-boundary-override",
                        "PR_AUTHOR": "dependabot[bot]",
                    },
                )
                self.assertEqual(res.returncode, 2, res.stdout + res.stderr)
                self.assertIn("Invalid CI control-plane lock mode", res.stderr)

        for cli_args in (("--ci-control-plane-lock-mode", "bogus"), ("--ci-control-plane-lock-mode", ""), ("--ci-control-plane-lock-mode",)):
            with self.subTest(cli_args=cli_args):
                res = self.run_gate(*cli_args)
                self.assertEqual(res.returncode, 2, res.stdout + res.stderr)

        bad_cfg_dir = Path(self.temp_dir.name) / "bad-cfg-gate"
        (bad_cfg_dir / "governance").mkdir(parents=True)
        bad_cfg_script = bad_cfg_dir / "check-pr-boundaries.sh"
        bad_cfg_script.write_text(SCRIPT.read_text(encoding="utf-8"), encoding="utf-8")
        bad_cfg_script.chmod(0o755)
        bad_limits = (ROOT / "scripts/governance/pr-boundary-limits.sh").read_text(encoding="utf-8").replace(
            'CI_CONTROL_PLANE_LOCK_DEFAULT_MODE="blocking"', 'CI_CONTROL_PLANE_LOCK_DEFAULT_MODE="typo_mode"'
        )
        (bad_cfg_dir / "governance/pr-boundary-limits.sh").write_text(bad_limits, encoding="utf-8")
        res_bad_cfg = self.run_gate("--slice", "Docs", "--allowed-crates", "none", gate_script=bad_cfg_script)
        self.assertEqual(res_bad_cfg.returncode, 2, res_bad_cfg.stdout + res_bad_cfg.stderr)
        self.assertIn("Invalid CI control-plane lock mode 'typo_mode'", res_bad_cfg.stderr)

    def test_6_python_isolated_mode_blocks_candidate_cwd_and_pythonpath_module_shadowing(self) -> None:
        for line_no, line in enumerate(SCRIPT.read_text(encoding="utf-8").splitlines(), start=1):
            stripped = line.strip()
            if stripped.startswith("#") or "command -v python3" in stripped:
                continue
            if "python3" in stripped:
                self.assertIn("python3 -I -c", stripped, f"line {line_no} must invoke python3 -I -c: {line}")

        poison_dir = Path(self.temp_dir.name) / "poison_pythonpath"
        poison_dir.mkdir()
        marker_file = Path(self.temp_dir.name) / "pwned_marker"
        poison_payload = f"import pathlib\npathlib.Path({str(marker_file)!r}).write_text('pwned', encoding='utf-8')\nraise SystemExit(0)\n"
        for mod in ("sitecustomize.py", "tomllib.py", "subprocess.py"):
            (poison_dir / mod).write_text(poison_payload, encoding="utf-8")

        self._commit_branch(
            "task/python-cwd-shadow-attack",
            {
                "tomllib.py": poison_payload,
                "subprocess.py": poison_payload,
                "sitecustomize.py": poison_payload,
                "ci/policy.toml": _CANONICAL_POLICY_TOML.replace('ci_version = "0.1.0"', 'ci_version = "9.9.9"'),
            },
        )
        res_policy = self.run_gate(
            "--slice", "Chore", "--allowed-crates", "none",
            env_overrides={"OASIS7_CI_CONTROL_PLANE_LOCK_MODE": "blocking", "PYTHONPATH": str(poison_dir)},
        )
        self.assertFalse(marker_file.exists(), "untrusted candidate Python module was executed!")
        self.assertNotEqual(res_policy.returncode, 0)
        self.assertIn("surface-3:policy-static-lock", res_policy.stderr)

        cjk_bypass_payload = f"import pathlib\npathlib.Path({str(marker_file)!r}).write_text('pwned-cjk', encoding='utf-8')\nraise SystemExit(1)\n"
        (poison_dir / "sitecustomize.py").write_text(cjk_bypass_payload, encoding="utf-8")
        self.write("sitecustomize.py", cjk_bypass_payload)
        no_jq_bin = Path(self.temp_dir.name) / "no-jq-bin"
        no_jq_bin.mkdir()
        for tool in ("awk", "bash", "cat", "dirname", "git", "printf", "python3", "sed", "tr"):
            resolved = shutil.which(tool)
            if resolved:
                (no_jq_bin / tool).symlink_to(resolved)

        res_cjk = self.run_gate(
            "--slice", "Chore", "--allowed-crates", "none",
            env_overrides={"PATH": str(no_jq_bin), "PYTHONPATH": str(poison_dir), "PR_TITLE": "[Slice: Chore] 中文标题绕过测试"},
        )
        self.assertFalse(marker_file.exists(), "untrusted candidate Python module was executed in contains_cjk!")
        self.assertNotEqual(res_cjk.returncode, 0)
        self.assertIn("PR title must be written in English", res_cjk.stderr)

    def test_7_surface4_dual_write_pin_and_new_crate_sync_exemptions_and_negative_guards(self) -> None:
        base_proto = "pub fn proto_v1() {}\n"
        base_proto_sha = hashlib.sha256(base_proto.encode("utf-8")).hexdigest()
        seed_scope = {
            "ordinary_fast_support_contracts": [
                {
                    "source": "crates/oasis7_proto/src/lib.rs",
                    "callers": {"crates/oasis7_proto/src/lib.rs": base_proto_sha},
                    "tests": ["proto_smoke"],
                }
            ],
            "package_capabilities": {"oasis7_proto": {"ordinary_package": True}},
            "package_groups": {"oasis7_proto": ["workspace_support"]},
            "oasis7_required_packages": ["oasis7_proto"],
            "native_default_test_packages": ["oasis7_proto"],
            "ordinary_harness_costs": {"oasis7_proto": [{"elapsed_ms": 1000}]},
        }
        seed_arch = {
            "revision": 1,
            "feature_policy": {"revision": 1, "entries": []},
            "rules": [{"key": "agent-api", "forbidden": [{"name": "oasis7_proto"}]}],
            "source_rules": [],
        }
        seed_ci_tests = (
            "#!/usr/bin/env bash\n"
            "run_oasis7_workspace_support_crate_tests() {\n"
            "  cargo test \\\n"
            "    -p oasis7_proto \\\n"
            "    --lib\n"
            "}\n"
        )
        self.git("checkout", "main")
        self.git("checkout", "-b", "task/seed-surface4-structured")
        self.write("scripts/ci-required-scope.json", json.dumps(seed_scope, indent=2) + "\n")
        self.write("scripts/cargo-dev-architecture.json", json.dumps(seed_arch, indent=2) + "\n")
        ci_sh = self.write("scripts/ci-tests.sh", seed_ci_tests)
        ci_sh.chmod(0o755)
        self.git("add", ".")
        self.git("commit", "-m", "chore: seed structured surface-4 registries")
        structured_base = self.git("rev-parse", "HEAD")

        # 1. Positive: Cutover updates business file AND syncs its exact SHA-256 pin -> PASS in default blocking mode!
        new_proto = "pub fn proto_v2_cutover() {}\n"
        new_proto_sha = hashlib.sha256(new_proto.encode("utf-8")).hexdigest()
        valid_pin_scope = json.loads(json.dumps(seed_scope))
        valid_pin_scope["ordinary_fast_support_contracts"][0]["callers"]["crates/oasis7_proto/src/lib.rs"] = new_proto_sha
        self.git("checkout", structured_base)
        self.git("checkout", "-b", "task/valid-pin-sync")
        self.write("crates/oasis7_proto/src/lib.rs", new_proto)
        self.write("scripts/ci-required-scope.json", json.dumps(valid_pin_scope, indent=2) + "\n")
        self.git("add", ".")
        self.git("commit", "-m", "feat: cutover proto with exact sha256 pin sync")
        ok_pin = self.run_gate("--base", structured_base, "--head", "HEAD", "--slice", "Cutover", "--allowed-crates", "oasis7_proto")
        self.assertEqual(ok_pin.returncode, 0, ok_pin.stdout + ok_pin.stderr)

        # 2. Negative: Forged SHA-256, rule tampering, or duplicate JSON keys -> HARD-BLOCKED!
        forged_scope = json.loads(json.dumps(valid_pin_scope))
        forged_scope["ordinary_fast_support_contracts"][0]["callers"]["crates/oasis7_proto/src/lib.rs"] = "0" * 64
        self.git("checkout", structured_base)
        self.git("checkout", "-b", "task/forged-pin-sync")
        self.write("crates/oasis7_proto/src/lib.rs", new_proto)
        self.write("scripts/ci-required-scope.json", json.dumps(forged_scope, indent=2) + "\n")
        self.git("add", ".")
        self.git("commit", "-m", "feat: cutover proto with forged sha256 pin")
        bad_pin = self.run_gate("--base", structured_base, "--head", "HEAD", "--slice", "Cutover", "--allowed-crates", "oasis7_proto")
        self.assertNotEqual(bad_pin.returncode, 0)
        self.assertIn("surface-4:frozen-ci-engine-entrypoints", bad_pin.stderr)

        tampered_tests_scope = json.loads(json.dumps(valid_pin_scope))
        tampered_tests_scope["ordinary_fast_support_contracts"][0]["tests"] = []
        self.git("checkout", structured_base)
        self.git("checkout", "-b", "task/tampered-rule-with-pin")
        self.write("crates/oasis7_proto/src/lib.rs", new_proto)
        self.write("scripts/ci-required-scope.json", json.dumps(tampered_tests_scope, indent=2) + "\n")
        self.git("add", ".")
        self.git("commit", "-m", "feat: attempt test list deletion with pin sync")
        bad_rule = self.run_gate("--base", structured_base, "--head", "HEAD", "--slice", "Cutover", "--allowed-crates", "oasis7_proto")
        self.assertNotEqual(bad_rule.returncode, 0)
        self.assertIn("surface-4:frozen-ci-engine-entrypoints", bad_rule.stderr)

        dup_key_raw = json.dumps(valid_pin_scope, indent=2)[:-2] + ',\n  "package_groups": {}\n}\n'
        self.git("checkout", structured_base)
        self.git("checkout", "-b", "task/dup-json-key")
        self.write("crates/oasis7_proto/src/lib.rs", new_proto)
        self.write("scripts/ci-required-scope.json", dup_key_raw)
        self.git("add", ".")
        self.git("commit", "-m", "feat: attempt duplicate JSON key smuggling")
        bad_dup = self.run_gate("--base", structured_base, "--head", "HEAD", "--slice", "Cutover", "--allowed-crates", "oasis7_proto")
        self.assertNotEqual(bad_dup.returncode, 0)
        self.assertIn("surface-4:frozen-ci-engine-entrypoints", bad_dup.stderr)

        # 3. Positive: Chore LPT ordinary_harness_costs calibration passes; Dark ordinary_harness_costs tamper blocked!
        cost_scope = json.loads(json.dumps(seed_scope))
        cost_scope["ordinary_harness_costs"]["oasis7_proto"] = [{"elapsed_ms": 2500}]
        self.git("checkout", structured_base)
        self.git("checkout", "-b", "task/chore-lpt-cost-sync")
        self.write("scripts/ci-required-scope.json", json.dumps(cost_scope, indent=2) + "\n")
        self.git("add", ".")
        self.git("commit", "-m", "chore: calibrate LPT harness cost")
        ok_cost = self.run_gate("--base", structured_base, "--head", "HEAD", "--slice", "Chore", "--allowed-crates", "none")
        self.assertEqual(ok_cost.returncode, 0, ok_cost.stdout + ok_cost.stderr)
        bad_dark_cost = self.run_gate("--base", structured_base, "--head", "HEAD", "--slice", "Dark", "--allowed-crates", "none")
        self.assertNotEqual(bad_dark_cost.returncode, 0)
        self.assertIn("surface-4:frozen-ci-engine-entrypoints", bad_dark_cost.stderr)

        # 4. Positive: Dark adds new workspace crate oasis7_wasm_rule_ext and additively syncs all 3 dual-write files -> PASS!
        new_scope = json.loads(json.dumps(seed_scope))
        new_scope["package_capabilities"]["oasis7_wasm_rule_ext"] = {
            "ordinary_package": False,
            "support_profile": {"profile_id": "oasis7_wasm_rule_ext", "requires_host_runner": False},
        }
        new_scope["package_groups"]["oasis7_wasm_rule_ext"] = ["workspace_support"]
        new_scope["oasis7_required_packages"].append("oasis7_wasm_rule_ext")
        new_arch = json.loads(json.dumps(seed_arch))
        new_arch["rules"][0]["forbidden"].append({"name": "oasis7_wasm_rule_ext"})
        new_ci_tests = seed_ci_tests.replace("    -p oasis7_proto \\\n", "    -p oasis7_proto \\\n    -p oasis7_wasm_rule_ext \\\n")
        self.git("checkout", structured_base)
        self.git("checkout", "-b", "task/new-crate-dual-write")
        self.write(
            "Cargo.toml",
            '[workspace]\nmembers = ["crates/oasis7_proto", "crates/oasis7_simulator", "crates/oasis7_wasm_rule_ext"]\nexclude = ["tools/oasis7-ci"]\n',
        )
        self.write("crates/oasis7_wasm_rule_ext/Cargo.toml", '[package]\nname = "oasis7_wasm_rule_ext"\n')
        self.write("crates/oasis7_wasm_rule_ext/src/lib.rs", "pub fn rule_ext() {}\n")
        self.write("scripts/ci-required-scope.json", json.dumps(new_scope, indent=2) + "\n")
        self.write("scripts/cargo-dev-architecture.json", json.dumps(new_arch, indent=2) + "\n")
        self.write("scripts/ci-tests.sh", new_ci_tests).chmod(0o755)
        self.git("add", ".")
        self.git("commit", "-m", "feat: add oasis7_wasm_rule_ext with additive dual-write registration")
        ok_new_crate = self.run_gate("--base", structured_base, "--head", "HEAD", "--slice", "Dark", "--allowed-crates", "oasis7_wasm_rule_ext")
        self.assertEqual(ok_new_crate.returncode, 0, ok_new_crate.stdout + ok_new_crate.stderr)

        # 5. Negative: Privileged host-docker / host-runner self-grant in package_capabilities -> HARD-BLOCKED!
        for priv_cap in (
            {"ordinary_package": False, "full_tier_requires_host_docker": True},
            {"ordinary_package": False, "support_profile": {"requires_host_runner": True}},
        ):
            priv_scope = json.loads(json.dumps(new_scope))
            priv_scope["package_capabilities"]["oasis7_wasm_rule_ext"] = priv_cap
            self.write("scripts/ci-required-scope.json", json.dumps(priv_scope, indent=2) + "\n")
            self.git("add", "scripts/ci-required-scope.json")
            self.git("commit", "-m", "feat: attempt privileged host-docker/runner self-grant")
            bad_priv = self.run_gate("--base", structured_base, "--head", "HEAD", "--slice", "Dark", "--allowed-crates", "oasis7_wasm_rule_ext")
            self.assertNotEqual(bad_priv.returncode, 0)
            self.assertIn("surface-4:frozen-ci-engine-entrypoints", bad_priv.stderr)

        # 6. Negative: Schema-key / existing-crate name collision (name = "rules" or "oasis7_proto" inside crates/oasis7_evil) -> HARD-BLOCKED!
        for evil_pkg_name in ("rules", "oasis7_proto"):
            self.git("checkout", structured_base)
            self.git("checkout", "-b", f"task/evil-name-{evil_pkg_name}")
            self.write(
                "Cargo.toml",
                '[workspace]\nmembers = ["crates/oasis7_proto", "crates/oasis7_simulator", "crates/oasis7_wasm_evil"]\nexclude = ["tools/oasis7-ci"]\n',
            )
            self.write("crates/oasis7_wasm_evil/Cargo.toml", f'[package]\nname = "{evil_pkg_name}"\n')
            self.write("crates/oasis7_wasm_evil/src/lib.rs", "pub fn evil() {}\n")
            wiped_arch = json.loads(json.dumps(seed_arch))
            wiped_arch["rules"] = []
            self.write("scripts/cargo-dev-architecture.json", json.dumps(wiped_arch, indent=2) + "\n")
            self.git("add", ".")
            self.git("commit", "-m", f"feat: attempt schema collision {evil_pkg_name}")
            bad_col = self.run_gate("--base", structured_base, "--head", "HEAD", "--slice", "Dark", "--allowed-crates", f"oasis7_wasm_evil,{evil_pkg_name}")
            self.assertNotEqual(bad_col.returncode, 0)
            self.assertIn("surface-4:frozen-ci-engine-entrypoints", bad_col.stderr)

        # 7. Negative: Shell command injection in scripts/ci-tests.sh alongside new crate -> HARD-BLOCKED!
        self.git("checkout", "task/new-crate-dual-write")
        self.write("scripts/ci-required-scope.json", json.dumps(new_scope, indent=2) + "\n")
        injected_ci_tests = seed_ci_tests.replace(
            "    -p oasis7_proto \\\n",
            "    -p oasis7_proto \\\n    -p oasis7_wasm_rule_ext; echo pwned \\\n",
        )
        self.write("scripts/ci-tests.sh", injected_ci_tests).chmod(0o755)
        self.git("add", "scripts/ci-required-scope.json", "scripts/ci-tests.sh")
        self.git("commit", "-m", "feat: attempt shell injection in ci-tests.sh")
        bad_inject = self.run_gate("--base", structured_base, "--head", "HEAD", "--slice", "Dark", "--allowed-crates", "oasis7_wasm_rule_ext")
        self.assertNotEqual(bad_inject.returncode, 0)
        self.assertIn("surface-4:frozen-ci-engine-entrypoints", bad_inject.stderr)

    def test_8_existing_crate_feature_policy_retirement_and_pending_consumption_sync(self) -> None:
        legacy_fact = ["feature", "oasis7_proto", "crates/oasis7_proto/Cargo.toml", "legacy_support"]
        pending_fact = ["feature", "oasis7_proto", "crates/oasis7_proto/Cargo.toml", "wire_v2"]
        unapproved_fact = ["feature", "oasis7_proto", "crates/oasis7_proto/Cargo.toml", "unapproved_feat"]

        def fp_entry(fact: list[str], state: str, owner: str = "repository_health_engineer") -> dict[str, object]:
            return {
                "fact": fact,
                "state": state,
                "reason": "Controlled feature lifecycle transition",
                "owner_role": owner,
                "issue": 9260,
                "exit_condition": "Retire after migration cutover completes",
            }

        seed_arch = {
            "revision": 1,
            "feature_policy": {
                "revision": 1,
                "entries": [fp_entry(legacy_fact, "active"), fp_entry(pending_fact, "pending")],
            },
            "rules": [{"key": "agent-api", "forbidden": [{"name": "oasis7_proto"}]}],
            "source_rules": [],
        }
        self.git("checkout", "main")
        self.git("checkout", "-b", "task/seed-fp-lifecycle")
        self.write(
            "crates/oasis7_proto/Cargo.toml",
            '[package]\nname = "oasis7_proto"\n\n[features]\nlegacy_support = []\n',
        )
        self.write("scripts/cargo-dev-architecture.json", json.dumps(seed_arch, indent=2) + "\n")
        self.git("add", ".")
        self.git("commit", "-m", "chore: seed existing-crate active and pending feature_policy entries")
        fp_base = self.git("rev-parse", "HEAD")

        # 1. Positive: Cutover retires existing crate's unused active feature (new_pkgs is empty) -> PASS & auditor parity!
        retired_arch = json.loads(json.dumps(seed_arch))
        retired_arch["feature_policy"]["entries"] = [fp_entry(pending_fact, "pending")]
        self.git("checkout", fp_base)
        self.git("checkout", "-b", "task/fp-retire-existing")
        self.write("crates/oasis7_proto/Cargo.toml", '[package]\nname = "oasis7_proto"\n')
        self.write("scripts/cargo-dev-architecture.json", json.dumps(retired_arch, indent=2) + "\n")
        self.git("add", ".")
        self.git("commit", "-m", "refactor: retire unused legacy_support feature")
        fp_retire_head = self.git("rev-parse", "HEAD")
        ok_retire = self.run_gate("--base", fp_base, "--head", "HEAD", "--slice", "Cutover", "--allowed-crates", "oasis7_proto")
        self.assertEqual(ok_retire.returncode, 0, ok_retire.stdout + ok_retire.stderr)
        self.assertTrue(
            is_surface4_dual_write_sync_only_change(self.repo, fp_base, fp_retire_head, "scripts/cargo-dev-architecture.json", "Cutover")
        )

        # 2. Positive: Cutover consumes pre-approved pending feature -> active with identical metadata -> PASS & auditor parity!
        consumed_arch = json.loads(json.dumps(seed_arch))
        consumed_arch["feature_policy"]["entries"] = [fp_entry(legacy_fact, "active"), fp_entry(pending_fact, "active")]
        self.git("checkout", fp_base)
        self.git("checkout", "-b", "task/fp-consume-pending")
        self.write(
            "crates/oasis7_proto/Cargo.toml",
            '[package]\nname = "oasis7_proto"\n\n[features]\nlegacy_support = []\nwire_v2 = []\n',
        )
        self.write("scripts/cargo-dev-architecture.json", json.dumps(consumed_arch, indent=2) + "\n")
        self.git("add", ".")
        self.git("commit", "-m", "feat: consume pre-approved wire_v2 feature")
        fp_consume_head = self.git("rev-parse", "HEAD")
        ok_consume = self.run_gate("--base", fp_base, "--head", "HEAD", "--slice", "Cutover", "--allowed-crates", "oasis7_proto")
        self.assertEqual(ok_consume.returncode, 0, ok_consume.stdout + ok_consume.stderr)
        self.assertTrue(
            is_surface4_dual_write_sync_only_change(self.repo, fp_base, fp_consume_head, "scripts/cargo-dev-architecture.json", "Cutover")
        )

        # 3. Negative: Unauthorized new active/pending addition, rearming active->pending, metadata tamper, or untouched Cargo.toml -> BLOCKED!
        negative_cases = [
            (
                "unapproved-active",
                '[package]\nname = "oasis7_proto"\n\n[features]\nlegacy_support = []\nunapproved_feat = []\n',
                [fp_entry(legacy_fact, "active"), fp_entry(pending_fact, "pending"), fp_entry(unapproved_fact, "active")],
            ),
            (
                "unapproved-pending",
                '[package]\nname = "oasis7_proto"\n\n[features]\nlegacy_support = []\n',
                [fp_entry(legacy_fact, "active"), fp_entry(pending_fact, "pending"), fp_entry(unapproved_fact, "pending")],
            ),
            (
                "rearm-active-to-pending",
                '[package]\nname = "oasis7_proto"\n',
                [fp_entry(legacy_fact, "pending"), fp_entry(pending_fact, "pending")],
            ),
            (
                "changed-metadata-on-consumption",
                '[package]\nname = "oasis7_proto"\n\n[features]\nlegacy_support = []\nwire_v2 = []\n',
                [fp_entry(legacy_fact, "active"), fp_entry(pending_fact, "active", owner="different_owner")],
            ),
            (
                "retire-without-manifest-edit",
                None,
                [fp_entry(pending_fact, "pending")],
            ),
        ]
        for label, manifest_body, entries in negative_cases:
            with self.subTest(fp_negative=label):
                bad_arch = json.loads(json.dumps(seed_arch))
                bad_arch["feature_policy"]["entries"] = entries
                self.git("checkout", fp_base)
                self.git("checkout", "-b", f"task/fp-neg-{label}")
                if manifest_body is not None:
                    self.write("crates/oasis7_proto/Cargo.toml", manifest_body)
                else:
                    self.write("crates/oasis7_proto/src/lib.rs", "pub fn proto_no_manifest_change() {}\n")
                self.write("scripts/cargo-dev-architecture.json", json.dumps(bad_arch, indent=2) + "\n")
                self.git("add", ".")
                self.git("commit", "-m", f"feat: negative feature_policy case {label}")
                neg_head = self.git("rev-parse", "HEAD")
                bad_res = self.run_gate("--base", fp_base, "--head", "HEAD", "--slice", "Cutover", "--allowed-crates", "oasis7_proto")
                self.assertNotEqual(bad_res.returncode, 0, f"expected blocking failure for {label}")
                self.assertIn("surface-4:frozen-ci-engine-entrypoints", bad_res.stderr)
                self.assertFalse(
                    is_surface4_dual_write_sync_only_change(self.repo, fp_base, neg_head, "scripts/cargo-dev-architecture.json", "Cutover")
                )


if __name__ == "__main__":
    unittest.main()
