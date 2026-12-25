#!/usr/bin/env python3
"""Conservative source/tool compatibility for the release Web image.

The executing workflow supplies its frozen image source, never candidate input.
Only a complete matching tool closure admits the image; historical sources keep
using the existing host lane. This does not qualify a release or authorize save.
"""
import argparse
import os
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

# Audited single source of truth for published GHCR CI base images consumed by
# workflows, scripts, derived leaf Dockerfiles, and image-bound cache families.
# Candidate PRs editing docker/ci-base/** ahead of publication keep these pins
# unchanged until a main CI Base Images run publishes the new digests.
PUBLISHED_CI_BASE_IMAGES = {
    "runtime": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-runtime",
        "digest": "sha256:de4d3b3706660967428bb8da9a4066cf45fd56c24b4b9bdaac10f2572e2c10b2",
        "image_source": "c2d9971a988b6a74e6db5e26ce478ca311c06aa9",
        "publication_run_id": 51796704111,
    },
    "build": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-build",
        "digest": "sha256:0a7811dc87c4e869b5279c295e59b0eeeff9ea3bd37e37006052cf6de80e4df0",
        "image_source": "c2d9971a988b6a74e6db5e26ce478ca311c06aa9",
        "publication_run_id": 51796704111,
    },
    "browser": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-browser",
        "digest": "sha256:0ec367737701097f6eb0824df952542837782dcda5e64f88569acc47a7209807",
        "image_source": "c2d9971a988b6a74e6db5e26ce478ca311c06aa9",
        "publication_run_id": 51796704111,
    },
    "rust-build": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-rust-build",
        "digest": "sha256:ef1f39ade2965e8787b6beaa23716b6cddaa90fb81ec3b6e00c6406c7bd6299e",
        "image_source": "c2d9971a988b6a74e6db5e26ce478ca311c06aa9",
        "publication_run_id": 51796704111,
    },
    "rust-wasm-build": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-rust-wasm-build",
        "digest": "sha256:f77de433e2a68b4039808d7b587201d3966013bb845a66c96fbe95baeeebd3eb",
        "image_source": "c2d9971a988b6a74e6db5e26ce478ca311c06aa9",
        "publication_run_id": 51796704111,
    },
    "codeql-rust": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-codeql-rust",
        "digest": "sha256:70a15aba9877be69870eb8c0cb605ebaa45f68bc347f1d304325e3018815f27d",
        "image_source": "c2d9971a988b6a74e6db5e26ce478ca311c06aa9",
        "publication_run_id": 51796704111,
    },
    "api-runtime": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-api-runtime",
        "digest": "sha256:103c593dfdfe0f84e3d97b91f7ea279ce56ff8a07caea4b70fb32a60c79400a0",
        "image_source": "c2d9971a988b6a74e6db5e26ce478ca311c06aa9",
        "publication_run_id": 51796704111,
    },
    "rust-ordinary-builder": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-rust-ordinary-builder",
        "digest": "sha256:7a8197da2c0d5622db261699856abfc335c6792f409f9c50495343efe5fe7d10",
        "image_source": "c2d9971a988b6a74e6db5e26ce478ca311c06aa9",
        "publication_run_id": 51796704111,
    },
    "rust-viewer": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-rust-viewer",
        "digest": "sha256:faaf405440e74c3591891d21bb0c22a5fd06e97aa7a9ce498af815df5673efed",
        "image_source": "c2d9971a988b6a74e6db5e26ce478ca311c06aa9",
        "publication_run_id": 51796704111,
    },
    "rust-full-regression": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-rust-full-regression",
        "digest": "sha256:80393e83cfc505932688273cc39946379c1a020999b5f1fefc9815bb4d599704",
        "image_source": "c2d9971a988b6a74e6db5e26ce478ca311c06aa9",
        "publication_run_id": 51796704111,
    },
    "rust-release-web": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-rust-release-web",
        "digest": "sha256:f89650763c08c7f3020e5af63a1a8b9a35985fad10c13eaf28ce190a3ee415a2",
        "image_source": "c2d9971a988b6a74e6db5e26ce478ca311c06aa9",
        "publication_run_id": 51796704111,
    },
    "ecs-oss-publisher": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-ecs-oss-publisher",
        "digest": "sha256:ee0354925c9ddb1b70353eb16cfdb51dcc9c37e7f512aa2a44f005b57f98b6fc",
        "image_source": "c2d9971a988b6a74e6db5e26ce478ca311c06aa9",
        "publication_run_id": 51796704111,
    },
    "rust-package-runtime": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-rust-package-runtime",
        "digest": "sha256:cdb42de121a5bcbb0234398f38b926db27aa40618f26f951515063e2470f5ffd",
        "image_source": "c2d9971a988b6a74e6db5e26ce478ca311c06aa9",
        "publication_run_id": 51796704111,
    },
    "workspace-support-fixture": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-workspace-support-fixture",
        "digest": "sha256:bb7447f5c81b4736e79380be9d452ad3784845dcf0b66c91ffee28d093efddd8",
        "image_source": "c2d9971a988b6a74e6db5e26ce478ca311c06aa9",
        "publication_run_id": 51796704111,
    },
}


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
    return git("diff", "--quiet", "--no-ext-diff", "--no-textconv",
               image_source, source, "--", *TOOL_INPUTS).returncode == 0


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
    parser.add_argument("--source", required=True)
    parser.add_argument("--github-output", type=Path)
    args = parser.parse_args()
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
