#!/usr/bin/env python3
"""Materialize the Linux ECS Bazel workspace from the checked-in Cargo manifests.

Only the four production roots participate in feature unification. Cargo test
features and optional CI-only aliases must not leak into shipping binaries.
Third-party resolution (including build scripts) belongs to rules_rs. Its hub
keys are name + version, so the two bounded path forks are first-party targets.
"""
from __future__ import annotations

import argparse
import collections
import fcntl
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time
import tomllib

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
TRIPLE = "x86_64-unknown-linux-gnu"
ROOTS = {
    "oasis7_chain_entry": ("oasis7_chain_runtime", {"node-libp2p", "wasmtime", "oasis7_chain_runtime/default", "oasis7_chain_http_host/default"}),
    "oasis7_runtime_host": ("oasis7_session_worker", set()),
    "oasis7_launcher_backend": ("oasis7_game_launcher", {"hosted-custody"}),
    "oasis7_game_client": ("oasis7_game_client", {"hosted-custody"}),
}
PROBE = "cold_entry_probe"
TARGETS = {name for name, _ in ROOTS.values()} | {PROBE}
SECTIONS = ("dependencies", "build-dependencies")
LINUX = {
    'cfg(not(target_arch = "wasm32"))', 'cfg(unix)', 'cfg(any(unix, windows))',
    'cfg(target_os = "linux")',
}
OTHER = {'cfg(target_arch = "wasm32")', 'cfg(windows)'}


def manifest(path):
    with path.open("rb") as source:
        return tomllib.load(source)


def table(value):
    if isinstance(value, dict):
        return "{" + ", ".join(json.dumps(k) + " = " + table(v) for k, v in value.items()) + "}"
    return json.dumps(value, ensure_ascii=False)


def dependency(spec):
    return {"version": spec} if isinstance(spec, str) else dict(spec)


def linux_dependencies(package, workspace):
    """Fail closed on new conditional syntax instead of ignoring a platform."""
    inputs = [package]
    for cfg, sections in package.get("target", {}).items():
        if cfg in LINUX:
            inputs.append(sections)
        elif cfg not in OTHER and any(sections.get(kind) for kind in SECTIONS):
            raise ValueError(f"unclassified ECS target predicate {cfg}")
    result = {}
    for sections in inputs:
        for kind in SECTIONS:
            for alias, raw in sections.get(kind, {}).items():
                spec = dependency(raw)
                features = set(spec.pop("features", []))
                if spec.pop("workspace", False):
                    inherited = dependency(workspace["dependencies"][alias])
                    features.update(inherited.pop("features", []))
                    spec = inherited | spec
                key = (kind, alias)
                if key in result:
                    old = result[key].copy()
                    features.update(old.pop("features", []))
                    if old != spec:
                        raise ValueError(f"conflicting target declarations for {alias}")
                result[key] = spec | {"features": sorted(features)}
    return result


def enabled_edges(package, workspace, enabled):
    """Project explicitly enabled production features onto normal/build edges."""
    deps = linux_dependencies(package, workspace)
    declared = package.get("features", {})
    optional = {key for (_, key), spec in deps.items() if spec.get("optional")}
    active = set()
    pending = list(enabled)
    features = set()
    forwarded = collections.defaultdict(set)
    while pending:
        feature = pending.pop()
        if feature.startswith("dep:"):
            active.add(feature[4:])
        elif "/" in feature:
            alias, name = feature.split("/", 1)
            if alias.endswith("?"):
                raise ValueError(f"weak forwarding needs explicit ECS review: {feature}")
            active.add(alias)
            forwarded[alias].add(name)
        elif feature not in features:
            if feature in declared:
                pending.extend(declared[feature])
            elif feature in optional:
                active.add(feature)
            else:
                raise ValueError(f"unknown feature {package['package']['name']}/{feature}")
            features.add(feature)
    unknown = active - {alias for _, alias in deps}
    if unknown:
        raise ValueError(f"missing dependency for {sorted(unknown)}")
    edges = {}
    for (kind, alias), spec in deps.items():
        if spec.pop("optional", False) and alias not in active:
            continue
        spec["features"] = sorted(set(spec["features"]) | forwarded[alias])
        edges[kind, alias] = spec
    return sorted(features), edges


