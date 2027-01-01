#!/usr/bin/env python3
"""Conservative source/tool compatibility for the release Web image.

The executing workflow supplies its frozen image source, never candidate input.
Only a complete matching tool closure admits the image; historical sources keep
using the existing host lane. This does not qualify a release or authorize save.
"""
import argparse
import hashlib
import json
import os
import platform
import sys
import shutil
import re
import subprocess
from pathlib import Path


# Frozen image construction/install inputs only. Repository browser callers and
# product-dist contracts execute from the same checked-out product SHA; they are
# not copied into the image and their behavior is covered by the original gate.
TOOL_INPUTS = (
    "rust-toolchain.toml",
    "docker/ci-base/Dockerfile",
    "docker/ci-base/build.sh",
    "docker/ci-base/runtime-packages.txt",
    "docker/ci-base/build-packages.txt",
    "scripts/ci-browser-deps.py",
    "scripts/ci_process_runner.py",
    "scripts/ci-apt-install.py",
    "scripts/ci-apt-dns.py",
    "scripts/ci-browser-tools/package.json",
    "scripts/ci-browser-tools/package-lock.json",
    "scripts/ensure-wasm-bindgen-cli.sh",
    "scripts/wasm-bindgen-cli-common.sh",
)
SHA = re.compile(r"[0-9a-f]{40}")
SHA256_DIGEST = re.compile(r"sha256:[0-9a-f]{64}")
COMPILE_ABI_SCHEMA = "oasis7-ci-compile-abi-v1"

