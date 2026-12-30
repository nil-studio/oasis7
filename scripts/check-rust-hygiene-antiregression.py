#!/usr/bin/env python3
"""Anti-regression static gates for rust-baseline (#11490).

Checks:
1. `check_ordinary_harness_costs_parity`: Bidirectional parity between workspace
   Cargo integration test targets (for `oasis7_required_packages`, honoring
   `autotests = false` and `[[test]]` `required-features`) and
   `scripts/ci-ordinary-harness-costs.json`.
2. `check_ci_tests_feature_flags`: Static verification that literal `--features`
   passed to `-p <pkg>` Cargo invocations and `run_oasis7_package_tests` shards
   (`all`, `core`, `core-runtime`) in `scripts/ci-tests.sh` are defined by at
   least one selected package.
3. `check_diff_test_hygiene`: Diff-scoped (`merge-base..head`) test anti-pattern
   gates blocking newly added raw `std::env::temp_dir()`, unjustified
   `feature = "test_tier_full"` attributes, and tight (`< 1s`) positive
   `recv_timeout`/`timeout` waits in test code.
"""

from __future__ import annotations

import fnmatch
import importlib.util
import json
import re
import subprocess
from pathlib import Path

try:
    import tomllib
except ImportError:  # pragma: no cover
    tomllib = None  # type: ignore[assignment]

PLACEHOLDER_REASONS = frozenset(
    {"todo", "tbd", "fixme", "none", "n/a", "na", "wip", "temp", "temporary"}
)
ALLOWED_TIER_FULL_CATEGORIES = frozenset(
    {"io", "docker", "wasm_fixture", "slow", "subprocess", "network"}
)

KEEP_RAW_TEMP_DIR_RE = re.compile(
    r"^//(?![/!])\s*keep\(\s*raw_temp_dir\s*\)\s*:\s*(?P<reason>\S.*)$"
)
TIER_FULL_REASON_RE = re.compile(
    r"^//(?![/!])\s*tier_full\(\s*(?P<category>[A-Za-z_]+)\s*\)\s*:\s*(?P<reason>\S.*)$"
)
NEGATIVE_TIMEOUT_REASON_RE = re.compile(
    r"^//(?![/!])\s*(?:negative_timeout|keep\(\s*tight_timeout\s*\))\s*:\s*(?P<reason>\S.*)$"
)

KEEP_ANY_ERR_RE = re.compile(
    r"^//(?![/!])\s*keep\(\s*any_err\s*\)\s*:\s*(?P<reason>\S.*)$"
)
ASSERT_MACRO_HEAD_RE = re.compile(
    r"\b(?P<macro>(?:debug_|prop_)?assert(?:_eq|_ne)?)\s*!\s*(?P<open>[(\[{])"
)
SECURITY_CONSENSUS_CRATES = frozenset(
    {
        "oasis7_bft_protocol",
        "oasis7_cas",
        "oasis7_consensus",
        "oasis7_consensus_membership",
        "oasis7_consensus_tendermint",
        "oasis7_custody_core",
        "oasis7_formal_bft",
        "oasis7_formal_protocol",
        "oasis7_local_signer",
        "oasis7_node_types",
        "oasis7_protected_bft",
        "oasis7_secure_envelope",
        "oasis7_signer_protocol",
    }
)
SECURITY_RUNTIME_PATH_TOKENS = (
    "capability_authorization",
    "permission",
    "authority",
    "service_admission",
    "rules_enforcement",
)

QUALIFIED_TEMP_DIR_CALL_RE = re.compile(
    r"(?:(?:::)?std\s*::\s*)?\benv\s*::\s*temp_dir\s*\(\s*\)"
)
ENV_TEMP_DIR_USE_RE = re.compile(
    r"\buse\s+(?:::)?(?:std\s*::\s*)?env\s*::\s*(?:temp_dir(?:\s+as\s+([A-Za-z_][A-Za-z0-9_]*))?|\{([^}]*)\})"
)
CFG_TEST_TIER_FULL_RE = re.compile(
    r"""#\s*!?\s*\[\s*cfg(?:_attr)?\s*\([^\]]*\bfeature\s*=\s*"test_tier_full"[^\]]*\)\]""",
    re.DOTALL,
)
TIGHT_MILLIS_TIMEOUT_RE = re.compile(
    r"""\b(?:recv_timeout|timeout)\s*\(\s*(?:(?:std|core|tokio)\s*::\s*time\s*::\s*)?Duration\s*::\s*from_millis\s*\(\s*(\d+)\s*\)""",
    re.DOTALL,
)
_CALL_POSTFIX_POSITIVE_RE = re.compile(r"^\s*(?:\.\s*await\b)?\s*(?:\?|\.\s*(?:unwrap|expect)\s*\()")
_CALL_POSTFIX_NEGATIVE_RE = re.compile(
    r"^\s*(?:\.\s*await\b)?\s*\.\s*(?:is_err|unwrap_err|expect_err|is_none)\s*\("
)
_ENCLOSING_NEG_MACRO_RE = re.compile(
    r"(?:matches!|assert_eq!)\s*\([\s\S]*?,\s*(?:Err\s*\(|None\b)"
)
CFG_TEST_ATTR_RE = re.compile(
    r"""#\s*\[\s*cfg\s*\(\s*(?:test\b|all\s*\([^\)]*\btest\b)""",
    re.DOTALL,
)
INNER_CFG_TEST_ATTR_RE = re.compile(
    r"""#\s*!\s*\[\s*cfg\s*\(\s*(?:test\b|all\s*\([^\)]*\btest\b)""",
    re.DOTALL,
)
FN_TEST_ATTR_RE = re.compile(r"""#\s*\[\s*(?:[\w:]+::)?test\b""")
_RAW_STR_START_RE = re.compile(r'(?:br|cr|r)(#*)"')
_CHAR_LIT_RE = re.compile(
    r"b?'(?:[^'\\\r\n]|\\(?:[nrt0\\'\"]|x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}))'"
)
_DIFF_HUNK_ZERO_RE = re.compile(r"^@@ -\d+(?:,\d+)? \+(\d+)(?:,(\d+))? @@")


