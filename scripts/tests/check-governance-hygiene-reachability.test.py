#!/usr/bin/env python3
"""Unit tests for scripts/check-governance-hygiene-reachability.py (#8193)."""

from __future__ import annotations

import importlib.util
import io
import json
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path


def _load_module():
    script = Path(__file__).resolve().parents[1] / "check-governance-hygiene-reachability.py"
    spec = importlib.util.spec_from_file_location("check_governance_hygiene_reachability", script)
    assert spec and spec.loader
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


reachability = _load_module()


class ReachabilityAndTransitionAuditTests(unittest.TestCase):
    def test_cargo_reachability_separates_prod_vs_dev_and_protects_wasm_sdk_proc_macro_build_rs(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "Cargo.toml").write_text(
                '[workspace]\nmembers = [\n'
                '  "crates/app_bin",\n'
                '  "crates/core_lib",\n'
                '  "crates/build_helper",\n'
                '  "crates/derive_macro",\n'
                '  "crates/ffi_bridge",\n'
                '  "crates/my_wasm_sdk",\n'
                '  "crates/dev_only_lib",\n'
                '  "crates/orphan_lib",\n'
                '  "crates/oasis7_dev_test_worker",\n'
                ']\n',
                encoding="utf-8",
            )

            def write_crate(rel: str, toml_body: str, extra_files: dict[str, str] | None = None) -> None:
                d = root / rel
                (d / "src").mkdir(parents=True, exist_ok=True)
                (d / "Cargo.toml").write_text(toml_body, encoding="utf-8")
                (d / "src/lib.rs").write_text("", encoding="utf-8")
                for f_rel, content in (extra_files or {}).items():
                    fp = d / f_rel
                    fp.parent.mkdir(parents=True, exist_ok=True)
                    fp.write_text(content, encoding="utf-8")

            write_crate(
                "crates/app_bin",
                '[package]\nname = "app_bin"\nversion = "0.1.0"\n'
                '[dependencies]\nserde = "1"\n'
                '[target.\'cfg(not(target_arch = "wasm32"))\'.dependencies]\n'
                'core_lib = { path = "../core_lib" }\n'
                '[build-dependencies]\nbuild_helper = { path = "../build_helper" }\n'
                '[dev-dependencies]\ndev_only_lib = { path = "../dev_only_lib" }\ntempfile = "3"\n',
                {"src/main.rs": "fn main() {}\n", "build.rs": "fn main() {}\n"},
            )
            write_crate(
                "crates/core_lib",
                '[package]\nname = "core_lib"\nversion = "0.1.0"\n'
                '[dependencies]\nderive_macro = { path = "../derive_macro" }\n',
            )
            write_crate("crates/build_helper", '[package]\nname = "build_helper"\nversion = "0.1.0"\n')
            write_crate(
                "crates/derive_macro",
                '[package]\nname = "derive_macro"\nversion = "0.1.0"\n[lib]\nproc-macro = true\n',
            )
            write_crate(
                "crates/ffi_bridge",
                '[package]\nname = "ffi_bridge"\nversion = "0.1.0"\n[lib]\ncrate-type = ["cdylib", "rlib"]\n',
            )
            write_crate("crates/my_wasm_sdk", '[package]\nname = "my_wasm_sdk"\nversion = "0.1.0"\n')
            write_crate("crates/dev_only_lib", '[package]\nname = "dev_only_lib"\nversion = "0.1.0"\n')
            write_crate("crates/orphan_lib", '[package]\nname = "orphan_lib"\nversion = "0.1.0"\n')
            write_crate(
                "crates/oasis7_dev_test_worker",
                '[package]\nname = "oasis7_dev_test_worker"\nversion = "0.1.0"\n[lib]\ncrate-type = ["cdylib"]\n',
            )

            # Standalone non-workspace WASM module consuming `my_wasm_sdk`
            wasm_mod = root / "crates/oasis7_builtin_wasm_modules/mod_alpha"
            (wasm_mod / "src").mkdir(parents=True)
            (wasm_mod / "Cargo.toml").write_text(
                '[package]\nname = "mod_alpha"\nversion = "0.1.0"\n'
                '[dependencies]\nmy_wasm_sdk = { path = "../../my_wasm_sdk" }\n',
                encoding="utf-8",
            )

            res = reachability.analyze_cargo_reachability(root)
            self.assertIn("app_bin", res["production_roots"])
            self.assertIn("ffi_bridge", res["production_roots"])
            self.assertEqual(res["test_only_roots"], ["oasis7_dev_test_worker"])
            self.assertEqual(res["protected_wasm_sdk_packages"], ["my_wasm_sdk"])
            self.assertIn("derive_macro", res["protected_special_targets"])
            self.assertIn("app_bin", res["protected_special_targets"])
            # Protected targets must NOT be misclassified as test-only or unreached
            for protected in ("core_lib", "build_helper", "derive_macro", "ffi_bridge", "my_wasm_sdk"):
                self.assertNotIn(protected, res["test_only_workspace_packages"])
                self.assertNotIn(protected, res["unreached_workspace_packages"])
            # Test-only and unreached crates ARE surfaced accurately
            self.assertEqual(
                res["test_only_workspace_packages"],
                ["dev_only_lib", "oasis7_dev_test_worker"],
            )
            self.assertEqual(res["unreached_workspace_packages"], ["orphan_lib"])
            self.assertEqual(res["dev_only_external_dependencies"], ["tempfile"])

    def test_cargo_metadata_json_ingest_and_malformed_input_error(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            meta_path = root / "meta.json"
            meta_path.write_text(
                json.dumps(
                    {
                        "workspace_members": ["pkg_bin#0.1.0", "pkg_unused#0.1.0"],
                        "packages": [
                            {
                                "id": "pkg_bin#0.1.0",
                                "name": "pkg_bin",
                                "manifest_path": str(root / "crates/pkg_bin/Cargo.toml"),
                                "targets": [{"kind": ["bin"]}],
                                "dependencies": [{"name": "tokio", "kind": None}, {"name": "insta", "kind": "dev"}],
                            },
                            {
                                "id": "pkg_unused#0.1.0",
                                "name": "pkg_unused",
                                "manifest_path": str(root / "crates/pkg_unused/Cargo.toml"),
                                "targets": [{"kind": ["lib"]}],
                                "dependencies": [],
                            },
                        ],
                    }
                ),
                encoding="utf-8",
            )
            res = reachability.analyze_cargo_reachability(root, cargo_metadata_json=meta_path)
            self.assertEqual(res["metadata_source"], "cargo_metadata_json")
            self.assertEqual(res["unreached_workspace_packages"], ["pkg_unused"])
            self.assertEqual(res["dev_only_external_dependencies"], ["insta"])

            bad_json = root / "bad.json"
            bad_json.write_text("{broken", encoding="utf-8")
            err_buf = io.StringIO()
            with redirect_stderr(err_buf):
                rc = reachability.main(["--repo-root", str(root), "--cargo-metadata-json", str(bad_json)])
            self.assertEqual(rc, 2)

            with redirect_stderr(err_buf):
                rc_missing = reachability.main(["--repo-root", str(root / "does_not_exist")])
            self.assertEqual(rc_missing, 2)

    def test_allow_dead_code_distinguishes_closed_vs_open_issues_and_conditional_cfg(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            src = root / "crates/demo/src"
            tests_dir = root / "crates/demo/tests"
            src.mkdir(parents=True)
            tests_dir.mkdir(parents=True)
            (src / "lib.rs").write_text(
                "// legacy: superseded by new pipeline (#6141)\n"
                "#[allow(dead_code)]\n"
                "fn old_install() {}\n\n"
                "// dark: #7863 staged adapter\n"
                "#[allow(dead_code)]\n"
                "pub fn staged_bridge() {}\n\n"
                "#[cfg_attr(not(feature = \"test_tier_full\"), allow(dead_code))]\n"
                "fn tier_full_helper() {}\n\n"
                "// Stub for --no-default-features (#7609)\n"
                "#[allow(dead_code)]\n"
                "fn no_default_stub() {}\n\n"
                "#[allow(dead_code)]\n"
                "fn untracked_helper() {}\n",
                encoding="utf-8",
            )
            (tests_dir / "integration.rs").write_text(
                "#[allow(dead_code)]\nfn test_fixture_helper() {}\n",
                encoding="utf-8",
            )
            audit = reachability.scan_allow_dead_code(
                root,
                closed_issues={"6141", "7609"},
                open_issues={"7863"},
            )
            self.assertEqual(audit["counts"]["transition_issue_closed"], 1)
            self.assertEqual(audit["transition_issue_closed"][0]["issues"], ["#6141"])
            self.assertEqual(audit["transition_issue_closed"][0]["item_visibility"], "private_or_field")
            self.assertEqual(audit["counts"]["transition_issue_open"], 1)
            self.assertEqual(audit["transition_issue_open"][0]["issues"], ["#7863"])
            self.assertEqual(audit["transition_issue_open"][0]["item_visibility"], "pub")
            self.assertEqual(audit["counts"]["protected_conditional_cfg"], 2)
            self.assertEqual(audit["counts"]["untracked_allow_dead_code"], 1)

    def test_orphan_script_detection_ignores_ci_scope_ownership_keys_and_honors_docs(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "scripts").mkdir(parents=True)
            (root / ".github/workflows").mkdir(parents=True)
            (root / "doc/engineering").mkdir(parents=True)
            (root / "doc/devlog").mkdir(parents=True)

            (root / "scripts/ci-active.sh").write_text("#!/usr/bin/env bash\n", encoding="utf-8")
            (root / "scripts/manual-report.sh").write_text("#!/usr/bin/env bash\n", encoding="utf-8")
            (root / "scripts/scope-executed.test.py").write_text("print('ok')\n", encoding="utf-8")
            (root / "scripts/stale-orphan.sh").write_text("#!/usr/bin/env bash\n", encoding="utf-8")

            (root / ".github/workflows/ci.yml").write_text(
                "run: ./scripts/ci-active.sh\n",
                encoding="utf-8",
            )
            (root / "doc/engineering/README.md").write_text(
                "Run `./scripts/manual-report.sh` for inventory.\n",
                encoding="utf-8",
            )
            # Historical devlog mention must NOT rescue a dead script
            (root / "doc/devlog/2026-01-01.md").write_text(
                "Old note mentioning scripts/stale-orphan.sh\n",
                encoding="utf-8",
            )
            # Scope mapping `path_groups` must NOT rescue an orphan, while executed test lists DO count
            (root / "scripts/ci-required-scope.json").write_text(
                json.dumps(
                    {
                        "path_groups": {
                            "scripts/stale-orphan.sh": ["baseline"],
                            "scripts/scope-executed.test.py": ["workflow_governance"],
                        },
                        "workflow_governance_tests": ["scripts/scope-executed.test.py"],
                    }
                ),
                encoding="utf-8",
            )

            audit = reachability.scan_orphan_scripts(root)
            orphans = [item["path"] for item in audit["zero_host_orphan_candidates"]]
            doc_only = [item["path"] for item in audit["manual_doc_only_entrypoints"]]
            self.assertEqual(orphans, ["scripts/stale-orphan.sh"])
            self.assertEqual(doc_only, ["scripts/manual-report.sh"])

    def test_optional_external_tools_gracefully_skip_when_missing_and_exclude_static_site(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "Cargo.toml").write_text('[workspace]\nmembers = []\n', encoding="utf-8")
            (root / "crates/oasis7_viewer").mkdir(parents=True)
            (root / "crates/oasis7_viewer/package.json").write_text('{"name":"viewer"}\n', encoding="utf-8")
            (root / "site").mkdir(parents=True)
            (root / "site/index.html").write_text("<html></html>\n", encoding="utf-8")

            opt = reachability.run_optional_tools(
                root,
                rustc_diff_package="demo_pkg",
                with_cargo_machete=True,
                with_viewer_knip=True,
                which_fn=lambda _name: None,
            )
            self.assertEqual(opt["rustc_target_diff"]["status"], "skipped")
            self.assertEqual(opt["cargo_machete"]["status"], "skipped")
            self.assertEqual(opt["viewer_knip"]["status"], "skipped")
            self.assertEqual(opt["viewer_knip"]["scope"], "crates/oasis7_viewer")
            self.assertEqual(opt["viewer_knip"]["excluded_static_dirs"], ["site/"])

            out_buf = io.StringIO()
            with redirect_stdout(out_buf):
                rc = reachability.main(
                    [
                        "--repo-root",
                        str(root),
                        "--with-cargo-machete",
                        "--with-viewer-knip",
                        "--format",
                        "json",
                    ]
                )
            self.assertEqual(rc, 0)
            parsed = json.loads(out_buf.getvalue())
            self.assertEqual(parsed["optional_tools"]["viewer_knip"]["status"], "skipped")
            summary = parsed["optional_tools_summary"]
            self.assertEqual(summary["executed_count"], 0)
            self.assertEqual(summary["skipped_count"], 2)
            self.assertEqual(summary["skipped"], ["cargo_machete", "viewer_knip"])
            self.assertEqual(
                summary["preflight_commands"]["cargo_machete"],
                "cargo machete --version",
            )
            self.assertEqual(
                summary["preflight_commands"]["viewer_knip"],
                "npx --no-install --prefix crates/oasis7_viewer knip --version",
            )

            text_buf = io.StringIO()
            with redirect_stdout(text_buf):
                rc_text = reachability.main(
                    [
                        "--repo-root",
                        str(root),
                        "--with-cargo-machete",
                        "--with-viewer-knip",
                        "--format",
                        "text",
                    ]
                )
            self.assertEqual(rc_text, 0)
            text_out = text_buf.getvalue()
            self.assertIn("Optional tools status  : executed=0, skipped=2, not_requested=1", text_out)
            self.assertIn("cargo machete --version", text_out)
            self.assertIn("npx --no-install --prefix crates/oasis7_viewer knip --version", text_out)

            mixed_summary = reachability.summarize_optional_tools(
                {
                    "rustc_target_diff": {"status": "not_requested"},
                    "cargo_machete": {"status": "completed"},
                    "viewer_knip": {
                        "status": "skipped",
                        "preflight_check_command": "npx --no-install --prefix crates/oasis7_viewer knip --version",
                    },
                }
            )
            self.assertEqual(mixed_summary["executed"], ["cargo_machete"])
            self.assertEqual(mixed_summary["skipped"], ["viewer_knip"])
            self.assertEqual(mixed_summary["executed_count"], 1)
            self.assertEqual(mixed_summary["skipped_count"], 1)
            self.assertEqual(mixed_summary["requested_count"], 2)


if __name__ == "__main__":
    unittest.main()