# Audited single source of truth for published GHCR CI base images consumed by
# workflows, scripts, derived leaf Dockerfiles, and image-bound cache families.
# - `digest` pins the exact immutable OCI container manifest executed by jobs.
# - `compile_abi_digest` pins the in-container Compilation ABI (OS release/arch,
#   compiler/linker/sysroot/*-dev dpkg closure, installed /opt/oasis7-rust
#   toolchains/targets/rust-src, and optional package-runtime worker artifacts)
#   so non-ABI image rotations (such as /opt/oasis7-ci updates) preserve compile
#   caches while real compiler/header changes rotate cache keys fail-closed.
# Candidate PRs editing docker/ci-base/** ahead of publication keep these pins
# unchanged until a main CI Base Images run publishes the new digests.
PUBLISHED_CI_BASE_IMAGES = {
    "runtime": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-runtime",
        "digest": "sha256:360ba1a153d26a2fecd7dbe156dcb95f136d1fcbe4166694c8ee244ac24376eb",
        "compile_abi_digest": "sha256:48eaeaafd261ecd767686acdbae78155f1e0f8cfeac983f999481731978035b6",
        "image_source": "a2e101d90ad4f21d618ffe39e9a6ba19f5b4b033",
        "publication_run_id": 51919695244,
    },
    "build": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-build",
        "digest": "sha256:b8eaeaf4319fe9634544df4a842320f5e44da089b79413cd20c5211efaceaf50",
        "compile_abi_digest": "sha256:56d28d90f0e612ed71b93bbcfc8e8a3bf7e90e9bf14eb5be8854c6ddab8325f6",
        "image_source": "a2e101d90ad4f21d618ffe39e9a6ba19f5b4b033",
        "publication_run_id": 51919695244,
    },
    "browser": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-browser",
        "digest": "sha256:f95140b7f26a0681039fc91ac1a0184a985371f221576a1175c65cb513500025",
        "compile_abi_digest": "sha256:aab5e224c10bbeee4083b2033d42ef0ccfb66c4ad22bea2ba1cfebecd1a78b0a",
        "image_source": "a2e101d90ad4f21d618ffe39e9a6ba19f5b4b033",
        "publication_run_id": 51919695244,
    },
    "rust-build": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-rust-build",
        "digest": "sha256:986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c",
        "compile_abi_digest": "sha256:55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e",
        "image_source": "a2e101d90ad4f21d618ffe39e9a6ba19f5b4b033",
        "publication_run_id": 51919695244,
    },
    "rust-wasm-build": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-rust-wasm-build",
        "digest": "sha256:89efcdde2602461c01aa48a2b9043fe2caf42b8a4c8233beef8aaa4bd55ee1ae",
        "compile_abi_digest": "sha256:7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163",
        "image_source": "a2e101d90ad4f21d618ffe39e9a6ba19f5b4b033",
        "publication_run_id": 51919695244,
    },
    "codeql-rust": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-codeql-rust",
        "digest": "sha256:55e3f543e336e5906a10faf0772df3e13e50bdd4a63549c1692443096dd9d88f",
        "compile_abi_digest": "sha256:6919db3a2aa28c220c64ca762199685ab156740406318d45e8402f5bab0510d8",
        "image_source": "a2e101d90ad4f21d618ffe39e9a6ba19f5b4b033",
        "publication_run_id": 51919695244,
    },
    "api-runtime": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-api-runtime",
        "digest": "sha256:22cdee05602a0f58638c251466f9d16fdc0641567fb7a0a5a4eceef669c695e6",
        "compile_abi_digest": "sha256:48eaeaafd261ecd767686acdbae78155f1e0f8cfeac983f999481731978035b6",
        "image_source": "a2e101d90ad4f21d618ffe39e9a6ba19f5b4b033",
        "publication_run_id": 51919695244,
    },
    "rust-ordinary-builder": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-rust-ordinary-builder",
        "digest": "sha256:f040c955c6dc3dec7ab96647b63bdbdb5c7516b3284a8489645e8b5f6f1d6616",
        "compile_abi_digest": "sha256:55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e",
        "image_source": "a2e101d90ad4f21d618ffe39e9a6ba19f5b4b033",
        "publication_run_id": 51919695244,
    },
    "rust-viewer": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-rust-viewer",
        "digest": "sha256:ab5aea13d7826812d51effa260df85bffaae9c57643b128067167f991aa72f55",
        "compile_abi_digest": "sha256:8b300366a441e7974f531beb9cd5a754c4f9f43d4bb0d81d62cc68930e4b6c64",
        "image_source": "a2e101d90ad4f21d618ffe39e9a6ba19f5b4b033",
        "publication_run_id": 51919695244,
    },
    "rust-full-regression": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-rust-full-regression",
        "digest": "sha256:7706cb5aa86ea8bba9b1753a33adcde4d1c0e66e53a07054971d3e7c113680dd",
        "compile_abi_digest": "sha256:7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163",
        "image_source": "a2e101d90ad4f21d618ffe39e9a6ba19f5b4b033",
        "publication_run_id": 51919695244,
    },
    "rust-release-web": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-rust-release-web",
        "digest": "sha256:bd1204a30a5e493b52468660c30f302baf577a651619967b6c584865e69fd71b",
        "compile_abi_digest": "sha256:8b300366a441e7974f531beb9cd5a754c4f9f43d4bb0d81d62cc68930e4b6c64",
        "image_source": "a2e101d90ad4f21d618ffe39e9a6ba19f5b4b033",
        "publication_run_id": 51919695244,
    },
    "ecs-oss-publisher": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-ecs-oss-publisher",
        "digest": "sha256:47a3717ef485ab93b693cff488503ec837bd459026720ea11792082a563a430d",
        "compile_abi_digest": "sha256:48eaeaafd261ecd767686acdbae78155f1e0f8cfeac983f999481731978035b6",
        "image_source": "a2e101d90ad4f21d618ffe39e9a6ba19f5b4b033",
        "publication_run_id": 51919695244,
    },
    "rust-package-runtime": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-rust-package-runtime",
        "digest": "sha256:48e81d11cd3b7f7195d262ecdb86e01effbe3fa6727d6eaebaf496a898ebc46e",
        "compile_abi_digest": "sha256:e1e6bcfd2b463851b8ced9ac7862a0db2837216abc52221584c78c1c28637caa",
        "image_source": "a2e101d90ad4f21d618ffe39e9a6ba19f5b4b033",
        "publication_run_id": 51919695244,
    },
    "workspace-support-fixture": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-workspace-support-fixture",
        "digest": "sha256:fe4a939d7c4e09f0c93f5d25c2e3bd5db0b8503e28aef04936a229639e6ed3d7",
        "compile_abi_digest": "sha256:7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163",
        "image_source": "a2e101d90ad4f21d618ffe39e9a6ba19f5b4b033",
        "publication_run_id": 51919695244,
    },
}