def production_graph(root, workspace):
    members = {root / path for path in workspace["members"]}
    manifests = {path: manifest(path / "Cargo.toml") for path in members}
    seeds = collections.defaultdict(set)
    queue = collections.deque()
    for name, (_, capabilities) in ROOTS.items():
        path = root / "crates" / name
        declared = manifests[path].get("features", {})
        if set(declared.get("default", [])) != capabilities:
            raise ValueError(f"review changed ECS capabilities for {name}")
        if "default" in declared:
            seeds[path].add("default")
        queue.append(path)
    graph = {}
    while queue:
        path = queue.popleft()
        package = manifests[path]
        build = package["package"].get("build")
        if build not in (None, False, "build.rs") or (build is False and (path / "build.rs").exists()):
            raise ValueError(f"review custom build script at {path}")
        features, edges = enabled_edges(package, workspace, seeds[path])
        external = {kind: {} for kind in SECTIONS}
        local = {}
        for (kind, alias), spec in edges.items():
            if "path" not in spec:
                external[kind][alias] = spec
                continue
            dep = (path / spec["path"]).resolve()
            if kind != "dependencies":
                raise ValueError("local build dependency requires host configuration")
            if dep not in members:
                if dep.parent != root / "vendor" or alias not in {"bounded_h2", "bounded_rustls"}:
                    raise ValueError(f"unapproved external path {dep}")
                manifests[dep] = manifest(dep / "Cargo.toml")
            target = manifests[dep]
            if target["package"]["name"] != spec.get("package", alias):
                raise ValueError(f"package identity mismatch at {dep}")
            local[alias] = dep.relative_to(root).as_posix()
            required = set(spec["features"])
            if spec.get("default-features", True) and "default" in target.get("features", {}):
                required.add("default")
            if dep not in graph or not required.issubset(seeds[dep]):
                seeds[dep].update(required)
                if dep not in queue:
                    queue.append(dep)
        rel = path.relative_to(root).as_posix()
        graph[path] = dict(path=rel, name=package["package"]["name"],
                           version=package["package"]["version"],
                           edition=str(package["package"]["edition"]) if isinstance(
                               package["package"]["edition"], str) else workspace["package"]["edition"],
                           features=features, local=local, external=external,
                           library=package.get("lib", {}).get("path", "src/lib.rs")
                           if (path / package.get("lib", {}).get("path", "src/lib.rs")).is_file() else "")
    return {v["path"]: v for _, v in sorted(graph.items())}


def write_file(output, text):
    if not output.is_file() or output.read_text() != text:
        output.parent.mkdir(parents=True, exist_ok=True)
        output.write_text(text)


