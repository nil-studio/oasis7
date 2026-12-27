#!/usr/bin/env python3
"""Enforce non-CI 2-minute local build/test timeout and PreToolUse heavy-command guard."""
from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import re
import shlex
import signal
import subprocess
import sys
import time

DEFAULT_TIMEOUT_SECS = 120
QUICK_BASELINE_TIMEOUT_SECS = 600
KILL_GRACE_SECS = 5.0

HEREDOC_START_RE = re.compile(r"""<<-?\s*(?:'([^']+)'|"([^"]+)"|\\?([A-Za-z0-9_]+))""")
ENV_ASSIGN_RE = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*=.*")
SAFE_DATA_PROGS = frozenset({
    "cat", "chmod", "cp", "cut", "date", "diff", "dirname", "du", "echo", "expr",
    "false", "file", "find", "gcalendar", "gdocs", "gdrive", "git", "grep",
    "gsheets", "gslides", "head", "jq", "ln", "ls", "mkdir", "mktemp", "mv",
    "printf", "pwd", "readlink", "realpath", "rg", "rm", "rmdir", "sed", "sleep",
    "sort", "stat", "tail", "tee", "test", "touch", "tr", "true", "uname", "uniq",
    "wc", "which", "xargs", "[",
})
CARGO_BUILD_SUBCMDS = frozenset({"build", "b", "bench", "check", "c", "clippy", "doc", "test", "t"})
CARGO_VALUE_OPTS = frozenset({
    "-p", "--package", "-F", "--features", "-j", "--jobs", "-Z", "--profile",
    "--target", "--target-dir", "--manifest-path", "--color", "--config", "-C",
    "--bin", "--example", "--test", "--bench",
})
HEAVY_CI_SINGLE_SUITES = frozenset({
    "ci-workflow.test.py",
    "ci-formal-process.test.py",
    "ci-formal-process-ordinary-and-harnesses.test.py",
})


def is_ci_or_unlocked(env: dict[str, str] | None = None) -> bool:
    source = os.environ if env is None else env
    if source.get("GITHUB_ACTIONS") == "true" or source.get("CI") in ("1", "true"):
        return True
    if source.get("OASIS7_ALLOW_HEAVY_LOCAL") == "1":
        return True
    return False


def segment_has_inline_allow(tokens: list[str]) -> bool:
    idx = 0
    n = len(tokens)
    while idx < n:
        tok = tokens[idx]
        if tok == "OASIS7_ALLOW_HEAVY_LOCAL=1":
            return True
        if ENV_ASSIGN_RE.match(tok):
            idx += 1
            continue
        if os.path.basename(tok) == "env":
            idx += 1
            while idx < n:
                t = tokens[idx]
                if t == "OASIS7_ALLOW_HEAVY_LOCAL=1":
                    return True
                if t in ("-u", "--unset", "-C", "--chdir") and idx + 1 < n:
                    idx += 2
                elif t.startswith("-") or ENV_ASSIGN_RE.match(t):
                    idx += 1
                else:
                    break
            continue
        break
    return False


def strip_heredocs(script: str) -> str:
    lines = script.splitlines()
    out: list[str] = []
    pending_end: str | None = None
    strip_tabs = False
    for line in lines:
        if pending_end is not None:
            candidate = line.lstrip("\t") if strip_tabs else line
            if candidate.strip() == pending_end:
                pending_end = None
            continue
        out.append(line)
        # Ignore heredoc markers inside comments.
        code_part = line.split("#", 1)[0]
        match = HEREDOC_START_RE.search(code_part)
        if match:
            pending_end = match.group(1) or match.group(2) or match.group(3)
            strip_tabs = match.group(0).startswith("<<-")
    return "\n".join(out)


