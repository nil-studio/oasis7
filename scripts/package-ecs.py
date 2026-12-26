#!/usr/bin/env python3
"""Build a Linux ECS server bundle, or assemble already compiled binaries."""
import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile

# The native cache scans all source inputs. Helpers must not create producer-only
# __pycache__ files before cache_begin that a clean consumer cannot restore.
sys.dont_write_bytecode = True

PACKAGES = {
    "chain_runtime": "oasis7_chain_runtime",
    "game_launcher": "oasis7_launcher_backend",
    "session_worker": "oasis7_runtime_host",
    "game_client": "oasis7_game_client",
}
CORE = tuple(PACKAGES)
ALL = (*PACKAGES, "web", "skills")
PRESETS = {"ecs": (*CORE, "web", "skills"), "ecs-lite": CORE, "ecs-hosted": CORE, "full": ALL}
BINS = tuple("oasis7_" + name for name in CORE)
OPTIMIZATIONS = ("speed", "size")
# Top-level async HTTP/RPC/CLI orchestration, projection, and large state-record
# workspace crates (>180s LLVM time at opt-level=3 in run #51748083609, 87% of
# workspace CPU time). Keep all third-party dependencies (package."*") and all
# hot compute/crypto/WASM/storage/consensus/codec crates at opt-level=3.
ECS_ORCHESTRATION_OPT2_PACKAGES = (
    "oasis7_chain_node_ops",
    "oasis7_chain_runtime",
    "oasis7_client_api",
    "oasis7_game_client",
    "oasis7_launcher_backend",
    "oasis7_node",
    "oasis7_runtime",
    "oasis7_runtime_host",
    "oasis7_runtime_world_host",
    "oasis7_world_projection",
    "oasis7_world_service",
    "oasis7_world_state",
    "oasis7_world_state_records",
)
# High-RSS workspace crates (>250s compile duration in #51748083609) bounded to
# at most 2 concurrent rustc processes (with light crates paused while 2 heavy
# crates overlap) so CARGO_BUILD_JOBS=4 saturates 4 vCPUs within 16 GB RAM.
ECS_HEAVY_RUSTC_PACKAGES = (
    "oasis7_chain_node_ops",
    "oasis7_chain_runtime",
    "oasis7_client_api",
    "oasis7_game_client",
    "oasis7_launcher_backend",
    "oasis7_runtime_host",
    "oasis7_runtime",
    "oasis7_runtime_world_host",
    "oasis7_world_projection",
    "oasis7_world_service",
    "oasis7_world_state",
    "oasis7_world_state_records",
)
_ECS_RUSTC_GATE_SCRIPT = r"""#!/bin/bash
set -euo pipefail
compiler=${1:?missing Rust compiler}
shift
if [[ -z "${CARGO_PKG_NAME:-}" ]]; then
    exec "$compiler" "$@"
fi
crate_name=
for arg in "$@"; do
    case "$arg" in
        --crate-name) crate_name=pending ;;
        --crate-name=*) crate_name=${arg#*=} ;;
        *) if [[ "$crate_name" == pending ]]; then crate_name=$arg; fi ;;
    esac
done
if [[ -z "$crate_name" || "$crate_name" == "___" || "$crate_name" == "build_script_build" ]]; then
    exec "$compiler" "$@"
fi
gate_dir=${OASIS7_ECS_RUSTC_GATE_DIR:?}
is_heavy=false
case " ${OASIS7_ECS_HEAVY_RUSTC_PACKAGES:-} " in
    *" $CARGO_PKG_NAME "*) is_heavy=true ;;
esac
# Lock acquisition DAG: heavy-slot-2 -> turnstile -> light-gate.
# heavy-slot-1 is only ever acquired via non-blocking `flock -n -x`, preventing cycles.
# Use dynamic FDs (`{var}>>`, always >= 10 and unused) so Cargo's inherited
# `CARGO_MAKEFLAGS` jobserver pipe FDs (commonly 3..9) are never clobbered.
if [[ "$is_heavy" == true ]]; then
    exec {slot1_fd}>>"$gate_dir/heavy-slot-1"
    if flock -n -x "$slot1_fd"; then
        exec "$compiler" "$@"
    fi
    exec {slot2_fd}>>"$gate_dir/heavy-slot-2"
    flock -x "$slot2_fd"
    if flock -n -x "$slot1_fd"; then
        flock -u "$slot2_fd"
        exec {slot2_fd}>&-
        exec "$compiler" "$@"
    fi
    exec {slot1_fd}>&-
    exec {turnstile_fd}>>"$gate_dir/turnstile"
    exec {light_fd}>>"$gate_dir/light-gate"
    flock -x "$turnstile_fd"
    flock -x "$light_fd"
    flock -u "$turnstile_fd"
    exec {turnstile_fd}>&-
    exec "$compiler" "$@"
else
    exec {turnstile_fd}>>"$gate_dir/turnstile"
    exec {light_fd}>>"$gate_dir/light-gate"
    flock -x "$turnstile_fd"
    flock -s "$light_fd"
    flock -u "$turnstile_fd"
    exec {turnstile_fd}>&-
    exec "$compiler" "$@"
fi
"""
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


