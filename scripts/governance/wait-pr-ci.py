#!/usr/bin/env python3
"""Wait silently for PR CI. Read-only; never authorizes merging."""
import argparse
import json
import re
import subprocess
import sys
import time
from urllib.parse import quote

GATE = "required-gate"
NOOP = GATE + "-label-noop"
BOUNDARY = "Slice, Scope-Lock & Architecture Ring Gate"
RUST = ".github/workflows/rust.yml"
EDGE = ".github/workflows/pr-boundary-gate.yml"
FIELDS = (
    "number,url,state,isDraft,mergeable,reviewDecision,body,labels,"
    "comments,reviews,headRefOid,headRefName,baseRefName,"
    "headRepository,headRepositoryOwner"
)
FAILED = {"failure", "timed_out", "startup_failure"}
EXCLUDED = {"main-fast-admission", "cache-maintenance", "ordinary-cache-retry"}
PR_JOBS = set("""
select baseline fast-preflight rust-baseline rust-architecture cache-bootstrap-maintenance
oasis7-test-build-candidate oasis7-test-build-trusted formal-debug-build formal-debug-build-trusted
formal-endpoint-build formal-endpoint-build-trusted formal-test-build formal-test-build-trusted
oasis7-required formal-process-tests formal-process distfs node net viewer-js-required
workspace-support-other scenario-regression workflow-governance fleet-health windows-local-wal
windows-client-libraries required-gate
""".split())
DISPLAY = {"Windows Runtime and CAS qualification": "windows-local-wal",
           "Windows client library qualification": "windows-client-libraries"}
ESCAPE_RE = re.compile(r"\x1b(?:\[[0-9;?]*[ -/]*[@-~]|\][^\x07\x1b]*(?:\x07|\x1b\\))|[\x00-\x1f\x7f]")
HTML_COMMENT_RE = re.compile(r"<!--.*?-->", re.S)
HOLD_LABELS = {"do-not-merge", "hold", "implementation:paused"}
HOLD_BODY_RE = re.compile(r"(?im)^\s*(?:[-*]\s*)?Merge-Hold\s*:\s*active\b")
TRIGGER_RE = re.compile(r"(?i)^(?:@codex\s+review|/gemini\s+review)\b[\s.!]*$")
CODEX_UNRESOLVED_RE = re.compile(r'"has_unresolved_findings"\s*:\s*true\b')


class QueryError(Exception):
    pass


class Retry(QueryError):
    pass


def identity(name):
    prefix = name.split(" / ", 1)[0].split(" (", 1)[0]
    return DISPLAY.get(prefix, prefix)


def priority(job):
    order = [BOUNDARY, "select", "fast-preflight", "baseline"]
    name = job["name"]
    rank = order.index(name) if name in order else 5 if name == GATE else 4
    return rank, job.get("completed_at") or "", job["id"]


def active_holds(pr):
    holds = set()
    for item in pr.get("labels") or ():
        name = (item.get("name") if isinstance(item, dict) else str(item or "")).strip().lower()
        if name in HOLD_LABELS:
            holds.add(f"label:{name}")
    if HOLD_BODY_RE.search(pr.get("body") or ""):
        holds.add("body:Merge-Hold: active")
    return holds


def summarize_body(raw, fallback):
    cleaned = HTML_COMMENT_RE.sub(" ", raw or "")
    cleaned = cleaned.split("<details>", 1)[0]
    text = " ".join(ESCAPE_RE.sub(" ", line).strip() for line in cleaned.splitlines()).strip()
    text = re.sub(r"\s+", " ", text)
    return (text[:200] if text else fallback)


def actionable_feedback(pr):
    items = []
    for comment in pr.get("comments") or ():
        if not isinstance(comment, dict) or comment.get("isMinimized"):
            continue
        raw = (comment.get("body") or "").strip()
        if not raw or TRIGGER_RE.match(raw):
            continue
        cid = comment.get("id") or ""
        author = ((comment.get("author") or {}).get("login") or "unknown")
        if "<!-- codex-pull-request-review-summary -->" in raw:
            if not CODEX_UNRESOLVED_RE.search(raw):
                continue
            key = ("comment", cid, "codex_unresolved")
            excerpt = "automated review reported unresolved findings"
        elif "<!-- codex-review-receipt:v1 -->" in raw and "Didn't find any major issues" in raw:
            continue
        else:
            key = ("comment", cid, raw)
            excerpt = summarize_body(raw, "new PR comment")
        entry = dict(kind="comment", id=cid, author=author, excerpt=excerpt)
        if comment.get("url"):
            entry["url"] = comment["url"]
        items.append((key, entry))
    for review in pr.get("reviews") or ():
        if not isinstance(review, dict):
            continue
        state = (review.get("state") or "").upper()
        if state not in ("CHANGES_REQUESTED", "COMMENTED"):
            continue
        raw = (review.get("body") or "").strip()
        rid = review.get("id") or ""
        author = ((review.get("author") or {}).get("login") or "unknown")
        fallback = "changes requested" if state == "CHANGES_REQUESTED" else "inline review comment"
        entry = dict(kind="review", review_state=state, id=rid, author=author,
                     excerpt=summarize_body(raw, fallback))
        items.append((("review", rid, state, raw), entry))
    return items