def _is_meaningful_reason(raw_reason: str) -> bool:
    cleaned = raw_reason.strip().strip(".-:;()[]{}\"'` ")
    return len(cleaned) >= 8 and cleaned.lower() not in PLACEHOLDER_REASONS


def _mask_rust_source_preserve_offsets(source: str) -> tuple[str, dict[int, str]]:
    """Mask comments, strings, and char literals with spaces (preserving `\n` and `"test_tier_full"`).

    Returns `(masked_source, line_comments_by_1based_line)`.
    """
    out = list(source)
    n = len(source)
    i = 0
    line_no = 1
    line_comments: dict[int, str] = {}

    def blank_range(start: int, end: int) -> None:
        for k in range(start, end):
            if out[k] != "\n":
                out[k] = " "

    while i < n:
        ch = source[i]
        if ch == "\n":
            line_no += 1
            i += 1
            continue
        if ch == "/" and i + 1 < n and source[i + 1] == "/":
            nl = source.find("\n", i + 2)
            end = n if nl < 0 else nl
            line_comments[line_no] = source[i:end]
            blank_range(i, end)
            i = end
            continue
        if ch == "/" and i + 1 < n and source[i + 1] == "*":
            start = i
            depth = 1
            i += 2
            while i < n and depth > 0:
                if source[i] == "\n":
                    line_no += 1
                    i += 1
                elif source[i] == "/" and i + 1 < n and source[i + 1] == "*":
                    depth += 1
                    i += 2
                elif source[i] == "*" and i + 1 < n and source[i + 1] == "/":
                    depth -= 1
                    i += 2
                else:
                    i += 1
            blank_range(start, i)
            continue
        if ch in ("r", "b", "c") and (m_raw := _RAW_STR_START_RE.match(source, i)):
            closing = '"' + m_raw.group(1)
            end_q = source.find(closing, m_raw.end())
            end = n if end_q < 0 else end_q + len(closing)
            line_no += source.count("\n", i, end)
            blank_range(m_raw.end(), end_q if end_q >= 0 else n)
            i = end
            continue
        if ch == '"' or (ch in ("b", "c") and i + 1 < n and source[i + 1] == '"'):
            q_open = i if ch == '"' else i + 1
            j = q_open + 1
            while j < n:
                c = source[j]
                if c == "\\":
                    if j + 1 < n and source[j + 1] == "\n":
                        line_no += 1
                    j += 2
                    continue
                if c == "\n":
                    line_no += 1
                if c == '"':
                    j += 1
                    break
                j += 1
            lit_token = source[i:j]
            if lit_token != '"test_tier_full"':
                body_end = j - 1 if j > q_open + 1 and source[j - 1] == '"' else j
                blank_range(q_open + 1, body_end)
            i = j
            continue
        if ch in ("'", "b") and (m_chr := _CHAR_LIT_RE.match(source, i)):
            blank_range(i, m_chr.end())
            i = m_chr.end()
            continue
        i += 1

    return "".join(out), line_comments


def is_test_source_path(rel_path: str) -> bool:
    parts = Path(rel_path).parts
    name = Path(rel_path).name
    if "tests" in parts or "benches" in parts or "examples" in parts:
        return True
    if name in ("tests.rs", "test.rs", "test_support.rs"):
        return True
    if (
        name.endswith(("_tests.rs", "_test.rs", "_test_support.rs", "_test_stub.rs"))
        or name.startswith("tests_")
    ):
        return True
    return False


def _iter_workspace_manifests(repo_root: Path) -> list[Path]:
    cargo_toml = repo_root / "Cargo.toml"
    if not cargo_toml.is_file() or tomllib is None:
        return []
    root_doc = tomllib.loads(cargo_toml.read_text(encoding="utf-8"))
    members = root_doc.get("workspace", {}).get("members", []) or []
    excludes = set(root_doc.get("workspace", {}).get("exclude", []) or [])
    manifests: list[Path] = []
    seen: set[Path] = set()
    for member in members:
        matched = (
            sorted(repo_root.glob(member))
            if any(ch in member for ch in "*?[")
            else [repo_root / member]
        )
        for crate_dir in matched:
            rel = crate_dir.relative_to(repo_root).as_posix()
            manifest = crate_dir / "Cargo.toml"
            if rel in excludes or not manifest.is_file():
                continue
            resolved = manifest.resolve()
            if resolved not in seen:
                seen.add(resolved)
                manifests.append(resolved)
    return manifests


