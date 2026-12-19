#!/usr/bin/env python3
"""End-to-end unit and real-toolchain integration tests for scripts/governance/ci_shadow."""

from __future__ import annotations

import ast
import atexit
import copy
import hashlib
import io
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
import unittest
from unittest import mock

REPO_ROOT = Path(__file__).resolve().parents[3]
CI_SHADOW_DIR = Path(__file__).resolve().parent
GOV_DIR = CI_SHADOW_DIR.parent
SCRIPTS_DIR = REPO_ROOT / "scripts"

for _entry in (str(GOV_DIR), str(SCRIPTS_DIR)):
    if _entry not in sys.path:
        sys.path.insert(0, _entry)

from ci_admission import admit_release, verify_step_b  # noqa: E402
from ci_baseline import validate_replay_output, verify_v0_manifest  # noqa: E402
from ci_launcher import resolve_or_bootstrap_binary, verify_frozen_rust_bundle  # noqa: E402
from ci_shadow import (  # noqa: E402
    CANONICAL_CI_VERSION,
    PYTHON_V0_ROLLBACK_CI_VERSION,
    ShadowParityError,
    bootstrap_real_oasis7_ci,
    build_canonical_shadow_policy_toml,
    build_live_shadow_workspace_capabilities,
    effective_cold_bootstrap_budget_seconds,
    main as shadow_cli_main,
    run_curated_corpus_r4_shadow_diff,
    run_real_engine_bidirectional_admission_drill,
    run_shadow_parity_suite,
)


class _SharedRealOasis7CiSession:
    """Module-cached cold-bootstrapped real tools/oasis7-ci session for fast integration tests."""

    _work_dir: Path | None = None
    _result: tuple[Path, Path, dict, dict] | None = None
    _parity_report: dict | None = None
    _had_root_target_before: bool = False
    _had_tool_target_before: bool = False

    @classmethod
    def ensure_ready(cls) -> tuple[Path, Path, dict, dict]:
        if cls._result is not None:
            return cls._result
        cls._had_root_target_before = (REPO_ROOT / "target").exists()
        cls._had_tool_target_before = (REPO_ROOT / "tools" / "oasis7-ci" / "target").exists()
        work_dir = Path(tempfile.mkdtemp(prefix="oasis7-ci-test-shadow-shared-"))
        atexit.register(shutil.rmtree, work_dir, True)
        try:
            res = bootstrap_real_oasis7_ci(
                REPO_ROOT,
                work_dir=work_dir,
                ci_version=CANONICAL_CI_VERSION,
            )
        except Exception:
            shutil.rmtree(work_dir, ignore_errors=True)
            raise
        cls._work_dir = work_dir
        cls._result = res
        return cls._result

    @classmethod
    def ensure_parity_report(cls) -> dict:
        if cls._parity_report is None:
            cls._parity_report = run_shadow_parity_suite(
                REPO_ROOT,
                prebootstrapped=cls.ensure_ready(),
            )
        return cls._parity_report

    @classmethod
    def cleanup(cls) -> None:
        work_dir = cls._work_dir
        cls._work_dir = None
        cls._result = None
        cls._parity_report = None
        if work_dir is not None:
            shutil.rmtree(work_dir, ignore_errors=True)


def tearDownModule() -> None:
    _SharedRealOasis7CiSession.cleanup()


