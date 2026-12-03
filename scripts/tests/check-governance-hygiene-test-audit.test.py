#!/usr/bin/env python3
"""Unit tests for scripts/check-governance-hygiene-test-audit.py (#8194)."""

from __future__ import annotations

import importlib.util
import io
import json
import sys
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path


def _load_module():
    script = Path(__file__).resolve().parents[1] / "check-governance-hygiene-test-audit.py"
    spec = importlib.util.spec_from_file_location("check_governance_hygiene_test_audit", script)
    assert spec and spec.loader
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


test_audit = _load_module()


class TestValueCluesAndMutationPilotTests(unittest.TestCase):
    def test_detects_true_zero_assertion_and_protects_result_should_panic_proptest_and_wire_compat(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            demo_tests = root / "crates/demo_logic/src"
            proto_tests = root / "crates/oasis7_proto/src"
            prop_tests = root / "crates/demo_logic/tests"
            demo_tests.mkdir(parents=True)
            proto_tests.mkdir(parents=True)
            prop_tests.mkdir(parents=True)

            (demo_tests / "lib.rs").write_text(
                "#[cfg(test)]\nmod tests {\n"
                "    #[test]\n"
                "    fn empty_smoke_runs_without_assertions() {\n"
                "        let x = 1 + 1;\n"
                "        let _ = x;\n"
                "    }\n\n"
                "    #[test]\n"
                "    fn result_returning_test_is_valid() -> Result<(), String> {\n"
                "        Ok(())\n"
                "    }\n\n"
                "    #[test]\n"
                "    #[should_panic(expected = \"boom\")]\n"
                "    fn panic_contract_test_is_valid() {\n"
                "        todo!(\"boom\");\n"
                "    }\n\n"
                "    #[test]\n"
                "    fn helper_verifier_test_is_valid() {\n"
                "        assert_valid_transition();\n"
                "    }\n\n"
                "    #[test]\n"
                "    fn cbor_wire_roundtrip_compat() {\n"
                "        let _ = 42;\n"
                "    }\n\n"
                "    #[test]\n"
                "    fn self_playtest_bypasses_client() {\n"
                "        let _w = World::new();\n"
                "        assert_eq!(1, 1);\n"
                "    }\n"
                "}\n",
                encoding="utf-8",
            )
            # Wire-compatibility crate (`oasis7_proto`) must never be flagged
            (proto_tests / "viewer.rs").write_text(
                "#[test]\nfn decode_legacy_frame() {\n    let _x = 1;\n}\n",
                encoding="utf-8",
            )
            # `proptest!` file must never be flagged
            (prop_tests / "props.rs").write_text(
                "proptest! {\n    #[test]\n    fn prop_conserves_supply(x in 0u64..100) {\n        prop_assert!(x < 100);\n    }\n}\n",
                encoding="utf-8",
            )

            res = test_audit.scan_test_value_clues(root)
            zero_names = [c["test_name"] for c in res["zero_assertion_candidates"]]
            self.assertEqual(zero_names, ["empty_smoke_runs_without_assertions"])
            fake_play = [c["test_name"] for c in res["fake_self_playtest_candidates"]]
            self.assertEqual(fake_play, ["self_playtest_bypasses_client"])
            self.assertGreaterEqual(res["protected_wire_compatibility_tests"], 2)

    def test_controlled_mutation_pilot_records_all_five_states_and_restores_worktree(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            target = root / "subject.py"
            original = (
                "MODE = 'baseline'\n"
                "LIMIT = 16\n"
                "SIDE_EFFECT = True\n"
                "EQUIV_GUARD = True\n"
            )
            target.write_text(original, encoding="utf-8")

            fast_runner = root / "run_fast.py"
            fast_runner.write_text(
                "import pathlib, sys, time\n"
                "txt = pathlib.Path('subject.py').read_text(encoding='utf-8')\n"
                "if 'SYNTAX_BROKEN' in txt:\n"
                "    sys.stderr.write('error[E0001]: could not compile subject\\n')\n"
                "    sys.exit(101)\n"
                "if 'HANG_FOREVER' in txt:\n"
                "    time.sleep(5)\n"
                "if 'LIMIT = 32' in txt:\n"
                "    sys.exit(1)\n"
                "sys.exit(0)\n",
                encoding="utf-8",
            )
            ablation_runner = root / "run_ablation.py"
            ablation_runner.write_text(
                "import pathlib, sys\n"
                "txt = pathlib.Path('subject.py').read_text(encoding='utf-8')\n"
                "if 'LIMIT = 32' in txt or 'CAUGHT_ONLY_BY_ABLATION' in txt:\n"
                "    sys.exit(1)\n"
                "sys.exit(0)\n",
                encoding="utf-8",
            )

            spec = {
                "target_file": "subject.py",
                "fast_command": [sys.executable, "run_fast.py"],
                "ablation_command": [sys.executable, "run_ablation.py"],
                "timeout_seconds": 0.4,
                "mutants": [
                    {
                        "id": "m_killed_fast",
                        "category": "boundary",
                        "target": "LIMIT = 16",
                        "replacement": "LIMIT = 32",
                    },
                    {
                        "id": "m_killed_ablation_only",
                        "category": "side_effect",
                        "target": "MODE = 'baseline'",
                        "replacement": "MODE = 'CAUGHT_ONLY_BY_ABLATION'",
                    },
                    {
                        "id": "m_survived",
                        "category": "side_effect",
                        "target": "SIDE_EFFECT = True",
                        "replacement": "SIDE_EFFECT = False",
                    },
                    {
                        "id": "m_equiv",
                        "category": "equivalent_candidate",
                        "target": "EQUIV_GUARD = True",
                        "replacement": "EQUIV_GUARD = 1",
                        "suspected_equivalent_reason": "Downstream truthiness invariant identical.",
                    },
                    {
                        "id": "m_unviable",
                        "category": "compile",
                        "target": "MODE = 'baseline'",
                        "replacement": "MODE = 'SYNTAX_BROKEN'",
                    },
                    {
                        "id": "m_timeout",
                        "category": "loop",
                        "target": "MODE = 'baseline'",
                        "replacement": "MODE = 'HANG_FOREVER'",
                    },
                ],
            }

            pilot = test_audit.run_controlled_mutation_pilot(root, spec)
            self.assertTrue(pilot["worktree_restored"])
            self.assertEqual(target.read_text(encoding="utf-8"), original)
            self.assertEqual(
                pilot["summary_counts"],
                {
                    "killed": 2,
                    "survived": 1,
                    "equivalent_suspected": 1,
                    "unviable": 1,
                    "timeout": 1,
                },
            )
            self.assertEqual(
                pilot["ablation_comparison"]["unique_marginal_kills_by_ablation_suite"],
                ["m_killed_ablation_only"],
            )

    def test_optional_cargo_mutants_skips_when_missing_and_invalid_inputs_return_2(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            cm = test_audit.run_optional_cargo_mutants(root, which_fn=lambda _n: None)
            self.assertEqual(cm["status"], "skipped")

            err = io.StringIO()
            with redirect_stderr(err):
                rc_bad_root = test_audit.main(["--repo-root", str(root / "missing")])
            self.assertEqual(rc_bad_root, 2)

            with redirect_stderr(err):
                rc_bad_diff = test_audit.main(["--repo-root", str(root), "--base", "deadbeef"])
            self.assertEqual(rc_bad_diff, 2)

            out = io.StringIO()
            with redirect_stdout(out):
                rc_ok = test_audit.main(["--repo-root", str(root), "--with-cargo-mutants", "--format", "json"])
            self.assertEqual(rc_ok, 0)
            parsed = json.loads(out.getvalue())
            self.assertEqual(parsed["cargo_mutants"]["status"], "skipped")


if __name__ == "__main__":
    unittest.main()
