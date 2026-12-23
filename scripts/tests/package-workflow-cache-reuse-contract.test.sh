#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

python3 - "$ROOT_DIR" <<'PY'
from pathlib import Path
import os
import re
import shlex
import subprocess
import sys
import tempfile
import textwrap

root = Path(sys.argv[1])
workflow_paths = [
    root / ".github/workflows/testnet-packages.yml",
    root / ".github/workflows/release-packages.yml",
]


def package_native_body(workflow: str, path: Path) -> str:
    match = re.search(
        r"^  package-native:\n(?P<body>.*?)(?=^  [A-Za-z0-9_-]+:\n|\Z)",
        workflow,
        re.MULTILINE | re.DOTALL,
    )
    assert match, f"{path.name} must define package-native"
    body = match.group("body")
    uses_match = re.search(r"^    uses:\s*(\./\.github/workflows/_reusable-[^\s]+\.yml)\s*$", body, re.M)
    if uses_match:
        reusable = (root / uses_match.group(1).removeprefix("./")).read_text(encoding="utf-8")
        with_match = re.search(r"^    with:\s*(?:&\S+)?\n(.*?)(?=^    \S|\Z)", body, re.M | re.S)
        caller_inputs = {}
        if with_match:
            for k, v in re.findall(r"^      ([\w-]+): ([^\n]+)$", with_match[1], re.M):
                caller_inputs[k] = v.strip().strip("\"'")
        defaults = {
            "rust_toolchain": "1.96.0",
            "build_profile": "packaging",
            "trusted_writer": "false",
            "read_only": "false",
            "source_plan": "",
            "resolved_ref": "",
            "package_version": "",
            "package_mode": "",
            "non_linux_cache_save_enabled": "false",
            "non_linux_cache_on_failure": "true",
            "cache_continue_on_error": "false",
            "verify_dpkg_deb": "false",
            "verify_parallel_stage_support": "false",
            "cargo_build_jobs": "1",
            "stage_artifact_name": "",
            "web_dist_artifact_name": "",
            "mold_cache_read_only": "false",
        }
        resolved_inputs = defaults | caller_inputs
        reusable_job = re.search(
            r"^  package-native:\n(?P<body>.*?)(?=^  [A-Za-z0-9_-]+:\n|\Z)",
            reusable,
            re.MULTILINE | re.DOTALL,
        )
        assert reusable_job, "missing package-native in _reusable-package-native.yml"
        resolved = reusable_job.group("body")
        resolved = resolved.replace("steps: *reusable-native-steps", "steps:")
        for k, v in resolved_inputs.items():
            resolved = resolved.replace(f"${{{{ inputs.{k} }}}}", v)
            sub = (v[3:-2].strip() if v.startswith("${{") and v.endswith("}}")
                   else (v if v in ("true", "false") else repr(v)))
            resolved = re.sub(rf"\binputs\.{re.escape(k)}\b", lambda _: sub, resolved)
        resolved = resolved.replace("inputs.os", "matrix.os")
        return resolved
    return body


def cache_steps(workflow: str, path: Path) -> list[str]:
    body = package_native_body(workflow, path)
    steps = re.findall(
        r"^      - uses: Swatinem/rust-cache@d1527c8f67ef9af357290475d4af4b0fab8f12e0 # v2\n(?P<body>.*?)(?=^      - |\Z)",
        body,
        re.MULTILINE | re.DOTALL,
    )
    assert len(steps) == 2, (
        f"{path.name} package-native must keep separate Linux and non-Linux cache steps"
    )
    return steps


def linux_cache_guard(workflow: str, path: Path) -> str:
    body = package_native_body(workflow, path)
    cache_marker = "      - uses: Swatinem/rust-cache@d1527c8f67ef9af357290475d4af4b0fab8f12e0 # v2\n        if: runner.os == 'Linux'"
    cache_offset = body.find(cache_marker)
    assert cache_offset >= 0, f"{path.name} must define a Linux package cache step"
    pre_cache = body[:cache_offset]
    guards = re.findall(
        r"^      - name: Compute Linux package cache save eligibility\n"
        r"(?P<body>.*?)(?=^      - |\Z)",
        pre_cache,
        re.MULTILINE | re.DOTALL,
    )
    assert len(guards) == 1, (
        f"{path.name} must compute Linux cache save eligibility after checkout"
    )
    return guards[0]


testnet = workflow_paths[0].read_text(encoding="utf-8")

def validate_testnet_canonical_web_stage(workflow, web_workflow=None):
    dispatch = workflow.split("  workflow_dispatch:\n", 1)[1].split("\npermissions:", 1)[0]
    assert ("      canonical_only_web:\n"
            "        description: Stage canonical-only Viewer Web and native installer artifacts without cache writes\n"
            "        type: boolean\n"
            "        default: false") in dispatch
    web = workflow.split("  build-web-dist:\n", 1)[1].split("\n  package-native:\n", 1)[0]
    if "uses: ./.github/workflows/_reusable-package-web-dist.yml" in web:
        assert "canonical_only_web: ${{ inputs.canonical_only_web }}" in web
        web = (web_workflow if web_workflow is not None else
               (root / ".github/workflows/_reusable-package-web-dist.yml").read_text(encoding="utf-8"))
    # Count the three real distribution consumers only within the ordinary
    # build branch. The independent trusted helper forwards the flag once to
    # its own 3 real consumers; combining both YAML blocks masks regressions.
    ordinary = web.split("      - name: Build web dists from trusted builder\n", 1)[0]
    assert 'web_mode_args=()\n' in ordinary
    assert 'if [[ "${{ inputs.canonical_only_web }}" == true ]]; then\n' in ordinary
    assert 'web_mode_args+=(--canonical-only)\n' in ordinary
    for name in ("build-viewer-software-safe.sh", "copy-viewer-web-dist.sh",
                 "package-viewer-web-delivery.sh"):
        assert './scripts/' + name in ordinary
    assert ordinary.count('"${web_mode_args[@]}"') == 3
    if "      - name: Build web dists from trusted builder\n" in web:
        trusted = web.split("      - name: Build web dists from trusted builder\n", 1)[1].split(
            "      - name: Upload web dist artifacts\n", 1)[0]
        assert 'web_mode_args=()\n' in trusted
        assert 'if [[ "${{ inputs.canonical_only_web }}" == true ]]; then\n' in trusted
        assert 'web_mode_args+=(--canonical-only)\n' in trusted
        assert trusted.count('"${web_mode_args[@]}"') == 1
    trusted_job = workflow.split("  package-native-trusted:\n", 1)[1].split("  package-installers:\n", 1)[0]
    assert "!inputs.canonical_only_web &&" in trusted_job
    candidate_job = workflow.split("  package-native:\n", 1)[1].split("  package-native-trusted:\n", 1)[0]
    assert "inputs.canonical_only_web ||" in candidate_job
    assert "trusted_writer: false" in candidate_job
    assembly = workflow.split("  package-installers:\n", 1)[1]
    assert "(!inputs.canonical_only_web || needs.package-native-trusted.result == 'skipped')" in assembly
    for name, command in (("Assemble launcher bundle without compiling", "build-game-launcher-bundle.sh"),
                          ("Validate bundle entrypoints", "validate-release-platform-entrypoints.sh"),
                          ("Package native installer", "package-native-installer.sh")):
        step = assembly.split("      - name: " + name + "\n", 1)[1].split("      - name:", 1)[0]
        assert "web_mode_args=()" in step
        assert 'if [[ "${{ inputs.canonical_only_web }}" == true ]]; then' in step
        assert "web_mode_args+=(--canonical-only)" in step
        assert './scripts/' + command + ' "${web_mode_args[@]}"' in step
        assert step.count('"${web_mode_args[@]}"') == 1


reusable_web_text = (root / ".github/workflows/_reusable-package-web-dist.yml").read_text(encoding="utf-8")
validate_testnet_canonical_web_stage(testnet, reusable_web_text)

# Hosted-login is an independent package consumer, not a fourth delivery
# command in the trusted builder. Its assembly must verify the same mode.
hosted_web_workflow = (root / ".github/workflows/hosted-login-linux-build.yml").read_text(encoding="utf-8")
def validate_hosted_canonical_web_stage(hosted, reusable):
    dispatch = hosted.split("  workflow_dispatch:\n", 1)[1].split("\nenv:", 1)[0]
    assert ('      canonical_only_web:\n'
            '        description: "Build and verify a canonical-only Hosted Viewer package artifact"\n'
            '        type: boolean\n'
            '        default: false') in dispatch
    caller = hosted.split("  build-viewer:\n", 1)[1].split("\n  assemble:\n", 1)[0]
    assert "mode: hosted-login-stage" in caller
    assert "canonical_only_web: ${{ inputs.canonical_only_web }}" in caller
    producer = reusable.split("      - name: Stage viewer web dist\n", 1)[1].split(
        "      - name: Upload Viewer stage\n", 1)[0]
    assembly = hosted.split("      - name: Verify and stage deployable artifact\n", 1)[1].split(
        "      - name: Upload hosted login Linux artifact\n", 1)[0]
    for stage in (producer, assembly):
        assert "web_mode_args=()" in stage
        assert 'if [[ "${{ inputs.canonical_only_web }}" == true ]]; then' in stage
        assert "web_mode_args+=(--canonical-only)" in stage
    assert './scripts/build-viewer-software-safe.sh "${web_mode_args[@]}"' in producer
    assert './scripts/copy-viewer-web-dist.sh --dist-dir output/hosted-login/web "${web_mode_args[@]}"' in producer
    assert 'python3 scripts/ci-hosted-login-package.py assemble "$RUNNER_TEMP" "$GITHUB_SHA" "$BUILD_PROFILE" "${web_mode_args[@]}" --service-gateway-sha256 "$GATEWAY_SHA256"' in assembly

validate_hosted_canonical_web_stage(hosted_web_workflow, reusable_web_text)
for target, old, new in (
    ("hosted", "canonical_only_web: ${{ inputs.canonical_only_web }}", "canonical_only_web: false"),
    ("hosted", ' --service-gateway-sha256 "$GATEWAY_SHA256"', ''),
    ("hosted", '"$BUILD_PROFILE" "${web_mode_args[@]}"', '"$BUILD_PROFILE"'),
    ("reusable", './scripts/build-viewer-software-safe.sh "${web_mode_args[@]}"', "./scripts/build-viewer-software-safe.sh"),
    ("reusable", 'output/hosted-login/web "${web_mode_args[@]}"', "output/hosted-login/web"),
):
    original = hosted_web_workflow if target == "hosted" else reusable_web_text
    assert old in original
    mutated = original.replace(old, new, 1)
    try:
        validate_hosted_canonical_web_stage(mutated if target == "hosted" else hosted_web_workflow,
                                            mutated if target == "reusable" else reusable_web_text)
    except AssertionError:
        pass
    else:
        raise AssertionError("Hosted canonical-only forwarding bypass: " + old)

for target, old, new in (
    ("testnet", "        default: false\n      package_scope:", "        default: true\n      package_scope:"),
    ("reusable", "web_mode_args+=(--canonical-only)", ":"),
    ("reusable", 'bash "$RUNNER_TEMP/oasis7-package-build-web-dists.sh" "${{ inputs.web_builder_profile }}" "${web_mode_args[@]}"', 'bash "$RUNNER_TEMP/oasis7-package-build-web-dists.sh" "${{ inputs.web_builder_profile }}"'),
    ("testnet", "!inputs.canonical_only_web", "true"),
    ("testnet", "inputs.canonical_only_web ||", "false ||"),
    ("testnet", "trusted_writer: false", "trusted_writer: true"),
    ("testnet", "(!inputs.canonical_only_web || needs.package-native-trusted.result == 'skipped')", "true"),
    ("testnet", './scripts/build-game-launcher-bundle.sh "${web_mode_args[@]}"', "./scripts/build-game-launcher-bundle.sh"),
    ("testnet", './scripts/validate-release-platform-entrypoints.sh "${web_mode_args[@]}"', "./scripts/validate-release-platform-entrypoints.sh"),
    ("testnet", './scripts/package-native-installer.sh "${web_mode_args[@]}"', "./scripts/package-native-installer.sh"),
):
    src = testnet if target == "testnet" else reusable_web_text
    assert old in src
    try:
        if target == "testnet":
            validate_testnet_canonical_web_stage(src.replace(old, new, 1), reusable_web_text)
        else:
            validate_testnet_canonical_web_stage(testnet, src.replace(old, new, 1))
    except AssertionError:
        pass
    else:
        raise AssertionError("canonical Web contract accepted mutation: " + old)

reusable_native = (root / ".github/workflows/_reusable-package-native.yml").read_text(encoding="utf-8")

# GitHub Actions supports direct YAML aliases but rejects merge keys (<<:).
# Preserve native lane input parity while keeping trusted_writer as the
# sole differing authority bit across the read-only and trusted lanes.
def testnet_native_caller_inputs(workflow, job):
    body = re.search(
        rf"^  {job}:\n(?P<body>.*?)(?=^  [A-Za-z0-9_-]+:\n|\Z)",
        workflow, re.M | re.S)["body"]
    with_body = body.split("    with:\n", 1)[1]
    pairs = re.findall(r"^      ([a-z_]+): ([^\n]+)$", with_body, re.M)
    assert pairs and len(pairs) == len(dict(pairs)), job
    return dict(pairs)

assert "<<:" not in testnet and "&testnet-native-with" not in testnet
candidate_native = testnet_native_caller_inputs(testnet, "package-native")
trusted_native = testnet_native_caller_inputs(testnet, "package-native-trusted")
assert candidate_native["trusted_writer"] == "false"
assert trusted_native["trusted_writer"] == "true"
assert (candidate_native | {"trusted_writer": "true"}) == trusted_native
for key in ("checkout_sha", "platform", "target_triple", "asset_name",
            "build_profile", "mode", "linux_cache_shared_key",
            "stage_artifact_name", "non_linux_cache_save_enabled"):
    assert key in candidate_native and candidate_native[key] == trusted_native[key]