class RealColdBootstrapTests(unittest.TestCase):
    def test_empty_cargo_home_locked_offline_cold_bootstrap_under_10s_without_root_target(self) -> None:
        self.assertEqual(effective_cold_bootstrap_budget_seconds(10.0, cpu_count=4), 10.0)
        self.assertEqual(effective_cold_bootstrap_budget_seconds(10.0, cpu_count=8), 10.0)
        self.assertEqual(effective_cold_bootstrap_budget_seconds(10.0, cpu_count=2), 20.0)

        bundle_dir, binary_path, manifest, boot_metrics = _SharedRealOasis7CiSession.ensure_ready()
        self.assertTrue(bundle_dir.is_dir())
        self.assertTrue(binary_path.is_file())
        self.assertEqual(manifest["carrier_kind"], "rust-cli-v1")
        self.assertEqual(manifest["ci_version"], CANONICAL_CI_VERSION)
        self.assertEqual(verify_frozen_rust_bundle(bundle_dir), manifest)
        self.assertFalse(boot_metrics["cache_hit"])
        self.assertEqual(boot_metrics["resolution_source"], "cold_bootstrap")
        self.assertTrue(boot_metrics["empty_cargo_home_verified"])
        self.assertTrue(boot_metrics["locked_offline"])
        self.assertTrue(boot_metrics["root_target_untouched"])
        self.assertTrue(boot_metrics["within_budget"])
        self.assertGreater(boot_metrics["bootstrap_child_cpu_seconds"], 0.0)
        self.assertLessEqual(boot_metrics["bootstrap_child_cpu_seconds"], 40.0)
        self.assertLessEqual(boot_metrics["normalized_4core_bootstrap_seconds"], 10.0)
        self.assertLessEqual(
            boot_metrics["bootstrap_elapsed_seconds"],
            boot_metrics["effective_max_bootstrap_seconds"],
        )

        # Verify warm content-addressed cache hit resolves in <50ms with zero cargo invocation.
        warm_res = resolve_or_bootstrap_binary(
            bundle_dir,
            cache_root=Path(boot_metrics["cache_root"]),
            cargo_bin="/nonexistent/cargo",
            verify_manifest_bin_sha=True,
        )
        self.assertTrue(warm_res.cache_hit)
        self.assertEqual(warm_res.resolution_source, "cache")
        self.assertEqual(warm_res.binary_sha256, manifest["linux_x86_64_bin_sha256"])
        self.assertLess(warm_res.elapsed_ms, 50.0)

        self.assertEqual(
            (REPO_ROOT / "target").exists(),
            _SharedRealOasis7CiSession._had_root_target_before,
        )
        self.assertEqual(
            (REPO_ROOT / "tools" / "oasis7-ci" / "target").exists(),
            _SharedRealOasis7CiSession._had_tool_target_before,
        )

    def test_zero_trust_symlink_member_escape_and_exception_cleanup(self) -> None:
        _, binary_path, _, _ = _SharedRealOasis7CiSession.ensure_ready()

        with tempfile.TemporaryDirectory(prefix="oasis7-ci-neg-symlink-") as tmp_str:
            tmp_dir = Path(tmp_str)

            # (a) Symlink repo_root rejected before .resolve() across Python entrypoints and CLI main()
            sym_repo = tmp_dir / "sym_repo_root"
            sym_repo.symlink_to(REPO_ROOT, target_is_directory=True)
            with self.assertRaisesRegex(ShadowParityError, "repo_root must not be a symlink"):
                bootstrap_real_oasis7_ci(sym_repo, work_dir=tmp_dir / "w1")
            with self.assertRaisesRegex(ShadowParityError, "repo_root must not be a symlink"):
                build_live_shadow_workspace_capabilities(sym_repo)
            with self.assertRaisesRegex(ShadowParityError, "repo_root must not be a symlink"):
                run_curated_corpus_r4_shadow_diff(sym_repo, binary_path)
            with self.assertRaisesRegex(ShadowParityError, "repo_root must not be a symlink"):
                run_shadow_parity_suite(sym_repo)
            with self.assertRaisesRegex(ShadowParityError, "repo_root must not be a symlink"):
                run_real_engine_bidirectional_admission_drill(sym_repo)

            sym_bin = tmp_dir / "sym_oasis7_ci"
            sym_bin.symlink_to(binary_path)
            with self.assertRaisesRegex(ShadowParityError, "oasis7-ci binary must not be a symlink"):
                run_curated_corpus_r4_shadow_diff(REPO_ROOT, sym_bin)

            cli_err_buf = io.StringIO()
            with mock.patch("sys.stdout", cli_err_buf):
                cli_rc = shadow_cli_main(["--repo-root", str(sym_repo), "--json"])
            self.assertEqual(cli_rc, 1)
            cli_err_json = json.loads(cli_err_buf.getvalue())
            self.assertFalse(cli_err_json["passed"])
            self.assertEqual(cli_err_json["error_type"], "ShadowParityError")
            self.assertIn("repo_root must not be a symlink", cli_err_json["error"])

            # Also reject symlink work_dir and symlink intermediate tools/ component
            real_work = tmp_dir / "real_work"
            real_work.mkdir()
            sym_work = tmp_dir / "sym_work"
            sym_work.symlink_to(real_work, target_is_directory=True)
            with self.assertRaisesRegex(ShadowParityError, "work_dir must not be a symlink"):
                bootstrap_real_oasis7_ci(REPO_ROOT, work_dir=sym_work)

            repo_sym_tools = tmp_dir / "repo_sym_tools"
            repo_sym_tools.mkdir()
            (repo_sym_tools / "tools").symlink_to(REPO_ROOT / "tools", target_is_directory=True)
            with self.assertRaisesRegex(ShadowParityError, "symlink component"):
                bootstrap_real_oasis7_ci(repo_sym_tools, work_dir=tmp_dir / "w_sym_tools")

            # (b) Nested symlink inside tools/oasis7-ci/src/ even when tools/oasis7-ci/target/ exists,
            #     plus immediate exception-path cleanup of internal mkdtemp when work_dir=None ([P2]).
            outside_file = tmp_dir / "outside_secret.rs"
            outside_file.write_text("pub fn secret() {}\n", encoding="utf-8")

            fake_repo = tmp_dir / "fake_repo_nested_symlink"
            tool_src = fake_repo / "tools" / "oasis7-ci" / "src"
            tool_src.mkdir(parents=True)
            (fake_repo / "tools" / "oasis7-ci" / "target").mkdir(parents=True)
            (fake_repo / "tools" / "oasis7-ci" / "Cargo.toml").write_text(
                '[package]\nname = "oasis7-ci"\nversion = "0.1.0"\nedition = "2024"\n',
                encoding="utf-8",
            )
            (tool_src / "lib.rs").write_text("pub fn ok() {}\n", encoding="utf-8")
            (tool_src / "evil.rs").symlink_to(outside_file)

            created_mkdtemps: list[Path] = []
            real_mkdtemp = tempfile.mkdtemp

            def _tracking_mkdtemp(*args: object, **kwargs: object) -> str:
                created = real_mkdtemp(*args, **kwargs)  # type: ignore[arg-type]
                created_mkdtemps.append(Path(created))
                return created

            with (
                mock.patch("tempfile.mkdtemp", side_effect=_tracking_mkdtemp),
                self.assertRaisesRegex(ShadowParityError, "symlink file forbidden in tools/oasis7-ci: src/evil.rs"),
            ):
                bootstrap_real_oasis7_ci(fake_repo, work_dir=None)
            self.assertEqual(len(created_mkdtemps), 1)
            self.assertFalse(
                created_mkdtemps[0].exists(),
                "bootstrap_real_oasis7_ci must clean up its internal mkdtemp directory immediately on failure",
            )

            # (c) Workspace member path traversal and symlink rejection in build_live_shadow_workspace_capabilities
            outside_pkg = tmp_dir / "outside_pkg"
            outside_pkg.mkdir()
            (outside_pkg / "Cargo.toml").write_text(
                '[package]\nname = "outside_pkg"\nversion = "0.1.0"\nedition = "2024"\n',
                encoding="utf-8",
            )

            ws_root = tmp_dir / "ws_escape_repo"
            (ws_root / "crates" / "alpha_pkg").mkdir(parents=True)
            (ws_root / "crates" / "alpha_pkg" / "Cargo.toml").write_text(
                '[package]\nname = "alpha_pkg"\nversion = "0.1.0"\nedition = "2024"\n',
                encoding="utf-8",
            )

            for bad_member in ("../outside_pkg", str(outside_pkg), "crates/../../outside_pkg"):
                (ws_root / "Cargo.toml").write_text(
                    f'[workspace]\nmembers = ["{bad_member}"]\nresolver = "2"\n',
                    encoding="utf-8",
                )
                with self.assertRaisesRegex(ShadowParityError, "unsafe \\[workspace\\]\\.members path"):
                    build_live_shadow_workspace_capabilities(ws_root)

            (ws_root / "crates" / "sym_pkg").symlink_to(outside_pkg, target_is_directory=True)
            (ws_root / "Cargo.toml").write_text(
                '[workspace]\nmembers = ["crates/sym_pkg"]\nresolver = "2"\n',
                encoding="utf-8",
            )
            with self.assertRaisesRegex(ShadowParityError, "symlink"):
                build_live_shadow_workspace_capabilities(ws_root)

            (ws_root / "crates" / "sym_manifest_pkg").mkdir()
            (ws_root / "crates" / "sym_manifest_pkg" / "Cargo.toml").symlink_to(outside_pkg / "Cargo.toml")
            (ws_root / "Cargo.toml").write_text(
                '[workspace]\nmembers = ["crates/sym_manifest_pkg"]\nresolver = "2"\n',
                encoding="utf-8",
            )
            with self.assertRaisesRegex(ShadowParityError, "symlink"):
                build_live_shadow_workspace_capabilities(ws_root)

            # (d) Verify tearDownModule() / _SharedRealOasis7CiSession.cleanup() cleans up immediately
            scratch_session_dir = Path(real_mkdtemp(prefix="oasis7-ci-teardown-probe-"))
            (scratch_session_dir / "marker.txt").write_text("probe\n", encoding="utf-8")
            with mock.patch.multiple(
                _SharedRealOasis7CiSession,
                _work_dir=scratch_session_dir,
                _result=(scratch_session_dir, binary_path, {}, {}),
                _parity_report={"passed": True},
            ):
                tearDownModule()
                self.assertIsNone(_SharedRealOasis7CiSession._work_dir)
                self.assertIsNone(_SharedRealOasis7CiSession._result)
                self.assertIsNone(_SharedRealOasis7CiSession._parity_report)
            self.assertFalse(scratch_session_dir.exists())