def pr_event(pr, head, baseline_holds, baseline_feedback):
    state = (pr.get("state") or "OPEN").upper()
    if state == "MERGED":
        return dict(code=3, status="merged", head_sha=head)
    if state != "OPEN":
        return dict(code=3, status="closed", head_sha=head, pr_state=state)
    if (pr.get("mergeable") or "").upper() == "CONFLICTING":
        return dict(code=3, status="merge_conflict", head_sha=head)
    new_holds = sorted(active_holds(pr) - baseline_holds)
    if new_holds:
        return dict(code=3, status="merge_hold", head_sha=head, holds=new_holds)
    new_feedback = [info for key, info in actionable_feedback(pr) if key not in baseline_feedback]
    if new_feedback:
        changes = [item for item in new_feedback if item.get("review_state") == "CHANGES_REQUESTED"]
        chosen = changes[-1] if changes else new_feedback[-1]
        status = "changes_requested" if changes else "feedback"
        return dict(code=3, status=status, head_sha=head, feedback=chosen,
                    feedback_count=len(new_feedback))
    return None


def candidates(pr, runs, paths):
    owner = (pr["headRepositoryOwner"] or {}).get("login")
    repo = (pr["headRepository"] or {}).get("name")
    if not owner or not repo:
        raise QueryError("missing source repository")
    for run in runs:
        if (run["event"] != "pull_request" or run["head_sha"] != pr["headRefOid"]
                or run["path"] not in paths):
            continue
        source = (run.get("head_repository") or {}).get("full_name")
        if source and source.lower() != f"{owner}/{repo}".lower():
            continue
        branch = run.get("head_branch")
        if branch and branch != pr["headRefName"]:
            continue
        refs = run.get("pull_requests") or []
        if refs and not any(p["number"] == pr["number"] for p in refs):
            continue
        if not refs and not (source and branch):
            raise Retry("unresolved run ownership")
        yield run


def is_label_noop(run, group):
    if any(NOOP in j["name"] and j.get("conclusion") == "skipped" for j in group):
        return True
    return (
        run.get("status") == "completed"
        and run.get("conclusion") == "skipped"
        and bool(group)
        and all(j.get("conclusion") == "skipped" for j in group)
        and not any(j["name"] == GATE for j in group)
    )


