#!/usr/bin/env python3
"""Exercise the live workflow validators for empty v3 workspace plans."""
import re
import textwrap
import unittest
from pathlib import Path

WORKFLOW = Path(__file__).resolve().parents[2] / '.github/workflows/rust.yml'

class EmptyWorkspaceCapabilityTests(unittest.TestCase):
    def validate(self, plan):
        blocks = re.findall(r"          capability = 'workspace_support_direct_gate_version'\n(.*?)          capability = 'custody_policy_tests_version'", WORKFLOW.read_text(), re.S)
        self.assertEqual(len(blocks), 2)
        for block in blocks:
            code = "capability = 'workspace_support_direct_gate_version'\n" + textwrap.dedent(block)
            exec(compile(code, str(WORKFLOW), 'exec'), {'plan': plan})

    def test_empty_v3_and_selected_workspace_plans(self):
        for profile in ('pr-fast', 'main-fast', 'periodic-full', 'candidate-full'):
            self.validate(dict(workspace_support_direct_gate_version=3, fast_plan_version=1,
                               execution_profile=profile, groups=['baseline', 'viewer_js_required']))
        self.validate(dict(workspace_support_direct_gate_version=3, fast_plan_version=1,
                           execution_profile='pr-fast', groups=['workspace_support'],
                           workspace_support_partition_version=1, workspace_support_partitions=['other']))

    def test_malformed_or_selected_plans_remain_rejected(self):
        base = dict(workspace_support_direct_gate_version=3, fast_plan_version=1,
                    execution_profile='pr-fast', groups=['baseline'])
        for change in ({'groups': ['workspace_support']},
                       {'workspace_support_direct_gate_version': 1},
                       {'workspace_support_direct_gate_version': True},
                       {'workspace_support_partition_version': 1},
                       {'workspace_support_partitions': []},
                       {'custody_execution_version': 1},
                       {'fast_plan_version': True}, {'execution_profile': 'unknown'}):
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.validate(base | change)

if __name__ == '__main__':
    unittest.main()