def _collect_workspace_package_metadata(repo_root: Path) -> dict[str, dict[str, object]]:
    pkgs: dict[str, dict[str, object]] = {}
    if tomllib is None:
        return pkgs
    for manifest in _iter_workspace_manifests(repo_root):
        crate_dir = manifest.parent
        doc = tomllib.loads(manifest.read_text(encoding="utf-8"))
        pkg = doc.get("package")
        if not isinstance(pkg, dict) or not isinstance(pkg.get("name"), str):
            continue
        name = pkg["name"]
        raw_feat_tbl = doc.get("features") or {}
        features = set(raw_feat_tbl.keys())
        suppressed_implicit_deps = {
            tok[4:].split("/", 1)[0]
            for vals in raw_feat_tbl.values()
            if isinstance(vals, list)
            for tok in vals
            if isinstance(tok, str) and tok.startswith("dep:")
        }
        for sec in ("dependencies", "build-dependencies"):
            for dep_name, dep_cfg in (doc.get(sec) or {}).items():
                if (
                    isinstance(dep_cfg, dict)
                    and dep_cfg.get("optional") is True
                    and dep_name not in suppressed_implicit_deps
                ):
                    features.add(dep_name)
        for tcfg in (doc.get("target") or {}).values():
            if isinstance(tcfg, dict):
                for sec in ("dependencies", "build-dependencies"):
                    for dep_name, dep_cfg in (tcfg.get(sec) or {}).items():
                        if (
                            isinstance(dep_cfg, dict)
                            and dep_cfg.get("optional") is True
                            and dep_name not in suppressed_implicit_deps
                        ):
                            features.add(dep_name)

        autotests = pkg.get("autotests", True) is not False
        tests: dict[str, set[str]] = {}
        configured_test_paths: set[Path] = set()
        for item in doc.get("test", []) or []:
            if isinstance(item, dict) and isinstance(item.get("name"), str):
                tname = item["name"]
                req_f = {
                    f for f in (item.get("required-features") or []) if isinstance(f, str)
                }
                tests[tname] = req_f
                raw_tpath = item.get("path")
                if isinstance(raw_tpath, str) and raw_tpath.strip():
                    configured_test_paths.add((crate_dir / raw_tpath).resolve())
                else:
                    for default_rel in (f"tests/{tname}.rs", f"tests/{tname}/main.rs"):
                        cand = (crate_dir / default_rel).resolve()
                        if cand.is_file():
                            configured_test_paths.add(cand)
        if autotests:
            tests_dir = crate_dir / "tests"
            if tests_dir.is_dir():
                for rs in sorted(tests_dir.glob("*.rs")):
                    if rs.resolve() not in configured_test_paths:
                        tests.setdefault(rs.stem, set())
                for main_rs in sorted(tests_dir.glob("*/main.rs")):
                    if main_rs.resolve() not in configured_test_paths:
                        tests.setdefault(main_rs.parent.name, set())

        pkgs[name] = {
            "manifest_rel": manifest.relative_to(repo_root.resolve()).as_posix(),
            "features": features,
            "tests": tests,
        }
    return pkgs


def check_ordinary_harness_costs_parity(repo_root: Path) -> list[str]:
    """Verify Cargo integration test targets match `scripts/ci-ordinary-harness-costs.json`."""
    costs_path = repo_root / "scripts/ci-ordinary-harness-costs.json"
    scope_path = repo_root / "scripts/ci-required-scope.json"
    if not costs_path.is_file() or not scope_path.is_file() or tomllib is None:
        return []

    costs_doc = json.loads(costs_path.read_text(encoding="utf-8"))
    harnesses = (costs_doc.get("ordinary_harness_costs") or {}).get("harnesses") or []
    scope_doc = json.loads(scope_path.read_text(encoding="utf-8"))
    required_pkgs = set(scope_doc.get("oasis7_required_packages") or [])
    host_docker_targets = set(scope_doc.get("ordinary_host_docker_targets") or [])
    pkg_meta = _collect_workspace_package_metadata(repo_root)
    if not pkg_meta or not required_pkgs:
        return []

    violations: list[str] = []
    recorded_test_variants: dict[tuple[str, str], set[str]] = {}
    seen_unknown_pkgs: set[str] = set()

    for entry in harnesses:
        if not isinstance(entry, dict):
            continue
        pkg = str(entry.get("package", ""))
        kind = str(entry.get("target_kind", ""))
        tname = str(entry.get("target_name", ""))
        variant = str(entry.get("variant", ""))
        if pkg not in pkg_meta or pkg not in required_pkgs:
            if pkg not in seen_unknown_pkgs:
                seen_unknown_pkgs.add(pkg)
                violations.append(
                    f"scripts/ci-ordinary-harness-costs.json:1 | RUST_HARNESS_COST_UNKNOWN_PACKAGE | "
                    f"Package `{pkg}` in ci-ordinary-harness-costs.json is absent from workspace or `oasis7_required_packages`."
                )
            continue
        if kind == "test":
            recorded_test_variants.setdefault((pkg, tname), set()).add(variant)

    for (pkg, tname), _variants in sorted(recorded_test_variants.items()):
        actual_tests: dict[str, set[str]] = pkg_meta[pkg]["tests"]  # type: ignore[assignment]
        if tname not in actual_tests:
            violations.append(
                f"scripts/ci-ordinary-harness-costs.json:1 | RUST_HARNESS_COST_STALE_TARGET | "
                f"Stale integration test target `{pkg}::{tname}` in ci-ordinary-harness-costs.json has no matching Cargo test target."
            )

    for pkg in sorted(required_pkgs):
        if pkg not in pkg_meta:
            continue
        manifest_rel = str(pkg_meta[pkg]["manifest_rel"])
        actual_tests = pkg_meta[pkg]["tests"]  # type: ignore[assignment]
        for tname, req_features in sorted(actual_tests.items()):
            variants = recorded_test_variants.get((pkg, tname))
            if not variants:
                violations.append(
                    f"{manifest_rel}:1 | RUST_HARNESS_COST_MISSING_TARGET | "
                    f"Integration test target `{pkg}::{tname}` is missing from `scripts/ci-ordinary-harness-costs.json` "
                    "(unregistered targets fall back to 60,000ms shard weight)."
                )
                continue
            target_key = f"{pkg}:{tname}"
            if (
                "test_tier_full" not in req_features
                and target_key not in host_docker_targets
                and "required" not in variants
            ):
                violations.append(
                    f"{manifest_rel}:1 | RUST_HARNESS_COST_MISSING_REQUIRED_VARIANT | "
                    f"Non-`test_tier_full` integration test `{pkg}::{tname}` must declare a `variant: \"required\"` cost entry in `scripts/ci-ordinary-harness-costs.json`."
                )

    return violations