def split_shell_segments(script: str) -> list[list[str]]:
    cleaned = strip_heredocs(script)
    segments: list[list[str]] = []
    current_segment: list[str] = []
    buf: list[str] = []
    in_token = False
    quote: str | None = None
    i = 0
    n = len(cleaned)

    def flush_token() -> None:
        nonlocal in_token
        if in_token:
            current_segment.append("".join(buf))
            buf.clear()
            in_token = False

    def flush_segment() -> None:
        flush_token()
        if current_segment:
            segments.append(list(current_segment))
            current_segment.clear()

    while i < n:
        ch = cleaned[i]
        if quote == "'":
            if ch == "'":
                quote = None
            else:
                buf.append(ch)
            i += 1
            continue
        if quote == '"':
            if ch == "\\" and i + 1 < n and cleaned[i + 1] in ('"', "\\", "$", "`"):
                buf.append(cleaned[i + 1])
                i += 2
                continue
            if ch == '"':
                quote = None
            else:
                buf.append(ch)
            i += 1
            continue

        if ch == "\\" and i + 1 < n:
            if cleaned[i + 1] == "\n":
                i += 2
                continue
            in_token = True
            buf.append(cleaned[i + 1])
            i += 2
            continue
        if ch in ("'", '"'):
            in_token = True
            quote = ch
            i += 1
            continue
        if ch == "#" and not in_token:
            while i < n and cleaned[i] != "\n":
                i += 1
            continue
        if ch in (" ", "\t", "\r"):
            flush_token()
            i += 1
            continue
        if ch in ("\n", ";", "(", ")"):
            flush_segment()
            i += 1
            continue
        if ch in ("&", "|"):
            flush_segment()
            if i + 1 < n and cleaned[i + 1] == ch:
                i += 2
            else:
                i += 1
            continue

        in_token = True
        buf.append(ch)
        i += 1

    flush_segment()
    return segments


def unwrap_command_tokens(tokens: list[str]) -> list[str]:
    idx = 0
    n = len(tokens)
    while idx < n:
        tok = tokens[idx]
        if re.match(r"^[A-Za-z_][A-Za-z0-9_]*=.*", tok):
            idx += 1
            continue
        base = os.path.basename(tok)
        if base == "env":
            idx += 1
            while idx < n:
                t = tokens[idx]
                if t in ("-u", "--unset", "-C", "--chdir") and idx + 1 < n:
                    idx += 2
                elif t.startswith("-") or re.match(r"^[A-Za-z_][A-Za-z0-9_]*=.*", t):
                    idx += 1
                else:
                    break
            continue
        if base in ("command", "time", "nohup"):
            idx += 1
            while idx < n and tokens[idx].startswith("-"):
                idx += 1
            continue
        if base == "nice":
            idx += 1
            if idx < n and tokens[idx] in ("-n", "--adjustment") and idx + 1 < n:
                idx += 2
            elif idx < n and tokens[idx].startswith("-"):
                idx += 1
            continue
        if base == "timeout":
            idx += 1
            while idx < n and tokens[idx].startswith("-"):
                if tokens[idx] in ("-k", "--kill-after", "-s", "--signal") and idx + 1 < n:
                    idx += 2
                else:
                    idx += 1
            if idx < n:
                idx += 1  # duration
            continue
        break
    return tokens[idx:]


def parse_cargo_invocation(args: list[str]) -> tuple[str | None, list[str]]:
    pre_dd: list[str] = []
    for tok in args:
        if tok == "--":
            break
        pre_dd.append(tok)
    subcmd: str | None = None
    skip_next = False
    for tok in pre_dd:
        if skip_next:
            skip_next = False
            continue
        if tok.startswith("+"):
            continue
        if tok in CARGO_VALUE_OPTS:
            skip_next = True
            continue
        if tok.startswith("-"):
            if len(tok) > 2 and tok[:2] in ("-p", "-F", "-j", "-Z", "-C"):
                continue
            continue
        subcmd = tok
        break
    return subcmd, pre_dd


def option_value(tokens: list[str], flag: str) -> str | None:
    for i, tok in enumerate(tokens):
        if tok == flag and i + 1 < len(tokens):
            return tokens[i + 1]
        if tok.startswith(flag + "="):
            return tok.split("=", 1)[1]
    return None


def extract_shell_c_payload(prog: str, rest: list[str]) -> str | None:
    if prog not in ("bash", "sh"):
        return None
    idx = 0
    while idx < len(rest):
        tok = rest[idx]
        if tok == "--":
            break
        if tok in ("-o", "+o") and idx + 1 < len(rest):
            idx += 2
            continue
        if tok.startswith("-") and not tok.startswith("--") and "c" in tok[1:]:
            return rest[idx + 1] if idx + 1 < len(rest) else None
        if tok.startswith("-") or tok.startswith("+"):
            idx += 1
            continue
        break
    return None