# Explicit canonical-only Release staging (even in mode=release) must produce
# the same verified eight-file inventory as Mainnet read-only, without a publish.
def verify_release_canonical_native_stage(reusable, caller):
    stage_steps = (
        "Validate bundle entrypoints", "Stage bundle manifest",
        "Generate mainnet checksums", "Generate mainnet ops package checksum",
        "Stage mainnet upload directory",
        "Verify mainnet read-only installer upload inventory",
    )
    required = "if: inputs.mode == 'release-package' && (inputs.read_only || inputs.canonical_only_web)"
    for step_name in stage_steps:
        block = reusable.split("      - name: " + step_name + "\n", 1)[1].split("      - name:", 1)[0]
        assert required in block, step_name

    upload = reusable.split(
        "      - name: Upload canonical-only Release native staging artifact\n", 1)[1].split(
        "      - name: Upload mainnet package artifacts\n", 1)[0]
    assert "if: inputs.mode == 'release-package' && inputs.canonical_only_web && !inputs.read_only" in upload
    assert "name: release-canonical-native-stage-${{ inputs.platform }}-${{ inputs.package_version }}" in upload
    assert "path: output/release/upload/${{ inputs.platform }}" in upload
    assert "if-no-files-found: error" in upload
    readonly = reusable.split("      - name: Upload mainnet package artifacts\n", 1)[1].split(
        "      - name: Upload platform asset\n", 1)[0]
    assert "if: inputs.mode == 'release-package' && inputs.read_only" in readonly
    assert "canonical_only_web: ${{ inputs.canonical_only_web }}" in caller
    for name in ("cache-bootstrap-maintenance", "cache-maintenance", "publish-release", "package-index"):
        match = re.search(
            rf"^  {name}:\n(.*?)(?=^  [\w-]+:\n|\Z)", caller, re.M | re.S)
        assert match and "!inputs.canonical_only_web" in match[1], name

release_caller = (root / ".github/workflows/release-packages.yml").read_text(encoding="utf-8")
verify_release_canonical_native_stage(reusable_native, release_caller)
for old, new in (
    ("if: inputs.mode == 'release-package' && (inputs.read_only || inputs.canonical_only_web)",
     "if: inputs.mode == 'release-package' && inputs.read_only"),
    ("if: inputs.mode == 'release-package' && inputs.canonical_only_web && !inputs.read_only",
     "if: inputs.mode == 'release-package' && !inputs.read_only"),
    ("name: release-canonical-native-stage-${{ inputs.platform }}-${{ inputs.package_version }}",
     "name: release-canonical-native-stage"),
):
    assert old in reusable_native
    changed = reusable_native.replace(old, new, 1)
    try:
        verify_release_canonical_native_stage(changed, release_caller)
    except AssertionError:
        pass
    else:
        raise AssertionError("Release staging accepted invalid mutation: " + old)

# Execute the real BUILDINFO shell fragments from both package workflows in
# both opt-in modes. An inspector must distinguish a staged canonical-only
# installer from a compat installer without inferring it from filenames.
def verify_native_web_mode_receipt(workflow_text, workflow_name, asset_dir):
    step = workflow_text.split("      - name: Write BUILDINFO", 1)[1].split("      - name:", 1)[0]
    script = textwrap.dedent(step.split("        run: |\n", 1)[1])
    substitutions = {
        "inputs.platform": "macos-x64",
        "matrix.platform": "macos-x64",
        "inputs.resolved_ref": "main",
        "inputs.build_profile": "packaging",
        "inputs.target_triple": "x86_64-apple-darwin",
        "matrix.target_triple": "x86_64-apple-darwin",
        "steps.release_version.outputs.value": "v0.1.0",
        "steps.package_version.outputs.value": "0.0.0+testnet",
        "inputs.package_mode": "release",
        "inputs.package_scope": "linux_macos_x64",
    }
    for canonical in (False, True):
        bindings = substitutions | {"inputs.canonical_only_web": str(canonical).lower()}
        rendered = re.sub(r"\$\{\{\s*([^}]+?)\s*\}\}",
                          lambda match: bindings[match.group(1).strip()], script)
        assert not re.search(r"\$\{\{", rendered), workflow_name
        with tempfile.TemporaryDirectory() as temporary:
            checkout = Path(temporary)
            assets = checkout / asset_dir / "assets"
            assets.mkdir(parents=True)
            fake_bin = checkout / "fake-bin"
            fake_bin.mkdir()
            fake_git = fake_bin / "git"
            fake_git.write_text("#!/bin/sh\nprintf 'fixture-source-sha\\n'\n")
            fake_git.chmod(0o755)
            env = dict(os.environ, PATH=str(fake_bin) + os.pathsep + os.environ["PATH"],
                       SOURCE_PLAN='{"checkoutSha":"fixture-source-sha"}',
                       REQUESTED_REF="main", GITHUB_RUN_ID="123", GITHUB_RUN_NUMBER="12",
                       GITHUB_REPOSITORY="nil-studio/oasis7", RUNNER_OS="macOS")
            result = subprocess.run(["bash", "-euo", "pipefail", "-c", rendered],
                                    cwd=checkout, env=env, text=True, capture_output=True)
            assert result.returncode == 0, (workflow_name, canonical, result.stderr)
            receipt = assets / "macos-x64-BUILDINFO"
            entries = receipt.read_text().splitlines()
            assert len(entries) == len(set(entries)), (workflow_name, canonical)
            assert entries.count("web_delivery_mode=" +
                                 ("canonical-only" if canonical else "compat")) == 1
            assert entries.count("published=false") == 1
            assert entries.count("commit=fixture-source-sha") == 1

verify_native_web_mode_receipt(
    reusable_native, "Release Packages", "output/release")
verify_native_web_mode_receipt(
    testnet, "Testnet Packages", "output/testnet-packages")


# Run the real post-assembly Testnet upload gate against isolated platform
# artifacts, not merely string-match the workflow.
def verify_testnet_staged_upload():
    import hashlib
    excerpt = testnet.split("      - name: Verify staged installer upload inventory\n", 1)[1].split(
        "      - name: Upload testnet package artifacts\n", 1)[0]
    shell = textwrap.dedent(excerpt.split("        run: |\n", 1)[1])
    assert "if-no-files-found: error" in testnet.split(
        "      - name: Upload testnet package artifacts\n", 1)[1]
    for platform, asset in (("linux-x64", "oasis7-linux-x64.deb"),
                            ("macos-x64", "oasis7-macos-x64.dmg"),
                            ("windows-x64", "oasis7-windows-x64.exe")):
        for canonical in (False, True):
            bindings = {"matrix.platform": platform, "matrix.asset_name": asset,
                        "inputs.canonical_only_web": str(canonical).lower()}
            rendered = re.sub(r"\$\{\{\s*([^}]+?)\s*\}\}",
                              lambda m: bindings[m.group(1).strip()], shell)
            assert "${{" not in rendered
            with tempfile.TemporaryDirectory() as d:
                cwd = Path(d)
                root_dir = cwd / "output/testnet-packages/assets"
                payload = (root_dir / "windows-governed-closure"
                           if platform == "windows-x64" else root_dir)
                payload.mkdir(parents=True)
                names = (asset, platform + "-BUILDINFO", platform + "-SOURCEPLAN.json",
                         platform + "-bundle-manifest.json",
                         platform + "-entrypoint-validation.log",
                         "oasis7-" + platform + "-ops-tools.tar.gz")
                mode = "canonical-only" if canonical else "compat"
                if platform == "windows-x64":
                    names = tuple(sorted((*names, "generated-world/nested.txt")))
                    (payload / "generated-world").mkdir()
                for name in names:
                    contents = (f"web_delivery_mode={mode}\npublished=false\n"
                                if name.endswith("-BUILDINFO") else name + "\n")
                    (payload / name).write_text(contents)
                def checksum(name):
                    return hashlib.sha256((payload / name).read_bytes()).hexdigest() + "  " + name + "\n"
                (payload / (platform + "-SHA256SUMS")).write_text(
                    "".join(checksum(name) for name in names))
                (payload / (platform + "-ops-tools-SHA256SUMS")).write_text(
                    checksum("oasis7-" + platform + "-ops-tools.tar.gz"))
                if platform == "windows-x64":
                    for name in (platform + "-SHA256SUMS", platform + "-ops-tools-SHA256SUMS"):
                        (root_dir / name).write_bytes((payload / name).read_bytes())
                def run():
                    return subprocess.run(["bash", "-euo", "pipefail", "-c", rendered],
                                          cwd=cwd, text=True, capture_output=True)
                ok = run()
                assert ok.returncode == 0, (platform, canonical, ok.stderr)
                for name, replacement in (
                    (asset, b"tampered asset\n"),
                    (platform + "-bundle-manifest.json", b""),
                    (platform + "-BUILDINFO", f"web_delivery_mode={mode}\npublished=true\n".encode()),
                    (platform + "-ops-tools-SHA256SUMS", b""),
                ):
                    path = payload / name
                    original = path.read_bytes()
                    try:
                        path.write_bytes(replacement)
                        assert run().returncode != 0, (platform, canonical, name)
                    finally:
                        path.write_bytes(original)
                # A nonempty, internally valid checksum subset must still fail.
                for suffix, replacement in (
                    ("-SHA256SUMS", checksum(names[0])),
                    ("-SHA256SUMS", "".join(checksum(name) for name in names) + checksum(names[0])),
                    ("-ops-tools-SHA256SUMS", checksum(asset)),
                ):
                    name = platform + suffix
                    path = payload / name
                    original = path.read_bytes()
                    mirror = root_dir / name
                    try:
                        path.write_text(replacement)
                        if platform == "windows-x64":
                            mirror.write_bytes(path.read_bytes())
                        assert run().returncode != 0, (platform, canonical, "checksum inventory", suffix)
                    finally:
                        path.write_bytes(original)
                        if platform == "windows-x64":
                            mirror.write_bytes(original)
                if platform == "windows-x64":
                    extra = payload / "generated-world/unlisted.txt"
                    extra.write_text("unlisted")
                    assert run().returncode != 0, (platform, canonical, "unlisted closure file")
                    extra.unlink()
                    extra.symlink_to(payload / asset)
                    assert run().returncode != 0, (platform, canonical, "closure symlink")
                    extra.unlink()
                    mirror = root_dir / (platform + "-SHA256SUMS")
                    mirror.unlink()
                    assert run().returncode != 0, (platform, canonical, "Windows checksum mirror")
                    mirror.symlink_to(payload / mirror.name)
                    assert run().returncode != 0, (platform, canonical, "Windows mirror symlink")
                    mirror.unlink()
                    mirror.write_bytes((payload / mirror.name).read_bytes())
                assert run().returncode == 0, (platform, canonical, "restore")

verify_testnet_staged_upload()


# Real Release/Mainnet read-only upload staging: SOURCEPLAN must be
# included in the integrity checks, both Web modes must be unambiguous,
# and malformed/incomplete uploads must fail before actions/upload-artifact.
def verify_mainnet_readonly_upload():
    import hashlib

    section = reusable_native.split("      - name: Verify mainnet read-only installer upload inventory\n", 1)[1].split(
        "      - name:", 1)[0]
    assert "if: inputs.mode == 'release-package' && (inputs.read_only || inputs.canonical_only_web)" in section
    shell = textwrap.dedent(section.split("        run: |\n", 1)[1])
    checksum_step = reusable_native.split("      - name: Generate mainnet checksums\n", 1)[1].split(
        "      - name: Generate mainnet ops package checksum\n", 1)[0]
    assert '"${{ inputs.platform }}-SOURCEPLAN.json"' in checksum_step
    for platform, asset in (("linux-x64", "oasis7-linux-x64.deb"),
                            ("macos-x64", "oasis7-macos-x64.dmg"),
                            ("windows-x64", "oasis7-windows-x64.exe")):
        for canonical in (False, True):
            variables = {"inputs.platform": platform, "inputs.asset_name": asset,
                         "inputs.canonical_only_web": str(canonical).lower()}
            rendered = re.sub(r"\$\{\{\s*([^}]+?)\s*\}\}",
                              lambda m: variables[m.group(1).strip()], shell)
            assert "${{" not in rendered
            with tempfile.TemporaryDirectory() as temp:
                cwd = Path(temp)
                upload = cwd / "output/release/upload" / platform
                upload.mkdir(parents=True)
                mode = "canonical-only" if canonical else "compat"
                files = [asset, platform + "-BUILDINFO", platform + "-SOURCEPLAN.json",
                         platform + "-bundle-manifest.json",
                         platform + "-entrypoint-validation.log",
                         "oasis7-" + platform + "-ops-tools.tar.gz"]
                for name in files:
                    content = (f"web_delivery_mode={mode}\npublished=false\n"
                               if name.endswith("-BUILDINFO") else f"fixture:{name}\n")
                    (upload / name).write_text(content)
                def digest(name):
                    return hashlib.sha256((upload / name).read_bytes()).hexdigest() + "  " + name + "\n"
                sums = platform + "-SHA256SUMS"
                ops = platform + "-ops-tools-SHA256SUMS"
                (upload / sums).write_text("".join(digest(name) for name in files))
                (upload / ops).write_text(digest("oasis7-" + platform + "-ops-tools.tar.gz"))
                def run():
                    return subprocess.run(["bash", "-euo", "pipefail", "-c", rendered],
                                          cwd=cwd, text=True, capture_output=True)
                ok = run()
                assert ok.returncode == 0, (platform, canonical, ok.stderr)
                for name, replacement in (
                    (asset, b"modified package\n"),
                    (platform + "-SOURCEPLAN.json", b"modified source plan\n"),
                    (platform + "-BUILDINFO", f"web_delivery_mode={mode}\npublished=true\n".encode()),
                    (platform + "-BUILDINFO", f"web_delivery_mode={'compat' if canonical else 'canonical-only'}\npublished=false\n".encode()),
                    (platform + "-bundle-manifest.json", b""),
                    (sums, digest(files[0]).encode()),
                    (sums, ("".join(digest(n) for n in files) + digest(files[0])).encode()),
                    (ops, digest(asset).encode()),
                ):
                    path = upload / name
                    original = path.read_bytes()
                    try:
                        path.write_bytes(replacement)
                        assert run().returncode != 0, (platform, canonical, "bad artifact accepted", name)
                    finally:
                        path.write_bytes(original)
                extra = upload / "unlisted-file"
                extra.write_text("unexpected\n")
                assert run().returncode != 0, (platform, canonical, "extra file")
                extra.unlink()
                extra.symlink_to(upload / asset)
                assert run().returncode != 0, (platform, canonical, "symlink")
                extra.unlink()
                (upload / sums).unlink()
                assert run().returncode != 0, (platform, canonical, "missing checksums")
                (upload / sums).write_text("".join(digest(n) for n in files))
                assert run().returncode == 0, (platform, canonical, "restore")

verify_mainnet_readonly_upload()

assert "  package-native-trusted:\n    cache-mode: write\n" in reusable_native, "missing trusted native cache writer"
assert "  package-native-trusted:\n    cache-mode: write\n" in testnet, "missing trusted native cache writer on caller"
assert "trusted_writer: true" in testnet.split("  package-native-trusted:\n", 1)[1].split("  package-installers:\n", 1)[0]
assert "github.workflow_sha == github.sha" in testnet, "writer must bind trusted workflow revision"
assert "needs.plan.outputs.checkoutSha == github.sha" in testnet, "writer must bind source to main event"
assert "steps: &reusable-native-steps" in reusable_native and "steps: *reusable-native-steps" in reusable_native

# Compilation has no Web dependency; assembly joins both successful producers.
for lane in ('package-native', 'package-native-trusted'):
    body = re.search(rf'^  {lane}:\n(.*?)(?=^  [\w-]+:\n|\Z)', testnet, re.M | re.S)[1]
    assert '      - build-web-dist' not in body