def _stage_lightweight_workspace_manifests(
    src_root: Path,
    dst_root: Path,
) -> list[tuple[str, str, dict]]:
    """Copy root Cargo.toml and member Cargo.toml manifests into dst_root for fast live-graph mutation tests."""
    dst_root.mkdir(parents=True, exist_ok=True)
    root_text = (src_root / "Cargo.toml").read_text(encoding="utf-8")
    (dst_root / "Cargo.toml").write_text(root_text, encoding="utf-8")
    root_toml = tomllib.loads(root_text)
    members = list((root_toml.get("workspace") or {}).get("members") or ())
    discovered: list[tuple[str, str, dict]] = []
    for rel_member in members:
        src_manifest = src_root / rel_member / "Cargo.toml"
        dst_manifest = dst_root / rel_member / "Cargo.toml"
        dst_manifest.parent.mkdir(parents=True, exist_ok=True)
        m_text = src_manifest.read_text(encoding="utf-8")
        dst_manifest.write_text(m_text, encoding="utf-8")
        m_toml = tomllib.loads(m_text)
        pkg_name = str((m_toml.get("package") or {}).get("name") or "")
        discovered.append((rel_member, pkg_name, m_toml))
    return discovered


def _rewrite_ci_metadata_block(
    manifest_path: Path,
    *,
    ring: str,
    capabilities: list[str],
    forbidden: list[str],
    required_lanes: list[str],
    split_from: str | None = None,
) -> None:
    raw = manifest_path.read_text(encoding="utf-8")
    marker = "[package.metadata.ci]"
    idx = raw.find(marker)
    prefix = raw[:idx].rstrip() if idx >= 0 else raw.rstrip()
    fmt_list = lambda items: "[" + ", ".join(f'"{x}"' for x in items) + "]"
    lines = [
        prefix,
        "",
        "[package.metadata.ci]",
        "schema_version = 1",
        f'ring = "{ring}"',
        f"capabilities = {fmt_list(capabilities)}",
        f"forbidden_transitive_capabilities = {fmt_list(forbidden)}",
        f"required_lanes = {fmt_list(required_lanes)}",
    ]
    if split_from is not None:
        lines.append(f'split_from = "{split_from}"')
    manifest_path.write_text("\n".join(lines) + "\n", encoding="utf-8")