def resolve_script_invocation(prog: str, tokens: list[str], rest: list[str]) -> tuple[str, str, list[str]]:
    script_token = tokens[0]
    script_args = rest
    if prog in ("bash", "sh") or prog.startswith("python"):
        script_token = ""
        for idx, tok in enumerate(rest):
            if tok in ("-c", "-m", "-"):
                script_token = tok
                script_args = rest[idx + 1 :]
                break
            if tok.startswith("-"):
                continue
            script_token = tok
            script_args = rest[idx + 1 :]
            break
    script_base = os.path.basename(script_token) if script_token not in ("", "-c", "-m", "-") else ""
    return script_token, script_base, script_args


def classify_standalone_guard_invocation(
    segments: list[list[str]],
    *,
    is_daemon: bool,
    env: dict[str, str] | None,
) -> dict[str, object] | None:
    if len(segments) != 1:
        return None
    tokens = unwrap_command_tokens(segments[0])
    if not tokens:
        return None
    prog = os.path.basename(tokens[0])
    _, script_base, script_args = resolve_script_invocation(prog, tokens, tokens[1:])
    if script_base != "local-command-guard.py":
        return None
    if not script_args:
        return {"action": "allow"}
    mode = script_args[0]
    if mode in ("--antigravity-hook", "-h", "--help"):
        return {"action": "allow"}
    if mode in ("--shell-timeout", "--exec-timeout") and len(script_args) >= 2:
        try:
            outer_timeout = float(script_args[1])
        except ValueError:
            return {
                "action": "deny",
                "reason": "[LOCAL-GUARD] Invalid timeout passed to `local-command-guard.py`.",
            }
        remainder = script_args[2:]
        if remainder and remainder[0] == "--":
            remainder = remainder[1:]
        inner_cmd = (
            remainder[0]
            if mode == "--shell-timeout" and len(remainder) == 1
            else " ".join(shlex.quote(part) for part in remainder)
        )
        inner_verdict = classify_command_line(inner_cmd, is_daemon=is_daemon, env=env)
        if inner_verdict["action"] == "deny":
            return inner_verdict
        budget = float(inner_verdict.get("timeout", QUICK_BASELINE_TIMEOUT_SECS))
        if outer_timeout <= 0 or outer_timeout > budget:
            return {
                "action": "deny",
                "reason": (
                    f"[LOCAL-GUARD] `local-command-guard.py` timeout ({outer_timeout:g}s) exceeds "
                    f"allowed non-CI budget ({budget:g}s)."
                ),
            }
        return {"action": "allow"}
    return {
        "action": "deny",
        "reason": "[LOCAL-GUARD] Unrecognized `local-command-guard.py` invocation outside GitHub CI.",
    }


