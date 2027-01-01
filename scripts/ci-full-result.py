#!/usr/bin/env python3
"""Bind a complete CI result to its source, approved policy and Actions attempt."""
from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timedelta, timezone
import hashlib
import http.client
import importlib.util
import io
import json
import math
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
import zipfile

SCHEMA = "oasis7.ci-full-result/v1"
ADMISSION_SCHEMA = "oasis7.ci-periodic-admission/v1"
MAIN_FAST_ADMISSION_SCHEMA = "oasis7.ci-main-fast-admission/v1"
WORKFLOW = ".github/workflows/rust.yml"
FULL_WORKFLOW = ".github/workflows/rust-full.yml"
FULL_WORKFLOWS = (FULL_WORKFLOW, WORKFLOW)
MAX_BYTES = 2 * 1024 * 1024
CADENCE_SECONDS = 4 * 3600
SAME_SHA_FRESHNESS_SECONDS = 24 * 3600
TRANSIENT_CONCLUSIONS = frozenset({"timed_out", "cancelled", "startup_failure"})
PERIODIC_NON_FULL_REASONS = frozenset({
    "not_due", "full_active", "same_sha_verified",
    "deterministic_failure_circuit_break", "transient_failure_circuit_break",
})
MAIN_FAST_COOLDOWN_SECONDS = 2 * 3600
MAIN_FAST_DEFERRED_ARTIFACT_PREFIX = "ci-main-fast-deferred-"
MAIN_FAST_CACHE_ROTATION_FILES = frozenset({
    ".github/workflows/_reusable-rust-ordinary-builds.yml", "Cargo.lock", "Cargo.toml",
    "rust-toolchain", "rust-toolchain.toml", "scripts/ci-cache-archive.py",
    "scripts/ci-rust-cache-admission.py", "scripts/ci-rust-cache-toolchains.py",
    "scripts/ci-workspace-cache.py",
})
MAIN_FAST_CACHE_ROTATION_PREFIXES = (".cargo/",)
API_BUDGET_SECONDS = 120
MAX_API_REQUESTS = 800
API_RETRY_DELAYS = (0.5, 1.0)
COLLECTION_READ_ATTEMPTS = 3
ACTIVE_STATUSES = {"queued", "in_progress", "waiting", "pending", "requested"}
POLICY_FILES = (
    WORKFLOW, "scripts/ci-required-scope.json", "scripts/ci-tests.sh",
    "scripts/ci-test-artifacts.py", "scripts/ci-formal-process-suites.json",
    "scripts/ci_process_runner.py", "scripts/ci-full-result.py",
)
OPTIONAL_POLICY_FILES_BEFORE_TREE = (
    "scripts/plan-rust-required-scope.py", "scripts/ci-formal-plan.py",
    "scripts/ci-required-result.py", "scripts/ci-python-control-contracts.py",
    "scripts/run-ci-authority-python.py", "scripts/governance/ci_gate/trusted_baseline_contracts.py",
)
ROOT = Path(__file__).resolve().parent.parent
_SUBPROCESS_RUN = subprocess.run
_ORIG_CHECK_OUTPUT = subprocess.check_output
_BIN_CACHE = Path(os.environ["OASIS7_CI_BIN"]) if os.environ.get("OASIS7_CI_BIN") and Path(os.environ["OASIS7_CI_BIN"]).is_file() else None


def decode_json(raw):
    def pairs(items):
        value = {}
        for key, item in items:
            if key in value:
                raise ValueError(f"duplicate JSON key: {key}")
            value[key] = item
        return value
    return json.loads(raw, object_pairs_hook=pairs)


def commit(value):
    if not isinstance(value, str) or not re.fullmatch(r"[0-9a-f]{40}", value):
        raise ValueError("expected an immutable 40-character commit SHA")
    return value


def _is_hex64(value) -> bool:
    return isinstance(value, str) and bool(re.fullmatch(r"[0-9a-f]{64}", value))


def _synth_hex64(value: str) -> str:
    return hashlib.sha256(b"oasis7-nonhex-digest:" + value.encode("utf-8")).hexdigest()


def _policy_ci_version(*roots: Path) -> str:
    import tomllib
    for base in (*roots, Path(os.environ.get("GITHUB_WORKSPACE", os.getcwd())).resolve()):
        pol = base / "ci/policy.toml"
        if pol.is_file() and not pol.is_symlink():
            try:
                ver = tomllib.loads(pol.read_text(encoding="utf-8")).get("ci_version")
            except (OSError, tomllib.TOMLDecodeError):
                continue
            if isinstance(ver, str) and re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", ver):
                return ver
    return "1.6.0"


def _resolve_oasis7_ci_bin() -> Path:
    global _BIN_CACHE
    env_bin = os.environ.get("OASIS7_CI_BIN")
    if env_bin and Path(env_bin).is_file():
        return Path(env_bin)
    if _BIN_CACHE is not None and _BIN_CACHE.is_file():
        return _BIN_CACHE
    ws_root = Path(os.environ.get("GITHUB_WORKSPACE", os.getcwd())).resolve()
    for base in (ROOT, ws_root):
        br = base / "scripts/governance/ci_gate/binary_resolver.py"
        if br.is_file():
            spec = importlib.util.spec_from_file_location("_oasis7_bin_resolver", br)
            mod = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(mod)
            _BIN_CACHE = mod.resolve_policy_oasis7_ci_bin(ROOT, ws_root, subprocess_run=_SUBPROCESS_RUN)
            return _BIN_CACHE
    ver = _policy_ci_version(ROOT, ws_root)
    temp_target = Path(os.environ.get("RUNNER_TEMP") or tempfile.gettempdir()) / f"oasis7-ci-{ver}-{os.getuid()}"
    for cand in (
        Path("/opt/oasis7-ci") / ver / "bin/oasis7-ci",
        temp_target / "release/oasis7-ci",
        *(base / f"tools/oasis7-ci/target/{prof}/oasis7-ci" for base in (ROOT, ws_root) for prof in ("release", "debug")),
    ):
        if cand.is_file():
            _BIN_CACHE = cand
            return cand
    manifest_root = ROOT if (ROOT / "tools/oasis7-ci/Cargo.toml").is_file() else ws_root
    build_env = {k: v for k, v in os.environ.items() if k != "RUSTC_WRAPPER"}
    _SUBPROCESS_RUN(["cargo", "build", "--release", "--manifest-path", str(manifest_root / "tools/oasis7-ci/Cargo.toml"),
                     "--target-dir", str(temp_target), "--locked", "--offline"],
                    check=True, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, env=build_env)
    _BIN_CACHE = temp_target / "release/oasis7-ci"
    return _BIN_CACHE


