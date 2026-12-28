import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[3]
GUARD_PATH = ROOT / "scripts/governance/local-command-guard.py"
HOOKS_JSON = ROOT / ".agents/hooks.json"

spec = importlib.util.spec_from_file_location("local_command_guard", GUARD_PATH)
guard = importlib.util.module_from_spec(spec)
with patch.dict(sys.modules, {spec.name: guard}):
    spec.loader.exec_module(guard)


class LocalCommandGuardTests(unittest.TestCase):
    def setUp(self):
        self.clean_env = {"PATH": os.environ.get("PATH", "/usr/bin:/bin")}

    def classify(self, cmd, *, is_daemon=False, env=None):
        return guard.classify_command_line(
            cmd,
            is_daemon=is_daemon,
            env=self.clean_env if env is None else env,
        )

    def test_hooks_json_and_cli_hook_roundtrip(self):
        config = json.loads(HOOKS_JSON.read_text(encoding="utf-8"))
        entry = config["local-heavy-command-guard"]["PreToolUse"][0]
        self.assertEqual(entry["matcher"], "run_command")
        hook_cmd = entry["hooks"][0]["command"]

        # Execute from .agents/ exactly as Antigravity runs hooks.json commands.
        deny_input = json.dumps({
            "toolCall": {"name": "run_command", "args": {"CommandLine": "gh run watch 12345"}},
        })
        proc = subprocess.run(
            ["sh", "-c", hook_cmd],
            cwd=ROOT / ".agents",
            env=self.clean_env,
            input=deny_input,
            capture_output=True,
            text=True,
            check=True,
        )
        out = json.loads(proc.stdout)
        self.assertEqual(out["decision"], "deny")
        self.assertIn("wait-pr-ci.py", out["reason"])

        wrap_input = json.dumps({
            "toolCall": {"name": "run_command", "args": {"CommandLine": "cargo test -p oasis7_proto smoke"}},
        })
        proc_wrap = subprocess.run(
            ["sh", "-c", hook_cmd],
            cwd=ROOT / ".agents",
            env=self.clean_env,
            input=wrap_input,
            capture_output=True,
            text=True,
            check=True,
        )
        out_wrap = json.loads(proc_wrap.stdout)
        self.assertEqual(out_wrap["decision"], "allow")
        self.assertIn("--shell-timeout 120 --", out_wrap["overwrite"]["CommandLine"])

    def test_denies_known_heavy_and_watch_commands(self):
        denied_cases = [
            ("gh run watch 999", "wait-pr-ci.py"),
            ("gh pr checks 42 --watch", "wait-pr-ci.py"),
            ("./scripts/ci-tests.sh required", "ci-tests.sh"),
            ("bash scripts/ci-tests.sh commit", "ci-tests.sh"),
            ("python3 scripts/check-local.py --profile affected", "affected"),
            ("python3 scripts/check-local.py --profile formal --tier required", "formal"),
            ("npm --prefix crates/oasis7_viewer run test:ui", "test:ui"),
            ("npm --prefix crates/oasis7_viewer run test:ui -- --run", "test:ui"),
            ("cargo test --workspace", "Cargo"),
            ("cargo clippy -p oasis7_world_state --all-targets -- -D warnings", "Cargo"),
            ("cargo test --offline -p oasis7_world_state --features test_tier_full --lib", "Cargo"),
            ("cargo check -p a -p b -p c", "Cargo"),
            ("python3 scripts/tests/ci-workflow.test.py", "ci-workflow.test.py"),
            (
                "python3 scripts/tests/ci-workflow-core-part1.test.py && "
                "python3 scripts/tests/ci-workflow-core-part2.test.py && "
                "python3 scripts/tests/ci-workflow-core-part3.test.py",
                "Chaining 3 CI contract test suites",
            ),
            ("python3 scripts/tests/ci-workflow-core-part{1..4}.test.py", "Wildcard/brace"),
        ]
        for cmd, expected_hint in denied_cases:
            with self.subTest(cmd=cmd):
                verdict = self.classify(cmd)
                self.assertEqual(verdict["action"], "deny", f"expected deny for {cmd!r}, got {verdict}")
                self.assertIn(expected_hint, str(verdict.get("reason", "")))

    def test_allows_safe_git_heredoc_search_and_waiter_without_false_positives(self):
        safe_cases = [
            'git commit -m "ban gh run watch, ci-tests.sh, and cargo test --workspace"',
            "cat <<'EOF' > /tmp/pr-body.md\ngh run watch 123\n./scripts/ci-tests.sh required\ncargo clippy --all-targets\nEOF",
            'rg -n "gh run watch|ci-tests.sh|test:ui" scripts/ doc/',
            "python3 scripts/governance/wait-pr-ci.py --pr 10415 --head-sha " + "a" * 40 + " --json",
            "python3 scripts/check-local.py --profile affected --dry-run --format json",
            "./scripts/new-task-worktree.sh engineering demo --base origin/main --json",
            "gh pr checks 10415 --required",
            "./scripts/check-pr-boundaries.sh --slice Chore --allowed-crates none --help",
        ]
        for cmd in safe_cases:
            with self.subTest(cmd=cmd):
                verdict = self.classify(cmd)
                self.assertEqual(verdict["action"], "allow", f"unexpected block/wrap on {cmd!r}: {verdict}")

        # Daemon processes and CI / explicit user override bypass 120s wrapping.
        self.assertEqual(self.classify("./scripts/cargo-dev.sh run -p demo", is_daemon=True)["action"], "allow")
        self.assertEqual(
            self.classify("cargo test --workspace", env=dict(self.clean_env, GITHUB_ACTIONS="true"))["action"],
            "allow",
        )
        self.assertEqual(
            self.classify("OASIS7_ALLOW_HEAVY_LOCAL=1 cargo test --workspace")["action"],
            "allow",
        )

    def test_wraps_targeted_builds_and_tests_with_expected_budgets(self):
        cases_120 = [
            "./scripts/cargo-dev.sh test -p oasis7_proto smoke_filter",
            "cargo check -p pixel_world_bridge",
            "npm --prefix crates/oasis7_viewer run test:ui -- --run crates/oasis7_viewer/software_safe_src/foo.test.jsx",
            "npm --prefix crates/oasis7_viewer run test:frontend-structure",
            "python3 scripts/tests/ci-workflow-core-part13.test.py WorkflowCorePart13.test_current_merge_classification",
            "python3 scripts/governance/tests/wait-pr-ci.test.py",
            "./scripts/worktree-harness.sh up",
        ]
        for cmd in cases_120:
            with self.subTest(cmd=cmd):
                verdict = self.classify(cmd)
                self.assertEqual(verdict, {"action": "wrap", "timeout": 120})
                # Wrapped command must be idempotent on re-classification.
                wrapped = guard.build_wrapped_command(cmd, 120)
                self.assertEqual(self.classify(wrapped)["action"], "allow")

        for baseline_cmd in (
            "python3 scripts/check-local.py --profile quick",
            "./scripts/doc-governance-check.sh",
            "git status -sb && python3 scripts/check-local.py --profile quick",
        ):
            self.assertEqual(self.classify(baseline_cmd), {"action": "wrap", "timeout": 600})
            wrapped_baseline = guard.build_wrapped_command(baseline_cmd, 600)
            self.assertEqual(self.classify(wrapped_baseline)["action"], "allow")

    def test_blocks_guard_mention_and_mixed_budget_compound_bypasses(self):
        bypass_cases = [
            # Mentioning local-command-guard.py in search/comments/tests must not bypass guard.
            ("rg -n local-command-guard.py scripts/; cargo test --workspace", "Cargo"),
            ("echo local-command-guard.py && gh run watch 123", "wait-pr-ci.py"),
            # Forged wrapper inflating 120s budget or wrapping denied command must be rejected.
            (
                "python3 scripts/governance/local-command-guard.py --shell-timeout 600 -- 'cargo check -p pixel_world_bridge'",
                "exceeds allowed non-CI budget",
            ),
            (
                "python3 scripts/governance/local-command-guard.py --shell-timeout 120 -- 'cargo test --workspace'",
                "Cargo",
            ),
            # Quoted OASIS7_ALLOW_HEAVY_LOCAL=1 or prior-segment inline env must not unlock later segments.
            ("rg '; OASIS7_ALLOW_HEAVY_LOCAL=1' scripts/; cargo test --workspace", "Cargo"),
            ("OASIS7_ALLOW_HEAVY_LOCAL=1 true && cargo test --workspace", "Cargo"),
            # Mixing 120s build/test with 600s quick baseline or unbounded wait-pr-ci.py must be rejected.
            (
                "cargo check -p oasis7_proto && python3 scripts/check-local.py --profile quick",
                "Do not mix 120s-budgeted",
            ),
            (
                "cargo check -p oasis7_proto && python3 scripts/governance/wait-pr-ci.py --pr 11207 --head-sha " + "a" * 40 + " --json",
                "Do not chain `wait-pr-ci.py`",
            ),
        ]
        for cmd, expected_hint in bypass_cases:
            with self.subTest(cmd=cmd):
                verdict = self.classify(cmd)
                self.assertEqual(verdict["action"], "deny", f"expected deny for {cmd!r}, got {verdict}")
                self.assertIn(expected_hint, str(verdict.get("reason", "")))

        # Running local-command-guard.test.py itself still gets the 120s test watchdog.
        self.assertEqual(
            self.classify("python3 scripts/governance/tests/local-command-guard.test.py -v"),
            {"action": "wrap", "timeout": 120},
        )

    def test_watchdog_aborts_process_group_and_emits_hint_outside_ci(self):
        pid_file = ROOT / "target_guard_test_child.pid"
        # Keep temporary pid file in system temp dir, never inside repo worktree.
        import tempfile
        with tempfile.TemporaryDirectory() as tmp:
            marker = Path(tmp) / "child.pid"
            slow_cmd = f"sleep 30 & echo $! > {marker}; wait"
            proc = subprocess.run(
                [sys.executable, str(GUARD_PATH), "--shell-timeout", "0.3", "--", slow_cmd],
                env=self.clean_env,
                capture_output=True,
                text=True,
            )
            self.assertEqual(proc.returncode, 124)
            self.assertIn("[LOCAL-GUARD] Aborted after 0.3s outside GitHub CI", proc.stderr)
            self.assertIn("delegate verification to PR CI", proc.stderr)
            self.assertTrue(marker.exists())
            child_pid = int(marker.read_text().strip())
            # Verify descendant process was killed with the process group.
            stat_path = Path(f"/proc/{child_pid}/stat")
            self.assertTrue(
                not stat_path.exists() or stat_path.read_text().rsplit(")", 1)[1].split()[0] == "Z"
            )

            # Fast command preserves exact exit status (e.g. 47) and output.
            fast = subprocess.run(
                [sys.executable, str(GUARD_PATH), "--shell-timeout", "10", "--", "printf hello && exit 47"],
                env=self.clean_env,
                capture_output=True,
                text=True,
            )
            self.assertEqual(fast.returncode, 47)
            self.assertEqual(fast.stdout, "hello")
            self.assertEqual(fast.stderr, "")


if __name__ == "__main__":
    unittest.main()