def classify_command_line(
    command_line: str,
    *,
    is_daemon: bool = False,
    env: dict[str, str] | None = None,
) -> dict[str, object]:
    """Return {'action': 'allow'|'deny'|'wrap', 'reason'?: str, 'timeout'?: int}."""
    if not command_line or not command_line.strip():
        return {"action": "allow"}
    if is_ci_or_unlocked(env=env):
        return {"action": "allow"}

    segments = split_shell_segments(command_line)
    if not segments:
        return {"action": "allow"}

    standalone_guard = classify_standalone_guard_invocation(segments, is_daemon=is_daemon, env=env)
    if standalone_guard is not None:
        return standalone_guard

    ci_test_files: list[str] = []
    needs_120s_wrap = False
    needs_quick_baseline_wrap = False
    has_wait_pr_ci = False
    exported_allow_heavy = False

    for raw_seg in segments:
        if raw_seg[0] == "export" and "OASIS7_ALLOW_HEAVY_LOCAL=1" in raw_seg[1:]:
            exported_allow_heavy = True
            continue
        if exported_allow_heavy or segment_has_inline_allow(raw_seg):
            continue

        tokens = unwrap_command_tokens(raw_seg)
        if not tokens:
            continue
        prog = os.path.basename(tokens[0])
        rest = tokens[1:]

        shell_c_payload = extract_shell_c_payload(prog, rest)
        if shell_c_payload is not None:
            nested = classify_command_line(shell_c_payload, is_daemon=is_daemon, env=env)
            if nested["action"] == "deny":
                return nested
            if nested.get("timeout") == QUICK_BASELINE_TIMEOUT_SECS:
                needs_quick_baseline_wrap = True
            elif nested["action"] == "wrap":
                needs_120s_wrap = True
            continue

        if prog in SAFE_DATA_PROGS:
            continue

        if prog == "gh":
            if len(rest) >= 2 and rest[0] == "run" and rest[1] == "watch":
                return {
                    "action": "deny",
                    "reason": (
                        "[LOCAL-GUARD] `gh run watch` is prohibited because TUI redraws flood context. "
                        "Run `python3 scripts/governance/wait-pr-ci.py --pr <PR> --head-sha <SHA> --json` once instead."
                    ),
                }
            if len(rest) >= 2 and rest[0] == "pr" and rest[1] == "checks" and "--watch" in rest[2:]:
                return {
                    "action": "deny",
                    "reason": (
                        "[LOCAL-GUARD] `gh pr checks --watch` is prohibited. "
                        "Run `python3 scripts/governance/wait-pr-ci.py --pr <PR> --head-sha <SHA> --json` once instead."
                    ),
                }
            continue

        # Locate target script if invoked via bash/sh/python/python3.
        script_token, script_base, script_args = resolve_script_invocation(prog, tokens, rest)

        if script_base == "local-command-guard.py":
            return {
                "action": "deny",
                "reason": (
                    "[LOCAL-GUARD] `local-command-guard.py` cannot be chained with other commands outside GitHub CI."
                ),
            }

        if script_base == "wait-pr-ci.py":
            has_wait_pr_ci = True
            continue

        if script_base == "ci-tests.sh":
            if "-h" not in script_args and "--help" not in script_args:
                return {
                    "action": "deny",
                    "reason": (
                        "[LOCAL-GUARD] Direct `scripts/ci-tests.sh` execution is blocked outside GitHub CI. "
                        "Use `python3 scripts/check-local.py --profile quick` or `--profile affected --dry-run --format json`, "
                        "and delegate full required/full suites to PR CI."
                    ),
                }
            continue

        if script_base == "check-local.py":
            if "-h" in script_args or "--help" in script_args or "--dry-run" in script_args:
                continue
            prof = option_value(script_args, "--profile")
            if prof in ("affected", "formal"):
                return {
                    "action": "deny",
                    "reason": (
                        f"[LOCAL-GUARD] Live `check-local.py --profile {prof}` (without `--dry-run`) is blocked outside GitHub CI. "
                        "Run `python3 scripts/check-local.py --profile affected --dry-run --format json` to inspect scope "
                        "and delegate heavy suite execution to PR CI."
                    ),
                }
            if prof == "quick":
                needs_quick_baseline_wrap = True
            continue

        if script_base == "doc-governance-check.sh":
            needs_quick_baseline_wrap = True
            continue

        # Cargo and cargo-dev.sh
        if prog == "cargo" or script_base == "cargo-dev.sh":
            c_args = rest if prog == "cargo" else script_args
            if "-h" in c_args or "--help" in c_args or "-V" in c_args or "--version" in c_args:
                continue
            subcmd, pre_dd = parse_cargo_invocation(c_args)
            if subcmd in CARGO_BUILD_SUBCMDS:
                pkg_count = sum(
                    1 for t in pre_dd
                    if t in ("-p", "--package") or t.startswith("--package=") or (t.startswith("-p") and len(t) > 2)
                )
                if (
                    "--workspace" in pre_dd
                    or "--all" in pre_dd
                    or "--all-targets" in pre_dd
                    or any("test_tier_full" in t for t in pre_dd)
                    or pkg_count >= 3
                ):
                    return {
                        "action": "deny",
                        "reason": (
                            "[LOCAL-GUARD] Heavy multi-package / `--workspace` / `--all-targets` / `test_tier_full` Cargo runs "
                            "are blocked outside GitHub CI (>2min budget). Run `./scripts/cargo-dev.sh` on at most 1-2 targeted "
                            "packages/filters within 120s, or push and delegate compilation/testing to PR CI."
                        ),
                    }
                needs_120s_wrap = True
            continue

        if prog == "rustc" and not any(flag in rest for flag in ("-V", "--version", "-vV", "--print")):
            needs_120s_wrap = True
            continue

        # npm / pnpm / yarn / npx
        if prog in ("npm", "pnpm", "yarn", "npx"):
            if "test:ui" in rest:
                idx = rest.index("test:ui")
                tail = [t for t in rest[idx + 1 :] if t != "--" and not t.startswith("-")]
                if not any((".test." in t or ".spec." in t or "/" in t) for t in tail) and not any(
                    t in ("-t", "--testNamePattern") or t.startswith("--testNamePattern=") for t in rest[idx + 1 :]
                ):
                    return {
                        "action": "deny",
                        "reason": (
                            "[LOCAL-GUARD] Unfiltered `test:ui` runs 2,000+ Viewer UI tests locally. "
                            "Pass the specific affected test file (`npm --prefix crates/oasis7_viewer run test:ui -- --run <path/to/file.test.jsx>`) "
                            "and let PR CI run full `viewer-js-required`."
                        ),
                    }
                needs_120s_wrap = True
                continue
            if any(
                t in ("test", "vitest", "build", "build:viewer")
                or t.startswith("test:")
                or t.startswith("build:")
                for t in rest
            ):
                needs_120s_wrap = True
            continue

        # Python / shell test suites and local verification scripts
        if prog == "pytest" or (prog.startswith("python") and script_token == "-m" and script_args[:1] in (["pytest"], ["unittest"])):
            needs_120s_wrap = True
            continue

        if script_base:
            if any(ch in script_base for ch in ("*", "?", "{")) and "test" in script_base:
                return {
                    "action": "deny",
                    "reason": (
                        "[LOCAL-GUARD] Wildcard/brace batch execution of test suites is blocked outside GitHub CI. "
                        "Run only the single affected test file/method within 120s and delegate full suites to PR CI."
                    ),
                }
            if script_base.endswith((".test.py", ".test.sh")) or script_base.startswith("test_"):
                if script_base.startswith("ci-") and script_base.endswith(".test.py"):
                    ci_test_files.append(script_base)
                    if script_base in HEAVY_CI_SINGLE_SUITES and not [a for a in script_args if not a.startswith("-")]:
                        return {
                            "action": "deny",
                            "reason": (
                                f"[LOCAL-GUARD] Running full `{script_base}` unfiltered exceeds the 2-minute local budget. "
                                f"Pass a targeted `TestClass.test_method` filter locally and let PR CI run `workflow-governance`."
                            ),
                        }
                needs_120s_wrap = True
                continue
            if (
                script_base.startswith(("check-", "viewer-"))
                or script_base in ("worktree-harness.sh", "run-launcher-stack.sh", "run-producer-playtest.sh")
            ) and "-h" not in script_args and "--help" not in script_args:
                if script_base == "worktree-harness.sh" and script_args[:1] in (["status"], ["url"], ["logs"], ["down"]):
                    continue
                needs_120s_wrap = True

    if len(ci_test_files) >= 3:
        return {
            "action": "deny",
            "reason": (
                f"[LOCAL-GUARD] Chaining {len(ci_test_files)} CI contract test suites ({', '.join(ci_test_files[:3])}...) "
                "locally exceeds the 2-minute non-CI budget. Run at most 1-2 targeted test methods locally and delegate "
                "full `workflow-governance` validation to PR CI."
            ),
        }

    if has_wait_pr_ci and (needs_120s_wrap or needs_quick_baseline_wrap):
        return {
            "action": "deny",
            "reason": (
                "[LOCAL-GUARD] Do not chain `wait-pr-ci.py` with local build, test, or baseline check commands "
                "in a single shell invocation (which would bypass local command timeouts). "
                "Run `wait-pr-ci.py` as its own standalone command."
            ),
        }
    if needs_120s_wrap and needs_quick_baseline_wrap:
        return {
            "action": "deny",
            "reason": (
                "[LOCAL-GUARD] Do not mix 120s-budgeted local build/test commands with 600s static baseline checks "
                "(`check-local.py --profile quick` or `doc-governance-check.sh`) in a single compound command. "
                "Run the build/test command and the static baseline check in separate commands."
            ),
        }

    if is_daemon or has_wait_pr_ci:
        return {"action": "allow"}
    if needs_120s_wrap:
        return {"action": "wrap", "timeout": DEFAULT_TIMEOUT_SECS}
    if needs_quick_baseline_wrap:
        return {"action": "wrap", "timeout": QUICK_BASELINE_TIMEOUT_SECS}
    return {"action": "allow"}