def _extract_core_runtime_globs(ci_tests_text: str) -> list[str]:
    m = re.search(
        r"is_core_runtime_pkg=0\s+case\s+\"\$package\"\s+in\s+([^\n\)]+)\)\s*is_core_runtime_pkg=1",
        ci_tests_text,
    )
    if not m:
        return [
            "oasis7_runtime",
            "oasis7_runtime_kernel*",
            "oasis7_runtime_paged_*",
            "oasis7_world_incremental*",
            "oasis7_world_state*",
        ]
    return [pat.strip() for pat in m.group(1).split("|") if pat.strip()]


def check_ci_tests_feature_flags(repo_root: Path) -> list[str]:
    """Verify `--features` in `scripts/ci-tests.sh` resolve in selected packages."""
    ci_tests_path = repo_root / "scripts/ci-tests.sh"
    if not ci_tests_path.is_file() or tomllib is None:
        return []
    pkg_meta = _collect_workspace_package_metadata(repo_root)
    if not pkg_meta:
        return []

    ci_text = ci_tests_path.read_text(encoding="utf-8", errors="replace")
    violations: list[str] = []

    def _strip_shell_inline_comment(raw_line: str) -> str:
        quote_c: str | None = None
        at_word_start = True
        idx_s = 0
        n_s = len(raw_line)
        while idx_s < n_s:
            c_s = raw_line[idx_s]
            if quote_c is not None:
                if c_s == "\\" and quote_c == '"' and idx_s + 1 < n_s:
                    idx_s += 2
                    continue
                if c_s == quote_c:
                    quote_c = None
                idx_s += 1
                continue
            if c_s == "\\" and idx_s + 1 < n_s:
                at_word_start = False
                idx_s += 2
                continue
            if c_s == "#" and at_word_start:
                return raw_line[:idx_s]
            if c_s in ('"', "'"):
                quote_c = c_s
                at_word_start = False
                idx_s += 1
                continue
            at_word_start = c_s.isspace() or c_s in (";", "|", "&", "(", ")")
            idx_s += 1
        return raw_line

    joined_cmds: list[tuple[int, str]] = []
    buf = ""
    start_ln = 1
    for idx, raw_line in enumerate(ci_text.splitlines(), 1):
        line = _strip_shell_inline_comment(raw_line)
        if not buf:
            start_ln = idx
        if not line.strip() and not buf:
            continue
        if line.rstrip().endswith("\\"):
            buf += line.rstrip()[:-1] + " "
        else:
            buf += line
            joined_cmds.append((start_ln, buf))
            buf = ""
    if buf:
        joined_cmds.append((start_ln, buf))

    def _tokenize_shell_words(segment: str) -> list[str]:
        words: list[str] = []
        cur: list[str] = []
        quote: str | None = None
        idx_c = 0
        n_c = len(segment)
        while idx_c < n_c:
            ch_c = segment[idx_c]
            if quote is not None:
                if ch_c == "\\" and quote == '"' and idx_c + 1 < n_c:
                    cur.append(segment[idx_c : idx_c + 2])
                    idx_c += 2
                    continue
                if ch_c == quote:
                    quote = None
                else:
                    cur.append(ch_c)
                idx_c += 1
                continue
            if ch_c == "#" and not cur:
                break
            if ch_c in ('"', "'"):
                quote = ch_c
                idx_c += 1
                continue
            if ch_c.isspace():
                if cur:
                    words.append("".join(cur))
                    cur = []
                idx_c += 1
                continue
            if ch_c in (";", "|", "&", "(", ")"):
                if cur:
                    words.append("".join(cur))
                    cur = []
                words.append(ch_c)
                idx_c += 1
                continue
            cur.append(ch_c)
            idx_c += 1
        if cur:
            words.append("".join(cur))
        return words

    def _split_shell_subcommands(tokens_w: list[str]) -> list[list[str]]:
        groups: list[list[str]] = []
        cur_g: list[str] = []
        for w in tokens_w:
            if w in (";", "|", "&", "(", ")"):
                if cur_g:
                    groups.append(cur_g)
                    cur_g = []
            else:
                cur_g.append(w)
        if cur_g:
            groups.append(cur_g)
        return groups

    for ln, cmd in joined_cmds:
        if not re.search(r"\b(?:run_cargo|run_cargo_clippy|cargo)\b", cmd):
            continue
        if "--features" not in cmd:
            continue
        for words in _split_shell_subcommands(_tokenize_shell_words(cmd)):
            if not any(w in ("run_cargo", "run_cargo_clippy", "cargo") for w in words):
                continue
            if any(w == "--manifest-path" or w.startswith("--manifest-path=") for w in words):
                continue
            pkgs: list[str] = []
            feat_args: list[str] = []
            wi = 0
            while wi < len(words):
                w = words[wi]
                if w in ("-p", "--package") and wi + 1 < len(words):
                    pkgs.append(words[wi + 1])
                    wi += 2
                    continue
                if w.startswith("--package="):
                    pkgs.append(w.split("=", 1)[1])
                    wi += 1
                    continue
                if w == "--features" and wi + 1 < len(words):
                    feat_args.append(words[wi + 1])
                    wi += 2
                    continue
                if w.startswith("--features="):
                    feat_args.append(w.split("=", 1)[1])
                    wi += 1
                    continue
                wi += 1
            if not pkgs or not feat_args:
                continue
            if any("$" in p or "`" in p for p in pkgs) or any("$" in fa or "`" in fa for fa in feat_args):
                continue
            known_pkgs = [p for p in pkgs if p in pkg_meta]
            if not known_pkgs:
                continue
            union_features: set[str] = set()
            for p in known_pkgs:
                union_features |= pkg_meta[p]["features"]  # type: ignore[operator]
            for fa in feat_args:
                for raw_feat in re.split(r"[,\s]+", fa.strip()):
                    if not raw_feat:
                        continue
                    if "/" in raw_feat:
                        lhs_raw, rhs_feat = raw_feat.split("/", 1)
                        lhs_pkg = lhs_raw.removesuffix("?")
                        if lhs_pkg in pkg_meta:
                            pkg_feats = pkg_meta[lhs_pkg]["features"]  # type: ignore[assignment]
                            if rhs_feat not in pkg_feats:
                                violations.append(
                                    f"scripts/ci-tests.sh:{ln} | RUST_CI_TESTS_UNDEFINED_FEATURE | "
                                    f"Package-qualified feature `{raw_feat}` is not defined by package `{lhs_pkg}`."
                                )
                            continue
                    feat = raw_feat.split("/")[0].removeprefix("dep:")
                    if feat not in union_features:
                        pkg_list = ", ".join(known_pkgs)
                        violations.append(
                            f"scripts/ci-tests.sh:{ln} | RUST_CI_TESTS_UNDEFINED_FEATURE | "
                            f"Feature `{feat}` is not defined by any selected `-p` package ({pkg_list})."
                        )

    scope_path = repo_root / "scripts/ci-required-scope.json"
    if scope_path.is_file() and "run_oasis7_package_tests()" in ci_text:
        scope_doc = json.loads(scope_path.read_text(encoding="utf-8"))
        req_pkgs = [
            p for p in (scope_doc.get("oasis7_required_packages") or []) if p in pkg_meta
        ]
        if req_pkgs:
            globs = _extract_core_runtime_globs(ci_text)

            def is_core_runtime(pkg_name: str) -> bool:
                return any(fnmatch.fnmatchcase(pkg_name, g) for g in globs)

            core_rt_override: dict[str, str] = {}
            for m_ov in re.finditer(
                r'if\s+\[\[\s*"\$split_mode"\s*==\s*core-runtime\s*&&\s*"\$features"\s*==\s*([^\s\]]+)\s*\]\];\s*then\s+effective_features="([^"]+)"',
                ci_text,
            ):
                core_rt_override[m_ov.group(1).strip('"')] = m_ov.group(2)

            split_trigger_features: set[str] = set()
            for m_sp in re.finditer(
                r'\$tier:-\}"\s*==\s*full-extended\s*&&\s*"\$features"\s*==\s*([^\s\]&]+)',
                ci_text,
            ):
                split_trigger_features.add(m_sp.group(1).strip('"'))
            if not split_trigger_features:
                split_trigger_features.add("test_tier_full,wasmtime,viewer_live_integration")

            shards = {
                "all": req_pkgs,
                "core": [p for p in req_pkgs if not is_core_runtime(p)],
                "core-runtime": [p for p in req_pkgs if is_core_runtime(p)],
            }
            wrapper_calls: list[tuple[str, bool]] = []
            for _ln_w, cmd_w in joined_cmds:
                if "run_oasis7_package_tests" not in cmd_w and "run_oasis7_test_tier_with_viewer" not in cmd_w:
                    continue
                if re.match(r"^\s*run_oasis7_(?:package_tests|test_tier_with_viewer)\s*\(\s*\)", cmd_w):
                    continue
                for words_w in _split_shell_subcommands(_tokenize_shell_words(cmd_w)):
                    if not words_w:
                        continue
                    head_w = words_w[0]
                    if head_w in ("run_oasis7_package_tests", "run_oasis7_test_tier_with_viewer") and len(words_w) >= 2:
                        arg1 = words_w[1]
                        rest = words_w[2:]
                        if not arg1.startswith("-") and "$" not in arg1 and "`" not in arg1:
                            # `run_oasis7_test_tier_with_viewer` defaults empty rest args to `--tests`
                            is_tests_invocation = (
                                (head_w == "run_oasis7_test_tier_with_viewer" and (not rest or rest == ["--tests"]))
                                or (head_w == "run_oasis7_package_tests" and rest == ["--tests"])
                            )
                            can_split = is_tests_invocation and arg1 in split_trigger_features
                            pair = (arg1, can_split)
                            if pair not in wrapper_calls:
                                wrapper_calls.append(pair)
            for default_fs, default_split in (
                ("test_tier_required", False),
                ("test_tier_required,wasmtime", False),
                ("test_tier_full,wasmtime,viewer_live_integration", True),
            ):
                if not any(fs == default_fs and sp == default_split for fs, sp in wrapper_calls):
                    wrapper_calls.append((default_fs, default_split))

            for shard_name, shard_pkgs in shards.items():
                if not shard_pkgs:
                    continue
                shard_features: set[str] = set()
                for p in shard_pkgs:
                    shard_features |= pkg_meta[p]["features"]  # type: ignore[operator]
                for raw_fs, can_split in wrapper_calls:
                    if shard_name != "all" and not can_split:
                        continue
                    eff_fs = (
                        core_rt_override.get(raw_fs, raw_fs)
                        if shard_name == "core-runtime"
                        else raw_fs
                    )
                    shard_pkg_set = set(shard_pkgs)
                    for raw_feat in re.split(r"[,\s]+", eff_fs.strip()):
                        if not raw_feat:
                            continue
                        if "/" in raw_feat:
                            lhs_raw, rhs_feat = raw_feat.split("/", 1)
                            lhs_pkg = lhs_raw.removesuffix("?")
                            if lhs_pkg in pkg_meta:
                                if lhs_pkg not in shard_pkg_set or rhs_feat not in pkg_meta[lhs_pkg]["features"]:  # type: ignore[operator]
                                    violations.append(
                                        f"scripts/ci-tests.sh:1 | RUST_CI_SHARD_UNDEFINED_FEATURE | "
                                        f"Shard `{shard_name}` passes `--features {eff_fs}`, but package-qualified feature `{raw_feat}` is unavailable in `{shard_name}`."
                                    )
                                continue
                        feat = raw_feat.split("/")[0].removeprefix("dep:")
                        if feat not in shard_features:
                            violations.append(
                                f"scripts/ci-tests.sh:1 | RUST_CI_SHARD_UNDEFINED_FEATURE | "
                                f"Shard `{shard_name}` passes `--features {eff_fs}`, but feature `{feat}` is undefined across all packages in `{shard_name}`."
                            )

    return violations