def is_compile_abi_dpkg_package(pkg_spec: str) -> bool:
    """Return True iff an installed Debian package participates in Compilation ABI."""
    base = pkg_spec.split(":", 1)[0]
    return (
        base.endswith("-dev")
        or base in {
            "build-essential",
            "cmake",
            "cmake-data",
            "libatomic1",
            "libc6",
            "make",
            "pkg-config",
            "pkgconf",
            "pkgconf-bin",
            "wayland-protocols",
        }
        or base.startswith((
            "binutils",
            "clang",
            "cpp",
            "g++",
            "gcc",
            "golang",
            "libbinutils",
            "libclang",
            "libgcc-s",
            "libllvm",
            "libstdc++",
            "lld",
            "llvm",
        ))
    )


def compute_live_compile_abi(
    *,
    os_release_path: Path = Path("/etc/os-release"),
    arch: str | None = None,
    dpkg_output: str | None = None,
    toolchains_root: Path = Path("/opt/oasis7-rust/rustup/toolchains"),
    package_runtime_artifacts: Path = Path("/opt/oasis7-package-proof/artifacts.json"),
    rustc_runner=None,
) -> dict:
    """Collect the deterministic Compilation ABI closure inside a CI container."""
    if os_release_path.is_symlink():
        canonical_target = os_release_path.parent.parent / "usr/lib/os-release"
        try:
            resolved_os_release = os_release_path.resolve(strict=True)
        except OSError as exc:
            raise ValueError("broken /etc/os-release symlink for compile ABI probe") from exc
        if canonical_target.is_symlink() or not canonical_target.is_file() or resolved_os_release != canonical_target.resolve(strict=True):
            raise ValueError("unexpected /etc/os-release symlink target for compile ABI probe")
        os_release_file = resolved_os_release
    else:
        if not os_release_path.is_file():
            raise ValueError("missing /etc/os-release for compile ABI probe")
        os_release_file = os_release_path
    os_fields: dict[str, str] = {}
    for raw_line in os_release_file.read_text(encoding="utf-8").splitlines():
        line = raw_line.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        key, val = line.split("=", 1)
        os_fields[key] = val.strip().strip('"').strip("'")
    os_id = os_fields.get("ID", "")
    os_ver = os_fields.get("VERSION_ID", "")
    machine = platform.machine() if arch is None else arch
    if not os_id or not os_ver or not machine:
        raise ValueError("incomplete OS release/architecture identity for compile ABI probe")

    raw_dpkg = (
        subprocess.check_output(["dpkg-query", "-W"], text=True, timeout=30)
        if dpkg_output is None
        else dpkg_output
    )
    dpkg_compile: list[str] = []
    seen_pkgs: set[str] = set()
    for raw_line in raw_dpkg.splitlines():
        if not raw_line:
            continue
        if "\t" not in raw_line:
            raise ValueError("malformed dpkg-query -W entry during compile ABI probe")
        pkg, ver = raw_line.split("\t", 1)
        pkg, ver = pkg.strip(), ver.strip()
        if not pkg or not ver or pkg in seen_pkgs:
            raise ValueError("invalid or duplicate dpkg package entry during compile ABI probe")
        seen_pkgs.add(pkg)
        if is_compile_abi_dpkg_package(pkg):
            dpkg_compile.append(f"{pkg}\t{ver}")
    if not dpkg_compile:
        raise ValueError("compile ABI probe observed zero C/system runtime packages")

    toolchains: list[dict] = []
    if toolchains_root.is_symlink():
        raise ValueError("toolchains root must not be a symlink")
    if toolchains_root.exists():
        if not toolchains_root.is_dir():
            raise ValueError("toolchains root is not a directory")
        entries = sorted(toolchains_root.iterdir(), key=lambda p: p.name)
        for entry in entries:
            if entry.is_symlink() or not entry.is_dir():
                raise ValueError(f"invalid toolchain entry in {toolchains_root}: {entry.name}")
            rustc_bin = entry / "bin/rustc"
            if rustc_bin.is_symlink() or not rustc_bin.is_file():
                raise ValueError(f"missing regular rustc binary in toolchain {entry.name}")
            if rustc_runner is not None:
                rustc_vv = rustc_runner(rustc_bin).strip()
            else:
                rustc_vv = subprocess.check_output(
                    [str(rustc_bin), "-vV"], text=True, timeout=30
                ).strip()
            if not rustc_vv.startswith("rustc ") or "\ncommit-hash: " not in rustc_vv:
                raise ValueError(f"unexpected rustc -vV output for toolchain {entry.name}")
            rustlib = entry / "lib/rustlib"
            if rustlib.is_symlink() or not rustlib.is_dir():
                raise ValueError(f"missing regular rustlib directory for toolchain {entry.name}")
            targets = sorted(
                d.name
                for d in rustlib.iterdir()
                if d.is_dir() and not d.is_symlink() and not (d / "lib").is_symlink() and (d / "lib").is_dir()
            )
            if not targets:
                raise ValueError(f"toolchain {entry.name} has zero installed target sysroots")
            src_lib = rustlib / "src/rust/library"
            if (rustlib / "src").is_symlink():
                raise ValueError(f"symlinked rust-src in toolchain {entry.name}")
            toolchains.append({
                "name": entry.name,
                "rust_src": src_lib.is_dir() and not src_lib.is_symlink(),
                "rustc_vv": rustc_vv,
                "targets": targets,
            })

    pkg_artifacts_sha = None
    if package_runtime_artifacts.is_symlink():
        raise ValueError("package-runtime artifacts manifest must not be a symlink")
    if package_runtime_artifacts.exists():
        if not package_runtime_artifacts.is_file():
            raise ValueError("package-runtime artifacts manifest is not a regular file")
        pkg_artifacts_sha = hashlib.sha256(package_runtime_artifacts.read_bytes()).hexdigest()

    return {
        "schema": COMPILE_ABI_SCHEMA,
        "os_release": {"arch": machine, "id": os_id, "version_id": os_ver},
        "dpkg_compile_packages": sorted(dpkg_compile),
        "rust_toolchains": toolchains,
        "package_runtime_artifacts_sha256": pkg_artifacts_sha,
    }