def decide(pr, runs, jobs, linked, extra):
    """Select independently by workflow number, never by completion order."""
    chosen = {}
    pending, failed, blocked, unknown = [], [], [], []
    result = dict(code=None, status="pending", runs={}, pending=pending)
    extra_ids = {j.get("run_id") for j in linked.values() if j["name"] in extra}
    paths = {RUST, EDGE} | {r["path"] for r in runs if r["id"] in extra_ids}
    ordered = sorted(candidates(pr, runs, paths), key=lambda r: (r["run_number"], r["run_attempt"]),
                     reverse=True)
    registering = False
    for run in ordered:
        path = run["path"]
        if path in chosen:
            continue
        group = jobs[run["id"]]
        names = {j["name"]: j for j in group}
        if path == RUST and is_label_noop(run, group):
            continue
        chosen[path] = group
        result["runs"][path] = [run["id"], run["run_attempt"]]
        # A registered select may queue for longer than the registration grace.
        if (path == RUST and not pr["isDraft"] and GATE not in names
                and ("select" not in names or names["select"]["conclusion"] == "skipped")
                and run.get("conclusion") != "cancelled"
                and not any(j["conclusion"] in FAILED for j in group)):
            result["candidate"] = run["id"]
            registering = True

    for path, gate in [(EDGE, BOUNDARY), (RUST, GATE)]:
        if path == RUST and pr["isDraft"]:
            continue
        group = chosen.get(path, [])
        top = next((j for j in group if j["name"] == gate), None)
        if not top:
            registering |= not group or path == EDGE
            pending.append(gate)
        elif top["conclusion"] in ("cancelled", "action_required", "neutral", "skipped", "stale"):
            blocked.append(gate)
        elif top["conclusion"] != "success":
            pending.append(gate)
        for job in group:
            if job["conclusion"] not in FAILED:
                continue
            name = identity(job["name"])
            if job["name"] == gate or (path == RUST and name in PR_JOBS):
                failed.append(job)
            elif name not in EXCLUDED:
                unknown.append(job["name"])
        if not top and path in chosen:
            rid = result["runs"][path][0]
            run = next(r for r in ordered if r["id"] == rid)
            if run.get("status") == "completed":
                registering = True
            if run.get("conclusion") in ("cancelled", "action_required"):
                blocked.append(gate)

    if unknown:
        result["unclassified"] = unknown
    for name in sorted(extra - {GATE, BOUNDARY}):
        checks = [j for group in chosen.values() for j in group if j["name"] == name]
        if not checks:
            checks = [j for j in linked.values() if j["name"] == name
                      and not j.get("run_id")]
        if not checks:
            pending.append(name)
            registering = True
            continue
        check = max(checks, key=lambda j: j["id"])
        if check["conclusion"] in FAILED:
            failed.append(check)
        elif check["conclusion"] is None:
            pending.append(name)
        elif check["conclusion"] != "success":
            blocked.append(name)
    result["required_count"] = len(extra | {GATE, BOUNDARY})
    if failed:
        result.update(code=1, status="failed", failures=sorted(failed, key=priority))
    elif blocked:
        result.update(code=3, status="interrupted", blocked=blocked)
    elif registering:
        result["status"] = "registering"
    elif not pending:
        if pr["isDraft"]:
            result.update(code=3, status="draft_blocked")
        else:
            result.update(code=0, status="passed")
    return result


class Github:
    def __init__(self, args, deadline):
        self.deadline = deadline
        self.repo = args.repo or self.call("repo", "view", "--json", "nameWithOwner", "--jq", ".nameWithOwner").strip()
        if not re.fullmatch(r"[\w.-]+/[\w.-]+", self.repo):
            raise QueryError("invalid repository")
        self.pr = str(args.pr)
        self.extra = set(args.required_check)
        self.run = args.run

    def call(self, *args):
        try:
            process = subprocess.run(["gh", *args], capture_output=True, text=True, errors="replace",
                                     timeout=max(.01, min(30, self.deadline - time.monotonic())))
        except subprocess.TimeoutExpired as error:
            raise Retry("request timeout") from error
        if process.returncode:
            msg = process.stderr
            if re.search(r"rate limit|HTTP (429|5\d\d)|connection|timed out|timeout|EOF", msg, re.I):
                raise Retry("temporary API error")
            raise QueryError(msg.strip()[:240] or "gh request failed")
        return process.stdout

    def api(self, path, *args):
        return self.call("api", f"repos/{self.repo}/{path}", *args)

    def pages(self, path, field):
        sep = "&" if "?" in path else "?"
        rows = {}
        page = 1
        while True:
            data = json.loads(self.api(f"{path}{sep}per_page=100&page={page}"))
            items = data[field]
            before = len(rows)
            rows.update((item["id"], item) for item in items)
            if len(rows) == data["total_count"]:
                return list(rows.values())
            if not items or before == len(rows):
                raise Retry("incomplete pagination")
            page += 1

    def read_pr(self):
        return json.loads(self.call("pr", "view", self.pr, "--repo", self.repo, "--json", FIELDS))

    def required(self, base):
        try:
            policy = json.loads(self.api("branches/"+quote(base, safe="")+"/protection/required_status_checks"))
            return self.extra.union(policy["contexts"]), "protection+defaults"
        except QueryError as error:
            if base != "main" or not re.search("403|404", str(error)):
                raise
            return self.extra, "main defaults+explicit; protection unavailable"

    def snapshot(self, pr, required):
        sha = pr["headRefOid"]
        checks = self.pages(f"commits/{sha}/check-runs?filter=all", "check_runs")
        runs = self.pages(f"actions/runs?head_sha={sha}", "workflow_runs")
        linked = {}
        prefix = f"https://github.com/{self.repo}/actions/runs/"
        for check in checks:
            url = check.get("details_url") or ""
            match = re.match(re.escape(prefix)+r"(\d+)(?:/|$)", url, re.I)
            if match:
                check["run_id"] = int(match[1])
            linked[check["id"]] = check
        if self.run and not any(r["id"] == self.run for r in candidates(pr, runs, {RUST, EDGE})):
            raise QueryError("diagnostic run does not match PR")
        client = self
        attempts = {r["id"]: r["run_attempt"] for r in runs}

        class Jobs(dict):
            def __missing__(self, rid):
                path = f"actions/runs/{rid}/attempts/{attempts[rid]}/jobs"
                try:
                    self[rid] = client.pages(path, "jobs")
                except QueryError as error:
                    if re.search(r"HTTP 404|Not Found", str(error), re.I):
                        raise Retry("workflow run disappeared during snapshot") from error
                    raise
                return self[rid]

        return decide(pr, runs, Jobs(), linked, required)

    def diagnose(self, result):
        failures = result.pop("failures")
        main = failures[0]
        result.update(job=main["name"], url=main.get("html_url"), omitted=len(failures)-1)
        result["others"] = [[j["name"], j.get("html_url")] for j in failures[1:5]]
        steps = [s["name"] for s in main.get("steps", []) if s["conclusion"] == "failure"]
        if steps:
            result["step"] = steps[0]
        path = f"actions/jobs/{main['id']}/logs"
        try:
            log = self.api(path)
        except QueryError as error:
            if "--allow-escape-sequences" not in str(error):
                result["log_unavailable"] = True
                return
            try:
                log = self.api(path, "--allow-escape-sequences")
            except (QueryError, Retry):
                result["log_unavailable"] = True
                return
        except Retry:
            result["log_unavailable"] = True
            return
        result.update(excerpt(log))


