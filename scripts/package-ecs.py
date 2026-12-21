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

# The native cache scans all source inputs. Helpers must not create producer-only
# __pycache__ files before cache_begin that a clean consumer cannot restore.
sys.dont_write_bytecode = True

PACKAGES = {
    "chain_runtime": "oasis7_chain_runtime",
    "game_launcher": "oasis7_launcher_backend",
    "local_server": "oasis7_chain_runtime",
    "game_client": "oasis7_game_client",
}
CORE = tuple(PACKAGES)
ALL = (*PACKAGES, "web", "skills")
PRESETS = {"ecs": (*CORE, "web", "skills"), "ecs-lite": CORE, "ecs-hosted": CORE, "full": ALL}
BINS = tuple("oasis7_" + name for name in CORE)
OPTIMIZATIONS = ("speed", "size")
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
    if inputs["canonical_only_web"] and "web" not in selected:
        raise ValueError("canonical_only_web requires Web")
    optimization = inputs.get("native_optimization", "speed")
    if optimization not in OPTIMIZATIONS:
        raise ValueError("unknown native optimization")
    programs = [name for name in PACKAGES if name in selected]
    if optimization == "size" and not programs:
        raise ValueError("size optimization requires a native program")
    preview = optimization == "speed" and set(PRESETS["ecs"]).issubset(selected) and not inputs["canonical_only_web"]
    if inputs["publish_preview"] and inputs.get("rollback_preview") and not inputs.get("retained_release"):
        raise ValueError("Preview rollback requires a retained release")
    if inputs["publish_preview"] and not preview:
        raise ValueError("Preview requires speed optimization, all four ECS programs, Web, Skills and non-canonical-only delivery")
    standard = tuple(programs) == CORE and profile != "ecs-hosted" and optimization == "speed"
    return dict(components=",".join(selected), standard_programs=standard, native=bool(programs),
                web="web" in selected, smoke=set(CORE).issubset(selected), preview=preview)


def cargo_command(selected, optimization="speed"):
    programs = [name for name in PACKAGES if name in selected]
    if not programs:
        raise ValueError("native stage requires at least one executable")
    command = ["cargo", "build", "--locked", "--timings", "--profile", "ecs"]
    if optimization == "size":
        # Apply size optimization only to workspace members in this invocation.
        command.extend(["--config", 'profile.ecs.opt-level="s"', "--config", 'profile.ecs.package."*".opt-level=3'])
    for package in dict.fromkeys(PACKAGES[name] for name in programs):
        command.extend(["-p", package])
    if "local_server" in programs:
        command.extend(["--features", "oasis7_chain_runtime/legacy-viewer-host"])
    for name in programs:
        command.extend(["--bin", "oasis7_" + name])
    return command


def check_viewer_mode(binary, hosted):
    # Inspect the built entrypoint. A Cargo [env] override must never relabel
    # a general Viewer as hosted, or a hosted bridge as a general Local Server.
    for profile in ("viewer", "viewer-bridge"):
        command = [str(binary.resolve()), f"--profile={profile}", "--help"]
        help_text = subprocess.check_output(command, text=True, timeout=10, env={"PATH": os.defpath})
        if (f"Usage: oasis7_local_server --profile={profile} " not in help_text
                or ("ECS hosted Viewer requires authenticated World Service" in help_text) != hosted):
            raise ValueError(f"compiled Viewer mode does not match package for {binary.name} ({profile})")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("plan", "native", "assemble"))
    parser.add_argument("--package-profile", choices=(*PRESETS, "custom"), default="ecs")
    parser.add_argument("--native-optimization", choices=OPTIMIZATIONS, default="speed")
    parser.add_argument("--components", help="custom comma-separated selection: " + ",".join(ALL))
    parser.add_argument("--out", type=Path)
    parser.add_argument("--cache-state", type=Path, help="optional complete workspace Cargo unit state outside checkout")
    parser.add_argument("--native", type=Path)
    parser.add_argument("--web", type=Path)
    parser.add_argument("--canonical-only", action="store_true", help="validate canonical-only Web delivery before assembly")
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
    components = args.components.split(",") if args.components is not None else None
    try:
        selected = selection(args.package_profile, components)
    except ValueError as error:
        parser.error(str(error))
    bins = ["oasis7_" + name for name in PACKAGES if name in selected]
    compact = args.native_optimization == "size"
    if compact and not bins:
        parser.error("size optimization requires a native program")
    if args.canonical_only and (args.mode != "assemble" or "web" not in selected):
        parser.error("--canonical-only requires assembly with Web")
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
    # Never merge a new package with stale output from another source.
    args.out.mkdir(parents=True, exist_ok=False)
    if args.mode == "native":
        env = dict(os.environ)
        env.pop("RUSTC_WRAPPER", None)
        # Do not inherit a caller's compile-time specialization in a normal
        # package (including Local Server, which embeds the Viewer entry).
        env.pop("OASIS7_ECS_VIEWER_MODE", None)
        if hosted:
            env["OASIS7_ECS_VIEWER_MODE"] = "hosted"
        command = cargo_command(selected, args.native_optimization)
        if args.cache_state and not hosted and not compact:
            spec = importlib.util.spec_from_file_location("ecs_cache", ROOT / "scripts/ci-ecs-cache.py")
            cache = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(cache)
            cache.build(command, env, args.cache_state)
        else:
            subprocess.run(command, cwd=ROOT, env=env, check=True)
        target = Path(env.get("CARGO_TARGET_DIR", ROOT / "target")) / "ecs"
        files = {}
        for name in bins:
            source = target / name
            regular(source)
            if name == "oasis7_local_server":
                check_viewer_mode(source, hosted)
            shutil.copy2(source, args.out / name)
            files[name] = {"sha256": digest(source), "mode": source.stat().st_mode & 0o777}
        (args.out / "native.json").write_text(json.dumps({**identity, "files": files}, indent=2) + "\n")
        return
    if bins:
        regular(args.native / "native.json")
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
            if stage["files"][name] != {"sha256": digest(source), "mode": source.stat().st_mode & 0o777} or not os.access(source, os.X_OK):
                raise ValueError("native stage binary mismatch")
            shutil.copy2(source, args.out / "bin" / name)
    if "web" in selected:
        regular(args.web / "index.html")
        if (args.web / "skills").exists():
            raise ValueError("Web stage contains ECS-owned skills")
        for path in args.web.rglob("*"):
            if path.is_symlink() or not (path.is_file() or path.is_dir()):
                raise ValueError("unsupported Web payload file")
        if args.canonical_only:
            # Validate the extracted delivery inventory before adding ECS-owned skills.
            # The shared contract checks source fingerprint, required assets, retired
            # routes, symlinks and exact manifest membership, including compressed files.
            subprocess.check_call([
                "bash", "-c", 'set -euo pipefail; source "$1/scripts/viewer-web-dist-contract.sh"; viewer_web_dist_check_freshness "$1" "$2" --canonical-only',
                "ecs-web-contract", str(ROOT), str(args.web.resolve()),
            ], cwd=ROOT)
        shutil.copytree(args.web, args.out / "web-dist")
    if "skills" in selected:
        (args.out / "web-dist").mkdir(exist_ok=True)
        skills.package(ROOT, sha, args.out / "web-dist")
    if "skills" in selected and "game_launcher" in selected:
        (args.out / "deployment").mkdir()
        shutil.copy2(ROOT / "scripts/package-ecs-skills.py", args.out / "deployment/ecs-skill-release.py")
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