assembly = testnet.split('  package-installers:\n', 1)[1]
for dependency in ('plan', 'build-web-dist', 'package-native', 'package-native-trusted'):
    assert '      - ' + dependency + '\n' in assembly
assert 'full-regression-qualification' not in testnet
assert '!cancelled()' in assembly and "needs.build-web-dist.result == 'success'" in assembly
assert '--native-binaries' in assembly and 'Swatinem/rust-cache@' not in assembly
installer = assembly.split('      - name: Package native installer\n', 1)[1].split('      - name:', 1)[0]
assert '--out-dir output/testnet-packages/assets' in installer
assert '--ops-out-dir' not in installer

assert '--native-only' in reusable_native and 'testnet-native-stage-${{ matrix.platform }}' in testnet

# Execute the actual lane predicates, including untrusted branch/source revisions.
def condition(name):
    body = re.search(rf"^  {name}:\n(.*?)(?=^  [\w-]+:\n|\Z)", testnet, re.M | re.S)[1]
    predicate = re.search(r"^    if: >-\n(.*?)(?=^    \S)", body, re.M | re.S)[1]
    return " ".join(predicate.split())

# The real join must run after plan (which includes full-regression qualification)
# and one selected native lane, never on failure, cancellation, unknown results,
# or both producers selected.
import itertools
join = condition('package-installers')
for canonical, cancelled, (plan_res, web, candidate, trusted) in itertools.product(
        (False, True), (False, True), itertools.product(('success', 'skipped', 'failure', 'cancelled', 'unknown'), repeat=4)):
    expression = join.replace('!cancelled()', str(not cancelled)).replace('!inputs.canonical_only_web', str(not canonical))
    values = {'needs.plan.result': plan_res, 'needs.build-web-dist.result': web,
              'needs.package-native.result': candidate, 'needs.package-native-trusted.result': trusted}
    for key in sorted(values, key=len, reverse=True):
        expression = expression.replace(key, repr(values[key]))
    actual = eval(expression.replace('&&', ' and ').replace('||', ' or '), {'__builtins__': {}})
    expected = (not cancelled and plan_res == 'success' and web == 'success'
                and (candidate, trusted) in [('success', 'skipped'), ('skipped', 'success')]
                and (not canonical or trusted == 'skipped'))
    assert actual == expected, (canonical, cancelled, plan_res, web, candidate, trusted)

trusted_condition = condition("package-native-trusted")
candidate_condition = condition("package-native")
for ref, event, source, workflow, scope, profile, expected in (
    ("refs/heads/main", "workflow_dispatch", "event", "event", "linux_only", "packaging", True),
    ("refs/heads/candidate", "workflow_dispatch", "event", "event", "linux_only", "packaging", False),
    ("refs/tags/v1", "workflow_dispatch", "event", "event", "linux_only", "packaging", False),
    ("refs/heads/main", "pull_request", "event", "event", "linux_only", "packaging", False),
    ("refs/heads/main", "workflow_dispatch", "older-source", "event", "linux_only", "packaging", False),
    ("refs/heads/main", "workflow_dispatch", "event", "other-workflow", "linux_only", "packaging", False),
    ("refs/heads/main", "workflow_dispatch", "event", "event", "all_existing", "packaging", False),
    ("refs/heads/main", "workflow_dispatch", "event", "event", "linux_only", "dev", False),
    ("refs/heads/main", "workflow_dispatch", "event", "event", "linux_only", "packaging;false", False),
):
    def selected(predicate, canonical=False):
        predicate = predicate.replace('!inputs.canonical_only_web', str(not canonical)).replace('inputs.canonical_only_web', str(canonical))
        values = {"github.ref": ref, "github.event_name": event,
                  "needs.plan.outputs.checkoutSha": source,
                  "github.workflow_sha": workflow, "github.sha": "event",
                  "inputs.package_scope": scope, "inputs.build_profile": profile}
        for key in sorted(values, key=len, reverse=True):
            predicate = predicate.replace(key, repr(values[key]))
        return eval(predicate.replace("&&", " and ").replace("||", " or "), {"__builtins__": {}})
    assert selected(trusted_condition) == expected, (ref, event, source, workflow)
    assert selected(candidate_condition) != expected, "native lanes must be mutually exclusive and exhaustive"
    assert not selected(trusted_condition, canonical=True), "canonical-only must not use trusted cache writer"
    assert selected(candidate_condition, canonical=True), "canonical-only must use read-only native stage"

linux_keys: list[str] = []
linux_images: list[str] = []
expected_non_linux_keys = {
    "testnet-packages-${{ runner.os }}-${{ matrix.target_triple }}-trusted-v2",
    "release-packages-package-native-${{ runner.os }}-${{ matrix.target_triple }}-trusted-v2",
}
observed_non_linux_keys: set[str] = set()

for path in workflow_paths:
    workflow = path.read_text(encoding="utf-8")
    guard = linux_cache_guard(workflow, path)
    assert "id: linux-package-cache-write" in guard
    assert 'live_head="$(git rev-parse HEAD)"' in guard
    assert (
        '[[ "${GITHUB_REF}" == "refs/heads/main" && '
        '"${live_head}" == "${GITHUB_SHA}"'
    ) in guard, (
        f"{path.name} must reject main-dispatch builds checked out at a tag/SHA"
    )
    assert 'echo "save=${cache_write}" >> "${GITHUB_OUTPUT}"' in guard
    steps = cache_steps(workflow, path)
    linux = [step for step in steps if "if: runner.os == 'Linux'" in step]
    non_linux = [step for step in steps if "if: runner.os != 'Linux'" in step]
    assert len(linux) == 1, f"{path.name} must gate its shared cache to Linux"
    assert len(non_linux) == 1, f"{path.name} must preserve a non-Linux cache step"

    linux_key = re.search(r"^          shared-key: (?P<key>.+)$", linux[0], re.MULTILINE)
    assert linux_key, f"{path.name} Linux cache must declare shared-key"
    linux_keys.append(linux_key.group("key"))
    native = package_native_body(workflow, path)
    image = re.search(r"image: \$\{\{ matrix\.os == 'ubuntu-24\.04' && '(ghcr\.io/nil-studio/oasis7/ci-rust-build@sha256:([0-9a-f]{64}))' \|\| '' \}\}", native)
    if image:
        linux_images.append(image[1])
        profile = "${{ inputs.build_profile }}" if path.name == "testnet-packages.yml" else "packaging"
        assert linux_key["key"] == f"oasis7-package-native-linux-x64-{profile}-image-{image[2]}"
        assert "RUST_PACKAGE_NATIVE_IMAGE: " + image[1] in linux[0]
        assert "steps.source-toolchain.outputs.image_toolchain == 'true'" in linux[0]
        assert "cache-provider: github" in linux[0]
        assert "options: --user 1001:1001 --init" in native
    else:
        assert "${{ runner.os }}" in linux_key["key"]
        assert "${{ matrix.target_triple }}" in linux_key["key"]
        assert "${{ inputs.build_profile }}" in linux_key["key"] or "packaging" in linux_key["key"]
    assert "github.ref_name" not in linux_key.group("key")
    assert "GITHUB_REF_NAME" not in linux_key.group("key")
    assert "cache-on-failure: false" in linux[0], f"{path.name} Linux cache must save successful jobs only"
    is_reusable_native = "uses: ./.github/workflows/_reusable-package-native.yml" in workflow
    if is_reusable_native:
        assert "job.status == 'success'" in linux[0]
        assert "steps.dependency-cache-tools.outputs.guard_ready == 'true'" in linux[0]
        assert "steps.linux-package-cache-write.outputs.save == 'true'" in linux[0]
        if path.name == "testnet-packages.yml":
            assert "github.job == 'package-native-trusted'" in linux[0]
    else:
        expected_save = {
            "release-packages.yml": "save-if: ${{ job.status == 'success' && steps.dependency-cache-tools.outputs.guard_ready == 'true' && steps.linux-package-cache-write.outputs.save == 'true' && needs.plan.outputs.checkoutSha == github.sha }}",
            "testnet-packages.yml": "save-if: ${{ job.status == 'success' && github.job == 'package-native-trusted' && steps.linux-package-cache-write.outputs.save == 'true' }}",
        }
        if image and path.name == "testnet-packages.yml":
            expected_save[path.name] = expected_save[path.name].replace(
                "job.status == 'success' &&", "job.status == 'success' && steps.dependency-cache-tools.outputs.guard_ready == 'true' &&")
        assert expected_save[path.name] in linux[0], (
            f"{path.name} Linux cache must only save when checkout matches the trusted branch"
        )

    non_linux_key = re.search(r"^          shared-key: (?P<key>.+)$", non_linux[0], re.MULTILINE)
    assert non_linux_key, f"{path.name} non-Linux cache must declare shared-key"
    observed_non_linux_keys.add(non_linux_key.group("key"))
    expected_failure = "false" if path.name == "release-packages.yml" else "true"
    assert "cache-on-failure: " + expected_failure in non_linux[0]
    if path.name != "release-packages.yml":
        assert ("save-if: false" in non_linux[0] or "save-if: ${{ false &&" in non_linux[0])

    # The job predicate is not sufficient: exercise the post-checkout shell guard.
    shell = textwrap.dedent(guard.split("        run: |\n", 1)[1])
    with tempfile.TemporaryDirectory() as directory:
        fixture = Path(directory)
        git = fixture / "git"
        git.write_text('#!/bin/sh\nprintf "%s\\n" "$TEST_HEAD"\n')
        git.chmod(0o755)
        contexts = [("refs/heads/main", "event", "event", "workflow_dispatch", "false", "true"),
                    ("refs/heads/main", "candidate", "event", "workflow_dispatch", "false", "false"),
                    ("refs/heads/other", "event", "event", "workflow_dispatch", "false", "false")]
        if path.name == "release-packages.yml":
            contexts += [("refs/heads/main", "event", "stale-workflow", "workflow_dispatch", "false", "false"),
                         ("refs/heads/main", "event", "event", "push", "false", "false"),
                         ("refs/heads/main", "event", "event", "workflow_dispatch", "true", "false")]
        for ref, head, workflow_sha, event, read_only, expected in contexts:
            output = fixture / "output"
            env = dict(os.environ, PATH=directory + os.pathsep + os.environ["PATH"],
                       GITHUB_REF=ref, GITHUB_SHA="event", TEST_HEAD=head, GITHUB_OUTPUT=str(output),
                       GITHUB_WORKFLOW_SHA=workflow_sha, GITHUB_EVENT_NAME=event,
                       PACKAGE_READ_ONLY=read_only)
            subprocess.run(["bash", "-e", "-o", "pipefail", "-c", shell], env=env, check=True)
            assert output.read_text() == "save=" + expected + "\n"
            output.unlink()

normalized_linux_keys = {
    key.replace("${{ inputs.build_profile }}", "packaging") for key in linux_keys
}
assert not linux_images or len(linux_images) == len(workflow_paths) and len(set(linux_images)) == 1
assert len(normalized_linux_keys) == 1, (
    "Testnet packaging profile=packaging, Mainnet, and Release Linux caches must share one key"
)
assert observed_non_linux_keys == expected_non_linux_keys, (
    "Mainnet packaging must consume Release's OS/target cache; Testnet stays profile-isolated"
)


def caller_job_body(workflow: str, name: str) -> str:
    match = re.search(rf"^  {re.escape(name)}:\n(.*?)(?=^  [\w-]+:\n|\Z)",
                      workflow.split("\njobs:\n", 1)[1], re.M | re.S)
    assert match, f"missing workflow job: {name}"
    return match[1]


def job_body(workflow: str, name: str) -> str:
    if name == "package-native":
        return package_native_body(workflow, Path(name))
    body = caller_job_body(workflow, name)
    uses_match = re.search(r"^    uses:\s*(\./\.github/workflows/_reusable-[^\s]+\.yml)\s*$", body, re.M)
    if uses_match:
        reusable = (root / uses_match.group(1).removeprefix("./")).read_text(encoding="utf-8")
        with_match = re.search(r"^    with:\n(.*?)(?=^    \S|\Z)", body, re.M | re.S)
        caller_inputs = values(with_match[1], 6) if with_match else {}
        defaults = {
            "oasis7_wasm_toolchain": "nightly-2025-12-11",
            "output_subdir": "web",
            "web_delivery_artifact_name": "",
            "rust_cache_shared_key": "",
            "use_rust_cache": "false",
            "cache_continue_on_error": "false",
            "verify_complete_checkout": "false",
            "allow_historical_toolchain": "false",
            "package_manager_cache": "true",
            "verify_linux_build_deps": "false",
        }
        resolved_inputs = defaults | caller_inputs
        reusable_job = re.search(rf"^  {re.escape(name)}:\n(.*?)(?=^  [\w-]+:\n|\Z)",
                                 reusable.split("\njobs:\n", 1)[1], re.M | re.S)
        assert reusable_job, f"missing reusable job: {name}"
        resolved_body = reusable_job[1]
        for key, val in resolved_inputs.items():
            resolved_body = resolved_body.replace(f"${{{{ inputs.{key} }}}}", val)
        return resolved_body
    return body


def values(body: str, indent: int) -> dict[str, str]:
    return {name: value.strip().strip("\"'") for name, value in
            re.findall(rf"^{' ' * indent}([\w-]+): ([^\n]+)$", body, re.M)}


def declared_env(body: str, indent: int) -> dict[str, str]:
    match = re.search(rf"^{' ' * indent}env:\n(.*?)(?=^{' ' * indent}\S|\Z)",
                      body, re.M | re.S)
    return values(match[1], indent + 2) if match else {}


