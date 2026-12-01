#!/usr/bin/env python3
"""Pure in-memory unit tests (<0.5s, no git/cargo subprocesses) for scripts/ci_engine and launcher."""

from __future__ import annotations
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
if str(HERE) not in sys.path:
    sys.path.insert(0, str(HERE))

from ci_engine import (  # noqa: E402
    DarkSliceProofResult, assign_lpt_shards, classify_item_bodies, compute_artifact_partitions,
    compute_inline_partitions, compute_support_partitions, derive_ordinary_packages,
    derive_required_wasm_packages, derive_support_profiles, eval_cfg_expr, extract_source_inputs,
    index_rust_lexical_scopes, make_bracket_ancestor_lookup, prove_dark_slice_isolation,
    reconcile_cross_version_members, scan_rust_source_inputs, supports_universal_v2,
    tokenize_rust_source, validate_package_capabilities_against_workspace,
    validate_package_capabilities_static,
)


from ci_engine.rust_source_graph import (
    CrateModuleGraph, dark_integration_test_targets, prove_existing_dark_subtrees,
)


class RustSourceGraphTests(unittest.TestCase):
    def test_lexer_and_source_inputs(self):
        src = (
            '/* outer /* nested */ comment */\n'
            '#[path = "alt/sub.rs"] mod sub;\n'
            'mod normal;\n'
            'const RAW: &str = r#"mod fake; include!("nope")"#;\n'
            'const A: &str = include_str!("data.txt");\n'
            'include!(concat!(env!("OUT_DIR"), "/gen.rs"));\n'
            'include!(dynamic_macro!());\n'
            'struct S { a: u8 }\n'
            'fn f<\'a>(x: &\'a str) -> char { \'z\' }\n'
        )
        tokens, closing = tokenize_rust_source(src)
        self.assertTrue(closing)
        mods, includes, uncertain = extract_source_inputs(src)
        self.assertFalse(uncertain)
        self.assertEqual([(m["name"], m["path"], m["inline"]) for m in mods], [("sub", "alt/sub.rs", False), ("normal", None, False)])
        self.assertEqual([(c["macro"], c["kind"], c["path"]) for c in includes], [
            ("include_str", "literal", "data.txt"), ("include", "generated", "/gen.rs"), ("include", "unknown", None),
        ])
        bodies = classify_item_bodies(tokens, closing)
        self.assertEqual([(b["kind"], b["name"]) for b in bodies], [("type_body", "S"), ("body", "f")])

    def test_uncertain_paths_and_cfg_three_valued(self):
        _, _, uncertain_inline = extract_source_inputs('#[path = "x.rs"] mod inline_m { fn a() {} }')
        _, _, uncertain_cfg = extract_source_inputs('#[cfg_attr(unix, path = "u.rs")] mod u;')
        self.assertTrue(uncertain_inline)
        self.assertTrue(uncertain_cfg)
        toks, _ = tokenize_rust_source('all(feature = "alpha", not(target_arch = "wasm32"), test)')
        self.assertIs(eval_cfg_expr(toks, target_archs=frozenset({"x86_64"}), features=frozenset({"alpha"}), test=True), True)
        self.assertIs(eval_cfg_expr(toks, target_archs=frozenset({"wasm32"}), features=frozenset({"alpha"}), test=True), False)
        self.assertIs(eval_cfg_expr(toks, target_archs=frozenset(), features=frozenset({"alpha"}), test=True), None)

    def test_full_fidelity_scan_rust_source_inputs(self):
        src = '#[path = "mounted.rs"] mod m;\ne\u0301include_str!("skip.txt");\nstd::include!(concat!(env!("CARGO_MANIFEST_DIR"), "/frag.rs"));\nother::include_str!("raw.txt");\n'
        lits, calls, unc, opaque, data_lits = scan_rust_source_inputs(src, with_module_paths=True, with_module_safety=True)
        self.assertEqual((unc, opaque, "mounted.rs" in lits), (False, True, True))
        self.assertEqual([(c["kind"], c["path"]) for c in calls], [("manifest", "/frag.rs"), ("unknown", None)])
        self.assertEqual(data_lits, ("skip.txt", "CARGO_MANIFEST_DIR", "/frag.rs", "raw.txt"))
        with self.assertRaises(ValueError):
            scan_rust_source_inputs('const BAD: &str = "unterminated')

    def test_lexical_scope_indexing_and_cached_ancestors(self):
        src = 'mod inner { pub struct T; impl T { fn m() {} } pub fn free() { let x = 1; mac!(let y = 2;); } }\n'
        tokens, closing = scan_rust_source_inputs(src, return_tokens=True)
        cache = {}
        anc = make_bracket_ancestor_lookup(tokens, closing, cache)
        self.assertIs(make_bracket_ancestor_lookup(tokens, closing, cache), anc)
        lex = index_rust_lexical_scopes(tokens, closing, anc)
        owners = set(lex["item_owners"].values())
        self.assertIn(("fn", "inner::free", 0), owners)
        self.assertIn(("fn", "inner::m", 0), owners)
        self.assertEqual(len(lex["statement_context"]), 1)
        self.assertEqual(len(lex["stable_functions"]), 2)


class ShardSchedulerTests(unittest.TestCase):
    def test_inline_artifact_lpt_and_support_partitions(self):
        self.assertEqual(compute_inline_partitions(["pkg_b", "pkg_a"], frozenset({"pkg_a", "pkg_b"})), ("pkg_a", "pkg_b"))
        self.assertEqual(compute_inline_partitions(["pkg_a"], frozenset({"pkg_a", "pkg_b"})), ("all",))
        dedicated = frozenset({"pkg_a", "pkg_b", "pkg_c"})
        self.assertEqual(compute_inline_partitions(["pkg_b", "pkg_a"], dedicated), ("pkg_a", "pkg_b"))
        self.assertEqual(compute_inline_partitions(["pkg_c", "pkg_a", "pkg_b"], dedicated),
                         ("pkg_a", "pkg_b", "pkg_c"))
        self.assertEqual(compute_inline_partitions(["pkg_a", "pkg_b", "pkg_d"], dedicated), ("all",))
        self.assertTrue(supports_universal_v2({"pkg_anchor"}, anchor_packages={"pkg_anchor"}, harnesses=()))
        self.assertEqual(
            compute_artifact_partitions(["pkg_a"], compact_excluded_packages=frozenset(), dynamic_enabled=True, strip_controls=True),
            ("native-0", "native-1"),
        )
        self.assertEqual(
            compute_artifact_partitions(["pkg_heavy", "pkg_a"], compact_excluded_packages=frozenset({"pkg_heavy"}),
                                        dynamic_enabled=True, strip_controls=True),
            ("native-0", "native-1", "native-2", "native-3"),
        )
        self.assertEqual(assign_lpt_shards({"a": 10, "b": 6, "c": 5, "d": 4}, 2), [["a", "d"], ["b", "c"]])
        sp = compute_support_partitions(["p_b", "p_a"], {
            "p_a": {"partition": "custody", "requires_host_runner": True},
            "p_b": {"partition": "other", "requires_host_runner": False},
        })
        self.assertEqual(sp, {"partitions": {"custody": ["p_a"], "other": ["p_b"]}, "host_profiles": ["p_a"], "image_profiles": ["p_b"]})


