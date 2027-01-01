#!/usr/bin/env python3
"""Build a Linux ECS server bundle, or assemble already compiled binaries."""
import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

# Manifest generation and packaging must not add files to the checkout.
sys.dont_write_bytecode = True

PACKAGES = {
    "chain_runtime": "oasis7_chain_entry",
    "game_launcher": "oasis7_launcher_backend",
    "session_worker": "oasis7_runtime_host",
    "game_client": "oasis7_game_client",
}
CORE = tuple(PACKAGES)
ALL = (*PACKAGES, "web", "skills")
PRESETS = {"ecs": (*CORE, "web", "skills"), "ecs-lite": CORE, "ecs-hosted": CORE, "full": ALL}
BINS = tuple("oasis7_" + name for name in CORE)
OPTIMIZATIONS = ("speed", "size")
UPDATER_SCRIPTS = (
    "ecs-preview-install.py",
    "ecs-preview-verify.py",
    "ecs-preview-update.py",
    "ecs_preview_update.py",
    "ecs_preview_release.py",
    "ecs_preview_health.py",
    "ecs_preview_compatibility.py",
    "package-ecs-skills.py",
)
# Top-level async HTTP/RPC/CLI orchestration, projection, and large state-record
# workspace crates (>180s LLVM time at opt-level=3 in run #51748083609, 87% of
# workspace CPU time). Keep all third-party dependencies (package."*") and all
# hot compute/crypto/WASM/storage/consensus/codec crates at opt-level=3.
ECS_ORCHESTRATION_OPT2_PACKAGES = (
    "oasis7_chain_entry",
    "oasis7_chain_execution_bridge",
    "oasis7_chain_node_lifecycle",
        "oasis7_chain_http_host",
    "oasis7_chain_node_ops",
    "oasis7_chain_runtime",
    "oasis7_client_api",
    "oasis7_game_client",
    "oasis7_launcher_backend",
    "oasis7_node",
    "oasis7_runtime",
    "oasis7_runtime_agent_host",
    "oasis7_runtime_host",
    "oasis7_runtime_world_host",
    "oasis7_world_projection",
    "oasis7_world_service",
    "oasis7_world_state",
    "oasis7_world_state_records",
)

ROOT = Path(__file__).resolve().parent.parent
spec = importlib.util.spec_from_file_location("ecs_skill_release", ROOT / "scripts/package-ecs-skills.py")
skills = importlib.util.module_from_spec(spec)
spec.loader.exec_module(skills)
compatibility_spec = importlib.util.spec_from_file_location("ecs_compatibility", ROOT / "scripts/ecs_preview_compatibility.py")
compatibility = importlib.util.module_from_spec(compatibility_spec)
compatibility_spec.loader.exec_module(compatibility)


def digest(path):
    h = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            h.update(block)
    return h.hexdigest()


def regular(path):
    if path.is_symlink() or not path.is_file() or not path.stat().st_size:
        raise ValueError(f"missing, empty or symbolic file: {path.name}")


def selection(profile, components=None):
    if profile != "custom":
        if profile not in PRESETS:
            raise ValueError("unknown ECS package profile")
        if components is not None and tuple(components) != PRESETS[profile]:
            raise ValueError("component list does not match preset")
        return PRESETS[profile]
    if not components or len(set(components)) != len(components) or set(components) - set(ALL):
        raise ValueError("custom requires a nonempty list of distinct known components")
    return tuple(name for name in ALL if name in components)


def dispatch_plan(inputs):
    profile = inputs["package_profile"]
    custom = None
    if profile == "custom":
        custom = [name for name in ALL if inputs["include_" + name] is True]
    selected = selection(profile, custom)
    optimization = inputs.get("native_optimization", "speed")
    if optimization not in OPTIMIZATIONS:
        raise ValueError("unknown native optimization")
    programs = [name for name in PACKAGES if name in selected]
    if optimization == "size" and not programs:
        raise ValueError("size optimization requires a native program")
    preview = optimization == "speed" and set(PRESETS["ecs"]).issubset(selected)
    if inputs["publish_preview"] and inputs.get("rollback_preview") and not inputs.get("retained_release"):
        raise ValueError("Preview rollback requires a retained release")
    if inputs["publish_preview"] and not preview:
        raise ValueError("Preview requires speed optimization, all four ECS programs, Web and Skills")
    standard = tuple(programs) == CORE and profile != "ecs-hosted" and optimization == "speed"
    return dict(components=",".join(selected), standard_programs=standard, native=bool(programs),
                web="web" in selected, smoke=set(CORE).issubset(selected), preview=preview)


