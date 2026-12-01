#!/usr/bin/env python3
"""Offline source/distribution integrity and real SDK archive regression entry."""
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
ACTION = ROOT / '.github/actions/cache-sdk'
VENDOR = ROOT / 'vendor/actions-cache-explicit-context'
sys.path.insert(0, str(ROOT / 'scripts'))
from ci_process_runner import run


class CacheSdkTests(unittest.TestCase):
    def test_fixed_upstream_source_and_distribution_receipt(self):
        receipt = json.loads((ACTION / 'build-receipt.json').read_text())
        self.assertEqual(receipt['schema'], 1)
        self.assertEqual(set(receipt['outputs']), {item.name for item in VENDOR.iterdir()})
        for category, directory in (('inputs', ACTION), ('outputs', VENDOR)):
            for name, expected in receipt[category].items():
                self.assertEqual(hashlib.sha256((directory / name).read_bytes()).hexdigest(), expected, name)
        provenance = json.loads((ACTION / 'provenance.json').read_text())
        self.assertEqual(provenance['upstream_action']['sha'], '55cc8345863c7cc4c66a329aec7e433d2d1c52a9')
        lock = json.loads((ACTION / 'package-lock.json').read_text())
        self.assertEqual(lock['packages']['node_modules/@actions/cache']['version'], '6.1.0')
        self.assertEqual(lock['packages']['node_modules/@actions/cache']['integrity'], provenance['sdk']['dist']['integrity'])
        self.assertTrue(all('integrity' in entry and entry.get('resolved', '').startswith('https://registry.npmjs.org/')
                            for name, entry in lock['packages'].items() if name))
        self.assertFalse((ACTION / 'action.yml').exists(), 'Dark prerequisite must not add a runnable cache action')

    def test_idempotent_build_still_checks_provenance_mapping(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            for name in ('build.cjs', 'package-lock.json', 'provenance.json'):
                (root / name).write_bytes((ACTION / name).read_bytes())
            sdk = root / 'node_modules/@actions/cache'
            (sdk / 'lib').mkdir(parents=True)
            (sdk / 'package.json').write_text('{"version":"6.1.0"}')
            (sdk / 'lib/cache.js').write_text('already patched')
            digest = hashlib.sha256(b'already patched').hexdigest()
            patch = {'sdk': '6.1.0', 'files': {'lib/cache.js': {
                'before_sha256': '0' * 64, 'after_sha256': digest, 'replacements': []}}}
            (root / 'sdk-patch.json').write_text(json.dumps(patch))
            # Postimage fast path must not accept an unrelated provenance map.
            result = subprocess.run(['node', str(root / 'build.cjs'), '--patch-only'],
                                    capture_output=True, text=True, timeout=10)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('provenance patch mismatch', result.stderr)

    def test_real_sdk_tar_handoffs_and_v2_pre_extract_failure(self):
        with tempfile.TemporaryDirectory(prefix='cache-sdk-fixture-') as temporary:
            # This suite owns a fake loopback backend. Do not inherit real cache
            # endpoints, credentials or HTTP proxies from the hosted job.
            import os
            environment = {'PATH': os.environ['PATH'], 'HOME': temporary,
                           'TMPDIR': temporary, 'LANG': 'C.UTF-8',
                           'CACHE_SDK_FIXTURE_PYTHON': sys.executable}
            suites = [str(ACTION / 'sdk.test.cjs'),
                      str(ROOT / 'scripts/tests/ci-trusted-full-regression-cache-roles.test.mjs'),
                      str(ROOT / 'scripts/tests/ci-trusted-full-regression-cache-transport.test.mjs')]
            result = run(['node', '--test', *suites], ROOT,
                         environment, 'ci-tools', 'cache-sdk-loopback',
                         Path(temporary) / 'processes.jsonl', timeout_seconds=120)
            self.assertTrue(result['passed'], result)


if __name__ == '__main__':
    unittest.main()