def cache_identity(workflow: str, name: str, non_linux: bool = False, image_web: bool = False, image_sync: bool = False, image_package: bool = False) -> dict:
    """Compare inputs used by the pinned action, including its implicit defaults.

    This establishes configuration compatibility for the same source and runner
    image. Real ref reachability, installed runner image tools and cache contents
    still require hosted observations.
    """
    body = job_body(workflow, name)
    matches = list(re.finditer(r"^      - uses: (Swatinem/rust-cache@[^\n]+)\n(.*?)(?=^      - |\Z)",
                               body, re.M | re.S))
    if image_web:
        assert name == "release_gate_web"
        matches = list(re.finditer(
            r"^      - name: Restore the matching Release Web image dependency cache\n"
            r"        if: env[.]RELEASE_WEB_IMAGE_COMPATIBLE == 'true'\n"
            r"        uses: (Swatinem/rust-cache@[^\n]+)\n(.*?)(?=^      - |\Z)", body, re.M | re.S))
    if non_linux:
        matches = [match for match in matches if "if: runner.os != 'Linux'" in match[2]]
    assert len(matches) == 1, (name, "expected one selected Rust cache")
    cache = matches[0]
    inputs = values(cache[2], 10)
    sync_digest = '43b1947a9f5f2aade48713c17cacfa94a974a4ae2beb9109717c7e2aa975aa93'
    if name == 'release_gate_runtime_sync' and '    container:' in body:
        key = 'ci-ordinary-image-' + sync_digest
        assert inputs['shared-key'] == key
        assert ('image: ghcr.io/nil-studio/oasis7/ci-rust-ordinary-builder@sha256:' + sync_digest) in body
        assert 'ci-shared-native-trusted-v4' not in body
        assert '!job.container.id' not in body
        assert 'preflight "$EXPECTED_SHA"' in body[:cache.start()]
        assert inputs['save-if'] == inputs['cache-on-failure'] == 'false'
    elif name in ('release_gate_runtime_core', 'release_gate_runtime_support') and '    container:' in body:
        assert not image_sync
        package_digest = 'a5e52c88121f152ee9cb3a13c68883620719fd89c4acd3ec4b076bdb6d93b352'
        family = 'ci-package-runtime-image-' + package_digest
        assert inputs['shared-key'] == "${{ job.container.id && '" + family + "' || 'ci-shared-native-trusted-v4' }}"
        assert ("image: ${{ needs.plan.outputs.runtimePackageImage == 'true' && "
                "'ghcr.io/nil-studio/oasis7/ci-rust-package-runtime@sha256:" + package_digest + "' || '' }}") in body
        assert 'options: --user 0:0 --init\n' in body
        assert 'preflight "$EXPECTED_SHA" --role ' + name.rsplit('_', 1)[-1] in body[:cache.start()]
        assert inputs['save-if'] == inputs['cache-on-failure'] == 'false'
        inputs['shared-key'] = family if image_package else 'ci-shared-native-trusted-v4'
    else:
        assert not image_sync and not image_package
    env = declared_env(workflow.split("\njobs:\n", 1)[0], 0)
    env.update(declared_env(body.split("    steps:", 1)[0], 4))
    env.update(declared_env(cache[2], 8))
    if image_package:
        env['CARGO_HOME'] = '/home/runner/.cargo'
    if name == 'release_gate_runtime_sync' and '    container:' in body:
        assert env['RUST_TOOLCHAIN'] == '${{ needs.plan.outputs.runtimeSyncToolchain }}'
        # Model the current pinned source here. Different supported source pins
        # are checked independently below and get their real host environment hash.
        env['RUST_TOOLCHAIN'] = declared_env(workflow.split("\njobs:\n", 1)[0], 0)['RUST_TOOLCHAIN']
    prefixes = {"CARGO", "CC", "CFLAGS", "CXX", "CMAKE", "RUST"}
    prefixes.update(inputs.get("env-vars", "").split())
    # rust-cache considers all installed Rust versions, not just the default.
    # Only setup before this exact cache step can contribute to its identity.
    toolchains, default = set(), None
    for command in re.findall(r"^\s+rustup (?:toolchain install|default) [^\n]+$", body[:cache.start()], re.M):
        expanded = re.sub(r"\$\{(\w+)\}|\$(\w+)",
                          lambda match: env.get(match[1] or match[2], match[0]), command)
        args = shlex.split(expanded)
        if args[1:3] == ["toolchain", "install"]:
            toolchains.add(args[3])
        elif args[1] == "default":
            default = args[2]
    if name == 'release_gate_runtime_sync' and '    container:' in body:
        default = env['RUST_TOOLCHAIN']
        toolchains.update({default, env['OASIS7_WASM_TOOLCHAIN']})
    image = re.search(r"^    container:\n      image: ghcr\.io/nil-studio/oasis7/ci-rust-build@sha256:([0-9a-f]{64})$",
                      body, re.M)
    if image:
        before_cache = body[:cache.start()]
        if name in ("web", "build-web-dist"):
            prefix = {
                ecs: "ecs-web", testnet: "testnet-web",
                release: "release-web",
            }[workflow]
            assert inputs.get("shared-key") == prefix + "-ci-rust-build-" + image[1]
            assert inputs.get("save-if") == "false" and inputs.get("cache-on-failure") == "false"
            assert inputs.get("add-rust-environment-hash-key") == "true"
            assert 'cargo +"$RUST_TOOLCHAIN" --version' in before_cache
            assert 'rustup target list --installed --toolchain "$RUST_TOOLCHAIN" | grep -Fx wasm32-unknown-unknown' in before_cache
            assert 'python3 scripts/ci-rust-cache-toolchains.py "$RUST_TOOLCHAIN" "$OASIS7_WASM_TOOLCHAIN"' in before_cache
            nightly = env.get("OASIS7_WASM_TOOLCHAIN", "")
            assert re.fullmatch(r"nightly-\d{4}-\d{2}-\d{2}", nightly)
            toolchains.add(nightly)
        else:
            assert name in ("newapi-bridge-package", "package-linux-x86-64"), name
            assert inputs.get("shared-key") == "newapi-bridge-service-linux-x86-64-ci-rust-build-" + image[1]
            assert inputs.get("save-if") == "${{ github.ref == 'refs/heads/main' && github.workflow_sha == github.sha }}"
            assert inputs.get("cache-on-failure") == "false"
            assert 'rustc +"${RUST_TOOLCHAIN}" -vV' in before_cache
            assert "pkg-config --exists wayland-client x11 alsa libudev openssl" in before_cache
        default = env["RUST_TOOLCHAIN"]
        toolchains.add(default)
    web_image = 'ghcr.io/nil-studio/oasis7/ci-rust-release-web@sha256:fb2595eb37b9236e7387ba4da6f17cef942f8ab85b722f92e7843380e318d5e2'
    web_image_source = 'cf372b4b48d9c586c969e2313b27907875a424f1'
    image_lane = (name == 'web-wasm-cache' and '      image: ' + web_image + '\n' in body) or image_web
    if image_lane:
        before_cache = body[:cache.start()]
        if image_web:
            assert ('python3 scripts/package-source-plan.py --release --mode "$REQUESTED_MODE" '
                    '--release-web-image-source ' + web_image_source) in job_body(workflow, 'plan')
            assert ("image: ${{ needs.plan.outputs.webImageCompatible == 'true' && '" + web_image + "' || '' }}") in body
            source = '$EXPECTED_WORKFLOW_SHA'
            assert 'EXPECTED_WORKFLOW_SHA: ${{ github.workflow_sha }}' in before_cache
            assert 'RUST_RELEASE_WEB_IMAGE' not in body.split('    steps:', 1)[0]
            assert inputs.get('save-if') == 'false'
        else:
            source = '$GITHUB_SHA'
        assert ('python3 scripts/ci-release-web-image.py --preflight --image-source '
                + web_image_source + ' --source "' + source + '"') in before_cache
        helper = (root / 'scripts/ci-release-web-image.py').read_text()
        assert 'run(["rustc", "+" + version, "--version"], rust_env)' in helper
        assert 'if "wasm32-unknown-unknown" not in targets.splitlines():' in helper
        assert 'RUSTUP_AUTO_INSTALL="0"' in helper
        assert env['RUST_RELEASE_WEB_IMAGE'] == web_image
        assert inputs['shared-key'] == 'ci-rust-release-web-' + web_image.split('@sha256:')[1]
        assert inputs['add-rust-environment-hash-key'] == 'true'
        assert inputs['env-vars'] == 'CARGO CC CFLAGS CXX CMAKE RUST'
        compiler = declared_env((root / '.github/workflows/rust.yml').read_text().split('\njobs:\n', 1)[0], 0)
        assert env['RUST_TOOLCHAIN'] == compiler['RUST_TOOLCHAIN']
        toolchains = {env['RUST_TOOLCHAIN'], compiler['OASIS7_WASM_TOOLCHAIN']}
        default = env['RUST_TOOLCHAIN']
        image = re.search(r'@sha256:([0-9a-f]{64})$', web_image)
    assert toolchains and default, f"{name}: verify a pinned toolchain before restoring cache"
    runner = values(body, 4)["runs-on"]
    if runner == (
        "${{ github.event_name == 'pull_request' && "
        "github.event.pull_request.head.repo.full_name == github.repository && "
        "contains(github.event.pull_request.labels.*.name, 'ci-priority') && "
        "'oasis7-priority-linux' || 'ubuntu-24.04' }}"
    ):
        runner = "ubuntu-24.04"
    return {
        "action": cache[1].split(" #", 1)[0], "runner": runner,
        "image": image[1] if image else None,
        "prefix": inputs.get("prefix-key", "v0-rust"),
        "shared-key": inputs.get("shared-key"),
        "environment-hash": inputs.get("add-rust-environment-hash-key", "true"),
        "environment": {key: value for key, value in env.items()
                        if value and any(key.startswith(prefix) for prefix in prefixes)},
        "toolchains": sorted(toolchains), "default-toolchain": default,
        "workspaces": inputs.get("workspaces", ". -> target"),
        "cache-targets": inputs.get("cache-targets", "true"),
        "cache-bin": inputs.get("cache-bin", "true"),
        "cache-directories": inputs.get("cache-directories", ""),
        "cache-provider": inputs.get("cache-provider", "github"),
    }


release = workflow_paths[1].read_text()
rust = (root / ".github/workflows/rust.yml").read_text()
native_cache = (root / ".github/workflows/rust-cache.yml").read_text()
ecs = (root / ".github/workflows/ecs-packages.yml").read_text()

# Trace refs: O7-REQ-d9292810-5229-417f-9fc8-262ee04759c7.
# One repository pool, not a separate allowance for each producer. This is a
# contract for the checked-in block-style env declarations, not a YAML parser.
repository_budget = '30000000000'
# Generated workflows ship separately. Only the exact pre-upgrade template pair
# may still use the previous limit until the CI-Release lands.
import hashlib
prior_templates = {
    'rust.yml': '410771d8f8d8467d9b5c32cda7d9d0f3214989cd4504ce895cecd88dcbf0e681',
    'rust-full.yml': 'f11e4a1fd819847df040bb1d5fc906954533e5b9352f1eb4448ff088deafbd9a',
}
prior_release = all(hashlib.sha256((root / 'ci/workflows' / (name + '.tmpl')).read_bytes()).hexdigest() == digest
                    for name, digest in prior_templates.items())


def expected_budget(name):
    return '20000000000' if prior_release and name in prior_templates else repository_budget



budget_entries = {
    'rust.yml': ('CI_CACHE_REPOSITORY_BUDGET_BYTES',
                 1 if 'uses: ./.github/workflows/_reusable-rust-formal-debug-builds.yml' in rust
                 else (2 if 'uses: ./.github/workflows/_reusable-rust-ordinary-builds.yml' in rust else 3)),
    **({'rust-full.yml': ('CI_CACHE_REPOSITORY_BUDGET_BYTES',
                          2 if 'uses: ./.github/workflows/_reusable-rust-formal-debug-builds.yml' in (root / '.github/workflows/rust-full.yml').read_text() else 3)}
       if (root / '.github/workflows/rust-full.yml').is_file() else {}),
    'ordinary-cache.yml': ('CI_CACHE_REPOSITORY_BUDGET_BYTES', 0),
    '_reusable-ordinary-cache-retry.yml': ('CI_CACHE_REPOSITORY_BUDGET_BYTES', 0),
    'rust-cache.yml': ('CI_CACHE_REPOSITORY_BUDGET_BYTES',
                       4 if 'windows-qualification-cache:' in (root / '.github/workflows/rust-cache.yml').read_text() else 3),
    'ecs-packages.yml': ('ECS_CACHE_REPOSITORY_BUDGET_BYTES',
                         1 if 'container: &ecs-native-container' in ecs else 2),
    'release-packages.yml': ('CI_CACHE_REPOSITORY_BUDGET_BYTES',
                             0 if 'uses: ./.github/workflows/_reusable-package-native.yml' in (root / '.github/workflows/release-packages.yml').read_text() else 2),
    'testnet-packages.yml': ('CI_CACHE_REPOSITORY_BUDGET_BYTES', 0),
    '_reusable-package-native.yml': ('CI_CACHE_REPOSITORY_BUDGET_BYTES', 2),
    **({'_reusable-rust-ordinary-builds.yml': ('CI_CACHE_REPOSITORY_BUDGET_BYTES', 1)}
       if (root / '.github/workflows/_reusable-rust-ordinary-builds.yml').is_file() else {}),
    **({'_reusable-rust-formal-debug-builds.yml': ('CI_CACHE_REPOSITORY_BUDGET_BYTES', 1)}
       if (root / '.github/workflows/_reusable-rust-formal-debug-builds.yml').is_file() else {}),
    'hosted-login-linux-build.yml': ('CI_CACHE_REPOSITORY_BUDGET_BYTES', 1),
}
budget_assignment = re.compile(
    r'^( +)((?:CI|ECS)_CACHE_REPOSITORY_BUDGET_BYTES|'
    r'OASIS7_DEPENDENCY_CACHE_BUDGET_BYTES):[ \t]*([^\n]+)$', re.M)


def check_repository_cache_budgets(workflows):
    declared = {name for name, text in workflows.items() if budget_assignment.search(text)}
    assert declared == set(budget_entries), ('unregistered or missing budget entrypoints', declared)
    for name, (variable, dependency_steps) in budget_entries.items():
        text = workflows[name]
        header = text.split('\njobs:\n', 1)[0]
        assert declared_env(header, 0).get(variable) == expected_budget(name), (name, 'repository budget')
        reference = '${{ env.' + variable + ' }}'
        expected = [(2, variable, expected_budget(name))]
        if name in ('rust.yml', 'rust-full.yml'):
            formal = {
                role: (
                    job_body(workflows['_reusable-rust-formal-debug-builds.yml'], 'formal-debug-build-trusted')
                    if role == 'debug' and '_reusable-rust-formal-debug-builds.yml' in workflows
                    else job_body(text, f'formal-{role}-build-trusted')
                )
                for role in ('debug', 'endpoint')
            }
            image_bound = {role for role, body in formal.items()
                           if 'RUST_FORMAL_BUILD_IMAGE: *formal-trusted-image' in body}
            if image_bound:
                assert image_bound == set(formal), 'both Formal cache producers must use the same image'
                pinned = re.search(r'^      image: &formal-trusted-image ghcr[.]io/nil-studio/oasis7/ci-rust-build@sha256:([a-f0-9]{64})$', formal['debug'], re.M)
                assert pinned, 'Formal cache budget must be bound to a fixed image'
                for role, body in formal.items():
                    assert f'OASIS7_DEPENDENCY_CACHE_FAMILY: formal-{role}-image' in body
                    assert f'shared-key: ci-formal-{role}-deps-image-{pinned[1]}' in body
                    assert budget_assignment.findall(body) == [(' ' * 10, 'OASIS7_DEPENDENCY_CACHE_BUDGET_BYTES', reference)]
        if name == 'rust-full.yml':
            writer = job_body(text, 'full-regression')
            assert 'OASIS7_DEPENDENCY_CACHE_FAMILY: full-regression' in writer
            assert budget_assignment.findall(writer) == [(' ' * 10, 'OASIS7_DEPENDENCY_CACHE_BUDGET_BYTES', reference)]
            assert not budget_assignment.findall(job_body(text, 'candidate-full-regression'))
        expected += [(10, 'OASIS7_DEPENDENCY_CACHE_BUDGET_BYTES', reference)] * dependency_steps
        if name == 'ecs-packages.yml':
            expected.append((10, 'CI_CACHE_REPOSITORY_BUDGET_BYTES', reference))
            maintenance = job_body(text, 'cache-maintenance')
            assert 'CI_CACHE_REPOSITORY_BUDGET_BYTES: ' + reference in maintenance
        actual = [(len(indent), key, value.strip().strip("\"'"))
                  for indent, key, value in budget_assignment.findall(text)]
        assert sorted(actual) == sorted(expected), (name, 'budget override or broken forwarding', actual)
        assert '--repository-budget-bytes' not in text, (name, 'CLI must not override the workflow budget')
        assert not re.search(r'\b(?:CI|ECS)_CACHE_REPOSITORY_BUDGET_BYTES=', text), \
            (name, 'shell must not override the workflow budget')


