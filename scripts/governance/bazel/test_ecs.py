"""Offline build-graph contracts. Run with python3 -B scripts/governance/bazel/test_ecs.py."""
import ast
import json
from pathlib import Path
import tempfile
import unittest
from unittest import mock

import ecs
import ecs_host_edges as hosts


class LibraryInputs(unittest.TestCase):
    package = "crates/oasis7_client_api"
    owner = "viewer_auth.rs"
    leaf = "viewer_auth_tests.rs"
    guard = '#[cfg(test)]\n#[path = "viewer_auth_tests.rs"]\nmod tests;\n'

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.src = self.root / self.package / "src"
        self.src.mkdir(parents=True)
        (self.src / "lib.rs").write_text("pub mod viewer_auth;\n")
        (self.src / self.owner).write_text(self.guard)
        (self.src / self.leaf).write_text("#[test] fn check() {}\n")

    def excluded(self):
        return ecs.library_test_exclusions(self.root, self.package, "src/lib.rs")

    def library(self):
        # Execute the actual macro with a recording rule and Bazel's two
        # relevant glob forms. This covers the srcs / compile_data split,
        # including non-Rust resources and the existing bin exclusion.
        def glob(patterns, *, exclude, allow_empty=False):
            files = {f"src/{path.relative_to(self.src)}" for path in self.src.rglob("*")
                     if path.is_file() and not path.relative_to(self.src).is_relative_to("bin")}
            if patterns == ["src/**/*.rs"]:
                self.assertEqual(exclude[0], "src/bin/**")
                return sorted(f for f in files if f.endswith(".rs") and f not in exclude)
            self.assertEqual(patterns, ["src/**"])
            self.assertEqual(exclude, ["src/**/*.rs", "src/bin/**"])
            return sorted(f for f in files if not f.endswith(".rs"))

        def native_glob(patterns, **kwargs):
            if patterns == ["build.rs"]:
                return []
            return glob(patterns, **kwargs)

        rule = mock.Mock()
        module = dict(load=lambda *args: None, native=mock.Mock(glob=native_glob), rust_library=rule)
        exec((ecs.HERE / "ecs.bzl").read_text(), module)
        node = dict(name="oasis7_client_api", library="src/lib.rs", edition="2024", version="1",
                    features=[], opt="3", local={}, binaries={}, test_exclusions=self.excluded())
        module["ecs_crate"](node, dict(deps_by_platform={}, build_deps_by_platform={}, deps=[], aliases={}))
        return rule.call_args.kwargs

    def test_test_only_edits_preserve_production_inputs_but_shared_and_data_edits_do_not(self):
        def snapshot():
            rule = self.library()
            self.assertIn("//:config/chain-pos-defaults.env", rule["compile_data"])
            return {f: (self.src.parent / f).read_bytes()
                    for f in rule["srcs"] + rule["compile_data"] if f.startswith("src/")}

        for name in ("unknown_tests.rs", "tests.rs", "tests/production.rs", "tests/vector.bin",
                     "bin/program.rs", "bin/resource.txt"):
            path = self.src / name
            path.parent.mkdir(exist_ok=True)
            path.write_text("v1")
        before = snapshot()
        self.assertEqual(set(before), {"src/lib.rs", "src/viewer_auth.rs", "src/unknown_tests.rs",
                                       "src/tests.rs", "src/tests/production.rs", "src/tests/vector.bin"})
        (self.src / self.leaf).write_text('const DATA: &str = include_str!(env!("TEST_DATA"));\n')
        self.assertEqual(snapshot(), before)
        for path in before:
            with self.subTest(path=path):
                file = self.src.parent / path
                file.write_bytes(before[path] + b"\n")
                self.assertNotEqual(snapshot(), before)
                file.write_bytes(before[path])

    def test_changed_module_ownership_restores_the_file(self):
        for cfg in ("", "#[cfg(feature = \"test\")]\n", "#[cfg(not(test))]\n",
                    "#[cfg(any(test, unix))]\n", "#[cfg_attr(test, ignore)]\n"):
            with self.subTest(cfg=cfg):
                (self.src / self.owner).write_text(self.guard.replace("#[cfg(test)]\n", cfg))
                self.assertEqual(self.excluded(), [])

    def test_sharing_or_unknown_path_keeps_the_original_inputs(self):
        for reference in (
            'mod viewer_auth_tests;',
            '#[path = "viewer_auth_tests.rs"] mod shared;',
            '#[cfg_attr(unix, path = "viewer_auth_tests.rs")] mod shared;',
            '#[path = concat!("viewer_auth_", "tests.rs")] mod shared;',
            r'#[path = "viewer_auth_\x74ests.rs"] mod shared;',
            '#[path = "other.inc"] mod shared;',
            '#[path = "../other.rs"] mod shared;',
            'include!("other.rs");',
            'include_str!("viewer_auth_tests.rs")',
            'include_bytes!("../src/viewer_auth_tests.rs")',
            'include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/other"))',
            'include_bytes! { env!("DATA") }',
            'use std::include_str as read;',
        ):
            with self.subTest(reference=reference):
                (self.src / "shared.rs").write_text(reference)
                self.assertEqual(self.excluded(), [])
        (self.src / "shared.rs").write_text('include_bytes!("fixture.json")')
        self.assertEqual(self.excluded(), ["src/viewer_auth_tests.rs"])

    def test_lib_children_require_a_unique_guard_and_an_unambiguous_source_tree(self):
        package = "crates/oasis7_world_projection"
        src = self.root / package / "src"
        src.mkdir(parents=True)
        (src / "codec_tests.rs").write_text("#[test] fn codec() {}")
        guard = "#[cfg(test)]\nmod codec_tests;\n"

        def excluded():
            return ecs.library_test_exclusions(self.root, package, "src/lib.rs")

        parent = src / "lib.rs"
        parent.write_text(guard)
        self.assertEqual(excluded(), ["src/codec_tests.rs"])
        for other in (guard, "mod codec_tests;\n", 'include_str!("codec_tests.rs");\n'):
            with self.subTest(other=other):
                parent.write_text(guard + other)
                self.assertEqual(excluded(), [])
        parent.write_text(guard)
        (src / "unknown.rs").write_bytes(b"\xff")
        self.assertEqual(excluded(), [])

    def test_recheck_the_sources_of_a_shared_test(self):
        (self.src / "orthogonal_control.rs").write_text(
            self.guard.replace(self.leaf, "orthogonal_control_tests.rs"))
        (self.src / "orthogonal_control_tests.rs").write_text('include_str!("viewer_auth_tests.rs")')
        self.assertEqual(len(self.excluded()), 2)
        (self.src / "shared.rs").write_text("mod orthogonal_control_tests;")
        self.assertEqual(self.excluded(), [])

    def test_nested_tests_follow_ownership_and_shared_references(self):
        package = "crates/oasis7_game_client_dev_test"
        src = self.root / package / "src"
        src.mkdir(parents=True)
        owner = src / "account_service_identity.rs"
        parent = src / "account_service_identity_tests.rs"
        child = src / "account_service_cutover_tests.rs"
        guard = self.guard.replace(self.leaf, parent.name)
        edge = f'#[path = "{child.name}"]\nmod cutover;\n'
        owner.write_text(guard)
        parent.write_text(edge)
        child.write_text("#[test] fn check() {}")
        shared = src / "lib.rs"
        shared.write_text("mod account_service_identity;")

        def excluded():
            return set(ecs.library_test_exclusions(self.root, package, "src/lib.rs"))

        both = {"src/" + path.name for path in (parent, child)}
        self.assertEqual(excluded(), both)
        child.write_text('include_str!(env!("TEST_DATA"))')
        self.assertEqual(excluded(), both)
        child.write_text("#[test] fn updated() {}")
        for declaration in ("", edge * 2, edge.replace("mod cutover;", "mod other;")):
            with self.subTest(declaration=declaration):
                parent.write_text(declaration)
                self.assertEqual(excluded(), {"src/" + parent.name})
        parent.write_text(edge)
        owner.write_text(guard.replace("#[cfg(test)]", "#[cfg(unix)]"))
        self.assertEqual(excluded(), set())
        owner.write_text(guard)
        shared.write_text(f'mod {child.stem};')
        self.assertEqual(excluded(), {"src/" + parent.name})
        shared.write_text(f'mod {parent.stem};')
        self.assertEqual(excluded(), set())
        shared.write_text('include!("generated.rs");')
        self.assertEqual(excluded(), set())

    def test_build_scripts_links_unknown_packages_and_alternate_roots_are_unchanged(self):
        self.assertEqual(ecs.library_test_exclusions(self.root, self.package, "src/custom.rs"), [])
        self.assertEqual(ecs.library_test_exclusions(self.root, "vendor/example", "src/lib.rs"), [])
        build = self.src.parent / "build.rs"
        build.write_text("fn main() {}")
        self.assertEqual(self.excluded(), [])
        build.unlink()
        (self.src / "alias.rs").symlink_to(self.src / self.leaf)
        self.assertEqual(self.excluded(), [])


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

    def test_chain_binary_uses_a_separate_package_without_duplicating_the_host(self):
        name = "oasis7_chain_runtime"
        owner = "crates/oasis7_chain_entry"
        self.assertEqual(self.targets[name], "//" + owner + ":" + name)
        for hosted in (False, True):
            entry = self.node(owner, hosted=hosted)
            host = self.node("crates/" + name, hosted=hosted)
            self.assertEqual(entry["local"][name], "crates/" + name)
            self.assertEqual(host["binaries"], {})
            self.assertEqual(host["library"], "src/lib.rs")
            self.assertTrue({"default", "wasmtime", "node-libp2p"} <= set(host["features"]))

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

    def test_reviewed_tests_remain_available_outside_both_production_graphs(self):
        for package, modules in ecs._TEST_MODULES.items():
            expected = sorted("src/" + Path(parent).with_name(filename).as_posix()
                              for parent, filename, *_ in modules)
            for hosted in (False, True):
                with self.subTest(package=package, hosted=hosted):
                    self.assertEqual(self.node(package, hosted=hosted)["test_exclusions"], expected)
                    for path in expected:
                        staged = (self.hosted if hosted else self.out) / package / path
                        self.assertEqual(staged.resolve(strict=True), ecs.ROOT / package / path)
        # Name alone is insufficient: this support module has other users.
        self.assertNotIn("src/world_service_test_profile.rs",
                         self.node("crates/oasis7_game_client_formal")["test_exclusions"])

    def test_quote_changes_stop_before_shared_state_and_projection(self):
        # Resolve Cargo aliases to paths in the actual BUILD inputs. Direct
        # dependency names miss transitive edges via the formal proof reader.
        gateway = "crates/oasis7_client_gateway"
        protected = {"crates/oasis7_" + name for name in (
            "chain_runtime", "runtime_host", "world_service",
            "client_api", "task_read_api", "game_client_formal", "game_client_formal_verifier", "world_projection",
            "world_state", "world_state_records", "world_state_effects",
            "world_state_owned_graph",
            "world_state_publications",
            "world_state_rules",
        )}
        consumers = {"crates/oasis7_" + name for name in (
            "game_client", "launcher_backend", "chain_entry",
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

    def test_read_contract_has_no_gateway_or_host_dependency(self):
        for hosted in (False, True):
            with self.subTest(hosted=hosted):
                port = "crates/oasis7_task_read_api"
                self.assertEqual(set(self.node(port, hosted=hosted)["local"].values()), {
                    "crates/oasis7_agent_api", "crates/oasis7_client_api",
                })
                for consumer in ("chain_runtime", "client_gateway"):
                    self.assertIn(port, self.node("crates/oasis7_" + consumer,
                                                  hosted=hosted)["local"].values())

    def test_gateway_assembly_belongs_to_the_native_entry_only(self):
        gateway = "oasis7_client_gateway"
        native = 'cfg(not(target_arch = "wasm32"))'

        def declarations(owner):
            doc = ecs.manifest(ecs.ROOT / "crates" / owner / "Cargo.toml")
            return {(cfg, kind, alias): spec["path"]
                    for cfg, section in [("", doc), *doc.get("target", {}).items()]
                    for kind in (*ecs.SECTIONS, "dev-dependencies")
                    for alias, spec in section.get(kind, {}).items()
                    if isinstance(spec, dict) and spec.get("package", alias) == gateway}

        self.assertEqual(declarations("oasis7_chain_entry"),
                         {(native, "dependencies", gateway): "../" + gateway})
        self.assertEqual(declarations("oasis7_chain_runtime"),
                         {(native, "dev-dependencies", gateway): "../" + gateway})
        for hosted in (False, True):
            host = self.node("crates/oasis7_chain_runtime", hosted=hosted)
            self.assertEqual(host["local"]["oasis7_client_api"], "crates/oasis7_client_api")
            entry = self.node("crates/oasis7_chain_entry", hosted=hosted)
            self.assertEqual(entry["local"][gateway], "crates/" + gateway)

    def test_host_sdk_declarations_are_limited_to_reviewed_test_consumers(self):
        # The selected Linux graph cannot see dormant optional dependencies,
        # other targets, or test-only edges. Check these declarations before
        # feature selection, keeping the exceptions local to each test owner.
        workspace = ecs.manifest(ecs.ROOT / "Cargo.toml")["workspace"]
        native = 'cfg(not(target_arch = "wasm32"))'
        clients = {"oasis7_client_gateway", "oasis7_game_client", "oasis7_game_client_dev_test", "oasis7_game_client_identity", "oasis7_game_client_sdk"}
        reviewed = {
            "oasis7_chain_runtime": ("#11322", {(native, "oasis7_client_gateway"), (native, "oasis7_game_client_sdk")}),
            "oasis7_runtime_host": ("#11321", set()),
            "oasis7_world_service": ("#11320", {("", "oasis7_game_client_sdk")}),
        }

        def check(doc):
            owner = doc["package"]["name"]
            issue, allowed = reviewed[owner]
            for cfg, section in [("", doc), *doc.get("target", {}).items()]:
                for kind in (*ecs.SECTIONS, "dev-dependencies"):
                    for alias, raw in section.get(kind, {}).items():
                        spec = ecs.dependency(raw)
                        base = ecs.ROOT / "crates" / owner
                        if spec.get("workspace"):
                            spec = ecs.dependency(workspace["dependencies"][alias])
                            base = ecs.ROOT
                        package = spec.get("package", alias)
                        if package not in clients:
                            continue
                        if (kind == "dev-dependencies" and (cfg, package) in allowed
                                and alias == package and "path" in spec
                                and (base / spec["path"]).resolve() == ecs.ROOT / "crates" / package):
                            continue
                        self.fail(f"{issue} {owner} -> {package} ({kind}, {cfg or 'all'}, {alias})")

        for owner in reviewed:
            with self.subTest(owner=owner):
                check(ecs.manifest(ecs.ROOT / "crates" / owner / "Cargo.toml"))

        # An otherwise valid test exception must not apply to another
        # host, another target, an alias, or an unselected production edge.
        for host, cfg, kind, alias, client in (
            ("chain_runtime", native, "dependencies", "game_client", "game_client"),
            ("chain_runtime", native, "build-dependencies", "builder", "client_gateway"),
            ("chain_runtime", "", "dev-dependencies", "client_gateway", "client_gateway"),
            ("runtime_host", "cfg(windows)", "dependencies", "reader", "client_gateway"),
            ("runtime_host", "", "dev-dependencies", "game_client", "game_client"),
            ("world_service", "", "dev-dependencies", "reader", "game_client"),
            ("world_service", "", "dev-dependencies", "client_gateway", "client_gateway"),
        ):
            with self.subTest(host=host, cfg=cfg, kind=kind, alias=alias):
                owner, package = "oasis7_" + host, "oasis7_" + client
                spec = dict(path="../" + package, package=package)
                if kind == "dependencies":
                    spec["optional"] = True
                section = {kind: {"oasis7_" + alias: spec}}
                doc = {"package": {"name": owner}}
                doc.update({"target": {cfg: section}} if cfg else section)
                with self.assertRaisesRegex(AssertionError, f"{reviewed[owner][0]} {owner} -> {package}"):
                    check(doc)

        # Resolve a workspace alias before deciding whether it names a client.
        inherited = dict(path="crates/oasis7_game_client_sdk", package="oasis7_game_client_sdk")
        with mock.patch.dict(workspace["dependencies"], test_port=inherited):
            with self.assertRaisesRegex(AssertionError, "#11320 oasis7_world_service -> oasis7_game_client_sdk"):
                check({"package": {"name": "oasis7_world_service"},
                       "dependencies": {"test_port": {"workspace": True}}})

        # A matching package name on a different path is not the reviewed
        # client, even for the same test owner and dependency kind.
        client = "oasis7_game_client_sdk"
        with mock.patch.dict(workspace["dependencies"], {client: inherited}):
            test = {"package": {"name": "oasis7_world_service"},
                    "dev-dependencies": {client: {"workspace": True}}}
            check(test)
            inherited["path"] = "vendor/oasis7_game_client_sdk"
            with self.assertRaisesRegex(AssertionError, "#11320 oasis7_world_service -> oasis7_game_client_sdk"):
                check(test)

    def test_native_task_clients_follow_harness_feature_selection(self):
        workspace = ecs.manifest(ecs.ROOT / "Cargo.toml")["workspace"]
        harness = ecs.manifest(ecs.ROOT / "crates/oasis7_agent_harness/Cargo.toml")
        clients = {"oasis7_client_api", "oasis7_game_client_sdk"}
        for requested in ([], ["default"], ["native-task-sdk"]):
            with self.subTest(requested=requested):
                features, edges = ecs.enabled_edges(harness, workspace, requested)
                packages = {spec.get("package", alias)
                            for (_, alias), spec in edges.items() if "path" in spec}
                self.assertTrue({"oasis7_agent_api", "oasis7_wasm_abi"} <= packages)
                self.assertEqual("native-task-sdk" in features, bool(requested))
                self.assertEqual(packages & clients, clients if requested else set())

    def test_another_root_cannot_restore_native_tasks_to_sessions(self):
        # A separate dependency can re-enable defaults on the same Cargo
        # package even when the session itself opts out.
        original = ecs.manifest
        workspace = original(ecs.ROOT / "Cargo.toml")["workspace"]
        launcher = ecs.ROOT / "crates/oasis7_launcher_backend/Cargo.toml"
        session = ecs.ROOT / "crates/oasis7_runtime_host/Cargo.toml"
        harness = "crates/oasis7_agent_harness"
        extra = {"package": "oasis7_agent_harness", "path": "../oasis7_agent_harness"}

        def read(path):
            doc = original(path)
            if path == launcher:
                doc["dependencies"]["other_consumer"] = extra
            elif path == session:
                # Keep the fixture meaningful if sessions retire the harness.
                doc["dependencies"].setdefault("oasis7_agent_harness", {
                    "path": "../oasis7_agent_harness", "default-features": False})
            return doc

        with mock.patch.object(ecs, "manifest", side_effect=read):
            with mock.patch.dict(extra, {"default-features": False}):
                graph = ecs.production_graph(ecs.ROOT, workspace)
                self.assertNotIn("native-task-sdk", graph[harness]["features"])
                hosts.check(graph)

            for selection in (
                {},  # Cargo enables default features when the key is absent.
                {"default-features": True},
                {"default-features": False, "features": ["default"]},
                {"default-features": False, "features": ["native-task-sdk"]},
            ):
                with self.subTest(selection=selection), mock.patch.dict(extra, selection):
                    graph = ecs.production_graph(ecs.ROOT, workspace)
                    self.assertIn("native-task-sdk", graph[harness]["features"])
                    with self.assertRaisesRegex(
                            AssertionError, "runtime_host -> agent_harness -> game_client"):
                        hosts.check(graph)

    def test_host_routes_in_both_build_graphs(self):
        for hosted, root in ((False, self.out), (True, self.hosted)):
            with self.subTest(hosted=hosted):
                nodes = {path.parent.relative_to(root).as_posix():
                         self.node(path.parent.relative_to(root), hosted=hosted)
                         for area in ("crates", "vendor")
                         for path in (root / area).glob("*/BUILD.bazel")}
                hosts.check(nodes)
                for host, issue in (("chain_runtime", "#11322"), ("runtime_host", "#11321"),
                                    ("world_service", "#11320")):
                    deps = nodes["crates/oasis7_" + host]["local"]
                    for client in ("client_gateway", "game_client"):
                        with self.subTest(host=host, client=client):
                            with mock.patch.dict(deps, stable_reader="crates/oasis7_" + client):
                                with self.assertRaisesRegex(
                                        AssertionError, f"{issue}.*{host} -> {client}"):
                                    hosts.check(nodes)

    def test_protocol_dependency_direction_in_both_build_graphs(self):
        for hosted, root in ((False, self.out), (True, self.hosted)):
            nodes = {path.parent.relative_to(root).as_posix():
                     self.node(path.parent.relative_to(root), hosted=hosted)
                     for area in ("crates", "vendor")
                     for path in (root / area).glob("*/BUILD.bazel")}
            proto = "crates/oasis7_proto"
            abi = "crates/oasis7_wasm_abi"
            helper = "crates/oasis7_meter_helper"
            nodes[helper] = dict(name="oasis7_meter_helper", local={})
            nodes.setdefault(abi, dict(name="oasis7_wasm_abi", local={}))
            # A real consumer may share the pool. The protocol crate may
            # drop the ABI but must not acquire a reverse edge to policy.
            with mock.patch.dict(nodes[proto]["local"], clear=True):
                hosts.check(nodes)
            with mock.patch.dict(nodes[proto]["local"], renamed=helper):
                with self.assertRaisesRegex(AssertionError, "#11244 .*proto -> meter_helper"):
                    hosts.check(nodes)
            with mock.patch.dict(nodes[proto]["local"], stable=abi), self.subTest(hosted=hosted):
                with mock.patch.dict(nodes[abi]["local"], hidden=helper):
                    with self.assertRaisesRegex(AssertionError, "#11244 .*proto -> wasm_abi -> meter_helper"):
                        hosts.check(nodes)
            nodes[helper]["local"]["pool"] = proto
            with mock.patch.dict(nodes["crates/oasis7_runtime"]["local"], consumer=helper):
                hosts.check(nodes)
            for caller in ("wasm_executor", "agent_harness", "simulator"):
                with self.subTest(hosted=hosted, caller=caller):
                    name = "oasis7_" + caller
                    deps = nodes.setdefault("crates/" + name, dict(name=name, local={}))["local"]
                    with mock.patch.dict(deps, renamed=helper):
                        with self.assertRaisesRegex(AssertionError, f"#11244 .*{caller} -> meter_helper -> proto"):
                            hosts.check(nodes)

    def test_build_script_packages_stage_src_but_not_the_tests_directory(self):
        # Exercise the real macro with its build script present. The staged
        # workspace must not link tests/. Test modules still under src/ remain
        # inputs, including nested suites and files named *_tests.rs.
        for hosted, root in ((False, self.out), (True, self.hosted)):
            for name in ("proto", "runtime"):
                with self.subTest(hosted=hosted, name=name):
                    package = "crates/oasis7_" + name
                    staged = root / package
                    self.assertFalse((staged / "tests").exists())
                    self.assertFalse((staged / "tests").is_symlink())
                    self.assertTrue((staged / "build.rs").is_file())
                    node = self.node(package, hosted=hosted)
                    self.assertEqual(node["test_exclusions"], [])

                    def glob(patterns, **kwargs):
                        if patterns != ["build.rs"]:
                            self.assertEqual(kwargs["exclude"], {
                                "src/**/*.rs": ["src/bin/**"],
                                "src/**": ["src/**/*.rs", "src/bin/**"],
                            }[patterns[0]])
                        return patterns

                    library, build = mock.Mock(), mock.Mock()
                    module = dict(load=lambda *args: None, cargo_build_script=build,
                                  native=mock.Mock(glob=glob), rust_library=library)
                    exec((ecs.HERE / "ecs.bzl").read_text(), module)
                    external = dict(deps_by_platform={}, build_deps_by_platform={}, deps=[],
                                    build_deps=[], aliases={})
                    module["ecs_crate"](node, external)
                    library.assert_called_once()
                    build.assert_called_once()
                    self.assertEqual(library.call_args.kwargs["srcs"], ["src/**/*.rs"])
                    self.assertEqual(library.call_args.kwargs["compile_data"], ["src/**"])
                    self.assertIn(":build_script", library.call_args.kwargs["deps"])
                    script = build.call_args.kwargs
                    self.assertEqual(script["srcs"], ["build.rs"])
                    self.assertCountEqual(script["data"], ["Cargo.toml", "//:Cargo.lock", "//:Cargo.toml"])
                    self.assertEqual(script["compile_data"],
                                     ["//crates/oasis7_proto:build.rs"] if name == "runtime" else [])

    def test_alias_and_feature_selection_use_production_manifests(self):
        original = ecs.manifest
        package = "crates/oasis7_world_service"
        alias = "test_host_read_port"
        manifest = original(ecs.ROOT / package / "Cargo.toml")
        # Inject a consumer at the outer composition root. The fixture must
        # survive a rename or retirement of any existing host -> service edge.
        host_path = ecs.ROOT / "crates/oasis7_launcher_backend/Cargo.toml"
        host = original(host_path)
        host["dependencies"]["fixture_service"] = dict(
            path="../oasis7_world_service", package="oasis7_world_service")
        defaults = manifest.setdefault("features", {}).setdefault("default", [])
        target = manifest.setdefault("target", {})
        linux = target.setdefault('cfg(target_os = "linux")', {})
        spec = dict(path="../oasis7_client_gateway", package="oasis7_client_gateway")
        workspace = original(ecs.ROOT / "Cargo.toml")["workspace"]

        def project():
            def read(path):
                if path == ecs.ROOT / package / "Cargo.toml":
                    return manifest
                if path == host_path:
                    return host
                return original(path)

            with mock.patch.object(ecs, "manifest", side_effect=read):
                return ecs.production_graph(ecs.ROOT, workspace)

        linux["dev-dependencies"] = {alias: spec}
        manifest["target"]["cfg(windows)"] = {"dependencies": {alias: spec}}
        linux.setdefault("dependencies", {})[alias] = dict(spec, optional=True)
        graph = project()
        self.assertNotIn(alias, graph[package]["local"])
        hosts.check(graph)
        # Enable an optional alias through the default feature of a genuine
        # production consumer, without touching any dependency's source.
        for feature in (alias, "dep:" + alias):
            with self.subTest(feature=feature):
                defaults.append(feature)
                graph = project()
                self.assertEqual(graph[package]["local"][alias], "crates/oasis7_client_gateway")
                with self.assertRaisesRegex(AssertionError, "world_service -> client_gateway"):
                    hosts.check(graph)
                defaults.pop()
        linux["build-dependencies"] = {"builder": spec}
        with self.assertRaisesRegex(ValueError, "local build dependency"):
            project()

    def test_incomplete_or_cyclic_graphs_report_the_source_and_dependency(self):
        def node(name, dep):
            return dict(name="oasis7_" + name, local={"reader": "crates/oasis7_" + dep})

        graph = {"crates/oasis7_a": node("a", "b"), "crates/oasis7_b": node("b", "c")}
        with self.assertRaisesRegex(
                AssertionError, r"#11317 missing ECS dependency: b -> crates/oasis7_c \(alias reader\)"):
            hosts.check(graph)
        graph["crates/oasis7_c"] = node("c", "a")
        with self.assertRaisesRegex(AssertionError, r"#11317 ECS dependency cycle: a -> b -> c -> a"):
            hosts.check(graph)

    def test_new_paths_do_not_hide_behind_reviewed_edges(self):
        # The shortest path is legal. Of the remaining violations, report
        # the shortest one independent of declaration order.
        graph = {
            "host": {"sdk", "a", "z", "common"},
            "a": {"b"}, "b": {"common"}, "z": {"common"},
            "common": {"sdk"}, "sdk": set(),
        }
        allowed = {("host", "sdk"), ("host", "common"), ("common", "sdk")}
        self.assertEqual(
            hosts.first_violation(graph, {"host"}, {"sdk"}, allowed),
            ("host", "z", "common", "sdk"),
        )
        graph["host"] -= {"z", "a"}
        self.assertIsNone(hosts.first_violation(graph, {"host"}, {"sdk"}, allowed))
        # Source moves from one intermediate to another, with no change
        # in endpoint reachability, must still be visible.
        graph["host"] = {"sdk", "b"}
        self.assertEqual(
            hosts.first_violation(graph, {"host"}, {"sdk"}, allowed),
            ("host", "b", "common", "sdk"),
        )

    def test_providers_and_world_hosts_keep_separate_responsibilities(self):
        workspace = ecs.manifest(ecs.ROOT / "Cargo.toml")["workspace"]
        for root, forbidden in (
            ("task_read_api", "world_service"),
            ("provider_decision", "runtime"),
            ("provider_decision", "agent_harness"),
            ("runtime_world_host", "model_provider"),
            ("world_gameplay_projection", "game_client"),
        ):
            with self.subTest(root=root):
                graph = ecs.production_graph(ecs.ROOT, workspace)
                graph["crates/oasis7_" + root]["local"]["facade"] = "crates/oasis7_adapter"
                graph["crates/oasis7_adapter"] = dict(
                    name="oasis7_adapter", local={"contract": "crates/oasis7_" + forbidden})
                with self.assertRaisesRegex(
                        AssertionError, root + " -> adapter -> " + forbidden):
                    hosts.check(graph)

    def test_sdk_route_reports_both_host_and_intermediate_owners(self):
        workspace = ecs.manifest(ecs.ROOT / "Cargo.toml")["workspace"]
        for host, issue, helper in (
            ("chain_runtime", "#11322", "chain_node_ops"),
            ("runtime_host", "#11321", "provider_decision"),
        ):
            with self.subTest(helper=helper):
                graph = ecs.production_graph(ecs.ROOT, workspace)
                graph["crates/oasis7_" + host]["local"]["fixture"] = "crates/oasis7_" + helper
                graph["crates/oasis7_" + helper]["local"]["sdk"] = "crates/oasis7_client_gateway"
                with self.assertRaisesRegex(
                        AssertionError,
                        f"{issue}, #11319 unreviewed SDK route: {host} -> {helper} -> client_gateway"):
                    hosts.check(graph)

    def test_macro_keeps_host_library_inputs_local(self):
        # Check the macro itself too. A direct label in compile_data or
        # deps could bypass the rendered local graph. The chain's exported
        # filegroup is intentionally an input of executable_image.
        def glob(patterns, **kwargs):
            if patterns == ["build.rs"]:
                return []
            return patterns

        library = mock.Mock()
        binary = mock.Mock()
        module = dict(load=lambda *args: None, native=mock.Mock(glob=glob),
                      rust_library=library, rust_binary=binary)
        exec((ecs.HERE / "ecs.bzl").read_text(), module)
        external = dict(deps_by_platform={}, build_deps_by_platform={}, deps=[], aliases={})
        for host in sorted(hosts.HOSTS):
            with self.subTest(host=host):
                node = self.node("crates/oasis7_" + host)
                library.reset_mock()
                binary.reset_mock()
                module["ecs_crate"](node, external)
                library.assert_called_once()
                result = library.call_args.kwargs
                local = ["//" + dep + ":lib" for dep in node["local"].values()]
                self.assertCountEqual(result["deps"], local)
                self.assertEqual(binary.call_count, len(node["binaries"]))
                for call in binary.call_args_list:
                    self.assertCountEqual(call.kwargs["deps"], local + [":lib"])
                self.assertEqual(result["srcs"], ["src/**/*.rs"])
                self.assertEqual(result["compile_data"], ["src/**"])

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
                     "crates/oasis7_chain_node_lifecycle/src/host/executable_image/mod.rs"]:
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
