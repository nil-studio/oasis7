#!/usr/bin/env python3
"""Bind a complete CI result to its source, approved policy and Actions attempt."""
from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timedelta, timezone
import hashlib
import importlib.util
import io
import json
import math
import os
from pathlib import Path
import re
import subprocess
import sys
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
    "not_due",
    "full_active",
    "same_sha_verified",
    "deterministic_failure_circuit_break",
    "transient_failure_circuit_break",
})
MAIN_FAST_COOLDOWN_SECONDS = 2 * 3600
MAIN_FAST_DEFERRED_ARTIFACT_PREFIX = "ci-main-fast-deferred-"
MAIN_FAST_CACHE_ROTATION_FILES = frozenset({
    ".github/workflows/_reusable-rust-ordinary-builds.yml",
    "Cargo.lock",
    "Cargo.toml",
    "rust-toolchain",
    "rust-toolchain.toml",
    "scripts/ci-cache-archive.py",
    "scripts/ci-rust-cache-admission.py",
    "scripts/ci-rust-cache-toolchains.py",
    "scripts/ci-workspace-cache.py",
})
MAIN_FAST_CACHE_ROTATION_PREFIXES = (".cargo/",)
API_BUDGET_SECONDS = 120
MAX_API_REQUESTS = 800
API_RETRY_DELAYS = (0.5, 1.0)
COLLECTION_READ_ATTEMPTS = 3
ACTIVE_STATUSES = {"queued", "in_progress", "waiting", "pending", "requested"}
POLICY_FILES = (
    WORKFLOW,
    "scripts/ci-required-scope.json",
    "scripts/ci-tests.sh", "scripts/ci-test-artifacts.py",
    "scripts/ci-formal-process-suites.json",
    "scripts/ci_process_runner.py",
    "scripts/ci-full-result.py",
)
OPTIONAL_POLICY_FILES_BEFORE_TREE = (
    "scripts/plan-rust-required-scope.py",
    "scripts/ci-formal-plan.py",
    "scripts/ci-required-result.py",
    "scripts/ci-python-control-contracts.py",
    "scripts/run-ci-authority-python.py",
    "scripts/governance/ci_gate/trusted_baseline_contracts.py",
)
ROOT = Path(__file__).resolve().parent.parent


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


def definition_digest(root, revision):
    revision = commit(revision)

    def read(path):
        return subprocess.check_output(
            ["git", "-C", str(root), "show", f"{revision}:{path}"],
            stderr=subprocess.PIPE,
        )

    contents = {path: read(path) for path in POLICY_FILES}
    config = decode_json(contents["scripts/ci-required-scope.json"])
    if not isinstance(config, dict):
        raise ValueError("invalid trusted scope definition")
    if "custody_execution_version" in config:
        if type(config["custody_execution_version"]) is not int or config["custody_execution_version"] != 1:
            raise ValueError("invalid trusted custody execution definition")
        contents["scripts/ci-custody-platform.py"] = read("scripts/ci-custody-platform.py")
    if "custody_compile_proof_version" in config:
        if (type(config["custody_compile_proof_version"]) is not int
                or config["custody_compile_proof_version"] != 1
                or type(config.get("custody_execution_version")) is not int
                or config["custody_execution_version"] != 1
                or type(config.get("workspace_support_partition_version")) is not int
                or config["workspace_support_partition_version"] != 1):
            raise ValueError("invalid trusted custody compile proof definition")
        proof = "crates/oasis7_custody_worker/scripts/verify.sh"
        contents[proof] = read(proof)
    if "custody_policy_tests_version" in config:
        if (type(config["custody_policy_tests_version"]) is not int
                or config["custody_policy_tests_version"] != 1
                or type(config.get("custody_compile_proof_version")) is not int
                or config["custody_compile_proof_version"] != 1):
            raise ValueError("invalid trusted custody policy tests definition")
    if "custody_node_shards_version" in config:
        if (type(config["custody_node_shards_version"]) is not int
                or config["custody_node_shards_version"] != 2
                or type(config.get("custody_execution_version")) is not int
                or config["custody_execution_version"] != 1):
            raise ValueError("invalid trusted custody_node_shards_version definition")
    for capability in ("main_fast_range_recovery_version", "main_fast_coalesce_concurrency_version",
                       "draft_pr_heavy_ci_skip_version",
                       "ordinary_dynamic_partition_version",
                       "standalone_cargo_manifest_scope_version",
                       "ordinary_controls_in_rust_baseline_version",
                       "scoped_production_cfg_version",
                       "auxiliary_workflow_consolidation_version",
                       "command_center_offline_version"):
        if capability in config and (type(config[capability]) is not int or config[capability] != 1):
            raise ValueError(f"invalid trusted {capability} definition")
    if "command_center_offline_version" in config:
        if config.get("group_jobs", {}).get("command_center") != "baseline":
            raise ValueError("invalid trusted command_center_offline_version definition")
    if "ordinary_scope_config_slice_version" in config and (
            type(config["ordinary_scope_config_slice_version"]) is not int
            or config["ordinary_scope_config_slice_version"] not in (1, 2)):
        raise ValueError("invalid trusted ordinary_scope_config_slice_version definition")
    if "workspace_member_cargo_manifest_scope_version" in config and (
            type(config["workspace_member_cargo_manifest_scope_version"]) is not int
            or config["workspace_member_cargo_manifest_scope_version"] not in (1, 2, 3)):
        raise ValueError("invalid trusted workspace_member_cargo_manifest_scope_version definition")
    if "workspace_support_direct_gate_version" in config:
        if (type(config["workspace_support_direct_gate_version"]) is not int
                or config["workspace_support_direct_gate_version"] not in (1, 2, 3)
                or type(config.get("workspace_support_partition_version")) is not int
                or config["workspace_support_partition_version"] != 1):
            raise ValueError("invalid trusted workspace_support_direct_gate_version definition")
    if "contract_job_consolidation_version" in config:
        if (type(config["contract_job_consolidation_version"]) is not int
                or config["contract_job_consolidation_version"] not in (1, 2, 3, 4, 5, 6)):
            raise ValueError("invalid trusted contract_job_consolidation_version definition")
    if "group_jobs" in config or "contract_job_consolidation_version" in config:
        overrides = config.get("group_jobs")
        groups = config.get("groups")
        if (type(config.get("contract_job_consolidation_version")) is not int
                or config.get("contract_job_consolidation_version") not in (1, 2, 3, 4, 5, 6)
                or not isinstance(groups, list) or not isinstance(overrides, dict) or not overrides):
            raise ValueError("invalid trusted contract job consolidation definition")
        default_jobs = {group.replace("_", "-") for group in groups if isinstance(group, str)}
        for group, job in overrides.items():
            if (group not in groups or not isinstance(job, str)
                    or job not in default_jobs or job == group.replace("_", "-")):
                raise ValueError("invalid trusted consolidated group job mapping")
    contract_tests = set()
    if "workflow_governance_python_tests" in config:
        governed = config["workflow_governance_python_tests"]
        if (not isinstance(governed, list) or not governed or len(governed) > 256
                or any(not isinstance(path, str) or not path.startswith(("scripts/", "crates/"))
                       or not path.endswith(".test.py")
                       or any(part in ("", ".", "..") for part in path.split("/"))
                       or any(character in path for character in ("\\", "*", "?", "[", "]"))
                       or any(ord(character) < 32 for character in path) for path in governed)
                or len(governed) != len(set(governed))):
            raise ValueError("invalid complete governance Python definition")
        contract_tests.update(governed)
    if {"python_control_contract_version", "python_control_contracts"}.intersection(config):
        contracts = config.get("python_control_contracts")
        if (type(config.get("python_control_contract_version")) is not int
                or config["python_control_contract_version"] != 1
                or not isinstance(contracts, dict) or not contracts):
            raise ValueError("invalid trusted Python contract definition")
        for contract in contracts.values():
            tests = contract.get("tests") if isinstance(contract, dict) else None
            if not isinstance(tests, list) or not tests:
                raise ValueError("missing trusted Python contract tests")
            for path in tests:
                if (not isinstance(path, str) or not path.startswith("scripts/")
                        or not path.endswith(".test.py")
                        or any(part in ("", ".", "..") for part in path.split("/"))
                        or any(character in path for character in ("\\", "*", "?", "[", "]"))
                        or any(ord(character) < 32 for character in path)):
                    raise ValueError("invalid trusted Python contract test path")
                contract_tests.add(path)
        # New tool preparation affects every custody WASM producer. Bind its
        # implementation only when that immutable policy registers it, so old
        # revisions remain readable and cannot claim the newer definition.
        if "scripts/ci-worker-build.py" in contracts:
            contents["scripts/ci-worker-build.py"] = read("scripts/ci-worker-build.py")
        if "scripts/ci-custody-workerd-capture.py" in contracts:
            for path in ("scripts/ci-custody-workerd-capture.py", "scripts/ci-custody-workerd-gdb.py",
                         "scripts/ci-custody-workerd-gdb-contracts.py"):
                contents[path] = read(path)
    # These assertions are now executable policy inputs, read from the same
    # immutable revision as the runner and scope. Never load candidate Python.
    for path in sorted(contract_tests.difference(contents)):
        contents[path] = read(path)
    # Bind optional legacy control scripts, authority launcher, and pure engine
    # modules when present at this revision; retired revisions skip removed blobs.
    for optional_path in OPTIONAL_POLICY_FILES_BEFORE_TREE:
        if optional_path not in contents and subprocess.run(
            ["git", "-C", str(root), "cat-file", "-e", f"{revision}:{optional_path}"],
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        ).returncode == 0:
            contents[optional_path] = read(optional_path)
    engine_tree = subprocess.check_output(
        ["git", "-C", str(root), "ls-tree", "-r", "--name-only", revision, "--", "scripts/ci_engine"],
        stderr=subprocess.PIPE,
    ).decode("utf-8").splitlines()
    for path in sorted(p for p in engine_tree if p and p not in contents):
        contents[path] = read(path)
    if subprocess.run(
        ["git", "-C", str(root), "cat-file", "-e", f"{revision}:{FULL_WORKFLOW}"],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    ).returncode == 0:
        contents[FULL_WORKFLOW] = read(FULL_WORKFLOW)
    digest = hashlib.sha256()
    for path, content in contents.items():
        digest.update(path.encode() + b"\0" + hashlib.sha256(content).digest())
    return digest.hexdigest()


