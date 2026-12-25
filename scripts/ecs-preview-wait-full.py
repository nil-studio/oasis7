#!/usr/bin/env python3
"""Wait for matching active Full attempts before the mandatory release verification."""
import argparse
import importlib.util
import os
from pathlib import Path
import time
import urllib.parse

spec = importlib.util.spec_from_file_location("ci_full_result", Path(__file__).with_name("ci-full-result.py"))
full = importlib.util.module_from_spec(spec)
spec.loader.exec_module(full)


TERMINAL_FAILURE_CONCLUSIONS = frozenset({
    "failure",
    "cancelled",
    "timed_out",
    "startup_failure",
    "action_required",
})


def inspect_attempt_failure(api, run):
    attempt = run["run_attempt"]
    jobs = api.pages(f"actions/runs/{run['id']}/attempts/{attempt}/jobs?per_page=100", "jobs")
    for job in jobs:
        if (job.get("run_attempt") == attempt
                and job.get("status") == "completed"
                and job.get("conclusion") in TERMINAL_FAILURE_CONCLUSIONS):
            latest = api.get(f"actions/runs/{run['id']}")
            return job, latest
    return None, run


def active_attempt(api, source, seen_doomed=None):
    workflows = full.resolve_full_workflows(api)
    candidates = {}
    for workflow_id in workflows.values():
        for event in ("workflow_dispatch", "schedule"):
            for status in sorted(full.ACTIVE_STATUSES):
                params = dict(branch="main", event=event, status=status, per_page=100)
                # A manual dispatch may test a different SHA from its workflow head.
                if event == "schedule":
                    params["head_sha"] = source
                query = urllib.parse.urlencode(params)
                for run in api.pages(f"actions/workflows/{workflow_id}/runs?{query}", "workflow_runs"):
                    full.trusted_periodic_run(run, workflows)
                    if run["id"] in candidates:
                        continue
                    artifacts = list(api.pages(f"actions/runs/{run['id']}/artifacts?per_page=100", "artifacts"))
                    if full.selected_source_for_attempt(api, run, artifacts, workflows) == source:
                        candidates[run["id"]] = run
    if not candidates:
        return None
    ordered = sorted(
        candidates.values(),
        key=lambda item: (item.get("run_started_at") or item.get("created_at") or "", item["id"]),
        reverse=True,
    )
    for candidate in ordered:
        failed, latest = inspect_attempt_failure(api, candidate)
        if failed is None:
            return candidate
        if latest.get("status") not in full.ACTIVE_STATUSES:
            continue
        if latest.get("run_attempt") != candidate["run_attempt"]:
            rerun_failed, rerun_latest = inspect_attempt_failure(api, latest)
            if rerun_failed is None and rerun_latest.get("status") in full.ACTIVE_STATUSES:
                return rerun_latest
            candidate, failed = rerun_latest, rerun_failed
        if failed is not None and candidate.get("status") in full.ACTIVE_STATUSES:
            key = (candidate["id"], candidate["run_attempt"])
            if seen_doomed is None or key not in seen_doomed:
                if seen_doomed is not None:
                    seen_doomed.add(key)
                print(
                    f"Full run {candidate['id']} attempt {candidate['run_attempt']} for {source} already has "
                    f"failed job {failed.get('name', '<unknown>')} ({failed.get('conclusion')}); stopping wait",
                    flush=True,
                )
    return None


def wait_for_full(new_api, source, seconds):
    deadline = time.monotonic() + seconds
    seen_doomed = set()
    while run := active_attempt(new_api(), source, seen_doomed):
        print(f"Waiting for Full run {run['id']} attempt {run['run_attempt']} for {source}", flush=True)
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise ValueError(f"timed out waiting for Full run {run['id']} for {source}")
            time.sleep(min(60, remaining))
            # The verification API client has a short wall-clock budget per lookup.
            api = new_api()
            current = api.get(f"actions/runs/{run['id']}")
            if current["run_attempt"] != run["run_attempt"] or current["status"] not in full.ACTIVE_STATUSES:
                break  # Rediscover concurrent or superseding attempts. Never infer success here.
            failed, latest = inspect_attempt_failure(api, current)
            if failed is not None:
                if latest.get("run_attempt") == current["run_attempt"] and latest.get("status") in full.ACTIVE_STATUSES:
                    seen_doomed.add((current["id"], current["run_attempt"]))
                    print(
                        f"Full run {current['id']} attempt {current['run_attempt']} for {source} "
                        f"failed early in job {failed.get('name', '<unknown>')} ({failed.get('conclusion')}); stopping wait",
                        flush=True,
                    )
                break


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", required=True)
    args = parser.parse_args()
    wait_for_full(lambda: full.GitHub(os.environ["GITHUB_REPOSITORY"], os.environ["GH_TOKEN"]),
                  full.commit(args.source), 3 * 3600)