def compute_live_compile_abi_digest(**kwargs) -> str:
    payload = compute_live_compile_abi(**kwargs)
    return "sha256:" + hashlib.sha256(json.dumps(payload, sort_keys=True).encode("utf-8")).hexdigest()


def verify_live_compile_abi(
    target: str | None = None,
    *,
    expected_digest: str | None = None,
    **kwargs,
) -> str:
    if target is not None:
        meta = PUBLISHED_CI_BASE_IMAGES.get(target)
        if not isinstance(meta, dict):
            raise ValueError(f"unknown published CI base image target: {target!r}")
        manifest_expected = meta.get("compile_abi_digest", "")
        if not SHA256_DIGEST.fullmatch(str(manifest_expected)):
            raise ValueError(f"invalid compile_abi_digest configured for target {target!r}")
        if expected_digest is not None and expected_digest != manifest_expected:
            raise ValueError(
                f"expected compile ABI {expected_digest} differs from manifest {target} {manifest_expected}"
            )
        expected = manifest_expected
    elif expected_digest is not None:
        if not SHA256_DIGEST.fullmatch(expected_digest):
            raise ValueError(f"invalid expected compile ABI digest: {expected_digest!r}")
        expected = expected_digest
    else:
        raise ValueError("verify_live_compile_abi requires target or expected_digest")

    actual = compute_live_compile_abi_digest(**kwargs)
    if actual != expected:
        label = target if target is not None else "explicit"
        raise ValueError(
            f"container Compilation ABI mismatch for {label}: live {actual} != expected {expected}"
        )
    return actual