# Scan all entrypoints, so a new budget-bearing workflow cannot silently escape
# the inventory. Read-only consumers without budgets need no artificial writer.
budget_workflows = {path.name: path.read_text(encoding='utf-8')
                    for suffix in ('*.yml', '*.yaml')
                    for path in (root / '.github/workflows').glob(suffix)}
check_repository_cache_budgets(budget_workflows)
budget_negative_cases = 0


def reject_budget_mutation(workflows, label):
    global budget_negative_cases
    try:
        check_repository_cache_budgets(workflows)
    except AssertionError:
        budget_negative_cases += 1
    else:
        raise AssertionError(('budget regression was not detected', label))


for name, (variable, dependency_steps) in budget_entries.items():
    text = budget_workflows[name]
    declaration = re.search(rf'^  {variable}: [^\n]+\n', text, re.M)[0]
    current = expected_budget(name)
    other = '20000000000' if current == repository_budget else repository_budget
    for label, replacement in (
        ('wrong release budget', declaration.replace(current, other)),
        ('old 10 GB', declaration.replace(current, '10000000000')),
        ('30 GiB instead of decimal GB', declaration.replace(current, '32212254720')),
        ('missing declaration', ''),
        ('duplicate declaration', declaration + declaration),
    ):
        reject_budget_mutation(budget_workflows | {name: text.replace(declaration, replacement, 1)},
                               (name, label))
    shadow = ('\njobs:\n  budget-shadow-fixture:\n    runs-on: ubuntu-24.04\n'
              f'    env:\n      {variable}: "10000000000"\n'
              '    steps:\n      - run: "true"\n')
    reject_budget_mutation(budget_workflows | {name: text.replace('\njobs:\n', shadow, 1)},
                           (name, 'job override'))
    if not dependency_steps:
        continue
    for index, forwarded in enumerate(re.finditer(
            r'^          OASIS7_DEPENDENCY_CACHE_BUDGET_BYTES: [^\n]+\n', text, re.M)):
        for label, replacement in (
            ('stale upload budget', '          OASIS7_DEPENDENCY_CACHE_BUDGET_BYTES: "10000000000"\n'),
            ('missing upload budget', ''),
            ('duplicate upload budget', forwarded[0] + forwarded[0]),
        ):
            mutated = text[:forwarded.start()] + replacement + text[forwarded.end():]
            reject_budget_mutation(budget_workflows | {name: mutated}, (name, index, label))
reject_budget_mutation({name: text.replace(repository_budget, '10000000000')
                        for name, text in budget_workflows.items()}, 'all entrypoints consistently wrong')
reject_budget_mutation(budget_workflows | {
    'ecs-packages.yml': budget_workflows['ecs-packages.yml'].replace(
        'CI_CACHE_REPOSITORY_BUDGET_BYTES: ${{ env.ECS_CACHE_REPOSITORY_BUDGET_BYTES }}',
        'CI_CACHE_REPOSITORY_BUDGET_BYTES: "10000000000"')}, 'stale ECS maintenance bridge')
reject_budget_mutation(budget_workflows | {
    'unregistered-budget.yml': 'env:\n  CI_CACHE_REPOSITORY_BUDGET_BYTES: "30000000000"\n'},
    'new budget-bearing workflow')
print(f'ok: {len(budget_entries)} release-specific repository budgets and forwarding; {budget_negative_cases} drift mutations rejected')

native_gates = ("release_gate_runtime_core", "release_gate_runtime_support",
                "release_gate_soak")
for name in native_gates:
    assert cache_identity(release, name)["shared-key"] == "ci-shared-native-trusted-v4", name
for workflow in (release,):
    for name in ('release_gate_runtime_core', 'release_gate_runtime_support'):
        if '    container:' in job_body(workflow, name):
            image = cache_identity(workflow, name, image_package=True)
            assert image['shared-key'] == 'ci-package-runtime-image-a5e52c88121f152ee9cb3a13c68883620719fd89c4acd3ec4b076bdb6d93b352'
            with_image = job_body(workflow, name)
            invalid = workflow.replace(with_image, with_image.replace('a5e52c88121f152ee9cb3a13c68883620719fd89c4acd3ec4b076bdb6d93b352', '0' * 64))
            try:
                cache_identity(invalid, name, image_package=True)
            except AssertionError:
                pass
            else:
                raise AssertionError('wrong package image accepted')
    assert cache_identity(workflow, 'release_gate_runtime_sync')['shared-key'] == 'ci-ordinary-image-43b1947a9f5f2aade48713c17cacfa94a974a4ae2beb9109717c7e2aa975aa93'
    assert "save-if: false" in job_body(workflow, 'release_gate_runtime_sync')
    assert "    cache-mode: read\n" in job_body(workflow, 'release_gate_runtime_sync')
for wf_label, wf_text, allow_candidate in (
    ("testnet-packages.yml", testnet, True),
    ("release-packages.yml", release, False),
):
    assert "full-regression-qualification" not in wf_text, wf_label
    plan_body = job_body(wf_text, "plan")
    assert "    cache-mode: none\n" in plan_body, wf_label
    assert "    permissions:\n      contents: read\n      actions: read\n" in plan_body, wf_label
    assert "      - uses: actions/checkout@" in plan_body and "ref: ${{ github.workflow_sha }}\n" in plan_body, wf_label
    assert "          fetch-depth: 0\n" in plan_body, wf_label
    assert "          persist-credentials: false\n" in plan_body, wf_label
    assert plan_body.count("GH_TOKEN:") == 1, wf_label
    assert "      - name: Require complete CI for the exact package source\n" in plan_body, wf_label
    assert "SOURCE_SHA: ${{ steps.source.outputs.checkoutSha }}" in plan_body, wf_label
    assert "GITHUB_WORKFLOW_SHA: ${{ github.workflow_sha }}" in plan_body, wf_label
    expected_cmd = (
        'run: python3 scripts/ci-full-result.py verify --source "$SOURCE_SHA" --allow-candidate-source\n'
        if allow_candidate
        else 'run: python3 scripts/ci-full-result.py verify --source "$SOURCE_SHA"\n'
    )
    assert expected_cmd in plan_body, wf_label
    if not allow_candidate:
        assert "--allow-candidate-source" not in plan_body, wf_label
    assert plan_body.index("id: source\n") < plan_body.index("name: Require complete CI for the exact package source\n"), wf_label

for name in ("release_gate_runtime_core", "release_gate_runtime_support", "release_gate_runtime_sync",
             "release_gate_soak", "release_gate_web", "build-web-dist"):
    if name != "build-web-dist":
        assert "    needs: plan\n" in job_body(release, name), (
            f"release-packages.yml {name} must wait for plan (with inlined full-regression qualification) to fail fast"
        )
    expected = cache_identity(release, name)
    if name in native_gates:
        if "  shared-native-cache:\n" in native_cache:
            assert expected == cache_identity(native_cache, "shared-native-cache"), (name, "native writer identity differs")
        assert "save-if: false" in job_body(release, name)
        assert "    cache-mode: read\n" in job_body(release, name)

web_identity = cache_identity(native_cache, "web-wasm-cache")
legacy_web_identity = cache_identity(release, "release_gate_web")
assert legacy_web_identity["shared-key"] == "release-packages-web-wasm-trusted-v3"
new_web_image = web_identity["image"] is not None
assert web_identity["shared-key"] == ('ci-rust-release-web-' + web_identity['image'] if new_web_image
                                      else 'release-packages-web-wasm-trusted-v3')
if new_web_image:
    for workflow in (release,):
        assert cache_identity(workflow, 'release_gate_web', image_web=True) == web_identity
    for workflow, name, selected in ((native_cache, 'web-wasm-cache', False),
                                      (release, 'release_gate_web', True)):
        for broken in (
                workflow.replace('shared-key: ci-rust-release-web-', 'shared-key: unrelated-'),
                workflow.replace('env-vars: CARGO CC CFLAGS CXX CMAKE RUST', 'env-vars: CARGO'),
                workflow.replace('ci-rust-release-web@sha256:', 'ci-rust-build@sha256:'),
                workflow.replace(' --preflight --image-source ', ' --lookup-only --image-source '),
                workflow.replace('--release-web-image-source cf372b4b48d9c586c969e2313b27907875a424f1',
                                 '--release-web-image-source ' + '0' * 40) if selected else workflow.replace(
                                 '--image-source cf372b4b48d9c586c969e2313b27907875a424f1',
                                 '--image-source ' + '0' * 40)):
            try:
                cache_identity(broken, name, image_web=selected)
            except AssertionError:
                pass
            else:
                raise AssertionError((name, 'image cache drift must be rejected'))
for workflow, names in ((release, ("release_gate_web",)),
                        (rust, ("viewer-js-required", "viewer-performance-report"))):
    for name in names:
        if name == "viewer-performance-report" and "\n  viewer-performance-report:\n" not in workflow:
            continue
        identity = cache_identity(workflow, name)
        body = job_body(workflow, name)
        header = body.split("    steps:", 1)[0]
        if name in ("viewer-js-required", "viewer-performance-report") and "    container:\n" in header:
            image = re.search(
                r"(?m)^      image: \$\{\{ needs\.select\.outputs\.viewer_image_compatible == 'true' && "
                r"'ghcr\.io/nil-studio/oasis7/ci-rust-viewer@sha256:([0-9a-f]{64})' \|\| '' \}\}$", header)
            assert image, (name, "Viewer image and historical host fallback must share the compatibility decision")
            assert "      VIEWER_IMAGE_COMPATIBLE: ${{ needs.select.outputs.viewer_image_compatible }}\n" in header
            assert identity["shared-key"] == (
                "${{ env.VIEWER_IMAGE_COMPATIBLE == 'true' && 'ci-rust-viewer-" + image[1]
                + "' || 'release-packages-web-wasm-trusted-v3' }}"
            ), (name, "Viewer image cache must use only its digest namespace")
            assert "cache-mode: write" not in header and "\ncache-mode: read\n" in workflow
            assert "actions/cache/save@" not in body and "OASIS7_DEPENDENCY_CACHE_" not in body
            identity["shared-key"] = legacy_web_identity["shared-key"]
        assert identity == legacy_web_identity, (name, "historical host Web cache inputs differ")
        assert "save-if: false" in body
package_readers = [cache_identity(release, "build-web-dist")]
assert all(reader["image"] for reader in package_readers)
assert len({reader["image"] for reader in package_readers}) == 1
assert len({reader["shared-key"] for reader in [*package_readers, web_identity]}) == 2
for workflow in (release,):
    body = job_body(workflow, "build-web-dist")
    job_mode = values(body.split("    steps:", 1)[0], 4).get("cache-mode")
    workflow_mode = values(workflow.split("\njobs:\n", 1)[0], 0).get("cache-mode")
    assert (job_mode or workflow_mode) == "read"
    assert "dependency-cache-tools" not in body and "OASIS7_DEPENDENCY_CACHE_" not in body
    assert "actions/cache/save@" not in body and "actions/cache@" not in body
testnet_web_identity = cache_identity(testnet, "build-web-dist")
testnet_web_build = job_body(testnet, "build-web-dist")
assert "save-if: false" in testnet_web_build
if testnet_web_identity["image"]:
    assert "\ncache-mode: read\n" in testnet
    assert "    cache-mode: write\n" not in testnet_web_build
    assert testnet_web_identity["shared-key"] != web_identity["shared-key"]
else:
    assert testnet_web_identity == legacy_web_identity, "Testnet host Web cache inputs differ"
ecs_web_identity = cache_identity(ecs, "web")
assert ecs_web_identity["image"], "ECS web requires the digest-scoped image reader"
assert ecs_web_identity["shared-key"] != web_identity["shared-key"]
assert "    cache-mode: read\n" in job_body(release, "release_gate_web")
release_web_build = job_body(release, "build-web-dist")
assert "    cache-mode: read\n" in release_web_build
assert "dependency-cache-tools" not in release_web_build
assert "OASIS7_DEPENDENCY_CACHE_" not in release_web_build
web_writer = job_body(native_cache, "web-wasm-cache")
assert "    cache-mode: write\n" in web_writer
assert "OASIS7_DEPENDENCY_CACHE_SOURCE_SHA: ${{ github.sha }}" in web_writer
assert "cache-on-failure: false" in web_writer
save_expression = re.search(r"^          save-if: \$\{\{ (.*) \}\}$", web_writer, re.M)[1]
for ref, workflow_sha, event, mode, status, guard in itertools.product(
    ("refs/heads/main", "refs/heads/candidate", "refs/tags/v1.0.0"),
    ("event", "other-workflow"), ("schedule", "workflow_dispatch", "push", "pull_request"),
    ("full", "", "pr-fast"), ("success", "failure", "cancelled"), ("true", "false", "")):
    expression = save_expression
    context = {"github.ref": ref,
               "github.workflow_sha": workflow_sha, "github.sha": "event",
               "github.event_name": event, "inputs.run_mode": mode, "job.status": status,
               "steps.dependency-cache-tools.outputs.guard_ready": guard}
    for key in sorted(context, key=len, reverse=True):
        expression = expression.replace(key, repr(context[key]))
    expected = (ref == "refs/heads/main" and workflow_sha == "event" and status == "success"
                and guard == "true" and (event in ("push", "schedule") or event == "workflow_dispatch" and mode == "full"))
    assert eval(expression.replace("&&", " and ").replace("||", " or "), {"__builtins__": {}}) == expected