class FullTenSubcommandShadowParityTests(unittest.TestCase):
    def test_all_ten_real_subcommands_live_workspace_graph_and_curated_r4_parity(self) -> None:
        preboot = _SharedRealOasis7CiSession.ensure_ready()
        _, binary_path, _, _ = preboot

        report = _SharedRealOasis7CiSession.ensure_parity_report()
        self.assertTrue(report["passed"])
        self.assertEqual(
            set(report["subcommands_verified"]),
            {
                "r1-audit",
                "validate-config",
                "render-workflows",
                "verify-workflows",
                "check-graph",
                "reconcile",
                "plan",
                "cache-identity",
                "partition-tier2",
                "health",
            },
        )

        # 2a) r1-audit
        r1 = report["r1_audit"]
        self.assertTrue(r1["passed"])
        self.assertGreaterEqual(r1["discovered_business_crate_count"], 58)
        self.assertGreaterEqual(r1["discovered_business_crates"], 58)
        self.assertEqual(r1["violations"], [])

        # 2b) validate-config / render-workflows / verify-workflows / 0-byte YAML diff / Step B
        wf = report["workflows"]
        self.assertEqual(wf["dynamic_mutation_yaml_diff_bytes"], 0)
        self.assertEqual(wf["step_b_errors"], [])
        self.assertEqual(len(wf["topology_sha256"]), 64)
        self.assertEqual(len(wf["static_policy_projection_sha256"]), 64)

        # 2c) Live workspace check-graph & reconcile (>= 59 members) + negative self-downgrade check
        graph_info = report["live_workspace_graph"]
        cg = graph_info["check_graph"]
        rec = graph_info["reconcile"]
        self.assertTrue(cg["passed"])
        self.assertGreaterEqual(cg["package_count"], 59)
        self.assertGreaterEqual(cg["migrated_count"], 18)
        self.assertEqual(cg["violations"], [])
        self.assertTrue(rec["passed"])
        self.assertEqual(rec["violations"], [])
        self.assertEqual(rec["graph_sha256"], cg["graph_sha256"])

        live_caps = build_live_shadow_workspace_capabilities(REPO_ROOT)
        # Sub-3a 100% completion ratchet: every live workspace member must declare [package.metadata.ci].
        self.assertGreaterEqual(live_caps["member_count"], 60)
        self.assertEqual(
            live_caps["migrated_member_count"],
            live_caps["member_count"],
            "100% of workspace members must declare [package.metadata.ci] (zero unmigrated legacy fallbacks)",
        )

        with tempfile.TemporaryDirectory(prefix="oasis7-ci-sub3a-r4-") as tmp_str:
            tmp_dir = Path(tmp_str)
            base_graph = tmp_dir / "baseline_graph.toml"
            legacy_caps = tmp_dir / "legacy_caps.toml"
            base_graph.write_text(live_caps["baseline_graph_toml"], encoding="utf-8")
            legacy_caps.write_text(live_caps["legacy_capabilities_toml"], encoding="utf-8")

            # Discover live L0 and L2/L3 members dynamically without hardcoded business crate names.
            probe_ws = tmp_dir / "probe_ws"
            members_info = _stage_lightweight_workspace_manifests(REPO_ROOT, probe_ws)
            l0_members = [
                (rel, pkg, doc)
                for rel, pkg, doc in members_info
                if ((doc.get("package") or {}).get("metadata") or {}).get("ci", {}).get("ring") == "L0"
                and len(((doc.get("package") or {}).get("metadata") or {}).get("ci", {}).get("required_lanes") or ()) >= 2
            ]
            high_ring_members = [
                (rel, pkg, doc)
                for rel, pkg, doc in members_info
                if ((doc.get("package") or {}).get("metadata") or {}).get("ci", {}).get("ring") in ("L2", "L3")
            ]
            self.assertGreaterEqual(len(l0_members), 2)
            self.assertGreaterEqual(len(high_ring_members), 1)

            # Negative 1: Dropping a required lane in [package.metadata.ci] fails closed with self_downgrade_required_lane.
            neg_lane_ws = tmp_dir / "neg_lane_ws"
            _stage_lightweight_workspace_manifests(REPO_ROOT, neg_lane_ws)
            rel0, _, doc0 = l0_members[0]
            ci0 = doc0["package"]["metadata"]["ci"]
            _rewrite_ci_metadata_block(
                neg_lane_ws / rel0 / "Cargo.toml",
                ring=str(ci0["ring"]),
                capabilities=list(ci0.get("capabilities") or ()),
                forbidden=list(ci0.get("forbidden_transitive_capabilities") or ()),
                required_lanes=list(ci0["required_lanes"])[:1],
            )
            neg_proc = subprocess.run(
                [
                    str(binary_path),
                    "reconcile",
                    "--baseline-graph",
                    str(base_graph),
                    "--candidate-workspace",
                    str(neg_lane_ws / "Cargo.toml"),
                    "--candidate-legacy-capabilities",
                    str(legacy_caps),
                    "--json",
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(neg_proc.returncode, 0)
            neg_json = json.loads(neg_proc.stdout)
            self.assertFalse(neg_json["passed"])
            self.assertTrue(
                any(v["kind"] == "self_downgrade_required_lane" for v in neg_json["violations"])
            )

            # Negative 2: Weakening ring (L0 -> L3) or introducing reverse ring dependency (L0 -> L2/L3) fails closed.
            neg_ring_ws = tmp_dir / "neg_ring_ws"
            _stage_lightweight_workspace_manifests(REPO_ROOT, neg_ring_ws)
            _rewrite_ci_metadata_block(
                neg_ring_ws / rel0 / "Cargo.toml",
                ring="L3",
                capabilities=list(ci0.get("capabilities") or ()),
                forbidden=list(ci0.get("forbidden_transitive_capabilities") or ()),
                required_lanes=list(ci0["required_lanes"]),
            )
            neg_ring_proc = subprocess.run(
                [
                    str(binary_path),
                    "reconcile",
                    "--baseline-graph",
                    str(base_graph),
                    "--candidate-workspace",
                    str(neg_ring_ws / "Cargo.toml"),
                    "--candidate-legacy-capabilities",
                    str(legacy_caps),
                    "--json",
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(neg_ring_proc.returncode, 0)
            neg_ring_json = json.loads(neg_ring_proc.stdout)
            self.assertFalse(neg_ring_json["passed"])
            self.assertTrue(
                any(v["kind"] == "self_downgrade_ring_escalation" for v in neg_ring_json["violations"])
            )

            neg_inv_ws = tmp_dir / "neg_inv_ws"
            _stage_lightweight_workspace_manifests(REPO_ROOT, neg_inv_ws)
            high_rel, high_pkg, _ = high_ring_members[0]
            rel_to_high = Path(
                *([ ".." ] * len(Path(rel0).parts)),
                high_rel,
            ).as_posix()
            inv_manifest = neg_inv_ws / rel0 / "Cargo.toml"
            inv_text = inv_manifest.read_text(encoding="utf-8")
            if "\n[dependencies]\n" in inv_text:
                inv_text = inv_text.replace(
                    "\n[dependencies]\n",
                    f'\n[dependencies]\n{high_pkg} = {{ path = "{rel_to_high}" }}\n',
                    1,
                )
            else:
                inv_text += f'\n[dependencies]\n{high_pkg} = {{ path = "{rel_to_high}" }}\n'
            inv_manifest.write_text(inv_text, encoding="utf-8")
            neg_inv_proc = subprocess.run(
                [
                    str(binary_path),
                    "check-graph",
                    "--workspace-manifest",
                    str(neg_inv_ws / "Cargo.toml"),
                    "--legacy-capabilities",
                    str(legacy_caps),
                    "--json",
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(neg_inv_proc.returncode, 0)
            neg_inv_json = json.loads(neg_inv_proc.stdout)
            self.assertFalse(neg_inv_json["passed"])
            self.assertTrue(any(v["kind"] == "ring_inversion" for v in neg_inv_json["violations"]))

            # Positive 1 (R4): Two non-overlapping packages evolve independently in 1-PR each and merge cleanly.
            rel1, _, doc1 = l0_members[1]
            ci1 = doc1["package"]["metadata"]["ci"]
            for idx_label, (m_rel, m_ci) in (("pr_a", (rel0, ci0)), ("pr_b", (rel1, ci1))):
                ind_ws = tmp_dir / f"ind_{idx_label}_ws"
                _stage_lightweight_workspace_manifests(REPO_ROOT, ind_ws)
                _rewrite_ci_metadata_block(
                    ind_ws / m_rel / "Cargo.toml",
                    ring=str(m_ci["ring"]),
                    capabilities=sorted({*list(m_ci.get("capabilities") or ()), f"additive-{idx_label}"}),
                    forbidden=list(m_ci.get("forbidden_transitive_capabilities") or ()),
                    required_lanes=sorted({*list(m_ci["required_lanes"]), "extended-smoke"}),
                )
                ind_proc = subprocess.run(
                    [
                        str(binary_path),
                        "reconcile",
                        "--baseline-graph",
                        str(base_graph),
                        "--candidate-workspace",
                        str(ind_ws / "Cargo.toml"),
                        "--candidate-legacy-capabilities",
                        str(legacy_caps),
                        "--json",
                    ],
                    capture_output=True,
                    text=True,
                    check=False,
                )
                self.assertEqual(ind_proc.returncode, 0, ind_proc.stderr or ind_proc.stdout)
                self.assertTrue(json.loads(ind_proc.stdout)["passed"])

            # Positive 2 & Negative 3 (R4): Compliant 1-PR crate split (split_from) passes; obligation-shedding split fails closed.
            split_ws = tmp_dir / "split_ok_ws"
            _stage_lightweight_workspace_manifests(REPO_ROOT, split_ws)
            parent_pkg = str(doc0["package"]["name"])
            child_rel = "crates/synthetic_split_child_pkg"
            (split_ws / child_rel).mkdir(parents=True, exist_ok=True)
            root_split_toml = (split_ws / "Cargo.toml").read_text(encoding="utf-8").replace(
                'members = [',
                f'members = [\n  "{child_rel}",',
                1,
            )
            (split_ws / "Cargo.toml").write_text(root_split_toml, encoding="utf-8")
            (split_ws / child_rel / "Cargo.toml").write_text(
                '[package]\nname = "synthetic_split_child_pkg"\nversion = "0.1.0"\nedition = "2024"\n',
                encoding="utf-8",
            )
            _rewrite_ci_metadata_block(
                split_ws / child_rel / "Cargo.toml",
                ring=str(ci0["ring"]),
                capabilities=list(ci0.get("capabilities") or ()),
                forbidden=list(ci0.get("forbidden_transitive_capabilities") or ()),
                required_lanes=list(ci0["required_lanes"]),
                split_from=parent_pkg,
            )
            split_ok_proc = subprocess.run(
                [
                    str(binary_path),
                    "reconcile",
                    "--baseline-graph",
                    str(base_graph),
                    "--candidate-workspace",
                    str(split_ws / "Cargo.toml"),
                    "--candidate-legacy-capabilities",
                    str(legacy_caps),
                    "--json",
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(split_ok_proc.returncode, 0, split_ok_proc.stderr or split_ok_proc.stdout)
            split_ok_json = json.loads(split_ok_proc.stdout)
            self.assertTrue(split_ok_json["passed"])
            self.assertIn("synthetic_split_child_pkg", split_ok_json["split_packages"])

            _rewrite_ci_metadata_block(
                split_ws / child_rel / "Cargo.toml",
                ring=str(ci0["ring"]),
                capabilities=list(ci0.get("capabilities") or ()),
                forbidden=list(ci0.get("forbidden_transitive_capabilities") or ()),
                required_lanes=list(ci0["required_lanes"])[:1],
                split_from=parent_pkg,
            )
            split_bad_proc = subprocess.run(
                [
                    str(binary_path),
                    "reconcile",
                    "--baseline-graph",
                    str(base_graph),
                    "--candidate-workspace",
                    str(split_ws / "Cargo.toml"),
                    "--candidate-legacy-capabilities",
                    str(legacy_caps),
                    "--json",
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(split_bad_proc.returncode, 0)
            split_bad_json = json.loads(split_bad_proc.stdout)
            self.assertFalse(split_bad_json["passed"])
            self.assertTrue(
                any(v["kind"] == "split_lineage_missing_required_lane" for v in split_bad_json["violations"])
            )

        # 2d) Curated corpus R4 replay shadow diff (dark mode + candidate preview)
        r4 = report["r4_curated_replay"]
        self.assertEqual(r4["complete_sample_count"], 7)
        self.assertTrue(r4["replay_runner_compare_gate_passed"])
        for mode_key in ("dark_default_audit", "candidate_preview_audit"):
            audit_doc = r4[mode_key]
            self.assertTrue(audit_doc["gate_passed"])
            self.assertEqual(audit_doc["total_samples"], 7)
            self.assertEqual(audit_doc["passed_samples"], 7)
            self.assertEqual(audit_doc["failed_samples"], 0)
            self.assertEqual(audit_doc["incomplete_coverage_samples"], 0)
            self.assertEqual(audit_doc["coverage_regressions"], 0)
            self.assertEqual(audit_doc["lane_placement_regressions"], 0)
            self.assertEqual(audit_doc["unproven_dedup_regressions"], 0)
        self.assertEqual(r4["full_corpus_with_incomplete_canary"]["incomplete_coverage_samples"], 1)
        self.assertFalse(r4["full_corpus_with_incomplete_canary"]["gate_passed"])

        # 2e) cache-identity, partition-tier2, and health + negative R2 pairing rejection
        ci_summary = report["cache_identity"]
        self.assertTrue(ci_summary["writer_save_allowed"])
        self.assertFalse(ci_summary["reader_save_allowed"])

        with tempfile.TemporaryDirectory(prefix="oasis7-ci-neg-cache-") as tmp_str:
            cp_path = Path(tmp_str) / "cache_policy.toml"
            cp_path.write_text(
                build_canonical_shadow_policy_toml(include_cache_registry=True),
                encoding="utf-8",
            )
            unauth_writer = subprocess.run(
                [
                    str(binary_path),
                    "cache-identity",
                    "--policy",
                    str(cp_path),
                    "--family",
                    "rust-workspace-container",
                    "--role",
                    "writer",
                    "--job",
                    "compile-and-artifact-build",
                    "--abi-env",
                    f"CARGO_LOCK_SHA256={'a' * 64}",
                    "--abi-env",
                    f"RUSTC_VERSION_HASH={'b' * 64}",
                    "--json",
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(unauth_writer.returncode, 0)
            self.assertIn("R2 pairing violation", unauth_writer.stdout)

        t2 = report["partition_tier2"]["candidate_preview"]
        self.assertFalse(t2["active_cutover"])
        self.assertTrue(t2["candidate_preview"])
        self.assertEqual(t2["serial_timing_pool"]["cargo_test_args"], ["--test-threads=1"])
        self.assertTrue(t2["conservation_verified"])

        health = report["health"]
        self.assertTrue(health["valid"])
        self.assertTrue(health["read_only_advisory"])
        self.assertTrue(health["phase3b_exit_target_met"])
        self.assertTrue(health["phase4_ready"])
        self.assertEqual(health["failure_attribution"]["total_failed_runs"], 4)


    def test_git_ref_trusted_reconcile_shadow_vs_enforce_modes(self) -> None:
        from ci_shadow import (
            extract_trusted_baseline_graph_from_git_ref,
            resolve_effective_reconcile_mode,
            run_git_ref_reconcile,
        )

        import tomllib as _tomllib
        _, binary_path, _, _ = _SharedRealOasis7CiSession.ensure_ready()
        live_pol_flags = (_tomllib.loads((REPO_ROOT / "ci" / "policy.toml").read_text(encoding="utf-8")).get("feature_flags") or {})
        expected_live_mode = "enforce" if live_pol_flags.get("active_reconcile") is True else "shadow"
        self.assertEqual(resolve_effective_reconcile_mode(REPO_ROOT, "policy"), expected_live_mode)
        with tempfile.TemporaryDirectory(prefix="oasis7-ci-mode-pol-") as pol_tmp:
            p_root = Path(pol_tmp)
            (p_root / "ci").mkdir(parents=True)
            (p_root / "ci" / "policy.toml").write_text('ci_version = "0.1.1"\n[feature_flags]\nactive_reconcile = false\n', encoding="utf-8")
            self.assertEqual(resolve_effective_reconcile_mode(p_root, "policy"), "shadow")
            (p_root / "ci" / "policy.toml").write_text('ci_version = "0.1.1"\n[feature_flags]\nactive_reconcile = true\n', encoding="utf-8")
            self.assertEqual(resolve_effective_reconcile_mode(p_root, "policy"), "enforce")

        trusted = extract_trusted_baseline_graph_from_git_ref(REPO_ROOT, "HEAD")
        self.assertEqual(len(trusted["policy_sha"]), 40)
        self.assertGreaterEqual(trusted["member_count"], 60)
        self.assertEqual(trusted["migrated_member_count"], trusted["member_count"])

        ok_rep = run_git_ref_reconcile(
            REPO_ROOT,
            policy_ref="HEAD",
            mode="enforce",
            binary_path=binary_path,
        )
        self.assertTrue(ok_rep["passed"])
        self.assertFalse(ok_rep["blocking"])
        self.assertEqual(ok_rep["effective_mode"], "enforce")

        # Downgraded candidate: shadow mode reports passed=False & blocking=False; enforce mode sets blocking=True
        with tempfile.TemporaryDirectory(prefix="oasis7-ci-gitref-bridge-") as tmp_str:
            cand_ws = Path(tmp_str) / "cand_ws"
            members_info = _stage_lightweight_workspace_manifests(REPO_ROOT, cand_ws)
            rel0, _, doc0 = next(
                (r, p, d)
                for r, p, d in members_info
                if len(((d.get("package") or {}).get("metadata") or {}).get("ci", {}).get("required_lanes") or ()) >= 2
            )
            ci0 = doc0["package"]["metadata"]["ci"]
            _rewrite_ci_metadata_block(
                cand_ws / rel0 / "Cargo.toml",
                ring=str(ci0["ring"]),
                capabilities=list(ci0.get("capabilities") or ()),
                forbidden=list(ci0.get("forbidden_transitive_capabilities") or ()),
                required_lanes=list(ci0["required_lanes"])[:1],
            )
            shadow_rep = run_git_ref_reconcile(
                REPO_ROOT,
                policy_ref="HEAD",
                candidate_root=cand_ws,
                mode="shadow",
                binary_path=binary_path,
            )
            self.assertFalse(shadow_rep["passed"])
            self.assertFalse(shadow_rep["blocking"])

            enforce_rep = run_git_ref_reconcile(
                REPO_ROOT,
                policy_ref="HEAD",
                candidate_root=cand_ws,
                mode="enforce",
                binary_path=binary_path,
            )
            self.assertFalse(enforce_rep["passed"])
            self.assertTrue(enforce_rep["blocking"])

            # Already-baselined split package in policy_ref must preserve split_from in baseline_graph_toml
            # so subsequent unrelated PRs do not trip baseline_split_from_mutated, while mutating split_from
            # or declaring invalid/self-referential split_from still fails closed.
            split_git_repo = Path(tmp_str) / "split_baselined_repo"
            (split_git_repo / "crates" / "synthetic_parent_pkg").mkdir(parents=True)
            (split_git_repo / "crates" / "synthetic_split_child_pkg").mkdir(parents=True)
            (split_git_repo / "Cargo.toml").write_text(
                '[workspace]\nmembers = ["crates/synthetic_parent_pkg", "crates/synthetic_split_child_pkg"]\nresolver = "2"\n',
                encoding="utf-8",
            )
            (split_git_repo / "crates" / "synthetic_parent_pkg" / "Cargo.toml").write_text(
                '[package]\nname = "synthetic_parent_pkg"\nversion = "0.1.0"\nedition = "2024"\n\n'
                '[package.metadata.ci]\nschema_version = 1\nring = "L1"\ncapabilities = ["store"]\n'
                'forbidden_transitive_capabilities = ["browser-dom"]\nrequired_lanes = ["clippy-strict", "unit-tests"]\n',
                encoding="utf-8",
            )
            child_manifest = split_git_repo / "crates" / "synthetic_split_child_pkg" / "Cargo.toml"
            child_manifest.write_text(
                '[package]\nname = "synthetic_split_child_pkg"\nversion = "0.1.0"\nedition = "2024"\n\n'
                '[package.metadata.ci]\nschema_version = 1\nring = "L1"\nsplit_from = "synthetic_parent_pkg"\n'
                'capabilities = ["store-child"]\nforbidden_transitive_capabilities = ["browser-dom"]\n'
                'required_lanes = ["clippy-strict", "unit-tests"]\n',
                encoding="utf-8",
            )
            subprocess.run(["git", "init", "-q", "-b", "main", str(split_git_repo)], check=True)
            subprocess.run(["git", "-C", str(split_git_repo), "config", "user.name", "Fixture"], check=True)
            subprocess.run(["git", "-C", str(split_git_repo), "config", "user.email", "fixture@example.invalid"], check=True)
            subprocess.run(["git", "-C", str(split_git_repo), "add", "."], check=True)
            subprocess.run(["git", "-C", str(split_git_repo), "commit", "-qm", "baseline split"], check=True)

            extracted_split = extract_trusted_baseline_graph_from_git_ref(split_git_repo, "HEAD")
            live_split = build_live_shadow_workspace_capabilities(split_git_repo)
            self.assertIn('split_from = "synthetic_parent_pkg"', extracted_split["baseline_graph_toml"])
            self.assertIn('split_from = "synthetic_parent_pkg"', live_split["baseline_graph_toml"])

            baselined_ok = run_git_ref_reconcile(
                split_git_repo,
                policy_ref="HEAD",
                mode="enforce",
                binary_path=binary_path,
            )
            self.assertTrue(baselined_ok["passed"], baselined_ok)
            self.assertFalse(baselined_ok["blocking"])
            self.assertEqual(baselined_ok["reconcile"]["split_packages"], [])

            child_manifest.write_text(
                child_manifest.read_text(encoding="utf-8").replace(
                    'split_from = "synthetic_parent_pkg"',
                    'split_from = "other_parent_pkg"',
                ),
                encoding="utf-8",
            )
            mutated_split = run_git_ref_reconcile(
                split_git_repo,
                policy_ref="HEAD",
                mode="enforce",
                binary_path=binary_path,
            )
            self.assertFalse(mutated_split["passed"])
            self.assertTrue(mutated_split["blocking"])
            self.assertTrue(
                any(v.get("kind") == "baseline_split_from_mutated" for v in mutated_split["reconcile"]["violations"]),
                mutated_split,
            )

            for bad_sf in ('""', '"synthetic_split_child_pkg"', '42'):
                child_manifest.write_text(
                    '[package]\nname = "synthetic_split_child_pkg"\nversion = "0.1.0"\nedition = "2024"\n\n'
                    f'[package.metadata.ci]\nschema_version = 1\nring = "L1"\nsplit_from = {bad_sf}\n'
                    'capabilities = ["store-child"]\nforbidden_transitive_capabilities = ["browser-dom"]\n'
                    'required_lanes = ["clippy-strict", "unit-tests"]\n',
                    encoding="utf-8",
                )
                with self.assertRaisesRegex(ShadowParityError, "invalid.*split_from"):
                    build_live_shadow_workspace_capabilities(split_git_repo)


class RealEngineBidirectionalAdmissionDrillTests(unittest.TestCase):
    def test_steps_a_through_d_upgrade_rollback_negative_rejections_and_cli(self) -> None:
        preboot = _SharedRealOasis7CiSession.ensure_ready()
        bundle_dir, binary_path, manifest_dict, _ = preboot
        parity_report = _SharedRealOasis7CiSession.ensure_parity_report()

        r4_dark = parity_report["r4_curated_replay"]["dark_default_audit"]
        drill = run_real_engine_bidirectional_admission_drill(
            REPO_ROOT,
            prebootstrapped=preboot,
            replay_audit_report=r4_dark,
            cost_baseline_report=parity_report["cost_baseline_report"],
        )
        self.assertTrue(drill["passed"])
        self.assertTrue(drill["real_binary_drift_rejection_verified"])

        up = drill["upgrade_decision"]
        self.assertTrue(up["admitted"])
        self.assertEqual(up["carrier_kind"], "rust-cli-v1")
        self.assertEqual(up["ci_version"], CANONICAL_CI_VERSION)
        self.assertEqual(up["errors"], [])
        for step in ("step_a", "step_b", "step_c", "step_d"):
            self.assertTrue(up["steps"][step]["passed"])

        rb = drill["rollback_decision"]
        self.assertTrue(rb["admitted"])
        self.assertEqual(rb["carrier_kind"], "python-v0")
        self.assertEqual(rb["ci_version"], PYTHON_V0_ROLLBACK_CI_VERSION)
        self.assertEqual(rb["errors"], [])
        for step in ("step_a", "step_b", "step_c", "step_d"):
            self.assertTrue(rb["steps"][step]["passed"])

        # Negative admission checks with the real Rust binary (tampered binary SHA & downgraded R4 receipt)
        with tempfile.TemporaryDirectory(prefix="oasis7-ci-neg-admit-") as tmp_str:
            stage = Path(tmp_str) / "repo"
            (stage / "ci").mkdir(parents=True)
            (stage / ".github" / "workflows").mkdir(parents=True)
            shutil.copytree(bundle_dir, stage / "third_party" / "oasis7-ci")
            (stage / "ci" / "policy.toml").write_text(
                build_canonical_shadow_policy_toml(),
                encoding="utf-8",
            )
            subprocess.run(
                [
                    str(binary_path),
                    "render-workflows",
                    "--policy",
                    str(stage / "ci" / "policy.toml"),
                    "--out-dir",
                    str(stage / ".github" / "workflows"),
                ],
                check=True,
                capture_output=True,
                text=True,
            )

            # 1) Downgraded replay receipt (coverage_regressions = 1) -> Step D fails closed
            bad_replay = copy.deepcopy(r4_dark)
            bad_replay["coverage_regressions"] = 1
            bad_replay["gate_passed"] = False
            bad_step_d = admit_release(
                repo_root=stage,
                policy_toml_path=stage / "ci" / "policy.toml",
                manifest_path=stage / "third_party" / "oasis7-ci" / "RELEASE_MANIFEST.json",
                receipt={
                    "candidate_full_status": "passed",
                    "independent_review_approved": True,
                    "replay_audit": bad_replay,
                },
                binary_path=binary_path,
                verifier_runner=lambda cmd: subprocess.run(
                    cmd,
                    cwd=str(stage),
                    capture_output=True,
                    text=True,
                    check=False,
                ),
            )
            self.assertFalse(bad_step_d["admitted"])
            self.assertTrue(bad_step_d["steps"]["step_c"]["passed"])
            self.assertFalse(bad_step_d["steps"]["step_d"]["passed"])

            # 2) Tampered binary mismatching linux_x86_64_bin_sha256 -> Step C fails closed
            fake_bin = Path(tmp_str) / "tampered-oasis7-ci"
            fake_bin.write_bytes(binary_path.read_bytes() + b"\x00")
            fake_bin.chmod(0o755)
            bad_step_c = admit_release(
                repo_root=stage,
                policy_toml_path=stage / "ci" / "policy.toml",
                manifest_path=stage / "third_party" / "oasis7-ci" / "RELEASE_MANIFEST.json",
                receipt={
                    "candidate_full_status": "passed",
                    "independent_review_approved": True,
                    "replay_audit": r4_dark,
                },
                binary_path=fake_bin,
                verifier_runner=lambda cmd: subprocess.run(
                    cmd,
                    cwd=str(stage),
                    capture_output=True,
                    text=True,
                    check=False,
                ),
            )
            self.assertFalse(bad_step_c["admitted"])
            self.assertFalse(bad_step_c["steps"]["step_c"]["passed"])
            self.assertNotEqual(
                hashlib.sha256(fake_bin.read_bytes()).hexdigest(),
                manifest_dict["linux_x86_64_bin_sha256"],
            )

        # Verify CLI `shadow_parity.py --repo-root <REPO_ROOT> --json`
        out_buf = io.StringIO()
        with (
            mock.patch.dict(
                shadow_cli_main.__globals__,
                {
                    "bootstrap_real_oasis7_ci": lambda *a, **kw: preboot,
                    "run_shadow_parity_suite": lambda *a, **kw: parity_report,
                    "run_real_engine_bidirectional_admission_drill": lambda *a, **kw: drill,
                },
            ),
            mock.patch("sys.stdout", out_buf),
        ):
            rc = shadow_cli_main(["--repo-root", str(REPO_ROOT), "--json"])
        self.assertEqual(rc, 0)
        cli_json = json.loads(out_buf.getvalue())
        self.assertTrue(cli_json["passed"])
        self.assertTrue(cli_json["bidirectional_admission_drill"]["passed"])
        self.assertEqual(len(cli_json["shadow_parity"]["subcommands_verified"]), 10)
        self.assertEqual(verify_step_b(
            (REPO_ROOT / ".github" / "workflows" / "rust.yml").read_text(encoding="utf-8"),
            (REPO_ROOT / ".github" / "workflows" / "rust-full.yml").read_text(encoding="utf-8"),
        ), [])
        self.assertIsNotNone(validate_replay_output)
        self.assertIsNotNone(verify_v0_manifest)
        self.assertIsNotNone(ShadowParityError)


class ZeroBusinessLiteralAstAuditTests(unittest.TestCase):
    def _discover_live_business_crate_tokens(self) -> set[str]:
        root_toml = tomllib.loads((REPO_ROOT / "Cargo.toml").read_text(encoding="utf-8"))
        members = list((root_toml.get("workspace") or {}).get("members") or ())
        business: set[str] = set()
        for rel in members:
            leaf = Path(rel).name
            business.update({leaf, leaf.replace("-", "_"), leaf.replace("_", "-")})
            m_path = REPO_ROOT / rel / "Cargo.toml"
            if m_path.is_file():
                parsed = tomllib.loads(m_path.read_text(encoding="utf-8"))
                pkg_name = (parsed.get("package") or {}).get("name")
                if isinstance(pkg_name, str) and pkg_name:
                    business.update({pkg_name, pkg_name.replace("-", "_"), pkg_name.replace("_", "-")})

        crates_dir = REPO_ROOT / "crates"
        if crates_dir.is_dir():
            for manifest in crates_dir.rglob("Cargo.toml"):
                if "target" in manifest.parts:
                    continue
                parsed = tomllib.loads(manifest.read_text(encoding="utf-8"))
                pkg_name = (parsed.get("package") or {}).get("name")
                if isinstance(pkg_name, str) and pkg_name:
                    business.update({pkg_name, pkg_name.replace("-", "_"), pkg_name.replace("_", "-")})

        business -= {"oasis7-ci", "oasis7_ci"}
        return {tok for tok in business if len(tok) >= 3}

    def test_shadow_parity_contains_zero_hardcoded_workspace_business_crate_literals(self) -> None:
        forbidden = self._discover_live_business_crate_tokens()
        self.assertGreaterEqual(len(forbidden), 59)
        pattern = re.compile(
            r"(?<![A-Za-z0-9_])(?:"
            + "|".join(re.escape(tok) for tok in sorted(forbidden, key=len, reverse=True))
            + r")(?![A-Za-z0-9_])"
        )

        for filename in ("__init__.py", "git_ref_reconcile.py", "shadow_parity.py"):
            target = CI_SHADOW_DIR / filename
            source = target.read_text(encoding="utf-8")
            tree = ast.parse(source, filename=filename)
            hits: list[str] = []

            for node in ast.walk(tree):
                lineno = getattr(node, "lineno", 0)
                texts: list[str] = []
                if isinstance(node, ast.Name):
                    texts.append(node.id)
                elif isinstance(node, ast.Attribute):
                    texts.append(node.attr)
                elif isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)):
                    texts.append(node.name)
                elif isinstance(node, ast.arg):
                    texts.append(node.arg)
                elif isinstance(node, ast.Constant) and isinstance(node.value, str):
                    texts.append(node.value)
                for text in texts:
                    for match in pattern.finditer(text):
                        hits.append(f"{filename}:{lineno}:{match.group(0)}")

            self.assertEqual(
                hits,
                [],
                f"{filename} contains forbidden workspace business crate literals: {hits}",
            )


if __name__ == "__main__":
    unittest.main()