def _resolve_oasis7_ci_bin() -> Path:
    env_bin = os.environ.get("OASIS7_CI_BIN")
    if env_bin and Path(env_bin).is_file():
        return Path(env_bin)
    for ver in ("1.3.0", "1.2.0", "1.1.0"):
        cand = Path(f"/opt/oasis7-ci/{ver}/bin/oasis7-ci")
        if cand.is_file():
            return cand
    for prof in ("release", "debug"):
        cand = ROOT / "tools" / "oasis7-ci" / "target" / prof / "oasis7-ci"
        if cand.is_file():
            return cand
    manifest = ROOT / "tools" / "oasis7-ci" / "Cargo.toml"
    subprocess.run(
        ["cargo", "build", "--manifest-path", str(manifest), "--locked", "--offline"],
        check=True, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
    )
    return ROOT / "tools" / "oasis7-ci" / "target" / "debug" / "oasis7-ci"


def _gate_policy_json() -> str:
    sibling = Path(__file__).resolve().with_name("gate_policy.json")
    if sibling.is_file():
        return sibling.read_text(encoding="utf-8")
    gate_pol_path = ROOT / "scripts" / "governance" / "ci_gate" / "gate_policy.py"
    spec = importlib.util.spec_from_file_location("_oasis7_gate_policy", gate_pol_path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod.dump_gate_policy_json()


def validate_plan(plan, needs, config, context):
    import tempfile
    if not isinstance(plan, dict) or not isinstance(needs, dict) or not isinstance(config, dict):
        raise ValueError("plan, needs and config must be JSON objects")
    source_sha = plan.get("source_sha")
    if not isinstance(source_sha, str):
        raise ValueError("plan missing source_sha")
    bin_path = _resolve_oasis7_ci_bin()
    run_mode = "full" if context["event_name"] == "workflow_dispatch" else ""
    with tempfile.TemporaryDirectory(prefix="oasis7-full-gate-") as td:
        tmp = Path(td)
        (tmp / "plan.json").write_text(json.dumps(plan), encoding="utf-8")
        (tmp / "needs.json").write_text(json.dumps(needs), encoding="utf-8")
        (tmp / "scope.json").write_text(json.dumps(config), encoding="utf-8")
        (tmp / "gate_policy.json").write_text(_gate_policy_json(), encoding="utf-8")
        cmd = [
            str(bin_path), "verify-gate",
            "--plan-file", str(tmp / "plan.json"),
            "--needs-file", str(tmp / "needs.json"),
            "--config", str(tmp / "scope.json"),
            "--gate-policy", str(tmp / "gate_policy.json"),
            "--full",
            "--event-name", str(context["event_name"]),
            "--ref", str(context["ref"]),
            "--workflow-sha", str(context["workflow_sha"]),
            "--source-sha", source_sha,
        ]
        if run_mode:
            cmd.extend(["--run-mode", run_mode])
        proc = subprocess.run(cmd, capture_output=True, text=True)
        if proc.returncode != 0:
            msg = (proc.stderr or proc.stdout or "full gate verification failed").strip()
            raise ValueError(msg)
    return True


def validator_module():
    legacy = Path(__file__).with_name("ci-required-result.py")
    if legacy.is_file():
        spec = importlib.util.spec_from_file_location("ci_required_full_result", legacy)
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        return module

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
                jobs["workspace_support"] = (
                    "custody-node" if (direct == 2 and plan.get("custody_execution_version") == 1)
                    else "workspace-support-other"
                )
            elif config.get("workspace_support_direct_gate_version") == 3 and "workspace_support" not in (plan or {}).get("groups", ()):
                jobs["workspace_support"] = "workspace-support-other"
            if isinstance(plan, dict) and plan.get("native_domain_consolidation_version") == 1:
                for grp in ("consensus", "node"):
                    if grp in jobs:
                        jobs[grp] = "oasis7-required"
            return jobs

        validate_full = staticmethod(validator())

    return _NativeValidatorModule


def validator():
    def _validate_full(plan, needs, jobs, *, event_name, ref, workflow_sha, source_sha, run_mode="", **_extra):
        groups = list(jobs.keys())
        group_jobs = {g: j for g, j in jobs.items() if j != g.replace("_", "-")}
        synth_cfg = {"groups": groups}
        if group_jobs:
            synth_cfg["contract_job_consolidation_version"] = 6
            synth_cfg["group_jobs"] = group_jobs
        ctx = {"event_name": event_name, "ref": ref, "workflow_sha": workflow_sha}
        plan_with_sha = dict(plan) if isinstance(plan, dict) else plan
        if isinstance(plan_with_sha, dict) and "source_sha" not in plan_with_sha:
            plan_with_sha["source_sha"] = source_sha
        if event_name == "workflow_dispatch" and run_mode != "full":
            raise ValueError("workflow_dispatch full result requires run_mode=full")
        return validate_plan(plan_with_sha, needs, synth_cfg, ctx)
    return _validate_full


def make_receipt(plan, needs, config, context, digest):
    validate_plan(plan, needs, config, context)
    if context["run_id"] < 1 or context["run_attempt"] < 1:
        raise ValueError("invalid Actions run identity")
    return {
        "schema": SCHEMA, "coverage_version": 1, "context": context,
        "definition_sha256": digest, "plan": plan, "needs": needs,
    }


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


class CollectionCountError(ValueError):
    """Valid collection fields did not establish a complete pagination count."""


class GitHub:
    """Read-only API; never forward the API bearer token to artifact storage."""

    def __init__(self, repository, token, *, recover_collections=False):
        if not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repository):
            raise ValueError("invalid repository")
        if not token:
            raise ValueError("GH_TOKEN or GITHUB_TOKEN is required for CI verification")
        self.repository = repository
        self.root = f"https://api.github.com/repos/{repository}/"
        self.token = token
        self.opener = urllib.request.build_opener(NoRedirect)
        self.deadline = time.monotonic() + API_BUDGET_SECONDS
        self.requests = 0
        self.budget_lock = threading.Lock()
        self.collection_attempts = COLLECTION_READ_ATTEMPTS if recover_collections else 1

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
        if not url.startswith(self.root):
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
                # Waiting never reserves more time or requests. Another reader
                # may spend the remaining budget; the next attempt checks again.
                time.sleep(delay)

    def get(self, path):
        with self.request(path) as response:
            raw = response.read(MAX_BYTES + 1)
        self.check_deadline()
        if len(raw) > MAX_BYTES:
            raise ValueError("API response exceeds bounded verification budget")
        return decode_json(raw)

    def pages(self, path, key):
        endpoint = "unknown"
        relative_path = path.removeprefix(self.root).split("?", 1)[0]
        for pattern, category in (
            (r"actions/workflows/[1-9][0-9]*/runs", "workflow_runs"),
            (r"actions/runs/[1-9][0-9]*/attempts/[1-9][0-9]*/jobs", "attempt_jobs"),
            (r"actions/runs/[1-9][0-9]*/artifacts", "run_artifacts"),
        ):
            if re.fullmatch(pattern, relative_path):
                endpoint = category
                break
        for attempt in range(1, self.collection_attempts + 1):
            facts = dict(endpoint=endpoint, collection=key if key in {"workflow_runs", "jobs", "artifacts"} else "unknown",
                         page=0, attempt=attempt, expected_count=None, reported_count=None,
                         actual_count=0, has_next=None, failure="unknown")
            try:
                return self._pages_once(path, key, facts)
            except Exception as exc:
                if isinstance(exc, ValueError) and str(exc) == "API verification budget exhausted; history is unknown":
                    facts["failure"] = "budget_exhausted"
                # Fixed categories and numeric counts are sufficient to locate
                # the failed collection; URLs, query strings and bodies stay out.
                print("ci-full-result: collection read failed: " + json.dumps(facts, sort_keys=True), file=sys.stderr)
                if not isinstance(exc, CollectionCountError) or attempt == self.collection_attempts:
                    raise
                # Never join partial attempts. The same client still owns the
                # original shared request counter and deadline on every reread.

    def _pages_once(self, path, key, facts):
        next_url = path
        visited, identities, collected = set(), set(), []
        total = None
        for page in range(1, 21):
            facts.update(page=page, reported_count=None, has_next=None, failure="pagination_cycle")
            canonical_url = next_url if next_url.startswith("https://") else self.root + next_url
            if canonical_url in visited:
                raise ValueError("API pagination cycle")
            visited.add(canonical_url)
            facts["failure"] = "request_error"
            with self.request(next_url) as response:
                facts["failure"] = "response_error"
                raw = response.read(MAX_BYTES + 1)
                links = response.headers.get("Link", "")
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
                         actual_count=len(collected) + len(payload[key]), has_next=bool(next_links),
                         failure="invalid_identity")
            for item in payload[key]:
                if not isinstance(item, dict) or type(item.get("id")) is not int or item["id"] in identities:
                    raise ValueError("invalid or duplicate API collection identity")
                identities.add(item["id"])
                collected.append(item)
            # Bad identities, links and cycles are not evidence of a changing
            # collection, even when the same response also changes its count.
            if next_links:
                facts["failure"] = "invalid_next"
                if len(next_links) != 1 or not next_links[0].startswith(self.root):
                    raise ValueError("invalid API next page")
                facts["failure"] = "pagination_cycle"
                if next_links[0] in visited:
                    raise ValueError("API pagination cycle")
            if total is not None and count != total:
                facts["failure"] = "changed_count"
                raise CollectionCountError("API total_count missing or changed during pagination")
            total = count
            if not next_links:
                if len(collected) != total:
                    facts["failure"] = "incomplete_count"
                    raise CollectionCountError("API collection incomplete")
                # Validate the whole collection before exposing any result.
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
            # This separate request has no Authorization header.
            response = urllib.request.urlopen(location, timeout=self.request_timeout())
        with response:
            archive = response.read(MAX_BYTES + 1)
        self.check_deadline()
        if len(archive) > MAX_BYTES:
            raise ValueError("full result artifact too large")
        with zipfile.ZipFile(io.BytesIO(archive)) as bundle:
            entries = bundle.infolist()
            if (len(entries) != 1 or entries[0].filename != filename
                    or entries[0].file_size > MAX_BYTES
                    or (entries[0].external_attr >> 16) & 0o170000 == 0o120000):
                raise ValueError(f"artifact must contain only bounded {filename}")
            return decode_json(bundle.read(entries[0]))