# Maintenance is optional to packaging and never an artifact/publish gate.
# Its bounded recovery runs under the same mutex before the first writer and
# after both writers' post actions. Tags and older planned sources stay read-only.
def release_condition(name):
    body = caller_job_body(release, name)
    match = re.search(r"^    if: >-\n(.*?)(?=^    \S)", body, re.M | re.S)
    assert match, (name, "explicit status propagation is required")
    return " ".join(match[1].split())

def evaluate(predicate, context, cancelled=False):
    predicate = predicate.replace("always()", "True").replace("!cancelled()", str(not cancelled))
    predicate = predicate.replace("!inputs.canonical_only_web",
                                  str(not context.get("inputs.canonical_only_web", False)))
    for key in sorted(context, key=len, reverse=True):
        predicate = predicate.replace(key, repr(context[key]))
    predicate = re.sub(r"(?<![A-Za-z0-9_'\"])true(?![A-Za-z0-9_'\"])", "True", predicate)
    predicate = re.sub(r"!(?!=)", "not ", predicate)
    return eval(predicate.replace("&&", " and ").replace("||", " or "), {"__builtins__": {}})

base_context = {"github.ref": "refs/heads/main", "github.event_name": "workflow_dispatch",
                "github.workflow_sha": "event", "github.sha": "event",
                "needs.plan.outputs.checkoutSha": "event", "needs.plan.outputs.readOnly": "false",
                "needs.plan.result": "success",
                "needs.build-web-dist.result": "success", "needs.package-native.result": "success",
                "needs.release_gate.result": "success"}
for name in ("cache-bootstrap-maintenance", "cache-maintenance"):
    body = job_body(release, name)
    assert "    cache-mode: none\n" in body
    assert "      contents: read\n      actions: write\n" in body
    assert "      group: ci-cache-maintenance-main\n      cancel-in-progress: false\n" in body
    assert "run: python3 scripts/ci-cache-maintenance.py --recover --apply" in body
    assert "CACHE_MAINTENANCE_SOURCE_SHA: ${{ needs.plan.outputs.checkoutSha }}" in body
    assert "ref: ${{ github.sha }}" in body and "persist-credentials: false" in body
    assert "--current" not in body and "--bootstrap" not in body
    predicate = release_condition(name)
    assert evaluate(predicate, base_context)
    assert not evaluate(predicate, base_context, cancelled=True)
    for change in ({"github.ref": "refs/tags/v1"}, {"github.ref": "refs/heads/candidate"},
                   {"github.event_name": "push"}, {"github.workflow_sha": "stale"},
                   {"needs.plan.outputs.checkoutSha": "old-tag"}, {"needs.plan.result": "failure"},
                   {"needs.plan.outputs.readOnly": "true"}):
        assert not evaluate(predicate, base_context | change), (name, change)
assert "    needs: plan\n" in job_body(release, "cache-bootstrap-maintenance")
assert "    needs: [plan, build-web-dist, package-native]\n" in job_body(release, "cache-maintenance")
for web, native in itertools.product(("success", "failure", "skipped", "cancelled"), repeat=2):
    actual = evaluate(release_condition("cache-maintenance"), base_context |
        {"needs.build-web-dist.result": web, "needs.package-native.result": native})
    assert actual == ("success" in (web, native)), (web, native)
assert "    needs: [plan, release_gate, cache-bootstrap-maintenance]\n" in caller_job_body(release, "build-web-dist")
assert "    needs: [plan, package-native]\n" in job_body(release, "publish-release")
assert "    needs:\n      - plan\n      - package-native\n      - build-web-dist\n" in job_body(release, "package-index")
assert not evaluate(release_condition("publish-release"), base_context | {"needs.plan.outputs.readOnly": "true"})
assert evaluate(release_condition("package-index"), base_context | {"needs.plan.outputs.readOnly": "true"})
assert not evaluate(release_condition("package-index"), base_context)
# Explicit canonical-only Release now builds actual Web + native installer
# artifacts after release gate, but must never run cache maintenance or publish.
# This tests the live job predicates rather than only presence of YAML words.
only_web = base_context | {"inputs.canonical_only_web": True}
assert evaluate(release_condition("build-web-dist"), only_web)
assert not evaluate(release_condition("build-web-dist"), only_web | {
    "needs.release_gate.result": "failure"})
assert evaluate(release_condition("package-native"), only_web)
assert "!inputs.canonical_only_web" not in release_condition("package-native")
for change in ({"needs.plan.result": "failure"},
               {"needs.build-web-dist.result": "failure"}):
    assert not evaluate(release_condition("package-native"), only_web | change), change
assert not evaluate(release_condition("package-native"), only_web, cancelled=True)
for name in ("cache-bootstrap-maintenance", "cache-maintenance",
             "publish-release", "package-index"):
    assert not evaluate(release_condition(name), only_web), name
    assert "!inputs.canonical_only_web" in release_condition(name), name
for name, required in (("build-web-dist", "release_gate"),
                       ("package-native", "build-web-dist"), ("publish-release", "package-native")):
    body = job_body(release, name)
    assert "cache-maintenance" not in body
    for plan, producer, maintenance in itertools.product(
            ("success", "failure", "skipped", "cancelled", "unknown"), repeat=3):
        context = base_context | {"needs.plan.result": plan, "needs." + required + ".result": producer,
                                  "needs.cache-bootstrap-maintenance.result": maintenance}
        expected = plan == producer == "success"
        assert evaluate(release_condition(name), context) == expected, (name, context)
        assert not evaluate(release_condition(name), context, cancelled=True)

# Native Release and the independent Web writer use the final-archive hook. Admission
# failure can only skip optional caching, while original compile gates survive.
assert "NODE_OPTIONS:" not in release.split("\njobs:\n", 1)[0]
assert "NODE_OPTIONS:" not in native_cache.split("\njobs:\n", 1)[0]
for workflow, name, source in ((release, "package-native", "needs.plan.outputs.checkoutSha"),
                               (native_cache, "web-wasm-cache", "github.sha")):
    body = job_body(workflow, name)
    assert "      contents: read\n      actions: read\n" in body
    assert "actions: write" not in body
    assert "python3 scripts/ci-rust-cache-admission.py install-release" in body
    for step in re.findall(r"^      - (.*?)(?=^      - |\Z)", body, re.M | re.S):
        if "Swatinem/rust-cache@" not in step:
            if "continue-on-error: true" in step:
                if name == "web-wasm-cache":
                    assert step.startswith("name: Install Web cache admission")
                else:
                    assert (step.startswith("name: Install Release cache admission")
                            or step.startswith("name: Install native dependency cache admission"))
            continue
        for required in ("continue-on-error: true", "cache-provider: github", "cache-on-failure: false",
                         "NODE_OPTIONS: ${{ steps.dependency-cache-tools.outputs.node_options }}",
                         "OASIS7_DEPENDENCY_CACHE_PYTHON: ${{ steps.dependency-cache-tools.outputs.python }}",
                         "OASIS7_DEPENDENCY_CACHE_SOURCE_SHA: ${{ " + source + " }}",
                         "OASIS7_DEPENDENCY_CACHE_BUDGET_BYTES: ${{ env.CI_CACHE_REPOSITORY_BUDGET_BYTES }}"):
            assert required in step, (name, required)
        save = re.search(r"^          save-if: \$\{\{ (.*) \}\}$", step, re.M)[1]
        context = base_context | {"job.status": "success",
                  "steps.dependency-cache-tools.outputs.guard_ready": "true",
                  "steps.linux-package-cache-write.outputs.save": "true", "inputs.run_mode": "full"}
        assert evaluate(save, context)
        for change in ({"job.status": "failure"}, {"job.status": "cancelled"},
                       {"steps.dependency-cache-tools.outputs.guard_ready": ""},
                       {"steps.dependency-cache-tools.outputs.guard_ready": "false"},
                       {source: "old-source"}):
            assert not evaluate(save, context | change), (name, change)
testnet_linux = next(step for step in cache_steps(testnet, workflow_paths[0]) if "if: runner.os == 'Linux'" in step)
if linux_images:
    assert "NODE_OPTIONS: ${{ steps.dependency-cache-tools.outputs.node_options }}" in testnet_linux
    assert "OASIS7_DEPENDENCY_CACHE_PYTHON: ${{ steps.dependency-cache-tools.outputs.python }}" in testnet_linux
    assert "OASIS7_DEPENDENCY_CACHE_FAMILY: testnet-linux-image" in testnet_linux
else:
    assert "steps.dependency-cache-tools.outcome == 'success'" in testnet_linux
    assert "PATH: ${{ steps.dependency-cache-tools.outputs.path }}" in testnet_linux
    assert "OASIS7_DEPENDENCY_CACHE_FAMILY: testnet-linux" in testnet_linux
assert "cache-provider: github" in testnet_linux

# An older planned tag may not contain the normalizer. Both the normalizer and
# its new cache step must then be skipped while the original cold build remains.
normalizer = "scripts/ci-rust-cache-toolchains.py"
for workflow, names in ((release, (*native_gates, "release_gate_web", "build-web-dist")),
                        (testnet, ("build-web-dist",)), (ecs, ("web", "native"))):
    for name in names:
        body = job_body(workflow, name)
        steps = re.findall(r"^      - (.*?)(?=^      - |\Z)", body, re.M | re.S)
        guarded = [step for step in steps if normalizer in step or "Swatinem/rust-cache@" in step]
        if workflow == ecs and name == "native":
            assert len(guarded) == 3, "ECS shared native steps require one normalizer and two exclusive cache paths"
            normal, candidate, image = guarded
            assert f"if: hashFiles('{normalizer}') != ''" in normal
            assert f"if: github.job == 'native' && hashFiles('{normalizer}') != ''" in candidate
            assert "save-if: false" in candidate
            if 'container: &ecs-native-container' in body:
                assert '"$RUST_TOOLCHAIN" "$OASIS7_WASM_TOOLCHAIN"' in normal
                assert "shared-key: ${{ env.ECS_NATIVE_DEPENDENCY_NAMESPACE }}" in candidate
                assert "cache-provider: github" in candidate
                assert "GH_TOKEN" not in candidate
            else:
                assert "if [[ \"$GITHUB_JOB\" == 'native-trusted' ]]; then" in normal
                assert 'toolchains+=("$OASIS7_WASM_TOOLCHAIN")' in normal
                assert "shared-key: oasis7-ecs-native-linux-ecs-v2" in candidate
            assert f"if: github.job == 'native-trusted' && hashFiles('{normalizer}') != '' && steps.image-dependency-cache-tools.outputs.guard_ready == 'true'" in image
            assert "NODE_OPTIONS: ${{ steps.image-dependency-cache-tools.outputs.node_options }}" in image
            continue
        web_image_reader = (name == 'release_gate_web' and '    container:' in body)
        if web_image_reader:
            assert len(guarded) == 3, (name, 'one host normalizer and exclusive host/image cache steps')
            assert "if: env.RELEASE_WEB_IMAGE_COMPATIBLE == 'true'" in guarded[2]
            assert 'ci-rust-cache-toolchains.py' not in guarded[2]
            assert 'save-if: false' in guarded[2]
            cache_identity(workflow, name, image_web=True)
            guarded = guarded[:2]
        assert len(guarded) == 2, (name, "one normalizer and one cache expected")
        for step in guarded:
            guard = f"if: hashFiles('{normalizer}') != ''"
            if web_image_reader:
                guard = f"if: env.RELEASE_WEB_IMAGE_COMPATIBLE != 'true' && (hashFiles('{normalizer}') != '')"
                assert re.search(r"^        " + re.escape(guard) + "$", step, re.M), name
                continue
            if name == "build-web-dist" and "uses: ./.github/workflows/_reusable-package-web-dist.yml" in caller_job_body(workflow, name):
                reusable_guard = (
                    f"if: inputs.use_rust_cache && hashFiles('{normalizer}') != '' && "
                    "(!inputs.allow_historical_toolchain || steps.source-toolchain.outputs.image_toolchain == 'true')"
                )
                assert re.search(r"^        " + re.escape(reusable_guard) + "$", step, re.M), name
            elif name == "build-web-dist" and workflow == release:
                guard += " && steps.source-toolchain.outputs.image_toolchain == 'true'"
                assert re.search(r"^        " + re.escape(guard) + "$", step, re.M), name
            else:
                assert guard in step, name
        assert body.index(f"python3 {normalizer}") < body.index("Swatinem/rust-cache@"), name
        keeps_wasm_toolchain = (name in native_gates
                                or (workflow == ecs and name == "web")
                                or (name == "build-web-dist" and (
                                    workflow == release
                                    or workflow == testnet and testnet_web_identity["image"] is not None
                                )))
        for command in re.findall(r"^\s+(?:run: )?python3 scripts/ci-rust-cache-toolchains.py (.*)$", body, re.M):
            assert ('"$OASIS7_WASM_TOOLCHAIN"' in command) == keeps_wasm_toolchain