class CapabilitySchemaTests(unittest.TestCase):
    def _sample(self):
        return {
            "alpha_pkg": {
                "ordinary_package": True, "inline_dedicated_partition": True,
                "full_tier_requires_host_docker": True, "host_docker_wasm_fixtures": ["builtin_test_modules"],
                "support_profile": {"profile_id": "alpha_pkg", "partition": "other", "requires_host_runner": True,
                                    "extra_features": [], "wasm_compile_feature_sets": []},
                "platform_cfg_assumptions": {"assumed_target_archs": ["x86_64"], "known_target_features": ["feat_a"]},
            },
            "beta_pkg": {"ordinary_package": False, "required_wasm_build": True,
                         "support_profile": {"profile_id": "beta_pkg", "partition": "custody", "requires_host_runner": False,
                                             "extra_features": ["f1"], "wasm_compile_feature_sets": [["f1"]]}},
        }

    def test_valid_dual_domain_and_projections(self):
        caps = self._sample()
        validate_package_capabilities_against_workspace(caps, {"alpha_pkg", "beta_pkg"}, package_features={"alpha_pkg": {"feat_a"}})
        self.assertEqual(derive_ordinary_packages(caps), ("alpha_pkg",))
        self.assertEqual(derive_required_wasm_packages(caps), ("beta_pkg",))
        self.assertEqual(sorted(derive_support_profiles(caps)), ["alpha_pkg", "beta_pkg"])
        self.assertEqual(reconcile_cross_version_members(caps, {"alpha_pkg", "gamma_pkg"}),
                         {"added": ("gamma_pkg",), "removed": ("beta_pkg",), "kept": ("alpha_pkg",)})

    def test_rejects_order_physical_and_orphan_violations(self):
        with self.assertRaises(ValueError):
            validate_package_capabilities_static({"z_pkg": {"ordinary_package": True}, "a_pkg": {"ordinary_package": True}})
        with self.assertRaises(ValueError):
            validate_package_capabilities_static({"a_pkg": {"ordinary_package": False, "inline_dedicated_partition": True}})
        with self.assertRaises(ValueError):
            validate_package_capabilities_static({"a_pkg": {"ordinary_package": True, "host_docker_wasm_fixtures": ["builtin_test_modules"]}})
        with self.assertRaises(ValueError):
            validate_package_capabilities_static({"a_pkg": {"ordinary_package": False}})
        with self.assertRaises(ValueError):
            validate_package_capabilities_static({
                "a_pkg": {"ordinary_package": False, "support_profile": {
                    "profile_id": "other_id", "partition": "other", "requires_host_runner": False,
                    "extra_features": [], "wasm_compile_feature_sets": []}},
            })
        with self.assertRaises(ValueError):
            validate_package_capabilities_static({
                "a_pkg": {"ordinary_package": True, "group_library_proof": {"group": "g1"}},
                "b_pkg": {"ordinary_package": True, "group_library_proof": {"group": "g1"}},
            }, known_groups={"g1"}, package_groups={"a_pkg": ["g1"], "b_pkg": ["g1"]})
        with self.assertRaises(ValueError):
            validate_package_capabilities_against_workspace(self._sample(), {"alpha_pkg"})
        validate_package_capabilities_static({"a_pkg": {"ordinary_package": True, "no_default_features_production_check": True}})
        with self.assertRaises(ValueError):
            validate_package_capabilities_static({"a_pkg": {"ordinary_package": True, "no_default_features_production_check": "yes"}})