def project_cargo(root, target, graph, patches):
    """Give rules_rs only external normal/build dependencies.

    Each synthetic member describes one real member's external edges. It has
    no source code to compile. Lock entries for third parties keep the original
    source, checksums and dependency versions, including patches and git revs.
    """
    lock = manifest(root / "Cargo.lock")
    packages = lock["package"]
    local = {pkg["name"]: pkg for pkg in packages if "source" not in pkg}
    patch_names = {spec.get("package", name) for patch in patches.values() for name, spec in patch.items()}
    names = []
    selected = []
    for rel, node in graph.items():
        name = node["name"]
        key = "bounded_" + name if rel.startswith("vendor/") else name
        names.append(key)
        entry = local[name]
        if entry["version"] != node["version"]:
            raise ValueError(f"stale lock entry for {name}")
        spec = {"name": key, "version": node["version"], "edition": node["edition"]}
        lines = ["[package]"] + [f"{k} = {table(v)}" for k, v in spec.items()]
        deps = set()
        for kind, edges in node["external"].items():
            lines.append(f"[{kind}]")
            for alias, dep in sorted(edges.items()):
                actual = dep.get("package", alias)
                matches = [x for x in entry.get("dependencies", []) if x.split()[0] == actual]
                if not matches:
                    raise ValueError(f"{name} missing locked dependency {actual}")
                if "git" in dep:
                    expected = f"git+{dep['git']}?rev={dep['rev']}#{dep['rev']}"
                    if not any(p.get("source") == expected and p["name"] == actual for p in packages):
                        raise ValueError(f"unlocked git dependency {actual}")
                deps.update(matches)
                lines.append(f"{table(alias)} = {table(dep)}")
        write_file(target / key / "Cargo.toml", "\n".join(lines) + "\n")
        write_file(target / key / "src/lib.rs", "// Cargo metadata only.\n")
        selected.append({"name": key, "version": node["version"], "dependencies": sorted(deps)})
    lines = ["[workspace]", 'resolver = "2"', "members = " + table(sorted(names))]
    for source, patch in patches.items():
        lines.append(f"[patch.{table(source)}]")
        for name, value in patch.items():
            lines.append(f"{table(name)} = {table(value)}")
    write_file(target / "Cargo.toml", "\n".join(lines) + "\n")
    projected = [p for p in packages if p.get("source") or p["name"] in patch_names]
    # Cargo disambiguates a registry package with "(registry+...)" when
    # there is also a path package at the same version. The importer uses
    # name-version keys. Strip only the now-redundant, verified suffixes.
    normalized = {}
    for pkg in projected:
        if pkg.get("source") and pkg["name"] in local:
            short = pkg["name"] + " " + pkg["version"]
            normalized[short + " (" + pkg["source"] + ")"] = short
    lines = [f"version = {lock['version']}"]
    for pkg in selected + projected:
        if "dependencies" in pkg:
            pkg["dependencies"] = [normalized.get(x, x) for x in pkg["dependencies"]]
        lines.append("[[package]]")
        lines.extend(f"{k} = {table(v)}" for k, v in pkg.items())
    write_file(target / "Cargo.lock", "\n".join(lines) + "\n")


def link(source, dest):
    if dest.is_symlink() and dest.resolve() == source:
        return
    dest.symlink_to(source, target_is_directory=source.is_dir())


