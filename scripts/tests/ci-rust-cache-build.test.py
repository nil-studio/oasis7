#!/usr/bin/env python3
"""Verify retirement of the bare-metal shared-native-cache producer and script."""
import json
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[2]
RUST_CACHE_WORKFLOW = ROOT / '.github/workflows/rust-cache.yml'
CI_TESTS_SH = ROOT / 'scripts/ci-tests.sh'
REQUIRED_SCOPE_JSON = ROOT / 'scripts/ci-required-scope.json'
RETIRED_SCRIPT = ROOT / 'scripts/ci-shared-native-cache.py'


def parse_workflow_jobs(workflow_text: str) -> dict[str, str]:
    jobs_section = workflow_text.split('\njobs:\n', 1)[1]
    return dict(
        re.findall(
            r'^  ([a-z][a-z0-9_-]*):\n(.*?)(?=^  [a-z][a-z0-9_-]*:|\Z)',
            jobs_section,
            re.M | re.S,
        )
    )


class SharedNativeCacheRetirementTests(unittest.TestCase):
    def test_shared_native_cache_job_is_retired_from_rust_cache_workflow(self):
        workflow_text = RUST_CACHE_WORKFLOW.read_text(encoding='utf-8')
        jobs = parse_workflow_jobs(workflow_text)

        self.assertNotIn('shared-native-cache', jobs)
        self.assertEqual(
            set(jobs) - {'windows-qualification-cache'},
            {
                'browser-archive-cache',
                'rust-image-native-cache',
                'rust-image-component-cache',
                'web-wasm-cache',
            },
        )
        for job_name, body in jobs.items():
            if job_name == 'windows-qualification-cache':
                continue
            with self.subTest(job=job_name):
                self.assertRegex(
                    body,
                    re.compile(r'^    container:\n', re.M),
                    msg=f'{job_name} must run in a container',
                )

        self.assertRegex(workflow_text, re.compile(r'^\s+options:\s*\[full,\s*image-native\]\s*$', re.M))
        self.assertRegex(workflow_text, re.compile(r'^\s+group:\s*ci-shared-native-cache-main\s*$', re.M))

    def test_shared_native_cache_script_and_tier_are_absent(self):
        self.assertFalse(RETIRED_SCRIPT.exists(), f'{RETIRED_SCRIPT} must remain retired')

        ci_tests_text = CI_TESTS_SH.read_text(encoding='utf-8')
        self.assertNotIn('run_shared_native_cache_builds', ci_tests_text)
        self.assertNotIn('ci-shared-native-cache.py', ci_tests_text)
        self.assertNotRegex(ci_tests_text, r'\bcache-native\b')

    def test_required_scope_drops_retired_script_and_keeps_retirement_test(self):
        scope = json.loads(REQUIRED_SCOPE_JSON.read_text(encoding='utf-8'))
        self.assertNotIn('scripts/ci-shared-native-cache.py', REQUIRED_SCOPE_JSON.read_text(encoding='utf-8'))
        self.assertIn(
            'scripts/tests/ci-rust-cache-build.test.py',
            scope['workflow_governance_python_tests'],
        )

    def test_main_push_trigger_warms_image_caches_on_digest_or_warmup_changes(self):
        workflow_text = RUST_CACHE_WORKFLOW.read_text(encoding='utf-8')
        header = workflow_text.split('\njobs:\n', 1)[0]
        self.assertIn('  push:\n    branches: ["main"]\n    paths:\n', header)
        for required_path in (
            '- ".github/workflows/rust-cache.yml"',
            '- "scripts/ci-image-cache.py"',
            '- "scripts/ci-rust-cache-admission.py"',
            '- "rust-toolchain.toml"',
        ):
            self.assertIn(required_path, header)
        jobs = parse_workflow_jobs(workflow_text)
        for job_name in ('rust-image-native-cache', 'rust-image-component-cache', 'web-wasm-cache'):
            with self.subTest(job=job_name):
                body = jobs[job_name]
                self.assertIn("github.ref == 'refs/heads/main' && github.workflow_sha == github.sha", body)
                self.assertIn("github.event_name == 'push'", body)


if __name__ == '__main__':
    unittest.main()