class AuthorityLauncherTests(unittest.TestCase):
    def test_launcher_isolates_cwd_allows_sibling_and_rejects_symlink(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            auth, cwd = root / "auth", root / "cwd"
            auth.mkdir()
            cwd.mkdir()
            (auth / "run-ci-authority-python.py").write_bytes((HERE / "run-ci-authority-python.py").read_bytes())
            (auth / "helper_mod.py").write_text('TAG = "trusted-sibling"\n', encoding="utf-8")
            (cwd / "helper_mod.py").write_text('TAG = "untrusted-cwd"\n', encoding="utf-8")
            (auth / "entry.py").write_text("import helper_mod; print(helper_mod.TAG)\n", encoding="utf-8")
            env = {k: v for k, v in os.environ.items() if k != "PYTHONPATH"}
            ok = subprocess.run([sys.executable, "-P", str(auth / "run-ci-authority-python.py"), str(auth / "entry.py")],
                                cwd=cwd, env=env, text=True, capture_output=True)
            self.assertEqual(ok.returncode, 0, ok.stderr)
            self.assertEqual(ok.stdout.strip(), "trusted-sibling")
            (auth / "evil_link.py").symlink_to(cwd / "helper_mod.py")
            bad = subprocess.run([sys.executable, "-P", str(auth / "run-ci-authority-python.py"), str(auth / "entry.py")],
                                 cwd=cwd, env=env, text=True, capture_output=True)
            self.assertNotEqual(bad.returncode, 0)


class ExecutorContractAndAstRatchetTests(unittest.TestCase):
    def _load_mod(self, name: str, filename: str):
        import importlib.util
        spec = importlib.util.spec_from_file_location(name, HERE / filename)
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        return mod

    def test_artifacts_consumes_materialized_contract_and_capabilities(self):
        import json
        art = self._load_mod("_art_test", "ci-test-artifacts.py")
        with tempfile.TemporaryDirectory() as tmp:
            cfg_path = Path(tmp) / "scope.json"
            cfg_path.write_text(json.dumps({
                "package_capabilities": {
                    "pkg_a": {"ordinary_package": True},
                    "pkg_b": {"ordinary_package": False},
                },
            }), encoding="utf-8")
            self.assertEqual(art.load_oasis7_required_packages(cfg_path), ["pkg_a"])
            cfg_path.write_text(json.dumps({
                "package_capabilities": {"pkg_a": {"ordinary_package": True}},
                "oasis7_required_packages": ["pkg_other"],
            }), encoding="utf-8")
            with self.assertRaises(ValueError):
                art.load_oasis7_required_packages(cfg_path)
        contract_plan = {
            "ordinary_execution_contract": {
                "version": 1, "mode": "artifact-v2", "supports_universal_v2": True,
                "candidate_container_eligible": True, "artifact_partitions": ["native-0", "native-1"],
                "partitions": ["all"], "logical_harness_aliases": {"oasis7_synth": "synth-lib-tests"},
                "required_wasm_packages": [], "required_host_docker_wasm_fixtures": [],
                "deferred_cases": {}, "delegated_clippy": [],
            },
        }
        self.assertEqual(
            art.artifact_logical_name("required", "oasis7_synth", {"name": "oasis7_synth", "kind": ["lib"]}, True, plan=contract_plan),
            "synth-lib-tests",
        )
        manifest = {
            "selection": {"suite": "ordinary"},
            "execution_plan": contract_plan,
            "binaries": {
                "rt": {"package": "oasis7_runtime", "test": True, "target_kind": ["lib"], "features": ["wasmtime", "test_tier_full"]},
                "ch": {"package": "oasis7_chain_runtime", "test": True, "target_kind": ["lib"], "features": ["test_tier_full"]},
            },
        }
        self.assertFalse(art.BuiltinTestArtifact.required(manifest))
        self.assertFalse(art.preview_provider_required(manifest))
        with_fx = {
            **manifest,
            "execution_plan": {
                "ordinary_execution_contract": {
                    **contract_plan["ordinary_execution_contract"],
                    "candidate_container_eligible": False,
                    "required_host_docker_wasm_fixtures": ["builtin_test_modules", "provider_preview_wasm"],
                },
            },
        }
        self.assertTrue(art.BuiltinTestArtifact.required(with_fx))
        self.assertTrue(art.preview_provider_required(with_fx))
        for bad_override in (
            {"logical_harness_aliases": {"oasis7_synth": "../manifest.json"}},
            {"logical_harness_aliases": ["not-a-dict"]},
            {"logical_harness_aliases": {"a": "dup", "b": "dup"}},
            {"candidate_container_eligible": False, "required_host_docker_wasm_fixtures": ["unknown_fixture"]},
        ):
            bad_plan = {"ordinary_execution_contract": {**contract_plan["ordinary_execution_contract"], **bad_override}}
            with self.subTest(bad_override=bad_override), self.assertRaises(ValueError):
                art.resolve_ordinary_execution_contract(bad_plan)
        # Verify real planner scope=full pr-fast contract (candidate_container_eligible=True + fixtures list) validates cleanly.
        full_pr_fast = {
            "fast_plan_version": 1, "execution_profile": "pr-fast", "scope": "full",
            "groups": ["baseline", "rust_baseline", "oasis7_required"], "test_policy_changed": False,
            "oasis7_required_packages": ["oasis7_chain_runtime", "oasis7_runtime"],
            "oasis7_required_wasm_packages": [],
            "ordinary_artifact_partition_version": 2, "ordinary_artifact_delivery_version": 2,
            "ordinary_controls_in_rust_baseline_version": 1, "ordinary_clippy_group": "rust_baseline",
            "ordinary_wasm_group": "rust_baseline",
            "ordinary_partitions": ["native-0", "native-1", "native-2", "native-3"],
            "ordinary_execution_contract": {
                "version": 1, "mode": "artifact-v2", "supports_universal_v2": False,
                "candidate_container_eligible": True,
                "artifact_partitions": ["native-0", "native-1", "native-2", "native-3"],
                "partitions": ["native-0", "native-1", "native-2", "native-3"],
                "logical_harness_aliases": {"oasis7_chain_runtime": "runtime-tests"},
                "required_wasm_packages": [],
                "required_host_docker_wasm_fixtures": ["builtin_test_modules", "provider_preview_wasm"],
                "deferred_cases": {}, "delegated_clippy": [],
            },
        }
        self.assertIsNotNone(art.fast_plan(full_pr_fast))

    def test_real_ordinary_cli_consumes_trusted_partitions_not_local_budget(self):
        import copy
        import json
        from unittest.mock import patch
        planner = self._load_mod("_planner_budget", "plan-rust-required-scope.py")
        art = self._load_mod("_art_budget", "ci-test-artifacts.py")
        cfg = json.loads((HERE / "ci-required-scope.json").read_text())
        costs = copy.deepcopy(cfg["ordinary_harness_costs"])
        costs["harnesses"] = [dict(package="oasis7_chain_runtime", target_kind="test",
                                   target_name="fixture", variant="required", mode="batch",
                                   selector="", elapsed_ms=20000)]
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            subprocess.run(["git", "init", "-q", str(root)], check=True)
            subprocess.run(["git", "-C", str(root), "-c", "user.name=fixture", "-c",
                            "user.email=fixture@example.invalid", "commit", "--allow-empty", "-qm", "base"], check=True)
            sha = subprocess.check_output(["git", "-C", str(root), "rev-parse", "HEAD"], text=True).strip()
            path = root / "selection.json"
            def invoke(plan, phase, partition=None):
                args = [sys.executable, str(HERE / "ci-test-artifacts.py"), "required-args",
                        "--repo-root", str(root), "--phase", phase]
                if plan is not None:
                    path.write_text(json.dumps(plan))
                    args += ["--plan", str(path)]
                if partition is not None:
                    args += ["--ordinary-partition", partition]
                return subprocess.run(args, cwd=root, text=True, capture_output=True,
                                      env=dict(os.environ, SOURCE_SHA=sha))
            original = dict(fast_plan_version=1, execution_profile="pr-fast", scope="targeted",
                            groups=["baseline", "rust_baseline", "oasis7_required"], test_policy_changed=False,
                            source_sha=sha, tested_sha=sha, policy_sha=sha,
                            oasis7_required_packages=["oasis7_chain_runtime"], oasis7_required_wasm_packages=[],
                            ordinary_artifact_partition_version=2, ordinary_artifact_delivery_version=2,
                            ordinary_dynamic_partition_version=1, ordinary_harness_costs=costs,
                            ordinary_controls_in_rust_baseline_version=1, ordinary_clippy_group="rust_baseline",
                            ordinary_wasm_group="rust_baseline")
            for budget, count in ((60000, 2), (10000, 4)):
                with self.subTest(budget=budget), patch.object(planner, "COMPACT_ORDINARY_NON_RUNTIME_BUDGET_MS", budget):
                    plan = copy.deepcopy(original)
                    plan["ordinary_partitions"] = [p for p in planner.targeted_ordinary_artifact_partitions(plan, cfg)
                                                   if p != "controls"]
                    self.assertEqual(plan["ordinary_partitions"], [f"native-{i}" for i in range(count)])
                    planner.materialize_execution_contracts(cfg, plan)
                    for partition in plan["ordinary_partitions"]:
                        result = invoke(plan, "partition", partition)
                        self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertEqual(invoke(plan, "wasm-group").stdout.strip(), "rust_baseline")
                    without_projection = copy.deepcopy(plan)
                    del without_projection["ordinary_partitions"]
                    self.assertEqual(art.ordinary_partitions(without_projection), [f"native-{i}" for i in range(count)])
                    self.assertEqual(invoke(without_projection, "partition", "native-0").returncode, 0)
                    # Exercise the actual shard consumer under both trusted budgets,
                    # including a contract without its legacy partition projection.
                    cases = [f"case_{i}" for i in range(12)]
                    binaries = {
                        "runtime-tests": dict(package="oasis7_chain_runtime", target="oasis7_chain_runtime",
                            target_kind=["lib"], variant="required", ordinary=True, test=True,
                            tests=cases + ["ignored"], ignored_tests=["ignored"]),
                        "integration": dict(package="oasis7_chain_runtime", target="fixture",
                            target_kind=["test"], variant="required", ordinary=True, test=True,
                            tests=["alpha", "beta"], ignored_tests=[]),
                    }
                    manifest = dict(scope="ordinary", execution_plan=without_projection, binaries=binaries)
                    actual = []
                    for partition in art.ordinary_partitions(without_projection):
                        entries = art.ordinary_artifact_entries(manifest, without_projection, partition)
                        self.assertTrue(entries)
                        for entry in entries:
                            binary = binaries[entry["binary"]]
                            self.assertTrue(entry["batch"])
                            names = set(binary["tests"]) - set(binary["ignored_tests"])
                            names -= set(entry.get("skip", ())) | set(entry.get("skip_exact", ()))
                            actual.extend((entry["binary"], name) for name in names)
                    expected = [("runtime-tests", name) for name in cases]
                    expected += [("integration", name) for name in ("alpha", "beta")]
                    self.assertCountEqual(actual, expected)
                    self.assertEqual(len(actual), len(set(actual)))
                    for mode in ("missing", "unknown", "conflict", "incomplete"):
                        invalid = copy.deepcopy(plan)
                        if mode == "missing":
                            del invalid["ordinary_execution_contract"]
                        elif mode == "unknown":
                            invalid["ordinary_execution_contract"]["version"] = 99
                        elif mode == "conflict":
                            invalid["ordinary_partitions"] = ["native-0"]
                        else:
                            invalid["ordinary_partitions"] = ["native-0"]
                            invalid["ordinary_execution_contract"]["partitions"] = ["native-0"]
                            invalid["ordinary_execution_contract"]["artifact_partitions"] = ["native-0"]
                        self.assertNotEqual(invoke(invalid, "partition", "native-0").returncode, 0, mode)
                        self.assertNotEqual(invoke(invalid, "wasm-group").returncode, 0, mode)
            self.assertEqual(invoke(None, "wasm-group").stdout.strip(), "oasis7_required")

    def test_inline_partitions_accept_added_trusted_capability_without_candidate_registry(self):
        import copy
        import json
        planner = self._load_mod("_planner_extended", "plan-rust-required-scope.py")
        art = self._load_mod("_art_extended", "ci-test-artifacts.py")
        cfg = json.loads((HERE / "ci-required-scope.json").read_text())
        original = copy.deepcopy(cfg)
        cfg["package_capabilities"]["oasis7_chain_runtime"]["inline_dedicated_partition"] = True
        planner.validate_config(cfg)
        pair = ["oasis7_runtime", "oasis7_world_state"]
        for packages, partitions in (
                (pair[:1], ["all"]),
                (pair, pair),
                (["oasis7_chain_runtime", *pair], ["oasis7_chain_runtime", *pair]),
                (["oasis7_viewer_codec", *pair], ["all"])):
            with self.subTest(packages=packages):
                targets = [dict(package=p, target_kind="lib", target_name=p,
                                default_features=False, features=["test_tier_required"], cases=["case"])
                           for p in packages]
                plan = dict(scope="targeted", execution_profile="pr-fast", fast_plan_version=1,
                            groups=["baseline", "rust_baseline", "oasis7_required"], test_policy_changed=False,
                            fast_test_inventory_version=1, fast_execution_version=1,
                            ordinary_execution="inline", ordinary_partition_version=1,
                            ordinary_clippy_group="rust_baseline", rust_baseline_checks=[],
                            ordinary_partitions=partitions, ordinary_fast_targets=targets,
                            oasis7_required_packages=packages, oasis7_required_wasm_packages=[],
                            workspace_support_profiles=[])
                planner.materialize_execution_contracts(cfg, plan)
                self.assertEqual(plan["ordinary_execution_contract"]["partitions"], partitions)
                # The executor still has the original on-disk capability registry.
                self.assertEqual(art.ordinary_partitions(plan), partitions)
                selected = [target for owner in partitions
                            for target in art.ordinary_partition_targets(plan, owner)]
                self.assertCountEqual([t["package"] for t in selected], packages)
                if packages == pair:
                    old = planner.materialize_execution_contracts(original, copy.deepcopy(plan))
                    self.assertEqual(old["ordinary_execution_contract"]["partitions"], partitions)

    def test_ci_tests_consumes_support_contract_partitions_and_complete_features(self):
        import json
        import shutil
        driver = (HERE / "ci-tests.sh").read_text(encoding="utf-8")
        marker = '  run_group "$group"\n'
        stubbed = driver.replace(marker, '  run_cargo() { printf "cargo %s\\n" "$*"; }\n  run_cargo_clippy() { :; }\n' + marker)
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            scripts = root / "scripts"
            scripts.mkdir()
            for fname in ("ci-test-artifacts.py", "ci-required-scope.json", "find-python-with-module.sh", "viewer-dependency-preflight.sh"):
                shutil.copyfile(HERE / fname, scripts / fname)
            (scripts / "ci-tests.sh").write_text(stubbed, encoding="utf-8")
            (root / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/*"]\n', encoding="utf-8")
            for pkg in ("oasis7_custody_core", "oasis7_proto"):
                pdir = root / "crates" / pkg
                pdir.mkdir(parents=True)
                (pdir / "Cargo.toml").write_text(
                    f'[package]\nname = "{pkg}"\nversion = "0.1.0"\n[features]\ntest_tier_required = []\nextra_policy_feat = []\n',
                    encoding="utf-8",
                )
            plan = {
                "groups": ["workspace_support"], "scope": "targeted", "execution_profile": "pr-fast",
                "fast_plan_version": 1,
                "test_policy_changed": True, "workspace_support_profile_version": 1,
                "workspace_support_profiles": ["oasis7_custody_core", "oasis7_proto"],
                "workspace_support_partition_version": 1, "workspace_support_partitions": ["custody", "other"],
                "workspace_support_execution_contract": {
                    "version": 1,
                    "selected_profiles": ["oasis7_custody_core", "oasis7_proto"],
                    "partitions": {"custody": ["oasis7_custody_core"], "other": ["oasis7_proto"]},
                    "host_profiles": [], "image_profiles": ["oasis7_custody_core", "oasis7_proto"],
                    "expanded_targets_by_profile": {},
                    "complete_features_by_profile": {"oasis7_proto": ["extra_policy_feat"]},
                    "wasm_compile_checks": {},
                },
            }
            pf = root / "support.json"
            pf.write_text(json.dumps(plan), encoding="utf-8")
            custody_res = subprocess.run(
                ["bash", str(scripts / "ci-tests.sh"), "required", "--group", "workspace_support",
                 "--support-plan-file", str(pf), "--support-partition", "custody", "--support-execution", "all"],
                cwd=root, text=True, capture_output=True,
            )
            self.assertEqual(custody_res.returncode, 0, custody_res.stderr)
            self.assertIn("+ support profile: oasis7_custody_core", custody_res.stdout)
            self.assertNotIn("+ support profile: oasis7_proto", custody_res.stdout)
            other_res = subprocess.run(
                ["bash", str(scripts / "ci-tests.sh"), "required", "--group", "workspace_support",
                 "--support-plan-file", str(pf), "--support-partition", "other", "--support-execution", "image"],
                cwd=root, text=True, capture_output=True,
            )
            self.assertEqual(other_res.returncode, 0, other_res.stderr)
            self.assertIn("+ support profile: oasis7_proto", other_res.stdout)
            self.assertIn("oasis7_proto/extra_policy_feat", other_res.stdout)
            self.assertNotIn("+ support profile: oasis7_custody_core", other_res.stdout)
            for tampered in (
                {**plan, "workspace_support_partitions": ["other"]},
                {**plan, "workspace_support_execution_contract": {
                    **plan["workspace_support_execution_contract"],
                    "partitions": {"custody": [], "other": ["oasis7_proto"]},
                }},
                {**plan, "workspace_support_execution_contract": {
                    **plan["workspace_support_execution_contract"],
                    "partitions": {"custody": "oasis7_custody_core", "other": ["oasis7_proto"]},
                }},
                {**plan, "workspace_support_execution_contract": {
                    **plan["workspace_support_execution_contract"],
                    "complete_features_by_profile": {"oasis7_proto": "extra_policy_feat"},
                }},
            ):
                pf.write_text(json.dumps(tampered), encoding="utf-8")
                bad_res = subprocess.run(
                    ["bash", str(scripts / "ci-tests.sh"), "required", "--group", "workspace_support",
                     "--support-plan-file", str(pf), "--support-partition", "other", "--support-execution", "all"],
                    cwd=root, text=True, capture_output=True,
                )
                self.assertNotEqual(bad_res.returncode, 0)

    def test_quantitative_ast_package_literal_ratchet_blocks_new_hardcoding(self):
        gate = self._load_mod("_scope_gate", "check-ci-scope-paths.py")
        repo_root = HERE.parent
        self.assertEqual(gate.check_executor_hardcoded_package_ratchet(repo_root), [])
        with tempfile.TemporaryDirectory() as tmp:
            sandbox = Path(tmp)
            (sandbox / "crates/oasis7_proto").mkdir(parents=True)
            (sandbox / "crates/oasis7_proto/Cargo.toml").write_text('[package]\nname = "oasis7_proto"\nversion = "0.1.0"\n', encoding="utf-8")
            (sandbox / "scripts").mkdir()
            limit = gate.AST_WORKSPACE_PACKAGE_LITERAL_CEILINGS["scripts/ci-test-artifacts.py"]
            (sandbox / "scripts/ci-test-artifacts.py").write_text(
                "X = [" + ", ".join("'oasis7_proto'" for _ in range(limit + 1)) + "]\n",
                encoding="utf-8",
            )
            errs = gate.check_executor_hardcoded_package_ratchet(sandbox)
            self.assertEqual(len(errs), 1)
            self.assertIn("exceeds ratchet ceiling", errs[0])
            # Deleting the crate shrinks active package names monotonically without tripping the ceiling.
            (sandbox / "crates/oasis7_proto/Cargo.toml").unlink()
            self.assertEqual(gate.check_executor_hardcoded_package_ratchet(sandbox), [])

    def test_live_six_package_golden_contract_projections(self):
        import json
        cfg = json.loads((HERE / "ci-required-scope.json").read_text(encoding="utf-8"))
        caps = cfg["package_capabilities"]
        planner = self._load_mod("_planner_golden", "plan-rust-required-scope.py")
        art = self._load_mod("_art_golden", "ci-test-artifacts.py")

        ord_pkgs = set(derive_ordinary_packages(caps))
        sup_profiles = derive_support_profiles(caps)
        self.assertTrue({"oasis7_chain_runtime", "oasis7_runtime", "oasis7_world_state",
                         "oasis7_game_client", "oasis7_browser_game_client"} <= ord_pkgs)
        self.assertNotIn("oasis7_distfs", ord_pkgs)
        self.assertNotIn("oasis7_distfs", sup_profiles)
        self.assertIn("distfs", cfg["package_groups"]["oasis7_distfs"])
        self.assertTrue(sup_profiles["oasis7_game_client"]["requires_host_runner"])
        self.assertFalse(sup_profiles["oasis7_browser_game_client"]["requires_host_runner"])

        # 1) Package-wide chain tests include the required legacy harness:
        # keep universal-v2's two shards, but prepare/consume on the Docker host.
        ch_fast = planner.materialize_execution_contracts(cfg, {
            "scope": "targeted", "execution_profile": "pr-fast", "fast_plan_version": 1,
            "test_policy_changed": False, "ordinary_artifact_partition_version": 2,
            "ordinary_artifact_delivery_version": 2, "ordinary_universal_sharding_version": 1,
            "ordinary_dynamic_partition_version": 1, "ordinary_controls_in_rust_baseline_version": 1,
            "ordinary_harness_costs": cfg["ordinary_harness_costs"],
            "oasis7_required_packages": ["oasis7_chain_runtime"],
            "oasis7_required_wasm_packages": [], "workspace_support_profiles": [],
        })["ordinary_execution_contract"]
        self.assertEqual(
            (ch_fast["mode"], ch_fast["supports_universal_v2"], ch_fast["candidate_container_eligible"],
             ch_fast["logical_harness_aliases"], ch_fast["required_host_docker_wasm_fixtures"], ch_fast["artifact_partitions"]),
            ("artifact-v2", True, False,
             {"oasis7_chain_runtime": "runtime-tests", "oasis7_runtime": "required-test-oasis7_runtime-lib-oasis7_runtime"},
             ["provider_preview_wasm"], ["native-0", "native-1"]),
        )
        ch_policy = planner.materialize_execution_contracts(cfg, {
            "scope": "targeted", "execution_profile": "pr-fast", "fast_plan_version": 1,
            "test_policy_changed": True, "ordinary_artifact_partition_version": 1,
            "ordinary_artifact_delivery_version": 1, "oasis7_required_packages": ["oasis7_chain_runtime"],
            "oasis7_required_wasm_packages": [], "workspace_support_profiles": [],
        })
        self.assertEqual(
            (ch_policy["ordinary_execution_contract"]["candidate_container_eligible"],
             ch_policy["ordinary_execution_contract"]["required_host_docker_wasm_fixtures"]),
            (False, ["provider_preview_wasm"]),
        )
        self.assertTrue(art.preview_provider_required({
            "selection": {"suite": "ordinary"}, "execution_plan": ch_policy,
            "binaries": {"ch": {"package": "oasis7_chain_runtime", "test": True, "target_kind": ["lib"], "features": ["test_tier_full"]}},
        }))

        # 2) oasis7_runtime + 3) oasis7_world_state + 4) oasis7_distfs delegated Clippy: inline parallel vs compact exclusion & host Docker
        inline_pair = planner.materialize_execution_contracts(cfg, {
            "scope": "targeted", "execution_profile": "pr-fast", "fast_plan_version": 1,
            "test_policy_changed": False, "ordinary_execution": "inline",
            "ordinary_partitions": ["oasis7_runtime", "oasis7_world_state"],
            "ordinary_fast_targets": [{"package": "oasis7_runtime"}, {"package": "oasis7_world_state"}],
            "distfs_clippy_group": "rust_baseline",
            "oasis7_required_packages": ["oasis7_runtime", "oasis7_world_state"],
            "oasis7_required_wasm_packages": [], "workspace_support_profiles": [],
        })["ordinary_execution_contract"]
        self.assertEqual(
            (inline_pair["mode"], inline_pair["candidate_container_eligible"], inline_pair["partitions"], inline_pair["delegated_clippy"]),
            ("inline", True, ["oasis7_runtime", "oasis7_world_state"], [
                "oasis7_runtime:lib:oasis7_runtime", "oasis7_runtime:test:pr_fast_incremental",
                "oasis7_world_state:lib:oasis7_world_state", "oasis7_world_state:test:pr_fast_reducers",
            ]),
        )
        rt_policy = planner.materialize_execution_contracts(cfg, {
            "scope": "targeted", "execution_profile": "pr-fast", "fast_plan_version": 1,
            "test_policy_changed": True, "ordinary_artifact_partition_version": 1,
            "oasis7_required_packages": ["oasis7_runtime"], "oasis7_required_wasm_packages": [], "workspace_support_profiles": [],
        })
        self.assertEqual(
            (rt_policy["ordinary_execution_contract"]["candidate_container_eligible"],
             rt_policy["ordinary_execution_contract"]["required_host_docker_wasm_fixtures"]),
            (False, ["builtin_test_modules"]),
        )
        self.assertTrue(art.BuiltinTestArtifact.required({
            "selection": {"suite": "ordinary"}, "execution_plan": rt_policy,
            "binaries": {"rt": {"package": "oasis7_runtime", "test": True, "target_kind": ["lib"], "features": ["wasmtime", "test_tier_full"]}},
        }))

        ws_compact_guarded = planner.materialize_execution_contracts(cfg, {
            "scope": "targeted", "execution_profile": "pr-fast", "fast_plan_version": 1,
            "test_policy_changed": False, "ordinary_artifact_partition_version": 2,
            "ordinary_dynamic_partition_version": 1, "ordinary_controls_in_rust_baseline_version": 1,
            "ordinary_harness_costs": cfg["ordinary_harness_costs"],
            "oasis7_required_packages": ["oasis7_world_state"], "oasis7_required_wasm_packages": [], "workspace_support_profiles": [],
        })["ordinary_execution_contract"]
        self.assertEqual(ws_compact_guarded["artifact_partitions"], ["native-0", "native-1", "native-2", "native-3"])

        # 5) oasis7_game_client (host runner) & 6) oasis7_browser_game_client (container image): dual-domain projections
        gc_plan = planner.materialize_execution_contracts(cfg, {
            "scope": "targeted", "execution_profile": "pr-fast", "fast_plan_version": 1, "test_policy_changed": False,
            "oasis7_required_packages": ["oasis7_game_client"], "oasis7_required_wasm_packages": [],
            "workspace_support_profiles": ["oasis7_game_client"],
        })
        self.assertEqual(gc_plan["ordinary_execution_contract"]["selected_packages"], ["oasis7_game_client"])
        self.assertEqual(gc_plan["workspace_support_execution_contract"]["host_profiles"], ["oasis7_game_client"])
        self.assertEqual(gc_plan["workspace_support_execution_contract"]["image_profiles"], [])
        self.assertTrue(planner.workspace_support_requires_host(gc_plan, cfg))

        bgc_plan = planner.materialize_execution_contracts(cfg, {
            "scope": "targeted", "execution_profile": "pr-fast", "fast_plan_version": 1, "test_policy_changed": False,
            "oasis7_required_packages": ["oasis7_browser_game_client"], "oasis7_required_wasm_packages": [],
            "workspace_support_profiles": ["oasis7_browser_game_client"],
        })
        self.assertEqual(bgc_plan["ordinary_execution_contract"]["selected_packages"], ["oasis7_browser_game_client"])
        self.assertEqual(bgc_plan["workspace_support_execution_contract"]["host_profiles"], [])
        self.assertEqual(bgc_plan["workspace_support_execution_contract"]["image_profiles"], ["oasis7_browser_game_client"])
        self.assertFalse(planner.workspace_support_requires_host(bgc_plan, cfg))

        # Fail-closed verification when both config and _DEFAULT_CAPS lack package_capabilities
        saved_default = planner._DEFAULT_CAPS
        try:
            planner._DEFAULT_CAPS = None
            self.assertEqual(planner._effective_caps({"package_capabilities": {}}), {})
            self.assertTrue(planner._ordinary_runtime_full_requires_host_docker(
                {"test_policy_changed": True, "oasis7_required_packages": ["synth_pkg"]}, {}))
            self.assertTrue(planner.workspace_support_requires_host(
                {"scope": "targeted", "workspace_support_profiles": ["synth_sup"]}, {}))
            fc_sup = planner.materialize_execution_contracts({}, {
                "scope": "targeted", "execution_profile": "pr-fast", "fast_plan_version": 1,
                "test_policy_changed": False, "workspace_support_profiles": ["synth_sup"],
            })["workspace_support_execution_contract"]
            self.assertEqual((fc_sup["host_profiles"], fc_sup["image_profiles"]), (["synth_sup"], []))
        finally:
            planner._DEFAULT_CAPS = saved_default


class DarkSliceIsolationProofTests(unittest.TestCase):
    ROOTS = {"alpha_pkg": "crates/alpha_pkg", "beta_pkg": "crates/beta_pkg", "gamma_pkg": "crates/gamma_pkg", "delta_pkg": "crates/delta_pkg"}

    def _prove(self, changed_files, **kwargs):
        return prove_dark_slice_isolation(
            changed_files=changed_files,
            package_roots=kwargs.pop("package_roots", self.ROOTS),
            forbidden_paths=kwargs.pop("forbidden_paths", frozenset()),
            **kwargs,
        )

    def test_d1_private_and_crate_mod_with_tests_and_integration_target(self):
        base_mod = "pub fn live() -> u32 { 1 }\n"
        head_mod = (
            "pub fn live() -> u32 { 1 }\n"
            "mod dark_clock;\n"
            "pub(crate) mod dark_shared;\n"
            "pub(super) mod dark_helper;\n"
        )
        res = self._prove({
            "crates/alpha_pkg/src/sub/mod.rs": (base_mod, head_mod),
            "crates/alpha_pkg/src/sub/dark_clock.rs": (None, "pub struct Clock;\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn ticks() {}\n}\n"),
            "crates/alpha_pkg/src/sub/dark_clock/detail.rs": (None, "pub fn helper() -> u8 { 1 }\n"),
            "crates/alpha_pkg/src/sub/dark_shared.rs": (None, "pub struct Shared;\n#[tokio::test]\nasync fn async_ok() {}\n"),
            "crates/alpha_pkg/src/sub/dark_helper/mod.rs": (None, "pub fn id() -> impl Copy { 1 }\n"),
            "crates/alpha_pkg/tests/new_fault_test.rs": (None, "#[test]\nfn fault_ok() {}\n"),
        })
        self.assertIsInstance(res, DarkSliceProofResult)
        self.assertEqual(res.tier, "D1")
        self.assertIsNone(res.fallback_reason)
        self.assertEqual(res.owner_packages, ("alpha_pkg",))
        self.assertEqual(res.dark_module_filters, {"alpha_pkg": ("sub::dark_clock::", "sub::dark_helper::", "sub::dark_shared::")})
        self.assertEqual(res.added_test_targets, {"alpha_pkg": ("new_fault_test",)})
        self.assertEqual(res.expect_nonempty_lib_tests, {"alpha_pkg": True})

    def test_d1_existing_cfg_test_only_and_ignored_test_nonempty_flag(self):
        base_lib = "pub fn stable() -> usize { 42 }\nmod outer {\n    pub fn f() {}\n}\n"
        head_lib = (
            "pub fn stable() -> usize { 42 }\n"
            "mod outer {\n    pub fn f() {}\n    #[cfg(test)]\n    mod tests {\n        #[test]\n        fn nested_ok() {}\n    }\n}\n"
            "#[cfg(test)]\nmod added_tests {\n    #[test]\n    #[ignore]\n    fn skipped() {}\n}\n"
        )
        res = self._prove({"crates/alpha_pkg/src/lib.rs": (base_lib, head_lib)})
        self.assertEqual(res.tier, "D1")
        self.assertEqual(res.dark_module_filters, {"alpha_pkg": ("added_tests::", "outer::tests::")})
        self.assertEqual(res.expect_nonempty_lib_tests, {"alpha_pkg": True})

        res_ign = self._prove({
            "crates/alpha_pkg/src/lib.rs": (
                "pub fn stable() -> usize { 42 }\n",
                "pub fn stable() -> usize { 42 }\n#[cfg(test)]\nmod added_tests {\n    #[test]\n    #[ignore]\n    fn skipped() {}\n}\n",
            ),
        })
        self.assertEqual(res_ign.tier, "D1")
        self.assertEqual(res_ign.expect_nonempty_lib_tests, {"alpha_pkg": False})

    def test_d2_public_mod_new_type_and_existing_struct_field_fallback(self):
        # pub mod -> D2
        r_pub = self._prove({
            "crates/alpha_pkg/src/lib.rs": ("pub fn f() {}\n", "pub fn f() {}\npub mod fresh;\n"),
            "crates/alpha_pkg/src/fresh.rs": (None, "pub struct Fresh;\n"),
        })
        self.assertEqual(r_pub.tier, "D2")
        self.assertEqual(r_pub.dark_module_filters, {"alpha_pkg": ("fresh::",)})

        # Disabling D2 forces fallback
        r_no_d2 = self._prove({
            "crates/alpha_pkg/src/lib.rs": ("pub fn f() {}\n", "pub fn f() {}\npub mod fresh;\n"),
            "crates/alpha_pkg/src/fresh.rs": (None, "pub struct Fresh;\n"),
        }, allow_d2_public_additive=False)
        self.assertEqual((r_no_d2.tier, r_no_d2.fallback_reason), ("fallback", "existing_live_item_modified"))

        # Unreferenced new top-level struct -> D2
        base_s = "pub struct Cfg {\n    pub a: u32,\n}\n"
        r_new_type = self._prove({
            "crates/alpha_pkg/src/lib.rs": (base_s, base_s + "pub struct UnusedHelper { pub x: u8 }\n"),
        })
        self.assertEqual(r_new_type.tier, "D2")

        # Appending field to existing struct (even with #[serde(default)]) -> fallback
        head_s = "pub struct Cfg {\n    pub a: u32,\n    #[serde(default)]\n    pub b: Option<u64>,\n}\n"
        r_field = self._prove({"crates/alpha_pkg/src/lib.rs": (base_s, head_s)})
        self.assertEqual((r_field.tier, r_field.fallback_reason), ("fallback", "existing_live_item_modified"))

        r_enum = self._prove({
            "crates/alpha_pkg/src/lib.rs": ("pub enum E { A }\n", "pub enum E { A, #[serde(default)] B }\n"),
        })
        self.assertEqual((r_enum.tier, r_enum.fallback_reason), ("fallback", "existing_live_item_modified"))

    def test_pub_use_leak_and_existing_live_fn_or_cfg_feature_modifications_fallback(self):
        # pub use re-export leak
        r_reexport = self._prove({
            "crates/alpha_pkg/src/lib.rs": ("pub fn f() {}\n", "pub fn f() {}\nmod fresh;\npub use fresh::Fresh;\n"),
            "crates/alpha_pkg/src/fresh.rs": (None, "pub struct Fresh;\n"),
        })
        self.assertEqual((r_reexport.tier, r_reexport.fallback_reason), ("fallback", "existing_live_item_modified"))

        # Tiny edit inside existing fn body
        r_fn = self._prove({
            "crates/alpha_pkg/src/lib.rs": ("pub fn f() -> u32 { 1 }\n", "pub fn f() -> u32 { 2 }\n"),
        })
        self.assertEqual((r_fn.tier, r_fn.fallback_reason), ("fallback", "existing_live_item_modified"))

        # Mounting pre-existing (non-added) module file
        r_existing_mod = self._prove({
            "crates/alpha_pkg/src/lib.rs": ("pub fn f() {}\n", "pub fn f() {}\nmod already_there;\n"),
        })
        self.assertEqual((r_existing_mod.tier, r_existing_mod.fallback_reason), ("fallback", "existing_live_item_modified"))

        # Production #[cfg(feature = "extra")] and #[cfg(any(test, not(feature = "extra")))] are NOT stripped
        r_feat = self._prove({
            "crates/alpha_pkg/src/lib.rs": (
                "pub fn f() {}\n",
                'pub fn f() {}\n#[cfg(feature = "extra")]\nfn live_extra() {}\n',
            ),
        })
        self.assertEqual((r_feat.tier, r_feat.fallback_reason), ("fallback", "existing_live_item_modified"))

        r_any_cfg = self._prove({
            "crates/alpha_pkg/src/lib.rs": (
                '#[cfg(any(test, not(feature = "extra")))]\npub fn live_unless_extra() -> u8 { 1 }\n',
                '#[cfg(any(test, not(feature = "extra")))]\npub fn live_unless_extra() -> u8 { 2 }\n',
            ),
        })
        self.assertEqual((r_any_cfg.tier, r_any_cfg.fallback_reason), ("fallback", "existing_live_item_modified"))

        # File deletion
        r_del = self._prove({"crates/alpha_pkg/src/old.rs": ("pub fn old() {}\n", None)})
        self.assertEqual((r_del.tier, r_del.fallback_reason), ("fallback", "existing_live_item_modified"))

    def test_global_side_effects_and_impl_coherence_gate(self):
        base = {"crates/alpha_pkg/src/lib.rs": ("", "mod dark;\n")}
        for snippet in (
            "#[macro_export]\nmacro_rules! m { () => {}; }\n",
            "#[no_mangle]\npub fn sym() {}\n",
            "#[unsafe(no_mangle)]\npub fn sym24() {}\n",
            '#[cfg_attr(target_os = "linux", unsafe(no_mangle))]\npub fn sym_cfg() {}\n',
            '#[cfg_attr(unix, link_section = ".init")]\nstatic SCFG: u8 = 1;\n',
            '#[export_name = "raw_sym"]\npub fn exp() {}\n',
            '#[link_section = ".init"]\nstatic S: u8 = 1;\n',
            "#[used]\nstatic U: u8 = 1;\n",
            "#[global_allocator]\nstatic A: u8 = 1;\n",
            "#[panic_handler]\nfn p(_: &u8) -> ! { loop {} }\n",
            'pub extern "C" fn ffi_entry() {}\n',
        ):
            r = self._prove({**base, "crates/alpha_pkg/src/dark.rs": (None, snippet)})
            self.assertEqual((r.tier, r.fallback_reason), ("fallback", "global_symbol_or_macro_export"), msg=snippet)

        # Coherence: external trait for external type -> fallback
        r_orphan = self._prove({
            **base,
            "crates/alpha_pkg/src/dark.rs": (None, "impl std::fmt::Display for ExistingType { fn fmt(&self) {} }\n"),
        })
        self.assertEqual((r_orphan.tier, r_orphan.fallback_reason), ("fallback", "external_trait_coherence_risk"))

        # Inherent impl on external type or via type alias -> fallback
        for bad_impl in (
            "impl ExistingType { fn hijack(&self) {} }\n",
            "type Alias = crate::Existing;\nimpl Alias { pub fn value(&self) -> u8 { 2 } }\n",
        ):
            r_inherent = self._prove({**base, "crates/alpha_pkg/src/dark.rs": (None, bad_impl)})
            self.assertEqual((r_inherent.tier, r_inherent.fallback_reason), ("fallback", "external_trait_coherence_risk"), msg=bad_impl)

        # Allowed: external trait for local type, and local trait for external type
        r_ok = self._prove({
            **base,
            "crates/alpha_pkg/src/dark.rs": (
                None,
                "struct LocalT;\ntrait LocalTr {}\n"
                "impl std::fmt::Debug for LocalT {}\n"
                "impl LocalTr for ExistingType {}\n"
                "impl LocalT { fn ok(&self) {} }\n",
            ),
        })
        self.assertEqual(r_ok.tier, "D1")

    def test_manifest_control_and_uncertain_path_gates(self):
        # Manifest / non-rs / proc-macro / forbidden / > max_owner_packages
        for bad_files, kw in (
            ({"crates/alpha_pkg/Cargo.toml": ("[package]\n", "[package]\n# x\n")}, {}),
            ({"crates/alpha_pkg/build.rs": (None, "fn main() {}\n")}, {}),
            ({"crates/alpha_pkg/src/data.json": (None, "{}\n")}, {}),
            ({"crates/alpha_pkg/src/main.rs": (None, "fn main() {}\n")}, {}),
            ({"crates/alpha_pkg/src/dark.rs": (None, "struct X;\n")}, {"proc_macro_packages": frozenset({"alpha_pkg"})}),
            ({"crates/alpha_pkg/src/dark.rs": (None, "struct X;\n")}, {"forbidden_paths": frozenset({"crates/alpha_pkg/src/dark.rs"})}),
            ({
                "crates/alpha_pkg/src/d.rs": (None, "struct A;\n"),
                "crates/beta_pkg/src/d.rs": (None, "struct B;\n"),
                "crates/gamma_pkg/src/d.rs": (None, "struct C;\n"),
                "crates/delta_pkg/src/d.rs": (None, "struct D;\n"),
            }, {"max_owner_packages": 3}),
        ):
            r = self._prove(bad_files, **kw)
            self.assertEqual((r.tier, r.fallback_reason), ("fallback", "manifest_or_control_path_changed"))

        # Uncertain #[path] / generated or out-of-subtree include! / nested tests/
        for bad_src in (
            '#[cfg_attr(unix, path = "u.rs")] mod u;\n',
            'include!(concat!(env!("OUT_DIR"), "/gen.rs"));\n',
            'include!(dynamic_path!());\n',
            'const S: &str = include_str!("../outside.txt");\n',
            '#[path = "../outside.rs"] mod esc;\n',
        ):
            r = self._prove({"crates/alpha_pkg/src/dark.rs": (None, bad_src)})
            self.assertEqual((r.tier, r.fallback_reason), ("fallback", "uncertain_module_or_include"), msg=bad_src)

        r_nested_test = self._prove({"crates/alpha_pkg/tests/common/mod.rs": (None, "pub fn h() {}\n")})
        self.assertEqual((r_nested_test.tier, r_nested_test.fallback_reason), ("fallback", "uncertain_module_or_include"))


class ExistingDarkSubtreeTests(unittest.TestCase):
    @staticmethod
    def _snapshots(entry="pub(crate) mod dark;"):
        before = {
            "src/lib.rs": entry + "\nfn active() -> u32 { 1 }",
            "src/dark.rs": "mod part; pub(super) struct Cell { v: u32 } impl Cell { fn value(&self) -> u32 { self.v } }",
            "src/dark/part.rs": "pub(super) fn local_helper() -> u32 { 7 }",
        }
        after = dict(before, **{
            "src/dark.rs": "mod part; struct Cell { v: u64 } impl Cell { fn value(&self) -> u64 { self.v } }",
            "src/dark/part.rs": "fn changed_helper() -> u64 { 23 }",
        })
        return before, after

    def test_consecutive_dark_change_visibility_implementation_and_removal(self):
        before, after = self._snapshots()
        self.assertEqual(prove_existing_dark_subtrees(before, after), ("dark::",))
        newer = dict(after, **{"src/dark.rs": "struct Cell; impl Cell { fn new() -> Self { Self } }"})
        del newer["src/dark/part.rs"]
        self.assertEqual(prove_existing_dark_subtrees(after, newer), ("dark::",))

    def test_private_literal_path_and_inline_descendant_keep_logical_names(self):
        b = {"src/lib.rs": '#![allow(dead_code)]\nmod layer { #[path = "alt.rs"] mod secret; }',
             "src/layer/alt.rs": "mod inner { fn a() {} }"}
        h = dict(b, **{"src/layer/alt.rs": "mod inner { fn b() {} }"})
        g = CrateModuleGraph.from_sources(b)
        self.assertEqual(g.files["src/layer/alt.rs"], ("layer", "secret"))
        self.assertIn(("layer", "secret", "inner"), g.modules)
        self.assertEqual(prove_existing_dark_subtrees(b, h), ("layer::secret::",))

    def test_live_references_public_api_and_unknown_targets_fall_back(self):
        for scope in (
            "pub mod dark;",
            "mod dark; pub use dark::Cell;",
            "mod dark; fn live() { let _ = dark::Cell { v: 0 }; }",
            "mod dark; fn live() { let _ = r#dark::Cell { v: 0 }; }",
            "mod dark; #[cfg(test)] mod test { use super::dark; }",
            "mod dark; #[cfg(feature = \"live\")] use crate::dark as aliased;",
            "mod dark; use crate::*;",
            "mod dark; include!(concat!(env!(\"OUT_DIR\"), \"/gen.rs\"));",
            "mod dark; #[a::unknown] fn live() {}",
            "mod dark; #[derive(Custom)] struct UsesProc;",
            "mod dark; custom!();",
        ):
            with self.subTest(scope=scope):
                before, after = self._snapshots(scope)
                self.assertIsNone(prove_existing_dark_subtrees(before, after))
        before, after = self._snapshots()
        for extra in ("src/main.rs", "src/bin/other.rs", "tests/probe.rs", "custom-target.rs"):
            with self.subTest(extra=extra):
                before[extra] = after[extra] = '#[path = "dark.rs"] mod alternate; fn main() {}'
                self.assertIsNone(prove_existing_dark_subtrees(before, after))
                del before[extra], after[extra]

    def test_removing_old_public_entry_or_changing_live_scope_not_dark(self):
        before, after = self._snapshots("pub mod dark;")
        after["src/lib.rs"] = "mod dark;"
        self.assertIsNone(prove_existing_dark_subtrees(before, after))
        before, after = self._snapshots("mod dark; mod live;")
        before["src/live.rs"] = after["src/live.rs"] = "mod dark;"
        before["src/live/dark.rs"] = after["src/live/dark.rs"] = "fn other() {}"
        # Even a same-name declaration in a different module is not proof
        # that an apparent reference to the candidate is unreachable.
        self.assertIsNone(prove_existing_dark_subtrees(before, after))
        before, after = self._snapshots()
        after["src/lib.rs"] += "\nfn entry() { dark::run(); }"
        self.assertIsNone(prove_existing_dark_subtrees(before, after))

    def test_both_versions_reject_unmodeled_effects_or_coherence(self):
        for snippet in (
            '#[unsafe(no_mangle)] pub fn imp() {}',
            '#[cfg_attr(unix, used)] static X: u8 = 1;',
            'unsafe extern "C" { fn foreign(); }',
            'macro_rules! generate { () => { struct Hidden; } }',
            'use other::derive_macro as Clone; #[derive(Clone)] struct Shadow;',
            'struct Local; impl Existing { fn h(&self) {} }',
            'struct Local; impl ext::Trait for crate::Local {}',
            'struct Local; impl<Local> Trait for Local {}',
            'type Alias = crate::External; impl Alias {}',
        ):
            b, h = self._snapshots()
            b["src/dark.rs"] += "\n" + snippet
            self.assertIsNone(prove_existing_dark_subtrees(b, h), snippet)
            b, h = self._snapshots()
            h["src/dark.rs"] += "\n" + snippet
            self.assertIsNone(prove_existing_dark_subtrees(b, h), snippet)

    def test_ambiguity_duplicate_mount_and_dynamic_paths(self):
        for entry in (
            '#[cfg_attr(unix, path = "dark.rs")] mod candidate;',
            '#[path = "../outside.rs"] mod candidate;',
            '#[path = "dark.rs"] mod alternate; mod dark;',
            'mod dark; #[cfg(target_os = "linux")] mod dark;',
            '#[path = "dark.rs"] mod dark {}',
            'mod missing;',
        ):
            b, h = self._snapshots(entry)
            self.assertIsNone(prove_existing_dark_subtrees(b, h), entry)
        b, h = self._snapshots()
        b["src/dark/mod.rs"] = h["src/dark/mod.rs"] = ""
        self.assertIsNone(prove_existing_dark_subtrees(b, h))

    def test_cfg_disabled_type_cannot_mask_an_impl_on_a_live_import(self):
        lib = "mod dark; pub struct Live; pub fn active() -> u32 { Live.value() }"
        old = {"src/lib.rs": lib,
               "src/dark.rs": "#[cfg(any())] struct Live; use crate::Live; "
                              "impl Live { pub fn value(&self) -> u32 { 1 } }"}
        new = dict(old, **{"src/dark.rs": old["src/dark.rs"].replace("{ 1 }", "{ 2 }")})
        self.assertIsNone(prove_existing_dark_subtrees(old, new))

    def test_directory_integration_root_cannot_disappear_from_the_plan(self):
        sources = {
            "tests/a.rs": '#[path = "group/helper.rs"] mod helper; #[test] fn a() {}',
            "tests/irrelevant.rs": "#[test] fn b() {}",
            "tests/group/main.rs": "mod helper; #[test] fn c() {}",
            "tests/group/helper.rs": "fn probe() {}",
        }
        changed = {"tests/group/helper.rs"}
        self.assertEqual(dark_integration_test_targets(sources, changed), ("a", "group"))
        sources["tests/group.rs"] = "#[test] fn conflicting_root() {}"
        self.assertIsNone(dark_integration_test_targets(sources, changed))

    def test_integration_helpers_route_shared_paths_and_unknown_falls_back(self):
        sources = {
            "tests/a.rs": "mod common; #[test] fn one() { common::run(); }",
            "tests/b.rs": "#[test] fn two() {}",
            "tests/c.rs": "mod common; #[test] fn three() { common::run(); }",
            "tests/common/mod.rs": "mod nested; pub fn run() { nested::run(); }",
            "tests/common/nested.rs": "pub fn run() {}",
        }
        changed = {"tests/common/nested.rs"}
        self.assertEqual(dark_integration_test_targets(sources, changed), ("a", "c"))
        sources["tests/b.rs"] += '\ninclude!(concat!(env!("OUT_DIR"), "/generated.rs"));'
        self.assertEqual(dark_integration_test_targets(sources, changed), ("a", "b", "c"))
        self.assertIsNone(dark_integration_test_targets(sources, {"tests/absent.rs"}))


if __name__ == "__main__":
    unittest.main()
