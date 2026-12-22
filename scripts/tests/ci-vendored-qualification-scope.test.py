#!/usr/bin/env python3
"""Unit tests for scripts/ci-vendored-qualification-scope.py."""
from __future__ import annotations

import importlib.util
import json
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location(
    'vendored_qual_scope', ROOT / 'scripts/ci-vendored-qualification-scope.py'
)
MOD = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MOD)


class VendoredQualificationScopeTests(unittest.TestCase):
    PR_FAST_PLAN = {
        'scope': 'targeted',
        'execution_profile': 'pr-fast',
        'test_policy_changed': False,
    }

    def test_unrelated_crate_edits_defer_all_three_on_pr_fast(self):
        self.assertEqual(
            MOD.select_targets_for_paths(
                self.PR_FAST_PLAN,
                ['crates/oasis7_runtime/src/lib.rs', 'crates/oasis7_world_state/src/lib.rs'],
            ),
            (),
        )

    def test_targeted_vendor_and_fixture_paths_select_matching_target(self):
        self.assertEqual(
            MOD.select_targets_for_paths(self.PR_FAST_PLAN, ['vendor/rustls-0.23.46/src/lib.rs']),
            ('rustls',),
        )
        self.assertEqual(
            MOD.select_targets_for_paths(self.PR_FAST_PLAN, ['scripts/fixtures/gateway-ring-namespace/probe-main.rs.in']),
            ('ring',),
        )
        self.assertEqual(
            MOD.select_targets_for_paths(self.PR_FAST_PLAN, ['scripts/ci-prepare-linux-gateway-h2-fixtures.py']),
            ('h2',),
        )
        self.assertEqual(
            MOD.select_targets_for_paths(
                self.PR_FAST_PLAN,
                ['vendor/h2-0.4.15/Cargo.toml', 'vendor/rustls-0.23.46/Cargo.toml'],
            ),
            ('rustls', 'h2'),
        )

    def test_shared_paths_and_non_pr_fast_plans_fail_closed_to_all(self):
        for shared in (
            'Cargo.toml',
            'Cargo.lock',
            'rust-toolchain.toml',
            '.cargo/config.toml',
            'scripts/ci-tests.sh',
            'scripts/ci-vendored-qualification-scope.py',
            '.github/workflows/rust.yml',
        ):
            with self.subTest(shared=shared):
                self.assertEqual(
                    MOD.select_targets_for_paths(self.PR_FAST_PLAN, [shared]),
                    MOD.ALL_TARGETS,
                )

        for plan in (
            {'scope': 'full', 'execution_profile': 'pr-fast', 'test_policy_changed': False},
            {'scope': 'targeted', 'execution_profile': 'main-fast', 'test_policy_changed': False},
            {'scope': 'targeted', 'execution_profile': 'pr-fast', 'test_policy_changed': True},
            {'scope': 'targeted', 'execution_profile': 'pr-fast'},
            None,
        ):
            with self.subTest(plan=plan):
                self.assertEqual(
                    MOD.select_targets_for_paths(plan, ['crates/oasis7_runtime/src/lib.rs']),
                    MOD.ALL_TARGETS,
                )

        self.assertEqual(MOD.select_targets_for_paths(self.PR_FAST_PLAN, []), MOD.ALL_TARGETS)
        self.assertEqual(MOD.select_targets_for_paths(self.PR_FAST_PLAN, ['../outside']), MOD.ALL_TARGETS)

    def test_resolve_targets_verifies_real_pr_merge_commit_and_fails_closed_on_tampering(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp) / 'repo'
            repo.mkdir()
            git = lambda *args: subprocess.check_output(['git', '-C', str(repo), *args], text=True).strip()
            git('init', '-b', 'main')
            git('config', 'user.email', 'test@example.com')
            git('config', 'user.name', 'Test')
            (repo / 'crates/oasis7_runtime/src').mkdir(parents=True)
            (repo / 'crates/oasis7_runtime/src/lib.rs').write_text('pub fn a() {}\n')
            git('add', '.')
            git('commit', '-m', 'base')
            base_sha = git('rev-parse', 'HEAD')

            git('checkout', '-b', 'feature')
            (repo / 'crates/oasis7_runtime/src/lib.rs').write_text('pub fn a() -> i32 { 1 }\n')
            git('commit', '-am', 'feature edit')
            pr_head = git('rev-parse', 'HEAD')

            git('checkout', 'main')
            git('merge', '--no-ff', 'feature', '-m', 'merge pr')
            merge_sha = git('rev-parse', 'HEAD')

            plan_path = Path(tmp) / 'selection.json'
            plan_path.write_text(json.dumps(self.PR_FAST_PLAN))
            event_path = Path(tmp) / 'event.json'
            event_path.write_text(json.dumps({
                'pull_request': {'base': {'sha': base_sha}, 'head': {'sha': pr_head}},
            }))
            env = {
                'GITHUB_ACTIONS': 'true',
                'GITHUB_EVENT_NAME': 'pull_request',
                'GITHUB_EVENT_PATH': str(event_path),
                'OASIS7_PRODUCT_DOC_BASE': base_sha,
                'OASIS7_PRODUCT_DOC_HEAD': merge_sha,
            }
            self.assertEqual(MOD.resolve_targets(str(plan_path), repo, env), ())
            # Local check or non-PR event or missing plan must fail closed.
            self.assertEqual(MOD.resolve_targets(str(plan_path), repo, env | {'OASIS7_LOCAL_CHECK': '1'}), MOD.ALL_TARGETS)
            self.assertEqual(MOD.resolve_targets(str(plan_path), repo, env | {'GITHUB_EVENT_NAME': 'push'}), MOD.ALL_TARGETS)
            self.assertEqual(MOD.resolve_targets(None, repo, env), MOD.ALL_TARGETS)


if __name__ == '__main__':
    unittest.main()