def build_wrapped_command(command_line: str, timeout_secs: int, guard_path: Path | None = None) -> str:
    target = str((guard_path or Path(__file__)).resolve())
    return f"python3 {shlex.quote(target)} --shell-timeout {int(timeout_secs)} -- {shlex.quote(command_line)}"


def terminate_process_group(proc: subprocess.Popen[bytes]) -> None:
    try:
        pgid = os.getpgid(proc.pid)
    except ProcessLookupError:
        return
    try:
        os.killpg(pgid, signal.SIGTERM)
    except ProcessLookupError:
        return
    deadline = time.monotonic() + KILL_GRACE_SECS
    while time.monotonic() < deadline:
        if proc.poll() is not None:
            break
        time.sleep(0.05)
    try:
        os.killpg(pgid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    try:
        proc.wait(timeout=1.0)
    except subprocess.TimeoutExpired:
        pass


def run_with_timeout(argv: list[str], timeout_secs: float, label: str) -> int:
    if is_ci_or_unlocked() or timeout_secs <= 0:
        completed = subprocess.run(argv)
        return completed.returncode if completed.returncode >= 0 else 128 - completed.returncode

    proc = subprocess.Popen(argv, start_new_session=True)
    try:
        rc = proc.wait(timeout=timeout_secs)
        return rc if rc >= 0 else 128 - rc
    except KeyboardInterrupt:
        terminate_process_group(proc)
        return 130
    except subprocess.TimeoutExpired:
        terminate_process_group(proc)
        summary = " ".join(label.strip().split())[:180]
        sys.stderr.write(
            f"\n[LOCAL-GUARD] Aborted after {timeout_secs:g}s outside GitHub CI: {summary}\n"
            f"[LOCAL-GUARD] Local builds and test scripts exceeding {timeout_secs:g}s are interrupted outside GitHub Actions.\n"
            "[LOCAL-GUARD] Do NOT retry, loop, or split heavy suites locally—commit/push and delegate verification to PR CI "
            "(set OASIS7_ALLOW_HEAVY_LOCAL=1 only when explicitly requested by the user).\n"
        )
        sys.stderr.flush()
        return 124


def handle_antigravity_hook() -> int:
    raw = sys.stdin.read()
    if not raw.strip():
        sys.stdout.write("{}\n")
        return 0
    payload = json.loads(raw)
    tool_call = payload.get("toolCall") or {}
    if tool_call.get("name") != "run_command":
        sys.stdout.write("{}\n")
        return 0
    args = tool_call.get("args") or {}
    command_line = args.get("CommandLine") or ""
    is_daemon = bool(args.get("IsDaemon"))
    verdict = classify_command_line(command_line, is_daemon=is_daemon)
    action = verdict["action"]
    if action == "deny":
        out = {"decision": "deny", "reason": verdict["reason"]}
    elif action == "wrap":
        wrapped = build_wrapped_command(command_line, int(verdict["timeout"]))
        out = {"decision": "allow", "overwrite": {"CommandLine": wrapped}}
    else:
        out = {}
    sys.stdout.write(json.dumps(out, ensure_ascii=False) + "\n")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--antigravity-hook", action="store_true", help="Run as Antigravity PreToolUse hook on stdin/stdout")
    parser.add_argument("--shell-timeout", type=float, help="Execute single bash -c command string with non-CI timeout (seconds)")
    parser.add_argument("--exec-timeout", type=float, help="Execute argv after '--' with non-CI timeout (seconds)")
    parser.add_argument("rest", nargs=argparse.REMAINDER)
    args = parser.parse_args(argv)

    if args.antigravity_hook:
        return handle_antigravity_hook()

    remainder = list(args.rest)
    if remainder and remainder[0] == "--":
        remainder = remainder[1:]

    if args.shell_timeout is not None:
        if len(remainder) != 1:
            parser.error("--shell-timeout expects a single shell command string after '--'")
        bash_bin = "bash"
        return run_with_timeout([bash_bin, "-c", remainder[0]], args.shell_timeout, remainder[0])

    if args.exec_timeout is not None:
        if not remainder:
            parser.error("--exec-timeout expects a command after '--'")
        return run_with_timeout(remainder, args.exec_timeout, " ".join(remainder))

    parser.error("specify --antigravity-hook, --shell-timeout, or --exec-timeout")
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