def resolve_full_workflows(api, *, known: dict[str, int] | None = None) -> dict[str, int]:
    resolved = dict(known) if known else {}
    for path in FULL_WORKFLOWS:
        if path in resolved:
            continue
        filename = path.rsplit("/", 1)[-1]
        try:
            workflow = api.get(f"actions/workflows/{filename}")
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
        if type(workflow_id) is not int:
            raise ValueError("unknown canonical Rust workflow")
        valid_workflows = {WORKFLOW: workflow_id}
    if (not isinstance(receipt, dict) or receipt.get("schema") != SCHEMA
            or receipt.get("coverage_version") != 1):
        raise ValueError("unsupported full result")
    context, plan, needs = receipt.get("context"), receipt.get("plan"), receipt.get("needs")
    if not isinstance(context, dict) or not isinstance(plan, dict):
        raise ValueError("missing full result context or plan")
    if plan.get("bootstrap_full"):
        raise ValueError("bootstrap validation cannot qualify a release")
    wf_path = run.get("path")
    if (wf_path not in valid_workflows or run.get("workflow_id") != valid_workflows[wf_path]
            or run.get("head_branch") != "main" or run.get("event") not in {"schedule", "workflow_dispatch"}
            or run.get("status") != "completed" or run.get("conclusion") != "success"):
        raise ValueError("run is not a successful trusted full workflow")
    if (context.get("repository") != repository or context.get("ref") != "refs/heads/main"
            or context.get("workflow_ref") != f"{repository}/{wf_path}@refs/heads/main"
            or context.get("workflow_sha") != run.get("head_sha")
            or context.get("event_name") != run.get("event")
            or context.get("run_id") != run.get("id")
            or context.get("run_attempt") != run.get("run_attempt")):
        raise ValueError("result does not belong to the actual trusted Actions attempt")
    if (plan.get("source_sha") != commit(source) or plan.get("tested_sha") != source
            or plan.get("policy_sha") != commit(run.get("head_sha"))):
        raise ValueError("full result source or policy does not match")
    if receipt.get("definition_sha256") != digest:
        raise ValueError("full result uses a different check/workflow definition")
    validate_plan(plan, needs, config, context)
    gates = [job for job in jobs if job.get("name") == "explicit-full-gate"]
    if (len(gates) != 1 or gates[0].get("status") != "completed"
            or gates[0].get("conclusion") != "success"
            or gates[0].get("run_attempt") != run.get("run_attempt")):
        raise ValueError("missing, ambiguous or unsuccessful full gate in actual jobs")
    return receipt


def require_default_ancestor(root, source):
    commit(source)
    if subprocess.run(["git", "-C", str(root), "merge-base", "--is-ancestor", source,
                       "refs/remotes/origin/main"], capture_output=True).returncode:
        raise ValueError("published source is not in the fetched protected main history")


def validate_publication_source(root, source, allow_candidate, environment):
    commit(source)
    if allow_candidate:
        expected = f"{environment['GITHUB_REPOSITORY']}/.github/workflows/testnet-packages.yml@refs/heads/main"
        if environment.get("GITHUB_WORKFLOW_REF") != expected:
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
    return max(timestamp(run[key]) for key in ("created_at", "run_started_at", "updated_at")
               if run.get(key))


