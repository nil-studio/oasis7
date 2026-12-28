#!/usr/bin/env python3
"""Unit tests for check-rust-hygiene.py, check-ci-scope-paths.py, and check-doc-cargo-test-commands.py."""

from __future__ import annotations

import importlib.util
import json
import subprocess
import tempfile
import unittest
from pathlib import Path

SCRIPTS_DIR = Path(__file__).resolve().parents[1]


def load_module(name: str, filename: str):
    spec = importlib.util.spec_from_file_location(name, SCRIPTS_DIR / filename)
    assert spec and spec.loader
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


rust_hygiene = load_module("check_rust_hygiene", "check-rust-hygiene.py")
scope_paths = load_module("check_ci_scope_paths", "check-ci-scope-paths.py")
doc_cargo = load_module("check_doc_cargo_test_commands", "check-doc-cargo-test-commands.py")


class RustHygieneTests(unittest.TestCase):
    def test_detects_orphan_and_accepts_mounted_and_included_files(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/demo"]\n', encoding="utf-8")
            src = root / "crates/demo/src"
            (src / "nested").mkdir(parents=True)
            (root / "crates/demo/Cargo.toml").write_text('[package]\nname = "demo"\n', encoding="utf-8")
            (src / "lib.rs").write_text('include!("native.rs");\n', encoding="utf-8")
            (src / "native.rs").write_text("mod active;\nmod nested {\n    mod leaf;\n}\n", encoding="utf-8")
            (src / "active.rs").write_text("pub fn ok() {}\n", encoding="utf-8")
            (src / "nested/leaf.rs").write_text("pub fn leaf() {}\n", encoding="utf-8")
            (src / "orphan.rs").write_text("pub fn forgotten() {}\n", encoding="utf-8")

            orphans = rust_hygiene.check_orphan_rust_files(root)
            self.assertEqual(orphans, ["crates/demo/src/orphan.rs"])

    def test_allow_dead_code_requires_reason_comment_on_new_lines(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            subprocess.run(["git", "init", "-q", "-b", "main"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.email", "test@example.com"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.name", "Test"], cwd=root, check=True)
            src = root / "crates/demo/src"
            (src / "sub").mkdir(parents=True)
            (src / "lib.rs").write_text("pub fn base() {}\n", encoding="utf-8")
            (src / "legacy_untouched.rs").write_text("#[allow(dead_code)]\nfn legacy_ok() {}\n", encoding="utf-8")
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "base"], cwd=root, check=True)
            fork_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            # Advance `main` by deleting `legacy_untouched.rs` to simulate a branch behind `main`
            (src / "legacy_untouched.rs").unlink()
            subprocess.run(["git", "add", "-A"], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "main-cleanup"], cwd=root, check=True)
            advanced_main_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            # Switch to feature branch from `fork_sha` (behind `advanced_main_sha`)
            subprocess.run(["git", "checkout", "-q", "-b", "feature", fork_sha], cwd=root, check=True)
            (src / "sub/tests.rs").write_text("#[allow(dead_code)]\nfn test_helper() {}\n", encoding="utf-8")
            (src / "lib.rs").write_text(
                "pub fn base() {}\n"
                "// dark: #1234 pending integration\n"
                "#[allow(dead_code)]\n"
                "fn documented_dark() {}\n"
                "#[allow(dead_code, reason = \"adapter: #5678\")]\n"
                "fn documented_via_reason_attr() {}\n"
                "// Prose warning: do not add #[allow(dead_code)] without an issue\n"
                "#[cfg_attr(not(feature = \"full\"), allow(dead_code))]\n"
                "fn conditional_feature_ok() {}\n"
                "#[allow(dead_code)]\n"
                "fn undocumented() {}\n"
                "// temporary dead code without issue ref\n"
                "#[allow(dead_code)]\n"
                "fn missing_issue_number() {}\n"
                "const DOC_URL: &str = \"https://example.com/#9999\";\n"
                "#[allow(dead_code)]\n"
                "fn url_in_string_is_not_a_comment() {}\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "head"], cwd=root, check=True)
            head_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            violations = rust_hygiene.check_allow_dead_code_comments(root, advanced_main_sha, head_sha)
            self.assertEqual(len(violations), 3)
            self.assertIn("crates/demo/src/lib.rs:10 | RUST_ALLOW_DEAD_CODE_MISSING_ISSUE", violations[0])
            self.assertIn("crates/demo/src/lib.rs:13 | RUST_ALLOW_DEAD_CODE_MISSING_ISSUE", violations[1])
            self.assertIn("crates/demo/src/lib.rs:16 | RUST_ALLOW_DEAD_CODE_MISSING_ISSUE", violations[2])

            rc_bad = rust_hygiene.main(["--repo-root", str(root), "--base", "deadbeef", "--head", head_sha])
            self.assertEqual(rc_bad, 2)
            rc_partial = rust_hygiene.main(["--repo-root", str(root), "--base", fork_sha])
            self.assertEqual(rc_partial, 2)

    def test_rust_hygiene_blocks_pure_code_deletion_of_markdown_linked_file(self) -> None:
        import contextlib
        import io

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            subprocess.run(["git", "init", "-q", "-b", "main"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.email", "test@example.com"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.name", "Test"], cwd=root, check=True)
            (root / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/demo"]\n', encoding="utf-8")
            src = root / "crates/demo/src"
            src.mkdir(parents=True)
            (root / "crates/demo/Cargo.toml").write_text('[package]\nname = "demo"\n', encoding="utf-8")
            (src / "lib.rs").write_text("pub mod contract;\n", encoding="utf-8")
            (src / "contract.rs").write_text("pub fn verify() {}\n", encoding="utf-8")
            (root / "doc/demo").mkdir(parents=True)
            (root / "doc/demo/design.md").write_text(
                "# Design\nSee [contract](../../crates/demo/src/contract.rs) and [ref][c-ref].\n\n"
                "[c-ref]: ../../crates/demo/src/contract.rs\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "base"], cwd=root, check=True)
            base_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            # Pure-code PR deletes crates/demo/src/contract.rs without updating doc/demo/design.md
            (src / "lib.rs").write_text("pub fn live() {}\n", encoding="utf-8")
            (src / "contract.rs").unlink()
            subprocess.run(["git", "add", "-A"], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "delete-contract"], cwd=root, check=True)
            del_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            err_buf = io.StringIO()
            with contextlib.redirect_stderr(err_buf), contextlib.redirect_stdout(io.StringIO()):
                rc = rust_hygiene.main(["--repo-root", str(root), "--base", base_sha, "--head", del_sha])
            self.assertEqual(rc, 1)
            self.assertIn("deleted repository path(s) still referenced in active documentation", err_buf.getvalue())
            self.assertIn("doc/demo/design.md:2 | DOC_DELETED_REPO_PATH_REFERENCED", err_buf.getvalue())

            # Updating the active doc clears the failure
            (root / "doc/demo/design.md").write_text(
                "# Design\nSee [lib](../../crates/demo/src/lib.rs) (已退役 [contract](../../crates/demo/src/contract.rs)).\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "add", "-A"], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "update-doc"], cwd=root, check=True)
            fixed_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()
            with contextlib.redirect_stderr(io.StringIO()), contextlib.redirect_stdout(io.StringIO()):
                rc_fixed = rust_hygiene.main(["--repo-root", str(root), "--base", base_sha, "--head", fixed_sha])
            self.assertEqual(rc_fixed, 0)


class ScopePathsTests(unittest.TestCase):
    def postgres_fixture(self, root):
        contract = json.loads((SCRIPTS_DIR / 'ci-required-scope.json').read_text())['postgres_test_contract']
        pkg = contract['target']['package']
        paths = ['scripts/ci-postgres.py', 'scripts/ci-postgres.test.py', 'scripts/ci_process_runner.py']
        data = {'postgres_test_contract': contract, 'groups': {'distfs': {}},
                'package_groups': {pkg: ['distfs']},
                'scoped_control_paths': {p: ['workflow_governance'] for p in paths},
                'python_control_contracts': {p: {'group': 'workflow_governance', 'tests': [paths[1]]}
                                             for p in paths}}
        files = {p: '# installed\n' for p in paths}
        files.update({f'crates/{pkg}/Cargo.toml': f'[package]\nname="{pkg}"\n[lib]\npath="src/lib.rs"\n',
                      f'crates/{pkg}/src/lib.rs': 'pub mod protected_bft_v3;\n',
                      f'crates/{pkg}/src/protected_bft_v3/mod.rs': '// backend pending\n'})
        for path, contents in files.items():
            destination = root / path
            destination.parent.mkdir(parents=True, exist_ok=True)
            destination.write_text(contents)
        return data, paths

    def missing_postgres_paths(self, root, data):
        scope = root / 'scripts/ci-required-scope.json'
        scope.write_text(json.dumps(data))
        return scope_paths.find_missing_scope_paths(root, scope)

    def test_postgres_prerequisite_requires_atomic_pair_and_only_its_json_positions(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            data, _ = self.postgres_fixture(root)
            pair = [data['postgres_test_contract'][key] for key in ('module', 'source')]
            self.assertEqual(self.missing_postgres_paths(root, data), [])
            data['rules'] = [*pair, 'scripts/unrelated-missing.py']
            self.assertEqual([path for _, path in self.missing_postgres_paths(root, data)], data['rules'])
            del data['rules']
            for key in ('postgres_test_contract.module', 'postgres_test_contract.source'):
                data[key] = 'crates/unrelated/src/missing.rs'
                self.assertEqual(self.missing_postgres_paths(root, data), [(key, data[key])])
                del data[key]
            for present, absent in (pair, pair[::-1]):
                with self.subTest(present=present):
                    file = root / present
                    file.parent.mkdir(parents=True, exist_ok=True)
                    file.write_text('// installed\n')
                    self.assertEqual([path for _, path in self.missing_postgres_paths(root, data)], [absent])
                    file.unlink()
            for path in pair:
                (root / path).write_text('// installed\n')
            self.assertEqual(self.missing_postgres_paths(root, data), [])

    def test_postgres_prerequisite_requires_real_resources_and_nonempty_governed_contracts(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            data, paths = self.postgres_fixture(root)
            expected = {data['postgres_test_contract'][key] for key in ('module', 'source')}
            for path in paths:
                with self.subTest(resource=path):
                    (root / path).unlink()
                    self.assertTrue(expected <= {p for _, p in self.missing_postgres_paths(root, data)})
                    (root / path).write_text('# installed\n')
                for section in ('scoped_control_paths', 'python_control_contracts'):
                    changed = json.loads(json.dumps(data))
                    del changed[section][path]
                    self.assertTrue(expected <= {p for _, p in self.missing_postgres_paths(root, changed)})
                for tests in ([], ['scripts/missing.test.py'], ['scripts/ci_process_runner.py']):
                    changed = json.loads(json.dumps(data))
                    changed['python_control_contracts'][path]['tests'] = tests
                    self.assertTrue(expected <= {p for _, p in self.missing_postgres_paths(root, changed)})

    def test_postgres_test_owner_relocation_keeps_one_real_trusted_resource(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            data, _ = self.postgres_fixture(root)
            old = 'scripts/ci-postgres.test.py'
            new = 'scripts/tests/ci-postgres.test.py'
            old_file, new_file = root / old, root / new
            new_file.parent.mkdir(parents=True, exist_ok=True)
            old_file.rename(new_file)
            data['scoped_control_paths'][new] = data['scoped_control_paths'].pop(old)
            data['python_control_contracts'][new] = data['python_control_contracts'].pop(old)
            for contract in data['python_control_contracts'].values():
                contract['tests'] = [new if path == old else path
                                     for path in contract['tests']]
            pair = {data['postgres_test_contract'][key] for key in ('module', 'source')}
            self.assertEqual(self.missing_postgres_paths(root, data), [])
            old_file.write_text('# duplicate old owner\n')
            self.assertTrue(pair <= {path for _, path in self.missing_postgres_paths(root, data)})
            old_file.unlink()
            new_file.unlink()
            self.assertTrue(pair <= {path for _, path in self.missing_postgres_paths(root, data)})
            new_file.symlink_to(root / 'scripts/ci-postgres.py')
            self.assertTrue(pair <= {path for _, path in self.missing_postgres_paths(root, data)})
            new_file.unlink()
            new_file.write_text('# legitimate new owner\n')
            for field in ('scoped_control_paths', 'python_control_contracts'):
                damaged = json.loads(json.dumps(data))
                damaged[field].pop(new)
                self.assertTrue(pair <= {path for _, path in self.missing_postgres_paths(root, damaged)})

    def test_postgres_prerequisite_rejects_wrong_contract_or_cargo_identity(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            data, _ = self.postgres_fixture(root)
            mutations = [('version', 2), ('module', 'crates/oasis7_distfs/src/../bad.rs'),
                         ('source', 'crates/oasis7_distfs/src/other/tests.rs'),
                         ('case', 'unrelated::tests::same_name'),
                         ('target', dict(data['postgres_test_contract']['target'], target_name='wrong'))]
            for key, value in mutations:
                with self.subTest(key=key):
                    changed = json.loads(json.dumps(data))
                    changed['postgres_test_contract'][key] = value
                    self.assertTrue(self.missing_postgres_paths(root, changed))
            pkg = data['postgres_test_contract']['target']['package']
            for path in (f'crates/{pkg}/src/lib.rs', f'crates/{pkg}/Cargo.toml'):
                (root / path).unlink()
                self.assertTrue(self.missing_postgres_paths(root, data))

    def test_flags_missing_exact_path_and_skips_globs_and_reserved_prefixes(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "scripts").mkdir()
            (root / "scripts/exists.py").write_text("# ok\n", encoding="utf-8")
            scope = root / "scripts/ci-required-scope.json"
            scope.write_text(
                json.dumps(
                    {
                        "rules": [
                            "scripts/exists.py",
                            "scripts/glob-*.py",
                            "crates/missing/src/ghost.rs",
                        ],
                        "reserved_empty_dir_prefixes": ["crates/reserved/"],
                    }
                ),
                encoding="utf-8",
            )
            missing = scope_paths.find_missing_scope_paths(root, scope)
            self.assertEqual([p for _, p in missing], ["crates/missing/src/ghost.rs"])

    def test_fast_path_canary_accepts_healthy_fixture_and_catches_regressions(self) -> None:
        import hashlib

        planner = SCRIPTS_DIR / "plan-rust-required-scope.py"
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "scripts").mkdir()
            src = root / "crates/demo/src"
            src.mkdir(parents=True)
            build_rs = root / "crates/demo/build.rs"
            build_rs.write_text("fn main() {}\n", encoding="utf-8")
            anchor_rs = root / "crates/demo/src/anchor.rs"
            anchor_rs.write_text("pub fn anchor() -> u8 { 1 }\n", encoding="utf-8")
            caller_rs = root / "crates/demo/src/caller.rs"
            caller_rs.write_text("pub fn call() -> u8 { super::anchor::anchor() }\n", encoding="utf-8")
            (root / "crates/demo/Cargo.toml").write_text(
                '[package]\nname = "demo"\nversion = "0.1.0"\nedition = "2021"\n'
                '[features]\ndefault = []\ntest_tier_required = []\ntest_tier_full = ["test_tier_required"]\n',
                encoding="utf-8",
            )
            (src / "lib.rs").write_text(
                "pub mod anchor;\npub mod caller;\npub mod domain;\n",
                encoding="utf-8",
            )
            domain_rs = src / "domain.rs"
            domain_rs.write_text(
                'const META: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/meta.txt"));\n'
                "pub fn ok() -> usize { META.len() }\n",
                encoding="utf-8",
            )

            def sha(path: Path) -> str:
                return hashlib.sha256(path.read_bytes()).hexdigest()

            base_scope = {
                "generated_inputs": [
                    {
                        "package": "demo",
                        "producer": "crates/demo/build.rs",
                        "producer_sha256": sha(build_rs),
                        "outputs": ["meta.txt"],
                    }
                ],
                "reviewed_member_build_scripts": [
                    {
                        "package": "demo",
                        "script": "crates/demo/build.rs",
                        "sha256": sha(build_rs),
                    }
                ],
                "ordinary_scale_contract": {
                    "anchors": {"crates/demo/src/anchor.rs": sha(anchor_rs)}
                },
                "ordinary_fast_support_contracts": [
                    {"package": "demo", "callers": {"crates/demo/src/caller.rs": sha(caller_rs)}}
                ],
                "ordinary_fast_targets": {
                    "demo-lib": {
                        "package": "demo",
                        "target_kind": "lib",
                        "target_name": "demo",
                        "default_features": False,
                        "features": ["test_tier_required"],
                        "cases": [],
                    }
                },
                "ordinary_fast_component_rules": [
                    {"match": ["crates/demo/src/**"], "exclude": [], "targets": ["demo-lib"]}
                ],
            }
            scope = root / "scripts/ci-required-scope.json"
            scope.write_text(json.dumps(base_scope), encoding="utf-8")

            self.assertEqual(scope_paths.check_ci_fast_path_health(root, scope, planner), [])

            # 1. Stale producer_sha256 and reviewed_member_build_scripts sha256 anchors caught
            build_rs.write_text("fn main() { println!(\"changed\"); }\n", encoding="utf-8")
            errs = scope_paths.check_ci_fast_path_health(root, scope, planner)
            self.assertTrue(any("generated_inputs[0].producer_sha256: stale SHA-256 for crates/demo/build.rs" in e for e in errs), errs)
            self.assertTrue(any("reviewed_member_build_scripts[0].sha256: stale SHA-256 for crates/demo/build.rs" in e for e in errs), errs)
            build_rs.write_text("fn main() {}\n", encoding="utf-8")

            # 2. Unregistered OUT_DIR include_bytes! caught
            domain_rs.write_text(
                'const SECRET: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/unregistered.bin"));\n'
                "pub fn ok() -> usize { SECRET.len() }\n",
                encoding="utf-8",
            )
            errs = scope_paths.check_ci_fast_path_health(root, scope, planner)
            self.assertTrue(any("unregistered OUT_DIR" in e for e in errs), errs)

            # 3. Narrow-unproven test_tier_full gate on production file caught
            domain_rs.write_text(
                "pub fn ok() -> usize { 1 }\n"
                '#[cfg(all(test, feature = "test_tier_full"))]\n'
                "fn full_only_helper() -> usize { 2 }\n",
                encoding="utf-8",
            )
            errs = scope_paths.check_ci_fast_path_health(root, scope, planner)
            self.assertTrue(any("narrow-unproven #[cfg(...test_tier_full...)]" in e for e in errs), errs)

            # 4. Conditional #[cfg_attr(..., path = ...)] (including bracket inside string literal) caught
            domain_rs.write_text(
                '#[cfg_attr(all(test, doc = "a]b"), path = "anchor.rs")]\nmod sub;\npub fn ok() -> usize { 1 }\n',
                encoding="utf-8",
            )
            errs = scope_paths.check_ci_fast_path_health(root, scope, planner)
            self.assertTrue(any("uncertain module path attribute" in e for e in errs), errs)

            # 4b. Comment-separated include_bytes /* c */ ! OUT_DIR & >200-char doc-comment inline #[path] caught
            domain_rs.write_text(
                'const X: &[u8] = include_bytes /* c */ !(concat!(env!("OUT_DIR"), "/unregistered.bin"));\n'
                '# /* c */ [r#path = "sub"]\n'
                + ("/// " + ("x" * 220) + "\n")
                + "pub mod inline_mod {}\npub fn ok() -> usize { X.len() }\n",
                encoding="utf-8",
            )
            errs = scope_paths.check_ci_fast_path_health(root, scope, planner)
            self.assertTrue(any("unregistered OUT_DIR" in e for e in errs), errs)
            self.assertTrue(any("uncertain module path attribute" in e for e in errs), errs)

            # 5. Ambiguous foo.rs + foo/mod.rs caught
            domain_rs.write_text("pub fn ok() -> usize { 1 }\n", encoding="utf-8")
            (src / "domain").mkdir()
            (src / "domain/mod.rs").write_text("pub fn conflict() {}\n", encoding="utf-8")
            errs = scope_paths.check_ci_fast_path_health(root, scope, planner)
            self.assertTrue(any("ambiguous Rust module files" in e for e in errs), errs)

    def test_head_full_tree_zero_unknown_catches_unregistered_file_symlink_and_gitlink(self) -> None:
        planner = SCRIPTS_DIR / "plan-rust-required-scope.py"
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            subprocess.run(["git", "init", "-q"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.email", "test@example.com"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.name", "Test"], cwd=root, check=True)
            (root / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/demo"]\n', encoding="utf-8")
            (root / "crates/demo/src").mkdir(parents=True)
            (root / "crates/demo/Cargo.toml").write_text('[package]\nname = "demo"\nversion = "0.1.0"\n', encoding="utf-8")
            (root / "crates/demo/src/lib.rs").write_text("pub fn ok() {}\n", encoding="utf-8")
            (root / "scripts").mkdir(parents=True)
            scope = root / "scripts/ci-required-scope.json"
            scope.write_text(
                json.dumps({
                    "groups": {"baseline": {}, "workflow_governance": {}},
                    "package_groups": {"demo": ["baseline"]},
                    "rules": [{"match": ["scripts/ci-required-scope.json"], "groups": ["workflow_governance"], "reason": "cfg"}],
                }),
                encoding="utf-8",
            )
            (root / "unregistered.txt").write_text("hello\n", encoding="utf-8")
            (root / "link_to_unregistered").symlink_to("unregistered.txt")
            sub_repo = root / "_sub_src"
            sub_repo.mkdir()
            subprocess.run(["git", "init", "-q"], cwd=sub_repo, check=True)
            subprocess.run(["git", "config", "user.email", "test@example.com"], cwd=sub_repo, check=True)
            subprocess.run(["git", "config", "user.name", "Test"], cwd=sub_repo, check=True)
            (sub_repo / "README.md").write_text("sub\n", encoding="utf-8")
            subprocess.run(["git", "add", "."], cwd=sub_repo, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "sub"], cwd=sub_repo, check=True)
            sub_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=sub_repo, text=True).strip()
            subprocess.run(
                ["git", "update-index", "--add", "--cacheinfo", f"160000,{sub_sha},third_party/unregistered_sub"],
                cwd=root,
                check=True,
            )
            subprocess.run(["git", "add", "Cargo.toml", "crates", "scripts", "unregistered.txt", "link_to_unregistered"], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "init"], cwd=root, check=True)

            unregistered = scope_paths.find_unregistered_tracked_paths(root, scope, planner)
            self.assertEqual(
                unregistered,
                ["link_to_unregistered", "third_party/unregistered_sub", "unregistered.txt"],
            )
            proc = subprocess.run(
                ["python3", str(SCRIPTS_DIR / "check-ci-scope-paths.py"), "--repo-root", str(root), "--skip-fast-paths"],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(proc.returncode, 0)
            for expected in ("unregistered.txt", "link_to_unregistered", "third_party/unregistered_sub"):
                self.assertIn(expected, proc.stderr)

            # Registering all three entries makes HEAD clean.
            scope.write_text(
                json.dumps({
                    "groups": {"baseline": {}, "workflow_governance": {}},
                    "package_groups": {"demo": ["baseline"]},
                    "rules": [
                        {"match": ["scripts/ci-required-scope.json"], "groups": ["workflow_governance"], "reason": "cfg"},
                        {"match": ["unregistered.txt", "link_to_unregistered", "third_party/unregistered_sub"], "groups": ["baseline"], "reason": "reg"},
                    ],
                }),
                encoding="utf-8",
            )
            self.assertEqual(scope_paths.find_unregistered_tracked_paths(root, scope, planner), [])


    def test_scope_case_and_prefix_inventory_catches_renamed_fn_and_mod_prefix(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "crates/demo/src/submod").mkdir(parents=True)
            (root / "crates/demo/Cargo.toml").write_text('[package]\nname = "demo"\n', encoding="utf-8")
            (root / "crates/demo/src/lib.rs").write_text("mod submod;\n", encoding="utf-8")
            (root / "crates/demo/src/submod/mod.rs").write_text(
                "#[cfg(test)]\nmod tests {\n    #[test]\n    fn live_contract_case() {}\n}\n",
                encoding="utf-8",
            )
            scope = root / "scripts/ci-required-scope.json"
            scope.parent.mkdir(parents=True)
            scope.write_text(
                json.dumps({
                    "ordinary_fast_targets": {
                        "demo-lib": {
                            "package": "demo",
                            "target_kind": "lib",
                            "target_name": "demo",
                            "cases": ["submod::tests::live_contract_case"],
                            "case_prefixes": ["submod::tests::"],
                        }
                    }
                }),
                encoding="utf-8",
            )
            self.assertEqual(scope_paths.check_scope_case_and_prefix_inventory(root, scope), [])

            scope.write_text(
                json.dumps({
                    "ordinary_fast_targets": {
                        "demo-lib": {
                            "package": "demo",
                            "target_kind": "lib",
                            "target_name": "demo",
                            "cases": ["submod::tests::renamed_away_case"],
                            "case_prefixes": ["vanished_mod::tests::"],
                        }
                    }
                }),
                encoding="utf-8",
            )
            errs = scope_paths.check_scope_case_and_prefix_inventory(root, scope)
            self.assertEqual(len(errs), 2)
            self.assertTrue(any("renamed_away_case" in e for e in errs))
            self.assertTrue(any("vanished_mod" in e for e in errs))


class DocCargoTestCommandsTests(unittest.TestCase):
    def test_reports_missing_test_filter_and_accepts_existing_one(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "crates/demo/src").mkdir(parents=True)
            (root / "crates/demo/Cargo.toml").write_text('[package]\nname = "demo"\n', encoding="utf-8")
            (root / "crates/demo/src/lib.rs").write_text("fn live_case() {}\n", encoding="utf-8")
            doc = root / "doc/guide.md"
            doc.parent.mkdir(parents=True)
            doc.write_text(
                "- `cargo test -p demo live_case -- --nocapture`\n"
                "- `cargo test -p demo vanished_case -- --nocapture`\n",
                encoding="utf-8",
            )
            warnings = doc_cargo.check_docs(root, [doc])
            self.assertEqual(len(warnings), 1)
            self.assertIn("vanished_case", warnings[0])

    def test_diff_added_only_strict_ignores_legacy_lines_and_blocks_new_invalid_filter(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            subprocess.run(["git", "init", "-q", "-b", "main"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.email", "test@example.com"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.name", "Test"], cwd=root, check=True)
            (root / "crates/demo/src").mkdir(parents=True)
            (root / "crates/demo/Cargo.toml").write_text('[package]\nname = "demo"\n', encoding="utf-8")
            (root / "crates/demo/src/lib.rs").write_text("fn live_case() {}\n", encoding="utf-8")
            doc = root / "doc/guide.md"
            doc.parent.mkdir(parents=True)
            doc.write_text(
                "# Guide\n"
                "- Legacy: `cargo test -p demo legacy_missing_case`\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "base"], cwd=root, check=True)
            base_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            # Editing unrelated lines + adding a valid command must pass --diff-added-only --strict
            doc.write_text(
                "# Guide\n"
                "- Legacy: `cargo test -p demo legacy_missing_case`\n"
                "- New valid: `cargo test -p demo live_case -- --nocapture`\n",
                encoding="utf-8",
            )
            (root / "README.md").write_text(
                "Top-level command: `cargo test -p demo live_case`\n",
                encoding="utf-8",
            )
            (root / "vendor").mkdir()
            (root / "vendor/opaque.S").write_bytes(b"// opaque vendor source: \xfc\n")
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "add-valid"], cwd=root, check=True)
            good_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()
            self.assertEqual(
                [(path, lineno) for path, lineno, _ in
                 doc_cargo.collect_added_doc_lines(root, base_sha, good_sha)],
                [("README.md", 1), ("doc/guide.md", 3)],
            )
            rc_good = doc_cargo.main(
                ["--repo-root", str(root), "--base", base_sha, "--head", good_sha, "--diff-added-only", "--strict"]
            )
            self.assertEqual(rc_good, 0)

            # Adding an invalid command on a new line must fail --diff-added-only --strict
            doc.write_text(
                "# Guide\n"
                "- Legacy: `cargo test -p demo legacy_missing_case`\n"
                "- New valid: `cargo test -p demo live_case -- --nocapture`\n"
                "- New broken: `cargo test -p demo newly_broken_case`\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "add-broken"], cwd=root, check=True)
            bad_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()
            rc_bad = doc_cargo.main(
                ["--repo-root", str(root), "--base", base_sha, "--head", bad_sha, "--diff-added-only", "--strict"]
            )
            self.assertEqual(rc_bad, 1)

            # Advance base (main) by deleting the legacy broken line; un-rebased good_sha must still pass via merge-base
            subprocess.run(["git", "checkout", "-q", "-b", "main-advanced", base_sha], cwd=root, check=True)
            doc.write_text("# Guide\n", encoding="utf-8")
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "main-removed-legacy"], cwd=root, check=True)
            advanced_base_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()
            rc_behind = doc_cargo.main(
                ["--repo-root", str(root), "--base", advanced_base_sha, "--head", good_sha, "--diff-added-only", "--strict"]
            )
            self.assertEqual(rc_behind, 0)

            # Invalid git ref must fail closed with exit code 2
            rc_invalid = doc_cargo.main(
                ["--repo-root", str(root), "--base", "deadbeef", "--head", good_sha, "--diff-added-only", "--strict"]
            )
            self.assertEqual(rc_invalid, 2)

    def test_full_corpus_strict_scans_all_active_docs_and_skips_archives(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            subprocess.run(["git", "init", "-q", "-b", "main"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.email", "test@example.com"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.name", "Test"], cwd=root, check=True)
            (root / "crates/demo/src").mkdir(parents=True)
            (root / "crates/demo/Cargo.toml").write_text('[package]\nname = "demo"\n', encoding="utf-8")
            (root / "crates/demo/src/lib.rs").write_text("fn live_case() {}\n", encoding="utf-8")
            (root / "doc/active").mkdir(parents=True)
            (root / "doc/archive").mkdir(parents=True)
            (root / "doc/active/guide.md").write_text("- `cargo test -p demo live_case`\n", encoding="utf-8")
            (root / "doc/archive/old.md").write_text("- `cargo test -p demo archived_gone`\n", encoding="utf-8")
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "clean"], cwd=root, check=True)
            self.assertEqual(doc_cargo.main(["--repo-root", str(root), "--full-corpus", "--strict"]), 0)

            (root / "doc/active/guide.md").write_text("- `cargo test -p demo missing_symbol`\n", encoding="utf-8")
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "stale"], cwd=root, check=True)
            self.assertEqual(doc_cargo.main(["--repo-root", str(root), "--full-corpus", "--strict"]), 1)


class RustHygieneGitHubIssueTests(unittest.TestCase):
    def test_fetch_github_issue_status_handles_open_closed_pr_404_and_transient_retry(self) -> None:
        import io
        import urllib.error

        class FakeResp:
            def __init__(self, body: str) -> None:
                self._body = body.encode("utf-8")

            def read(self) -> bytes:
                return self._body

            def __enter__(self) -> "FakeResp":
                return self

            def __exit__(self, *args: object) -> None:
                return None

        # Invalid repo slug must be rejected before issuing any HTTP request
        called = False

        def fail_if_called(req: object, timeout: float = 8.0) -> object:
            nonlocal called
            called = True
            raise AssertionError("opener must not be called for invalid repo slug")

        for bad_repo in ("../evil/repo", "owner/repo?x=1", "bad slug", "onlyone"):
            st, _ = rust_hygiene.fetch_github_issue_status(bad_repo, 101, "tok", opener=fail_if_called)
            self.assertEqual(st, "warn")
        self.assertFalse(called)

        st, _ = rust_hygiene.fetch_github_issue_status(
            "nil-studio/oasis7",
            101,
            "tok",
            opener=lambda req, timeout=8.0: FakeResp(json.dumps({"state": "open"})),
        )
        self.assertEqual(st, "open")

        st, _ = rust_hygiene.fetch_github_issue_status(
            "nil-studio/oasis7",
            102,
            "tok",
            opener=lambda req, timeout=8.0: FakeResp(json.dumps({"state": "closed"})),
        )
        self.assertEqual(st, "closed")

        st, _ = rust_hygiene.fetch_github_issue_status(
            "nil-studio/oasis7",
            103,
            "tok",
            opener=lambda req, timeout=8.0: FakeResp(json.dumps({"state": "open", "pull_request": {}})),
        )
        self.assertEqual(st, "is_pr")

        def raise_404(req: object, timeout: float = 8.0) -> object:
            raise urllib.error.HTTPError("https://api.github.com", 404, "Not Found", {}, io.BytesIO(b""))

        st, _ = rust_hygiene.fetch_github_issue_status("nil-studio/oasis7", 404, "tok", opener=raise_404)
        self.assertEqual(st, "not_found")

        # Transient 503 retries max_retries times then degrades to warn
        attempts = 0
        sleeps: list[float] = []

        def raise_503(req: object, timeout: float = 8.0) -> object:
            nonlocal attempts
            attempts += 1
            raise urllib.error.HTTPError("https://api.github.com", 503, "Unavailable", {}, io.BytesIO(b""))

        st, detail = rust_hygiene.fetch_github_issue_status(
            "nil-studio/oasis7",
            503,
            "tok",
            max_retries=2,
            opener=raise_503,
            sleep_fn=sleeps.append,
        )
        self.assertEqual(st, "warn")
        self.assertEqual(attempts, 3)
        self.assertEqual(sleeps, [0.5, 1.0])
        self.assertIn("503", detail)

    def test_fetch_github_issue_status_retries_and_degrades_on_http_exception(self) -> None:
        import http.client

        class FakeIncompleteResp:
            def read(self) -> bytes:
                raise http.client.IncompleteRead(b'{"state":', 32)

            def __enter__(self) -> "FakeIncompleteResp":
                return self

            def __exit__(self, *args: object) -> None:
                return None

        class FakeGoodResp:
            def read(self) -> bytes:
                return json.dumps({"state": "open"}).encode("utf-8")

            def __enter__(self) -> "FakeGoodResp":
                return self

            def __exit__(self, *args: object) -> None:
                return None

        # Transient IncompleteRead on attempt 1 followed by valid response on attempt 2 succeeds
        flaky_attempts = 0
        flaky_sleeps: list[float] = []

        def flaky_opener(req: object, timeout: float = 8.0) -> object:
            nonlocal flaky_attempts
            flaky_attempts += 1
            if flaky_attempts == 1:
                return FakeIncompleteResp()
            return FakeGoodResp()

        st_recovered, detail_recovered = rust_hygiene.fetch_github_issue_status(
            "nil-studio/oasis7",
            9169,
            "tok",
            max_retries=2,
            opener=flaky_opener,
            sleep_fn=flaky_sleeps.append,
        )
        self.assertEqual(st_recovered, "open")
        self.assertEqual(detail_recovered, "")
        self.assertEqual(flaky_attempts, 2)
        self.assertEqual(flaky_sleeps, [0.5])

        # Persistent IncompleteRead across all retries degrades to warn instead of raising
        fail_attempts = 0
        fail_sleeps: list[float] = []

        def always_incomplete(req: object, timeout: float = 8.0) -> object:
            nonlocal fail_attempts
            fail_attempts += 1
            return FakeIncompleteResp()

        st_warn, detail_warn = rust_hygiene.fetch_github_issue_status(
            "nil-studio/oasis7",
            9171,
            "tok",
            max_retries=2,
            opener=always_incomplete,
            sleep_fn=fail_sleeps.append,
        )
        self.assertEqual(st_warn, "warn")
        self.assertEqual(fail_attempts, 3)
        self.assertEqual(fail_sleeps, [0.5, 1.0])
        self.assertIn("IncompleteRead", detail_warn)

    def test_check_allow_dead_code_github_issue_verification(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            subprocess.run(["git", "init", "-q", "-b", "main"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.email", "test@example.com"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.name", "Test"], cwd=root, check=True)
            src = root / "crates/demo/src"
            src.mkdir(parents=True)
            (src / "lib.rs").write_text("pub fn base() {}\n", encoding="utf-8")
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "base"], cwd=root, check=True)
            base_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            (src / "lib.rs").write_text(
                "pub fn base() {}\n"
                "// dark: #100\n"
                "#[allow(dead_code)]\n"
                "fn ok_open() {}\n"
                "// dark: #200\n"
                "#[allow(dead_code)]\n"
                "fn bad_closed() {}\n"
                "// dark: #300\n"
                "#[allow(dead_code)]\n"
                "fn bad_pr() {}\n"
                "// dark: #404\n"
                "#[allow(dead_code)]\n"
                "fn bad_missing() {}\n"
                "// dark: #503\n"
                "#[allow(dead_code)]\n"
                "fn ok_warn_degraded() {}\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "head"], cwd=root, check=True)
            head_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            table = {
                100: ("open", ""),
                200: ("closed", "issue #200 is closed"),
                300: ("is_pr", "#300 is a pull request"),
                404: ("not_found", "issue #404 does not exist"),
                503: ("warn", "HTTP 503 degraded to warning"),
            }
            violations = rust_hygiene.check_allow_dead_code_comments(
                root,
                base_sha,
                head_sha,
                check_github_issues=True,
                github_repo="nil-studio/oasis7",
                issue_fetcher=lambda repo, num, tok: table[num],
            )
            self.assertEqual(len(violations), 3)
            self.assertIn("RUST_ALLOW_DEAD_CODE_ISSUE_CLOSED", violations[0])
            self.assertIn("RUST_ALLOW_DEAD_CODE_REF_IS_PR", violations[1])
            self.assertIn("RUST_ALLOW_DEAD_CODE_ISSUE_NOT_FOUND", violations[2])


    def test_standalone_dark_markers_and_workspace_audit(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            subprocess.run(["git", "init", "-q", "-b", "main"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.email", "test@example.com"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.name", "Test"], cwd=root, check=True)
            (root / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/demo"]\n', encoding="utf-8")
            (root / "crates/demo").mkdir(parents=True)
            (root / "crates/demo/Cargo.toml").write_text('[package]\nname = "demo"\nversion = "0.1.0"\n', encoding="utf-8")
            src = root / "crates/demo/src"
            src.mkdir(parents=True)
            (src / "lib.rs").write_text("// dark: #900\npub fn legacy_wired() {}\n", encoding="utf-8")
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "base"], cwd=root, check=True)
            base_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            (src / "lib.rs").write_text(
                "// dark: #900\n"
                "pub fn legacy_wired() {}\n"
                "/// Dark passive backing for one runway segment\n"
                "// Dark mode uses the alternate palette.\n"
                "// dark: missing number\n"
                "pub fn bad_no_num() {}\n"
                "// dark: #100\n"
                "pub fn ok_open_dark() {}\n"
                "// dark: #200\n"
                "pub fn bad_closed_dark() {}\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "head"], cwd=root, check=True)
            head_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            table = {
                100: ("open", ""),
                200: ("closed", "issue #200 is closed"),
                900: ("closed", "issue #900 is closed"),
            }
            diff_violations = rust_hygiene.check_allow_dead_code_comments(
                root,
                base_sha,
                head_sha,
                check_github_issues=True,
                github_repo="nil-studio/oasis7",
                issue_fetcher=lambda repo, num, tok: table[num],
            )
            self.assertEqual(len(diff_violations), 2, diff_violations)
            self.assertIn("RUST_DARK_MARKER_MISSING_ISSUE", diff_violations[0])
            self.assertIn("RUST_DARK_MARKER_ISSUE_CLOSED", diff_violations[1])

            audit_violations = rust_hygiene.check_workspace_dark_markers(
                root,
                github_repo="nil-studio/oasis7",
                issue_fetcher=lambda repo, num, tok: table[num],
            )
            self.assertEqual(len(audit_violations), 3, audit_violations)
            self.assertTrue(any("#900" in v and "RUST_DARK_MARKER_ISSUE_CLOSED" in v for v in audit_violations))

    def test_keep_dead_code_reason_and_workspace_allow_dead_code_audit(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            subprocess.run(["git", "init", "-q", "-b", "main"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.email", "test@example.com"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.name", "Test"], cwd=root, check=True)
            (root / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/demo"]\n', encoding="utf-8")
            (root / "crates/demo").mkdir(parents=True)
            (root / "crates/demo/Cargo.toml").write_text('[package]\nname = "demo"\nversion = "0.1.0"\n', encoding="utf-8")
            src = root / "crates/demo/src"
            src.mkdir(parents=True)
            (src / "lib.rs").write_text(
                "// dark: #100\n#[allow(dead_code)]\nfn previously_documented() {}\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "base"], cwd=root, check=True)
            base_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            # Delete preceding `// dark: #100` while leaving `#[allow(dead_code)]` line untouched,
            # and exercise valid vs placeholder/closed `keep(dead_code):` forms.
            (src / "lib.rs").write_text(
                "#[allow(dead_code)]\n"
                "fn previously_documented() {}\n"
                "// keep(dead_code): Viewer JS bridge JSON wire field.\n"
                "#[allow(dead_code)]\n"
                "fn valid_keep_comment() {}\n"
                "#[allow(dead_code, reason = \"keep(dead_code): feature-disabled stub surface\")]\n"
                "fn valid_keep_attr() {}\n"
                "// keep(dead_code): todo\n"
                "#[allow(dead_code)]\n"
                "fn placeholder_keep_rejected() {}\n"
                "// keep(dead_code): stub mirrors feature surface (#200)\n"
                "#[allow(dead_code)]\n"
                "fn keep_with_closed_issue_rejected() {}\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "head"], cwd=root, check=True)
            head_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            table = {100: ("open", ""), 200: ("closed", "issue #200 is closed")}
            diff_violations = rust_hygiene.check_allow_dead_code_comments(
                root,
                base_sha,
                head_sha,
                check_github_issues=True,
                github_repo="nil-studio/oasis7",
                issue_fetcher=lambda repo, num, tok: table[num],
            )
            self.assertEqual(len(diff_violations), 2, diff_violations)
            self.assertTrue(any("RUST_ALLOW_DEAD_CODE_MISSING_ISSUE" in v for v in diff_violations))
            self.assertTrue(any("RUST_ALLOW_DEAD_CODE_ISSUE_CLOSED" in v and "#200" in v for v in diff_violations))

            ws_violations = rust_hygiene.check_workspace_allow_dead_code(
                root,
                github_repo="nil-studio/oasis7",
                issue_fetcher=lambda repo, num, tok: table[num],
            )
            # Catches line 1 orphaned #[allow(dead_code)], placeholder `todo`, and closed `#200`
            self.assertEqual(len(ws_violations), 3, ws_violations)
            self.assertTrue(any("crates/demo/src/lib.rs:1 | RUST_ALLOW_DEAD_CODE_MISSING_ISSUE" in v for v in ws_violations))

    def test_real_workspace_has_zero_unjustified_allow_dead_code(self) -> None:
        repo_root = SCRIPTS_DIR.parent
        self.assertEqual(rust_hygiene.check_workspace_allow_dead_code(repo_root), [])

    def test_layering_guardrails_detects_regressions_and_ignores_comments(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            world_dir = root / "crates/oasis7_runtime/src/world"
            domains_dir = root / "crates/oasis7_runtime/src/domains/industrial"
            abi_dir = root / "crates/oasis7_wasm_abi/src"
            world_dir.mkdir(parents=True)
            domains_dir.mkdir(parents=True)
            abi_dir.mkdir(parents=True)

            # Clean baseline (including comments mentioning forbidden patterns) must pass.
            (world_dir / "mod.rs").write_text(
                '// #[path = "../domains/industrial/foo.rs"]\n'
                '/* #[path = "../domains/industrial/bar.rs"] */\n'
                'pub(crate) use crate::domains::industrial;\n',
                encoding="utf-8",
            )
            (domains_dir / "mod.rs").write_text(
                "// Previously used crate::world::transition::RootInstallContext.\n"
                "use crate::transaction::RootInstallContext;\n",
                encoding="utf-8",
            )
            (abi_dir / "lib.rs").write_text(
                "// mod economy; moved to oasis7_agent_api\n"
                "pub mod rule_plan;\n",
                encoding="utf-8",
            )
            self.assertEqual(rust_hygiene.check_layering_guardrails(root), [])

            # Inject one violation for each of the 3 invariants.
            (world_dir / "mod.rs").write_text(
                '#[path = "../domains/industrial/mod.rs"]\nmod leaked;\n',
                encoding="utf-8",
            )
            (domains_dir / "mod.rs").write_text(
                "use crate::world::transition::RootInstallContext;\n",
                encoding="utf-8",
            )
            (abi_dir / "economy.rs").write_text("pub struct Leaked;\n", encoding="utf-8")
            (abi_dir / "lib.rs").write_text(
                "pub mod economy;\n"
                "pub use crate::recipe_substitution::Rule;\n",
                encoding="utf-8",
            )

            violations = rust_hygiene.check_layering_guardrails(root)
            self.assertEqual(len(violations), 5, violations)
            self.assertTrue(any("RUST_LAYERING_REVERSE_DOMAIN_PATH" in v for v in violations))
            self.assertTrue(any("RUST_LAYERING_DOMAIN_WORLD_TRANSITION" in v for v in violations))
            self.assertEqual(
                sum(1 for v in violations if "RUST_LAYERING_WASM_ABI_BUSINESS_LEAK" in v),
                3,
                violations,
            )

    def test_real_workspace_passes_layering_guardrails(self) -> None:
        repo_root = SCRIPTS_DIR.parent
        self.assertEqual(rust_hygiene.check_layering_guardrails(repo_root), [])

    def test_test_tier_full_ratchet_blocks_new_heavy_ungated_module(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            ws_src = root / "crates/oasis7_world_service/src"
            ws_src.mkdir(parents=True)
            heavy_body = "#[test]\nfn heavy_case() {}\n" + ("// filler\n" * 305)
            (ws_src / "heavy_tests.rs").write_text(heavy_body, encoding="utf-8")
            (ws_src / "lib.rs").write_text(
                "#[cfg(test)]\nmod heavy_tests;\n",
                encoding="utf-8",
            )
            bad = rust_hygiene.check_test_tier_full_ratchet(root)
            self.assertEqual(len(bad), 1, bad)
            self.assertIn("RUST_TEST_TIER_FULL_RATCHET", bad[0])
            self.assertIn("heavy_tests.rs", bad[0])

            # Gating behind test_tier_full clears the ratchet violation.
            (ws_src / "lib.rs").write_text(
                '#[cfg(all(test, feature = "test_tier_full"))]\nmod heavy_tests;\n',
                encoding="utf-8",
            )
            self.assertEqual(rust_hygiene.check_test_tier_full_ratchet(root), [])

    def test_real_workspace_passes_test_tier_full_ratchet(self) -> None:
        repo_root = SCRIPTS_DIR.parent
        self.assertEqual(rust_hygiene.check_test_tier_full_ratchet(repo_root), [])


    def test_oversized_script_ratchet_blocks_new_oversized_script_and_passes_workspace(self) -> None:
        self.assertNotIn("crates/oasis7_runtime/src/native.rs", scope_paths.LEGACY_PRODUCTION_FULL_TIER_FILES)
        self.assertNotIn("scripts/plan-rust-required-scope.py", scope_paths.AST_WORKSPACE_PACKAGE_LITERAL_CEILINGS)
        repo_root = SCRIPTS_DIR.parent
        self.assertEqual(scope_paths.check_oversized_script_ratchet(repo_root), [])
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "scripts").mkdir()
            (root / "scripts/ok.py").write_text("x = 1\n" * 1200, encoding="utf-8")
            self.assertEqual(scope_paths.check_oversized_script_ratchet(root), [])
            (root / "scripts/too_big.sh").write_text("#!/usr/bin/env bash\n" + ("echo hi\n" * 1205), encoding="utf-8")
            errs = scope_paths.check_oversized_script_ratchet(root)
            self.assertEqual(len(errs), 1, errs)
            self.assertIn("scripts/too_big.sh", errs[0])


def load_tests(loader: unittest.TestLoader, tests: unittest.TestSuite, pattern: str | None) -> unittest.TestSuite:
    suite = unittest.TestSuite(tests)
    here = Path(__file__).resolve().parent
    for extra in sorted(here.glob("check-governance-hygiene-*.test.py")):
        spec = importlib.util.spec_from_file_location(extra.stem.replace("-", "_"), extra)
        if spec and spec.loader:
            mod = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(mod)
            suite.addTests(loader.loadTestsFromModule(mod))
    return suite


if __name__ == "__main__":
    unittest.main()
