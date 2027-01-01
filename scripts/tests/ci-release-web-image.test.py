#!/usr/bin/env python3
import importlib.util
from pathlib import Path
import subprocess
import re
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("release_web", Path(__file__).resolve().parents[1] / "ci-release-web-image.py")
M = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(M)


class SourceCompatibility(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.git("init", "-q")
        self.git("config", "user.name", "Fixture")
        self.git("config", "user.email", "fixture@example.invalid")
        for name in M.TOOL_INPUTS:
            p = self.root / name
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text("original\n")
        workflow = self.root / ".github/workflows/rust.yml"
        workflow.parent.mkdir(parents=True)
        workflow.write_text("env:\n  RUST_TOOLCHAIN: 1.96.0\n  OASIS7_WASM_TOOLCHAIN: nightly-2025-12-11\n  OASIS7_WASM_TARGET: wasm32-unknown-unknown\n")
        self.base = self.commit()

    def git(self, *args):
        return subprocess.check_output(["git", "-C", str(self.root), *args], text=True).strip()

    def commit(self):
        self.git("add", "-A")
        self.git("commit", "-qm", "fixture")
        return self.git("rev-parse", "HEAD")

    def test_image_material_inventory_excludes_same_source_runtime_callers(self):
        self.assertEqual(set(M.TOOL_INPUTS), {
            "rust-toolchain.toml", "docker/ci-base/Dockerfile", "docker/ci-base/build.sh",
            "docker/ci-base/runtime-packages.txt", "docker/ci-base/build-packages.txt",
            "scripts/ci-browser-deps.py", "scripts/ci_process_runner.py",
            "scripts/ci-apt-install.py", "scripts/ci-apt-dns.py",
            "scripts/ci-browser-tools/package.json", "scripts/ci-browser-tools/package-lock.json",
            "scripts/ensure-wasm-bindgen-cli.sh", "scripts/wasm-bindgen-cli-common.sh",
        })
        # These repository scripts are not image build-context files. Changing
        # the product artifact layout must not pretend the fixed tools changed.
        for name in ("scripts/agent-browser-lib.sh", "scripts/viewer-web-dist-contract.sh"):
            p = self.root / name
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text("runtime product artifact layout changed\n")
        self.assertTrue(M.compatible(self.root, self.base, self.commit()))

    def test_same_tool_closure_across_product_source_changes(self):
        (self.root / "product.txt").write_text("new product\n")
        self.assertTrue(M.compatible(self.root, self.base, self.commit()))

    def test_leaf_oasis7_ci_stage_decoupling_preserves_compatibility_while_target_mutation_rejects(self):
        df = self.root / "docker/ci-base/Dockerfile"
        df.write_text(
            "ARG UBUNTU_BASE=ubuntu:24.04\n"
            "FROM ${UBUNTU_BASE} AS runtime\n"
            "COPY --from=oasis7-ci-tools --chown=0:0 /opt/oasis7-ci /opt/oasis7-ci\n"
            "RUN apt-get update && apt-get install -y curl\n"
            "FROM runtime AS rust-viewer\n"
            "RUN echo viewer-ready\n"
            "FROM rust-viewer AS rust-release-web\n"
            "RUN apt-get install -y xvfb\n"
        )
        before_decouple = self.commit()
        df.write_text(
            "ARG UBUNTU_BASE=ubuntu:24.04\n"
            "FROM ${UBUNTU_BASE} AS runtime-base\n"
            "RUN apt-get update && apt-get install -y curl\n"
            "FROM runtime-base AS runtime\n"
            "COPY --from=oasis7-ci-tools --chown=0:0 /opt/oasis7-ci /opt/oasis7-ci\n"
            "FROM runtime-base AS rust-viewer-base\n"
            "RUN echo viewer-ready\n"
            "FROM rust-viewer-base AS rust-viewer\n"
            "COPY --from=oasis7-ci-tools --chown=0:0 /opt/oasis7-ci /opt/oasis7-ci\n"
            "FROM rust-viewer-base AS rust-release-web\n"
            "RUN apt-get install -y xvfb\n"
            "COPY --from=oasis7-ci-tools --chown=0:0 /opt/oasis7-ci /opt/oasis7-ci\n"
        )
        after_decouple = self.commit()
        self.assertTrue(M.compatible(self.root, before_decouple, after_decouple))
        df.write_text(df.read_text().replace("xvfb", "xvfb x11-apps"))
        self.assertFalse(M.compatible(self.root, before_decouple, self.commit()))

    def test_each_tool_change_and_missing_source_reject(self):
        for name in M.TOOL_INPUTS:
            with self.subTest(name=name):
                p = self.root / name
                p.write_text("changed\n")
                self.assertFalse(M.compatible(self.root, self.base, self.commit()))
                p.write_text("original\n")
        self.assertFalse(M.compatible(self.root, self.base, "0" * 40))
        self.assertFalse(M.compatible(self.root, self.base, "HEAD"))

    def test_compiler_changes_reject_but_unrelated_workflow_changes_do_not(self):
        p = self.root / ".github/workflows/rust.yml"
        original = p.read_text()
        p.write_text(original + "jobs: {}\n")
        self.assertTrue(M.compatible(self.root, self.base, self.commit()))
        p.write_text(original.replace("1.96.0", "1.97.0"))
        self.assertFalse(M.compatible(self.root, self.base, self.commit()))
        p.write_text(original + "  RUST_TOOLCHAIN: 1.96.0\n")
        self.assertFalse(M.compatible(self.root, self.base, self.commit()))

    def test_matching_symlinks_or_missing_material_do_not_admit(self):
        p = self.root / M.TOOL_INPUTS[0]
        p.unlink()
        p.symlink_to("elsewhere")
        revision = self.commit()
        self.assertFalse(M.compatible(self.root, revision, revision))
        p.unlink()
        revision = self.commit()
        self.assertFalse(M.compatible(self.root, revision, revision))


class WorkflowRouting(unittest.TestCase):
    ROOT = globals()['ROOT']
    WEB_META = M.PUBLISHED_CI_BASE_IMAGES["rust-release-web"]
    IMAGE = WEB_META["repository"] + "@" + WEB_META["digest"]
    IMAGE_SOURCE = WEB_META["image_source"]
    COMPILE_ABI = WEB_META["compile_abi_digest"]
    KEY = "ci-rust-release-web-" + COMPILE_ABI.removeprefix("sha256:")

    @staticmethod
    def job(text, name):
        return re.search(r"(?ms)^  " + name + r":\n.*?(?=^  [A-Za-z0-9_-]+:\n|\Z)", text)[0]

    @classmethod
    def plan_contract(cls, plan_job):
        assert "webImageCompatible: ${{ steps.source.outputs.webImageCompatible }}\n" in plan_job
        assert ("REQUESTED_MODE: ${{ github.event_name == 'workflow_dispatch' && "
                "(inputs.mode || 'release') || 'release' }}\n") in plan_job
        assert ("run: python3 scripts/package-source-plan.py --release --mode \"$REQUESTED_MODE\" "
                "--release-web-image-source " + cls.IMAGE_SOURCE + "\n") in plan_job

    @classmethod
    def reader_contract(cls, job):
        header, body = job.split("    steps:\n", 1)
        assert "timeout-minutes: 25\n" in header
        assert "image: ${{ needs.plan.outputs.webImageCompatible == 'true' && '" + cls.IMAGE + "' || '' }}" in header
        assert "options: --user 1001:1001 --init\n" in header
        assert "volumes:" not in header and "privileged" not in header
        assert "RUST_RELEASE_WEB_IMAGE:" not in header  # No empty value may poison host fingerprints.
        assert "RUST_RELEASE_WEB_COMPILE_ABI:" not in header
        assert 'ref: ${{ github.workflow_sha }}' in body
        assert "fetch-depth: ${{ env.RELEASE_WEB_IMAGE_COMPATIBLE == 'true' && '0' || '1' }}" in body
        assert "sparse-checkout: ${{ env.RELEASE_WEB_IMAGE_COMPATIBLE != 'true' && '.github/actions/setup-linux-mold' || '' }}" in body
        assert '--preflight --image-source ' + cls.IMAGE_SOURCE + ' --source' in body
        assert 'ref: ${{ needs.plan.outputs.checkoutSha }}' in body
        assert 'test "$(git rev-parse HEAD)" = "$EXPECTED_SHA"' in body
        assert body.index('Verify the fixed Release Web image from trusted workflow tools') < body.index('Configure pinned mold')
        assert body.index('Configure pinned mold') < body.index('ref: ${{ needs.plan.outputs.checkoutSha }}')
        assert "if: env.RELEASE_WEB_IMAGE_COMPATIBLE != 'true' && (hashFiles" in body
        cache = body.split('      - name: Restore the matching Release Web image dependency cache\n', 1)[1].split('      - ', 1)[0]
        assert "if: env.RELEASE_WEB_IMAGE_COMPATIBLE == 'true'" in cache
        assert 'OASIS7_RELEASE_WEB_IMAGE: ' + cls.IMAGE in cache
        assert 'RUST_RELEASE_WEB_COMPILE_ABI: ' + cls.COMPILE_ABI in cache
        assert 'RUST_RELEASE_WEB_IMAGE:' not in cache
        assert 'shared-key: ' + cls.KEY in cache
        assert 'save-if: false\n' in cache
        assert 'env-vars: CARGO CC CFLAGS CXX CMAKE RUST\n' in cache
        assert 'shared-key: release-packages-web-wasm-trusted-v3\n' in body
        assert 'xvfb-run -a bash ./scripts/package-release-web-gate.sh ' in body
        helper = (cls.ROOT / 'scripts/package-release-web-gate.sh').read_text()
        assert 'exec ./scripts/release-gate.sh' in helper and '--web-headed' in helper

    def test_two_readers_keep_host_route_and_bind_readonly_image_cache(self):
        for filename in ('release-packages.yml',):
            text = (self.ROOT / '.github/workflows' / filename).read_text()
            plan_job = self.job(text, 'plan')
            job = self.job(text, 'release_gate_web')
            with self.subTest(filename=filename):
                if self.IMAGE not in job:
                    header = job.split("    steps:", 1)[0]
                    self.assertNotIn('container:', header)
                    self.assertNotIn('RUST_RELEASE_WEB_IMAGE', job)
                    self.assertNotIn('OASIS7_RELEASE_WEB_IMAGE', job)
                    self.assertNotIn('RUST_RELEASE_WEB_COMPILE_ABI', job)
                    self.assertNotIn(self.KEY, job)
                    self.assertIn('timeout-minutes: 25\n', header)
                    self.assertIn('shared-key: release-packages-web-wasm-trusted-v3\n', job)
                    self.assertIn('rustup toolchain install', job)
                    self.assertIn('sudo apt-get update', job)
                    profile = filename.removesuffix('-packages.yml')
                    self.assertIn('xvfb-run -a bash ./scripts/package-release-web-gate.sh ' + profile, job)
                    helper = (self.ROOT / 'scripts/package-release-web-gate.sh').read_text()
                    self.assertIn('exec ./scripts/release-gate.sh', helper)
                    self.assertIn('--web-headed', helper)
                    continue
                self.assertIn('- mainnet-readonly\n', text.split('\njobs:\n', 1)[0])
                self.plan_contract(plan_job)
                for bad_plan in (
                    plan_job.replace('--release-web-image-source ' + self.IMAGE_SOURCE,
                                     '--release-web-image-source ' + '0' * 40),
                    plan_job.replace('--mode "$REQUESTED_MODE" ', ''),
                ):
                    with self.assertRaises(AssertionError):
                        self.plan_contract(bad_plan)
                self.reader_contract(job)
                for bad in (job.replace("save-if: false", "save-if: true"),
                            job.replace("env.RELEASE_WEB_IMAGE_COMPATIBLE == 'true'", "always()"),
                            job.replace(self.KEY, 'release-packages-web-wasm-trusted-v3'),
                            job.replace('--image-source ' + self.IMAGE_SOURCE, '--image-source ' + '0' * 40),
                            job.replace(self.COMPILE_ABI, 'sha256:' + '0' * 64),
                            job.replace("      RELEASE_WEB_IMAGE_COMPATIBLE:", "      RUST_RELEASE_WEB_IMAGE: injected\n      RELEASE_WEB_IMAGE_COMPATIBLE:"),
                            job.replace("      RELEASE_WEB_IMAGE_COMPATIBLE:", "      RUST_RELEASE_WEB_COMPILE_ABI: injected\n      RELEASE_WEB_IMAGE_COMPATIBLE:")):
                    with self.assertRaises(AssertionError):
                        self.reader_contract(bad)

    def test_writer_keeps_original_budget_guard_and_one_image_family(self):
        text = (self.ROOT / '.github/workflows/rust-cache.yml').read_text()
        job = self.job(text, 'web-wasm-cache')
        self.assertIn('timeout-minutes: 15\n', job)
        if self.IMAGE not in job:
            self.assertNotIn('container:', job.split('    steps:', 1)[0])
            self.assertNotIn('release-web-image', job)
            self.assertIn('OASIS7_DEPENDENCY_CACHE_FAMILY: release-web\n', job)
            self.assertIn('shared-key: release-packages-web-wasm-trusted-v3\n', job)
            self.assertIn('rustup toolchain install', job)
            self.assertIn('ci-rust-cache-toolchains.py', job)
            self.assertIn('uses: ./.github/actions/setup-linux-mold', job)
            return
        self.assertIn('image: ' + self.IMAGE, job)
        self.assertIn('OASIS7_RELEASE_WEB_IMAGE: ' + self.IMAGE, job)
        self.assertIn('RUST_RELEASE_WEB_COMPILE_ABI: ' + self.COMPILE_ABI, job)
        self.assertNotIn('RUST_RELEASE_WEB_IMAGE:', job)
        self.assertIn('fetch-depth: 0', job)
        self.assertIn('--preflight --image-source ' + self.IMAGE_SOURCE + ' --source', job)
        self.assertIn("github.ref == 'refs/heads/main' && github.workflow_sha == github.sha", job)
        self.assertIn('OASIS7_DEPENDENCY_CACHE_FAMILY: release-web-image', job)
        self.assertIn('shared-key: ' + self.KEY, job)
        self.assertIn('env-vars: CARGO CC CFLAGS CXX CMAKE RUST\n', job)
        self.assertIn("steps.dependency-cache-tools.outputs.guard_ready == 'true'", job)
        self.assertIn('cache-on-failure: false\n', job)
        self.assertNotIn('rustup toolchain install', job)
        self.assertNotIn('ci-rust-cache-toolchains.py', job)
        self.assertNotIn('shared-key: release-packages-web-wasm-trusted-v3', job)
        self.assertNotIn('uses: ./.github/actions/setup-linux-mold', job)


class PublishedBaseImageParityTests(unittest.TestCase):
    ROOT = globals()['ROOT']

    FAMILY_IMAGE_TARGETS = {
        "ordinary-image": "rust-ordinary-builder",
        "rust-image-native": "rust-build",
        "rust-image-components": "rust-build",
        "rust-image-net": "rust-wasm-build",
        "rust-image-support": "rust-package-runtime",
        "rust-image-viewer": "rust-viewer",
        "full-regression": "rust-full-regression",
        "formal-debug-image": "rust-build",
        "formal-endpoint-image": "rust-build",
        "ecs-image": "rust-build",
        "release-web-image": "rust-release-web",
        "release-linux-image": "rust-build",
        "hosted-login-release": "rust-build",
        "testnet-linux-image": "rust-build",
    }

    @classmethod
    def collect_production_files(cls, root: Path) -> dict[str, str]:
        files: dict[str, str] = {}
        candidates = [
            *sorted((root / ".github/workflows").glob("*.yml")),
            *[p for p in sorted((root / "scripts").glob("*.py")) if not p.name.endswith(".test.py")],
            *[p for p in sorted((root / "scripts").glob("*.sh")) if not p.name.endswith(".test.sh")],
            *sorted((root / "docker/ci-base").rglob("Dockerfile")),
        ]
        for path in candidates:
            rel = str(path.relative_to(root))
            if rel == "scripts/ci-release-web-image.py":
                continue
            files[rel] = path.read_text(encoding="utf-8")
        return files

    @classmethod
    def extract_image_pins(cls, path: str, text: str) -> list[tuple[str, str]]:
        import ast

        if "ci-" not in text or "sha256:" not in text:
            return []
        pins: list[tuple[str, str]] = []
        pin_re = re.compile(r"(?:ghcr\.io/nil-studio/oasis7/)?(ci-[a-z0-9-]+)@(sha256:[0-9a-f]{64})")
        if path.endswith(".py"):
            tree = ast.parse(text, filename=path)
            for node in ast.walk(tree):
                if isinstance(node, ast.Constant) and isinstance(node.value, str):
                    for match in pin_re.finditer(node.value):
                        pins.append((match.group(1), match.group(2)))
        else:
            for match in pin_re.finditer(text):
                pins.append((match.group(1), match.group(2)))
        return pins

    @classmethod
    def validate_manifest_and_consumers(
        cls,
        published: dict,
        production_files: dict[str, str],
        admission_families: dict[str, tuple[str, str, str]],
        abi_decoupled_families: frozenset[str] = frozenset(),
    ) -> int:
        # 1. Validate manifest schema and verify every entry belongs to ci-base-images.yml matrix.target.
        ci_base_wf = production_files[".github/workflows/ci-base-images.yml"]
        matrix_match = re.search(r"target:\s*\[([^\]]+)\]", ci_base_wf)
        if not matrix_match:
            raise AssertionError("ci-base-images.yml missing matrix.target list")
        declared_targets = {item.strip() for item in matrix_match.group(1).split(",") if item.strip()}

        by_repo_suffix: dict[str, str] = {}
        for target, meta in published.items():
            if target not in declared_targets:
                raise AssertionError(f"published target {target!r} is not in ci-base-images.yml matrix.target")
            expected_repo = f"ghcr.io/nil-studio/oasis7/ci-{target}"
            if meta.get("repository") != expected_repo:
                raise AssertionError(f"{target}: repository {meta.get('repository')!r} != {expected_repo!r}")
            if not re.fullmatch(r"sha256:[0-9a-f]{64}", str(meta.get("digest", ""))):
                raise AssertionError(f"{target}: invalid digest {meta.get('digest')!r}")
            if not re.fullmatch(r"sha256:[0-9a-f]{64}", str(meta.get("compile_abi_digest", ""))):
                raise AssertionError(f"{target}: invalid compile_abi_digest {meta.get('compile_abi_digest')!r}")
            if not M.SHA.fullmatch(str(meta.get("image_source", ""))):
                raise AssertionError(f"{target}: invalid image_source {meta.get('image_source')!r}")
            if type(meta.get("publication_run_id")) is not int or meta["publication_run_id"] <= 0:
                raise AssertionError(f"{target}: invalid publication_run_id {meta.get('publication_run_id')!r}")
            by_repo_suffix[f"ci-{target}"] = target

        # 2. Validate every @sha256: consumer pin across workflows, scripts, and derived leaf Dockerfiles.
        checked_pins = 0
        for rel_path, text in sorted(production_files.items()):
            for repo_suffix, digest in cls.extract_image_pins(rel_path, text):
                if repo_suffix not in by_repo_suffix:
                    raise AssertionError(f"{rel_path}: unindexed published image {repo_suffix}@{digest}")
                target = by_repo_suffix[repo_suffix]
                expected_digest = published[target]["digest"]
                if digest != expected_digest:
                    raise AssertionError(
                        f"{rel_path}: {repo_suffix} pin {digest} != manifest {expected_digest}"
                    )
                checked_pins += 1

        # 3. Validate all image_source / IMAGE_SOURCE consumer bindings against their consumed image target.
        web_source = published["rust-release-web"]["image_source"]
        release_wf = production_files[".github/workflows/release-packages.yml"]
        if f"--release-web-image-source {web_source}" not in release_wf:
            raise AssertionError("release-packages.yml plan --release-web-image-source drifted from rust-release-web")
        if f"--preflight --image-source {web_source}" not in release_wf:
            raise AssertionError("release-packages.yml release_gate_web --image-source drifted from rust-release-web")

        cache_wf = production_files[".github/workflows/rust-cache.yml"]
        if f"--preflight --image-source {web_source}" not in cache_wf:
            raise AssertionError("rust-cache.yml web-wasm-cache --image-source drifted from rust-release-web")

        pkg_runtime_py = production_files["scripts/package-release-runtime-container.py"]
        pkg_source = published["rust-package-runtime"]["image_source"]
        if f"IMAGE_SOURCE = '{pkg_source}'" not in pkg_runtime_py:
            raise AssertionError(
                "scripts/package-release-runtime-container.py IMAGE_SOURCE drifted from rust-package-runtime"
            )

        viewer_source = published["rust-viewer"]["image_source"]
        for wf_rel in (".github/workflows/rust.yml", ".github/workflows/rust-full.yml"):
            wf_text = production_files[wf_rel]
            viewer_step = re.search(
                r"(?ms)^      - name: Select the compatible Viewer image environment\n"
                r"        id: viewer-image-contract\n(.*?)(?=^      - )",
                wf_text,
            )
            if not viewer_step:
                raise AssertionError(f"{wf_rel}: missing viewer-image-contract step")
            src_match = re.search(r"^\s+image_source=([0-9a-f]{40})\s*$", viewer_step.group(1), re.M)
            if not src_match or src_match.group(1) != viewer_source:
                raise AssertionError(
                    f"{wf_rel}: viewer-image-contract image_source "
                    f"{src_match.group(1) if src_match else None!r} != rust-viewer {viewer_source!r}"
                )

        # 4. Validate all image-bound cache namespaces in ci-rust-cache-admission.py::FAMILIES.
        digest_re = re.compile(r"-([0-9a-f]{64})(?:-native-v1)?\Z")
        image_families = {fam: ns for fam, (ns, _wf, _job) in admission_families.items() if digest_re.search(ns)}
        if set(image_families) != set(cls.FAMILY_IMAGE_TARGETS):
            raise AssertionError(
                f"unmapped image cache families: {sorted(set(image_families) ^ set(cls.FAMILY_IMAGE_TARGETS))}"
            )
        if set(abi_decoupled_families) != set(cls.FAMILY_IMAGE_TARGETS):
            raise AssertionError(
                f"all image cache families must be ABI-decoupled: "
                f"{sorted(set(abi_decoupled_families) ^ set(cls.FAMILY_IMAGE_TARGETS))}"
            )
        for fam, ns in image_families.items():
            target = cls.FAMILY_IMAGE_TARGETS[fam]
            expected_abi_hex = published[target]["compile_abi_digest"].removeprefix("sha256:")
            actual_hex = digest_re.search(ns).group(1)
            if actual_hex != expected_abi_hex:
                raise AssertionError(
                    f"admission family {fam!r} namespace digest {actual_hex} != compile_abi_digest {expected_abi_hex}"
                )
        return checked_pins

    def test_all_published_base_image_digests_sources_and_cache_families_match_manifest(self):
        adm_spec = importlib.util.spec_from_file_location(
            "ci_rust_cache_admission", self.ROOT / "scripts/ci-rust-cache-admission.py"
        )
        admission = importlib.util.module_from_spec(adm_spec)
        adm_spec.loader.exec_module(admission)

        prod_files = self.collect_production_files(self.ROOT)
        checked = self.validate_manifest_and_consumers(
            M.PUBLISHED_CI_BASE_IMAGES,
            prod_files,
            admission.FAMILIES,
            admission.ABI_DECOUPLED_FAMILIES,
        )
        self.assertGreaterEqual(checked, 60)

        # Candidate PR safety: editing docker/ci-base/Dockerfile or staging a new unconsumed target
        # in ci-base-images.yml ahead of GHCR publication must NOT false-positive fail.
        candidate_files = dict(prod_files)
        candidate_files[".github/workflows/ci-base-images.yml"] = candidate_files[
            ".github/workflows/ci-base-images.yml"
        ].replace("workspace-support-fixture]", "workspace-support-fixture, next-gen-experimental]")
        self.validate_manifest_and_consumers(
            M.PUBLISHED_CI_BASE_IMAGES,
            candidate_files,
            admission.FAMILIES,
            admission.ABI_DECOUPLED_FAMILIES,
        )

        # Negative #1 (#8355 viewer drift): stale viewer-image-contract image_source in rust.yml / rust-full.yml.
        for wf_rel in (".github/workflows/rust.yml", ".github/workflows/rust-full.yml"):
            drifted_viewer = dict(prod_files)
            drifted_viewer[wf_rel] = drifted_viewer[wf_rel].replace(
                "          image_source=a2e101d90ad4f21d618ffe39e9a6ba19f5b4b033",
                "          image_source=acc7dcb68bbb9dd4458a305566d1ccd52cd648a5",
                1,
            )
            with self.assertRaisesRegex(AssertionError, "viewer-image-contract image_source"):
                self.validate_manifest_and_consumers(
                    M.PUBLISHED_CI_BASE_IMAGES,
                    drifted_viewer,
                    admission.FAMILIES,
                    admission.ABI_DECOUPLED_FAMILIES,
                )

        # Negative #2: split-string Python script digest drift (e.g. package-release-runtime-container.py).
        drifted_py_digest = dict(prod_files)
        drifted_py_digest["scripts/package-release-runtime-container.py"] = drifted_py_digest[
            "scripts/package-release-runtime-container.py"
        ].replace("48e81d11cd3b7f7195d262ecdb86e01effbe3fa6727d6eaebaf496a898ebc46e", "f" * 64)
        with self.assertRaisesRegex(AssertionError, "ci-rust-package-runtime pin"):
            self.validate_manifest_and_consumers(
                M.PUBLISHED_CI_BASE_IMAGES,
                drifted_py_digest,
                admission.FAMILIES,
                admission.ABI_DECOUPLED_FAMILIES,
            )

        # Negative #3: derived leaf Dockerfile parent digest drift (docker/ci-base/ecs-oss/Dockerfile).
        drifted_leaf = dict(prod_files)
        drifted_leaf["docker/ci-base/ecs-oss/Dockerfile"] = drifted_leaf[
            "docker/ci-base/ecs-oss/Dockerfile"
        ].replace("22cdee05602a0f58638c251466f9d16fdc0641567fb7a0a5a4eceef669c695e6", "e" * 64)
        with self.assertRaisesRegex(AssertionError, "ci-api-runtime pin"):
            self.validate_manifest_and_consumers(
                M.PUBLISHED_CI_BASE_IMAGES,
                drifted_leaf,
                admission.FAMILIES,
                admission.ABI_DECOUPLED_FAMILIES,
            )

        # Negative #4: admission cache family digest drift vs PUBLISHED_CI_BASE_IMAGES.
        drifted_fam = dict(admission.FAMILIES, **{
            "ordinary-image": ("ci-ordinary-image-" + "b" * 64, "rust.yml", "oasis7-test-build-trusted")
        })
        with self.assertRaisesRegex(AssertionError, "admission family 'ordinary-image' namespace digest"):
            self.validate_manifest_and_consumers(
                M.PUBLISHED_CI_BASE_IMAGES,
                prod_files,
                drifted_fam,
                admission.ABI_DECOUPLED_FAMILIES,
            )

        # Negative #5: ABI-decoupled family reverting back to raw container image digest fails closed.
        reverted_ecs = dict(admission.FAMILIES, **{
            "ecs-image": (
                "oasis7-ecs-native-image-" + M.PUBLISHED_CI_BASE_IMAGES["rust-build"]["digest"].removeprefix("sha256:"),
                ".github/workflows/ecs-packages.yml",
                "native-trusted",
            )
        })
        with self.assertRaisesRegex(AssertionError, "admission family 'ecs-image' namespace digest"):
            self.validate_manifest_and_consumers(
                M.PUBLISHED_CI_BASE_IMAGES,
                prod_files,
                reverted_ecs,
                admission.ABI_DECOUPLED_FAMILIES,
            )


class CompileAbiProbeTests(unittest.TestCase):
    """Verify oasis7-ci-compile-abi-v1 ignores non-compiler layers and fails closed on compiler/library drift."""

    def test_non_compiler_packages_and_oasis7_ci_layers_do_not_drift_compile_abi(self):
        import shutil

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            os_release = root / "os-release"
            os_release.write_text('ID=ubuntu\nVERSION_ID="24.04"\n', encoding="utf-8")
            toolchains_root = root / "rustup/toolchains"
            tc = toolchains_root / "1.96.0-x86_64-unknown-linux-gnu"
            (tc / "bin").mkdir(parents=True)
            (tc / "bin/rustc").write_text("#!/bin/sh\n", encoding="utf-8")
            (tc / "lib/rustlib/x86_64-unknown-linux-gnu/lib").mkdir(parents=True)
            (tc / "lib/rustlib/wasm32-unknown-unknown/lib").mkdir(parents=True)
            pkg_artifacts = root / "package-proof-artifacts.json"

            dpkg_base = (
                "libc6:amd64\t2.39-0ubuntu8.4\n"
                "libc6-dev:amd64\t2.39-0ubuntu8.4\n"
                "gcc-13:amd64\t13.3.0-6ubuntu2~24.04\n"
                "binutils:amd64\t2.42-4ubuntu2.4\n"
                "pkg-config:amd64\t1.8.1-2build1\n"
                "libwayland-dev:amd64\t1.22.0-2.1build1\n"
                "curl:amd64\t8.5.0-2ubuntu10.6\n"
                "git:amd64\t1:2.43.0-1ubuntu7.2\n"
                "gh:amd64\t2.65.0\n"
                "sudo:amd64\t1.9.15p5-3ubuntu5\n"
            )
            rustc_vv = (
                "rustc 1.96.0 (abc123456 2026-06-01)\n"
                "binary: rustc\n"
                "commit-hash: abc1234567890\n"
                "commit-date: 2026-06-01\n"
                "host: x86_64-unknown-linux-gnu\n"
                "release: 1.96.0\n"
                "LLVM version: 19.1.7\n"
            )
            state = {"dpkg": dpkg_base, "rustc_vv": rustc_vv}

            def probe_kwargs():
                return {
                    "os_release_path": os_release,
                    "arch": "x86_64",
                    "dpkg_output": state["dpkg"],
                    "toolchains_root": toolchains_root,
                    "package_runtime_artifacts": pkg_artifacts,
                    "rustc_runner": lambda _bin: state["rustc_vv"],
                }

            baseline = M.compute_live_compile_abi_digest(**probe_kwargs())
            self.assertRegex(baseline, r"^sha256:[0-9a-f]{64}$")

            # Upgrading non-compiler tools (curl, git, gh, sudo, docker-ce-cli, python3, xvfb) MUST NOT change ABI.
            state["dpkg"] = (
                dpkg_base
                .replace("curl:amd64\t8.5.0-2ubuntu10.6", "curl:amd64\t8.9.1-1ubuntu1")
                .replace("gh:amd64\t2.65.0", "gh:amd64\t2.72.0")
                + "docker-ce-cli:amd64\t5:28.0.1-1~ubuntu.24.04~noble\n"
                + "python3:amd64\t3.12.3-0ubuntu2.1\n"
                + "xvfb:amd64\t2:21.1.12-1ubuntu1.1\n"
            )
            self.assertEqual(M.compute_live_compile_abi_digest(**probe_kwargs()), baseline)
            self.assertEqual(
                M.verify_live_compile_abi(expected_digest=baseline, **probe_kwargs()),
                baseline,
            )

            # Changing any actual compiler, target sysroot, rust-src, package-runtime proof, or -dev/toolchain package MUST rotate ABI & fail closed!
            for label, mutate, undo in (
                (
                    "rustc commit",
                    lambda: state.__setitem__("rustc_vv", rustc_vv.replace("abc1234567890", "def0987654321")),
                    lambda: state.__setitem__("rustc_vv", rustc_vv),
                ),
                (
                    "rustup target sysroot",
                    lambda: shutil.rmtree(tc / "lib/rustlib/wasm32-unknown-unknown"),
                    lambda: (tc / "lib/rustlib/wasm32-unknown-unknown/lib").mkdir(parents=True),
                ),
                (
                    "rust-src component",
                    lambda: (tc / "lib/rustlib/src/rust/library").mkdir(parents=True),
                    lambda: shutil.rmtree(tc / "lib/rustlib/src"),
                ),
                (
                    "package-runtime artifacts",
                    lambda: pkg_artifacts.write_text('{"worker":"v2"}\n', encoding="utf-8"),
                    lambda: pkg_artifacts.unlink(),
                ),
                (
                    "libwayland-dev upgrade",
                    lambda: state.__setitem__(
                        "dpkg", dpkg_base.replace("libwayland-dev:amd64\t1.22.0-2.1build1", "libwayland-dev:amd64\t1.23.0-1")
                    ),
                    lambda: state.__setitem__("dpkg", dpkg_base),
                ),
                (
                    "gcc-13 upgrade",
                    lambda: state.__setitem__(
                        "dpkg", dpkg_base.replace("gcc-13:amd64\t13.3.0-6ubuntu2~24.04", "gcc-13:amd64\t13.4.0-1ubuntu1")
                    ),
                    lambda: state.__setitem__("dpkg", dpkg_base),
                ),
                (
                    "binutils upgrade",
                    lambda: state.__setitem__(
                        "dpkg", dpkg_base.replace("binutils:amd64\t2.42-4ubuntu2.4", "binutils:amd64\t2.43-1ubuntu1")
                    ),
                    lambda: state.__setitem__("dpkg", dpkg_base),
                ),
            ):
                state["dpkg"] = dpkg_base
                try:
                    mutate()
                    mutated_digest = M.compute_live_compile_abi_digest(**probe_kwargs())
                    self.assertNotEqual(mutated_digest, baseline, label)
                    with self.assertRaisesRegex(ValueError, "Compilation ABI mismatch"):
                        M.verify_live_compile_abi(expected_digest=baseline, **probe_kwargs())
                finally:
                    undo()

            # Target mismatch against PUBLISHED_CI_BASE_IMAGES must fail closed.
            with self.assertRaisesRegex(ValueError, "Compilation ABI mismatch"):
                M.verify_live_compile_abi("rust-build", **probe_kwargs())

            # Standard freedesktop/Ubuntu /etc/os-release -> ../usr/lib/os-release symlink must pass,
            # while non-canonical symlink redirection must still fail closed.
            (root / "etc").mkdir()
            (root / "usr/lib").mkdir(parents=True)
            (root / "usr/lib/os-release").write_text('ID=ubuntu\nVERSION_ID="24.04"\n', encoding="utf-8")
            ubuntu_symlink = root / "etc/os-release"
            ubuntu_symlink.symlink_to("../usr/lib/os-release")
            self.assertEqual(
                M.compute_live_compile_abi_digest(**dict(probe_kwargs(), os_release_path=ubuntu_symlink)),
                baseline,
            )
            rogue_symlink = root / "etc/os-release-rogue"
            rogue_symlink.symlink_to(os_release)
            with self.assertRaisesRegex(ValueError, "unexpected /etc/os-release symlink target"):
                M.compute_live_compile_abi_digest(**dict(probe_kwargs(), os_release_path=rogue_symlink))

            # Symlink tampering on toolchains_root must fail closed.
            link_toolchains = root / "toolchains-link"
            link_toolchains.symlink_to(toolchains_root)
            bad_kwargs = dict(probe_kwargs(), toolchains_root=link_toolchains)
            with self.assertRaisesRegex(ValueError, "symlink"):
                M.compute_live_compile_abi_digest(**bad_kwargs)




class VersionAndImageCoherenceContractTests(unittest.TestCase):
    """Fail-closed coherence checks tying ci/policy.toml:ci_version, resolvers, workflows, and GHCR image_source (#10246)."""

    def test_policy_ci_version_matches_sealed_bundle_resolvers_workflows_and_image_source(self):
        import importlib.util
        import json
        import subprocess
        import tomllib

        policy_doc = tomllib.loads((ROOT / "ci/policy.toml").read_text(encoding="utf-8"))
        ci_ver = policy_doc["ci_version"]
        tp_cargo = tomllib.loads((ROOT / "third_party/oasis7-ci/Cargo.toml").read_text(encoding="utf-8"))
        self.assertEqual(tp_cargo["package"]["version"], ci_ver)
        tp_manifest = json.loads((ROOT / "third_party/oasis7-ci/RELEASE_MANIFEST.json").read_text(encoding="utf-8"))
        self.assertEqual(tp_manifest["ci_version"], ci_ver)
        self.assertRegex(tp_manifest["linux_x86_64_bin_sha256"], r"^[0-9a-f]{64}$")
        for tmpl_rel in ("ci/workflows/rust.yml.tmpl", "ci/workflows/rust-full.yml.tmpl"):
            tmpl_src = (ROOT / tmpl_rel).read_text(encoding="utf-8")
            self.assertIn("pb_mf.get('linux_x86_64_bin_sha256') != tb_mf.get('linux_x86_64_bin_sha256')", tmpl_src)

        spec = importlib.util.spec_from_file_location("bin_res", ROOT / "scripts/governance/ci_gate/binary_resolver.py")
        bin_res = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(bin_res)
        self.assertEqual(bin_res.read_policy_ci_version(ROOT), ci_ver)
        with tempfile.TemporaryDirectory() as tmp:
            troot = Path(tmp)
            (troot / "ci").mkdir()
            (troot / "ci/policy.toml").write_text('ci_version = "9.8.7"\n', encoding="utf-8")
            self.assertEqual(bin_res.read_policy_ci_version(troot), "9.8.7")

        # No outer resolver script may hardcode /opt/oasis7-ci/1.x.y literals
        resolver_files = (
            "scripts/ci-full-result.py",
            "scripts/governance/ci_gate/full_result_policy.py",
            "scripts/governance/ci_gate/trusted_baseline_contracts.py",
            "scripts/ci-ecs-cache.py",
            "scripts/ci-tests.sh",
            "scripts/ci-cache-policy.py",
            "scripts/ci-cache-maintenance.py",
            "scripts/ci-compile-metrics-gate.py",
            "scripts/ci-test-artifacts.py",
        )
        for rel in resolver_files:
            src = (ROOT / rel).read_text(encoding="utf-8")
            self.assertIsNone(
                re.search(r"/opt/oasis7-ci/[0-9]+\.[0-9]+\.[0-9]+/bin/oasis7-ci", src),
                f"{rel} still hardcodes a semver /opt/oasis7-ci/<ver>/bin/oasis7-ci path",
            )

        # Workflow templates and rendered workflows must pin ci_version for direct OASIS7_CI_BIN fallbacks
        for wf_rel in (
            "ci/workflows/rust.yml.tmpl",
            "ci/workflows/rust-full.yml.tmpl",
            ".github/workflows/rust.yml",
            ".github/workflows/rust-full.yml",
        ):
            wf_txt = (ROOT / wf_rel).read_text(encoding="utf-8")
            for match in re.finditer(r"OASIS7_CI_BIN:-/opt/oasis7-ci/([0-9]+\.[0-9]+\.[0-9]+)/bin/oasis7-ci", wf_txt):
                self.assertEqual(match.group(1), ci_ver, f"{wf_rel} pins stale OASIS7_CI_BIN fallback {match.group(1)} != {ci_ver}")

        # Verify published GHCR base image_source baked tools/oasis7-ci matching ci/policy.toml:ci_version
        checked_sources = {meta["image_source"] for meta in M.PUBLISHED_CI_BASE_IMAGES.values()}
        for src_sha in sorted(checked_sources):
            cat = subprocess.run(
                ["git", "-C", str(ROOT), "cat-file", "-e", f"{src_sha}:tools/oasis7-ci/Cargo.toml"],
                capture_output=True,
                check=False,
            )
            if cat.returncode == 0:
                baked_toml = subprocess.check_output(
                    ["git", "-C", str(ROOT), "show", f"{src_sha}:tools/oasis7-ci/Cargo.toml"],
                    text=True,
                )
                baked_ver = tomllib.loads(baked_toml)["package"]["version"]
                self.assertEqual(
                    baked_ver,
                    ci_ver,
                    f"GHCR image_source {src_sha} baked oasis7-ci v{baked_ver}, mismatching ci/policy.toml ci_version={ci_ver}",
                )


if __name__ == "__main__":
    unittest.main()
