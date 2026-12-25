#!/usr/bin/env python3
"""Unit tests for scripts/check-governance-hygiene-three-tier-report.py."""

from __future__ import annotations

import importlib.util
import io
import json
import subprocess
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path


SCRIPTS_DIR = Path(__file__).resolve().parents[1]
REPO_ROOT = SCRIPTS_DIR.parent


def _load_module():
    script = SCRIPTS_DIR / "check-governance-hygiene-three-tier-report.py"
    spec = importlib.util.spec_from_file_location(
        "check_governance_hygiene_three_tier_report", script
    )
    assert spec and spec.loader
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


three_tier = _load_module()

ID_PROD_1 = "O7-REQ-11111111-2222-4333-8444-555555555555"
ID_PROD_2 = "O7-REQ-22222222-3333-4444-9555-666666666666"
ID_PROF_1 = "O7-REQ-33333333-4444-4555-a666-777777777777"
ID_UNDECLARED = "O7-REQ-99999999-8888-4777-b666-555555555555"


def _init_git_repo(root: Path) -> None:
    subprocess.run(["git", "init", "-q", "-b", "main"], cwd=root, check=True)
    subprocess.run(["git", "config", "user.email", "test@example.com"], cwd=root, check=True)
    subprocess.run(["git", "config", "user.name", "Test"], cwd=root, check=True)


def _write_minimal_boundary_script(root: Path) -> None:
    scripts = root / "scripts"
    scripts.mkdir(parents=True, exist_ok=True)
    (scripts / "check-pr-boundaries.sh").write_text(
        "#!/usr/bin/env bash\n"
        "crate_to_ring_static() {\n"
        "  case \"$1\" in\n"
        "    oasis7_node|\\\n"
        "    oasis7_proto)\n"
        "      echo 0\n"
        "      ;;\n"
        "    oasis7_wasm_*) echo 1 ;;\n"
        "    *)\n"
        "      echo -1\n"
        "      ;;\n"
        "  esac\n"
        "}\n",
        encoding="utf-8",
    )