def ecs_cargo_config_args(optimization="speed"):
    if optimization not in OPTIMIZATIONS:
        raise ValueError("unknown native optimization")
    # Cargo `lto = false` still runs intra-crate thin-local LTO across 16 CGUs;
    # `lto = "off"` truly disables it.
    args = ["--config", 'profile.ecs.lto="off"']
    if optimization == "size":
        args.extend(["--config", 'profile.ecs.opt-level="s"', "--config", 'profile.ecs.package."*".opt-level=3'])
    else:
        for pkg in ECS_ORCHESTRATION_OPT2_PACKAGES:
            args.extend(["--config", f"profile.ecs.package.{pkg}.opt-level=2"])
    return args


def cargo_command(selected, optimization="speed"):
    programs = [name for name in PACKAGES if name in selected]
    if not programs:
        raise ValueError("native stage requires at least one executable")
    command = ["cargo", "build", "--locked", "--timings", "--profile", "ecs", *ecs_cargo_config_args(optimization)]
    for package in dict.fromkeys(PACKAGES[name] for name in programs):
        command.extend(["-p", package])
    for name in programs:
        command.extend(["--bin", "oasis7_" + name])
    return command


def cold_entry_probe_command(optimization="speed"):
    command = ["cargo", "build", "--locked", "--profile", "ecs", *ecs_cargo_config_args(optimization)]
    for package in PACKAGES.values():
        command.extend(["-p", package])
    command.extend(["--example", "cold_entry_probe"])
    return command


def _reject_symlink_chain(path: Path):
    for candidate in (path, *path.parents):
        if stat.S_ISLNK(os.lstat(candidate).st_mode):
            raise ValueError(f"refusing symlinked ECS compiler gate path component: {candidate}")


