#!/usr/bin/env python3
"""Pure in-memory unit tests (<0.5s, no git/cargo subprocesses) for scripts/ci_engine and launcher."""

from __future__ import annotations
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parents[1]
if str(HERE) not in sys.path:
    sys.path.insert(0, str(HERE))

from ci_engine import (  # noqa: E402
    assign_lpt_shards, classify_item_bodies, compute_artifact_partitions,
    compute_inline_partitions, compute_support_partitions, derive_ordinary_packages,
    derive_required_wasm_packages, derive_support_profiles, eval_cfg_expr, extract_source_inputs,
    index_rust_lexical_scopes, make_bracket_ancestor_lookup,
    reconcile_cross_version_members, scan_rust_source_inputs, supports_universal_v2,
    tokenize_rust_source, validate_package_capabilities_against_workspace,
    validate_package_capabilities_static,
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


    def test_environment_placement_isolates_known_host_work_and_keeps_inventory(self):
        from ci_engine.shard_scheduler import assign_environment_shards
        costs = {"ordinary-a": 10, "ordinary-b": 6, "ordinary-c": 5, "docker": 50}
        needs = {name: name == "docker" for name in costs}
        owners = ("native-0", "native-1", "native-2", "native-3")
        host = {"native-0"}
        result = assign_environment_shards(costs, needs, owners, host)
        self.assertEqual(result["native-0"], ["docker"])
        self.assertEqual(sorted(name for entries in result.values() for name in entries),
                         sorted(costs))
        self.assertEqual(result, assign_environment_shards(
            dict(reversed(list(costs.items()))), needs, owners, host))
        all_host = assign_environment_shards(costs, needs, owners, set(owners))
        self.assertEqual(sorted(name for entries in all_host.values() for name in entries),
                         sorted(costs))
        for invalid in ({}, needs | {"docker": None}, needs | {"extra": False}):
            with self.assertRaises(ValueError):
                assign_environment_shards(costs, invalid, owners, host)
        with self.assertRaises(ValueError):
            assign_environment_shards(costs, needs, owners, set())
        with self.assertRaises(ValueError):
            assign_environment_shards(costs, needs, owners, {"foreign"})
        with self.assertRaises(ValueError):
            assign_environment_shards(costs | {"docker": float("nan")}, needs, owners, host)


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

    def test_worker_executable_requires_declared_provider_and_real_features(self):
        spec = dict(feature="engine", package="beta_pkg", bin="worker", features=["engine"],
                    logical="required-executable-beta_pkg-bin-worker", env="TEST_WORKER_BIN")
        def capabilities(value):
            return {"alpha_pkg": dict(ordinary_package=True, test_worker_executable=value),
                    "beta_pkg": dict(ordinary_package=True)}
        validate_package_capabilities_static(capabilities(spec))
        validate_package_capabilities_against_workspace(
            capabilities(spec), {"alpha_pkg", "beta_pkg"},
            package_features={"alpha_pkg": {"engine"}, "beta_pkg": {"engine"}})
        for changes in (dict(package="missing"), dict(bin=""), dict(env="bad-env"),
                        dict(logical="wrong"), dict(features=[]), dict(features=["engine", "engine"]),
                        dict(feature="bad/feature"), dict(extra=True)):
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                validate_package_capabilities_static(capabilities(spec | changes))
        for features in ({"alpha_pkg": set(), "beta_pkg": {"engine"}},
                         {"alpha_pkg": {"engine"}, "beta_pkg": set()}):
            with self.subTest(features=features), self.assertRaises(ValueError):
                validate_package_capabilities_against_workspace(
                    capabilities(spec), {"alpha_pkg", "beta_pkg"}, package_features=features)

    def test_snapshot_assembly_preserves_default_only_coverage(self):
        def capabilities(value, ordinary=True):
            return {"alpha_pkg": dict(ordinary_package=ordinary, snapshot_assembly_features=value)}
        validate_package_capabilities_static(capabilities(["native-host"]))
        validate_package_capabilities_against_workspace(
            capabilities(["native-host"]), {"alpha_pkg"}, package_features={"alpha_pkg": {"native-host"}})
        with self.assertRaises(ValueError):
            validate_package_capabilities_against_workspace(
                capabilities(["native-host"]), {"alpha_pkg"}, package_features={"alpha_pkg": set()})
        for invalid in (None, "native-host", ["unknown/feature"], ["native-host", "native-host"],
                        ["z", "a"], ["test_tier_required"], ["test_tier_full"], [True],
                        [f"feature_{index:02}" for index in range(17)]):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                validate_package_capabilities_static(capabilities(invalid))
        with self.assertRaises(ValueError):
            validate_package_capabilities_static(capabilities(["native-host"], ordinary=False))

    def test_v1_harness_costs_require_bounded_time_and_concrete_evidence(self):
        hint = dict(elapsed_ms=704757, run_id=46760129674, job_id=143058356504)
        def capabilities(value, ordinary=True):
            return {"alpha_pkg": dict(ordinary_package=ordinary, ordinary_v1_harness_costs=value)}
        validate_package_capabilities_static(capabilities({"long_run": hint}))
        for invalid in ({}, {"bad/target": hint}, {"long_run": hint | dict(elapsed_ms=True)},
                        {"long_run": hint | dict(elapsed_ms=0)},
                        {"long_run": hint | dict(elapsed_ms=3600001)},
                        {"long_run": hint | dict(run_id=False)},
                        {"long_run": hint | dict(job_id=-1)},
                        {"long_run": hint | dict(extra=1)},
                        {"z_run": hint, "a_run": hint}):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                validate_package_capabilities_static(capabilities(invalid))
        with self.assertRaises(ValueError):
            validate_package_capabilities_static(capabilities({"long_run": hint}, ordinary=False))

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

    def test_production_proof_requires_upgraded_execution_contract(self):
        planner = self._load_mod("_required_context_planner", "plan-rust-required-scope.py")
        art = self._load_mod("_required_context_art", "ci-test-artifacts.py")
        for required, default in ((False, False), (True, False), (False, True), (True, True)):
            with self.subTest(required=required, default=default):
                plan = dict(fast_plan_version=1, execution_profile="pr-fast",
                            test_policy_changed=False, oasis7_required_packages=[])
                if required:
                    plan["ordinary_production_binary"] = {}
                if default:
                    plan["ordinary_default_production_binary"] = {}
                planner.materialize_execution_contracts({}, plan)
                expected = 3 if default else 2 if required else 1
                self.assertEqual(plan["ordinary_execution_contract"]["version"], expected)
                art.resolve_ordinary_execution_contract(plan)
                for version in (1, 2, 3, True, None):
                    if type(version) is int and version == expected:
                        continue
                    plan["ordinary_execution_contract"]["version"] = version
                    with self.subTest(version=version), self.assertRaises(ValueError):
                        art.resolve_ordinary_execution_contract(plan)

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
                    cases = [f"case_{i}" for i in range(12)] + sorted(
                        art.load_ordinary_viewer_snapshot_minimum_cases())
                    binaries = {
                        "runtime-tests": dict(package="oasis7_chain_runtime", target="oasis7_chain_runtime",
                            target_kind=["lib"], variant="required", ordinary=True, test=True,
                            default_features=True, features=["test_tier_required"],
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
            for pkg in ("oasis7_context", "oasis7_proto"):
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
                "workspace_support_profiles": ["oasis7_context", "oasis7_proto"],
                "workspace_support_partition_version": 1, "workspace_support_partitions": ["custody", "other"],
                "workspace_support_execution_contract": {
                    "version": 1,
                    "selected_profiles": ["oasis7_context", "oasis7_proto"],
                    "partitions": {"custody": ["oasis7_context"], "other": ["oasis7_proto"]},
                    "host_profiles": [], "image_profiles": ["oasis7_context", "oasis7_proto"],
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
            self.assertIn("+ support profile: oasis7_context", custody_res.stdout)
            self.assertNotIn("+ support profile: oasis7_proto", custody_res.stdout)
            other_res = subprocess.run(
                ["bash", str(scripts / "ci-tests.sh"), "required", "--group", "workspace_support",
                 "--support-plan-file", str(pf), "--support-partition", "other", "--support-execution", "image"],
                cwd=root, text=True, capture_output=True,
            )
            self.assertEqual(other_res.returncode, 0, other_res.stderr)
            self.assertIn("+ support profile: oasis7_proto", other_res.stdout)
            self.assertIn("oasis7_proto/extra_policy_feat", other_res.stdout)
            self.assertNotIn("+ support profile: oasis7_context", other_res.stdout)
            for tampered in (
                {**plan, "workspace_support_partitions": ["other"]},
                {**plan, "workspace_support_execution_contract": {
                    **plan["workspace_support_execution_contract"],
                    "partitions": {"custody": [], "other": ["oasis7_proto"]},
                }},
                {**plan, "workspace_support_execution_contract": {
                    **plan["workspace_support_execution_contract"],
                    "partitions": {"custody": "oasis7_context", "other": ["oasis7_proto"]},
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
             {"oasis7_chain_runtime": "runtime-tests",
              "oasis7_runtime": "required-test-oasis7_runtime-lib-oasis7_runtime",
              "oasis7_world_incremental": "required-test-oasis7_world_incremental-lib-oasis7_world_incremental",
              "oasis7_world_state": "required-test-oasis7_world_state-lib-oasis7_world_state"},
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
                "oasis7_world_incremental:lib:oasis7_world_incremental",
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



class CargoUnitReportTests(unittest.TestCase):
    def setUp(self):
        import importlib.util
        spec = importlib.util.spec_from_file_location(
            'cargo_unit_report', HERE / 'governance/cargo-unit-report.py')
        self.report = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.report)

    def fixture(self):
        header = {'event': 'run', 'schema_version': 1, 'tested_sha': 'a' * 40,
                  'image': 'sha256:fixture', 'toolchain': '1.96.0'}
        inv = {'event': 'invocation', 'id': 1, 'variant': 'required',
               'warmup': False, 'command_sha256': 'b' * 64}
        unit = {'event': 'unit', 'invocation': 1, 'package': 'crates/core/Cargo.toml',
                'target': 'core', 'kind': ['lib'], 'crate_types': ['lib'],
                'features': ['schema'], 'profile': {'test': False}, 'fresh': False,
                'local': True, 'compile_kind': 'target', 'target_triple': 'host-triple',
                'fingerprint': '0123456789abcdef'}
        end = {'event': 'invocation_end', 'id': 1, 'exit_code': 0}
        second = dict(inv, id=2, variant='risk')
        other = dict(unit, invocation=2, features=[], fresh=True,
                     fingerprint='1234567890abcdef')
        rows = [header, inv, unit, end, second, other, dict(end, id=2)]
        rows.append({'event': 'summary', 'complete': True, 'dropped': 0,
                     'events': len(rows), 'build_success': True})
        return rows

    def test_observed_feature_difference_is_not_wall_clock_savings(self):
        rows = self.fixture()
        result = self.report.analyze(rows)
        self.assertTrue(result['complete'])
        self.assertEqual(result['observed_feature_split_count'], 1)
        self.assertEqual(result['local_library_observations'], 2)
        self.assertEqual(result['split_candidates'][0]['rebuilt_events'], 1)
        self.assertIsNone(result['weighted_library_fresh'])
        self.assertIsNone(result['critical_path_saved_seconds'])

    def test_default_token_candidates_require_observed_layout_and_distinct_variants(self):
        rows = self.fixture()
        rows[2]['features'] = ['default', 'wasmtime']
        rows[5]['features'] = ['wasmtime']
        evidence = self.report.analyze(rows)['default_token_split_evidence']
        self.assertEqual(evidence['count'], 1)
        candidate = evidence['candidates'][0]
        self.assertEqual(candidate['features_without_default'], ['wasmtime'])
        self.assertEqual(candidate['with_default']['rebuilt'], 1)
        self.assertEqual(candidate['without_default']['fresh'], 1)
        self.assertEqual(candidate['with_default']['variants'], ['required'])
        self.assertEqual(candidate['without_default']['fingerprints'], ['1234567890abcdef'])
        self.assertIsNone(candidate['dependency_closure_equivalent'])
        self.assertFalse(evidence['complete_resolver_equivalence_proven'])

        for field, value in (
                ('compile_kind', 'unknown'), ('compile_kind', 'host'),
                ('target_triple', None), ('target_triple', 'other-triple'),
                ('features', ['wasmtime', 'schema']), ('local', False),
                ('fingerprint', None), ('fingerprint', rows[2]['fingerprint']),
                ('crate_types', ['rlib']), ('profile', {'test': False, 'opt_level': '2'})):
            changed = [dict(row) for row in rows]
            changed[5][field] = value
            with self.subTest(field=field, value=value):
                self.assertEqual(self.report.analyze(changed)
                                 ['default_token_split_evidence']['count'], 0)
        for field, value in (('warmup', True), ('variant', 'required')):
            changed = [dict(row) for row in rows]
            changed[4][field] = value
            self.assertEqual(self.report.analyze(changed)
                             ['default_token_split_evidence']['count'], 0)

    def test_cold_weights_require_exact_identity_and_environment(self):
        rows = self.fixture()
        cold = {'schema_version': 1,
                'environment': {key: rows[0][key] for key in self.report.ENV_KEYS},
                'units': [
                    {'fresh': False, 'unit': dict(rows[2], fresh=False),
                     'invocation': rows[1], 'duration_ms': 100},
                    {'fresh': False, 'unit': dict(rows[5], fresh=False),
                     'invocation': rows[4], 'duration_ms': 300}]}
        result = self.report.analyze(rows, cold)
        self.assertEqual(result['cold_weight_matches'], 2)
        self.assertEqual(result['weighted_library_fresh'], .75)
        rows[5]['compile_kind'] = 'unknown'
        partial = self.report.analyze(rows, cold)
        self.assertEqual(partial['cold_weight_matches'], 1)
        self.assertEqual(partial['cold_weight_unmatched'], 1)
        self.assertEqual(partial['cold_weight_observation_coverage'], .5)
        self.assertEqual(partial['cold_weight_coverage_status'], 'partial')
        self.assertEqual(partial['weighted_library_fresh_matched_only'], 0)
        self.assertIsNone(partial['weighted_library_fresh'])
        cold['environment']['tested_sha'] = 'c' * 40
        incompatible = self.report.analyze(rows, cold)
        self.assertEqual(incompatible['cold_weight_coverage_status'], 'incompatible_environment')
        self.assertIsNone(incompatible['weighted_library_fresh'])
        self.assertIsNone(incompatible['weighted_library_fresh_matched_only'])

    def test_weighted_fresh_requires_complete_successful_coverage(self):
        rows = self.fixture()
        cold = {'schema_version': 1,
                'environment': {key: rows[0][key] for key in self.report.ENV_KEYS},
                'units': [{'fresh': False, 'unit': dict(rows[index], fresh=False),
                           'invocation': rows[index - 1], 'duration_ms': duration}
                          for index, duration in ((2, 100), (5, 300))]}
        report = self.report.analyze(rows, cold)
        self.assertEqual(report['cold_weight_coverage_status'], 'complete')
        self.assertEqual(report['cold_weight_observation_coverage'], 1)
        self.assertEqual(report['cold_weight_unmatched'], 0)
        self.assertEqual(report['weighted_library_fresh'], .75)
        self.assertEqual(report['weighted_library_fresh_matched_only'], .75)
        for changes, status in (({'dropped': 1}, 'incomplete_run'),
                                ({'build_success': False}, 'unsuccessful_run')):
            changed = rows[:-1] + [dict(rows[-1], **changes)]
            report = self.report.analyze(changed, cold)
            self.assertEqual(report['cold_weight_coverage_status'], status)
            self.assertIsNone(report['weighted_library_fresh'])
            self.assertIsNone(report['weighted_library_fresh_matched_only'])
        # A successful summary alone cannot establish successful Cargo work.
        for code in (1, None, False, '0', 0.0):
            changed = [dict(row) for row in rows]
            changed[3]['exit_code'] = code
            with self.subTest(exit_code=code):
                report = self.report.analyze(changed, cold)
                self.assertTrue(report['complete'])
                self.assertEqual(report['cold_weight_coverage_status'], 'unsuccessful_run')
                self.assertIsNone(report['weighted_library_fresh'])
                self.assertIsNone(report['weighted_library_fresh_matched_only'])
        changed = [dict(row) for row in rows]
        del changed[3]['exit_code']
        report = self.report.analyze(changed, cold)
        self.assertEqual(report['cold_weight_coverage_status'], 'unsuccessful_run')
        self.assertIsNone(report['weighted_library_fresh'])
        empty = [rows[0], dict(rows[-1], events=1)]
        report = self.report.analyze(empty, cold)
        self.assertEqual(report['cold_weight_coverage_status'], 'unsuccessful_run')
        self.assertIsNone(report['weighted_library_fresh'])
        for weights, status in ((None, 'not_supplied'),
                                (dict(cold, units=[]), 'unmatched')):
            report = self.report.analyze(rows, weights)
            self.assertEqual(report['cold_weight_coverage_status'], status)
            self.assertEqual(report['cold_weight_unmatched'], 2)
            self.assertIsNone(report['weighted_library_fresh'])
            self.assertIsNone(report['weighted_library_fresh_matched_only'])

    def test_incomplete_and_invalid_rows(self):
        rows = self.fixture()
        rows[-1]['dropped'] = 1
        self.assertFalse(self.report.analyze(rows)['complete'])
        rows[2]['invocation'] = 999
        with self.assertRaises(ValueError):
            self.report.analyze(rows)


    def timing_fixture(self, rows):
        rows[0].update(source_sha='b' * 40, policy_sha='c' * 40, run='123',
                       attempt='1', job='producer', partition=None)
        rows[2]['package_label'] = 'core@0.1.0'
        rows[5]['package_label'] = 'core@0.1.0'
        rows[3]['exit_code'] = 0
        rows[6]['exit_code'] = 0
        header = dict(rows[0], event='timing_run')
        sample = {'event': 'timing_sample', 'invocation': 1,
                  'source': 'cargo-stable-html-unit-data',
                  'units': [{'i': 0, 'name': 'core', 'version': '0.1.0',
                             'mode': 'todo', 'target': '', 'duration_ms': 1250}]}
        return [header, sample, {'event': 'timing_summary', 'samples': 1,
                                  'missing': 0, 'truncated': False}]

    def test_pairs_only_same_run_unique_rebuilt_library_and_reports_measured_cost(self):
        rows = self.fixture()
        timing = self.timing_fixture(rows)
        result = self.report.analyze(rows, timing_rows=timing)
        evidence = result['timing_evidence']
        self.assertEqual(evidence['matched_rebuilt_libraries'], 1)
        self.assertEqual(evidence['matches'][0]['duration_ms'], 1250)
        self.assertFalse(evidence['duration_sum_is_wall_clock'])
        self.assertIsNone(result['weighted_library_fresh'])
        self.assertIsNone(result['critical_path_saved_seconds'])
        timing[0]['run'] = 'another'
        with self.assertRaises(ValueError):
            self.report.analyze(rows, timing_rows=timing)

    def test_timing_sample_requires_exact_successful_invocation_exit(self):
        for code in (False, 0.0, '0', None, 1):
            rows = self.fixture()
            timing = self.timing_fixture(rows)
            rows[3]['exit_code'] = code
            with self.subTest(exit_code=code), self.assertRaisesRegex(ValueError, 'invalid timing sample'):
                self.report.analyze(rows, timing_rows=timing)

    def test_ambiguous_or_fresh_timing_never_matches(self):
        rows = self.fixture()
        timing = self.timing_fixture(rows)
        timing[1]['units'].append(dict(timing[1]['units'][0], i=1))
        self.assertEqual(self.report.analyze(rows, timing_rows=timing)
                         ['timing_evidence']['matched_rebuilt_libraries'], 0)
        timing[1]['units'].pop()
        timing[1]['invocation'] = 2
        self.assertEqual(self.report.analyze(rows, timing_rows=timing)
                         ['timing_evidence']['matched_rebuilt_libraries'], 0)

    def test_identity_coverage_and_observed_unblocks_require_unique_measured_endpoints(self):
        rows = self.fixture()
        timing = self.timing_fixture(rows)
        rows[5]['compile_kind'] = 'unknown'
        rows.insert(3, dict(rows[2], package='crates/consumer/Cargo.toml',
                            package_label='consumer@0.1.0', target='consumer',
                            features=[], fingerprint='abcdef0123456789'))
        rows[-1]['events'] += 1
        sample = timing[1]['units']
        sample[0]['unblocked_rmeta_units'] = [1]
        sample.append({'i': 1, 'name': 'consumer', 'version': '0.1.0',
                       'mode': 'todo', 'target': '', 'duration_ms': 300})
        report = self.report.analyze(rows, timing_rows=timing)
        self.assertEqual(report['cold_weight_identity_eligible'], 2)
        self.assertEqual(report['cold_weight_identity_unknown'], 1)
        evidence = report['timing_evidence']
        self.assertEqual(evidence['observed_library_unblock_count'], 1)
        edge = evidence['observed_library_unblocks'][0]
        self.assertEqual((edge['origin'], edge['destination'], edge['stage']),
                         ('crates/core/Cargo.toml', 'crates/consumer/Cargo.toml', 'rmeta'))
        self.assertEqual(edge['origin_duration_ms'], 1250)
        self.assertEqual(edge['destination_duration_ms'], 300)
        self.assertIsNone(report['critical_path_saved_seconds'])
        sample[1]['duration_ms'] = 0
        self.assertEqual(self.report.analyze(rows, timing_rows=timing)
                         ['timing_evidence']['observed_library_unblock_count'], 0)
        sample[1]['duration_ms'] = 300
        rows[3]['fresh'] = True
        self.assertEqual(self.report.analyze(rows, timing_rows=timing)
                         ['timing_evidence']['observed_library_unblock_count'], 0)
        rows[3]['fresh'] = False
        for invalid in ([99], [0], [1, 1], ['1'], None):
            sample[0]['unblocked_rmeta_units'] = invalid
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                self.report.analyze(rows, timing_rows=timing)


class FeaturePolicyDeltaTests(unittest.TestCase):
    """The preflight classification cannot authorize changes or route CI."""

    def test_exact_retirement_and_trusted_consumption(self):
        import json
        from ci_engine.feature_policy_delta import classify_feature_policy_delta

        def entry(name, state):
            return dict(fact=['feature', 'fixture_pkg', 'crates/fixture_pkg/Cargo.toml', name],
                        state=state, reason='test fact', owner_role='test owner',
                        issue=1, exit_condition='retire after test')

        def blob(entries, **extra):
            return json.dumps(dict(revision=1, rules=[], source_rules=[],
                                   feature_policy=dict(revision=1, entries=entries),
                                   **extra)).encode()

        active = entry('alpha', 'active')
        pending = entry('beta', 'pending')
        consumed = dict(pending, state='active')
        base = blob([active, pending])
        after = blob([consumed])
        expected = ((tuple(active['fact']),), (tuple(pending['fact']),))
        self.assertEqual(classify_feature_policy_delta(base, [(base, after)]), expected)
        self.assertEqual(classify_feature_policy_delta(base, [(base, base), (base, after)]), expected)
        invalid = [
            blob([active, pending, entry('gamma', 'pending')]),
            blob([active, dict(pending, state='active', reason='changed')]),
            blob([active]),  # pending approval cannot be retired by this subset
            blob([pending, active]),  # reorder is not a permitted delta
            blob([active, active]),
            blob([dict(active, fact=['feature', 'fixture_pkg', '../Cargo.toml', 'alpha'])]),
            blob([active, pending], unknown=True),
            base.replace(b'"revision": 1', b'"revision": true', 1),
            base.replace(b'"rules": []', b'"rules": [{}]', 1),
            base.replace(b'"source_rules": []', b'"source_rules": [{}]', 1),
            base.replace(b'"revision": 1', b'"revision": 1, "revision": 1', 1),
            base.replace(b'"issue": 1', b'"issue": NaN', 1),
            b'not-json',
        ]
        for candidate in invalid:
            with self.subTest(candidate=candidate):
                self.assertIsNone(classify_feature_policy_delta(base, [(base, candidate)]))
                self.assertIsNone(classify_feature_policy_delta(base, [(base, after), (base, candidate)]))
        self.assertIsNone(classify_feature_policy_delta(base, [(base, base)]))
        self.assertIsNone(classify_feature_policy_delta(blob([active]), [(base, after)]))
        self.assertIsNone(classify_feature_policy_delta(base, [(after, blob([])), (base, after)]))


def _load_ci_replay_test_module():
    import importlib.util
    import pathlib

    target = pathlib.Path(__file__).resolve().parents[1] / "governance" / "ci_replay" / "test_ci_replay.py"
    spec = importlib.util.spec_from_file_location("ci_replay_harness_tests", target)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class CiReplayHarnessTests(unittest.TestCase):
    def _run_forwarded_class(self, class_name: str) -> None:
        import io

        module = _load_ci_replay_test_module()
        test_cls = getattr(module, class_name)
        suite = unittest.defaultTestLoader.loadTestsFromTestCase(test_cls)
        stream = io.StringIO()
        result = unittest.TextTestRunner(stream=stream, verbosity=1).run(suite)
        if not result.wasSuccessful():
            self.fail(f"{class_name} failed:\n{stream.getvalue()}")

    def test_curated_corpus_and_selfcheck(self) -> None:
        self._run_forwarded_class("CuratedCorpusTests")

    def test_normalizer(self) -> None:
        self._run_forwarded_class("NormalizerTests")

    def test_obligation_auditor(self) -> None:
        self._run_forwarded_class("ObligationAuditorTests")

    def test_rolling_and_compare_runner(self) -> None:
        self._run_forwarded_class("RollingAndCompareRunnerTests")


_CI_LAUNCHER_TEST_MODULE = None


def _load_ci_launcher_test_module():
    global _CI_LAUNCHER_TEST_MODULE
    if _CI_LAUNCHER_TEST_MODULE is not None:
        return _CI_LAUNCHER_TEST_MODULE
    import importlib.util
    import pathlib

    target = (
        pathlib.Path(__file__).resolve().parents[1]
        / "governance"
        / "ci_launcher"
        / "test_oasis7_ci_launcher.py"
    )
    spec = importlib.util.spec_from_file_location("ci_launcher_harness_tests", target)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    _CI_LAUNCHER_TEST_MODULE = module
    return module


class CiLauncherHarnessTests(unittest.TestCase):
    def _run_forwarded_class(self, class_name: str) -> None:
        import io

        module = _load_ci_launcher_test_module()
        test_cls = getattr(module, class_name)
        suite = unittest.defaultTestLoader.loadTestsFromTestCase(test_cls)
        stream = io.StringIO()
        result = unittest.TextTestRunner(stream=stream, verbosity=1).run(suite)
        if not result.wasSuccessful():
            self.fail(f"{class_name} failed:\n{stream.getvalue()}")

    def test_cold_offline_bootstrap_and_vendoring(self) -> None:
        self._run_forwarded_class("ColdOfflineBootstrapAndVendoringTests")

    def test_warm_cache_and_prebuilt_fast_path(self) -> None:
        self._run_forwarded_class("WarmCacheAndPrebuiltFastPathTests")

    def test_security_and_integrity_rejection(self) -> None:
        self._run_forwarded_class("SecurityAndIntegrityRejectionTests")

    def test_release_admission_small_loop_drill(self) -> None:
        self._run_forwarded_class("ReleaseAdmissionSmallLoopDrillTests")


_CI_SHADOW_TEST_MODULE = None


def _load_ci_shadow_test_module():
    global _CI_SHADOW_TEST_MODULE
    if _CI_SHADOW_TEST_MODULE is not None:
        return _CI_SHADOW_TEST_MODULE
    import importlib.util
    import pathlib

    target = (
        pathlib.Path(__file__).resolve().parents[1]
        / "governance"
        / "ci_shadow"
        / "test_shadow_parity.py"
    )
    spec = importlib.util.spec_from_file_location("ci_shadow_parity_tests", target)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    _CI_SHADOW_TEST_MODULE = module
    return module


class CiShadowParityTests(unittest.TestCase):
    @classmethod
    def tearDownClass(cls) -> None:
        try:
            if _CI_SHADOW_TEST_MODULE is not None and hasattr(_CI_SHADOW_TEST_MODULE, "tearDownModule"):
                _CI_SHADOW_TEST_MODULE.tearDownModule()
        finally:
            super().tearDownClass()

    def _run_forwarded_class(self, class_name: str) -> None:
        import io

        module = _load_ci_shadow_test_module()
        test_cls = getattr(module, class_name)
        suite = unittest.defaultTestLoader.loadTestsFromTestCase(test_cls)
        stream = io.StringIO()
        result = unittest.TextTestRunner(stream=stream, verbosity=1).run(suite)
        if not result.wasSuccessful():
            self.fail(f"{class_name} failed:\n{stream.getvalue()}")

    def test_real_cold_bootstrap(self) -> None:
        self._run_forwarded_class("RealColdBootstrapTests")

    def test_full_ten_subcommand_shadow_parity(self) -> None:
        self._run_forwarded_class("FullTenSubcommandShadowParityTests")

    def test_real_engine_bidirectional_admission_drill(self) -> None:
        self._run_forwarded_class("RealEngineBidirectionalAdmissionDrillTests")

    def test_zero_business_literal_ast_audit(self) -> None:
        self._run_forwarded_class("ZeroBusinessLiteralAstAuditTests")


if __name__ == "__main__":
    unittest.main()