def excerpt(log):
    lines = []
    for line in log.splitlines():
        clean = ESCAPE_RE.sub("", line)
        clean = re.sub(r"^\d{4}-\d\d-\d\dT\S+ ", "", clean)
        if clean and not clean.endswith(" ... ok") and not re.search(r"\btest result: ok\.", clean):
            lines.append(clean)
    exit_re = re.compile(r"##\[error\]Process completed with exit code", re.I)
    exit_idx = next((i for i in range(len(lines) - 1, -1, -1) if exit_re.search(lines[i])), None)
    start_bound = 0
    end_bound = len(lines)
    if exit_idx is not None:
        end_bound = exit_idx + 1
        group_idx = next((i for i in range(exit_idx - 1, -1, -1) if lines[i].startswith("##[group]Run ")), None)
        if group_idx is not None:
            start_bound = group_idx + 1
        start_bound = max(start_bound, exit_idx - 80)
    marker_re = re.compile(
        r"##\[error\](?![Pp]rocess completed with exit code)"
        r"|^FAIL: |\bFAILED\b|panicked at|AssertionError|RuntimeError|CalledProcessError"
        r"|(?i:error\[|npm ERR!|\bnpm error\b|\berror:)"
    )
    index = next((i for i in range(start_bound, end_bound) if marker_re.search(lines[i])), None)
    if index is None:
        anchor = exit_idx if exit_idx is not None else len(lines)
        index = max(start_bound, anchor - 8)
    window = lines[index:min(end_bound, index + 12)] if exit_idx is not None else lines[index:index + 12]
    return dict(log_excerpt="\n".join(window), truncated=len(window) < len(lines))


def render(result, as_json):
    data = dict(result)
    if isinstance(data.get("feedback"), dict):
        data["feedback"] = dict(data["feedback"])

    def encode():
        if as_json:
            return json.dumps(data, ensure_ascii=False, separators=(",", ":"))
        return " ".join(f"{key}={value!r}" for key, value in data.items())

    if len(encode().encode()) > 2047:
        data["truncated"] = True
        if len(data.get("runs", {})) > 2:
            data["runs"] = {k:v for k,v in data["runs"].items() if k in (RUST, EDGE)}
        for key in ("others", "unclassified", "pending", "blocked", "holds"):
            if key in data:
                data[key] = data[key][:1]
        for key in ("job", "step", "error"):
            if key in data:
                data[key] = data[key][:120]
        if isinstance(data.get("feedback"), dict):
            fb = data["feedback"]
            fb.pop("url", None)
            for key in ("author", "id", "excerpt"):
                if isinstance(fb.get(key), str):
                    fb[key] = fb[key][:80]
        if "log_excerpt" in data:
            value = data["log_excerpt"]
            lo, hi = 0, min(2047, len(value))
            while lo < hi:
                mid = (lo+hi+1)//2
                data["log_excerpt"] = value[:mid]
                if len(encode().encode()) <= 2047:
                    lo = mid
                else:
                    hi = mid-1
            data["log_excerpt"] = value[:lo]
        for key in ("others", "unclassified", "pending", "blocked", "holds", "feedback", "step", "log_excerpt"):
            if len(encode().encode()) > 2047:
                data.pop(key, None)
    if len(encode().encode()) > 2047:
        data = {k:v for k,v in data.items()
                if k in ("code", "status", "pr", "head_sha", "truncated")}
    return encode()


