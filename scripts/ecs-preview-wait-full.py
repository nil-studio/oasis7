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


def active_attempt(api, source):
    workflows = full.resolve_full_workflows(api)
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
                    artifacts = list(api.pages(f"actions/runs/{run['id']}/artifacts?per_page=100", "artifacts"))
                    if full.selected_source_for_attempt(api, run, artifacts, workflows) == source:
                        return run
    return None


def wait_for_full(new_api, source, seconds):
    deadline = time.monotonic() + seconds
    while run := active_attempt(new_api(), source):
        print(f"Waiting for Full run {run['id']} attempt {run['run_attempt']} for {source}", flush=True)
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise ValueError(f"timed out waiting for Full run {run['id']} for {source}")
            time.sleep(min(60, remaining))
            # The verification API client has a short wall-clock budget per lookup.
            current = new_api().get(f"actions/runs/{run['id']}")
            if current["run_attempt"] != run["run_attempt"] or current["status"] not in full.ACTIVE_STATUSES:
                break  # Rediscover concurrent or superseding attempts. Never infer success here.


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", required=True)
    args = parser.parse_args()
    wait_for_full(lambda: full.GitHub(os.environ["GITHUB_REPOSITORY"], os.environ["GH_TOKEN"]),
                  full.commit(args.source), 3 * 3600)