def compatible(root, image_source, source):
    if not all(SHA.fullmatch(value or "") for value in (image_source, source)):
        return False
    def git(*args):
        return subprocess.run(["git", "-c", "safe.directory=" + str(root), "-C", str(root), *args],
                              stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                              check=False)
    compiler_inputs = []
    for revision in (image_source, source):
        if git("cat-file", "-e", revision + "^{commit}").returncode:
            return False
        for name in (*TOOL_INPUTS, ".github/workflows/rust.yml"):
            result = git("ls-tree", revision, "--", name)
            # Symlinks, absent files and directories cannot satisfy this tool
            # closure, even if both revisions contain the same invalid entry.
            if result.returncode or not re.fullmatch(
                    rb"100(?:644|755) blob [0-9a-f]{40}\t" + name.encode() + rb"\n",
                    result.stdout):
                return False
        # .github/workflows/rust.yml remains the canonical source for the top-level
        # toolchain env: keys (RUST_TOOLCHAIN, OASIS7_WASM_TOOLCHAIN, OASIS7_WASM_TARGET).
        workflow = git("show", revision + ":.github/workflows/rust.yml")
        if workflow.returncode:
            return False
        values = []
        for key in ("RUST_TOOLCHAIN", "OASIS7_WASM_TOOLCHAIN", "OASIS7_WASM_TARGET"):
            matches = re.findall(rb"(?m)^  " + key.encode() + rb": ([^\n]+)$", workflow.stdout)
            if len(matches) != 1:
                return False
            values.append(matches[0])
        compiler_inputs.append(values)
    if compiler_inputs[0] != compiler_inputs[1]:
        return False
    for name in TOOL_INPUTS:
        before = git("show", f"{image_source}:{name}")
        after = git("show", f"{source}:{name}")
        if before.returncode or after.returncode:
            return False
        if _normalize_release_web_tool_input(name, before.stdout) != _normalize_release_web_tool_input(name, after.stdout):
            return False
    return True


_DOCKERFILE_FROM_RE = re.compile(r"^FROM\s+(\S+)(?:\s+AS\s+([A-Za-z0-9._-]+))?$", re.I)
_DOCKERFILE_COPY_FROM_RE = re.compile(r"^COPY\s+.*?--from=([A-Za-z0-9._-]+)\b", re.I)
_LEAF_OASIS7_CI_COPY = "COPY --from=oasis7-ci-tools --chown=0:0 /opt/oasis7-ci /opt/oasis7-ci"
_BUILD_SH_ABI_STAMP_RE = re.compile(
    rb"\nabi_probe=\$\(cd \.\./\.\. && pwd\)/scripts/ci-release-web-image\.py\n"
    rb"compile_abi_digest=\$\(docker run --rm --platform linux/amd64 --network none --user 1001:1001 \\\n"
    rb"  --env HOME=/tmp --mount \"type=bind,src=\$abi_probe,dst=/abi-probe\.py,readonly\" \\\n"
    rb"  --entrypoint /usr/bin/python3 \"\$image\" -I /abi-probe\.py --print-compile-abi\)\n"
    rb"\[\[ \"\$compile_abi_digest\" =~ \^sha256:\[0-9a-f\]\{64\}\$ \]\] \|\| \{\n"
    rb"  echo \"Invalid Compilation ABI digest for \$target: \$compile_abi_digest\" >&2\n"
    rb"  exit 1\n"
    rb"\}\n"
    rb"printf 'FROM %s\\nLABEL org\.oasis7\.ci\.compile-abi\.digest=%s\\n' \"\$image\" \"\$compile_abi_digest\" \\\n"
    rb"  \| docker build --platform linux/amd64 --tag \"\$image\" -\n"
    rb"test \"\$\(docker image inspect --format '\{\{index \.Config\.Labels \"org\.oasis7\.ci\.compile-abi\.digest\"\}\}' \"\$image\"\)\" = \"\$compile_abi_digest\"\n"
    rb"echo \"Measured \$target compile_abi_digest=\$compile_abi_digest\"\n",
    re.S,
)