def _offset_to_line(newline_offsets: list[int], offset: int) -> int:
    import bisect

    return bisect.bisect_right(newline_offsets, offset) + 1


def _compute_test_context_lines(masked_source: str, rel_path: str) -> set[int]:
    lines = masked_source.splitlines()
    if is_test_source_path(rel_path):
        return set(range(1, len(lines) + 1))

    newline_offsets = [m.start() for m in re.finditer(r"\n", masked_source)]
    attr_trigger_lines: set[int] = set()
    for pat in (CFG_TEST_ATTR_RE, FN_TEST_ATTR_RE):
        for m in pat.finditer(masked_source):
            s_ln = _offset_to_line(newline_offsets, m.start())
            e_ln = _offset_to_line(newline_offsets, max(m.start(), m.end() - 1))
            for ln in range(s_ln, e_ln + 1):
                attr_trigger_lines.add(ln)
    inner_attr_lines: set[int] = {
        _offset_to_line(newline_offsets, m.start())
        for m in INNER_CFG_TEST_ATTR_RE.finditer(masked_source)
    }

    test_lines: set[int] = set()
    brace_depth = 0
    bracket_depth = 0
    pending_test_attr = False
    active_test_floor: int | None = None

    for idx, code_part in enumerate(lines, 1):
        if idx in inner_attr_lines:
            if brace_depth == 0:
                return set(range(1, len(lines) + 1))
            if active_test_floor is None:
                active_test_floor = brace_depth - 1
                pending_test_attr = False
        if active_test_floor is None and idx in attr_trigger_lines:
            pending_test_attr = True
            test_lines.add(idx)

        if pending_test_attr or active_test_floor is not None:
            test_lines.add(idx)

        for ch in code_part:
            if ch == "[":
                bracket_depth += 1
            elif ch == "]":
                bracket_depth = max(0, bracket_depth - 1)
            elif ch == "{" and bracket_depth == 0:
                if pending_test_attr:
                    if active_test_floor is None:
                        active_test_floor = brace_depth
                    pending_test_attr = False
                brace_depth += 1
            elif ch == "}" and bracket_depth == 0:
                brace_depth = max(0, brace_depth - 1)
                if active_test_floor is not None and brace_depth <= active_test_floor:
                    active_test_floor = None
            elif ch == ";" and bracket_depth == 0 and pending_test_attr and active_test_floor is None:
                pending_test_attr = False

    return test_lines