class ThreeTierGovernanceReportTests(unittest.TestCase):
    def test_clean_synthetic_three_tier_repo_json_and_text_modes(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _init_git_repo(root)
            _write_minimal_boundary_script(root)

            prod_dir = root / "doc/product/demo"
            prod_dir.mkdir(parents=True)
            (prod_dir / "prd.md").write_text(
                "# Demo Module PRD\n\n"
                "> 凡标 `系统设计状态：未核实` 的卡片按根组合锁定。\n"
                "<!--\n- 系统设计状态：未设计\n- 实现状态：未实现\n-->\n"
                "```markdown\n- 系统设计状态：未核实\n- 实现状态：未核实\n```\n\n"
                "#### 功能状态卡：SC-1\n\n"
                f"Trace ID: {ID_PROD_1}\n\n"
                "- 系统设计状态：未核实\n"
                "- 实现状态：部分实现\n",
                encoding="utf-8",
            )
            (prod_dir / "feature.prd.md").write_text(
                "# Feature Topic PRD\n\n"
                "#### REQ-DEMO-001\n\n"
                f"Trace ID: {ID_PROD_2}\n\n"
                "- 系统设计状态：已覆盖\n"
                "- 实现状态：已实现待验证\n",
                encoding="utf-8",
            )

            design_dir = root / "doc/world-runtime/topic"
            design_dir.mkdir(parents=True)
            (design_dir / "engine.design.md").write_text(
                "# Engine Design\n\n"
                f"Trace ID: {ID_PROF_1}\n"
                f"Trace refs: {ID_PROD_1}; {ID_PROD_2}\n",
                encoding="utf-8",
            )
            gov_dir = root / "doc/engineering/doc-governance"
            gov_dir.mkdir(parents=True)
            (gov_dir / "doc-structure-standard.design.md").write_text(
                "# Normative Standard Overlay\n",
                encoding="utf-8",
            )

            (root / "Cargo.toml").write_text(
                '[workspace]\nmembers = ["crates/oasis7_node", "crates/oasis7_wasm_vm", "crates/split_child", "crates/ui_leaf"]\n',
                encoding="utf-8",
            )
            for cname, meta_toml, rs_body in [
                (
                    "oasis7_node",
                    "",
                    f"// Trace: {ID_PROD_1}\n// dark: #101 wired next slice\n#[allow(dead_code)]\npub fn pending_node() {{}}\n",
                ),
                ("oasis7_wasm_vm", "", "pub fn run_vm() {}\n"),
                (
                    "split_child",
                    '[package.metadata.ci]\nsplit_from = "oasis7_wasm_vm"\n',
                    "pub fn child() {}\n",
                ),
                (
                    "ui_leaf",
                    '[package.metadata.ci]\nslice_ring = "L3"\n',
                    "pub fn render() {}\n",
                ),
            ]:
                cdir = root / "crates" / cname / "src"
                cdir.mkdir(parents=True)
                (root / "crates" / cname / "Cargo.toml").write_text(
                    f'[package]\nname = "{cname}"\nversion = "0.1.0"\n{meta_toml}',
                    encoding="utf-8",
                )
                (cdir / "lib.rs").write_text(rs_body, encoding="utf-8")

            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "init clean repo"], cwd=root, check=True)

            # Untracked scratch files and target/ build artifacts must not pollute Git-tracked counts.
            (prod_dir / "untracked_scratch.prd.md").write_text(
                f"Trace ID: {ID_UNDECLARED}\n- 系统设计状态：未核实\n- 实现状态：非法值\n",
                encoding="utf-8",
            )
            target_dir = root / "crates/oasis7_node/target/debug"
            target_dir.mkdir(parents=True)
            (target_dir / "generated.rs").write_text(
                "// dark: #999\n#[allow(dead_code)]\nfn build_artifact() {}\n",
                encoding="utf-8",
            )

            issues_path = root / "issues.json"
            prs_path = root / "prs.json"
            issues_path.write_text(
                json.dumps(
                    [
                        {
                            "number": 101,
                            "title": "Wire node path",
                            "labels": [{"name": "type:task"}, {"name": "status:active"}],
                            "body": f"Trace refs: {ID_PROD_1}",
                        },
                        {
                            "number": 999,
                            "title": "PR entry returned by /issues REST endpoint must be ignored",
                            "pull_request": {"url": "https://api.github.com/repos/x/y/pulls/999"},
                            "labels": [],
                            "body": "",
                        },
                    ]
                ),
                encoding="utf-8",
            )
            prs_path.write_text(
                json.dumps(
                    [
                        {
                            "number": 201,
                            "title": "[Slice: Cutover] Wire node execution",
                            "isDraft": False,
                            "labels": [],
                            "body": f"- Slice-Type: Cutover\n- Trace-Refs: {ID_PROD_1}\n",
                        },
                        {
                            "number": 202,
                            "title": "[Slice: Dark] WIP draft slice",
                            "draft": True,
                            "labels": [],
                            "body": "- Slice-Type: Dark\n",
                        },
                        {
                            "number": 203,
                            "title": "[Slice: Chore] Update tooling",
                            "isDraft": False,
                            "labels": [],
                            "body": "- Slice-Type: Chore\n",
                        },
                    ]
                ),
                encoding="utf-8",
            )

            out_json = io.StringIO()
            with redirect_stdout(out_json):
                rc_json = three_tier.main(
                    [
                        "--repo-root",
                        str(root),
                        "--format",
                        "json",
                        "--github-issues-json",
                        str(issues_path),
                        "--github-prs-json",
                        str(prs_path),
                        "--strict",
                    ]
                )
            self.assertEqual(rc_json, 0)
            payload = json.loads(out_json.getvalue())
            self.assertTrue(payload["ok"], payload["blocking_findings"])
            self.assertEqual(payload["layer1_product"]["product_docs_count"], 2)
            self.assertEqual(payload["layer1_product"]["declared_product_trace_ids"], 2)
            self.assertEqual(
                payload["layer1_product"]["design_status_counts"],
                {"已覆盖": 1, "未核实": 1},
            )
            self.assertEqual(payload["layer1_product"]["design_root_locked_unverified"], 1)
            self.assertEqual(payload["layer1_product"]["design_other_unverified"], [])
            self.assertEqual(
                payload["layer1_product"]["impl_status_counts"],
                {"已实现待验证": 1, "部分实现": 1},
            )
            self.assertEqual(payload["layer2_design_and_trace"]["professional_design_docs_count"], 1)
            self.assertEqual(payload["layer2_design_and_trace"]["total_unique_declared_ids"], 3)
            self.assertEqual(payload["layer2_design_and_trace"]["product_to_layer2_covered_count"], 2)
            self.assertEqual(payload["layer2_design_and_trace"]["orphan_product_trace_ids"], [])
            self.assertEqual(
                payload["layer3_execution_and_code"]["ring_counts"],
                {"L0": 1, "L1": 2, "L3": 1},
            )
            self.assertEqual(payload["layer3_execution_and_code"]["unmapped_crates"], [])
            self.assertEqual(payload["layer3_execution_and_code"]["governed_dark_markers_count"], 1)
            self.assertEqual(payload["layer3_execution_and_code"]["governed_allow_dead_code_count"], 1)
            self.assertEqual(payload["layer3_execution_and_code"]["code_direct_trace_ids_count"], 1)

            gh = payload["layer3_execution_and_code"]["github_governance"]
            self.assertEqual(gh["open_issues_total"], 1)
            self.assertEqual(gh["open_issues_with_type_label"], 1)
            self.assertEqual(gh["open_business_prs_active_total"], 1)
            self.assertEqual(gh["open_business_prs_active_compliant"], 1)
            self.assertEqual(gh["open_business_prs_draft"], 1)
            self.assertEqual(gh["open_non_business_prs_total"], 1)
            self.assertEqual(gh["open_prs_undeclared_trace_ids"], [])

            out_text = io.StringIO()
            with redirect_stdout(out_text):
                rc_text = three_tier.main(["--repo-root", str(root), "--format", "text", "--strict"])
            self.assertEqual(rc_text, 0)
            self.assertIn("Three-Tier Development & Traceability Summary (OK)", out_text.getvalue())

    def test_detects_cross_tier_violations_and_cli_validation_errors(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _init_git_repo(root)
            _write_minimal_boundary_script(root)

            prod_dir = root / "doc/product/demo"
            prod_dir.mkdir(parents=True)
            (prod_dir / "topic.prd.md").write_text(
                "# Topic PRD\n\n"
                f"Trace ID: {ID_PROD_1}\n\n"
                "- 系统设计状态：未核实\n"
                "- 实现状态：非法状态值\n",
                encoding="utf-8",
            )
            design_dir = root / "doc/world-runtime"
            design_dir.mkdir(parents=True)
            (design_dir / "design.md").write_text(
                f"# Overview\n<!-- {ID_PROD_1} -->\n",
                encoding="utf-8",
            )
            devlog_dir = root / "doc/devlog"
            devlog_dir.mkdir(parents=True)
            (devlog_dir / "2026-12-20.md").write_text(
                f"# Devlog\n{ID_PROD_1}\n",
                encoding="utf-8",
            )

            (root / "Cargo.toml").write_text(
                '[workspace]\nmembers = ["crates/mystery_crate"]\n',
                encoding="utf-8",
            )
            cdir = root / "crates/mystery_crate/src"
            cdir.mkdir(parents=True)
            (root / "crates/mystery_crate/Cargo.toml").write_text(
                '[package]\nname = "mystery_crate"\nversion = "0.1.0"\n',
                encoding="utf-8",
            )
            (cdir / "lib.rs").write_text("#[allow(dead_code)]\nfn bare() {}\n", encoding="utf-8")
            (cdir / "orphan.rs").write_text("pub fn lost() {}\n", encoding="utf-8")

            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "init broken repo"], cwd=root, check=True)

            issues_path = root / "bad_issues.json"
            prs_path = root / "bad_prs.json"
            issues_path.write_text(
                json.dumps(
                    [
                        {
                            "number": 11,
                            "title": "Missing type and mutex conflict and undeclared trace",
                            "labels": ["status:active", "status:blocked"],
                            "body": f"Refs {ID_UNDECLARED}",
                        }
                    ]
                ),
                encoding="utf-8",
            )
            prs_path.write_text(
                json.dumps(
                    [
                        {
                            "number": 22,
                            "title": "[Slice: Dark] Only comment trace ID",
                            "isDraft": False,
                            "labels": [],
                            "body": f"- Slice-Type: Dark\n<!-- {ID_PROD_1} -->\n",
                        },
                        {
                            "number": 23,
                            "title": "[Slice: Chore] Cites undeclared trace ID",
                            "isDraft": False,
                            "labels": [],
                            "body": f"- Slice-Type: Chore\n- Trace-Refs: {ID_UNDECLARED}\n",
                        },
                        {
                            "number": 24,
                            "title": f"[Slice: Cutover] Title-only trace {ID_PROD_1} must still fail body check",
                            "isDraft": False,
                            "labels": [],
                            "body": "- Slice-Type: Cutover\n- Trace-Refs: N/A\n",
                        },
                    ]
                ),
                encoding="utf-8",
            )

            out_strict = io.StringIO()
            with redirect_stdout(out_strict):
                rc_strict = three_tier.main(
                    [
                        "--repo-root",
                        str(root),
                        "--format",
                        "json",
                        "--github-issues-json",
                        str(issues_path),
                        "--github-prs-json",
                        str(prs_path),
                        "--strict",
                    ]
                )
            self.assertEqual(rc_strict, 1)
            report = json.loads(out_strict.getvalue())
            self.assertFalse(report["ok"])
            expected_codes = {
                "invalid_product_status_values",
                "non_root_design_status_unverified",
                "orphan_product_trace_ids",
                "unmapped_ring_crates",
                "orphan_rust_files",
                "rust_hygiene_violations",
                "open_issues_missing_type_label",
                "open_issues_mutex_conflicts",
                "open_issues_undeclared_trace_ids",
                "open_business_prs_missing_trace",
                "open_prs_undeclared_trace_ids",
            }
            observed_codes = {item.split(" ", 1)[0] for item in report["blocking_findings"]}
            self.assertTrue(expected_codes.issubset(observed_codes), report["blocking_findings"])
            gh_bad = report["layer3_execution_and_code"]["github_governance"]
            self.assertEqual(gh_bad["open_business_prs_active_compliant"], 0)
            self.assertEqual(gh_bad["open_business_prs_missing_trace"], [22, 24])

            out_advisory = io.StringIO()
            with redirect_stdout(out_advisory):
                rc_advisory = three_tier.main(["--repo-root", str(root), "--format", "json"])
            self.assertEqual(rc_advisory, 0)

            for bad_args in (
                [
                    "--repo-root",
                    str(root),
                    "--github",
                    "nil-studio/oasis7",
                    "--github-issues-json",
                    str(issues_path),
                ],
                [
                    "--repo-root",
                    str(root),
                    "--github-issues-json",
                    str(issues_path),
                ],
                [
                    "--repo-root",
                    str(root),
                    "--check-github-hygiene-issues",
                ],
            ):
                err_buf = io.StringIO()
                with redirect_stderr(err_buf):
                    self.assertEqual(three_tier.main(bad_args), 2)

    def test_live_repository_offline_three_tier_report_is_healthy(self) -> None:
        report = three_tier.build_three_tier_report(REPO_ROOT)
        self.assertTrue(report["ok"], report["blocking_findings"])
        self.assertEqual(report["layer2_design_and_trace"]["deterministic_trace_errors_count"], 0)
        self.assertEqual(report["layer2_design_and_trace"]["orphan_product_trace_ids"], [])
        self.assertEqual(report["layer2_design_and_trace"]["orphan_professional_trace_ids"], [])
        self.assertEqual(report["layer2_design_and_trace"]["professional_to_layer2_coverage_pct"], 100.0)
        self.assertEqual(report["layer3_execution_and_code"]["unmapped_crates"], [])
        self.assertEqual(report["layer3_execution_and_code"]["rust_hygiene_violations_count"], 0)
        self.assertGreaterEqual(report["layer1_product"]["impl_status_cards_total"], 290)



    def test_signoff_candidates_tiers_and_offline_git_log_staleness(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _init_git_repo(root)
            _write_minimal_boundary_script(root)

            (root / "Cargo.toml").write_text(
                '[workspace]\nmembers = ["crates/oasis7_node"]\n',
                encoding="utf-8",
            )
            cdir = root / "crates/oasis7_node/src"
            cdir.mkdir(parents=True)
            (root / "crates/oasis7_node/Cargo.toml").write_text(
                '[package]\nname = "oasis7_node"\nversion = "0.1.0"\n',
                encoding="utf-8",
            )
            (cdir / "lib.rs").write_text("pub fn verified_entry() {}\n", encoding="utf-8")
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "baseline code"], cwd=root, check=True)
            base_sha = subprocess.check_output(
                ["git", "rev-parse", "HEAD"], cwd=root, text=True
            ).strip()

            id_p1 = ID_PROD_1
            id_p2 = ID_PROD_2
            id_eng = ID_PROF_1
            id_ver = "O7-REQ-44444444-5555-4666-8777-888888888888"

            prod_dir = root / "doc/product/demo"
            prod_dir.mkdir(parents=True)
            (prod_dir / "stage.prd.md").write_text(
                "# Product Topic\n\n"
                "### REQ-P1：客观浏览器回归项\n"
                f"Trace ID: {id_p1}\n"
                "- 系统设计状态：已覆盖\n"
                "- 实现状态：已实现待验证\n"
                "- 剩余范围：固定基线受控 CLI 与无障碍回归核对\n\n"
                "### REQ-P2：舞台理解项\n"
                f"Trace ID: {id_p2}\n"
                "- 系统设计状态：已覆盖\n"
                "- 实现状态：已实现待验证\n"
                "- 剩余范围：陌生访客理解观察与双主体正式独立试玩\n",
                encoding="utf-8",
            )

            eng_dir = root / "doc/engineering/workflow"
            eng_dir.mkdir(parents=True)
            (eng_dir / "gov.prd.md").write_text(
                "# Engineering Governance PRD\n\n"
                "### REQ-ENG-001：确定性工程门禁\n"
                f"Trace ID: {id_eng}\n"
                "- 系统设计状态：已覆盖\n"
                "- 实现状态：已实现待验证\n"
                f"- 核对日期与基线：`2026-12-21`；基线 `nil-studio/oasis7@{base_sha[:12]}`\n\n"
                "### REQ-ENG-002：已签收节点契约\n"
                f"Trace ID: {id_ver}\n"
                "- 系统设计状态：已覆盖\n"
                "- 实现状态：已验证\n"
                "- 实现与验证依据：[`crates/oasis7_node/src/lib.rs`](../../../crates/oasis7_node/src/lib.rs)\n"
                f"- 核对日期与基线：`2026-12-21`；基线 `nil-studio/oasis7@{base_sha}`；环境 Linux CI；验收 全通过\n",
                encoding="utf-8",
            )
            (eng_dir / "gov.design.md").write_text(
                "# Engineering Design\n"
                f"Trace refs: {id_p1}, {id_p2}, {id_eng}, {id_ver}\n\n"
                "| 条款 | Trace refs | 验证 |\n"
                "| --- | --- | --- |\n"
                f"| Node | {id_ver} | [lib](../../../crates/oasis7_node/src/lib.rs) |\n"
                "| Filter | | `cargo test -p oasis7_node nonexistent_symbol_xyz` |\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "add docs at baseline"], cwd=root, check=True)

            rep_fresh = three_tier.build_three_tier_report(root)
            self.assertTrue(rep_fresh["ok"], rep_fresh["blocking_findings"])
            vs = rep_fresh["verification_and_signoff"]
            self.assertEqual(
                vs["signoff_candidates_by_tier"],
                {"Tier-E": 1, "Tier-P1": 1, "Tier-P2": 1},
            )
            by_tier = {c["tier"]: c for c in vs["signoff_candidates"]}
            self.assertFalse(by_tier["Tier-E"]["requires_human_or_l4b_evidence"])
            self.assertFalse(by_tier["Tier-P1"]["requires_human_or_l4b_evidence"])
            self.assertTrue(by_tier["Tier-P2"]["requires_human_or_l4b_evidence"])
            self.assertEqual(vs["verified_cards_total"], 1)
            self.assertEqual(vs["verified_stale_cards_count"], 0)
            self.assertEqual(
                rep_fresh["layer2_design_and_trace"]["l2_to_l3_mapped_trace_ids_count"], 1
            )
            self.assertEqual(
                rep_fresh["layer2_design_and_trace"]["advisory_stale_doc_cargo_test_commands_count"],
                1,
            )

            # Evolve mapped code after baseline_sha: report flags verified_stale_cards non-blockingly.
            (cdir / "lib.rs").write_text("pub fn verified_entry() { let _x = 1; }\n", encoding="utf-8")
            subprocess.run(["git", "add", "crates/oasis7_node/src/lib.rs"], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "evolve node code"], cwd=root, check=True)

            out_txt = io.StringIO()
            with redirect_stdout(out_txt):
                rc = three_tier.main(
                    ["--repo-root", str(root), "--signoff-candidates", "--strict"]
                )
            self.assertEqual(rc, 0)
            rendered = out_txt.getvalue()
            self.assertIn("[Tier-P2] [human/L4B evidence required]", rendered)
            self.assertIn("[STALE:mapped_code_changed_since_baseline]", rendered)

            # Deleting the verified implementation file after baseline must still flag staleness.
            subprocess.run(["git", "rm", "-q", "crates/oasis7_node/src/lib.rs"], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "delete verified impl"], cwd=root, check=True)
            rep_del = three_tier.build_three_tier_report(root)
            vs_del = rep_del["verification_and_signoff"]
            self.assertEqual(vs_del["verified_stale_cards_count"], 1)
            self.assertEqual(
                vs_del["verified_stale_cards"][0]["staleness_reason"],
                "mapped_code_changed_since_baseline",
            )
            self.assertEqual(vs_del["verified_stale_cards"][0]["commits_since_baseline"], 2)


    def test_two_level_staleness_denoises_registries_ring_table_and_shared_tests(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _init_git_repo(root)
            _write_minimal_boundary_script(root)

            (root / "Cargo.toml").write_text(
                '[workspace]\nmembers = ["crates/oasis7_node"]\n',
                encoding="utf-8",
            )
            cdir = root / "crates/oasis7_node/src"
            cdir.mkdir(parents=True)
            (root / "crates/oasis7_node/Cargo.toml").write_text(
                '[package]\nname = "oasis7_node"\nversion = "0.1.0"\n',
                encoding="utf-8",
            )
            (cdir / "lib.rs").write_text("pub fn node_ok() {}\n", encoding="utf-8")

            scripts_dir = root / "scripts"
            tests_dir = scripts_dir / "tests"
            tests_dir.mkdir(parents=True, exist_ok=True)
            (scripts_dir / "engine.py").write_text("def plan():\n    return 1\n", encoding="utf-8")
            (scripts_dir / "ci-required-scope.json").write_text('{"crates": ["oasis7_node"]}\n', encoding="utf-8")
            (tests_dir / "engine.test.py").write_text("assert True\n", encoding="utf-8")
            (tests_dir / "sole_target.test.py").write_text("assert 1 == 1\n", encoding="utf-8")

            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "baseline commit"], cwd=root, check=True)
            base_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            id_boundary = ID_PROD_1
            id_engine = ID_PROD_2
            id_test_only = ID_PROF_1

            eng_dir = root / "doc/engineering/workflow"
            eng_dir.mkdir(parents=True)
            (eng_dir / "contracts.prd.md").write_text(
                "# Contracts PRD\n\n"
                "### REQ-BOUNDARY-001\n"
                f"Trace ID: {id_boundary}\n"
                "- 系统设计状态：已覆盖\n"
                "- 实现状态：已验证\n"
                "- 实现与验证依据：[`scripts/check-pr-boundaries.sh`](../../../scripts/check-pr-boundaries.sh)\n"
                f"- 核对日期与基线：`2026-12-22`；基线 `nil-studio/oasis7@{base_sha}`；环境 CI；验收 通过\n\n"
                "### REQ-ENGINE-001\n"
                f"Trace ID: {id_engine}\n"
                "- 系统设计状态：已覆盖\n"
                "- 实现状态：已验证\n"
                "- 实现与验证依据：[`scripts/engine.py`](../../../scripts/engine.py)、"
                "[`scripts/ci-required-scope.json`](../../../scripts/ci-required-scope.json)、"
                "[`scripts/tests/engine.test.py`](../../../scripts/tests/engine.test.py)\n"
                f"- 核对日期与基线：`2026-12-22`；基线 `nil-studio/oasis7@{base_sha}`；环境 CI；验收 通过\n\n"
                "### REQ-TEST-SOLE-001\n"
                f"Trace ID: {id_test_only}\n"
                "- 系统设计状态：已覆盖\n"
                "- 实现状态：已验证\n"
                "- 实现与验证依据：[`scripts/tests/sole_target.test.py`](../../../scripts/tests/sole_target.test.py)\n"
                f"- 核对日期与基线：`2026-12-22`；基线 `nil-studio/oasis7@{base_sha}`；环境 CI；验收 通过\n",
                encoding="utf-8",
            )
            (eng_dir / "contracts.design.md").write_text(
                f"# Design\nTrace refs: {id_boundary}, {id_engine}, {id_test_only}\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "add verified cards"], cwd=root, check=True)

            # 1) Pure ring-table crate registration + JSON registry + shared test edit + sole-test card edit
            (scripts_dir / "check-pr-boundaries.sh").write_text(
                "#!/usr/bin/env bash\n"
                "crate_to_ring_static() {\n"
                "  case \"$1\" in\n"
                "    oasis7_node|\\\n"
                "    oasis7_new_split|\\\n"
                "    oasis7_proto)\n"
                "      echo 0\n"
                "      ;;\n"
                "    oasis7_wasm_*) echo 1 ;;\n"
                "    *)\n"
                "      echo -1\n"
                "      ;;\n"
                "  esac\n"
                "}\n",
                encoding="utf-8",
            )
            (scripts_dir / "ci-required-scope.json").write_text(
                '{"crates": ["oasis7_node", "oasis7_new_split"]}\n', encoding="utf-8"
            )
            (tests_dir / "engine.test.py").write_text("assert True\nassert 2 == 2\n", encoding="utf-8")
            (tests_dir / "sole_target.test.py").write_text("assert 1 == 1\nassert 3 == 3\n", encoding="utf-8")
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "register split crate and tests"], cwd=root, check=True)

            rep1 = three_tier.build_three_tier_report(root)
            vs1 = rep1["verification_and_signoff"]
            self.assertEqual(vs1["verified_stale_cards_count"], 3)
            self.assertEqual(vs1["verified_low_signal_drift_cards_count"], 2)
            self.assertEqual(vs1["verified_high_signal_stale_cards_count"], 1)
            by_title1 = {c["card_title"]: c for c in vs1["verified_stale_cards"]}
            self.assertEqual(
                by_title1["REQ-BOUNDARY-001"]["staleness_signal"],
                "low_signal_registry_or_test_only",
            )
            self.assertEqual(
                by_title1["REQ-ENGINE-001"]["staleness_signal"],
                "low_signal_registry_or_test_only",
            )
            # Sole test-mapped card must NOT hide changes to its only mapped artifact.
            self.assertEqual(by_title1["REQ-TEST-SOLE-001"]["staleness_signal"], "high_signal")

            # 2) Modifying logic outside crate_to_ring_static() or engine.py escalates to high_signal.
            with (scripts_dir / "check-pr-boundaries.sh").open("a", encoding="utf-8") as fh:
                fh.write("MAX_EXTRA_GATE=1\n")
            (scripts_dir / "engine.py").write_text("def plan():\n    return 2\n", encoding="utf-8")
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "evolve gate and engine logic"], cwd=root, check=True)

            rep2 = three_tier.build_three_tier_report(root)
            vs2 = rep2["verification_and_signoff"]
            self.assertEqual(vs2["verified_high_signal_stale_cards_count"], 3)
            self.assertEqual(vs2["verified_low_signal_drift_cards_count"], 0)

    def test_tier_p2_detects_linked_ac_refinement_visitor_interview_without_false_spillover(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _init_git_repo(root)
            _write_minimal_boundary_script(root)
            (root / "Cargo.toml").write_text('[workspace]\nmembers = []\n', encoding="utf-8")

            prod_dir = root / "doc/product/site"
            prod_dir.mkdir(parents=True)
            (prod_dir / "showcase.prd.md").write_text(
                "# Showcase PRD\n\n"
                "| 非AC普通表 | 说明 |\n"
                "| --- | --- |\n"
                "| 003 | 即使普通表出现问“为什么”也不得污染 AC 映射 |\n\n"
                "### REQ-SHOW-002：步骤因果展示\n"
                f"Trace ID: {ID_PROD_1}\n"
                "- 范围与验收：验收 [AC-SHOW-002][r1]。\n"
                "- 系统设计状态：已覆盖\n"
                "- 实现状态：已实现待验证\n"
                "- 剩余范围：可公开真实运行材料的选择与来源核对\n\n"
                "### REQ-SHOW-003：静态日志与订阅\n"
                f"Trace ID: {ID_PROD_2}\n"
                "- 范围与验收：验收 [AC-SHOW-003][r2]。\n"
                "- 系统设计状态：已覆盖\n"
                "- 实现状态：已实现待验证\n"
                "- 剩余范围：可公开世界运行记录；不承诺更新频率\n\n"
                "## 5. 验收\n\n"
                "### AC-SHOW-002：展示不伪造事实\n"
                "给定四类材料，类型标识一致。\n\n"
                "### AC-SHOW-003：空内容与撤回一致\n"
                "给定空列表与撤回记录，顺序与日期一致。\n\n"
                "| 原 AC | 观察或反例 | 应得到的结果 |\n"
                "| --- | --- | --- |\n"
                "| 002 | 完整阅读四步后，问“哪里受阻、谁调整了什么？” | 用同一案例解释因果 |\n"
                "| 003 | 从文章进入并检查 RSS 与撤回页面 | 不生成假推荐 |\n\n"
                "[r1]: #ac-show-002\n"
                "[r2]: #ac-show-003\n",
                encoding="utf-8",
            )
            design_dir = root / "doc/site/pages"
            design_dir.mkdir(parents=True)
            (design_dir / "showcase.design.md").write_text(
                f"# Showcase Design\nTrace refs: {ID_PROD_1}, {ID_PROD_2}\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "init showcase prd"], cwd=root, check=True)

            rep = three_tier.build_three_tier_report(root)
            cands = {c["trace_id"]: c for c in rep["verification_and_signoff"]["signoff_candidates"]}
            self.assertEqual(cands[ID_PROD_1.upper()[:7] + ID_PROD_1[7:].lower()]["tier"], "Tier-P2")
            self.assertTrue(
                cands[ID_PROD_1.upper()[:7] + ID_PROD_1[7:].lower()]["requires_human_or_l4b_evidence"]
            )
            self.assertEqual(cands[ID_PROD_2.upper()[:7] + ID_PROD_2[7:].lower()]["tier"], "Tier-P1")
            self.assertFalse(
                cands[ID_PROD_2.upper()[:7] + ID_PROD_2[7:].lower()]["requires_human_or_l4b_evidence"]
            )

    def test_recent_merged_business_pr_unlogged_cards_and_title_slice_observability(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _init_git_repo(root)
            _write_minimal_boundary_script(root)
            (root / "Cargo.toml").write_text(
                '[workspace]\nmembers = ["crates/oasis7_node"]\n',
                encoding="utf-8",
            )
            cdir = root / "crates/oasis7_node/src"
            cdir.mkdir(parents=True)
            (root / "crates/oasis7_node/Cargo.toml").write_text(
                '[package]\nname = "oasis7_node"\nversion = "0.1.0"\n',
                encoding="utf-8",
            )
            (cdir / "lib.rs").write_text("pub fn v0() {}\n", encoding="utf-8")

            prod_dir = root / "doc/product/demo"
            prod_dir.mkdir(parents=True)
            # Root aggregator card references both IDs via Trace refs, while leaf PRD owns declarations.
            (prod_dir / "prd.md").write_text(
                "# Root PRD\n\n"
                "#### 功能状态卡：SC-1\n"
                f"Trace refs: {ID_PROD_1}; {ID_PROD_2}\n"
                "- 系统设计状态：未核实\n"
                "- 实现状态：部分实现\n",
                encoding="utf-8",
            )
            (prod_dir / "leaf.prd.md").write_text(
                "# Leaf PRD\n\n"
                "### REQ-LEAF-001\n"
                f"Trace ID: {ID_PROD_1}\n"
                "- 系统设计状态：已覆盖\n"
                "- 实现状态：部分实现\n"
                "- 实现与验证依据：早期实现 https://github.com/nil-studio/oasis7/pull/3010\n"
                "- 核对日期与基线：2026-10-15\n"
                "- 剩余范围：待跨平台闭环\n\n"
                "### REQ-LEAF-002\n"
                f"Trace ID: {ID_PROD_2}\n"
                "- 系统设计状态：已覆盖\n"
                "- 实现状态：部分实现\n"
                "- 实现与验证依据：早期实现\n"
                "- 核对日期与基线：2026-10-15\n"
                "- 剩余范围：待双驱动器闭环\n",
                encoding="utf-8",
            )
            design_dir = root / "doc/world-runtime"
            design_dir.mkdir(parents=True)
            (design_dir / "leaf.design.md").write_text(
                f"# Leaf Design\nTrace refs: {ID_PROD_1}, {ID_PROD_2}\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "initial docs"], cwd=root, check=True)

            # Merge business PR #301 (touching code for ID_PROD_1, card NOT updated)
            (cdir / "lib.rs").write_text("pub fn v1() {}\n", encoding="utf-8")
            subprocess.run(["git", "add", "crates/oasis7_node/src/lib.rs"], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "feat: cutover v1 (#301)"], cwd=root, check=True)
            sha_301 = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            # Merge business PR #302 (touching code for ID_PROD_2), followed by closeout Docs commit updating REQ-LEAF-002
            (cdir / "lib.rs").write_text("pub fn v2() {}\n", encoding="utf-8")
            subprocess.run(["git", "add", "crates/oasis7_node/src/lib.rs"], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "feat: adapter v2 (#302)"], cwd=root, check=True)
            sha_302 = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            (prod_dir / "leaf.prd.md").write_text(
                "# Leaf PRD\n\n"
                "### REQ-LEAF-001\n"
                f"Trace ID: {ID_PROD_1}\n"
                "- 系统设计状态：已覆盖\n"
                "- 实现状态：部分实现\n"
                "- 实现与验证依据：早期实现 https://github.com/nil-studio/oasis7/pull/3010\n"
                "- 核对日期与基线：2026-10-15\n"
                "- 剩余范围：待跨平台闭环\n\n"
                "### REQ-LEAF-002\n"
                f"Trace ID: {ID_PROD_2}\n"
                "- 系统设计状态：已覆盖\n"
                "- 实现状态：部分实现\n"
                "- 实现与验证依据：已增量接入 #302 子范围\n"
                f"- 核对日期与基线：2026-12-22；基线 `nil-studio/oasis7@{sha_302[:12]}`\n"
                "- 剩余范围：待双驱动器闭环\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "add", "doc/product/demo/leaf.prd.md"], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "docs: sync REQ-LEAF-002 after #302"], cwd=root, check=True)

            issues_path = root / "issues.json"
            open_prs_path = root / "open_prs.json"
            merged_prs_path = root / "merged_prs.json"
            issues_path.write_text("[]", encoding="utf-8")
            open_prs_path.write_text(
                json.dumps(
                    [
                        {
                            "number": 401,
                            "title": "feat(viewer): body-only adapter slice without title prefix",
                            "isDraft": False,
                            "user": {"login": "alice"},
                            "labels": [],
                            "body": f"- Slice-Type: Adapter\n- Trace-Refs: {ID_PROD_1}\n",
                        },
                        {
                            "number": 402,
                            "title": "chore(deps): bump serde from 1.0.200 to 1.0.201",
                            "isDraft": False,
                            "user": {"login": "dependabot[bot]"},
                            "labels": [{"name": "dependencies"}],
                            "body": "Bumps serde.",
                        },
                        {
                            "number": 403,
                            "title": "[Slice: Chore] Mismatched title vs body slice",
                            "isDraft": False,
                            "user": {"login": "bob"},
                            "labels": [],
                            "body": f"- Slice-Type: Cutover\n- Trace-Refs: {ID_PROD_2}\n",
                        },
                    ]
                ),
                encoding="utf-8",
            )
            merged_prs_path.write_text(
                json.dumps(
                    [
                        {
                            "number": 301,
                            "title": "[Slice: Cutover] Land v1",
                            "merged_at": "2026-12-22T01:00:00Z",
                            "merge_commit_sha": sha_301,
                            "base": {"ref": "main"},
                            "body": f"- Slice-Type: Cutover\n- Trace-Refs: {ID_PROD_1}\n",
                        },
                        {
                            "number": 302,
                            "title": "[Slice: Adapter] Land v2",
                            "merged_at": "2026-12-22T02:00:00Z",
                            "merge_commit_sha": sha_302,
                            "base": {"ref": "main"},
                            "body": f"- Slice-Type: Adapter\n- Trace-Refs: {ID_PROD_2}\n",
                        },
                    ]
                ),
                encoding="utf-8",
            )

            out_buf = io.StringIO()
            with redirect_stdout(out_buf):
                rc = three_tier.main(
                    [
                        "--repo-root",
                        str(root),
                        "--format",
                        "json",
                        "--github-issues-json",
                        str(issues_path),
                        "--github-prs-json",
                        str(open_prs_path),
                        "--github-merged-prs-json",
                        str(merged_prs_path),
                        "--strict",
                    ]
                )
            # Title missing/mismatch and unlogged cards are advisory observability (must not break --strict).
            self.assertEqual(rc, 0)
            rep = json.loads(out_buf.getvalue())
            self.assertTrue(rep["ok"], rep["blocking_findings"])

            gh = rep["layer3_execution_and_code"]["github_governance"]
            self.assertEqual(gh["open_prs_exempt_dependency_bot"], 1)
            self.assertEqual(gh["open_prs_missing_title_slice_tag"], [401])
            self.assertEqual(
                gh["open_prs_title_body_slice_mismatch"],
                [{"number": 403, "title_slice": "Chore", "body_slice": "Cutover"}],
            )

            vs = rep["verification_and_signoff"]
            self.assertEqual(vs["recent_merged_business_prs_audited"], 2)
            self.assertEqual(vs["recent_business_unlogged_cards_count"], 1)
            unlogged = vs["recent_business_unlogged_cards"][0]
            self.assertEqual(unlogged["card_title"], "REQ-LEAF-001")
            self.assertEqual(unlogged["path"], "doc/product/demo/leaf.prd.md")
            self.assertEqual([p["number"] for p in unlogged["unlogged_prs"]], [301])


    def test_strict_blocks_orphan_professional_trace_ids_until_referenced_in_layer2_design(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _init_git_repo(root)
            _write_minimal_boundary_script(root)
            (root / "Cargo.toml").write_text('[workspace]\nmembers = []\n', encoding="utf-8")

            id_prof_orphan = ID_PROF_1
            id_std_self = "O7-REQ-55555555-6666-4777-8888-999999999999"

            eng_dir = root / "doc/engineering/tooling"
            eng_dir.mkdir(parents=True)
            (eng_dir / "tool.prd.md").write_text(
                "# Tooling PRD\n\n"
                "### REQ-TOOL-001\n"
                f"Trace ID: {id_prof_orphan}\n\n"
                "#### AC-TOOL-001\n"
                f"Trace refs: {id_prof_orphan}\n",
                encoding="utf-8",
            )
            (eng_dir / "tool.design.md").write_text(
                f"# Tooling Design\n<!-- {id_prof_orphan} in HTML comment must not satisfy coverage -->\n",
                encoding="utf-8",
            )
            gov_dir = root / "doc/engineering/doc-governance"
            gov_dir.mkdir(parents=True)
            (gov_dir / "product-documentation-standard.design.md").write_text(
                f"# Doc Standard Design\nTrace ID: {id_std_self}\n",
                encoding="utf-8",
            )
            devlog_dir = root / "doc/devlog"
            devlog_dir.mkdir(parents=True)
            (devlog_dir / "2026-12-22.md").write_text(
                f"# Devlog\nTrace refs: {id_prof_orphan}\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "orphan prof prd"], cwd=root, check=True)

            out_fail = io.StringIO()
            with redirect_stdout(out_fail):
                rc_fail = three_tier.main(["--repo-root", str(root), "--format", "json", "--strict"])
            self.assertEqual(rc_fail, 1)
            rep_fail = json.loads(out_fail.getvalue())
            self.assertFalse(rep_fail["ok"])
            self.assertEqual(
                rep_fail["layer2_design_and_trace"]["orphan_professional_trace_ids"],
                [id_prof_orphan.lower()],
            )
            self.assertEqual(
                rep_fail["layer2_design_and_trace"]["professional_to_layer2_covered_count"],
                1,
            )
            self.assertIn(
                "orphan_professional_trace_ids (1)",
                rep_fail["blocking_findings"],
            )

            # Once formally referenced in a Layer-2 .design.md, --strict passes cleanly.
            (eng_dir / "tool.design.md").write_text(
                f"# Tooling Design\nTrace refs: {id_prof_orphan}\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "add", "doc/engineering/tooling/tool.design.md"], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "link prof design"], cwd=root, check=True)

            out_ok = io.StringIO()
            with redirect_stdout(out_ok):
                rc_ok = three_tier.main(["--repo-root", str(root), "--format", "json", "--strict"])
            self.assertEqual(rc_ok, 0)
            rep_ok = json.loads(out_ok.getvalue())
            self.assertTrue(rep_ok["ok"], rep_ok["blocking_findings"])
            self.assertEqual(rep_ok["layer2_design_and_trace"]["orphan_professional_trace_ids"], [])
            self.assertEqual(rep_ok["layer2_design_and_trace"]["professional_to_layer2_coverage_pct"], 100.0)


    def test_ci_tests_sh_pure_package_list_addition_is_low_signal_while_shell_logic_edit_is_high_signal(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _init_git_repo(root)
            _write_minimal_boundary_script(root)
            (root / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/oasis7_node"]\n', encoding="utf-8")
            cdir = root / "crates/oasis7_node/src"
            cdir.mkdir(parents=True)
            (root / "crates/oasis7_node/Cargo.toml").write_text(
                '[package]\nname = "oasis7_node"\nversion = "0.1.0"\n',
                encoding="utf-8",
            )
            (cdir / "lib.rs").write_text("pub fn node_ok() {}\n", encoding="utf-8")

            scripts_dir = root / "scripts"
            scripts_dir.mkdir(parents=True, exist_ok=True)
            ci_tests_path = scripts_dir / "ci-tests.sh"
            ci_tests_path.write_text(
                "#!/usr/bin/env bash\n"
                "set -euo pipefail\n\n"
                "run_oasis7_workspace_support_crate_tests() {\n"
                "  cargo test --workspace \\\n"
                "    -p oasis7_node \\\n"
                "    --lib\n"
                "}\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "seed ci-tests baseline"], cwd=root, check=True)
            base_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            eng_dir = root / "doc/engineering/workflow"
            eng_dir.mkdir(parents=True)
            (eng_dir / "ci.prd.md").write_text(
                "# CI PRD\n\n"
                "### REQ-CI-TESTS-001\n"
                f"Trace ID: {ID_PROD_1}\n"
                "- 系统设计状态：已覆盖\n"
                "- 实现状态：已验证\n"
                "- 实现与验证依据：[`scripts/ci-tests.sh`](../../../scripts/ci-tests.sh)\n"
                f"- 核对日期与基线：`2026-12-24`；基线 `nil-studio/oasis7@{base_sha}`；环境 CI；验收 通过\n",
                encoding="utf-8",
            )
            (eng_dir / "ci.design.md").write_text(
                f"# CI Design\nTrace refs: {ID_PROD_1}\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "add verified ci-tests card"], cwd=root, check=True)

            # 1) Pure support-crate package list addition inside run_oasis7_workspace_support_crate_tests() -> low_signal
            ci_tests_path.write_text(
                "#!/usr/bin/env bash\n"
                "set -euo pipefail\n\n"
                "run_oasis7_workspace_support_crate_tests() {\n"
                "  cargo test --workspace \\\n"
                "    -p oasis7_node \\\n"
                "    -p oasis7_split_helper \\\n"
                "    --lib\n"
                "}\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "add", "scripts/ci-tests.sh"], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "register split crate in ci-tests"], cwd=root, check=True)

            rep_low = three_tier.build_three_tier_report(root)
            vs_low = rep_low["verification_and_signoff"]
            self.assertEqual(vs_low["verified_stale_cards_count"], 1)
            self.assertEqual(vs_low["verified_low_signal_drift_cards_count"], 1)
            self.assertEqual(vs_low["verified_high_signal_stale_cards_count"], 0)
            self.assertEqual(
                vs_low["verified_stale_cards"][0]["staleness_signal"],
                "low_signal_registry_or_test_only",
            )

            # 2) Modifying shell logic in ci-tests.sh escalates to high_signal
            ci_tests_path.write_text(
                "#!/usr/bin/env bash\n"
                "set -euo pipefail\n\n"
                "run_oasis7_workspace_support_crate_tests() {\n"
                "  cargo test --workspace --locked \\\n"
                "    -p oasis7_node \\\n"
                "    -p oasis7_split_helper \\\n"
                "    --lib\n"
                "}\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "add", "scripts/ci-tests.sh"], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "change cargo flags in ci-tests"], cwd=root, check=True)

            rep_high = three_tier.build_three_tier_report(root)
            vs_high = rep_high["verification_and_signoff"]
            self.assertEqual(vs_high["verified_high_signal_stale_cards_count"], 1)
            self.assertEqual(vs_high["verified_low_signal_drift_cards_count"], 0)
            self.assertEqual(vs_high["verified_stale_cards"][0]["staleness_signal"], "high_signal")

    def test_active_code_epic_defers_unlogged_card_until_code_closeout_and_audits_open_pr_slice_drift(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _init_git_repo(root)
            _write_minimal_boundary_script(root)
            (root / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/oasis7_node"]\n', encoding="utf-8")
            cdir = root / "crates/oasis7_node/src"
            cdir.mkdir(parents=True)
            (root / "crates/oasis7_node/Cargo.toml").write_text(
                '[package]\nname = "oasis7_node"\nversion = "0.1.0"\n',
                encoding="utf-8",
            )
            (cdir / "lib.rs").write_text("pub fn wave0() {}\n", encoding="utf-8")

            prod_dir = root / "doc/product/demo"
            prod_dir.mkdir(parents=True)
            (prod_dir / "leaf.prd.md").write_text(
                "# Leaf PRD\n\n"
                "### REQ-EPIC-ACTIVE-001\n"
                f"Trace ID: {ID_PROD_1}\n"
                "- 系统设计状态：已覆盖\n"
                "- 实现状态：部分实现\n"
                "- 实现与验证依据：早期基础实现\n"
                "- 核对日期与基线：2026-12-20\n"
                "- 剩余范围：待 Wave 2 合入\n\n"
                "### REQ-EPIC-HANDOFF-002\n"
                f"Trace ID: {ID_PROD_2}\n"
                "- 系统设计状态：已覆盖\n"
                "- 实现状态：部分实现\n"
                "- 实现与验证依据：早期基础实现\n"
                "- 核对日期与基线：2026-12-20\n"
                "- 剩余范围：待真机试玩验收\n",
                encoding="utf-8",
            )
            design_dir = root / "doc/world-runtime"
            design_dir.mkdir(parents=True)
            (design_dir / "leaf.design.md").write_text(
                f"# Design\nTrace refs: {ID_PROD_1}, {ID_PROD_2}\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "init epic leaf docs"], cwd=root, check=True)

            # Merged business PR #501 under active code Epic #700
            (cdir / "lib.rs").write_text("pub fn wave1() {}\n", encoding="utf-8")
            subprocess.run(["git", "add", "crates/oasis7_node/src/lib.rs"], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "feat: dark slice wave 1 (#501)"], cwd=root, check=True)
            sha_501 = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            # Merged business PR #502 referencing playtest-only issue #701 (type:test -> must NOT defer card sync)
            (cdir / "lib.rs").write_text("pub fn wave2() {}\n", encoding="utf-8")
            subprocess.run(["git", "add", "crates/oasis7_node/src/lib.rs"], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "feat: cutover slice (#502)"], cwd=root, check=True)
            sha_502 = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            issues_path = root / "issues.json"
            open_prs_path = root / "open_prs.json"
            merged_prs_path = root / "merged_prs.json"
            issues_path.write_text(
                json.dumps(
                    [
                        {
                            "number": 700,
                            "state": "OPEN",
                            "title": "[Epic] Active multi-wave implementation",
                            "labels": [{"name": "type:code"}, {"name": "implementation:active"}],
                        },
                        {
                            "number": 701,
                            "state": "OPEN",
                            "title": "[Playtest] Code complete, awaiting L4B verification",
                            "labels": [{"name": "type:test"}],
                        },
                    ]
                ),
                encoding="utf-8",
            )
            open_prs_path.write_text(
                json.dumps(
                    [
                        {
                            "number": 601,
                            "title": "chore(ci): [Slice: Chore] missing body slice metadata",
                            "isDraft": False,
                            "user": {"login": "alice"},
                            "labels": [{"name": "pr-boundary-override"}],
                            "body": "## Summary\nMissing Slice-Type field in body.\n",
                        },
                        {
                            "number": 602,
                            "title": "[Slice: Bugfix] feat(viewer): smuggle feature under bugfix slice",
                            "isDraft": False,
                            "user": {"login": "bob"},
                            "labels": [],
                            "body": "- Slice-Type: Bugfix\n- Allowed-Crates: oasis7_viewer\n",
                        },
                    ]
                ),
                encoding="utf-8",
            )
            merged_prs_path.write_text(
                json.dumps(
                    [
                        {
                            "number": 501,
                            "title": "feat(node): [Slice: Dark] land wave 1 (#700)",
                            "merged_at": "2026-12-24T01:00:00Z",
                            "merge_commit_sha": sha_501,
                            "base": {"ref": "main"},
                            "body": f"- Slice-Type: Dark\n- Related-Issue: #700\n- Trace-Refs: {ID_PROD_1}\n",
                        },
                        {
                            "number": 502,
                            "title": "feat(node): [Slice: Cutover] land final cutover",
                            "merged_at": "2026-12-24T02:00:00Z",
                            "merge_commit_sha": sha_502,
                            "base": {"ref": "main"},
                            "body": f"- Slice-Type: Cutover\n- Refs #701\n- Trace-Refs: {ID_PROD_2}\n",
                        },
                    ]
                ),
                encoding="utf-8",
            )

            out_json = io.StringIO()
            with redirect_stdout(out_json):
                rc = three_tier.main(
                    [
                        "--repo-root",
                        str(root),
                        "--format",
                        "json",
                        "--github-issues-json",
                        str(issues_path),
                        "--github-prs-json",
                        str(open_prs_path),
                        "--github-merged-prs-json",
                        str(merged_prs_path),
                        "--strict",
                    ]
                )
            self.assertEqual(rc, 0)
            rep = json.loads(out_json.getvalue())
            gh = rep["layer3_execution_and_code"]["github_governance"]
            self.assertEqual(gh["open_prs_missing_body_slice_type"], [601])
            self.assertEqual(gh["open_prs_feat_on_bugfix_slice"], [602])

            vs = rep["verification_and_signoff"]
            self.assertEqual(vs["recent_business_in_progress_epic_cards_count"], 1)
            self.assertEqual(
                vs["recent_business_in_progress_epic_cards"][0]["card_title"],
                "REQ-EPIC-ACTIVE-001",
            )
            self.assertEqual(
                vs["recent_business_in_progress_epic_cards"][0]["unlogged_prs"][0]["active_epic_issues"],
                [700],
            )
            self.assertEqual(vs["recent_business_unlogged_cards_count"], 1)
            self.assertEqual(
                vs["recent_business_unlogged_cards"][0]["card_title"],
                "REQ-EPIC-HANDOFF-002",
            )

            out_txt = io.StringIO()
            with redirect_stdout(out_txt):
                rc_txt = three_tier.main(
                    [
                        "--repo-root",
                        str(root),
                        "--signoff-candidates",
                        "--github-issues-json",
                        str(issues_path),
                        "--github-prs-json",
                        str(open_prs_path),
                        "--github-merged-prs-json",
                        str(merged_prs_path),
                    ]
                )
            self.assertEqual(rc_txt, 0)
            rendered_txt = out_txt.getvalue()
            self.assertIn("missing-body-slice=1, feat-on-bugfix=1", rendered_txt)
            self.assertIn("unlogged-cards=1, in-progress-epic-cards=1", rendered_txt)
            self.assertIn("In-Progress Epic Business PR Cards (deferred until code closeout):", rendered_txt)
            self.assertIn("[IN_PROGRESS_EPIC:", rendered_txt)

            # Once Epic #700 closes, PR #501 immediately surfaces in recent_business_unlogged_cards.
            issues_path.write_text("[]", encoding="utf-8")
            out_closed = io.StringIO()
            with redirect_stdout(out_closed):
                three_tier.main(
                    [
                        "--repo-root",
                        str(root),
                        "--format",
                        "json",
                        "--github-issues-json",
                        str(issues_path),
                        "--github-prs-json",
                        str(open_prs_path),
                        "--github-merged-prs-json",
                        str(merged_prs_path),
                    ]
                )
            rep_closed = json.loads(out_closed.getvalue())
            vs_closed = rep_closed["verification_and_signoff"]
            self.assertEqual(vs_closed["recent_business_in_progress_epic_cards_count"], 0)
            self.assertEqual(vs_closed["recent_business_unlogged_cards_count"], 2)


if __name__ == "__main__":
    unittest.main()
