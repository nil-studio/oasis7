#!/usr/bin/env python3
"""Run the real phase driver against bounded fake external commands."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

SCRIPT = Path(__file__).with_name('ci-wasm-collector.sh').resolve()


class Phases(unittest.TestCase):
    def test_original_phase_failure_stops_later_work(self):
        for failure in ('collect', 'stage', 'verify', ''):
            with self.subTest(failure=failure), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                (root / 'scripts').mkdir()
                binary = root / 'bin'
                binary.mkdir()
                path = binary / 'id'
                path.write_text('#!/bin/bash\nif [[ "$1" == -G ]]; then echo "1001 456"; else echo 1001; fi\n')
                path.chmod(0o755)
                (root / 'outputs').touch()
                for name in ('git', 'python3', 'rustc', 'docker'):
                    path = binary / name
                    path.write_text('#!/bin/bash\nexit 0\n')
                    path.chmod(0o755)
                path = binary / 'rustup'
                path.write_text('#!/bin/bash\nprintf "rust-src\\nwasm32-unknown-unknown\\n"\n')
                path.chmod(0o755)
                path = binary / 'jq'
                path.write_text('#!/bin/bash\nexit 0\n')
                path.chmod(0o755)
                for phase, name in (
                    ('collect', 'ci-m1-wasm-summary.sh'),
                    ('stage', 'stage-wasm-summary-imports.sh'),
                    ('verify', 'wasm-release-evidence-report.sh'),
                ):
                    path = root / 'scripts' / name
                    path.write_text('#!/bin/bash\nset -eu\n'
                                    f'echo {phase} >> "$TRACE"\n'
                                    f'if [[ "$FAIL_PHASE" == {phase} ]]; then exit 29; fi\n'
                                    'mkdir -p output/ci/m1-wasm-release-evidence\n'
                                    'echo "{}" > output/ci/m1-wasm-release-evidence/summary.json\n')
                    path.chmod(0o755)
                env = dict(os.environ, PATH=str(binary) + ':/usr/bin:/bin',
                           MODULE_SET='m1', RUNNER_LABEL='linux-x86_64',
                           COLLECTOR_SOCKET_GID='456', HOME=str(root),
                           RUST_TOOLCHAIN='1.96.0', OASIS7_WASM_TOOLCHAIN='nightly-2025-12-11',
                           OASIS7_WASM_TARGET='wasm32-unknown-unknown',
                           GITHUB_OUTPUT=str(root / 'outputs'), TRACE=str(root / 'trace'),
                           FAIL_PHASE=failure, EXTERNAL_WASM_SUMMARY_BUNDLE_URL='',
                           EXTERNAL_WASM_SUMMARY_RUNNER_LABEL='darwin-arm64')
                result = subprocess.run(['bash', str(SCRIPT)], cwd=root, env=env, capture_output=True)
                self.assertEqual(result.returncode, 29 if failure else 0, result.stderr)
                expected = ['collect', 'stage', 'verify']
                if failure:
                    expected = expected[:expected.index(failure) + 1]
                self.assertEqual((root / 'trace').read_text().splitlines(), expected)
                self.assertEqual(bool((root / 'outputs').read_text()), failure != 'collect')


if __name__ == '__main__':
    unittest.main()