def _read_head_file_text(repo_root: Path, head: str, rel_path: str) -> str:
    proc = subprocess.run(
        ["git", "-C", str(repo_root), "show", f"{head}:{rel_path}"],
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode == 0:
        return proc.stdout
    disk_path = repo_root / rel_path
    if disk_path.is_file():
        return disk_path.read_text(encoding="utf-8", errors="replace")
    return ""


def _candidate_directive_comments(
    masked_lines: list[str],
    line_comments: dict[int, str],
    start_line: int,
    end_line: int,
) -> list[str]:
    candidates: list[str] = []
    for ln in range(start_line, end_line + 1):
        if ln in line_comments:
            candidates.append(line_comments[ln].strip())
    back = start_line - 1
    while back >= 1:
        code_only = masked_lines[back - 1].strip()
        if back in line_comments and not code_only:
            candidates.append(line_comments[back].strip())
            back -= 1
            continue
        if not code_only and back not in line_comments:
            break
        break
    return candidates


def _has_valid_tier_full_reason(candidates: list[str]) -> bool:
    for candidate in candidates:
        m = TIER_FULL_REASON_RE.match(candidate)
        if (
            m
            and m.group("category").lower() in ALLOWED_TIER_FULL_CATEGORIES
            and _is_meaningful_reason(m.group("reason"))
        ):
            return True
    return False


def _has_valid_raw_temp_dir_keep(candidates: list[str]) -> bool:
    for candidate in candidates:
        m = KEEP_RAW_TEMP_DIR_RE.match(candidate)
        if m and _is_meaningful_reason(m.group("reason")):
            return True
    return False


def _has_valid_negative_timeout_reason(candidates: list[str]) -> bool:
    for candidate in candidates:
        m = NEGATIVE_TIMEOUT_REASON_RE.match(candidate)
        if m and _is_meaningful_reason(m.group("reason")):
            return True
    return False

def _load_tier_and_assertions_module():
    mod_path = Path(__file__).resolve().with_name("check-rust-hygiene-tier-and-assertions.py")
    spec = importlib.util.spec_from_file_location("_check_rust_hygiene_tier_and_assertions", mod_path)
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


_TIER_ASSERT_MOD = _load_tier_and_assertions_module()
is_security_consensus_test_scope = _TIER_ASSERT_MOD.is_security_consensus_test_scope
_is_exclusive_test_tier_full_gate = _TIER_ASSERT_MOD._is_exclusive_test_tier_full_gate
_find_weak_is_err_assertions = _TIER_ASSERT_MOD._find_weak_is_err_assertions


def _has_valid_any_err_keep(candidates: list[str]) -> bool:
    return _TIER_ASSERT_MOD._has_valid_any_err_keep(candidates, _is_meaningful_reason)


def check_workspace_test_tier_full_ledger(repo_root: Path) -> list[str]:
    return _TIER_ASSERT_MOD.check_workspace_test_tier_full_ledger_impl(
        repo_root=repo_root,
        allowed_categories=ALLOWED_TIER_FULL_CATEGORIES,
        is_meaningful_reason=_is_meaningful_reason,
        mask_rust_source=_mask_rust_source_preserve_offsets,
        offset_to_line=_offset_to_line,
        candidate_directive_comments=_candidate_directive_comments,
        has_valid_tier_full_reason=_has_valid_tier_full_reason,
    )


def check_diff_test_hygiene(repo_root: Path, base: str, head: str) -> list[str]:
    """Audit diff-added Rust test constructs (single-line and multiline, comment/literal-masked)."""
    mb = subprocess.run(
        ["git", "-C", str(repo_root), "merge-base", base, head],
        capture_output=True,
        text=True,
        check=False,
    )
    if mb.returncode != 0 or not mb.stdout.strip():
        raise ValueError(
            f"unable to resolve merge-base between `{base}` and `{head}`: {mb.stderr.strip()}"
        )
    merge_base = mb.stdout.strip()

    diff_proc = subprocess.run(
        [
            "git",
            "-C",
            str(repo_root),
            "-c",
            "core.quotePath=false",
            "diff",
            "-M",
            "--unified=0",
            "--diff-filter=ACMR",
            "--no-color",
            merge_base,
            head,
            "--",
            ":(glob)crates/**/*.rs",
            ":(glob)tools/**/*.rs",
        ],
        capture_output=True,
        text=True,
        check=False,
    )
    if diff_proc.returncode != 0:
        raise ValueError(
            f"git diff failed ({diff_proc.returncode}): {diff_proc.stderr.strip()}"
        )

    added_lines_by_file: dict[str, set[int]] = {}
    current_file: str | None = None
    for raw_line in diff_proc.stdout.splitlines():
        if raw_line.startswith("diff --git ") or raw_line == "+++ /dev/null":
            current_file = None
            continue
        if raw_line.startswith("+++ b/"):
            current_file = raw_line[6:]
            continue
        if current_file is not None and raw_line.startswith("@@"):
            m_hunk = _DIFF_HUNK_ZERO_RE.match(raw_line)
            if m_hunk:
                start_ln = int(m_hunk.group(1))
                cnt = int(m_hunk.group(2)) if m_hunk.group(2) is not None else 1
                if cnt > 0:
                    bucket = added_lines_by_file.setdefault(current_file, set())
                    bucket.update(range(start_ln, start_ln + cnt))

    violations: list[str] = []

    for rel_file in sorted(added_lines_by_file.keys()):
        added_lines = added_lines_by_file[rel_file]
        if not added_lines:
            continue
        raw_source = _read_head_file_text(repo_root, head, rel_file)
        if not raw_source:
            continue
        masked_source, line_comments = _mask_rust_source_preserve_offsets(raw_source)
        masked_lines = masked_source.splitlines()
        newline_offsets = [m.start() for m in re.finditer(r"\n", masked_source)]
        test_lines = _compute_test_context_lines(masked_source, rel_file)
        is_test_support_crate = rel_file.startswith("crates/oasis7_test_support/")

        file_findings: list[tuple[int, str]] = []

        for m_cfg in CFG_TEST_TIER_FULL_RE.finditer(masked_source):
            if not _is_exclusive_test_tier_full_gate(m_cfg.group(0)):
                continue
            s_ln = _offset_to_line(newline_offsets, m_cfg.start())
            e_ln = _offset_to_line(newline_offsets, max(m_cfg.start(), m_cfg.end() - 1))
            if not any(ln in added_lines for ln in range(s_ln, e_ln + 1)):
                continue
            directives = _candidate_directive_comments(masked_lines, line_comments, s_ln, e_ln)
            if not _has_valid_tier_full_reason(directives):
                file_findings.append(
                    (
                        s_ln,
                        f"{rel_file}:{s_ln} | RUST_TEST_TIER_FULL_MISSING_REASON | "
                        "Add `// tier_full(<io|docker|wasm_fixture|slow|subprocess|network>): <reason>` "
                        "on the same or preceding line (keep fast pure-memory unit tests in `pr-fast`).",
                    )
                )

        def _iter_raw_temp_dir_matches(src_masked: str):
            aliases: set[str] = set()
            for m_use in ENV_TEMP_DIR_USE_RE.finditer(src_masked):
                direct_alias, brace_body = m_use.group(1), m_use.group(2)
                if brace_body is not None:
                    for part in brace_body.split(","):
                        item = part.strip()
                        if item == "temp_dir":
                            aliases.add("temp_dir")
                        elif m_as := re.fullmatch(r"temp_dir\s+as\s+([A-Za-z_][A-Za-z0-9_]*)", item):
                            aliases.add(m_as.group(1))
                        elif item == "*":
                            aliases.add("temp_dir")
                else:
                    aliases.add(direct_alias or "temp_dir")
            matches = list(QUALIFIED_TEMP_DIR_CALL_RE.finditer(src_masked))
            if aliases:
                alias_alt = "|".join(re.escape(a) for a in sorted(aliases))
                alias_re = re.compile(rf"(?<!\.)(?<!::)\b(?:{alias_alt})\s*\(\s*\)")
                occupied = {(m.start(), m.end()) for m in matches}
                for m_al in alias_re.finditer(src_masked):
                    # Skip if preceded by `.` across whitespace (e.g. `worker\n.temp_dir()`)
                    prefix = src_masked[: m_al.start()].rstrip()
                    if prefix.endswith((".", "::", "fn")):
                        continue
                    if not any(s <= m_al.start() and m_al.end() <= e for s, e in occupied):
                        matches.append(m_al)
            matches.sort(key=lambda m: m.start())
            return matches

        if not is_test_support_crate:
            for m_td in _iter_raw_temp_dir_matches(masked_source):
                s_ln = _offset_to_line(newline_offsets, m_td.start())
                e_ln = _offset_to_line(newline_offsets, max(m_td.start(), m_td.end() - 1))
                if s_ln not in test_lines:
                    continue
                if not any(ln in added_lines for ln in range(s_ln, e_ln + 1)):
                    continue
                directives = _candidate_directive_comments(masked_lines, line_comments, s_ln, e_ln)
                if not _has_valid_raw_temp_dir_keep(directives):
                    file_findings.append(
                        (
                            s_ln,
                            f"{rel_file}:{s_ln} | RUST_TEST_RAW_TEMP_DIR | "
                            "Avoid raw `std::env::temp_dir()` in tests (collision/leak risk); "
                            "use `oasis7_test_support::TestTempDir::new(\"<prefix>\")` or `// keep(raw_temp_dir): <reason>`.",
                        )
                    )

        def _is_direct_negative_timeout_call(src_masked: str, call_start: int) -> bool:
            open_p = src_masked.find("(", call_start)
            if open_p < 0:
                return False
            depth_p = 0
            close_p = -1
            for k in range(open_p, len(src_masked)):
                ch_p = src_masked[k]
                if ch_p == "(":
                    depth_p += 1
                elif ch_p == ")":
                    depth_p -= 1
                    if depth_p == 0:
                        close_p = k
                        break
            if close_p < 0:
                return False
            tail = src_masked[close_p + 1 : close_p + 120]
            if _CALL_POSTFIX_POSITIVE_RE.match(tail):
                return False
            if _CALL_POSTFIX_NEGATIVE_RE.match(tail):
                return True
            stmt_start = max(
                src_masked.rfind(";", 0, call_start),
                src_masked.rfind("{", 0, call_start),
                0,
            )
            stmt_end = src_masked.find(";", close_p + 1)
            if stmt_end < 0:
                stmt_end = min(len(src_masked), close_p + 160)
            enclosing_stmt = src_masked[stmt_start:stmt_end]
            return bool(_ENCLOSING_NEG_MACRO_RE.search(enclosing_stmt))

        for m_to in TIGHT_MILLIS_TIMEOUT_RE.finditer(masked_source):
            ms = int(m_to.group(1))
            if not (0 < ms < 1000):
                continue
            s_ln = _offset_to_line(newline_offsets, m_to.start())
            e_ln = _offset_to_line(newline_offsets, max(m_to.start(), m_to.end() - 1))
            if s_ln not in test_lines:
                continue
            if not any(ln in added_lines for ln in range(s_ln, e_ln + 1)):
                continue
            directives = _candidate_directive_comments(masked_lines, line_comments, s_ln, e_ln)
            if _is_direct_negative_timeout_call(
                masked_source, m_to.start()
            ) or _has_valid_negative_timeout_reason(directives):
                continue
            file_findings.append(
                (
                    s_ln,
                    f"{rel_file}:{s_ln} | RUST_TEST_TIGHT_POSITIVE_TIMEOUT | "
                    f"Sub-second positive test timeout ({ms}ms) is flake-prone on shared CI runners; "
                    "use `oasis7_test_support::{TestLatch, StepGate, poll_until}` or >= 5s (`Duration::from_secs(5)`), or annotate `// negative_timeout: <reason>`.",
                )
            )

        if is_security_consensus_test_scope(rel_file):
            for w_start, w_end in _find_weak_is_err_assertions(masked_source):
                s_ln = _offset_to_line(newline_offsets, w_start)
                e_ln = _offset_to_line(newline_offsets, max(w_start, w_end - 1))
                if not any(ln in test_lines for ln in range(s_ln, e_ln + 1)):
                    continue
                if not any(ln in added_lines for ln in range(s_ln, e_ln + 1)):
                    continue
                directives = _candidate_directive_comments(masked_lines, line_comments, s_ln, e_ln)
                if _has_valid_any_err_keep(directives):
                    continue
                file_findings.append(
                    (
                        s_ln,
                        f"{rel_file}:{s_ln} | RUST_TEST_WEAK_IS_ERR_ASSERTION | "
                        "Bare `.is_err()` in L0/L1 security/consensus test can mask fixture/setup errors; "
                        "assert exact error variant/code (e.g. `assert!(matches!(res, Err(ExpectedVariant { .. })))`) "
                        "or annotate opaque external errors with `// keep(any_err): <reason>`.",
                    )
                )

        file_findings.sort(key=lambda item: (item[0], item[1]))
        violations.extend(msg for _, msg in file_findings)

    return violations