# Run the real logging pipelines with failing upstream commands. Merely finding
# the word pipefail would not establish that tee cannot hide a gate failure.
for workflow in (release,):
    for name in ("release_gate_runtime_core", "release_gate_runtime_support", "release_gate_runtime_sync"):
        body = job_body(workflow, name)
        blocks = re.findall(r"^      - name: ([^\n]+)\n(.*?)(?=^      - |\Z)", body, re.M | re.S)
        gate = next(block for title, block in blocks if title.startswith("Run runtime"))
        assert "shell: bash" in gate
        script = textwrap.dedent(gate.split("        run: |\n", 1)[1])
        with tempfile.TemporaryDirectory() as directory:
            fixture = Path(directory)
            (fixture / "scripts").mkdir()
            filenames = (("sync-m1-builtin-wasm-artifacts.sh", "sync-m4-builtin-wasm-artifacts.sh",
                          "sync-m5-builtin-wasm-artifacts.sh") if name == "release_gate_runtime_sync"
                         else ("ci-tests.sh",))
            for filename in filenames:
                path = fixture / "scripts" / filename
                path.write_text('#!/bin/sh\n[ "${0##*/}" != "$TEST_FAIL_SCRIPT" ] || exit 23\n')
                path.chmod(0o755)
            fixture_sha = "0" * 40
            current_sync = name == 'release_gate_runtime_sync' and 'package-release-runtime-sync-container.py' in gate
            if current_sync:
                tool_dir = fixture / 'runtime-sync-tools'
                tool_dir.mkdir()
                (tool_dir / 'package-runtime-sync-check.sh').write_bytes((root / 'scripts/package-runtime-sync-check.sh').read_bytes())
                (tool_dir / 'package-release-runtime-sync-container.py').write_bytes((root / 'scripts/package-release-runtime-sync-container.py').read_bytes())
                summary = fixture / 'scripts/ci-m1-wasm-summary.sh'
                summary.write_text('#!/bin/bash\nset -euo pipefail\nmodule=\nwhile (( $# )); do\n'
                                   '  if [[ "$1" == --module-set ]]; then module="$2"; shift 2; else shift; fi\n'
                                   'done\nname="sync-${module}-builtin-wasm-artifacts.sh"\necho "$name"\n'
                                   '[[ "$name" != "$TEST_FAIL_SCRIPT" ]] || exit 23\n')
                summary.chmod(0o755)
                subprocess.run(['git', 'init', '-q', str(fixture)], check=True)
                subprocess.run(['git', 'add', '.'], cwd=fixture, check=True)
                subprocess.run(['git', '-c', 'user.name=Fixture', '-c', 'user.email=f@example.invalid',
                                '-c', 'commit.gpgsign=false', 'commit', '-qm', 'fixture'], cwd=fixture, check=True)
                fixture_sha = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=fixture, text=True).strip()
            lanes = ("false", "true") if (
                name == "release_gate_runtime_sync"
                or name == "release_gate_runtime_core" and "USE_CORE_IMAGE:" in gate
            ) else ("false",)
            if current_sync:
                lanes = ('direct',)
            (fixture / "oasis7-runtime-core-image.sh").write_text(
                'test "$1" = --core || exit 24\nexec ./scripts/ci-tests.sh full-core\n')
            launcher = fixture / "oasis7-runtime-sync-image.sh"
            launcher.write_text('exec bash --noprofile --norc -e -o pipefail -s\n')
            for lane in lanes:
                for filename in filenames:
                    if current_sync:
                        previous = fixture / '.tmp/release_gate_runtime_sync/runtime-sync-checks.log'
                        previous.unlink(missing_ok=True)  # Only this fixture's preceding case log.
                    result = subprocess.run(
                        ["bash", "--noprofile", "--norc", "-e", "-o", "pipefail", "-c", script],
                        cwd=fixture, env=dict(os.environ, TEST_FAIL_SCRIPT=filename,
                                              USE_IMAGE=lane, USE_CORE_IMAGE=lane,
                                              EXPECTED_SHA=fixture_sha, RUNNER_TEMP=str(fixture)),
                        capture_output=True, text=True)
                    assert result.returncode == 23, (name, lane, filename, result.stdout, result.stderr)
                    report = fixture / ".tmp/release_gate_runtime_sync/runtime-sync-checks.log"
                    if name == "release_gate_runtime_sync":
                        assert filename in report.read_text()
        if name != "release_gate_runtime_sync":
            assert "fetch-depth: 0" in body, "frozen fixture history must be available"
            assert 'scripts/doc-governance-requirements.txt' in body
            assert 'OASIS7_PRODUCT_DOC_BASE=' in body and 'OASIS7_PRODUCT_DOC_HEAD=' in body
            assert "git rev-parse --verify 'HEAD^1'" in body
            assert "git rev-parse --verify 'HEAD^{commit}'" in body

launcher = root / "scripts/package-release-runtime-sync-image.sh"
if "Select runtime sync image" in release or "Select runtime core image" in release:
    with tempfile.TemporaryDirectory() as directory:
        checkout = Path(directory)
        subprocess.run(["git", "init", "-q", str(checkout)], check=True)
        toolchain = checkout / "rust-toolchain.toml"
        toolchain.write_bytes((root / toolchain.name).read_bytes())
        subprocess.run(["git", "add", toolchain.name], cwd=checkout, check=True)
        subprocess.run(["git", "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
                        "-c", "commit.gpgsign=false", "commit", "-qm", "toolchain"],
                       cwd=checkout, check=True)
        source = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=checkout, text=True).strip()
        output = checkout / "github-output"
        env = dict(os.environ, GITHUB_REPOSITORY="nil-studio/oasis7", GITHUB_JOB="release_gate_runtime_sync",
                   GITHUB_EVENT_NAME="workflow_dispatch", GITHUB_REF="refs/heads/main",
                   GITHUB_WORKFLOW_REF="nil-studio/oasis7/.github/workflows/release-packages.yml@refs/heads/main",
                   GITHUB_SHA=source, GITHUB_WORKFLOW_SHA=source, EXPECTED_SHA=source,
                   RUNNER_ENVIRONMENT="github-hosted", RUNNER_OS="Linux", RUNNER_ARCH="X64",
                   GITHUB_OUTPUT=str(output))

        def select(expected, mode="--select", **overrides):
            output.write_text("")
            subprocess.run(["bash", str(launcher), mode], cwd=checkout,
                           env=env | overrides, check=True)
            assert output.read_text() == f"enabled={expected}\n", overrides

        legacy_sync = "Select runtime sync image" in release
        if legacy_sync:
            select("true")
            tag = "refs/tags/2026-11-26_v1"
            push = dict(GITHUB_EVENT_NAME="push", GITHUB_REF=tag,
                        GITHUB_WORKFLOW_REF=f"nil-studio/oasis7/.github/workflows/release-packages.yml@{tag}")
            select("true", **push)
            select("false", **(push | {"EXPECTED_SHA": "0" * 40}))
            select("false", GITHUB_REPOSITORY="example/oasis7")
            select("false", RUNNER_ENVIRONMENT="self-hosted")
            select("false", GITHUB_REF="refs/heads/candidate")
            select("false", GITHUB_EVENT_NAME="pull_request")
            select("false", GITHUB_WORKFLOW_SHA="0" * 40)
        if "Select runtime core image" in release:
            core_job = {"GITHUB_JOB": "release_gate_runtime_core"}
            select("false", "--select-core", **core_job)
            select("false", "--select-core")
            driver = checkout / "scripts/ci-tests.sh"
            driver.parent.mkdir()
            driver.write_bytes((root / "scripts/ci-tests.sh").read_bytes())
            subprocess.run(["git", "add", "scripts/ci-tests.sh"], cwd=checkout, check=True)
            subprocess.run(["git", "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
                            "-c", "commit.gpgsign=false", "commit", "-qm", "core driver"],
                           cwd=checkout, check=True)
            new = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=checkout, text=True).strip()
            current = dict(EXPECTED_SHA=new, GITHUB_SHA=new, GITHUB_WORKFLOW_SHA=new)
            select("true", "--select-core", **core_job, **current)
            select("false", "--select-core", **core_job, **(current | {"EXPECTED_SHA": source}))
            select("false", "--select-core", **core_job, **(current | {"GITHUB_EVENT_NAME": "pull_request"}))
            result = subprocess.run(["bash", str(launcher), "--select"], cwd=checkout, env=env | core_job | current, capture_output=True)
            assert result.returncode != 0
        toolchain.write_text(toolchain.read_text().replace("1.96.0", "1.92.0"))
        if legacy_sync:
            select("false")
        else:
            select("false", "--select-core", **core_job, **current)

# The whole sync job now executes in the fixed image; old toolchains still take
# the original host path. Validate preflight order before any source execution.
sync_pin = '43b1947a9f5f2aade48713c17cacfa94a974a4ae2beb9109717c7e2aa975aa93'

def sync_container_contract(workflow):
    body = job_body(workflow, 'release_gate_runtime_sync')
    if '    container:' not in body:
        return False
    header, steps = body.split('    steps:\n', 1)
    assert '    timeout-minutes: 35\n' in header and '    runs-on: ubuntu-24.04\n' in header
    assert '    permissions:\n      contents: read\n      packages: read\n' in header
    assert ('    container:\n      image: '
            'ghcr.io/nil-studio/oasis7/ci-rust-ordinary-builder@sha256:' + sync_pin + '\n'
            '      volumes:\n        - /home/runner/work/oasis7/oasis7:/home/runner/work/oasis7/oasis7\n'
            '      credentials:\n        username: ${{ github.actor }}\n        password: ${{ github.token }}\n') in header
    assert not any(value in header for value in ('privileged', 'docker.sock', '--user', '--group-add'))
    assert 'runtimeSyncImage' not in job_body(workflow, 'plan') and 'runtimeSyncImage' not in body
    assert 'ci-shared-native-trusted-v4' not in body and '!job.container.id' not in body
    assert '      runtimeSyncToolchain: ${{ steps.sync-container.outputs.toolchain }}\n' in job_body(workflow, 'plan')
    assert '      RUST_TOOLCHAIN: ${{ needs.plan.outputs.runtimeSyncToolchain }}\n' in header
    assert 'run: python3 scripts/package-release-runtime-sync-container.py select "$SOURCE_SHA"' in job_body(workflow, 'plan')
    tools = steps.index('      - name: Save executing workflow tools before the planned source checkout\n')
    source = steps.index('          ref: ${{ needs.plan.outputs.checkoutSha }}\n')
    preflight = steps.index('      - name: Verify the planned runtime sync job container\n')
    cache = steps.index('      - uses: Swatinem/rust-cache@')
    gate = steps.index('      - name: Run runtime sync current-source qualification\n')
    assert tools < source < preflight < cache < gate
    protected_tools = steps[tools:source]
    assert protected_tools.count('safe.directory') == 2
    assert 'git config --global --add safe.directory "$GITHUB_WORKSPACE"' in protected_tools
    assert 'git config --global --add safe.directory /home/runner/work/oasis7/oasis7' in protected_tools
    assert protected_tools.index("stat -c '%d:%i'") < protected_tools.index('git config --global') < protected_tools.index('git show ')
    assert steps.count('preflight "$EXPECTED_SHA"') == 1
    assert 'Select runtime sync image' not in steps and 'GHCR_TOKEN:' not in steps
    for title in ('Configure mold for Linux host linking', 'Install pinned Rust toolchain', 'Install Linux system dependencies'):
        assert title not in steps
    assert steps.count('save-if: false') == steps.count('cache-on-failure: false') == 1
    gate_script = steps[gate:].split('        run: |\n', 1)[1].split('      - name:', 1)[0]
    assert 'python3 "$RUNNER_TEMP/runtime-sync-tools/package-release-runtime-sync-container.py" run "$EXPECTED_SHA"' in gate_script
    assert 'tee ' not in gate_script and 'mkdir ' not in gate_script
    wrapper = (root / 'scripts/package-runtime-sync-check.sh').read_text()
    assert 'for group in m1 m4 m5; do' in wrapper
    assert './scripts/ci-m1-wasm-summary.sh --baseline-kind candidate-build' in wrapper
    assert 'package-release-runtime-sync-container.py" report "$source_sha"' in wrapper
    collector = (root / 'scripts/ci-m1-wasm-summary.sh').read_text()
    candidate = collector.split('  candidate-build)\n', 1)[1].split('    ;;', 1)[0]
    assert '--candidate-baseline-check "$repo_root" "$metadata_dir" "$module_set"' in candidate
    join = job_body(workflow, 'release_gate')
    assert 'run: bash ./scripts/package-release-gate-aggregate.sh' in join
    assert 'ref: ${{ github.workflow_sha }}' in join
    assert 'persist-credentials: false' in join
    assert 'sparse-checkout: scripts/package-release-gate-aggregate.sh' in join
    assert 'sparse-checkout-cone-mode: false' in join
    aggregator = (root / 'scripts/package-release-gate-aggregate.sh').read_text()
    for key, value in (('PURPOSE', 'current-source-freshness'), ('MODULE_COUNT', '37'),
                       ('LEGACY_INTEGRITY', 'true'), ('RELEASE_IDENTITY_GENERATED', 'false')):
        assert f'test "${{RUNTIME_SYNC_{key}:-}}" = {value}' in aggregator
    return True

for workflow in (release,):
    if not sync_container_contract(workflow):
        continue
    for changed in (
        workflow.replace(sync_pin, '0' * 64),
        workflow.replace('timeout-minutes: 35', 'timeout-minutes: 36'),
        workflow.replace('contents: read\n      packages: read\n', 'contents: write\n      packages: read\n'),
        workflow.replace('ci-ordinary-image-' + sync_pin, 'ci-shared-native-trusted-v4'),
        workflow.replace('          save-if: false', '          save-if: true'),
        workflow.replace('run: bash ./scripts/package-release-gate-aggregate.sh', 'run: true'),
        workflow.replace('RUST_TOOLCHAIN: ${{ needs.plan.outputs.runtimeSyncToolchain }}', 'RUST_TOOLCHAIN: 1.96.0'),
        workflow.replace('      volumes:\n', '      options: --privileged\n      volumes:\n'),
        workflow.replace('safe.directory "$GITHUB_WORKSPACE"', 'safe.directory "*"'),
    ):
        try:
            sync_container_contract(changed)
        except AssertionError:
            pass
        else:
            raise AssertionError('runtime sync container mutation was accepted')