def bazel_command(args, binaries, stage):
    if not binaries or len(set(binaries)) != len(binaries):
        raise ValueError("expected distinct native executables")
    if tuple(binaries) != ("cold_entry_probe",) and set(binaries) - set(BINS):
        raise ValueError("probe must be built separately from ECS binaries")
    command = [sys.executable, "-B", str(ROOT / "scripts/governance/bazel/ecs.py"), "build",
               "--bazel", args.bazel, "--jobs", str(args.jobs), "--optimization", args.native_optimization,
               "--output-dir", str(stage)]
    if args.package_profile == "ecs-hosted" and "cold_entry_probe" not in binaries:
        command.append("--hosted")
    for binary in binaries:
        command.extend(["--target", binary])
    return command


def build_bazel(args, binaries, stage):
    # Only an explicit program selection and package mode may affect this graph.
    # Never inspect target/ecs or accept a caller's compiler wrappers.
    env = {key: value for key, value in os.environ.items()
           if key not in {"OASIS7_ECS_VIEWER_MODE", "RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER",
                          "RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "CARGO_TARGET_DIR"}
           and not key.startswith(("AWS_", "R2_", "SCCACHE_"))}
    result = subprocess.run(bazel_command(args, binaries, stage), cwd=ROOT, env=env,
                            check=True, text=True, stdout=subprocess.PIPE)
    expected = {name: str(stage / name) for name in binaries}
    if (json.loads(result.stdout) != expected or stage.is_symlink() or not stage.is_dir()
            or {path.name for path in stage.iterdir()} != set(binaries)):
        raise ValueError("unexpected Bazel ECS output inventory")
    for name in binaries:
        path = stage / name
        regular(path)
        mode = path.stat().st_mode
        if not mode & 0o100 or mode & 0o7022 or not os.access(path, os.X_OK):
            raise ValueError(f"unsafe executable mode for {name}")


def check_viewer_mode(binary, hosted):
    # Check the installed binary, not an environment claim about its build.
    command = [str(binary.resolve()), "--supervised", "--help"]
    help_text = subprocess.check_output(command, text=True, timeout=10, env={"PATH": os.defpath})
    if ("Usage: oasis7_session_worker --supervised " not in help_text
            or ("ECS hosted Viewer requires authenticated World Service" in help_text) != hosted):
        raise ValueError(f"compiled Viewer mode does not match package for {binary.name}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("plan", "native", "cold-entry-probe", "assemble"))
    parser.add_argument("--package-profile", choices=(*PRESETS, "custom"), default="ecs")
    parser.add_argument("--native-optimization", choices=OPTIMIZATIONS, default="speed")
    parser.add_argument("--components", help="custom comma-separated selection: " + ",".join(ALL))
    parser.add_argument("--out", type=Path)
    parser.add_argument("--bazel", default="bazel", help="Bazel executable on PATH or absolute path")
    parser.add_argument("--jobs", type=int, choices=(1, 2, 4), default=4)
    parser.add_argument("--native", type=Path)
    parser.add_argument("--web", type=Path)
    args = parser.parse_args()
    if args.mode == "plan":
        try:
            plan = dispatch_plan(json.loads(os.environ["ECS_INPUTS"]))
        except (KeyError, ValueError) as error:
            parser.error(str(error))
        for key, value in plan.items():
            print(f"{key}={str(value).lower()}")
        return
    if not args.out:
        parser.error("--out is required")
    if args.mode == "cold-entry-probe":
        if args.out.exists() or args.out.is_symlink():
            raise FileExistsError(f"refusing to overwrite existing probe output: {args.out}")
        args.out.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=args.out.parent) as temp:
            stage = Path(temp).absolute() / "probe"
            build_bazel(args, ["cold_entry_probe"], stage)
            # Exclusive installation beside the final output. This helper is
            # passed only to the smoke job, never to package assembly.
            os.link(stage / "cold_entry_probe", args.out)
        return
    components = args.components.split(",") if args.components is not None else None
    try:
        selected = selection(args.package_profile, components)
    except ValueError as error:
        parser.error(str(error))
    bins = ["oasis7_" + name for name in PACKAGES if name in selected]
    compact = args.native_optimization == "size"
    if compact and not bins:
        parser.error("size optimization requires a native program")
    if args.mode == "assemble":
        if bool(args.native) != bool(bins) or bool(args.web) != ("web" in selected):
            parser.error("supply --native and --web exactly when selected")
    sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    identity = {"schema": 1, "source": sha, "profile": "ecs", "platform": "linux-x64", "binaries": bins,
                "package_profile": args.package_profile, "components": list(selected)}
    hosted = args.package_profile == "ecs-hosted"
    if compact:
        identity["native_optimization"] = "size"
    if hosted:
        identity["viewer_mode"] = "hosted"
    if args.mode == "native":
        if not bins:
            parser.error("native stage requires at least one executable")
        if args.out.exists() or args.out.is_symlink():
            raise FileExistsError(f"refusing to overwrite existing stage: {args.out}")
        args.out.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=args.out.parent) as temp:
            stage = Path(temp).absolute() / "native"
            build_bazel(args, bins, stage)
            files = {}
            for name in bins:
                source = stage / name
                if name == "oasis7_session_worker":
                    check_viewer_mode(source, hosted)
                files[name] = {"sha256": digest(source), "mode": source.stat().st_mode & 0o777}
            (stage / "native.json").write_text(json.dumps({**identity, "files": files}, indent=2) + "\n")
            stage.rename(args.out)
        return
    # Never merge a new package with stale output from another source.
    args.out.mkdir(parents=True, exist_ok=False)
    if bins:
        regular(args.native / "native.json")
        if args.native.is_symlink() or {path.name for path in args.native.iterdir()} != {"native.json", *bins}:
            raise ValueError("unexpected ECS native stage inventory")
        stage = json.loads((args.native / "native.json").read_text())
        if stage.get("native_optimization", "speed") != args.native_optimization:
            raise ValueError("native stage optimization mismatch")
        if stage.get("viewer_mode") != identity.get("viewer_mode"):
            raise ValueError("native stage Viewer identity mismatch")
        if any(stage.get(key) != value for key, value in identity.items()) or set(stage.get("files", {})) != set(bins):
            raise ValueError("native stage source or build identity mismatch")
        (args.out / "bin").mkdir()
        for name in bins:
            source = args.native / name
            regular(source)
            if (stage["files"][name] != {"sha256": digest(source), "mode": source.stat().st_mode & 0o777}
                    or not os.access(source, os.X_OK) or source.stat().st_mode & 0o7022):
                raise ValueError("native stage binary mismatch")
            shutil.copy2(source, args.out / "bin" / name)
    if "web" in selected:
        regular(args.web / "index.html")
        if (args.web / "skills").exists():
            raise ValueError("Web stage contains ECS-owned skills")
        for path in args.web.rglob("*"):
            if path.is_symlink() or not (path.is_file() or path.is_dir()):
                raise ValueError("unsupported Web payload file")
        # Validate the extracted canonical delivery inventory before adding ECS-owned skills.
        # The shared contract checks source fingerprint, required assets, retired
        # routes, symlinks and exact manifest membership, including compressed files.
        subprocess.check_call([
            "bash", "-c", 'set -euo pipefail; source "$1/scripts/viewer-web-dist-contract.sh"; viewer_web_dist_check_freshness "$1" "$2"',
            "ecs-web-contract", str(ROOT), str(args.web.resolve()),
        ], cwd=ROOT)
        shutil.copytree(args.web, args.out / "web-dist")
    if "skills" in selected:
        (args.out / "web-dist").mkdir(exist_ok=True)
        client_downloads = None
        if "game_client" in selected:
            client_bin = args.out / "bin/oasis7_game_client"
            regular(client_bin)
            client_downloads = {
                "linux-x64": {
                    "asset": skills.CLIENT_ASSET_LINUX_X64,
                    "url": skills.client_download_url(sha),
                    "bytes": client_bin.stat().st_size,
                    "sha256": digest(client_bin),
                }
            }
        skills.package(ROOT, sha, args.out / "web-dist", client_downloads=client_downloads)
    deployment = args.out / "deployment"
    deployment.mkdir()
    for name in UPDATER_SCRIPTS:
        source_script = ROOT / "scripts" / name
        regular(source_script)
        target_script = deployment / name
        shutil.copy2(source_script, target_script)
        target_script.chmod(source_script.stat().st_mode & 0o755)
    skill_release = deployment / "ecs-skill-release.py"
    shutil.copy2(ROOT / "scripts/package-ecs-skills.py", skill_release)
    skill_release.chmod((ROOT / "scripts/package-ecs-skills.py").stat().st_mode & 0o755)
    if set(PRESETS["ecs"]).issubset(selected):
        (args.out / "compatibility-inputs.json").write_text(json.dumps(compatibility.source_evidence(ROOT, sha), sort_keys=True) + "\n")
    build_info = f"source={sha}\nprofile=ecs\npackage_profile={args.package_profile}\nplatform=linux-x64\nkind=ecs-server\n"
    if compact:
        build_info += "native_optimization=size\n"
    (args.out / "BUILDINFO").write_text(build_info)
    (args.out / "manifest.json").write_text(json.dumps(identity, indent=2) + "\n")
    files = sorted(path for path in args.out.rglob("*") if path.is_file())
    (args.out / "SHA256SUMS").write_text("".join(f"{digest(path)}  {path.relative_to(args.out).as_posix()}\n" for path in files))


if __name__ == "__main__":
    main()