def _normalize_release_web_tool_input(name: str, raw: bytes) -> bytes:
    if name == "docker/ci-base/build.sh":
        return _BUILD_SH_ABI_STAMP_RE.sub(b"\n", raw)
    if name != "docker/ci-base/Dockerfile":
        return raw
    try:
        text = raw.decode("utf-8")
    except UnicodeDecodeError:
        return raw
    logical_lines: list[str] = []
    buf: list[str] = []
    for raw_line in text.splitlines():
        stripped = raw_line.strip()
        if not buf and (not stripped or stripped.startswith("#")):
            continue
        if stripped.startswith("#"):
            continue
        if raw_line.rstrip().endswith("\\"):
            buf.append(raw_line.rstrip()[:-1].strip())
        else:
            buf.append(raw_line.strip())
            stmt = " ".join(part for part in buf if part)
            if stmt:
                logical_lines.append(stmt)
            buf = []
    if buf:
        logical_lines.append(" ".join(part for part in buf if part))
    pre_from: list[str] = []
    stages: dict[str, tuple[str, list[str]]] = {}
    current_stage: str | None = None
    for stmt in logical_lines:
        match = _DOCKERFILE_FROM_RE.match(stmt)
        if match:
            base, alias = match.group(1), match.group(2)
            current_stage = alias or f"__anon_{len(stages)}"
            if current_stage in stages:
                return raw
            stages[current_stage] = (base, [])
        elif current_stage is None:
            pre_from.append(stmt)
        else:
            stages[current_stage][1].append(stmt)
    if "rust-release-web" not in stages:
        return raw
    memo: dict[str, list[str]] = {}
    visiting: set[str] = set()

    def flatten(stage_name: str) -> list[str] | None:
        if stage_name in memo:
            return memo[stage_name]
        if stage_name in visiting or stage_name not in stages:
            return None
        visiting.add(stage_name)
        base, body = stages[stage_name]
        acc: list[str] = []
        if base in stages:
            parent = flatten(base)
            if parent is None:
                return None
            acc.extend(parent)
        else:
            acc.append(f"BASE {base}")
        for ins in body:
            if ins == _LEAF_OASIS7_CI_COPY:
                continue
            copy_match = _DOCKERFILE_COPY_FROM_RE.match(ins)
            if copy_match and copy_match.group(1) in stages:
                dep_name = copy_match.group(1)
                dep_flat = flatten(dep_name)
                if dep_flat is None:
                    return None
                acc.append(f"STAGE_DEP[{dep_name}]={dep_flat!r}")
            acc.append(ins)
        visiting.remove(stage_name)
        memo[stage_name] = acc
        return acc

    target_flat = flatten("rust-release-web")
    if target_flat is None:
        return raw
    return ("\n".join([*pre_from, "---", *target_flat]) + "\n").encode("utf-8")