def package_policy(root):
    sys.dont_write_bytecode = True
    spec = importlib.util.spec_from_file_location("package_ecs", root / "scripts/package-ecs.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    if {v: "oasis7_" + k for k, v in module.PACKAGES.items()} != {k: v[0] for k, v in ROOTS.items()}:
        raise ValueError("ECS program selection differs from Bazel roots")
    return set(module.ECS_ORCHESTRATION_OPT2_PACKAGES)


# Reviewed edges relative to src/. Pairs require a direct test guard.
# Triples name a child of a previously isolated test module, in parent-first order.
# Only support exact sibling #[path] declarations and direct lib.rs children.
# This is not a convention for file names, or a parser for arbitrary Rust.
_TEST_MODULES = {
    "crates/oasis7_client_api": (
        ("consensus_action_wire_strict.rs", "consensus_action_wire_strict_tests.rs"),
        ("orthogonal_control.rs", "orthogonal_control_tests.rs"),
        ("orthogonal_response.rs", "orthogonal_response_tests.rs"),
        ("viewer_auth.rs", "viewer_auth_tests.rs"),
        ("world_service/formal_participant.rs", "formal_participant_tests.rs"),
        ("world_service/participant_binding.rs", "participant_binding_tests.rs"),
        ("world_service/resource_basis.rs", "resource_basis_tests.rs"),
        ("world_service/task_cleanup_v2.rs", "task_cleanup_v2_tests.rs"),
    ),
    "crates/oasis7_runtime_host": (("viewer/auth.rs", "auth_tests.rs"),),
    "crates/oasis7_game_client": (
        ("cold_entry.rs", "cold_entry_tests.rs"),
        ("self_entry.rs", "self_entry_tests.rs"),
        ("self_entry_tests.rs", "self_entry_goal_tests.rs", "goal_tests"),
        ("self_entry_tests.rs", "self_entry_reopen_tests.rs", "reopen_tests"),
        ("self_starter_grant.rs", "self_starter_grant_tests.rs"),
    ),
    "crates/oasis7_game_client_dev_test": (
        ("account_service_identity.rs", "account_service_identity_tests.rs"),
        ("account_service_identity_tests.rs", "account_service_cutover_tests.rs", "cutover"),
        ("dev_test_operations.rs", "dev_test_operations_tests.rs"),
        ("runtime_broker.rs", "runtime_broker_tests.rs"),
    ),
    "crates/oasis7_game_client_sdk": (
        ("device_client.rs", "device_client_tests.rs"),
        ("device_client_outcome.rs", "device_client_outcome_tests.rs"),
        ("executor_gateway.rs", "executor_gateway_tests.rs"),
        ("executor_gateway_tests.rs", "executor_gateway_test_fixture.rs", "fixture"),
        ("executor_gateway_tests.rs", "executor_gateway_deadline_and_transport_tests.rs", "deadline_and_transport_tests"),
        ("feedback.rs", "feedback_tests.rs"),
        ("orthogonal_native_client.rs", "orthogonal_native_client_tests.rs"),
        ("task_client.rs", "task_client_tests.rs"),
        ("task_original_view.rs", "task_original_view_tests.rs"),
    ),
    "crates/oasis7_game_client_identity": (
        ("entry_owner_client.rs", "entry_owner_client_tests.rs"),
        ("entry_owner_client_tests.rs", "starter_oc_wire_contract_tests.rs", "starter_oc_wire_contract_tests"),
        ("identity_client.rs", "identity_client_tests.rs"),
        ("native_blob_download.rs", "native_blob_download_tests.rs"),
        ("native_blob_download_tests.rs", "native_blob_download_tls_tests.rs", "tls"),
        ("native_blob_upload.rs", "native_blob_upload_tests.rs"),
        ("participant_client.rs", "participant_client_tests.rs"),
    ),
    "crates/oasis7_game_client_formal": (
        ("lib.rs", "transport_error_tests.rs"),
    ),
    "crates/oasis7_world_projection": (("lib.rs", "codec_tests.rs"),),
}


# Retain the full glob if an input can be assembled indirectly. Literal
# includes of data are fine: the additional name check below catches even a
# different path to the same module. include! can introduce further Rust.
_UNCERTAIN_SOURCE = re.compile(
    r'\binclude\b(?=\s*(?:!|/|as\b|[},;]))'
    r'|\binclude_(?:str|bytes)\b(?!\s*!\s*\(\s*"[^"\\]*"\s*,?\s*\))'
    r'|#\s*!?\s*\[\s*(?:/|path\b(?!\s*=\s*"[a-zA-Z0-9_/]+\.rs"))'
    r'|#\s*!?\s*\[\s*cfg_attr\b[^\]]*\bpath\b'
)


def library_test_exclusions(root, package, library):
    """Fail back to the existing srcs glob on unreviewed source layouts."""
    modules = _TEST_MODULES.get(package)
    crate = root / package
    if not modules or library != "src/lib.rs" or (crate / "build.rs").exists():
        return []
    src = crate / "src"
    if src.is_symlink():
        return []
    files = {}
    for path in src.rglob("*"):
        if path.is_symlink():
            return []
        if path.suffix == ".rs" and path.is_file():
            try:
                files[path.relative_to(src)] = path.read_text(encoding="utf-8")
            except UnicodeDecodeError:
                return []

    excluded = set()
    for owner, filename, *nested in modules:
        parent = Path(owner)
        child = parent.with_name(filename)
        if child not in files:
            continue
        if nested:
            # Keep this edge in the parent text. If a production reference
            # restores the parent, the fixed-point scan must restore its child.
            alias, = nested
            edge = f'#[path = "{filename}"]\nmod {alias};'
            content = files.get(parent, "")
            if parent in excluded and content.count(edge) == 1 and f"\n{edge}\n" in f"\n{content}\n":
                excluded.add(child)
            continue
        if owner == "lib.rs":
            declaration = f"mod {child.stem};"
        else:
            declaration = f'#[path = "{filename}"]\nmod tests;'
        guard = f"#[cfg(test)]\n{declaration}"
        content = files.get(parent, "")
        if content.count(guard) == 1 and ("\n" + guard + "\n") in ("\n" + content + "\n"):
            files[parent] = content.replace(guard, "")
            excluded.add(child)

    # Never let edits *inside* an isolated test body affect the production
    # target. If a file is shared, rescan it for references to other leaves.
    pending = files.keys() - excluded
    while pending and excluded:
        text = "\n".join(files[path] for path in pending)
        if _UNCERTAIN_SOURCE.search(text):
            return []
        pending = {path for path in excluded if path.stem in text}
        excluded.difference_update(pending)
    return sorted(f"src/{path.as_posix()}" for path in excluded)


def prepare(root, out, *, hosted=False, optimization="speed"):
    project = manifest(root / "Cargo.toml")
    channel = manifest(root / "rust-toolchain.toml")["toolchain"]["channel"]
    if f'version = "{channel}"' not in (HERE / "MODULE.bazel").read_text():
        raise ValueError("Bazel toolchain differs from rust-toolchain.toml")
    graph = production_graph(root, project["workspace"])
    opt2 = package_policy(root)
    out.mkdir(parents=True, exist_ok=True)
    for name in ("Cargo.toml", "Cargo.lock"):
        link(root / name, out / name)
    for name in (".bazelversion", "BUILD.bazel", "MODULE.bazel", "MODULE.bazel.lock", "ecs.bzl", "libsqlite3-sys.patch"):
        shutil.copyfile(HERE / name, out / name)
    (out / "config").mkdir(exist_ok=True)
    link(root / "config/chain-pos-defaults.env", out / "config/chain-pos-defaults.env")
    project_cargo(root, out / "resolved", graph, project["patch"])
    link(root / "vendor", out / "resolved/vendor")
    labels = {}
    for rel, node in graph.items():
        path = out / rel
        path.mkdir(parents=True, exist_ok=True)
        for source in ("Cargo.toml", "src", "build.rs"):
            if (root / rel / source).exists():
                link(root / rel / source, path / source)
        name = node["name"]
        if name == "oasis7_agent_api":
            link(root / rel / "protocol_codegen", path / "protocol_codegen")
        if name == "oasis7_simulator":
            link(root / rel / "scenarios", path / "scenarios")
        vendor = rel.startswith("vendor/")
        key = "bounded_" + name if vendor else name
        binaries = {}
        if name in ROOTS:
            binary = ROOTS[name][0]
            binaries[binary] = f"src/bin/{binary}.rs"
            if name == "oasis7_game_client":
                binaries[PROBE] = f"examples/{PROBE}.rs"
                link(root / rel / "examples", path / "examples")
        for binary, entry in binaries.items():
            if not (path / entry).is_file():
                raise ValueError(f"missing ECS executable {entry}")
            labels[binary] = f"//{rel}:{binary}"
        settings = {k: v for k, v in node.items() if k not in ("path", "external")}
        settings["binaries"] = binaries
        settings["test_exclusions"] = library_test_exclusions(root, rel, node["library"])
        settings["hosted"] = int(hosted and name == "oasis7_hosted_access")
        settings["opt"] = "3" if vendor else (
            "s" if optimization == "size" else "2" if name in opt2 else "3")
        write_file(path / "BUILD.bazel", (
            f'load("@crates//{key}:data.bzl", "crate_data")\n'
            'load("//:ecs.bzl", "ecs_crate")\n\n'
            f'ecs_crate({json.dumps(settings, sort_keys=True)}, crate_data())\n'
        ))
    return labels


def bazel_args(action, selected, *, jobs=2, bazel="bazel"):
    mode = "update" if action == "lock" else "error"
    verb = "cquery" if action == "lock" else action
    command = [bazel, "--batch", "--ignore_all_rc_files", "--host_jvm_args=-Xmx1024m",
               "--host_jvm_args=-XX:ActiveProcessorCount=2", "--host_jvm_args=-XX:+UseSerialGC"]
    command.extend([verb, "--lockfile_mode=" + mode])
    if verb != "query":
        # The two largest crates are separated by build_selected below.
        command.extend(["--compilation_mode=opt", f"--jobs={min(jobs, 2)}", "--nostamp"])
    if verb == "build":
        # Only the protected job provisions the private service network. Never
        # accept a URL, S3 credential or arbitrary Bazel flag from the caller.
        mode = os.environ.get("OASIS7_ECS_BAZEL_CACHE")
        if (mode in ("read", "write") and os.environ.get("GITHUB_JOB") == "native-trusted"
                and os.environ.get("GITHUB_REF") == "refs/heads/main"
                and os.environ.get("GITHUB_REF_PROTECTED") == "true"
                and os.environ.get("GITHUB_REPOSITORY") == "nil-studio/oasis7"):
            command.extend([
                "--remote_cache=grpc://bazelcache:9092", "--remote_timeout=20s",
                "--remote_retries=0", "--remote_max_connections=2",
                "--remote_download_outputs=all", "--remote_verify_downloads",
                "--remote_local_fallback", "--incompatible_remote_local_fallback_for_remote_cache",
                "--experimental_circuit_breaker_strategy=failure",
                "--noremote_cache_async",
                "--remote_upload_local_results=" + ("true" if mode == "write" else "false"),
            ])
        return command + selected
    return command + ["set(" + " ".join(selected) + ")"]


def export_outputs(out, base, selected, destination):
    # A successful exit alone is insufficient. Accept only this invocation's
    # explicitly requested default outputs under Bazel's dedicated output base.
    allowed = base / "execroot/_main/bazel-out"
    bin_root = (out / "bazel-bin").resolve(strict=True)
    if bin_root.parent.parent != allowed or bin_root.name != "bin":
        raise ValueError("unexpected Bazel bin root")
    destination = destination.absolute()
    if destination.exists() or destination.is_symlink():
        raise ValueError("ECS output directory must be new")
    with tempfile.TemporaryDirectory(dir=destination.parent) as stage:
        for binary, label in selected.items():
            package, target = label.removeprefix("//").split(":")
            path = bin_root / package / target
            if (target != binary or binary not in TARGETS or not path.is_relative_to(bin_root)
                    or path.resolve(strict=True) != path or not path.is_file()
                    or not os.access(path, os.X_OK)):
                raise ValueError(f"unexpected executable for {label}")
            mode = path.stat().st_mode
            if not mode & 0o100 or mode & 0o7022:
                raise ValueError(f"unsafe executable permissions for {label}")
            copied = Path(stage) / binary
            shutil.copy(path, copied)
            comment = subprocess.check_output(["readelf", "-p", ".comment", copied], text=True)
            if "mold 3.0.0 (" not in comment:
                raise ValueError(f"missing pinned mold signature for {binary}")
        Path(stage).rename(destination)
    return {name: str(destination / name) for name in selected}


def metrics_module():
    spec = importlib.util.spec_from_file_location("ecs_metrics", HERE / "ecs_metrics.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def build_counters(events):
    """Project only bounded numeric BuildMetrics. Never forward event data."""
    if not events.is_file() or events.is_symlink():
        return {}
    with events.open("rb") as stream:
        for line in stream:
            if b'"buildMetrics"' not in line:
                continue
            try:
                event = json.loads(line)
            except (ValueError, RecursionError):
                continue
            metrics = event.get("buildMetrics") if isinstance(event, dict) else None
            if not isinstance(metrics, dict):
                continue
            counts = {}
            for section, names in [
                ("actionSummary", ("actionsCreated", "actionsExecuted")),
                ("timingMetrics", ("cpuTimeInMs", "wallTimeInMs")),
            ]:
                if not isinstance(metrics.get(section), dict):
                    continue
                for name in names:
                    value = metrics[section].get(name)
                    # Protobuf JSON represents int64 fields as decimal strings.
                    if isinstance(value, str) and len(value) <= 19 and value.isascii() and value.isdecimal():
                        value = int(value)
                    if type(value) is int and 0 <= value < 2 ** 63:
                        counts[name] = value
            module = metrics_module()
            actions, timing = metrics.get("actionSummary"), metrics.get("timingMetrics")
            if isinstance(actions, dict) and isinstance(actions.get("runnerCount"), list):
                counts.update(module.runner_counts(actions["runnerCount"]))
            if isinstance(timing, dict):
                critical = module.duration_ms(timing.get("criticalPathTime"))
                if critical is not None:
                    counts["criticalPathMs"] = critical
            if counts:
                return counts
    return {}


def build_selected(out, selected, *, jobs, bazel):
    # The host and chain are independent roots. Their concurrent rustc
    # processes exhausted a 16 GiB runner. Keep the same output base and
    # configuration so the second invocation reuses shared actions.
    chain = "oasis7_chain_runtime"
    split = chain in selected and "oasis7_session_worker" in selected
    first = {name: label for name, label in selected.items() if not split or name != chain}
    command = bazel_args("build", list(first.values()), jobs=jobs, bazel=bazel)
    execute_build(command, out, first)
    if split:
        command = bazel_args("build", [selected[chain]], jobs=1, bazel=bazel)
        execute_build(command, out, {chain: selected[chain]}, chain_stage=True)


def execute_build(command, out, selected, *, chain_stage=False):
    reports = os.environ.get("OASIS7_ECS_REPORT_DIR")
    if not reports:
        subprocess.run(command, cwd=out, check=True, stdout=sys.stderr)
        return
    # Do not write the raw BEP into a workflow artifact directory, even on
    # failure. Its command lines, environment and diagnostics can be sensitive.
    with tempfile.TemporaryDirectory(dir=out.parent) as scratch:
        events = Path(scratch) / "events.jsonl"
        spawns = Path(scratch) / "spawns.json"
        started = time.monotonic_ns()
        result = subprocess.run([*command, "--noexecution_log_sort",
                                 f"--execution_log_json_file={spawns}",
                                 f"--build_event_json_file={events}"],
                                cwd=out, check=False, stdout=sys.stderr)
        summary = {"schema": 1, "exit_code": result.returncode, "targets": len(selected),
                   "elapsed_ms": (time.monotonic_ns() - started) // 1_000_000}
        try:
            try:
                summary.update(build_counters(events))
            except OSError:
                print("::warning::Could not read Bazel build metrics", file=sys.stderr)
            summary["scope"] = hashlib.sha256(json.dumps(sorted(selected)).encode()).hexdigest()
            summary["spawns"] = metrics_module().execution_summary(spawns, out)
            rows = summary["spawns"].pop("actions", None)
            if "--remote_cache=grpc://bazelcache:9092" in command:
                summary["remoteEnabled"] = 1
                print("ECS Bazel remote: " + json.dumps(summary, sort_keys=True), file=sys.stderr)
            if rows is not None:
                summary["spawns"]["actions"] = rows
            folder = Path(reports)
            if not folder.is_absolute() or folder.is_symlink() or not folder.is_dir():
                raise ValueError("invalid report path")
            name = "bazel-probe.json" if set(selected) == {PROBE} else "bazel-native.json"
            if chain_stage:
                name = "bazel-chain.json"
            with (folder / name).open("x", encoding="utf-8") as dest:
                json.dump(summary, dest, sort_keys=True)
        except Exception:
            # Optional instrumentation must never mask Bazel's exit code.
            print("::warning::Could not record Bazel build summary", file=sys.stderr)
        result.check_returncode()


def run_bazel(args, out, labels):
    if args.action == "check":
        print(json.dumps(labels, sort_keys=True))
        return
    version = (HERE / ".bazelversion").read_text().strip()
    actual = subprocess.check_output([args.bazel, "--version"], cwd=out, text=True).strip()
    if actual != "bazel " + version:
        raise ValueError(f"expected Bazel {version}, found {actual}")
    selected = {k: labels[k] for k in sorted(args.target or labels)}
    # Keep Bazel's external repositories outside the Cargo checkout. Placing
    # them below target/ makes Cargo mistake their manifests for members.
    if args.action == "build":
        build_selected(out, selected, jobs=args.jobs, bazel=args.bazel)
    else:
        command = bazel_args(args.action, list(selected.values()), jobs=args.jobs, bazel=args.bazel)
        subprocess.run(command, cwd=out, check=True)
    if args.action == "lock":
        # Only an explicit maintainer command changes the tracked module lock.
        shutil.copyfile(out / "MODULE.bazel.lock", HERE / "MODULE.bazel.lock")
    if args.action == "build":
        base = Path(subprocess.check_output(
            [args.bazel, "--batch", "--ignore_all_rc_files", "info", "--lockfile_mode=error", "output_base"],
            cwd=out, text=True,
        ).strip()).resolve(strict=True)
        outputs = export_outputs(out, base, selected, args.output_dir)
        print(json.dumps(outputs, sort_keys=True))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("check", "query", "cquery", "aquery", "build", "lock"))
    parser.add_argument("--hosted", action="store_true")
    parser.add_argument("--optimization", choices=("speed", "size"), default="speed")
    parser.add_argument("--target", choices=sorted(TARGETS), action="append")
    parser.add_argument("--bazel", default="bazel", help="Bazel executable on PATH or absolute path")
    parser.add_argument("--jobs", type=int, choices=(1, 2, 4), default=2)
    parser.add_argument("--output-dir", type=Path, help="New directory for built executables")
    args = parser.parse_args()
    if args.action == "build" and not args.output_dir:
        parser.error("build requires --output-dir")
    if args.action != "build" and args.output_dir:
        parser.error("--output-dir is only valid for build")
    if args.action == "lock" and args.target:
        parser.error("regenerate the lock with the full production target set")
    if args.action != "check" and (sys.platform != "linux" or os.uname().machine != "x86_64"):
        parser.error(f"ECS requires a native {TRIPLE} runner")
    state = ROOT / "target/ecs-bazel"
    for folder in [state.parent, state]:
        if folder.is_symlink():
            raise ValueError(f"refusing symbolic staging path {folder}")
        folder.mkdir(exist_ok=True)
    # Serialize this worktree only. Never follow a pre-existing link or reuse
    # stale metadata, and never clean a path outside our own generated tree.
    descriptor = os.open(state, os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        fcntl.flock(descriptor, fcntl.LOCK_EX)
        out = state / "workspace"
        marker = out / ".ecs-generated"
        if out.exists():
            if out.is_symlink() or not marker.is_file() or marker.is_symlink():
                raise ValueError(f"refusing to replace an unmanaged Bazel workspace {out}")
            shutil.rmtree(out)
        out.mkdir()
        marker.touch()
        labels = prepare(ROOT, out, hosted=args.hosted, optimization=args.optimization)
        run_bazel(args, out, labels)
    finally:
        os.close(descriptor)


if __name__ == "__main__":
    main()