def wait(client, args, deadline):
    head = args.head_sha
    grace = None
    errors = 0
    last = {}
    pr = None
    discovered = None
    baseline_holds = None
    baseline_feedback = None
    while time.monotonic() < deadline:
        try:
            pr = client.read_pr()
            head = head or pr["headRefOid"]
            if head != pr["headRefOid"]:
                return dict(code=2, status="superseded", head_sha=head, current=pr["headRefOid"])
            if baseline_holds is None:
                baseline_holds = active_holds(pr)
                baseline_feedback = {key for key, _ in actionable_feedback(pr)}
            event = pr_event(pr, head, baseline_holds, baseline_feedback)
            if event is not None:
                current = client.read_pr()
                if current["headRefOid"] != head:
                    return dict(code=2, status="superseded", head_sha=head, current=current["headRefOid"])
                confirmed_event = pr_event(current, head, baseline_holds, baseline_feedback)
                if confirmed_event is None or confirmed_event["status"] != event["status"]:
                    continue
                if time.monotonic() >= deadline:
                    break
                return confirmed_event
            required, source = client.required(pr["baseRefName"])
            discovered = required
            last = client.snapshot(pr, required)
            last.update(head_sha=head, required_source=source)
            if last["code"] is not None:
                if last["code"] == 1:
                    client.diagnose(last)
                current = client.read_pr()
                if current["headRefOid"] != head:
                    return dict(code=2, status="superseded", head_sha=head, current=current["headRefOid"])
                concurrent_event = pr_event(current, head, baseline_holds, baseline_feedback)
                if concurrent_event is not None:
                    return concurrent_event
                if current != pr:
                    continue
                confirmed = client.snapshot(current, required)
                if (confirmed["runs"] != last["runs"] or confirmed["code"] != last["code"]
                        or confirmed["status"] != last["status"]):
                    continue
                if client.read_pr() != pr:
                    continue
                if time.monotonic() >= deadline:
                    break
                return last
            if last["status"] == "registering":
                if grace is None:
                    grace = time.monotonic()+args.registration_grace
                if time.monotonic() >= grace:
                    last.update(code=4, status="registration_incomplete")
                    return last
            else:
                grace = None
            errors = 0
            delay = args.interval
        except Retry as error:
            errors += 1
            if errors > 3:
                raise QueryError(str(error)) from error
            delay = 2**errors
        time.sleep(max(0, min(delay, deadline-time.monotonic())))
    if "pending" in last:
        return dict(code=124, status="timeout", head_sha=head, pending=last["pending"])
    known = set(discovered) if discovered is not None else set(getattr(client, "extra", set()))
    if pr and pr.get("isDraft"):
        known.discard(GATE)
        gates = {BOUNDARY}
    else:
        gates = {GATE, BOUNDARY}
    pending = sorted(known | gates)
    return dict(code=124, status="timeout", head_sha=head, pending=pending, snapshot_incomplete=True)


def positive(value):
    if int(value) <= 0:
        raise argparse.ArgumentTypeError("expected a positive integer")
    return int(value)


def main():
    parser = argparse.ArgumentParser(description=__doc__,
        epilog="Exit 0 passed, 1 failed, 2 superseded, 3 blocked/interrupted/feedback, 4 query error, 124 timeout.")
    parser.add_argument("--pr", type=positive, required=True)
    parser.add_argument("--repo", help="owner/repo (default: current repository)")
    parser.add_argument("--head-sha", help="expected source HEAD")
    parser.add_argument("--run", type=positive, help="verify diagnostic run membership, still check all gates")
    parser.add_argument("--required-check", action="append", default=[])
    parser.add_argument("--interval", type=positive, default=30)
    parser.add_argument("--registration-grace", type=positive, default=180)
    parser.add_argument("--timeout-seconds", type=positive, default=3600)
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args()
    if args.head_sha and not re.fullmatch("[0-9a-f]{40}", args.head_sha):
        parser.error("--head-sha expects a full lowercase SHA")
    start = time.monotonic()
    deadline = start + args.timeout_seconds
    try:
        result = wait(Github(args, deadline), args, deadline)
    except (QueryError, OSError, ValueError, KeyError, TypeError) as error:
        result = dict(code=4, status="query_error", error=str(error)[:240])
    result.update(pr=args.pr, elapsed_seconds=round(time.monotonic()-start, 2))
    print(render(result, args.json))
    return result["code"]


if __name__ == "__main__":
    sys.exit(main())