def preflight(root, source, image_source):
    """Run only from the executing workflow's staged helper, before builds."""
    root = root.resolve(strict=True)
    if (sys.platform != "linux" or sys.version_info[:2] != (3, 12)
            or os.getuid() != 1001 or os.getgid() != 1001
            or not SHA.fullmatch(source or "")
            or root != Path(os.environ["GITHUB_WORKSPACE"]).resolve(strict=True)):
        raise ValueError("unexpected release Web image/source context")
    if os.access("/var/run/docker.sock", os.W_OK):
        raise ValueError("release Web image must not have Docker daemon access")
    release = Path("/etc/os-release").read_text()
    if not re.search(r'(?m)^ID=ubuntu$', release) or not re.search(r'(?m)^VERSION_ID="24[.]04"$', release):
        raise ValueError("release Web image requires Ubuntu24.04")
    verify_live_compile_abi("rust-release-web")
    def run(command, env=None):
        return subprocess.check_output(command, cwd=root, text=True,
                                       env=env, timeout=60).strip()
    actual = run(["git", "-c", "safe.directory=" + str(root), "rev-parse", "HEAD"])
    if actual != source:
        raise ValueError("release Web source differs from immutable plan")
    if not compatible(root, image_source, source):
        raise ValueError("release Web tool inputs differ from the frozen image source")
    run(["git", "config", "--global", "--add", "safe.directory", str(root)])
    version = os.environ["RUST_TOOLCHAIN"]
    if not re.fullmatch(r"[0-9]+[.][0-9]+[.][0-9]+", version):
        raise ValueError("invalid release compiler version")
    rust_env = dict(os.environ, RUSTUP_AUTO_INSTALL="0")
    if not run(["rustc", "+" + version, "--version"], rust_env).startswith("rustc " + version + " "):
        raise ValueError("release compiler differs from image contract")
    targets = run(["rustup", "target", "list", "--installed", "--toolchain", version], rust_env)
    if "wasm32-unknown-unknown" not in targets.splitlines():
        raise ValueError("preinstalled stable WASM target is missing")
    if not run(["/usr/local/bin/node", "--version"]).startswith("v26."):
        raise ValueError("browser activation requires the inherited Node26")
    node26 = "/opt/oasis7-node26/bin"
    cli_env = dict(os.environ, PATH=node26 + ":" + os.environ["PATH"])
    if not run([node26 + "/node", "--version"]).startswith("v26."):
        raise ValueError("release CLI requires the original Node26")
    run([node26 + "/npm", "--version"], cli_env)
    for tool in ("xvfb-run", "Xvfb", "xauth", "nc", "pkg-config", "zstd"):
        if not shutil.which(tool):
            raise ValueError("release Web image is missing " + tool)
    run(["pkg-config", "--exists", "wayland-client", "wayland-protocols", "xkbcommon",
         "x11", "xi", "xcursor", "xrandr", "xinerama", "alsa", "libudev"])
    # The pinned browser helper checks Node26 before exposing its native CLI.
    browser_env = dict(os.environ, PATH="/usr/local/bin:" + os.environ["PATH"])
    run(["/usr/bin/python3", "/opt/oasis7-viewer-browser/scripts/ci-browser-deps.py",
         "activate", "--prebuilt", "--browser", "agent", "--work-dir",
         str(Path(os.environ["RUNNER_TEMP"]) / "release-web-browser"),
         "--github-env", os.environ["GITHUB_ENV"]], browser_env)
    agent = "/opt/oasis7-viewer-browser/scripts/ci-browser-tools/node_modules/@agent-browser/cli-linux-x64-gnu/bin"
    with Path(os.environ["GITHUB_PATH"]).open("a") as output:
        output.write(node26 + "\n" + agent + "\n")
    print("release_web_image_preflight=passed source=" + source)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo-root", type=Path, default=Path.cwd())
    parser.add_argument("--image-source")
    parser.add_argument("--preflight", action="store_true")
    parser.add_argument("--source")
    parser.add_argument("--github-output", type=Path)
    parser.add_argument("--print-compile-abi", action="store_true")
    parser.add_argument("--verify-compile-abi")
    parser.add_argument("--expected-compile-abi")
    args = parser.parse_args()
    if args.print_compile_abi:
        digest = compute_live_compile_abi_digest()
        print(digest)
        if args.github_output:
            with args.github_output.open("a") as output:
                output.write("compile_abi_digest=" + digest + "\n")
        return
    if args.verify_compile_abi or args.expected_compile_abi:
        digest = verify_live_compile_abi(
            args.verify_compile_abi,
            expected_digest=args.expected_compile_abi,
        )
        target_label = args.verify_compile_abi or "explicit"
        print(f"compile_abi_verified=true target={target_label} digest={digest}")
        return
    if not args.source:
        parser.error("the following arguments are required: --source")
    if args.preflight:
        preflight(args.repo_root, args.source, args.image_source)
        return
    value = "true" if compatible(args.repo_root, args.image_source, args.source) else "false"
    print("release_web_image_compatible=" + value)
    if args.github_output:
        with args.github_output.open("a") as output:
            output.write("release_web_image_compatible=" + value + "\n")


if __name__ == "__main__":
    main()
