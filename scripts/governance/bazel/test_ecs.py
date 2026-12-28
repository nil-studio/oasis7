"""Offline build-graph contracts. Run with python3 -B scripts/governance/bazel/test_ecs.py."""
import ast
import json
from pathlib import Path
import tempfile
import unittest
from unittest import mock

import ecs


class ProductionGraph(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.temp = tempfile.TemporaryDirectory()
        cls.root = Path(cls.temp.name)
        cls.out = cls.root / "general"
        cls.hosted = cls.root / "hosted"
        cls.targets = ecs.prepare(ecs.ROOT, cls.out)
        ecs.prepare(ecs.ROOT, cls.hosted, hosted=True, optimization="size")

    @classmethod
    def tearDownClass(cls):
        cls.temp.cleanup()

    def node(self, package, *, hosted=False):
        out = self.hosted if hosted else self.out
        rendered = (out / package / "BUILD.bazel").read_text()
        return json.loads(rendered.split("ecs_crate(")[1].split(", crate_data()")[0])

    def test_all_programs_and_probe_are_real_binary_roots(self):
        self.assertEqual(set(self.targets), ecs.TARGETS)
        for binary, label in self.targets.items():
            path, target = label[2:].split(":")
            self.assertEqual(binary, target)
            entry = self.node(path)["binaries"][binary]
            self.assertEqual((self.out / path / entry).resolve(), ecs.ROOT / path / entry)
        self.assertEqual(self.node("crates/oasis7_launcher_backend")["library"], "")

    def test_profiles_only_change_declared_fields(self):
        for path in sorted((self.out / "crates").iterdir()):
            package = path.relative_to(self.out)
            left = self.node(package)
            right = self.node(package, hosted=True)
            self.assertEqual(left.pop("hosted"), 0)
            self.assertEqual(right.pop("hosted"), int(path.name == "oasis7_hosted_access"))
            self.assertEqual(right.pop("opt"), "s")
            self.assertIn(left.pop("opt"), ("2", "3"))
            self.assertEqual(left, right)
            self.assertFalse(any(f.startswith(("test", "ci_")) for f in left["features"]))
        self.assertEqual(self.node("crates/oasis7_runtime")["opt"], "2")
        self.assertEqual(self.node("crates/oasis7_runtime")["features"], ["wasmtime"])
        self.assertEqual(self.node("crates/oasis7_node")["features"], ["libp2p"])
        self.assertIn("hosted-custody", self.node("crates/oasis7_game_client")["features"])

    def test_quote_changes_stop_before_shared_state_and_projection(self):
        # Resolve Cargo aliases to paths in the actual BUILD inputs. Direct
        # dependency names miss transitive edges via the formal proof reader.
        gateway = "crates/oasis7_client_gateway"
        protected = {"crates/oasis7_" + name for name in (
            "client_api", "game_client_formal", "world_projection",
            "world_state", "world_state_records", "world_state_effects",
            "world_state_owned_graph",
        )}
        consumers = {"crates/oasis7_" + name for name in (
            "game_client", "launcher_backend", "chain_runtime",
        )}

        def check(edges):
            self.assertTrue(protected | consumers | {gateway} <= edges.keys())
            affected = {gateway}
            while additions := {path for path, deps in edges.items()
                                if path not in affected and affected.intersection(deps)}:
                affected.update(additions)
            self.assertFalse(protected & affected, "quote dependency reached shared verification")
            self.assertTrue(consumers <= affected, "missing quote consumer")

        for hosted, root in ((False, self.out), (True, self.hosted)):
            with self.subTest(hosted=hosted):
                edges = {path.relative_to(root).as_posix():
                         set(self.node(path.relative_to(root), hosted=hosted)["local"].values())
                         for path in (root / "crates").iterdir()}
                check(edges)
                # Simulate the old leak via an intermediate transport package.
                leaked = {**edges, "intermediate": {gateway}}
                reader = "crates/oasis7_game_client_formal"
                leaked[reader] = edges[reader] | {"intermediate"}
                with self.assertRaisesRegex(AssertionError, "reached shared verification"):
                    check(leaked)

    def test_path_forks_do_not_alias_registry_crates(self):
        lock = ecs.manifest(self.out / "resolved/Cargo.lock")["package"]
        deps = self.node("crates/oasis7_world_service_orthogonal_blob")["local"]
        original = ecs.manifest(ecs.ROOT / "Cargo.lock")["package"]
        for name in ("rustls", "h2"):
            key = "bounded_" + name
            bounded = self.node(deps[key], hosted=True)
            self.assertEqual(bounded["name"], name)
            self.assertEqual(bounded["opt"], "3")
            expected = [p for p in original if p["name"] == name and "source" in p]
            registry = [p for p in lock if p["name"] == name]
            self.assertEqual(registry, expected)
            self.assertEqual([p["version"] for p in lock if p["name"] == key], [bounded["version"]])
        self.assertEqual(self.node(deps["bounded_rustls"])["features"], ["ring", "std"])

    def test_metadata_preserves_git_revisions_patches_aliases_and_input_paths(self):
        original = ecs.manifest(ecs.ROOT / "Cargo.toml")
        projection = self.out / "resolved"
        self.assertEqual(ecs.manifest(projection / "Cargo.toml")["patch"], original["patch"])
        for patch in original["patch"].values():
            for spec in patch.values():
                self.assertEqual((projection / spec["path"]).resolve(), ecs.ROOT / spec["path"])
        net = ecs.manifest(projection / "oasis7_net/Cargo.toml")
        source = ecs.manifest(ecs.ROOT / "crates/oasis7_net/Cargo.toml")
        git = next(block["dependencies"]["libp2p"] for block in [source, *source["target"].values()]
                   if "libp2p" in block.get("dependencies", {}))
        self.assertEqual(net["dependencies"]["libp2p"]["rev"], git["rev"])
        proto = ecs.manifest(projection / "oasis7_proto/Cargo.toml")
        self.assertEqual(proto["dependencies"]["serde_cbor"]["package"], "serde_cbor_2")
        self.assertNotIn("dev-dependencies", proto)
        for name in ["Cargo.lock", "Cargo.toml", "config/chain-pos-defaults.env",
                     "crates/oasis7_agent_api/protocol_codegen/rust_components/ReadError.schema.json",
                     "crates/oasis7_simulator/scenarios/minimal.json",
                     "crates/oasis7_chain_runtime/src/host/executable_image/mod.rs"]:
            self.assertTrue((self.out / name).is_file())
            self.assertEqual((self.out / name).resolve(), ecs.ROOT / name)

    def test_refuse_unknown_linux_predicates_and_implicit_missing_features(self):
        with self.assertRaisesRegex(ValueError, "target predicate"):
            ecs.linux_dependencies({"target": {"cfg(future)": {"dependencies": {"new": "1"}}}}, {})
        with self.assertRaisesRegex(ValueError, "unknown feature"):
            ecs.enabled_edges({"package": {"name": "a"}}, {}, {"missing"})

    def test_native_build_exceptions_match_the_locked_dependencies(self):
        # A version bump requires rechecking the system header and compiler contracts.
        module = ast.parse((self.out / "MODULE.bazel").read_text())
        overrides = [dict((arg.arg, ast.literal_eval(arg.value)) for arg in call.keywords)
                     for call in ast.walk(module) if isinstance(call, ast.Call)
                     and ast.unparse(call.func) == "crate.annotation"]
        packages = ecs.manifest(self.out / "resolved/Cargo.lock")["package"]
        for name in ("aws-lc-sys", "openssl-sys", "libsqlite3-sys"):
            pins = {item["version"] for item in packages if item["name"] == name}
            rule, = [item for item in overrides if item["crate"] == name]
            self.assertEqual(pins, {rule["version"]})
            self.assertEqual(rule["repositories"], ["crates"])
            if name == "libsqlite3-sys":
                self.assertEqual(rule["patches"], ["//:libsqlite3-sys.patch"])
                self.assertTrue((self.out / "libsqlite3-sys.patch").is_file())
            if name == "aws-lc-sys":
                self.assertEqual(rule["build_script_tools"], ["//:aws_lc_cc"])
                self.assertIn("CC_x86_64_unknown_linux_gnu", rule["build_script_env"])
        self.assertEqual([item["crate"] for item in overrides
                          if item.get("allow_build_script_to_detect_nonhermetic_paths")], ["openssl-sys"])

    def test_selected_program_does_not_recompute_capabilities(self):
        for target in ecs.TARGETS:
            label = self.targets[target]
            command = ecs.bazel_args("build", [label])
            self.assertEqual(command[-1], label)
            self.assertIn("--lockfile_mode=error", command)
            self.assertIn("--jobs=2", command)
        self.assertIn("--lockfile_mode=update", ecs.bazel_args("lock", list(self.targets.values())))
        for request, actual in [(1, 1), (2, 2), (4, 2)]:
            self.assertIn(f"--jobs={actual}", ecs.bazel_args("build", [label], jobs=request))

    def test_export_rejects_aliases_and_wrong_linker_without_partial_delivery(self):
        base = self.root / "bazel"
        bin_root = base / "execroot/_main/bazel-out/k8-opt/bin"
        src = bin_root / "crates/oasis7_game_client"
        src.mkdir(parents=True)
        (self.out / "bazel-bin").symlink_to(bin_root, target_is_directory=True)
        output = self.root / "delivery"
        binary = src / ecs.PROBE
        target = {ecs.PROBE: self.targets[ecs.PROBE]}
        binary.symlink_to(ecs.ROOT / "Cargo.toml")
        with self.assertRaisesRegex(ValueError, "unexpected executable"):
            ecs.export_outputs(self.out, base, target, output)
        self.assertFalse(output.exists())
        binary.unlink()
        binary.write_bytes(b"binary")
        for mode in (0o777, 0o775, 0o4755, 0o2755, 0o1755):
            binary.chmod(mode)
            with self.subTest(mode=oct(mode)), self.assertRaisesRegex(ValueError, "unsafe executable"):
                ecs.export_outputs(self.out, base, target, output)
            self.assertFalse(output.exists())
        binary.chmod(0o755)
        with mock.patch.object(ecs.subprocess, "check_output", return_value="lld"):
            with self.assertRaisesRegex(ValueError, "pinned mold"):
                ecs.export_outputs(self.out, base, target, output)
        self.assertFalse(output.exists())
        with mock.patch.object(ecs.subprocess, "check_output", return_value="mold 3.0.0 (verified)"):
            result = ecs.export_outputs(self.out, base, target, output)
        self.assertEqual(result, {ecs.PROBE: str(output / ecs.PROBE)})
        self.assertEqual((output / ecs.PROBE).read_bytes(), b"binary")
        with self.assertRaisesRegex(ValueError, "must be new"):
            ecs.export_outputs(self.out, base, target, output)
        with self.assertRaisesRegex(ValueError, "bin root"):
            ecs.export_outputs(self.out, self.root / "other", target, output)



if __name__ == "__main__":
    unittest.main()