def _trusted_main_attempt(run, valid_workflows: dict[str, int], allowed_events: frozenset[str]):
    if isinstance(valid_workflows, int):
        valid_workflows = {WORKFLOW: valid_workflows}
    wf_path = run.get("path")
    if (not isinstance(valid_workflows, dict) or wf_path not in valid_workflows
            or type(valid_workflows[wf_path]) is not int
            or run.get("workflow_id") != valid_workflows[wf_path]
            or run.get("event") not in allowed_events
            or run.get("head_branch") != "main"
            or type(run.get("id")) is not int or run["id"] < 1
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
    context = {key: environment[variable] for key, variable in {
        "repository": "GITHUB_REPOSITORY", "event_name": "GITHUB_EVENT_NAME",
        "ref": "GITHUB_REF", "workflow_sha": "GITHUB_WORKFLOW_SHA",
        "workflow_ref": "GITHUB_WORKFLOW_REF", "source_sha": "GITHUB_SHA",
    }.items()}
    context.update(run_id=int(environment["GITHUB_RUN_ID"]),
                   run_attempt=int(environment["GITHUB_RUN_ATTEMPT"]))
    return context


def validate_admission_context(context, run, repository, valid_workflows: dict[str, int] | None = None):
    allowed_paths = set(valid_workflows) if valid_workflows is not None else set(FULL_WORKFLOWS)
    wf_path = run.get("path")
    if (not isinstance(context, dict) or context.get("repository") != repository
            or context.get("event_name") != "schedule" or context.get("ref") != "refs/heads/main"
            or wf_path not in allowed_paths
            or context.get("workflow_ref") != f"{repository}/{wf_path}@refs/heads/main"
            or context.get("workflow_sha") != run.get("head_sha")
            or context.get("source_sha") != run.get("head_sha")
            or type(context.get("run_id")) is not int or context["run_id"] != run["id"]
            or type(context.get("run_attempt")) is not int
            or context["run_attempt"] != run["run_attempt"]):
        raise ValueError("admission does not belong to the actual trusted Actions attempt")


def _validate_verification_identity(identity, source_sha, policy_sha, workflow_id):
    if not isinstance(identity, dict):
        return False
    digest = identity.get("definition_sha256")
    return (
        identity.get("source_sha") == source_sha
        and identity.get("policy_sha") == policy_sha
        and isinstance(digest, str) and bool(digest) and len(digest) <= 128
        and type(identity.get("workflow_id")) is int
        and identity["workflow_id"] == workflow_id
    )


def validate_admission(receipt, run, repository, valid_workflows: dict[str, int] | None = None):
    if (not isinstance(receipt, dict) or receipt.get("schema") != ADMISSION_SCHEMA
            or type(receipt.get("run_full")) is not bool
            or type(receipt.get("cadence_seconds")) is not int
            or receipt["cadence_seconds"] != CADENCE_SECONDS
            or receipt.get("reason") not in ({"due"} if receipt["run_full"] else PERIODIC_NON_FULL_REASONS)):
        raise ValueError("unsupported or contradictory periodic admission")
    validate_admission_context(receipt.get("context"), run, repository, valid_workflows)
    observed = timestamp(receipt.get("observed_at"))
    # Historical attempt endpoints can report a new created_at after that
    # attempt actually started. The producer's execution clock is authoritative.
    if observed < timestamp(run.get("run_started_at") or run["created_at"]):
        raise ValueError("admission predates its Actions run")
    for key in ("active_full_run_ids", "control_failure_run_ids"):
        values = receipt.get(key)
        if (not isinstance(values, list) or any(type(value) is not int or value < 1 for value in values)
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
        if abs((observed - anchor).total_seconds() - gap) > 0.001:
            raise ValueError("periodic admission gap does not match its prior full")
    active = bool(receipt["active_full_run_ids"])
    due = gap is None or gap >= CADENCE_SECONDS
    reason = receipt["reason"]
    if reason in {"same_sha_verified", "deterministic_failure_circuit_break", "transient_failure_circuit_break"}:
        if active or not due or receipt["run_full"] or previous is None:
            raise ValueError("periodic admission circuit-break or same-SHA suppression is invalid")
        if previous.get("status") != "completed" or previous.get("head_sha") != receipt["context"]["source_sha"]:
            raise ValueError("periodic admission suppression does not match completed same-SHA prior full")
        if reason == "same_sha_verified":
            freshness = receipt.get("freshness_seconds")
            if (previous.get("conclusion") != "success"
                    or type(freshness) is not int or freshness < CADENCE_SECONDS or gap > freshness):
                raise ValueError("same-SHA verified admission requires a fresh successful prior full")
        elif previous.get("conclusion") == "success":
            raise ValueError("failure circuit-break admission requires a failed prior full")
        if not _validate_verification_identity(
            receipt.get("verification_identity"),
            receipt["context"]["source_sha"],
            receipt["context"]["workflow_sha"],
            run["workflow_id"],
        ):
            raise ValueError("periodic admission suppression missing valid verification identity")
    else:
        expected_reason = "full_active" if active else "due" if due else "not_due"
        if reason != expected_reason or receipt["run_full"] != (due and not active):
            raise ValueError("periodic admission does not obey the four-hour cadence")
    if (type(receipt.get("missed_intervals")) is not int
            or receipt["missed_intervals"] != (max(0, int(gap // CADENCE_SECONDS) - 1) if gap is not None else 0)):
        raise ValueError("periodic admission does not obey the four-hour cadence")
    return receipt


def latest_attempt_artifact(artifacts, run, kind):
    candidates = []
    for item in artifacts:
        match = re.fullmatch(rf"ci-{kind}-{run['id']}-([1-9][0-9]*)", item.get("name", ""))
        if match and int(match[1]) <= run["run_attempt"]:
            candidates.append((int(match[1]), item))
    if not candidates:
        return None
    attempt = max(value for value, _ in candidates)
    matches = [item for value, item in candidates if value == attempt]
    if len(matches) != 1 or matches[0].get("expired"):
        raise ValueError(f"ambiguous or expired {kind.replace('-', ' ')} evidence")
    return attempt, matches[0]


def successful_artifact_producer(api, run, attempt, name, current_jobs):
    """Bind an artifact to its execution, including Actions' inherited job aliases.

    Selective reruns can assign new job IDs and run_attempt to an old execution.
    Its times and steps must still match the actual producer in every later
    attempt. Missing jobs are allowed in older API representations; a rerun,
    failure, ambiguous identity or missing timing never permits old evidence.
    All reads use the caller's shared API deadline and request budget.
    """
    def attempt_run(number):
        actual = run if number == run["run_attempt"] else api.get(f"actions/runs/{run['id']}/attempts/{number}")
        identity = ("id", "head_sha", "workflow_id", "path", "event", "head_branch")
        if (actual.get("run_attempt") != number
                or any(actual.get(key) != run.get(key) or actual.get(key) is None for key in identity)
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
        # A newly named artifact cannot turn an inherited execution into a new
        # producer. Retain the existing same-attempt contract otherwise.
        if (producer.get("started_at") and run.get("run_started_at")
                and timestamp(producer["started_at"]) < timestamp(run["run_started_at"])):
            raise ValueError(f"{name} artifact contradicts its inherited producer")
        return run, producer
    origin = attempt_run(attempt)
    started, completed = timestamp(producer.get("started_at")), timestamp(producer.get("completed_at"))
    previous_start = timestamp(origin["run_started_at"])
    if (producer.get("run_id") != run["id"] or producer.get("head_sha") != run["head_sha"]
            or not isinstance(producer.get("steps"), list) or not producer["steps"]
            or started < previous_start or completed < started):
        raise ValueError(f"invalid producing {name} execution")
    execution = ("started_at", "completed_at", "steps", "runner_id", "runner_name")
    for number in range(attempt + 1, run["run_attempt"] + 1):
        later = attempt_run(number)
        later_start = timestamp(later["run_started_at"])
        aliases = [job for job in jobs_for(number) if job.get("name") == name]
        if later_start < previous_start or completed > later_start:
            raise ValueError(f"invalid {name} producer attempt chronology")
        previous_start = later_start
        if not aliases:
            continue
        if (len(aliases) != 1 or aliases[0].get("run_attempt") != number
                or aliases[0].get("run_id") != run["id"] or aliases[0].get("head_sha") != run["head_sha"]
                or aliases[0].get("status") != "completed" or aliases[0].get("conclusion") != "success"
                or any(aliases[0].get(key) != producer.get(key) for key in execution)):
            raise ValueError(f"{name} was rerun or its inherited execution is unproven")
    return origin, producer


def _classify_failure_kind(run, current_jobs):
    if run.get("conclusion") in TRANSIENT_CONCLUSIONS:
        return "transient"
    relevant = [job for job in current_jobs if job.get("name") != "periodic-admission"]
    if any(job.get("conclusion") in TRANSIENT_CONCLUSIONS for job in relevant):
        return "transient"
    failed_jobs = [job for job in relevant if job.get("conclusion") == "failure"]
    if not failed_jobs:
        return "transient"
    for job in failed_jobs:
        steps = job.get("steps")
        if isinstance(steps, list) and not any(step.get("conclusion") == "failure" for step in steps):
            return "transient"
    return "deterministic"


def _finalize_full_attempt(run, current, gates, artifacts, result):
    full_artifacts = [item for item in artifacts
                      if item.get("name") == f"ci-full-result-{run['id']}-{run['run_attempt']}"]
    result["successful"] = (run.get("status") == "completed" and run.get("conclusion") == "success"
                             and len(gates) == 1 and gates[0].get("status") == "completed"
                             and gates[0].get("conclusion") == "success"
                             and len(full_artifacts) == 1 and not full_artifacts[0].get("expired"))
    if len(full_artifacts) == 1 and not full_artifacts[0].get("expired"):
        result["full_artifact_id"] = full_artifacts[0].get("id")
    if run.get("status") == "completed" and not result["successful"]:
        result["failure_kind"] = _classify_failure_kind(run, current)
    return result


def classify_periodic_attempt(api, run, valid_workflows, artifacts=None):
    """Exclude a no-op only with its immutable decision AND actual skipped jobs.

    Missing evidence never means a successful observation. Legacy schedules stay
    full attempts, including their failures. A failed admission with every full
    entry skipped is a control failure: it can be compensated by a later tick,
    but cannot qualify a release or restore health.
    """
    if isinstance(valid_workflows, int):
        valid_workflows = {WORKFLOW: valid_workflows}
    trusted_periodic_run(run, valid_workflows)
    jobs = api.pages(f"actions/runs/{run['id']}/attempts/{run['run_attempt']}/jobs?per_page=100", "jobs")
    if any(job.get("name") in {"periodic-admission", "select", "explicit-full-gate"}
           and job.get("run_attempt") != run["run_attempt"] for job in jobs):
        raise ValueError("periodic control job belongs to another attempt")
    current = [job for job in jobs if job.get("run_attempt") == run["run_attempt"]]
    admission_jobs = [job for job in current if job.get("name") == "periodic-admission"]
    select = [job for job in current if job.get("name") == "select"]
    gates = [job for job in current if job.get("name") == "explicit-full-gate"]
    if len(admission_jobs) > 1 or len(select) > 1 or len(gates) > 1:
        raise ValueError("ambiguous periodic admission, select or full gate")
    skipped = all(len(found) == 1 and found[0].get("status") == "completed"
                  and found[0].get("conclusion") == "skipped" for found in (select, gates))
    other_skipped = all(job.get("status") == "completed" and job.get("conclusion") == "skipped"
                        for job in current if job.get("name") != "periodic-admission")
    result = {"run": run, "kind": "full", "full_started_at": None, "reserved_at": None,
              "successful": False, "decision": None, "failure_kind": None, "full_artifact_id": None}
    if select and select[0].get("started_at") and select[0].get("conclusion") != "skipped":
        timestamp(select[0]["started_at"])
        result["full_started_at"] = select[0]["started_at"]
    if run.get("event") == "workflow_dispatch":
        if artifacts is None:
            artifacts = api.pages(f"actions/runs/{run['id']}/artifacts?per_page=100", "artifacts")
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
        result["full_started_at"] = (producer.get("started_at") or result["full_started_at"]
                                     or run.get("run_started_at") or run["created_at"])
        return _finalize_full_attempt(run, current, gates, artifacts, result)
    if admission_jobs:
        job = admission_jobs[0]
        if (run.get("status") == "completed" and job.get("status") == "completed"
                and job.get("conclusion") not in {"success", None}
                and (job.get("conclusion") != "skipped" or run.get("conclusion") != "success")
                and skipped and other_skipped):
            return dict(result, kind="control_failure")
        if (job.get("status") in ACTIVE_STATUSES - {"in_progress"} and not job.get("started_at")
                and not result["full_started_at"] and not any(
                    item.get("conclusion") != "skipped" and item.get("status") == "completed"
                    for item in gates)):
            # This tick has not acquired the short admission job's mutex. It
            # cannot already own a full slot and will inspect our decision later.
            return dict(result, kind="pending_observation")
    if artifacts is None:
        artifacts = api.pages(f"actions/runs/{run['id']}/artifacts?per_page=100", "artifacts")
    admission_name = f"ci-periodic-admission-{run['id']}-{run['run_attempt']}"
    matches = [item for item in artifacts if item.get("name") == admission_name]
    # A real restarted select (including failure or an active job) is a full
    # execution fact without a successful selection artifact. Only inherited
    # or omitted executions need the old artifact to recover their start.
    inherited_select = (not select or (result["full_started_at"] and run.get("run_started_at")
                        and timestamp(result["full_started_at"]) < timestamp(run["run_started_at"])))
    selection = (latest_attempt_artifact(artifacts, run, "selection")
                 if run["run_attempt"] > 1 and inherited_select else None)
    if selection:
        _, producer = successful_artifact_producer(api, run, selection[0], "select", jobs)
        result["full_started_at"] = producer.get("started_at") or result["full_started_at"]
    if not admission_jobs and not matches:
        # Before admission was deployed every schedule was a full attempt. A
        # failed/cancelled legacy attempt must still block an older green.
        # Partial reruns can also omit admission/select, but cannot reuse an
        # earlier no-op proof. Conservatively retain them as full attempts.
        started = [job["started_at"] for job in current if job.get("started_at")
                   and job.get("conclusion") != "skipped"]
        result["full_started_at"] = (result["full_started_at"] or
                                     min(started, key=timestamp, default=run.get("run_started_at") or run["created_at"]))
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
            conflicts = [item for item in artifacts if re.fullmatch(
                rf"ci-(selection|full-result)-{run['id']}-[1-9][0-9]*", item.get("name", ""))]
            if (not skipped or not other_skipped or conflicts or run.get("status") != "completed"
                    or run.get("conclusion") not in {"success", "failure", "cancelled"}):
                raise ValueError("no-op admission conflicts with actual full execution or incomplete jobs")
            if run["conclusion"] != "success":
                # A terminal no-full attempt can be recovered by a later tick.
                # Keep it unhealthy and release-blocking without treating its
                # successful admission as a full start or active reservation.
                return dict(result, kind="control_failure")
            return dict(result, kind="observation")
        result["reserved_at"] = decision["observed_at"]
    return _finalize_full_attempt(run, current, gates, artifacts, result)


def periodic_history(api, now, *, current_run=None, for_admission=False, valid_workflows: dict[str, int] | None = None):
    """Collect complete run pages, then only inspect the relevant history suffix.

    All active runs are inspected even if older than the two-day reporting
    window. GitHub allows a workflow to last 35 days, including waiting, so
    inspect 37 days of metadata to retain completed old attempts in the two-day
    window (also covering the 30-day rerun eligibility). Two-day created ranges
    avoid the API's 1,000-result search cap.
    Completed observations stop at the last full admission (or the last full
    success for health), so ordinary ticks do not download the whole history.
    """
    if valid_workflows is None:
        valid_workflows = resolve_full_workflows(api)
    if current_run is not None:
        trusted_schedule(current_run, valid_workflows)
    recent = now - timedelta(days=2)
    oldest = now - timedelta(days=37)
    by_id = {}
    def merge(run):
        trusted_periodic_run(run, valid_workflows)
        previous = by_id.get(run["id"])
        identity = ("head_sha", "run_attempt", "created_at", "workflow_id", "path", "head_branch", "event")
        if previous and (any(previous.get(key) != run.get(key) for key in identity)
                         or (previous.get("status") == "completed"
                             and (run.get("status") != "completed"
                                  or previous.get("conclusion") != run.get("conclusion")))):
            raise ValueError("Actions attempt changed during periodic history collection")
        by_id[run["id"]] = run
    for workflow_id in valid_workflows.values():
        for event in ("schedule", "workflow_dispatch"):
            query = {"event": event, "branch": "main", "per_page": 100,
                     "created": ">=" + recent.strftime("%Y-%m-%dT%H:%M:%SZ")}
            for run in api.pages(f"actions/workflows/{workflow_id}/runs?{urllib.parse.urlencode(query)}", "workflow_runs"):
                merge(run)
            end = recent
            while end > oldest:
                begin = max(oldest, end - timedelta(days=2))
                older_query = dict(query, created=begin.strftime("%Y-%m-%dT%H:%M:%SZ") + ".." +
                                   (end - timedelta(seconds=1)).strftime("%Y-%m-%dT%H:%M:%SZ"))
                for run in api.pages(f"actions/workflows/{workflow_id}/runs?{urllib.parse.urlencode(older_query)}", "workflow_runs"):
                    if attempt_clock(run) >= recent:
                        merge(run)
                end = begin
            # The window must not hide a still queued/active full that exceeds its budget.
            for status in sorted(ACTIVE_STATUSES):
                active_query = dict(event=event, branch="main", per_page=100, status=status)
                for run in api.pages(f"actions/workflows/{workflow_id}/runs?{urllib.parse.urlencode(active_query)}", "workflow_runs"):
                    merge(run)
    non_periodic_kinds = {"candidate_dispatch", "non_periodic_dispatch"}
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
            if item["kind"] not in non_periodic_kinds:
                classified[run["id"]] = item
        else:
            completed.append(run)
    if for_admission and any(item["kind"] == "full" for item in classified.values()):
        # An active full already decides "full_active". Do not spend the read
        # budget proving two days of no-ops while an old full remains blocked.
        completed = []
    with ThreadPoolExecutor(max_workers=4) as reader:
        for index in range(0, len(completed), 4):
            batch = completed[index:index + 4]
            items = list(reader.map(lambda run: classify_periodic_attempt(api, run, valid_workflows), batch))
            for run, item in zip(batch, items):
                if item["kind"] not in non_periodic_kinds:
                    classified[run["id"]] = item
            full = [value for value in classified.values() if value["kind"] == "full"]
            anchor = max((full_anchor(value) for value in full), default=None)
            if for_admission:
                latest_full = max(full, key=full_anchor, default=None)
                if latest_full is None:
                    enough = False
                elif (latest_full["run"].get("status") == "completed"
                      and not latest_full.get("successful")
                      and latest_full.get("failure_kind") == "transient"):
                    enough = len(full) >= 2
                else:
                    enough = True
            else:
                enough = any(value["successful"] for value in full)
            # Completion order is not start order, especially for reruns. Do
            # not stop at a slow full while a newer start remains unseen.
            remaining = completed[index + len(batch):]
            if enough and (not remaining or attempt_clock(remaining[0]) <= anchor):
                break
    observed = [run for run in ordered_runs
                if run.get("event") == "schedule" or classified.get(run["id"], {}).get("kind") == "full"]
    if any(item["decision"] and timestamp(item["decision"]["observed_at"]) > now
           for item in classified.values()):
        raise ValueError("periodic decision is in the future")
    return list(classified.values()), observed, valid_workflows


def full_anchor(item):
    return timestamp(item["full_started_at"] or item["reserved_at"] or item["run"]["created_at"])


def _receipt_matches_identity(receipt, source_sha, policy_sha, digest):
    if not isinstance(receipt, dict):
        return False
    if receipt.get("schema") != SCHEMA or receipt.get("coverage_version") != 1:
        return False
    if receipt.get("definition_sha256") != digest:
        return False
    plan = receipt.get("plan")
    context = receipt.get("context")
    if not isinstance(plan, dict) or not isinstance(context, dict):
        return False
    if plan.get("bootstrap_full"):
        return False
    return (
        plan.get("source_sha") == source_sha
        and plan.get("tested_sha") == source_sha
        and plan.get("policy_sha") == policy_sha
        and context.get("workflow_sha") == policy_sha
    )


def periodic_decision(history, context, now, *, digest=None, workflow_id=None,
                      freshness_seconds=SAME_SHA_FRESHNESS_SECONDS):
    full = [item for item in history if item["kind"] == "full"]
    active = [item for item in full if item["run"]["status"] != "completed"]
    previous = max(full, key=full_anchor, default=None)
    gap = (now - full_anchor(previous)).total_seconds() if previous else None
    if gap is not None and gap < 0:
        raise ValueError("periodic full start is in the future")
    due = gap is None or gap >= CADENCE_SECONDS
    run_full = due and not active
    reason = "full_active" if active else "due" if due else "not_due"
    extra = {}
    source_sha = context.get("source_sha")
    policy_sha = context.get("workflow_sha")
    if (run_full and digest is not None and previous is not None
            and previous["run"].get("head_sha") == source_sha
            and (workflow_id is None or previous["run"].get("workflow_id") == workflow_id)):
        effective_wf_id = workflow_id if workflow_id is not None else previous["run"].get("workflow_id")
        identity = {
            "source_sha": source_sha,
            "policy_sha": policy_sha,
            "definition_sha256": digest,
            "workflow_id": effective_wf_id,
        }
        if (previous.get("successful") and gap is not None and gap <= freshness_seconds
                and _receipt_matches_identity(previous.get("receipt"), source_sha, policy_sha, digest)):
            run_full = False
            reason = "same_sha_verified"
            extra["verification_identity"] = identity
            extra["freshness_seconds"] = freshness_seconds
        elif previous["run"].get("status") == "completed" and not previous.get("successful"):
            ordered_full = sorted(full, key=full_anchor, reverse=True)
            consecutive_failures = []
            for item in ordered_full:
                if item["run"].get("status") != "completed" or item.get("successful"):
                    break
                if (item["run"].get("head_sha") != source_sha
                        or (effective_wf_id is not None and item["run"].get("workflow_id") != effective_wf_id)):
                    break
                consecutive_failures.append(item)
            latest_failure_kind = previous.get("failure_kind") or "deterministic"
            if latest_failure_kind == "deterministic":
                run_full = False
                reason = "deterministic_failure_circuit_break"
                extra["verification_identity"] = identity
            elif len(consecutive_failures) >= 2:
                run_full = False
                reason = "transient_failure_circuit_break"
                extra["verification_identity"] = identity
    record = None
    if previous:
        run = previous["run"]
        record = {key: run.get(key) for key in ("id", "run_attempt", "head_sha", "created_at", "status", "conclusion")}
        record.update(full_started_at=previous["full_started_at"], reserved_at=previous["reserved_at"])
    decision = {
        "schema": ADMISSION_SCHEMA, "context": context, "observed_at": now.isoformat(),
        "run_full": run_full, "reason": reason,
        "cadence_seconds": CADENCE_SECONDS, "previous_full": record,
        "active_full_run_ids": sorted(item["run"]["id"] for item in active),
        "start_gap_seconds": gap, "missed_intervals": max(0, int(gap // CADENCE_SECONDS) - 1) if gap is not None else 0,
        "control_failure_run_ids": sorted(item["run"]["id"] for item in history if item["kind"] == "control_failure"),
    }
    decision.update(extra)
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
        active = [item for item in full if item["run"]["status"] != "completed"]
        previous = max(full, key=full_anchor, default=None)
        if (not active and previous is not None and previous.get("successful")
                and previous.get("full_artifact_id") is not None
                and previous["run"].get("head_sha") == context["source_sha"]
                and previous["run"].get("workflow_id") == current_wf):
            gap = (now - full_anchor(previous)).total_seconds()
            if CADENCE_SECONDS <= gap <= freshness_seconds:
                previous["receipt"] = api.artifact(previous["full_artifact_id"], "full-result.json")
    decision = periodic_decision(
        history, context, now, digest=digest, workflow_id=current_wf, freshness_seconds=freshness_seconds,
    )
    return validate_admission(decision, run, api.repository, valid_workflows)


def selected_source_for_attempt(api, run, artifacts, valid_workflows=None):
    if run.get("event") == "schedule":
        workflows = valid_workflows if valid_workflows is not None else {run.get("path"): run.get("workflow_id")}
        kind = classify_periodic_attempt(api, run, workflows, artifacts)["kind"]
        if kind == "observation":
            return ""
    selection = latest_attempt_artifact(artifacts, run, "selection")
    if selection is None:
        if run.get("event") == "schedule":
            return run.get("head_sha")
        # The same trusted workflow also hosts two explicit non-full diagnostic
        # modes. Their actual started job and skipped full entry prove that this
        # run did not attempt full validation. Missing select evidence alone is
        # never enough to exclude a failed or cancelled full run.
        jobs = api.pages(f"actions/runs/{run['id']}/attempts/{run['run_attempt']}/jobs?per_page=100", "jobs")
        current = [job for job in jobs if job.get("run_attempt") == run["run_attempt"]]
        skipped = all(
            len(found := [job for job in current if job.get("name") == name]) == 1
            and found[0].get("status") == "completed" and found[0].get("conclusion") == "skipped"
            for name in ("select", "explicit-full-gate")
        )
        diagnostic = [job for job in current if job.get("name") in
                      {"codeql-rust-model-diagnostic"}
                      and job.get("started_at") and job.get("status") in {"in_progress", "completed"}
                      and job.get("conclusion") != "skipped"]
        return "" if skipped and len(diagnostic) == 1 else None
    current_jobs = api.pages(f"actions/runs/{run['id']}/attempts/{run['run_attempt']}/jobs?per_page=100", "jobs")
    successful_artifact_producer(api, run, selection[0], "select", current_jobs)
    selected = api.artifact(selection[1]["id"], "selection.json")
    if selected.get("scope") != "explicit-full":
        # Non-full diagnostics never execute select in this workflow. A
        # selection with missing or conflicting scope is incomplete evidence,
        # not permission to fall back to a previous green result.
        raise ValueError("selection does not identify a complete full attempt")
    if (selected.get("source_sha") != selected.get("tested_sha")
            or selected.get("policy_sha") != run.get("head_sha")
            or selected.get("execution_profile") not in {"periodic-full", "candidate-full"}):
        raise ValueError("selection does not bind the trusted run and source")
    return commit(selected.get("source_sha"))


def find_verified(api, source, config, digest, run_id=None, valid_workflows: dict[str, int] | None = None):
    if valid_workflows is None:
        valid_workflows = resolve_full_workflows(api)
    if run_id:
        runs = [api.get(f"actions/runs/{run_id}")]
    else:
        runs = []
        cutoff = (datetime.now(timezone.utc) - timedelta(days=30)).strftime("%Y-%m-%dT%H:%M:%SZ")
        for workflow_id in valid_workflows.values():
            for event in ("schedule", "workflow_dispatch"):
                query_args = {"branch": "main", "per_page": 100, "event": event, "created": ">=" + cutoff}
                if event == "schedule":
                    # Every scheduled source is its immutable workflow head. Avoid
                    # paging through a month of unrelated lightweight observations.
                    query_args["head_sha"] = source
                query = urllib.parse.urlencode(query_args)
                runs.extend(api.pages(f"actions/workflows/{workflow_id}/runs?{query}", "workflow_runs"))
        # A rerun keeps the old creation time. Its latest attempt must sort by
        # its real execution/update time, ahead of an earlier successful run.
        runs.sort(key=lambda run: (max(run.get(key) or "" for key in
                                      ("run_started_at", "updated_at", "created_at")),
                                  run.get("id", 0)), reverse=True)
    for run in runs:
        if run.get("event") not in {"schedule", "workflow_dispatch"}:
            continue
        artifacts = list(api.pages(f"actions/runs/{run['id']}/artifacts?per_page=100", "artifacts"))
        name = f"ci-full-result-{run['id']}-{run['run_attempt']}"
        matches = [item for item in artifacts if item.get("name") == name]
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
        # A matching newer attempt must qualify on its own; do not mask it by
        # falling back to an older artifact or an earlier successful attempt.
        jobs = list(api.pages(f"actions/runs/{run['id']}/attempts/{run['run_attempt']}/jobs?per_page=100", "jobs"))
        return verify_receipt(receipt, run, jobs, source=source, repository=api.repository,
                              valid_workflows=valid_workflows, config=config, digest=digest)
    raise ValueError("no complete trusted full result for this source; run main manual full with source_ref")


def _has_fresh_same_sha_observation(latest, now, start_gap, freshness_seconds, same_sha_observations):
    if (latest.get("status") != "completed" or latest.get("conclusion") != "success"
            or not latest.get("_full_success", True)):
        return False
    for obs in same_sha_observations:
        obs_run = obs.get("run") if isinstance(obs, dict) and "run" in obs else obs
        decision = obs.get("decision") if isinstance(obs, dict) and "decision" in obs else (
            obs_run.get("_decision") if isinstance(obs_run, dict) else None
        )
        if not isinstance(obs_run, dict) or not isinstance(decision, dict):
            continue
        if decision.get("reason") != "same_sha_verified":
            continue
        if obs_run.get("head_sha") != latest.get("head_sha") or obs_run.get("workflow_id") != latest.get("workflow_id"):
            continue
        previous_full = decision.get("previous_full")
        if not isinstance(previous_full, dict) or previous_full.get("id") != latest.get("id"):
            continue
        obs_age = (now - timestamp(decision["observed_at"])).total_seconds()
        if 0 <= obs_age <= start_gap:
            return True
    return False


def health(runs, now, start_gap=5 * 3600, run_budget=4 * 3600, *, observations=None, control_failures=(),
           same_sha_observations=(), freshness_seconds=SAME_SHA_FRESHNESS_SECONDS):
    scheduled = [
        run for run in runs
        if run.get("head_branch") == "main"
        and (run.get("event") == "schedule"
             or (run.get("event") == "workflow_dispatch" and run.get("_trusted_main_full") is True))
    ]
    started_runs = [run for run in scheduled if run.get("_full_started_at", run["created_at"]) is not None]
    if not started_runs:
        raise ValueError("no scheduled full run; health is unknown")
    def started_at(run):
        return run.get("_full_started_at", run["created_at"]) or run.get("_reserved_at") or run["created_at"]
    latest = max(started_runs, key=lambda run: timestamp(started_at(run)))
    started = timestamp(started_at(latest))
    age = (now - started).total_seconds()
    completed = [run for run in scheduled if run.get("status") == "completed"]
    successes = [run for run in completed if run.get("conclusion") == "success" and run.get("_full_success", True)]
    terminal = max(completed, key=lambda run: run.get("updated_at", run["created_at"]), default=None)
    successful = max(successes, key=lambda run: run.get("updated_at", run["created_at"]), default=None)
    same_sha_fresh = (
        0 <= age <= freshness_seconds
        and _has_fresh_same_sha_observation(latest, now, start_gap, freshness_seconds, same_sha_observations)
    )
    def record(run, full_start=True):
        return ({"run_id": run["id"], "source_sha": run["head_sha"],
                 "created_at": run["created_at"], "updated_at": run.get("updated_at"),
                 **({"full_started_at": run.get("_full_started_at", run["created_at"])} if full_start else {}),
                 "status": run["status"], "conclusion": run.get("conclusion")}
                if run else None)
    report = {
        "run_id": latest["id"], "status": latest["status"], "source_sha": latest["head_sha"],
        "latest_start": record(latest), "latest_terminal": record(terminal),
        "last_successful_run": record(successful),
        "last_successful_sha": successful["head_sha"] if successful else None,
        "commit_range": {"base": successful["head_sha"] if successful else None,
                         "head": latest["head_sha"]},
        "start_age_seconds": age, "start_gap_budget_seconds": start_gap,
        "execution_budget_seconds": run_budget,
        "same_sha_verified": same_sha_fresh,
        "freshness_budget_seconds": freshness_seconds,
        "latest_observation": record(max(observations or scheduled, key=attempt_clock), full_start=False),
        "control_failure_run_ids": [run["id"] for run in control_failures],
        "reserved_full_run_ids": [run["id"] for run in scheduled if run.get("_full_started_at", run["created_at"]) is None],
    }
    report["overdue_run_ids"] = [
        run["id"] for run in scheduled
        if run.get("status") != "completed"
        and (now - timestamp(started_at(run))).total_seconds() > run_budget
    ]
    def fail(reason):
        raise ValueError(reason + "; schedule facts: " + json.dumps(report, sort_keys=True))
    if age < 0 or (age > start_gap and not same_sha_fresh):
        fail("scheduled full start is missing or stale")
    if report["overdue_run_ids"]:
        fail("scheduled full exceeded its execution budget")
    if latest.get("status") == "completed" and (latest.get("conclusion") != "success" or not latest.get("_full_success", True)):
        fail("latest scheduled full did not succeed")
    if not successful:
        fail("no successful scheduled run in the observation window; health is unknown")
    if terminal and (terminal.get("conclusion") != "success" or not terminal.get("_full_success", True)):
        fail("last completed scheduled full did not succeed; the next run has not restored health")
    if any(attempt_clock(run) > attempt_clock(successful) for run in control_failures):
        fail("periodic admission failed; a later complete full has not restored health")
    # These are scheduling facts. Release consumers must still verify the exact
    # source's complete receipt, inventory and actual gate with `verify`.
    return report


def periodic_health(api, now):
    history, observations, _ = periodic_history(api, now)
    full = [dict(item["run"], _full_started_at=item["full_started_at"], _reserved_at=item["reserved_at"],
                 _full_success=item["successful"],
                 _trusted_main_full=(item["run"].get("event") == "workflow_dispatch"))
            for item in history if item["kind"] == "full"]
    failures = [item["run"] for item in history if item["kind"] == "control_failure"]
    same_sha_observations = [
        item for item in history
        if item["kind"] == "observation"
        and (item.get("decision") or {}).get("reason") == "same_sha_verified"
    ]
    return health(full, now, observations=observations, control_failures=failures,
                  same_sha_observations=same_sha_observations)


def _run_is_main_fast_deferred(api, run_id, cache):
    if run_id in cache:
        return cache[run_id]
    payload = api.get(f"actions/runs/{run_id}/artifacts?per_page=100")
    artifacts = payload.get("artifacts") if isinstance(payload, dict) else None
    if not isinstance(artifacts, list):
        raise ValueError("invalid Actions run artifacts payload")
    deferred = any(
        isinstance(item, dict)
        and isinstance(item.get("name"), str)
        and item["name"].startswith(MAIN_FAST_DEFERRED_ARTIFACT_PREFIX)
        for item in artifacts
    )
    cache[run_id] = deferred
    return deferred


def _main_fast_cache_rotation_files(repo_root, base_sha, head_sha):
    if repo_root is None or not base_sha or not head_sha or base_sha == head_sha:
        return []
    try:
        base = commit(base_sha)
        head = commit(head_sha)
    except ValueError:
        return []
    root = Path(repo_root).resolve()
    for rev in (base, head):
        check = subprocess.run(
            ["git", "-c", "safe.directory=*", "-C", str(root), "cat-file", "-e", f"{rev}^{{commit}}"],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            check=False,
        )
        if check.returncode != 0:
            return []
    diff = subprocess.run(
        ["git", "-c", "safe.directory=*", "-C", str(root), "diff", "--name-only", f"{base}..{head}"],
        capture_output=True,
        text=True,
        check=False,
    )
    if diff.returncode != 0:
        return []
    changed = [line.strip() for line in diff.stdout.splitlines() if line.strip()]
    return sorted(
        path for path in changed
        if path in MAIN_FAST_CACHE_ROTATION_FILES
        or path.startswith(MAIN_FAST_CACHE_ROTATION_PREFIXES)
    )


def admit_main_fast(api, now, *, current_run_id=None, cooldown_seconds=MAIN_FAST_COOLDOWN_SECONDS,
                    repo_root=None, head_sha=None):
    if type(cooldown_seconds) is not int or cooldown_seconds < 0 or cooldown_seconds > 24 * 3600:
        raise ValueError("cooldown_seconds must be an integer between 0 and 86400")
    workflow_id = api.get("actions/workflows/rust.yml").get("id")
    if type(workflow_id) is not int or workflow_id < 1:
        raise ValueError("unknown canonical Rust workflow")
    runs = []
    for page in (1, 2):
        query = urllib.parse.urlencode({"event": "push", "branch": "main", "per_page": 100, "page": page})
        payload = api.get(f"actions/workflows/{workflow_id}/runs?{query}")
        batch = payload.get("workflow_runs") if isinstance(payload, dict) else None
        if not isinstance(batch, list):
            raise ValueError("invalid Actions push workflow_runs payload")
        for run in batch:
            if not isinstance(run, dict) or type(run.get("id")) is not int or run["id"] < 1:
                raise ValueError("invalid Actions push run record")
            if current_run_id is not None and run["id"] == current_run_id:
                continue
            if (run.get("workflow_id") != workflow_id or run.get("path") != WORKFLOW
                    or run.get("event") != "push" or run.get("head_branch") != "main"):
                continue
            runs.append(run)
        total = payload.get("total_count")
        if len(batch) < 100 or (type(total) is int and page * 100 >= total):
            break
    runs.sort(
        key=lambda item: (
            timestamp(item["updated_at"]) if isinstance(item.get("updated_at"), str)
            else datetime.min.replace(tzinfo=timezone.utc),
            item["id"],
        ),
        reverse=True,
    )
    deferred_cache = {}
    base = {
        "schema": MAIN_FAST_ADMISSION_SCHEMA,
        "evaluated_at": now.astimezone(timezone.utc).isoformat().replace("+00:00", "Z"),
        "cooldown_seconds": cooldown_seconds,
    }
    for run in runs:
        if run.get("status") != "completed":
            continue
        conclusion = run.get("conclusion")
        if conclusion in (None, "cancelled", "skipped"):
            continue
        if conclusion == "success" and _run_is_main_fast_deferred(api, run["id"], deferred_cache):
            continue
        if conclusion != "success":
            return dict(
                base,
                run_main_fast=True,
                reason="recover_after_non_success",
                last_executed_run_id=run["id"],
                last_executed_conclusion=conclusion,
                last_executed_sha=run.get("head_sha"),
            )
        completed_raw = run.get("updated_at") or run.get("run_started_at") or run.get("created_at")
        completed_at = timestamp(completed_raw)
        elapsed = (now.astimezone(timezone.utc) - completed_at).total_seconds()
        if elapsed < cooldown_seconds:
            cache_rotation_files = _main_fast_cache_rotation_files(
                repo_root, run.get("head_sha"), head_sha,
            )
            if cache_rotation_files:
                return dict(
                    base,
                    run_main_fast=True,
                    reason="cache_rotation_bypass",
                    last_verified_run_id=run["id"],
                    last_verified_sha=run.get("head_sha"),
                    last_verified_completed_at=completed_at.isoformat().replace("+00:00", "Z"),
                    elapsed_seconds=max(0, int(elapsed)),
                    remaining_seconds=max(0, int(cooldown_seconds - elapsed)),
                    cache_rotation_files=cache_rotation_files,
                )
            return dict(
                base,
                run_main_fast=False,
                reason="cooldown_active",
                last_verified_run_id=run["id"],
                last_verified_sha=run.get("head_sha"),
                last_verified_completed_at=completed_at.isoformat().replace("+00:00", "Z"),
                elapsed_seconds=max(0, int(elapsed)),
                remaining_seconds=max(0, int(cooldown_seconds - elapsed)),
            )
        return dict(
            base,
            run_main_fast=True,
            reason="cooldown_elapsed",
            last_verified_run_id=run["id"],
            last_verified_sha=run.get("head_sha"),
            last_verified_completed_at=completed_at.isoformat().replace("+00:00", "Z"),
            elapsed_seconds=max(0, int(elapsed)),
        )
    return dict(base, run_main_fast=True, reason="no_recent_executed_main_fast")


def resolve_main_fast_base(api, root, before_sha, head_sha, *, current_run_id=None, max_commits=160):
    before, head = commit(before_sha), commit(head_sha)
    if type(max_commits) is not int or max_commits < 1 or max_commits > 256:
        raise ValueError("max_commits must be between 1 and 256")
    for sha in (before, head):
        subprocess.run(["git", "-C", str(root), "cat-file", "-e", f"{sha}^{{commit}}"],
                       check=True, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    if before == head:
        return before
    ancestor_check = subprocess.run(
        ["git", "-C", str(root), "merge-base", "--is-ancestor", before, head],
        stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
    )
    if ancestor_check.returncode != 0:
        raise ValueError("push before is not an ancestor of head")
    first_parents = subprocess.check_output(
        ["git", "-C", str(root), "rev-list", "--first-parent", f"--max-count={max_commits + 1}", head],
        text=True, stderr=subprocess.PIPE,
    ).splitlines()
    if before not in first_parents[1:]:
        # Never narrow a push that already spans beyond the bounded window or a non-first-parent edge.
        return before
    ancestors = first_parents[first_parents.index(before):]
    if len(ancestors) <= 1:
        return before
    workflow_id = api.get("actions/workflows/rust.yml").get("id")
    if type(workflow_id) is not int or workflow_id < 1:
        raise ValueError("unknown canonical Rust workflow")
    runs_by_sha = {}
    for page in (1, 2):
        query = urllib.parse.urlencode({"event": "push", "branch": "main", "per_page": 100, "page": page})
        payload = api.get(f"actions/workflows/{workflow_id}/runs?{query}")
        batch = payload.get("workflow_runs") if isinstance(payload, dict) else None
        if not isinstance(batch, list):
            raise ValueError("invalid Actions push workflow_runs payload")
        for run in batch:
            if not isinstance(run, dict) or type(run.get("id")) is not int or run["id"] < 1:
                raise ValueError("invalid Actions push run record")
            if current_run_id is not None and run["id"] == current_run_id:
                continue
            if (run.get("workflow_id") != workflow_id or run.get("path") != WORKFLOW
                    or run.get("event") != "push" or run.get("head_branch") != "main"):
                continue
            sha = commit(run.get("head_sha"))
            runs_by_sha.setdefault(sha, []).append(run)
        total = payload.get("total_count")
        if len(batch) < 100 or (type(total) is int and page * 100 >= total):
            break
    deferred_cache = {}
    widened = before
    for index, sha in enumerate(ancestors):
        sha_runs = runs_by_sha.get(sha, ())
        if any(
            run.get("status") == "completed"
            and run.get("conclusion") == "success"
            and not _run_is_main_fast_deferred(api, run["id"], deferred_cache)
            for run in sha_runs
        ):
            widened = sha
            break
        if sha_runs:
            if index + 1 < len(ancestors):
                widened = ancestors[index + 1]
        else:
            if not any(older in runs_by_sha for older in ancestors[index + 1:]):
                break
            if index + 1 < len(ancestors):
                widened = ancestors[index + 1]
    subprocess.run(["git", "-C", str(root), "merge-base", "--is-ancestor", widened, before],
                   check=True, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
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
    verify.add_argument("--allow-candidate-source", action="store_true",
                        help="Keep the trusted main Testnet entry's fixed-candidate packaging contract")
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
    root = (args.repo_root if getattr(args, "repo_root", None) is not None
            else Path(os.environ.get("GITHUB_WORKSPACE", os.getcwd()))).resolve()
    config = decode_json(Path(__file__).with_name("ci-required-scope.json").read_bytes())
    if args.command == "produce":
        context = {key: os.environ[variable] for key, variable in {
            "repository": "GITHUB_REPOSITORY", "event_name": "GITHUB_EVENT_NAME",
            "ref": "GITHUB_REF", "workflow_sha": "GITHUB_WORKFLOW_SHA",
            "workflow_ref": "GITHUB_WORKFLOW_REF",
        }.items()}
        context.update(run_id=int(os.environ["GITHUB_RUN_ID"]), run_attempt=int(os.environ["GITHUB_RUN_ATTEMPT"]))
        plan, needs = decode_json(args.plan), decode_json(args.needs)
        digest = None if plan.get("bootstrap_full") else definition_digest(root, plan["policy_sha"])
        receipt = make_receipt(plan, needs, config, context, digest)
        args.output.write_text(json.dumps(receipt, sort_keys=True, indent=2) + "\n")
        print(f"Complete CI result recorded for {plan['source_sha']}.")
        return
    if args.command == "admit-main-fast":
        token = (os.environ.get("MAIN_FAST_BASE_TOKEN")
                 or os.environ.get("GH_TOKEN")
                 or os.environ.get("GITHUB_TOKEN"))
        api = GitHub(os.environ["GITHUB_REPOSITORY"], token)
        run_id_raw = os.environ.get("GITHUB_RUN_ID", "")
        current_run_id = int(run_id_raw) if run_id_raw.isdigit() and int(run_id_raw) > 0 else None
        receipt = admit_main_fast(
            api, datetime.now(timezone.utc),
            current_run_id=current_run_id, cooldown_seconds=args.cooldown_seconds,
            repo_root=root if args.head else None, head_sha=args.head,
        )
        args.output.write_text(json.dumps(receipt, sort_keys=True, indent=2) + "\n")
        with args.github_output.open("a") as output:
            output.write(f"run_main_fast={str(receipt['run_main_fast']).lower()}\n")
        print(json.dumps(receipt, sort_keys=True))
        return
    if args.command == "resolve-main-fast-base":
        token = (os.environ.get("MAIN_FAST_BASE_TOKEN")
                 or os.environ.get("GH_TOKEN")
                 or os.environ.get("GITHUB_TOKEN"))
        api = GitHub(os.environ["GITHUB_REPOSITORY"], token)
        run_id_raw = os.environ.get("GITHUB_RUN_ID", "")
        current_run_id = int(run_id_raw) if run_id_raw.isdigit() and int(run_id_raw) > 0 else None
        print(resolve_main_fast_base(
            api, root, args.before, args.head,
            current_run_id=current_run_id, max_commits=args.max_commits,
        ))
        return
    api = GitHub(os.environ["GITHUB_REPOSITORY"], os.environ.get("GH_TOKEN") or os.environ.get("GITHUB_TOKEN"),
                 recover_collections=args.command in {"admit-periodic", "health"})
    if args.command == "admit-periodic":
        context = admission_context(os.environ)
        digest = definition_digest(root, context["workflow_sha"])
        receipt = admit_periodic(api, context, datetime.now(timezone.utc), digest=digest)
        args.output.write_text(json.dumps(receipt, sort_keys=True, indent=2) + "\n")
        with args.github_output.open("a") as output:
            output.write(f"run_full={str(receipt['run_full']).lower()}\n")
            output.write(f"reason={receipt['reason']}\n")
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