def prepare_compiler_environment(base_env, *, root=ROOT):
    env = dict(base_env)
    env.pop("RUSTC_WRAPPER", None)
    env.pop("RUSTC_WORKSPACE_WRAPPER", None)
    if sys.platform != "linux" or shutil.which("flock") is None or shutil.which("bash") is None:
        return env
    resolved_root = root.resolve()
    resolved_target = Path(env.get("CARGO_TARGET_DIR", root / "target")).resolve()
    runner_temp = env.get("RUNNER_TEMP", "").strip()
    if runner_temp:
        raw_base = Path(runner_temp)
        try:
            base_stat = os.lstat(raw_base)
        except OSError as exc:
            raise ValueError("RUNNER_TEMP for ECS compiler gate must be an existing directory") from exc
        if stat.S_ISLNK(base_stat.st_mode) or not stat.S_ISDIR(base_stat.st_mode):
            raise ValueError("RUNNER_TEMP for ECS compiler gate must be a non-symlink directory")
        _reject_symlink_chain(raw_base)
        gate_base = raw_base.resolve()
        gate_dir = gate_base / "oasis7-ecs-rustc-gate"
    else:
        raw_base = Path(tempfile.gettempdir())
        _reject_symlink_chain(raw_base)
        gate_base = raw_base.resolve()
        gate_dir = gate_base / f"oasis7-ecs-rustc-gate-{os.geteuid()}"
    if any(gate_dir.is_relative_to(b) or b.is_relative_to(gate_dir) for b in (resolved_root, resolved_target)):
        raise ValueError("ECS compiler gate directory must stay outside checkout and target")
    if gate_dir.is_symlink():
        raise ValueError("refusing symlinked ECS compiler gate directory")
    gate_dir.mkdir(mode=0o700, exist_ok=True)
    dir_fd = os.open(gate_dir, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        dir_stat = os.fstat(dir_fd)
        if not stat.S_ISDIR(dir_stat.st_mode) or dir_stat.st_uid != os.geteuid():
            raise ValueError("ECS compiler gate directory has unexpected ownership or file type")
        os.fchmod(dir_fd, 0o700)
        for lock_name in ("heavy-slot-1", "heavy-slot-2", "turnstile", "light-gate"):
            try:
                lk_stat = os.stat(lock_name, dir_fd=dir_fd, follow_symlinks=False)
            except FileNotFoundError:
                continue
            if not stat.S_ISREG(lk_stat.st_mode) or lk_stat.st_uid != os.geteuid():
                raise ValueError(f"ECS compiler gate lockfile {lock_name!r} must be a regular file owned by current user")
        wrapper = gate_dir / "rustc-gate"
        needs_write = True
        try:
            w_stat = os.stat("rustc-gate", dir_fd=dir_fd, follow_symlinks=False)
        except FileNotFoundError:
            w_stat = None
        if w_stat is not None:
            if stat.S_ISLNK(w_stat.st_mode):
                raise ValueError("refusing symlinked ECS compiler gate script")
            if not stat.S_ISREG(w_stat.st_mode) or w_stat.st_uid != os.geteuid():
                raise ValueError("ECS compiler gate script has unexpected ownership or file type")
            if (w_stat.st_mode & 0o777) == 0o700:
                w_fd = os.open("rustc-gate", os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=dir_fd)
                with os.fdopen(w_fd, "r", encoding="utf-8") as handle:
                    if handle.read() == _ECS_RUSTC_GATE_SCRIPT:
                        needs_write = False
        if needs_write:
            fd, tmp_raw = tempfile.mkstemp(prefix=".rustc-gate-", dir=gate_dir)
            tmp_name = Path(tmp_raw).name
            try:
                os.fchmod(fd, 0o700)
                with os.fdopen(fd, "w", encoding="utf-8") as handle:
                    handle.write(_ECS_RUSTC_GATE_SCRIPT)
                os.replace(tmp_name, "rustc-gate", src_dir_fd=dir_fd, dst_dir_fd=dir_fd)
            except Exception:
                try:
                    os.unlink(tmp_name, dir_fd=dir_fd)
                except FileNotFoundError:
                    pass
                raise
    finally:
        os.close(dir_fd)
    env["RUSTC_WORKSPACE_WRAPPER"] = str(wrapper)
    env["OASIS7_ECS_RUSTC_GATE_DIR"] = str(gate_dir)
    env["OASIS7_ECS_HEAVY_RUSTC_PACKAGES"] = " ".join(ECS_HEAVY_RUSTC_PACKAGES)
    return env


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
    parser.add_argument("--cache-state", type=Path, help="optional complete workspace Cargo unit state outside checkout")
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
        env = prepare_compiler_environment(os.environ, root=ROOT)
        env.pop("OASIS7_ECS_VIEWER_MODE", None)
        subprocess.run(cold_entry_probe_command(args.native_optimization), cwd=ROOT, env=env, check=True)
        probe_src = Path(env.get("CARGO_TARGET_DIR", ROOT / "target")) / "ecs/examples/cold_entry_probe"
        regular(probe_src)
        args.out.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(probe_src, args.out)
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
    # Never merge a new package with stale output from another source.
    args.out.mkdir(parents=True, exist_ok=False)
    if args.mode == "native":
        env = prepare_compiler_environment(os.environ, root=ROOT)
        # Do not inherit a caller's compile-time specialization in a normal
        # package (including a custom session worker selection).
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
            if name == "oasis7_session_worker":
                if not source.stat().st_mode & 0o100 or source.stat().st_mode & 0o7022:
                    raise ValueError("unsafe worker executable mode")
                check_viewer_mode(source, hosted)
            shutil.copy2(source, args.out / name)
            files[name] = {"sha256": digest(source), "mode": source.stat().st_mode & 0o777}
        (args.out / "native.json").write_text(json.dumps({**identity, "files": files}, indent=2) + "\n")
        return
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