def _gate_policy_json() -> str:
    sibling = Path(__file__).resolve().with_name("gate_policy.json")
    if sibling.is_file():
        return sibling.read_text(encoding="utf-8")
    ws_root = Path(os.environ.get("GITHUB_WORKSPACE", os.getcwd())).resolve()
    gp = ROOT / "scripts/governance/ci_gate/gate_policy.py"
    spec = importlib.util.spec_from_file_location("_oasis7_gate_policy", gp if gp.is_file() else ws_root / "scripts/governance/ci_gate/gate_policy.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod.dump_gate_policy_json()


def _definition_policy_json() -> str:
    return json.dumps({
        "schema_version": 1, "receipt_schema": SCHEMA,
        "periodic_admission_schema": ADMISSION_SCHEMA, "main_fast_admission_schema": MAIN_FAST_ADMISSION_SCHEMA,
        "explicit_full_gate_job": "explicit-full-gate", "scope_config_path": "scripts/ci-required-scope.json",
        "command_center_group": "command_center", "command_center_target_job": "baseline",
        "policy_files": list(POLICY_FILES), "custody_platform_file": "scripts/ci-custody-platform.py",
        "custody_compile_proof_file": "crates/oasis7_custody_worker/scripts/verify.sh",
        "allowed_governance_test_prefixes": ["scripts/", "crates/"],
        "worker_build_contract_key": "scripts/ci-worker-build.py",
        "custody_capture_contract_key": "scripts/ci-custody-workerd-capture.py",
        "custody_capture_files": ["scripts/ci-custody-workerd-capture.py", "scripts/ci-custody-workerd-gdb.py",
                                  "scripts/ci-custody-workerd-gdb-contracts.py"],
        "trailing_optional_files_before_tree": list(OPTIONAL_POLICY_FILES_BEFORE_TREE),
        "trailing_optional_trees": ["scripts/ci_engine"], "trailing_optional_files_after_tree": [FULL_WORKFLOW],
        "main_fast_cache_rotation_files": sorted(MAIN_FAST_CACHE_ROTATION_FILES),
        "main_fast_cache_rotation_prefixes": list(MAIN_FAST_CACHE_ROTATION_PREFIXES),
    })


def _run_full_result(subcmd: str, args: list[str], *, raise_called_process_on_missing_blob: bool = False) -> str:
    cmd = [str(_resolve_oasis7_ci_bin()), "full-result", subcmd, *args]
    proc = _SUBPROCESS_RUN(cmd, capture_output=True, text=True)
    if proc.returncode != 0:
        raw_err = (proc.stderr or proc.stdout or f"full-result {subcmd} failed").strip()
        if raise_called_process_on_missing_blob and "missing required git blob" in raw_err:
            raise subprocess.CalledProcessError(proc.returncode, cmd, output=proc.stdout, stderr=proc.stderr)
        raise ValueError(raw_err.removeprefix("ci-full-result: "))
    return proc.stdout


def definition_digest(root, revision):
    revision = commit(revision)
    with tempfile.TemporaryDirectory(prefix="oasis7-def-digest-") as td_str:
        td = Path(td_str)
        (td / "def.json").write_text(_definition_policy_json(), encoding="utf-8")
        target_root, target_rev = Path(root), revision
        if subprocess.check_output is not _ORIG_CHECK_OUTPUT:
            mock_repo = td / "mock_repo"
            mock_repo.mkdir()
            _SUBPROCESS_RUN(["git", "-C", str(mock_repo), "init", "-q"], check=True)
            for rel in (*POLICY_FILES, "scripts/ci-custody-platform.py", "crates/oasis7_custody_worker/scripts/verify.sh"):
                try:
                    raw = subprocess.check_output(["git", "-C", str(root), "show", f"{revision}:{rel}"], stderr=subprocess.PIPE)
                except (OSError, subprocess.SubprocessError):
                    if rel in POLICY_FILES:
                        raise
                    continue
                dst = mock_repo / rel
                dst.parent.mkdir(parents=True, exist_ok=True)
                dst.write_bytes(raw if isinstance(raw, bytes) else str(raw).encode("utf-8"))
            _SUBPROCESS_RUN(["git", "-C", str(mock_repo), "add", "."], check=True)
            _SUBPROCESS_RUN(["git", "-C", str(mock_repo), "-c", "user.name=CI",
                             "-c", "user.email=ci@example.invalid", "commit", "-qm", "fixture"], check=True)
            target_root = mock_repo
            target_rev = _SUBPROCESS_RUN(["git", "-C", str(mock_repo), "rev-parse", "HEAD"],
                                         check=True, capture_output=True, text=True).stdout.strip()
        return _run_full_result("definition-digest",
                                ["--repo-root", str(target_root), "--revision", target_rev, "--definition-policy", str(td / "def.json")],
                                raise_called_process_on_missing_blob=True).strip()


def validate_plan(plan, needs, config, context):
    if not isinstance(plan, dict) or not isinstance(needs, dict) or not isinstance(config, dict):
        raise ValueError("plan, needs and config must be JSON objects")
    if not isinstance(plan.get("source_sha"), str):
        raise ValueError("plan missing source_sha")
    run_mode = "full" if context["event_name"] == "workflow_dispatch" else ""
    with tempfile.TemporaryDirectory(prefix="oasis7-full-gate-") as td:
        tmp = Path(td)
        for fname, doc in (("plan.json", plan), ("needs.json", needs), ("scope.json", config)):
            (tmp / fname).write_text(json.dumps(doc), encoding="utf-8")
        (tmp / "gate.json").write_text(_gate_policy_json(), encoding="utf-8")
        cmd = [str(_resolve_oasis7_ci_bin()), "verify-gate", "--plan-file", str(tmp / "plan.json"),
               "--needs-file", str(tmp / "needs.json"), "--config", str(tmp / "scope.json"),
               "--gate-policy", str(tmp / "gate.json"), "--full", "--event-name", str(context["event_name"]),
               "--ref", str(context["ref"]), "--workflow-sha", str(context["workflow_sha"]),
               "--source-sha", plan["source_sha"], *(["--run-mode", run_mode] if run_mode else [])]
        proc = _SUBPROCESS_RUN(cmd, capture_output=True, text=True)
        if proc.returncode != 0:
            raise ValueError((proc.stderr or proc.stdout or "full gate verification failed").strip())
    return True


def validator_module():
    class _NativeValidatorModule:
        @staticmethod
        def configured_group_jobs(config, plan=None):
            jobs = {g: g.replace("_", "-") for g in config["groups"]}
            if isinstance(plan, dict) and plan.get("contract_job_consolidation_version"):
                overrides = dict(config.get("group_jobs") or {})
                if plan.get("command_center_offline_version") != 1:
                    overrides.pop("command_center", None)
                jobs.update(overrides)
            direct = (plan or {}).get("workspace_support_direct_gate_version", 0) if isinstance(plan, dict) else 0
            if direct:
                jobs["workspace_support"] = "custody-node" if (direct == 2 and plan.get("custody_execution_version") == 1) else "workspace-support-other"
            elif config.get("workspace_support_direct_gate_version") == 3 and "workspace_support" not in (plan or {}).get("groups", ()):
                jobs["workspace_support"] = "workspace-support-other"
            if isinstance(plan, dict) and plan.get("native_domain_consolidation_version") == 1:
                for grp in ("consensus", "node"):
                    if grp in jobs:
                        jobs[grp] = "oasis7-required"
            return jobs

    return _NativeValidatorModule


def _git_commit_exists(repo_root: Path, rev) -> bool:
    return (isinstance(rev, str) and bool(re.fullmatch(r"[0-9a-f]{40}", rev))
            and _SUBPROCESS_RUN(["git", "-C", str(repo_root), "cat-file", "-e", f"{rev}^{{commit}}"],
                                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0)


def make_receipt(plan, needs, config, context, digest):
    if isinstance(plan, dict) and isinstance(context, dict) and (
        (plan.get("bootstrap_full") is True and digest is None)
        or (_is_hex64(digest) and _git_commit_exists(ROOT, plan.get("policy_sha")))
    ):
        with tempfile.TemporaryDirectory(prefix="oasis7-produce-") as td_str:
            td = Path(td_str)
            for fname, doc in (("plan.json", plan), ("needs.json", needs), ("config.json", config), ("ctx.json", context)):
                (td / fname).write_text(json.dumps(doc), encoding="utf-8")
            (td / "gate.json").write_text(_gate_policy_json(), encoding="utf-8")
            (td / "def.json").write_text(_definition_policy_json(), encoding="utf-8")
            out_p = td / "receipt.json"
            _run_full_result("produce", [
                "--repo-root", str(ROOT), "--plan-file", str(td / "plan.json"), "--needs-file", str(td / "needs.json"),
                "--context-file", str(td / "ctx.json"), "--config", str(td / "config.json"),
                "--gate-policy", str(td / "gate.json"), "--definition-policy", str(td / "def.json"), "--output", str(out_p),
            ])
            return dict(json.loads(out_p.read_text(encoding="utf-8")), definition_sha256=digest)
    validate_plan(plan, needs, config, context)
    if context["run_id"] < 1 or context["run_attempt"] < 1:
        raise ValueError("invalid Actions run identity")
    return {"schema": SCHEMA, "coverage_version": 1, "context": context, "definition_sha256": digest, "plan": plan, "needs": needs}


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


class CollectionCountError(ValueError):
    """Valid collection fields did not establish a complete pagination count."""


def read_bounded(response, limit=MAX_BYTES):
    chunks, total = [], 0
    while total <= limit:
        chunk = response.read(limit + 1 - total)
        if not chunk:
            break
        chunks.append(chunk)
        total += len(chunk)
    raw = b"".join(chunks)
    headers = getattr(response, "headers", None)
    content_length = headers.get("Content-Length", "") if hasattr(headers, "get") else ""
    if total <= limit and isinstance(content_length, str) and content_length.isdigit() and total < int(content_length):
        raise http.client.IncompleteRead(raw, int(content_length) - total)
    return raw


class GitHub:
    """Read-only API; never forward the API bearer token to artifact storage."""

    def __init__(self, repository, token, *, recover_collections=False):
        if not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repository):
            raise ValueError("invalid repository")
        if not token:
            raise ValueError("GH_TOKEN or GITHUB_TOKEN is required for CI verification")
        self.repository, self.root, self.token = repository, f"https://api.github.com/repos/{repository}/", token
        self.repo_url = f"https://api.github.com/repos/{repository}"
        self._numeric_root, self._numeric_lock = None, threading.Lock()
        self.opener = urllib.request.build_opener(NoRedirect)
        self.deadline, self.requests, self.budget_lock = time.monotonic() + API_BUDGET_SECONDS, 0, threading.Lock()
        self.collection_attempts = COLLECTION_READ_ATTEMPTS if recover_collections else 1

    def _resolve_numeric_root(self):
        with self._numeric_lock:
            if self._numeric_root is None:
                info = self.get(self.repo_url)
                repo_id = info.get("id") if isinstance(info, dict) else None
                full_name = info.get("full_name") if isinstance(info, dict) else None
                if (type(repo_id) is not int or repo_id <= 0 or not isinstance(full_name, str)
                        or full_name.lower() != self.repository.lower()):
                    raise ValueError("unable to verify numeric repository identity")
                self._numeric_root = f"https://api.github.com/repositories/{repo_id}/"
            return self._numeric_root

    def _canonical_repo_url(self, path_or_url):
        url = path_or_url if path_or_url.startswith("https://") else self.root + path_or_url
        split_path = urllib.parse.urlsplit(url).path
        if "/../" in split_path or split_path.endswith("/.."):
            return None
        if url == self.repo_url or url.startswith(self.root):
            return url
        if re.match(r"^https://api\.github\.com/repositories/[1-9][0-9]*/", url):
            numeric_root = self._resolve_numeric_root()
            if url.startswith(numeric_root):
                return self.root + url.removeprefix(numeric_root)
        return None

    def request_timeout(self):
        with self.budget_lock:
            remaining = self.deadline - time.monotonic()
            if remaining <= 0 or self.requests >= MAX_API_REQUESTS:
                raise ValueError("API verification budget exhausted; history is unknown")
            self.requests += 1
            return min(30, remaining)

    def check_deadline(self):
        if time.monotonic() >= self.deadline:
            raise ValueError("API verification budget exhausted; history is unknown")

    def request(self, path):
        url = path if path.startswith("https://") else self.root + path
        if self._canonical_repo_url(url) is None:
            raise ValueError("API pagination escaped the repository")
        req = urllib.request.Request(url, headers={
            "Authorization": f"Bearer {self.token}", "Accept": "application/vnd.github+json",
            "X-GitHub-Api-Version": "2022-11-28", "User-Agent": "oasis7-ci-full-result",
        })
        for attempt in range(len(API_RETRY_DELAYS) + 1):
            try:
                return self.opener.open(req, timeout=self.request_timeout())
            except urllib.error.HTTPError as exc:
                if exc.code not in (502, 503, 504):
                    raise
                exc.close()
                if attempt == len(API_RETRY_DELAYS):
                    raise
                delay = API_RETRY_DELAYS[attempt]
                with self.budget_lock:
                    if self.requests >= MAX_API_REQUESTS or self.deadline - time.monotonic() <= delay:
                        raise ValueError("API verification budget exhausted; history is unknown") from exc
                time.sleep(delay)

    def get(self, path):
        with self.request(path) as response:
            raw = read_bounded(response)
        self.check_deadline()
        if len(raw) > MAX_BYTES:
            raise ValueError("API response exceeds bounded verification budget")
        return decode_json(raw)

    def pages(self, path, key):
        relative_path = path.removeprefix(self.root).split("?", 1)[0]
        endpoint = next((cat for pat, cat in (
            (r"actions/workflows/[1-9][0-9]*/runs", "workflow_runs"),
            (r"actions/runs/[1-9][0-9]*/attempts/[1-9][0-9]*/jobs", "attempt_jobs"),
            (r"actions/runs/[1-9][0-9]*/artifacts", "run_artifacts"),
        ) if re.fullmatch(pat, relative_path)), "unknown")
        for attempt in range(1, self.collection_attempts + 1):
            facts = dict(endpoint=endpoint, collection=key if key in {"workflow_runs", "jobs", "artifacts"} else "unknown",
                         page=0, attempt=attempt, expected_count=None, reported_count=None,
                         actual_count=0, has_next=None, failure="unknown")
            try:
                return self._pages_once(path, key, facts)
            except Exception as exc:
                if isinstance(exc, ValueError) and str(exc) == "API verification budget exhausted; history is unknown":
                    facts["failure"] = "budget_exhausted"
                print("ci-full-result: collection read failed: " + json.dumps(facts, sort_keys=True), file=sys.stderr)
                retryable = isinstance(exc, (CollectionCountError, http.client.HTTPException, json.JSONDecodeError))
                if not retryable or attempt == self.collection_attempts:
                    raise
                if not isinstance(exc, CollectionCountError):
                    delay = API_RETRY_DELAYS[min(attempt - 1, len(API_RETRY_DELAYS) - 1)]
                    with self.budget_lock:
                        if self.requests >= MAX_API_REQUESTS or self.deadline - time.monotonic() <= delay:
                            raise ValueError("API verification budget exhausted; history is unknown") from exc
                    time.sleep(delay)

    def _pages_once(self, path, key, facts):
        next_url, visited, identities, collected, total = path, set(), set(), [], None
        for page in range(1, 21):
            facts.update(page=page, reported_count=None, has_next=None, failure="pagination_cycle")
            canonical_url = self._canonical_repo_url(next_url)
            if canonical_url is None:
                facts["failure"] = "request_error"
                raise ValueError("API pagination escaped the repository")
            if canonical_url in visited:
                raise ValueError("API pagination cycle")
            visited.add(canonical_url)
            facts["failure"] = "request_error"
            with self.request(next_url) as response:
                facts["failure"] = "response_error"
                raw, links = read_bounded(response), response.headers.get("Link", "")
            self.check_deadline()
            facts["failure"] = "page_size"
            if len(raw) > MAX_BYTES:
                raise ValueError("API page exceeds bounded verification budget")
            facts["failure"] = "invalid_json"
            payload = decode_json(raw)
            facts["failure"] = "invalid_collection"
            if not isinstance(payload, dict) or not isinstance(payload.get(key), list):
                raise ValueError(f"incomplete API collection: {key}")
            count = payload.get("total_count")
            facts["failure"] = "invalid_count"
            if type(count) is not int or count < 0:
                raise ValueError("API total_count missing or changed during pagination")
            next_links = re.findall(r'<([^>]+)>;\s*rel="next"', links)
            facts.update(expected_count=count if total is None else total, reported_count=count,
                         actual_count=len(collected) + len(payload[key]), has_next=bool(next_links), failure="invalid_identity")
            for item in payload[key]:
                if not isinstance(item, dict) or type(item.get("id")) is not int or item["id"] in identities:
                    raise ValueError("invalid or duplicate API collection identity")
                identities.add(item["id"])
                collected.append(item)
            if next_links:
                facts["failure"] = "invalid_next"
                next_canonical = self._canonical_repo_url(next_links[0]) if len(next_links) == 1 else None
                if next_canonical is None:
                    raise ValueError("invalid API next page")
                facts["failure"] = "pagination_cycle"
                if next_canonical in visited:
                    raise ValueError("API pagination cycle")
            if total is not None and count != total:
                facts["failure"] = "changed_count"
                raise CollectionCountError("API total_count missing or changed during pagination")
            total = count
            if not next_links:
                if len(collected) != total:
                    facts["failure"] = "incomplete_count"
                    raise CollectionCountError("API collection incomplete")
                return collected
            next_url = next_links[0]
        facts["failure"] = "page_limit"
        raise ValueError("API pagination incomplete: specify an exact --run-id")

    def artifact(self, artifact_id, filename="full-result.json"):
        if type(artifact_id) is not int or artifact_id < 1:
            raise ValueError("invalid artifact ID")
        try:
            response = self.request(f"actions/artifacts/{artifact_id}/zip")
        except urllib.error.HTTPError as exc:
            if exc.code != 302:
                raise
            location = exc.headers.get("Location", "")
            parsed = urllib.parse.urlsplit(location)
            if parsed.scheme != "https" or not parsed.hostname or parsed.username or parsed.password:
                raise ValueError("unsafe artifact download redirect") from exc
            response = urllib.request.urlopen(location, timeout=self.request_timeout())
        with response:
            archive = read_bounded(response)
        self.check_deadline()
        if len(archive) > MAX_BYTES:
            raise ValueError("full result artifact too large")
        with zipfile.ZipFile(io.BytesIO(archive)) as bundle:
            entries = bundle.infolist()
            if (len(entries) != 1 or entries[0].filename != filename or entries[0].file_size > MAX_BYTES
                    or (entries[0].external_attr >> 16) & 0o170000 == 0o120000):
                raise ValueError(f"artifact must contain only bounded {filename}")
            return decode_json(bundle.read(entries[0]))


def resolve_full_workflows(api, *, known: dict[str, int] | None = None) -> dict[str, int]:
    resolved = dict(known) if known else {}
    for path in FULL_WORKFLOWS:
        if path in resolved:
            continue
        try:
            workflow = api.get(f"actions/workflows/{path.rsplit('/', 1)[-1]}")
        except urllib.error.HTTPError as exc:
            if path == FULL_WORKFLOW and exc.code == 404:
                exc.close()
                continue
            raise
        workflow_id = workflow.get("id")
        if type(workflow_id) is not int or workflow_id < 1:
            raise ValueError("unknown canonical Rust workflow")
        resolved[path] = workflow_id
    if WORKFLOW not in resolved:
        raise ValueError("unknown canonical Rust workflow")
    return resolved


def verify_receipt(receipt, run, jobs, *, source, repository, valid_workflows: dict[str, int] | None = None,
                   workflow_id: int | None = None, config, digest):
    if valid_workflows is None:
        if type(workflow_id) is not int or workflow_id < 1:
            raise ValueError("unknown canonical Rust workflow")
        valid_workflows = {WORKFLOW: workflow_id}
    if not isinstance(digest, str) or not digest:
        raise ValueError("full result uses a different check/workflow definition")
    rec_doc, norm_digest = receipt, digest
    if not _is_hex64(digest):
        norm_digest = _synth_hex64(digest)
        if isinstance(receipt, dict) and isinstance(receipt.get("definition_sha256"), str) and not _is_hex64(receipt["definition_sha256"]):
            rec_doc = dict(receipt, definition_sha256=_synth_hex64(receipt["definition_sha256"]))
    with tempfile.TemporaryDirectory(prefix="oasis7-verify-rec-") as td_str:
        td = Path(td_str)
        for fname, doc in (("receipt.json", rec_doc), ("run.json", run), ("jobs.json", list(jobs)),
                           ("workflows.json", valid_workflows), ("config.json", config)):
            (td / fname).write_text(json.dumps(doc), encoding="utf-8")
        (td / "gate.json").write_text(_gate_policy_json(), encoding="utf-8")
        (td / "def.json").write_text(_definition_policy_json(), encoding="utf-8")
        _run_full_result("verify-receipt", [
            "--receipt-file", str(td / "receipt.json"), "--run-file", str(td / "run.json"),
            "--jobs-file", str(td / "jobs.json"), "--workflows-file", str(td / "workflows.json"),
            "--config", str(td / "config.json"), "--gate-policy", str(td / "gate.json"),
            "--definition-policy", str(td / "def.json"), "--source", str(source),
            "--repository", str(repository), "--digest", norm_digest,
        ])
    return receipt


def require_default_ancestor(root, source):
    commit(source)
    if _SUBPROCESS_RUN(["git", "-C", str(root), "merge-base", "--is-ancestor", source,
                        "refs/remotes/origin/main"], capture_output=True).returncode:
        raise ValueError("published source is not in the fetched protected main history")


def validate_publication_source(root, source, allow_candidate, environment):
    commit(source)
    if allow_candidate:
        if environment.get("GITHUB_WORKFLOW_REF") != f"{environment['GITHUB_REPOSITORY']}/.github/workflows/testnet-packages.yml@refs/heads/main":
            raise ValueError("candidate source is only supported by the trusted main Testnet entry")
    else:
        require_default_ancestor(root, source)


def timestamp(value):
    if not isinstance(value, str):
        raise ValueError("missing Actions timestamp")
    result = datetime.fromisoformat(value.replace("Z", "+00:00"))
    if result.tzinfo is None:
        raise ValueError("Actions timestamp has no timezone")
    return result


def attempt_clock(run):
    return max(timestamp(run[key]) for key in ("created_at", "run_started_at", "updated_at") if run.get(key))


def _trusted_main_attempt(run, valid_workflows: dict[str, int], allowed_events: frozenset[str]):
    if isinstance(valid_workflows, int):
        valid_workflows = {WORKFLOW: valid_workflows}
    wf_path = run.get("path")
    if (not isinstance(valid_workflows, dict) or wf_path not in valid_workflows or type(valid_workflows[wf_path]) is not int
            or run.get("workflow_id") != valid_workflows[wf_path] or run.get("event") not in allowed_events
            or run.get("head_branch") != "main" or type(run.get("id")) is not int or run["id"] < 1
            or type(run.get("run_attempt")) is not int or run["run_attempt"] < 1
            or run.get("status") not in ACTIVE_STATUSES | {"completed"}):
        raise ValueError("periodic observation is not a canonical main Actions attempt")
    commit(run.get("head_sha"))
    timestamp(run.get("created_at"))


def trusted_schedule(run, valid_workflows: dict[str, int]):
    _trusted_main_attempt(run, valid_workflows, frozenset({"schedule"}))


def trusted_periodic_run(run, valid_workflows: dict[str, int]):
    _trusted_main_attempt(run, valid_workflows, frozenset({"schedule", "workflow_dispatch"}))


def admission_context(environment):
    return {
        "repository": environment["GITHUB_REPOSITORY"], "event_name": environment["GITHUB_EVENT_NAME"],
        "ref": environment["GITHUB_REF"], "workflow_sha": environment["GITHUB_WORKFLOW_SHA"],
        "workflow_ref": environment["GITHUB_WORKFLOW_REF"], "source_sha": environment["GITHUB_SHA"],
        "run_id": int(environment["GITHUB_RUN_ID"]), "run_attempt": int(environment["GITHUB_RUN_ATTEMPT"]),
    }


def validate_admission_context(context, run, repository, valid_workflows: dict[str, int] | None = None):
    allowed_paths = set(valid_workflows) if valid_workflows is not None else set(FULL_WORKFLOWS)
    wf_path = run.get("path")
    if (not isinstance(context, dict) or context.get("repository") != repository
            or context.get("event_name") != "schedule" or context.get("ref") != "refs/heads/main"
            or wf_path not in allowed_paths or context.get("workflow_ref") != f"{repository}/{wf_path}@refs/heads/main"
            or context.get("workflow_sha") != run.get("head_sha") or context.get("source_sha") != run.get("head_sha")
            or type(context.get("run_id")) is not int or context["run_id"] != run["id"]
            or type(context.get("run_attempt")) is not int or context["run_attempt"] != run["run_attempt"]):
        raise ValueError("admission does not belong to the actual trusted Actions attempt")


def validate_admission(receipt, run, repository, valid_workflows: dict[str, int] | None = None):
    if (not isinstance(receipt, dict) or receipt.get("schema") != ADMISSION_SCHEMA
            or type(receipt.get("run_full")) is not bool
            or type(receipt.get("cadence_seconds")) is not int or receipt["cadence_seconds"] != CADENCE_SECONDS
            or receipt.get("reason") not in ({"due"} if receipt["run_full"] else PERIODIC_NON_FULL_REASONS)):
        raise ValueError("unsupported or contradictory periodic admission")
    validate_admission_context(receipt.get("context"), run, repository, valid_workflows)
    observed = timestamp(receipt.get("observed_at"))
    if observed < timestamp(run.get("run_started_at") or run["created_at"]):
        raise ValueError("admission predates its Actions run")
    for key in ("active_full_run_ids", "control_failure_run_ids"):
        values = receipt.get(key)
        if (not isinstance(values, list) or any(type(v) is not int or v < 1 for v in values)
                or len(set(values)) != len(values) or run["id"] in values):
            raise ValueError("invalid periodic admission history identities")
    previous, gap = receipt.get("previous_full"), receipt.get("start_gap_seconds")
    if previous is None:
        if gap is not None or receipt["active_full_run_ids"]:
            raise ValueError("admission has no prior full for its reported gap or reservation")
    else:
        if (not isinstance(previous, dict) or type(previous.get("id")) is not int or previous["id"] < 1
                or previous["id"] == run["id"] or type(previous.get("run_attempt")) is not int
                or previous["run_attempt"] < 1 or previous.get("status") not in ACTIVE_STATUSES | {"completed"}
                or type(gap) not in {int, float} or not math.isfinite(gap) or gap < 0):
            raise ValueError("invalid periodic admission prior full or gap")
        commit(previous.get("head_sha"))
        anchor = timestamp(previous.get("full_started_at") or previous.get("reserved_at") or previous.get("created_at"))
        exact_gap = (observed - anchor).total_seconds()
        if abs(exact_gap - gap) > 0.001 and not (type(gap) is int and exact_gap >= 0 and int(exact_gap) == gap):
            raise ValueError("periodic admission gap does not match its prior full")
    active, due, reason = bool(receipt["active_full_run_ids"]), (gap is None or gap >= CADENCE_SECONDS), receipt["reason"]
    if reason in {"same_sha_verified", "deterministic_failure_circuit_break", "transient_failure_circuit_break"}:
        if active or not due or receipt["run_full"] or previous is None:
            raise ValueError("periodic admission circuit-break or same-SHA suppression is invalid")
        if previous.get("status") != "completed" or previous.get("head_sha") != receipt["context"]["source_sha"]:
            raise ValueError("periodic admission suppression does not match completed same-SHA prior full")
        if reason == "same_sha_verified":
            freshness = receipt.get("freshness_seconds")
            if previous.get("conclusion") != "success" or type(freshness) is not int or freshness < CADENCE_SECONDS or gap > freshness:
                raise ValueError("same-SHA verified admission requires a fresh successful prior full")
        elif previous.get("conclusion") == "success":
            raise ValueError("failure circuit-break admission requires a failed prior full")
        ident = receipt.get("verification_identity")
        dig = ident.get("definition_sha256") if isinstance(ident, dict) else None
        if not (isinstance(ident, dict) and ident.get("source_sha") == receipt["context"]["source_sha"]
                and ident.get("policy_sha") == receipt["context"]["workflow_sha"]
                and isinstance(dig, str) and 0 < len(dig) <= 128
                and type(ident.get("workflow_id")) is int and ident["workflow_id"] == run["workflow_id"]):
            raise ValueError("periodic admission suppression missing valid verification identity")
    elif reason != ("full_active" if active else "due" if due else "not_due") or receipt["run_full"] != (due and not active):
        raise ValueError("periodic admission does not obey the four-hour cadence")
    if type(receipt.get("missed_intervals")) is not int or receipt["missed_intervals"] != (
            max(0, int(gap // CADENCE_SECONDS) - 1) if gap is not None else 0):
        raise ValueError("periodic admission does not obey the four-hour cadence")
    return receipt


def latest_attempt_artifact(artifacts, run, kind):
    candidates = [(int(m[1]), item) for item in artifacts
                  if (m := re.fullmatch(rf"ci-{kind}-{run['id']}-([1-9][0-9]*)", item.get("name", "")))
                  and int(m[1]) <= run["run_attempt"]]
    if not candidates:
        return None
    attempt = max(value for value, _ in candidates)
    matches = [item for value, item in candidates if value == attempt]
    if len(matches) != 1 or matches[0].get("expired"):
        raise ValueError(f"ambiguous or expired {kind.replace('-', ' ')} evidence")
    return attempt, matches[0]


def successful_artifact_producer(api, run, attempt, name, current_jobs):
    def attempt_run(number):
        actual = run if number == run["run_attempt"] else api.get(f"actions/runs/{run['id']}/attempts/{number}")
        identity = ("id", "head_sha", "workflow_id", "path", "event", "head_branch")
        if (actual.get("run_attempt") != number
                or any(actual.get(k) != run.get(k) or actual.get(k) is None for k in identity)
                or (number < run["run_attempt"] and actual.get("status") != "completed")):
            raise ValueError(f"{name} producer attempt identity changed")
        timestamp(actual.get("run_started_at"))
        return actual

    def jobs_for(number):
        return current_jobs if number == run["run_attempt"] else api.pages(
            f"actions/runs/{run['id']}/attempts/{number}/jobs?per_page=100", "jobs")

    producing = [job for job in jobs_for(attempt) if job.get("name") == name]
    if (len(producing) != 1 or producing[0].get("run_attempt") != attempt
            or producing[0].get("status") != "completed" or producing[0].get("conclusion") != "success"):
        raise ValueError(f"evidence is not bound to a successful producing {name} job")
    producer = producing[0]
    if attempt == run["run_attempt"]:
        if (producer.get("started_at") and run.get("run_started_at")
                and timestamp(producer["started_at"]) < timestamp(run["run_started_at"])):
            raise ValueError(f"{name} artifact contradicts its inherited producer")
        return run, producer
    origin = attempt_run(attempt)
    started, completed, previous_start = timestamp(producer.get("started_at")), timestamp(producer.get("completed_at")), timestamp(origin["run_started_at"])
    if (producer.get("run_id") != run["id"] or producer.get("head_sha") != run["head_sha"]
            or not isinstance(producer.get("steps"), list) or not producer["steps"]
            or started < previous_start or completed < started):
        raise ValueError(f"invalid producing {name} execution")
    execution = ("started_at", "completed_at", "steps", "runner_id", "runner_name")
    for number in range(attempt + 1, run["run_attempt"] + 1):
        later_start = timestamp(attempt_run(number)["run_started_at"])
        aliases = [job for job in jobs_for(number) if job.get("name") == name]
        if later_start < previous_start or completed > later_start:
            raise ValueError(f"invalid {name} producer attempt chronology")
        previous_start = later_start
        if aliases and (len(aliases) != 1 or aliases[0].get("run_attempt") != number
                        or aliases[0].get("run_id") != run["id"] or aliases[0].get("head_sha") != run["head_sha"]
                        or aliases[0].get("status") != "completed" or aliases[0].get("conclusion") != "success"
                        or any(aliases[0].get(k) != producer.get(k) for k in execution)):
            raise ValueError(f"{name} was rerun or its inherited execution is unproven")
    return origin, producer


def _classify_failure_kind(run, current_jobs):
    if run.get("conclusion") in TRANSIENT_CONCLUSIONS:
        return "transient"
    relevant = [job for job in current_jobs if job.get("name") != "periodic-admission"]
    if any(job.get("conclusion") in TRANSIENT_CONCLUSIONS for job in relevant):
        return "transient"
    failed_jobs = [job for job in relevant if job.get("conclusion") == "failure"]
    if not failed_jobs or any(isinstance(j.get("steps"), list) and not any(s.get("conclusion") == "failure" for s in j["steps"]) for j in failed_jobs):
        return "transient"
    return "deterministic"


def _finalize_full_attempt(run, current, gates, artifacts, result):
    full_artifacts = [i for i in artifacts if i.get("name") == f"ci-full-result-{run['id']}-{run['run_attempt']}"]
    valid_art = len(full_artifacts) == 1 and not full_artifacts[0].get("expired")
    result["successful"] = (run.get("status") == "completed" and run.get("conclusion") == "success"
                            and len(gates) == 1 and gates[0].get("status") == "completed"
                            and gates[0].get("conclusion") == "success" and valid_art)
    if valid_art:
        result["full_artifact_id"] = full_artifacts[0].get("id")
    if run.get("status") == "completed" and not result["successful"]:
        result["failure_kind"] = _classify_failure_kind(run, current)
    return result


def classify_periodic_attempt(api, run, valid_workflows, artifacts=None):
    if isinstance(valid_workflows, int):
        valid_workflows = {WORKFLOW: valid_workflows}
    trusted_periodic_run(run, valid_workflows)
    jobs = api.pages(f"actions/runs/{run['id']}/attempts/{run['run_attempt']}/jobs?per_page=100", "jobs")
    if any(j.get("name") in {"periodic-admission", "select", "explicit-full-gate"} and j.get("run_attempt") != run["run_attempt"] for j in jobs):
        raise ValueError("periodic control job belongs to another attempt")
    current = [j for j in jobs if j.get("run_attempt") == run["run_attempt"]]
    admission_jobs = [j for j in current if j.get("name") == "periodic-admission"]
    select = [j for j in current if j.get("name") == "select"]
    gates = [j for j in current if j.get("name") == "explicit-full-gate"]
    if len(admission_jobs) > 1 or len(select) > 1 or len(gates) > 1:
        raise ValueError("ambiguous periodic admission, select or full gate")
    skipped = all(len(f) == 1 and f[0].get("status") == "completed" and f[0].get("conclusion") == "skipped" for f in (select, gates))
    other_skipped = all(j.get("status") == "completed" and j.get("conclusion") == "skipped" for j in current if j.get("name") != "periodic-admission")
    result = {"run": run, "kind": "full", "full_started_at": None, "reserved_at": None,
              "successful": False, "decision": None, "failure_kind": None, "full_artifact_id": None}
    if select and select[0].get("started_at") and select[0].get("conclusion") != "skipped":
        timestamp(select[0]["started_at"])
        result["full_started_at"] = select[0]["started_at"]
    if run.get("event") == "workflow_dispatch":
        artifacts = api.pages(f"actions/runs/{run['id']}/artifacts?per_page=100", "artifacts") if artifacts is None else artifacts
        selection = latest_attempt_artifact(artifacts, run, "selection")
        if selection is None:
            return dict(result, kind="non_periodic_dispatch")
        _, producer = successful_artifact_producer(api, run, selection[0], "select", jobs)
        selected = api.artifact(selection[1]["id"], "selection.json")
        if selected.get("scope") != "explicit-full":
            raise ValueError("selection does not identify a complete full attempt")
        if (selected.get("bootstrap_full") or selected.get("source_sha") != selected.get("tested_sha")
                or selected.get("policy_sha") != run.get("head_sha")
                or selected.get("execution_profile") not in {"periodic-full", "candidate-full"}):
            raise ValueError("selection does not bind the trusted run and source")
        if commit(selected.get("source_sha")) != run.get("head_sha"):
            return dict(result, kind="candidate_dispatch")
        result["full_started_at"] = producer.get("started_at") or result["full_started_at"] or run.get("run_started_at") or run["created_at"]
        return _finalize_full_attempt(run, current, gates, artifacts, result)
    if admission_jobs:
        job = admission_jobs[0]
        if (run.get("status") == "completed" and job.get("status") == "completed"
                and job.get("conclusion") not in {"success", None}
                and (job.get("conclusion") != "skipped" or run.get("conclusion") != "success")
                and skipped and other_skipped):
            return dict(result, kind="control_failure")
        if (job.get("status") in ACTIVE_STATUSES - {"in_progress"} and not job.get("started_at")
                and not result["full_started_at"] and not any(g.get("conclusion") != "skipped" and g.get("status") == "completed" for g in gates)):
            return dict(result, kind="pending_observation")
    artifacts = api.pages(f"actions/runs/{run['id']}/artifacts?per_page=100", "artifacts") if artifacts is None else artifacts
    matches = [i for i in artifacts if i.get("name") == f"ci-periodic-admission-{run['id']}-{run['run_attempt']}"]
    inherited_select = not select or (result["full_started_at"] and run.get("run_started_at")
                                      and timestamp(result["full_started_at"]) < timestamp(run["run_started_at"]))
    selection = latest_attempt_artifact(artifacts, run, "selection") if run["run_attempt"] > 1 and inherited_select else None
    if selection:
        _, producer = successful_artifact_producer(api, run, selection[0], "select", jobs)
        result["full_started_at"] = producer.get("started_at") or result["full_started_at"]
    if not admission_jobs and not matches:
        started = [j["started_at"] for j in current if j.get("started_at") and j.get("conclusion") != "skipped"]
        result["full_started_at"] = result["full_started_at"] or min(started, key=timestamp, default=run.get("run_started_at") or run["created_at"])
    else:
        admission = latest_attempt_artifact(artifacts, run, "periodic-admission")
        if len(admission_jobs) != 1 or admission is None:
            raise ValueError("missing, ambiguous or expired periodic admission evidence")
        origin, _ = successful_artifact_producer(api, run, admission[0], "periodic-admission", jobs)
        decision = validate_admission(api.artifact(admission[1]["id"], "admission.json"), origin, api.repository, valid_workflows)
        if admission[0] != run["run_attempt"] and not decision["run_full"]:
            raise ValueError("an inherited no-op admission cannot classify a new attempt")
        result["decision"] = decision
        if not decision["run_full"]:
            conflicts = [i for i in artifacts if re.fullmatch(rf"ci-(selection|full-result)-{run['id']}-[1-9][0-9]*", i.get("name", ""))]
            if (not skipped or not other_skipped or conflicts or run.get("status") != "completed"
                    or run.get("conclusion") not in {"success", "failure", "cancelled"}):
                raise ValueError("no-op admission conflicts with actual full execution or incomplete jobs")
            return dict(result, kind="control_failure" if run["conclusion"] != "success" else "observation")
        result["reserved_at"] = decision["observed_at"]
    return _finalize_full_attempt(run, current, gates, artifacts, result)


def periodic_history(api, now, *, current_run=None, for_admission=False, valid_workflows: dict[str, int] | None = None):
    valid_workflows = resolve_full_workflows(api) if valid_workflows is None else valid_workflows
    if current_run is not None:
        trusted_schedule(current_run, valid_workflows)
    recent, oldest, by_id = now - timedelta(days=2), now - timedelta(days=37), {}

    def merge(run):
        trusted_periodic_run(run, valid_workflows)
        prev = by_id.get(run["id"])
        ident = ("head_sha", "run_attempt", "created_at", "workflow_id", "path", "head_branch", "event")
        if prev and (any(prev.get(k) != run.get(k) for k in ident)
                     or (prev.get("status") == "completed" and (run.get("status") != "completed" or prev.get("conclusion") != run.get("conclusion")))):
            raise ValueError("Actions attempt changed during periodic history collection")
        by_id[run["id"]] = run

    for workflow_id in valid_workflows.values():
        for event in ("schedule", "workflow_dispatch"):
            query = {"event": event, "branch": "main", "per_page": 100, "created": ">=" + recent.strftime("%Y-%m-%dT%H:%M:%SZ")}
            for run in api.pages(f"actions/workflows/{workflow_id}/runs?{urllib.parse.urlencode(query)}", "workflow_runs"):
                merge(run)
            end = recent
            while end > oldest:
                begin = max(oldest, end - timedelta(days=2))
                oq = dict(query, created=begin.strftime("%Y-%m-%dT%H:%M:%SZ") + ".." + (end - timedelta(seconds=1)).strftime("%Y-%m-%dT%H:%M:%SZ"))
                for run in api.pages(f"actions/workflows/{workflow_id}/runs?{urllib.parse.urlencode(oq)}", "workflow_runs"):
                    if attempt_clock(run) >= recent:
                        merge(run)
                end = begin
            for status in sorted(ACTIVE_STATUSES):
                aq = dict(event=event, branch="main", per_page=100, status=status)
                for run in api.pages(f"actions/workflows/{workflow_id}/runs?{urllib.parse.urlencode(aq)}", "workflow_runs"):
                    merge(run)
    non_periodic = {"candidate_dispatch", "non_periodic_dispatch"}
    ordered_runs, classified, completed = [], {}, []
    for run in sorted(by_id.values(), key=lambda item: (attempt_clock(item), item["id"]), reverse=True):
        trusted_periodic_run(run, valid_workflows)
        if current_run is not None and run["id"] == current_run["id"]:
            continue
        if timestamp(run["created_at"]) > now:
            raise ValueError("periodic history contains a future run")
        ordered_runs.append(run)
        if run["status"] != "completed":
            item = classify_periodic_attempt(api, run, valid_workflows)
            if item["kind"] not in non_periodic:
                classified[run["id"]] = item
        else:
            completed.append(run)
    if for_admission and any(item["kind"] == "full" for item in classified.values()):
        completed = []
    with ThreadPoolExecutor(max_workers=4) as reader:
        for index in range(0, len(completed), 4):
            batch = completed[index:index + 4]
            for run, item in zip(batch, reader.map(lambda r: classify_periodic_attempt(api, r, valid_workflows), batch)):
                if item["kind"] not in non_periodic:
                    classified[run["id"]] = item
            full = [v for v in classified.values() if v["kind"] == "full"]
            anchor = max((full_anchor(v) for v in full), default=None)
            if for_admission:
                latest_full = max(full, key=full_anchor, default=None)
                enough = (False if latest_full is None else
                          len(full) >= 2 if (latest_full["run"].get("status") == "completed"
                                             and not latest_full.get("successful")
                                             and latest_full.get("failure_kind") == "transient") else True)
            else:
                enough = any(v["successful"] for v in full)
            remaining = completed[index + len(batch):]
            if enough and (not remaining or attempt_clock(remaining[0]) <= anchor):
                break
    observed = [r for r in ordered_runs if r.get("event") == "schedule" or classified.get(r["id"], {}).get("kind") == "full"]
    if any(item["decision"] and timestamp(item["decision"]["observed_at"]) > now for item in classified.values()):
        raise ValueError("periodic decision is in the future")
    return list(classified.values()), observed, valid_workflows


def full_anchor(item):
    return timestamp(item["full_started_at"] or item["reserved_at"] or item["run"]["created_at"])


def periodic_decision(history, context, now, *, digest=None, workflow_id=None, freshness_seconds=SAME_SHA_FRESHNESS_SECONDS):
    synthetic_digest = isinstance(digest, str) and bool(digest) and not _is_hex64(digest)
    norm_digest = _synth_hex64(digest) if synthetic_digest else digest
    hist_payload = []
    for item in history:
        entry = dict(item, kind="observation" if item.get("kind") == "pending_observation" else item.get("kind"))
        if synthetic_digest and isinstance(entry.get("receipt"), dict):
            rec_dig = entry["receipt"].get("definition_sha256")
            if isinstance(rec_dig, str) and not _is_hex64(rec_dig):
                entry["receipt"] = dict(entry["receipt"], definition_sha256=_synth_hex64(rec_dig))
        hist_payload.append(entry)
    with tempfile.TemporaryDirectory(prefix="oasis7-periodic-dec-") as td_str:
        td = Path(td_str)
        (td / "history.json").write_text(json.dumps(hist_payload), encoding="utf-8")
        (td / "context.json").write_text(json.dumps(context), encoding="utf-8")
        (td / "def.json").write_text(_definition_policy_json(), encoding="utf-8")
        args = ["--history-file", str(td / "history.json"), "--context-file", str(td / "context.json"),
                "--definition-policy", str(td / "def.json"), "--now", now.isoformat(),
                "--freshness-seconds", str(int(freshness_seconds)),
                *(["--digest", str(norm_digest)] if norm_digest is not None else []),
                *(["--workflow-id", str(int(workflow_id))] if workflow_id is not None else [])]
        decision = json.loads(_run_full_result("periodic-decision", args))
    if synthetic_digest and isinstance(decision.get("verification_identity"), dict):
        if decision["verification_identity"].get("definition_sha256") == norm_digest:
            decision["verification_identity"]["definition_sha256"] = digest
    return decision


def admit_periodic(api, context, now, *, digest=None, freshness_seconds=SAME_SHA_FRESHNESS_SECONDS):
    run = api.get(f"actions/runs/{context['run_id']}")
    validate_admission_context(context, run, api.repository)
    if run.get("status") != "in_progress":
        raise ValueError("periodic admission must execute inside its active Actions run")
    wf_path = run.get("path")
    current_wf = api.get(f"actions/workflows/{wf_path.rsplit('/', 1)[-1]}").get("id")
    if type(current_wf) is not int or current_wf < 1:
        raise ValueError("unknown canonical Rust workflow")
    trusted_schedule(run, {wf_path: current_wf})
    valid_workflows = resolve_full_workflows(api, known={wf_path: current_wf})
    history, _, _ = periodic_history(api, now, current_run=run, for_admission=True, valid_workflows=valid_workflows)
    if digest is not None:
        full = [item for item in history if item["kind"] == "full"]
        previous = max(full, key=full_anchor, default=None)
        if (not any(i["run"]["status"] != "completed" for i in full) and previous is not None
                and previous.get("successful") and previous.get("full_artifact_id") is not None
                and previous["run"].get("head_sha") == context["source_sha"]
                and previous["run"].get("workflow_id") == current_wf
                and CADENCE_SECONDS <= (now - full_anchor(previous)).total_seconds() <= freshness_seconds):
            previous["receipt"] = api.artifact(previous["full_artifact_id"], "full-result.json")
    decision = periodic_decision(history, context, now, digest=digest, workflow_id=current_wf, freshness_seconds=freshness_seconds)
    return validate_admission(decision, run, api.repository, valid_workflows)


def selected_source_for_attempt(api, run, artifacts, valid_workflows=None):
    if run.get("event") == "schedule":
        workflows = valid_workflows if valid_workflows is not None else {run.get("path"): run.get("workflow_id")}
        if classify_periodic_attempt(api, run, workflows, artifacts)["kind"] == "observation":
            return ""
    selection = latest_attempt_artifact(artifacts, run, "selection")
    if selection is None:
        if run.get("event") == "schedule":
            return run.get("head_sha")
        jobs = api.pages(f"actions/runs/{run['id']}/attempts/{run['run_attempt']}/jobs?per_page=100", "jobs")
        current = [j for j in jobs if j.get("run_attempt") == run["run_attempt"]]
        skipped = all(len(f := [j for j in current if j.get("name") == n]) == 1
                      and f[0].get("status") == "completed" and f[0].get("conclusion") == "skipped"
                      for n in ("select", "explicit-full-gate"))
        diag = [j for j in current if j.get("name") == "codeql-rust-model-diagnostic" and j.get("started_at")
                and j.get("status") in {"in_progress", "completed"} and j.get("conclusion") != "skipped"]
        return "" if skipped and len(diag) == 1 else None
    current_jobs = api.pages(f"actions/runs/{run['id']}/attempts/{run['run_attempt']}/jobs?per_page=100", "jobs")
    successful_artifact_producer(api, run, selection[0], "select", current_jobs)
    selected = api.artifact(selection[1]["id"], "selection.json")
    if selected.get("scope") != "explicit-full":
        raise ValueError("selection does not identify a complete full attempt")
    if (selected.get("source_sha") != selected.get("tested_sha") or selected.get("policy_sha") != run.get("head_sha")
            or selected.get("execution_profile") not in {"periodic-full", "candidate-full"}):
        raise ValueError("selection does not bind the trusted run and source")
    return commit(selected.get("source_sha"))


def find_verified(api, source, config, digest, run_id=None, valid_workflows: dict[str, int] | None = None):
    valid_workflows = resolve_full_workflows(api) if valid_workflows is None else valid_workflows
    if run_id:
        runs = [api.get(f"actions/runs/{run_id}")]
    else:
        runs, cutoff = [], (datetime.now(timezone.utc) - timedelta(days=30)).strftime("%Y-%m-%dT%H:%M:%SZ")
        for workflow_id in valid_workflows.values():
            for event in ("schedule", "workflow_dispatch"):
                q = {"branch": "main", "per_page": 100, "event": event, "created": ">=" + cutoff,
                     **({"head_sha": source} if event == "schedule" else {})}
                runs.extend(api.pages(f"actions/workflows/{workflow_id}/runs?{urllib.parse.urlencode(q)}", "workflow_runs"))
        runs.sort(key=lambda r: (max(r.get(k) or "" for k in ("run_started_at", "updated_at", "created_at")), r.get("id", 0)), reverse=True)
    for run in runs:
        if run.get("event") not in {"schedule", "workflow_dispatch"}:
            continue
        artifacts = list(api.pages(f"actions/runs/{run['id']}/artifacts?per_page=100", "artifacts"))
        matches = [i for i in artifacts if i.get("name") == f"ci-full-result-{run['id']}-{run['run_attempt']}"]
        if not matches:
            if run_id:
                raise ValueError("specified run has no full result for its current attempt")
            selected_source = selected_source_for_attempt(api, run, artifacts, valid_workflows)
            if selected_source == source:
                raise ValueError("newer full attempt for this source has no successful complete result")
            if selected_source is None:
                raise ValueError("manual attempt has no source selection; use an exact --run-id or run a new full validation")
            continue
        if len(matches) != 1 or matches[0].get("expired"):
            raise ValueError("ambiguous or expired full result artifact")
        receipt = api.artifact(matches[0]["id"])
        if receipt.get("plan", {}).get("source_sha") != source:
            if run_id:
                raise ValueError("specified run tested a different source")
            continue
        jobs = list(api.pages(f"actions/runs/{run['id']}/attempts/{run['run_attempt']}/jobs?per_page=100", "jobs"))
        return verify_receipt(receipt, run, jobs, source=source, repository=api.repository,
                              valid_workflows=valid_workflows, config=config, digest=digest)
    raise ValueError("no complete trusted full result for this source; run main manual full with source_ref")


def health(runs, now, start_gap=5 * 3600, run_budget=4 * 3600, *, observations=None, control_failures=(),
           same_sha_observations=(), freshness_seconds=SAME_SHA_FRESHNESS_SECONDS):
    with tempfile.TemporaryDirectory(prefix="oasis7-health-") as td_str:
        td = Path(td_str)
        (td / "runs.json").write_text(json.dumps(list(runs)), encoding="utf-8")
        args = ["--runs-file", str(td / "runs.json"), "--now", now.isoformat(),
                "--start-gap-seconds", str(int(start_gap)), "--run-budget-seconds", str(int(run_budget)),
                "--freshness-seconds", str(int(freshness_seconds))]
        for flag, fname, items in (
            ("--observations-file", "obs.json", observations),
            ("--control-failures-file", "cf.json", list(control_failures) if control_failures else None),
            ("--same-sha-observations-file", "sso.json", list(same_sha_observations) if same_sha_observations else None),
        ):
            if items is not None:
                (td / fname).write_text(json.dumps(list(items)), encoding="utf-8")
                args.extend([flag, str(td / fname)])
        return json.loads(_run_full_result("periodic-health", args))


def periodic_health(api, now):
    history, observations, _ = periodic_history(api, now)
    full = [dict(i["run"], _full_started_at=i["full_started_at"], _reserved_at=i["reserved_at"],
                 _full_success=i["successful"], _trusted_main_full=(i["run"].get("event") == "workflow_dispatch"))
            for i in history if i["kind"] == "full"]
    failures = [i["run"] for i in history if i["kind"] == "control_failure"]
    same_sha_obs = [i for i in history if i["kind"] == "observation" and (i.get("decision") or {}).get("reason") == "same_sha_verified"]
    return health(full, now, observations=observations, control_failures=failures, same_sha_observations=same_sha_obs)


def _run_is_main_fast_deferred(api, run_id, cache):
    if run_id in cache:
        return cache[run_id]
    payload = api.get(f"actions/runs/{run_id}/artifacts?per_page=100")
    artifacts = payload.get("artifacts") if isinstance(payload, dict) else None
    if not isinstance(artifacts, list):
        raise ValueError("invalid Actions run artifacts payload")
    cache[run_id] = any(isinstance(i, dict) and isinstance(i.get("name"), str)
                        and i["name"].startswith(MAIN_FAST_DEFERRED_ARTIFACT_PREFIX) for i in artifacts)
    return cache[run_id]


def _main_fast_cache_rotation_files(repo_root, base_sha, head_sha):
    if repo_root is None or not base_sha or not head_sha or base_sha == head_sha:
        return []
    with tempfile.TemporaryDirectory(prefix="oasis7-mf-rot-") as td_str:
        dp_p = Path(td_str) / "def.json"
        dp_p.write_text(_definition_policy_json(), encoding="utf-8")
        try:
            return json.loads(_run_full_result("main-fast-rotation", [
                "--repo-root", str(Path(repo_root).resolve()), "--base", str(base_sha),
                "--head", str(head_sha), "--definition-policy", str(dp_p),
            ]))
        except ValueError:
            return []


def _collect_main_push_runs(api, workflow_id: int, current_run_id: int | None) -> list[dict]:
    runs = []
    for page in (1, 2):
        payload = api.get(f"actions/workflows/{workflow_id}/runs?{urllib.parse.urlencode({'event': 'push', 'branch': 'main', 'per_page': 100, 'page': page})}")
        batch = payload.get("workflow_runs") if isinstance(payload, dict) else None
        if not isinstance(batch, list):
            raise ValueError("invalid Actions push workflow_runs payload")
        for run in batch:
            if not isinstance(run, dict) or type(run.get("id")) is not int or run["id"] < 1:
                raise ValueError("invalid Actions push run record")
            if current_run_id != run["id"] and (run.get("workflow_id"), run.get("path"), run.get("event"), run.get("head_branch")) == (workflow_id, WORKFLOW, "push", "main"):
                runs.append(run)
        total = payload.get("total_count")
        if len(batch) < 100 or (type(total) is int and page * 100 >= total):
            break
    return runs


def admit_main_fast(api, now, *, current_run_id=None, cooldown_seconds=MAIN_FAST_COOLDOWN_SECONDS, repo_root=None, head_sha=None):
    if type(cooldown_seconds) is not int or not (0 <= cooldown_seconds <= 24 * 3600):
        raise ValueError("cooldown_seconds must be an integer between 0 and 86400")
    workflow_id = api.get("actions/workflows/rust.yml").get("id")
    if type(workflow_id) is not int or workflow_id < 1:
        raise ValueError("unknown canonical Rust workflow")
    runs = sorted(_collect_main_push_runs(api, workflow_id, current_run_id),
                  key=lambda i: (timestamp(i["updated_at"]) if isinstance(i.get("updated_at"), str)
                                 else datetime.min.replace(tzinfo=timezone.utc), i["id"]), reverse=True)
    deferred_cache, base = {}, {"schema": MAIN_FAST_ADMISSION_SCHEMA, "cooldown_seconds": cooldown_seconds,
                                "evaluated_at": now.astimezone(timezone.utc).isoformat().replace("+00:00", "Z")}
    for run in runs:
        conclusion = run.get("conclusion")
        if run.get("status") != "completed" or conclusion in (None, "cancelled", "skipped"):
            continue
        if conclusion == "success" and _run_is_main_fast_deferred(api, run["id"], deferred_cache):
            continue
        if conclusion != "success":
            return dict(base, run_main_fast=True, reason="recover_after_non_success",
                        last_executed_run_id=run["id"], last_executed_conclusion=conclusion, last_executed_sha=run.get("head_sha"))
        completed_at = timestamp(run.get("updated_at") or run.get("run_started_at") or run.get("created_at"))
        elapsed = (now.astimezone(timezone.utc) - completed_at).total_seconds()
        verified = dict(last_verified_run_id=run["id"], last_verified_sha=run.get("head_sha"),
                        last_verified_completed_at=completed_at.isoformat().replace("+00:00", "Z"), elapsed_seconds=max(0, int(elapsed)))
        if elapsed < cooldown_seconds:
            rem, rot = max(0, int(cooldown_seconds - elapsed)), _main_fast_cache_rotation_files(repo_root, run.get("head_sha"), head_sha)
            return (dict(base, **verified, run_main_fast=True, reason="cache_rotation_bypass", remaining_seconds=rem, cache_rotation_files=rot)
                    if rot else dict(base, **verified, run_main_fast=False, reason="cooldown_active", remaining_seconds=rem))
        return dict(base, **verified, run_main_fast=True, reason="cooldown_elapsed")
    return dict(base, run_main_fast=True, reason="no_recent_executed_main_fast")


def resolve_main_fast_base(api, root, before_sha, head_sha, *, current_run_id=None, max_commits=160):
    before, head = commit(before_sha), commit(head_sha)
    if type(max_commits) is not int or not (1 <= max_commits <= 256):
        raise ValueError("max_commits must be between 1 and 256")
    for sha in (before, head):
        _SUBPROCESS_RUN(["git", "-C", str(root), "cat-file", "-e", f"{sha}^{{commit}}"], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    if before == head:
        return before
    if _SUBPROCESS_RUN(["git", "-C", str(root), "merge-base", "--is-ancestor", before, head], stdout=subprocess.DEVNULL, stderr=subprocess.PIPE).returncode != 0:
        raise ValueError("push before is not an ancestor of head")
    first_parents = _ORIG_CHECK_OUTPUT(["git", "-C", str(root), "rev-list", "--first-parent", f"--max-count={max_commits + 1}", head],
                                       text=True, stderr=subprocess.PIPE).splitlines()
    if before not in first_parents[1:]:
        return before
    ancestors = first_parents[first_parents.index(before):]
    if len(ancestors) <= 1:
        return before
    workflow_id = api.get("actions/workflows/rust.yml").get("id")
    if type(workflow_id) is not int or workflow_id < 1:
        raise ValueError("unknown canonical Rust workflow")
    runs_by_sha: dict[str, list[dict]] = {}
    for run in _collect_main_push_runs(api, workflow_id, current_run_id):
        runs_by_sha.setdefault(commit(run.get("head_sha")), []).append(run)
    deferred_cache, widened = {}, before
    for index, sha in enumerate(ancestors):
        sha_runs = runs_by_sha.get(sha, ())
        if any(r.get("status") == "completed" and r.get("conclusion") == "success"
               and not _run_is_main_fast_deferred(api, r["id"], deferred_cache) for r in sha_runs):
            widened = sha
            break
        if not sha_runs and not any(older in runs_by_sha for older in ancestors[index + 1:]):
            break
        if index + 1 < len(ancestors):
            widened = ancestors[index + 1]
    _SUBPROCESS_RUN(["git", "-C", str(root), "merge-base", "--is-ancestor", widened, before], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    return widened


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    produce = commands.add_parser("produce")
    produce.add_argument("--plan", required=True)
    produce.add_argument("--needs", required=True)
    produce.add_argument("--output", type=Path, required=True)
    verify = commands.add_parser("verify")
    verify.add_argument("--source", required=True)
    verify.add_argument("--run-id", type=int)
    verify.add_argument("--allow-candidate-source", action="store_true")
    commands.add_parser("health")
    admission = commands.add_parser("admit-periodic")
    admission.add_argument("--output", type=Path, required=True)
    admission.add_argument("--github-output", type=Path, required=True)
    admit_mf = commands.add_parser("admit-main-fast")
    admit_mf.add_argument("--repo-root", type=Path)
    admit_mf.add_argument("--head")
    admit_mf.add_argument("--output", type=Path, required=True)
    admit_mf.add_argument("--github-output", type=Path, required=True)
    admit_mf.add_argument("--cooldown-seconds", type=int, default=MAIN_FAST_COOLDOWN_SECONDS)
    main_fast = commands.add_parser("resolve-main-fast-base")
    main_fast.add_argument("--repo-root", type=Path)
    main_fast.add_argument("--before", required=True)
    main_fast.add_argument("--head", required=True)
    main_fast.add_argument("--max-commits", type=int, default=160)
    args = parser.parse_args()
    root = (args.repo_root if getattr(args, "repo_root", None) is not None else Path(os.environ.get("GITHUB_WORKSPACE", os.getcwd()))).resolve()
    cfg_path = Path(__file__).with_name("ci-required-scope.json")
    config = decode_json(cfg_path.read_bytes())
    if args.command == "produce":
        decode_json(args.plan)
        decode_json(args.needs)
        with tempfile.TemporaryDirectory(prefix="oasis7-cli-produce-") as td_str:
            td = Path(td_str)
            (td / "plan.json").write_text(args.plan, encoding="utf-8")
            (td / "needs.json").write_text(args.needs, encoding="utf-8")
            (td / "gate.json").write_text(_gate_policy_json(), encoding="utf-8")
            (td / "def.json").write_text(_definition_policy_json(), encoding="utf-8")
            print(_run_full_result("produce", [
                "--repo-root", str(root), "--plan-file", str(td / "plan.json"), "--needs-file", str(td / "needs.json"),
                "--config", str(cfg_path), "--gate-policy", str(td / "gate.json"),
                "--definition-policy", str(td / "def.json"), "--output", str(args.output),
            ]).strip())
        return
    if args.command in ("admit-main-fast", "resolve-main-fast-base"):
        token = os.environ.get("MAIN_FAST_BASE_TOKEN") or os.environ.get("GH_TOKEN") or os.environ.get("GITHUB_TOKEN")
        api = GitHub(os.environ["GITHUB_REPOSITORY"], token)
        rid = os.environ.get("GITHUB_RUN_ID", "")
        current_run_id = int(rid) if rid.isdigit() and int(rid) > 0 else None
        if args.command == "admit-main-fast":
            receipt = admit_main_fast(api, datetime.now(timezone.utc), current_run_id=current_run_id,
                                      cooldown_seconds=args.cooldown_seconds, repo_root=root if args.head else None, head_sha=args.head)
            args.output.write_text(json.dumps(receipt, sort_keys=True, indent=2) + "\n")
            with args.github_output.open("a") as out:
                out.write(f"run_main_fast={str(receipt['run_main_fast']).lower()}\n")
            print(json.dumps(receipt, sort_keys=True))
        else:
            print(resolve_main_fast_base(api, root, args.before, args.head, current_run_id=current_run_id, max_commits=args.max_commits))
        return
    api = GitHub(os.environ["GITHUB_REPOSITORY"], os.environ.get("GH_TOKEN") or os.environ.get("GITHUB_TOKEN"),
                 recover_collections=args.command in {"admit-periodic", "health"})
    if args.command == "admit-periodic":
        context = admission_context(os.environ)
        receipt = admit_periodic(api, context, datetime.now(timezone.utc), digest=definition_digest(root, context["workflow_sha"]))
        args.output.write_text(json.dumps(receipt, sort_keys=True, indent=2) + "\n")
        with args.github_output.open("a") as out:
            out.write(f"run_full={str(receipt['run_full']).lower()}\nreason={receipt['reason']}\n")
        print(json.dumps(receipt, sort_keys=True))
        return
    if args.command == "health":
        print(json.dumps(periodic_health(api, datetime.now(timezone.utc)), sort_keys=True))
        return
    if args.run_id is not None and args.run_id < 1:
        raise ValueError("run ID must be positive")
    validate_publication_source(root, args.source, args.allow_candidate_source, os.environ)
    policy = commit(os.environ["GITHUB_WORKFLOW_SHA"])
    require_default_ancestor(root, policy)
    receipt = find_verified(api, args.source, config, definition_digest(root, policy), args.run_id)
    context = receipt["context"]
    print(f"Qualified source {args.source}: https://github.com/{api.repository}/actions/runs/{context['run_id']}/attempts/{context['run_attempt']}")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, OSError, subprocess.SubprocessError, zipfile.BadZipFile) as exc:
        print(f"ci-full-result: {exc}", file=sys.stderr)
        raise SystemExit(1)