# Real Git object routing: no synthetic toolchain receipt, symlink or historical
# worktree edits can substitute for the planned object.
helper_path = root / 'scripts/package-release-runtime-sync-container.py'
if helper_path.exists():
    import importlib.util
    spec = importlib.util.spec_from_file_location('sync_container', helper_path)
    helper = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(helper)
    with tempfile.TemporaryDirectory() as directory:
        checkout = Path(directory)
        subprocess.run(['git', 'init', '-q', str(checkout)], check=True)
        old_cwd = Path.cwd()
        try:
            os.chdir(checkout)
            (checkout / 'rust-toolchain.toml').write_bytes((root / 'rust-toolchain.toml').read_bytes())
            for module in (1, 4, 5):
                path = checkout / f'scripts/sync-m{module}-builtin-wasm-artifacts.sh'
                path.parent.mkdir(exist_ok=True)
                path.write_text('#!/bin/bash\nexit 0\n')
                path.chmod(0o755)
            def commit():
                subprocess.run(['git', 'add', '-A'], check=True)
                subprocess.run(['git', '-c', 'user.name=Fixture', '-c', 'user.email=f@example.invalid',
                                '-c', 'commit.gpgsign=false', 'commit', '-qm', 'fixture'], check=True)
                return helper.git('rev-parse', 'HEAD').decode().strip()
            good = commit()
            env = dict(GITHUB_REPOSITORY='nil-studio/oasis7', RUNNER_ENVIRONMENT='github-hosted',
                       RUNNER_OS='Linux', RUNNER_ARCH='X64', GITHUB_SHA=good, GITHUB_WORKFLOW_SHA=good,
                       GITHUB_EVENT_NAME='workflow_dispatch', GITHUB_REF='refs/heads/main',
                       GITHUB_WORKFLOW_REF='nil-studio/oasis7/.github/workflows/release-packages.yml@refs/heads/main')
            assert helper.selected(good, env)
            from unittest.mock import patch
            with patch.dict(os.environ, env | {'GITHUB_JOB': 'release_gate_runtime_sync'}, clear=True), \
                    patch.object(helper, 'environment_preflight') as component:
                helper.preflight(good)
                component.assert_called_once_with(good)
            with patch.dict(os.environ, env | {'GITHUB_EVENT_NAME': 'pull_request'}, clear=True), \
                    patch.object(helper, 'environment_preflight') as component:
                try:
                    helper.preflight(good)
                except ValueError:
                    pass
                else:
                    raise AssertionError('component proof must not grant main package authority')
                component.assert_not_called()
            for changes in ({'GITHUB_REPOSITORY': 'other/oasis7'}, {'RUNNER_ENVIRONMENT': 'self-hosted'},
                            {'GITHUB_EVENT_NAME': 'pull_request'}, {'GITHUB_WORKFLOW_SHA': '0' * 40},
                            {'GITHUB_REF': 'refs/heads/test'}, {'RUNNER_ARCH': 'ARM64'}):
                assert not helper.selected(good, env | changes)
            # A protected manual workflow may select a different qualified tag.
            # Its bytes are not authority to run Cargo metadata as outer root.
            (checkout / 'workflow-revision').write_text('trusted current workflow')
            workflow_sha = commit()
            subprocess.run(['git', 'checkout', '-q', good], check=True)
            assert helper.git('rev-parse', 'HEAD').decode().strip() == good
            assert helper.compatible(good) and helper.compatible(workflow_sha)
            for workflow in ('release',):
                manual = env | {'GITHUB_SHA': workflow_sha, 'GITHUB_WORKFLOW_SHA': workflow_sha,
                                'GITHUB_WORKFLOW_REF': f'nil-studio/oasis7/.github/workflows/{workflow}-packages.yml@refs/heads/main'}
                assert helper.selected(workflow_sha, manual)
                assert not helper.selected(good, manual), 'historical source must not gain trusted-root image authority'
                with patch.dict(os.environ, manual | {'GITHUB_JOB': 'release_gate_runtime_sync'}, clear=True), \
                        patch.object(helper, 'environment_preflight') as component:
                    try:
                        helper.preflight(good)
                    except ValueError:
                        pass
                    else:
                        raise AssertionError('historical source entered the root component')
                    component.assert_not_called()
                assert not helper.selected(workflow_sha, manual | {'GITHUB_EVENT_NAME': 'pull_request'})
            tag = env | {'GITHUB_EVENT_NAME': 'push', 'GITHUB_REF': 'refs/tags/v1.2.3',
                         'GITHUB_WORKFLOW_REF': 'nil-studio/oasis7/.github/workflows/release-packages.yml@refs/tags/v1.2.3'}
            assert helper.selected(good, tag)
            assert not helper.selected(workflow_sha, tag)
            (checkout / 'rust-toolchain.toml').write_text((root / 'rust-toolchain.toml').read_text().replace('1.96.0', '1.97.0'))
            future = commit()
            assert helper.compiler_channel(future) == '1.97.0' and not helper.compatible(future)
            (checkout / 'rust-toolchain.toml').write_text('[toolchain]\nchannel="1.92.0"\n')
            old = commit()
            assert not helper.compatible(old) and helper.compatible(good)
            (checkout / 'rust-toolchain.toml').unlink()
            (checkout / 'rust-toolchain.toml').symlink_to('other')
            assert not helper.compatible(commit())
            assert not helper.compatible('0' * 40) and not helper.compatible('--help')
        finally:
            os.chdir(old_cwd)

# Run the real workflow fragment against existing worktree symlink/FIFO state.
# Neither the logger nor the summary producer may open a mutable external leaf.
import signal
for workflow in (release,):
    body = job_body(workflow, 'release_gate_runtime_sync')
    if 'package-release-runtime-sync-container.py" run' not in body:
        continue
    gate = body.split('      - name: Run runtime sync current-source qualification\n', 1)[1].split('      - name:', 1)[0]
    script = textwrap.dedent(gate.split('        run: |\n', 1)[1])
    for attack in ('tmp-link', 'output-link', 'log-link', 'log-fifo', 'summary-link', 'summary-fifo'):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            fixture, outside = base / 'checkout', base / 'outside'
            fixture.mkdir(); outside.mkdir()
            (outside / 'marker').write_text('unchanged')
            (fixture / 'scripts').mkdir()
            tools = fixture / 'runtime-sync-tools'; tools.mkdir()
            for name in ('package-release-runtime-sync-container.py','package-runtime-sync-check.sh'):
                (tools / name).write_bytes((root / 'scripts' / name).read_bytes())
            summary = fixture / 'scripts/ci-m1-wasm-summary.sh'
            summary.write_text('#!/bin/bash\nset -euo pipefail\ntouch executed\n'
                               'while (( $# )); do if [[ "$1" == --out ]]; then printf "{}" > "$2"; shift 2; else shift; fi; done\n')
            summary.chmod(0o755)
            subprocess.run(['git','init','-q',str(fixture)],check=True)
            subprocess.run(['git','add','.'],cwd=fixture,check=True)
            subprocess.run(['git','-c','user.name=Fixture','-c','user.email=f@example.invalid',
                            '-c','commit.gpgsign=false','commit','-qm','fixture'],cwd=fixture,check=True)
            sha = subprocess.check_output(['git','rev-parse','HEAD'],cwd=fixture,text=True).strip()
            if attack == 'tmp-link':
                (fixture / '.tmp').symlink_to(outside, target_is_directory=True)
            else:
                (fixture / '.tmp').mkdir()
                output = fixture / '.tmp/release_gate_runtime_sync'
                if attack == 'output-link':
                    output.symlink_to(outside, target_is_directory=True)
                else:
                    output.mkdir()
                    leaf = output / ('runtime-sync-checks.log' if attack.startswith('log-') else 'm1-summary.json')
                    if attack.endswith('-fifo'):
                        os.mkfifo(leaf)
                    else:
                        leaf.symlink_to(outside / ('marker' if attack == 'log-link' else 'missing.json'))
            child = subprocess.Popen(['bash','-e','-o','pipefail','-c',script],cwd=fixture,
                env=dict(os.environ, EXPECTED_SHA=sha, RUNNER_TEMP=str(fixture)),
                stdout=subprocess.PIPE,stderr=subprocess.PIPE,start_new_session=True)
            try:
                stdout, stderr = child.communicate(timeout=5)
            except subprocess.TimeoutExpired:
                os.killpg(child.pid, signal.SIGKILL)
                child.communicate(timeout=5)
                raise AssertionError('unsafe FIFO logging/summary blocked the workflow: ' + attack)
            assert child.returncode != 0, attack
            assert not (fixture / 'executed').exists(), attack
            assert (outside / 'marker').read_text() == 'unchanged'
            assert sorted(path.name for path in outside.iterdir()) == ['marker'], attack

# The join consumes typed current-source evidence, never release identity proof.
for workflow in (release,):
    if 'RUNTIME_SYNC_PURPOSE:' not in job_body(workflow, 'release_gate'):
        continue
    join = job_body(workflow, 'release_gate')
    assert join.count('run: bash ./scripts/package-release-gate-aggregate.sh') == 1
    helper_source = (root / 'scripts/package-release-gate-aggregate.sh').read_text()
    for key, value in (('PURPOSE', 'current-source-freshness'), ('MODULE_COUNT', '37'),
                       ('LEGACY_INTEGRITY', 'true'), ('RELEASE_IDENTITY_GENERATED', 'false')):
        assert f'test "${{RUNTIME_SYNC_{key}:-}}" = {value}' in helper_source
    program = root / 'scripts/package-release-gate-aggregate.sh'
    values = {f'{name}_RESULT': 'success' for name in ('RUNTIME_CORE', 'RUNTIME_SUPPORT', 'RUNTIME_SYNC', 'WEB', 'SOAK')}
    values.update(RUNTIME_SYNC_PURPOSE='current-source-freshness', RUNTIME_SYNC_MODULE_COUNT='37',
                  RUNTIME_SYNC_LEGACY_INTEGRITY='true', RUNTIME_SYNC_RELEASE_IDENTITY_GENERATED='false')
    result = subprocess.run(['bash', str(program)], cwd=root, env=dict(os.environ, **values), capture_output=True)
    assert result.returncode == 0, result.stderr
    for key, value in (('RUNTIME_SYNC_PURPOSE', 'release-proof'), ('RUNTIME_SYNC_MODULE_COUNT', '36'),
                       ('RUNTIME_SYNC_LEGACY_INTEGRITY', ''), ('RUNTIME_SYNC_RELEASE_IDENTITY_GENERATED', 'true'),
                       ('RUNTIME_CORE_RESULT', 'failure'), ('RUNTIME_SYNC_RESULT', 'skipped'),
                       ('WEB_RESULT', 'cancelled'), ('SOAK_RESULT', '')):
        result = subprocess.run(['bash', str(program)], cwd=root,
                                env=dict(os.environ, **(values | {key: value})), capture_output=True)
        assert result.returncode != 0, (key, value)

if helper_path.exists():
    import json
    from unittest.mock import patch
    source = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=root, text=True).strip()
    original_blob = helper.regular_blob
    cached = {}
    def blob(sha, path):
        key = (sha, path)
        if key not in cached:
            cached[key] = original_blob(sha, path)
        return cached[key]
    with patch.object(helper, 'regular_blob', blob):
        contract = helper.source_contract(source)
        assert len(contract['approved']) == 37 and contract['storage_version'] == '0.2.0'
        def altered(sha, path):
            data = blob(sha, path)
            if path == target:
                return change(data)
            return data
        for target, change in (
            ('crates/oasis7_wasm_store/src/lib.rs', lambda b:b.replace(b'M1_STORAGE_POWER_MODULE_VERSION: &str = "0.2.0"', b'M1_STORAGE_POWER_MODULE_VERSION: &str = "0.3.0"')),
            ('crates/oasis7_builtin_wasm_modules/m1_power_storage/Cargo.toml', lambda b:b.replace(b'version = "0.2.0"', b'version = "0.1.0"')),
            ('crates/oasis7_runtime/src/m1_builtin_wasm_artifact.rs', lambda b:b.replace(b'        M1_STORAGE_V2_HASH_MANIFEST', b'        M1_BUILTIN_HASH_MANIFEST')),
            ('crates/oasis7_runtime/src/m1_builtin_wasm_artifact.rs', lambda b:b.replace(b'&& current_storage_hash', b'&& !current_storage_hash')),
            ('scripts/ci-m1-wasm-summary.sh', lambda b:b.replace(b'--candidate-baseline-check', b'--unknown-check')),
            (helper.ARTIFACTS + 'builtin_wasm_candidate_baseline.v1.json', lambda b:b.replace(b'"purpose": "candidate-build"', b'"purpose": "release-build"')),
            (helper.ARTIFACTS + 'm1_builtin_modules.sha256', lambda b:re.sub(rb'(?<==)[0-9a-f]{64}', b'0' * 64, b, count=1)),
        ):
            with patch.object(helper, 'regular_blob', altered):
                try:
                    helper.source_contract(source)
                except (ValueError, KeyError):
                    pass
                else:
                    raise AssertionError('unsupported source contract accepted: ' + target)
        with tempfile.TemporaryDirectory() as directory:
            directory = Path(directory)
            output = directory / 'compiler-output'
            def other_compiler(sha, path):
                data = blob(sha, path)
                return data.replace(b'1.96.0', b'1.97.0') if path == 'rust-toolchain.toml' else data
            context = dict(GITHUB_REPOSITORY='nil-studio/oasis7', RUNNER_ENVIRONMENT='github-hosted',
                           RUNNER_OS='Linux', RUNNER_ARCH='X64', GITHUB_SHA=source, GITHUB_WORKFLOW_SHA=source,
                           GITHUB_EVENT_NAME='workflow_dispatch', GITHUB_REF='refs/heads/main',
                           GITHUB_WORKFLOW_REF='nil-studio/oasis7/.github/workflows/release-packages.yml@refs/heads/main',
                           GITHUB_OUTPUT=str(output))
            with patch.object(helper, 'regular_blob', other_compiler), \
                    patch.object(sys, 'argv', ['sync-tools', 'select', source]), \
                    patch.dict(os.environ, context):
                helper.main()
            assert output.read_text() == 'compatible=false\ntoolchain=1.97.0\n'
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / 'github-output'
            with patch.object(helper, 'source_contract', side_effect=ValueError('unsupported historical source')), \
                    patch.object(sys, 'argv', ['sync-tools', 'select', source]), \
                    patch.dict(os.environ, {'GITHUB_OUTPUT':str(output)}):
                try:
                    helper.main()
                except ValueError:
                    pass
                else:
                    raise AssertionError('unsupported history silently selected a host fallback')
            assert not output.exists()
        summaries = {}
        for group, ids in contract['members'].items():
            entries = contract['entries']
            summaries[group] = dict(purpose='candidate-build', baseline_sha256=contract['baseline_sha256'],
                module_count=len(ids), canonical_platform='linux-x86_64',
                identity_build_recipe=contract['build_recipe'],
                module_hashes={module:contract['approved'][module] for module in ids},
                identity_hashes={module:entries[module]['identity_hash'] for module in ids},
                receipt_evidence={module:dict(wasm_hash=contract['approved'][module], purpose='candidate-build',
                    build_manifest_schema_version=3, source_input_rule_version=2,
                    builder_recipe=contract['build_recipe']['builder_recipe'],
                    **{key:entries[module][key] for key in ('source_inputs','source_hash','build_manifest_hash')}) for module in ids})
        # Component fixtures only: actual native execution remains the cloud acceptance.
        for mutation in ('valid', 'release-purpose', 'missing-module', 'wrong-source', 'old-storage', 'recipe', 'boolean-count', 'symlink-summary', 'fifo-summary'):
            with tempfile.TemporaryDirectory() as directory:
                out = Path(directory)
                rows = json.loads(json.dumps(summaries))
                first = rows['m1']
                if mutation == 'release-purpose': first['purpose'] = 'release-build'
                if mutation == 'missing-module': first['module_hashes'].pop('m1.power.storage')
                if mutation == 'wrong-source': first['receipt_evidence']['m1.power.storage']['source_hash'] = '0' * 64
                if mutation == 'old-storage': first['module_hashes']['m1.power.storage'] = '35ee85efeeb41317ff63432131a67541856e36f7d5845ce9237bc8c63497ef06'
                if mutation == 'recipe': first['identity_build_recipe']['profile'] = 'debug'
                if mutation == 'boolean-count': first['module_count'] = True
                for group, row in rows.items():
                    (out / (group + '-summary.json')).write_text(json.dumps(row))
                if mutation in ('symlink-summary', 'fifo-summary'):
                    victim = out / 'm1-summary.json'
                    victim.unlink()
                    if mutation == 'symlink-summary':
                        victim.symlink_to(out / 'm4-summary.json')
                    else:
                        os.mkfifo(victim)
                with patch.dict(os.environ, {'GITHUB_OUTPUT':str(out / 'outputs')}):
                    try:
                        helper.report(source, out, out / 'metadata')
                    except (ValueError, OSError):
                        assert mutation != 'valid', mutation
                        assert not (out / 'outputs').exists()
                    else:
                        assert mutation == 'valid', mutation
                        actual = json.loads((out / 'current-source-freshness.json').read_text())
                        assert actual['release_identity_generated'] is False
                        assert actual['historical_rebuild'] == 'not-run' and actual['module_count'] == 37

print("ok: compatible cache readers share exclusive writers, old sources stay cold, and gate failures propagate")

PY
