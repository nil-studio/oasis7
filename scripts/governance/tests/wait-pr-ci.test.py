import importlib.util
import json
import re
import sys
import unittest
from pathlib import Path
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[3]
spec = importlib.util.spec_from_file_location("wait_ci", ROOT / "scripts/governance/wait-pr-ci.py")
ci = importlib.util.module_from_spec(spec)
with patch.dict(sys.modules, {spec.name: ci}):
    spec.loader.exec_module(ci)


def job(name, result="success"):
    return dict(name=name, conclusion=result, status="completed" if result else "queued",
                id=42, html_url="https://github.com/job", steps=[])


class Contracts(unittest.TestCase):
    def setUp(self):
        self.pr = dict(number=9311, headRefName="topic", headRefOid="a"*40, baseRefName="main",
                       isDraft=False, headRepository=dict(name="demo"), headRepositoryOwner=dict(login="org"))
        self.runs = [dict(id=i, event="pull_request", head_sha="a"*40, head_branch="topic",
                          head_repository=dict(full_name="org/demo"), pull_requests=[], run_attempt=1,
                          run_number=i, path=".github/workflows/"+path+".yml")
                     for i, path in enumerate(["pr-boundary-gate", "rust", "pr-boundary-gate",
                                               "rust", "pr-boundary-gate"], 1)]
        self.jobs = {1: [], 2: [job(ci.GATE,"failure")], 3: [],
                     4: [job("select"), job(ci.GATE)], 5: [job(ci.BOUNDARY)]}

    def evaluate(self):
        return ci.decide(self.pr, self.runs, self.jobs, {}, set())

    def test_empty_association(self):
        self.runs.reverse()
        self.assertEqual(self.evaluate()["code"], 0)
        self.runs[0]["head_branch"] = "elsewhere"
        self.assertIsNone(self.evaluate()["code"])

    def test_label(self):
        self.runs.append(dict(self.runs[1], id=6, run_number=6))
        self.jobs[6] = []
        self.assertIsNone(self.evaluate()["code"])
        self.jobs[6] = [job(ci.NOOP,"skipped")]
        self.assertEqual(self.evaluate()["code"], 0)
        # GitHub Actions leaves jobs.required-gate.name unexpanded when if: skips the job.
        unexpanded = "(github.event.action == 'labeled' && needs.select.result == 'skipped') && 'required-gate-label-noop' || 'required-gate'"
        self.jobs[6] = [job("select", "skipped"), job(unexpanded, "skipped")]
        res = self.evaluate()
        self.assertEqual((res["code"], res["runs"][ci.RUST]), (0, [4, 1]))
        # Completed all-skipped Rust PR runs without GATE are also ignored, whereas a skipped GATE still blocks.
        self.runs[-1] = dict(self.runs[1], id=6, run_number=6, status="completed", conclusion="skipped")
        self.jobs[6] = [job("select", "skipped")]
        self.assertEqual(self.evaluate()["code"], 0)
        self.jobs[6] = [job("select", "skipped"), job(ci.GATE, "skipped")]
        self.assertEqual((self.evaluate()["code"], self.evaluate()["status"]), (3, "interrupted"))
        # Draft PR runs execute required-gate with conclusion=failure and evaluated name='required-gate', never NOOP.
        self.jobs[6] = [job("select"), job("fast-preflight","failure")]
        self.assertEqual(self.evaluate()["code"], 1)

    def test_draft(self):
        self.pr["isDraft"] = True
        self.jobs[4] = [job("select","skipped"), job(ci.GATE,"failure")]
        self.assertEqual(self.evaluate()["code"], 3)
        self.jobs[5] = [job(ci.BOUNDARY,"failure")]
        self.assertEqual(self.evaluate()["code"], 1)

    def test_upstream(self):
        for name in ["Windows Runtime and CAS qualification","oasis7-required (one)",
                     "formal-debug-build / debug","fast-preflight"]:
            self.jobs[4] = [job("select"), job(name,"timed_out"),job(ci.GATE,None)]
            self.assertEqual(self.evaluate()["code"], 1)
        self.jobs[4] = [job("select"),job("cache-maintenance","failure"),job(ci.GATE)]
        self.assertEqual(self.evaluate()["code"], 0)


    def test_pending_aggregate(self):
        self.jobs[4] = [job("select")]
        self.assertEqual(self.evaluate()["status"], "pending")
        self.jobs[4] = []
        self.jobs[5] = [job(ci.BOUNDARY, "failure")]
        self.assertEqual(self.evaluate()["code"], 1)
        self.runs[3].update(head_repository=None, head_branch=None)
        with self.assertRaises(ci.Retry):
            self.evaluate()

    def test_graph(self):
        graph, names = {}, {}
        for line in (ROOT / ".github/workflows/rust.yml").read_text().split("\njobs:\n", 1)[1].splitlines():
            if re.fullmatch(r"  [\w-]+:", line):
                key = line.strip()[:-1]
                graph[key] = []
            elif line.startswith("    needs: "):
                graph[key] = [v.strip() for v in line[11:].strip("[]").split(",")]
            elif line.startswith("    name: ") and key != ci.GATE:
                names[key] = line[10:].strip("'\"")
        closure = set()

        def visit(node):
            if node not in closure:
                closure.add(node)
                for parent in graph[node]:
                    visit(parent)

        visit(ci.GATE)
        self.assertEqual(set(graph), ci.PR_JOBS | ci.EXCLUDED)
        self.assertEqual(closure - ci.EXCLUDED, ci.PR_JOBS)
        for key, name in names.items():
            self.assertEqual(ci.identity(name), key)

    def test_other_source_and_attempt(self):
        self.runs[3]["run_attempt"] = 2
        self.runs.append(dict(self.runs[3], id=9, run_number=8, head_branch="other"))
        self.assertEqual(self.evaluate()["runs"][ci.RUST], [4, 2])
        self.jobs[4] = [job(ci.GATE,"cancelled")]
        self.assertEqual(self.evaluate()["code"], 3)
        self.jobs[4] = [job("select"),job("optional","failure"),job(ci.GATE,None)]
        self.assertIsNone(self.evaluate()["code"])

    def test_pages(self):
        client = object.__new__(ci.Github)
        for key in ("jobs","workflow_runs","check_runs"):
            first = [dict(id=i) for i in range(100)]
            pages = [json.dumps({key:p,"total_count":101}) for p in (first,[first[-1],dict(id=100)])]
            with patch.object(client, "api", side_effect=pages) as call:
                self.assertEqual(client.pages("test",key)[-1]["id"],100)
                self.assertIn("page=2",call.call_args.args[0])
            with patch.object(client, "api", return_value=pages[0]):
                with self.assertRaises(ci.Retry):
                    client.pages("test",key)

    def test_query(self):
        client = object.__new__(ci.Github)
        client.extra = {"extra"}
        with patch.object(client,"api",side_effect=ci.QueryError("HTTP 403")):
            self.assertEqual(client.required("main")[0], {"extra"})
            with self.assertRaises(ci.QueryError):
                client.required("other")
        self.assertIsNone(ci.decide(self.pr,self.runs,self.jobs,{},client.extra)["code"])
        checks = {i:job(str(i)) for i in range(100)}
        checks[101] = job("extra")
        self.assertEqual(ci.decide(self.pr,self.runs,self.jobs,checks,client.extra)["code"],0)

    def test_third_workflow(self):
        self.runs.append(dict(self.runs[0], id=6, path="other.yml"))
        self.jobs[6] = [job("extra")]
        checks = {42:dict(job("extra"), run_id=6)}
        self.assertEqual(ci.decide(self.pr,self.runs,self.jobs,checks,{"extra"})["code"], 0)
        self.runs.append(dict(self.runs[-1], id=7, run_number=10))
        self.jobs[7] = [job("extra",None)]
        self.assertIsNone(ci.decide(self.pr,self.runs,self.jobs,checks,{"extra"})["code"])

    def test_runner_queue_is_registered(self):
        self.jobs[4] = [job("select", None)]
        self.assertEqual(self.evaluate()["status"], "pending")
        self.assertEqual(self.simulate(220, lambda *_: self.evaluate()), (124, 220))

    def test_many_workflows(self):
        data = dict(code=0, status="passed", runs={str(i)+"中"*65:[i,1] for i in range(20)})
        for mode in (True, False):
            output = ci.render(data, mode)
            self.assertLessEqual(len(output.encode()) + 1, 2048)
            if mode:
                self.assertEqual(json.loads(output)["code"], 0)
                self.assertTrue(json.loads(output)["truncated"])

    def test_budget(self):
        log = "test good ... ok\n"*5000 + "\x1b[31merror[E123]: " + '中"\\'*2000
        output = ci.render(dict(code=1, job="main",url="https://github.com",**ci.excerpt(log)),True)
        self.assertLessEqual(len(output.encode())+1,2048)
        self.assertTrue(json.loads(output)["log_excerpt"].startswith("error[E123]"))
        self.assertTrue(json.loads(output)["truncated"])

    def test_bridge_priority(self):
        self.jobs[4] = [job("select"),job("fast-preflight","failure"),job(ci.GATE,"failure")]
        self.jobs[5] = [job(ci.BOUNDARY,"failure")]
        result = self.evaluate()
        client = object.__new__(ci.Github)
        with patch.object(client,"api",side_effect=ci.QueryError()):
            client.diagnose(result)
        self.assertEqual(result["job"],ci.BOUNDARY)
        self.assertTrue(result["log_unavailable"])

    def test_escape_sequence_log_retry(self):
        client = object.__new__(ci.Github)
        guard_err = ci.QueryError(
            "the response contains terminal escape sequences; pass --allow-escape-sequences to output it anyway"
        )
        raw_log = "2026-12-13T11:27:13.000Z \x1b[?25l\x1b[31merror[E0425]: cannot find value `x`\x1b[0m\n"
        result = dict(code=1, status="failed", failures=[job("fast-preflight", "failure")])
        with patch.object(client, "api", side_effect=[guard_err, raw_log]) as api_mock:
            client.diagnose(result)
        self.assertEqual(
            [c.args for c in api_mock.call_args_list],
            [("actions/jobs/42/logs",), ("actions/jobs/42/logs", "--allow-escape-sequences")],
        )
        self.assertNotIn("log_unavailable", result)
        self.assertNotIn("\x1b", result["log_excerpt"])
        self.assertIn("error[E0425]: cannot find value `x`", result["log_excerpt"])

        retry_err = dict(code=1, status="failed", failures=[job("fast-preflight", "failure")])
        with patch.object(client, "api", side_effect=[guard_err, ci.Retry("request timeout")]):
            client.diagnose(retry_err)
        self.assertTrue(retry_err["log_unavailable"])

        generic_exit = "\n".join(
            ["##[group]Run earlier step", "test result: ok. 1 passed; 0 failed; 0 ignored"]
            + ["##[group]Run failing step"]
            + [f"step line {i}" for i in range(10)]
            + [
                "missing lockfile entry for solid-js@2.0.4",
                "##[error]Process completed with exit code 1.",
                "##[group]Run actions/upload-artifact@v4",
            ]
        )
        ex = ci.excerpt(generic_exit)["log_excerpt"]
        self.assertNotIn("0 failed", ex)
        self.assertNotIn("upload-artifact", ex)
        self.assertIn("missing lockfile entry for solid-js@2.0.4", ex)
        self.assertIn("##[error]Process completed with exit code 1.", ex)

    def test_incomplete_snapshot_timeout(self):
        from unittest.mock import Mock
        from types import SimpleNamespace
        clock = [0]
        client = Mock()
        client.extra = {"custom-gate"}
        client.read_pr.return_value = self.pr
        client.required.return_value = {"custom-gate", "protected-gate"}, "protection+defaults"

        def slow_snapshot(*_):
            clock[0] = 5
            raise ci.Retry("request timeout")

        client.snapshot.side_effect = slow_snapshot
        args = SimpleNamespace(head_sha="a"*40, interval=30, registration_grace=90)
        with patch.object(ci.time, "monotonic", lambda: clock[0]), \
                patch.object(ci.time, "sleep", lambda sec: clock.__setitem__(0, clock[0]+sec)):
            out = ci.wait(client, args, 3)
        self.assertEqual(out["code"], 124)
        self.assertTrue(out.get("snapshot_incomplete"))
        self.assertEqual(out["pending"], [ci.BOUNDARY, "custom-gate", "protected-gate", ci.GATE])

    def simulate(self, deadline, snapshot, heads=None):
        from unittest.mock import Mock
        from types import SimpleNamespace
        import contextlib
        import io
        clock = [0]
        client = Mock()
        client.extra = set()
        client.read_pr.side_effect = heads
        client.read_pr.return_value = self.pr
        client.required.return_value = set(),"fixture"
        client.snapshot.side_effect = snapshot
        args = SimpleNamespace(head_sha="a"*40, interval=30, registration_grace=90)
        output = io.StringIO()
        with patch.object(ci.time,"monotonic",lambda: clock[0]), \
                patch.object(ci.time,"sleep",lambda sec:clock.__setitem__(0,clock[0]+sec)), \
                contextlib.redirect_stdout(output),contextlib.redirect_stderr(output):
            result = ci.wait(client,args,deadline)
        self.assertEqual(output.getvalue(),"")
        return result["code"],clock[0]

    def test_clock(self):
        def pending(*args):
            return dict(code=None,status="pending",pending=[ci.GATE])
        self.assertEqual(self.simulate(1200,pending),(124,1200))
        self.assertEqual(self.simulate(1200,lambda *_:dict(code=None,status="registering")),(4,90))
        final = dict(code=1,status="failed",runs={})
        self.assertEqual(self.simulate(1200,[pending() for _ in range(6)]+[final,final]),(1,180))
        success = dict(code=0,status="passed",runs={})
        self.assertEqual(self.simulate(1200,[ci.Retry(),success,success]),(0,2))
        changed = dict(self.pr,headRefOid="b"*40)
        self.assertEqual(self.simulate(1200,[success],[self.pr,changed,changed]),(2,0))

    def run_wait_sequence(self, prs, snapshots=None, deadline=1200):
        from unittest.mock import Mock
        from types import SimpleNamespace
        clock = [0]
        client = Mock()
        client.extra = set()
        seq = list(prs)
        client.read_pr.side_effect = lambda: seq.pop(0) if len(seq) > 1 else seq[0]
        client.required.return_value = (set(), "fixture")
        if snapshots is None:
            client.snapshot.return_value = dict(code=None, status="pending", pending=[ci.GATE])
        else:
            sseq = list(snapshots)
            client.snapshot.side_effect = lambda *_: sseq.pop(0) if len(sseq) > 1 else sseq[0]
        args = SimpleNamespace(head_sha="a"*40, interval=30, registration_grace=90)
        with patch.object(ci.time, "monotonic", lambda: clock[0]), \
                patch.object(ci.time, "sleep", lambda sec: clock.__setitem__(0, clock[0] + sec)):
            result = ci.wait(client, args, deadline)
        return result, clock[0], client

    def test_pr_state_and_conflict_events(self):
        merged = dict(self.pr, state="MERGED")
        res, elapsed, client = self.run_wait_sequence([merged, merged])
        self.assertEqual((res["code"], res["status"], elapsed), (3, "merged", 0))
        client.snapshot.assert_not_called()

        closed = dict(self.pr, state="CLOSED")
        res, elapsed, _ = self.run_wait_sequence([closed, closed])
        self.assertEqual((res["code"], res["status"], elapsed), (3, "closed", 0))

        unknown = dict(self.pr, state="OPEN", mergeable="UNKNOWN")
        conflicting = dict(self.pr, state="OPEN", mergeable="CONFLICTING")
        res, elapsed, _ = self.run_wait_sequence([unknown, conflicting, conflicting])
        self.assertEqual((res["code"], res["status"], elapsed), (3, "merge_conflict", 30))

        # Unconfirmed transient conflict must not false-exit; superseded HEAD on confirm returns 2.
        clean = dict(self.pr, state="OPEN", mergeable="MERGEABLE")
        passed = dict(code=0, status="passed", runs={})
        res, _, _ = self.run_wait_sequence([unknown, conflicting, clean, clean, clean, clean], [
            dict(code=None, status="pending", pending=[ci.GATE]), passed, passed
        ])
        self.assertEqual((res["code"], res["status"]), (0, "passed"))

        superseded = dict(conflicting, headRefOid="b"*40)
        res, _, _ = self.run_wait_sequence([conflicting, superseded])
        self.assertEqual((res["code"], res["status"]), (2, "superseded"))

    def test_merge_hold_delta(self):
        preheld = dict(self.pr, labels=[dict(name="hold")], body="Merge-Hold: active")
        passed = dict(code=0, status="passed", runs={})
        res, _, _ = self.run_wait_sequence([preheld], [passed])
        self.assertEqual((res["code"], res["status"]), (0, "passed"))

        added_hold = dict(self.pr, labels=[dict(name="do-not-merge")], body="- Merge-Hold: active\n")
        res, elapsed, _ = self.run_wait_sequence([self.pr, added_hold, added_hold])
        self.assertEqual((res["code"], res["status"], elapsed), (3, "merge_hold", 30))
        self.assertEqual(res["holds"], ["body:Merge-Hold: active", "label:do-not-merge"])

    def test_actionable_feedback_and_noise_filtering(self):
        preexisting = dict(
            self.pr,
            comments=[dict(id="c0", author=dict(login="alice"), body="Existing note before wait")],
            reviews=[dict(id="r0", author=dict(login="bob"), state="CHANGES_REQUESTED", body="Old review")],
        )
        noisy = dict(
            preexisting,
            comments=preexisting["comments"] + [
                dict(id="c1", author=dict(login="eng-cc"), body="@codex review"),
                dict(id="c2", author=dict(login="chatgpt-codex-connector"),
                     body='<!-- codex-pull-request-review-summary -->\n<!-- codex-review-state:v1 {"code_review":{"has_unresolved_findings":false}} -->'),
                dict(id="c3", author=dict(login="chatgpt-codex-connector"),
                     body="<!-- codex-review-receipt:v1 -->\n\nCodex Review: Didn't find any major issues."),
                dict(id="c4", author=dict(login="spam"), isMinimized=True, body="minimized"),
            ],
            reviews=preexisting["reviews"] + [
                dict(id="r1", author=dict(login="approver"), state="APPROVED", body="LGTM"),
            ],
        )
        passed = dict(code=0, status="passed", runs={})
        res, elapsed, _ = self.run_wait_sequence(
            [preexisting, noisy, noisy, noisy],
            [dict(code=None, status="pending", pending=[ci.GATE]), passed, passed],
        )
        self.assertEqual((res["code"], res["status"], elapsed), (0, "passed", 30))

        # Human comment with ANSI escape characters wakes up and strips escape sequences.
        commented = dict(
            preexisting,
            comments=preexisting["comments"] + [
                dict(id="c5", author=dict(login="reviewer"), url="https://github.com/pr#c5",
                     body="\x1b[31mPlease fix edge case\x1b[0m\n<details>hidden</details>")
            ],
        )
        res, elapsed, _ = self.run_wait_sequence([preexisting, commented, commented])
        self.assertEqual((res["code"], res["status"], elapsed), (3, "feedback", 30))
        self.assertEqual(res["feedback"]["excerpt"], "Please fix edge case")
        self.assertNotIn("\x1b", res["feedback"]["excerpt"])

        # Empty-body COMMENTED review (inline diff thread) and CHANGES_REQUESTED review wake up.
        inline_rev = dict(
            self.pr,
            reviews=[dict(id="r2", author=dict(login="reviewer"), state="COMMENTED", body="")],
        )
        res, _, _ = self.run_wait_sequence([self.pr, inline_rev, inline_rev])
        self.assertEqual((res["code"], res["status"]), (3, "feedback"))
        self.assertEqual(res["feedback"]["excerpt"], "inline review comment")

        req_changes = dict(
            self.pr,
            reviews=[dict(id="r3", author=dict(login="sec"), state="CHANGES_REQUESTED", body="Fix auth boundary")],
        )
        res, _, _ = self.run_wait_sequence([self.pr, req_changes, req_changes])
        self.assertEqual((res["code"], res["status"]), (3, "changes_requested"))
        self.assertEqual(res["feedback"]["excerpt"], "Fix auth boundary")

        # Codex summary card flipping has_unresolved_findings from false -> true wakes up.
        codex_pending = dict(
            self.pr,
            comments=[dict(id="cs", author=dict(login="chatgpt-codex-connector"),
                           body='<!-- codex-pull-request-review-summary -->\n<!-- codex-review-state:v1 {"code_review":{"has_unresolved_findings":false}} -->')],
        )
        codex_flagged = dict(
            self.pr,
            comments=[dict(id="cs", author=dict(login="chatgpt-codex-connector"),
                           body='<!-- codex-pull-request-review-summary -->\n<!-- codex-review-state:v1 {"code_review":{"has_unresolved_findings":true}} -->')],
        )
        res, _, _ = self.run_wait_sequence([codex_pending, codex_flagged, codex_flagged])
        self.assertEqual((res["code"], res["status"]), (3, "feedback"))

        # Render budget <= 2048 bytes holds even with huge Unicode feedback fields.
        huge = dict(
            code=3, status="feedback", pr=99, head_sha="a"*40,
            feedback=dict(kind="comment", id="IC_" + "x"*500, author="u"*500,
                          url="https://github.com/" + "a"*1500, excerpt="评"*1500),
            holds=["label:hold", "body:Merge-Hold: active"],
        )
        for as_json in (True, False):
            rendered = ci.render(huge, as_json)
            self.assertLessEqual(len(rendered.encode()) + 1, 2048)

    def test_concurrent_deleted_run_retries_snapshot(self):
        client = object.__new__(ci.Github)
        client.repo = "org/demo"
        client.run = None
        runs = list(self.runs) + [dict(self.runs[1], id=6, run_number=6, status="completed", conclusion="skipped")]

        def fake_pages(path, field):
            if field == "check_runs":
                return []
            if field == "workflow_runs":
                return runs
            if path == "actions/runs/6/attempts/1/jobs":
                raise ci.QueryError("gh: Not Found (HTTP 404)")
            rid = int(path.split("/")[2])
            return self.jobs[rid]

        with patch.object(client, "pages", side_effect=fake_pages):
            with self.assertRaisesRegex(ci.Retry, "disappeared"):
                client.snapshot(self.pr, set())


class LabelNoopCleanupWorkflowTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        raw = (ROOT / ".github/workflows/rust-label-noop-cleanup.yml").read_text(encoding="utf-8")
        code = raw.split("python3 -I - <<'PY'\n", 1)[1].rsplit("\n          PY", 1)[0]
        dedented = "\n".join(line[10:] if line.startswith("          ") else line for line in code.splitlines())
        cls.mod = {"__name__": "cleanup_fixture"}
        exec(compile(dedented, ".github/workflows/rust-label-noop-cleanup.yml", "exec"), cls.mod)

    def make_api(self, routes):
        calls = []

        class FakeApi:
            def __init__(self, api_url, repository, token):
                self.base_url = api_url
                self.repository = repository
                self.token = token

            def request(self, method, path):
                calls.append((method, path))
                key = (method, path)
                if key in routes:
                    val = routes[key]
                    return val() if callable(val) else val
                if method == "DELETE":
                    return {}
                return None

            def pages(self, path, field, *, max_pages=10):
                sep = "&" if "?" in path else "?"
                payload = self.request("GET", f"{path}{sep}per_page=100&page=1")
                if not isinstance(payload, dict):
                    return None
                return payload.get(field)

        return FakeApi, calls

    def sample_noop_run(self, rid=77, **overrides):
        base = dict(
            id=rid,
            run_number=26460,
            run_attempt=1,
            path=".github/workflows/rust.yml",
            event="pull_request",
            status="completed",
            conclusion="skipped",
            head_sha="a" * 40,
            repository=dict(full_name="nil-studio/oasis7"),
        )
        base.update(overrides)
        return base

    def sample_noop_jobs(self, gate_name="(github.event.action == 'labeled' && needs.select.result == 'skipped') && 'required-gate-label-noop' || 'required-gate'"):
        return [
            dict(id=1, name="select", status="completed", conclusion="skipped"),
            dict(id=2, name="baseline", status="completed", conclusion="skipped"),
            dict(id=3, name=gate_name, status="completed", conclusion="skipped"),
        ]

    def test_workflow_run_deletes_verified_unexpanded_and_evaluated_label_noop(self):
        for gate_name in (
            "(github.event.action == 'labeled' && needs.select.result == 'skipped') && 'required-gate-label-noop' || 'required-gate'",
            "required-gate-label-noop",
        ):
            routes = {
                ("GET", "/repos/nil-studio/oasis7/actions/runs/77"): self.sample_noop_run(77),
                ("GET", "/repos/nil-studio/oasis7/actions/runs/77/attempts/1/jobs?per_page=100&page=1"): {
                    "total_count": 3,
                    "jobs": self.sample_noop_jobs(gate_name),
                },
            }
            factory, calls = self.make_api(routes)
            deleted = self.mod["run_cleanup"](
                {
                    "API_URL": "https://api.github.com",
                    "REPOSITORY": "nil-studio/oasis7",
                    "GITHUB_TOKEN": "tok",
                    "EVENT_NAME": "workflow_run",
                    "WORKFLOW_RUN_ID": "77",
                },
                api_factory=factory,
            )
            self.assertEqual(deleted, [77])
            self.assertIn(("DELETE", "/repos/nil-studio/oasis7/actions/runs/77"), calls)

    def test_fail_closed_guards_never_delete_non_noop_or_already_deleted_runs(self):
        # 404 already deleted is idempotent and issues no DELETE.
        factory, calls = self.make_api({})
        deleted = self.mod["run_cleanup"](
            {
                "REPOSITORY": "nil-studio/oasis7",
                "GITHUB_TOKEN": "tok",
                "EVENT_NAME": "workflow_run",
                "WORKFLOW_RUN_ID": "88",
            },
            api_factory=factory,
        )
        self.assertEqual(deleted, [])
        self.assertFalse(any(m == "DELETE" for m, _ in calls))

        negatives = [
            (self.sample_noop_run(90, path=".github/workflows/rust-full.yml"), self.sample_noop_jobs()),
            (self.sample_noop_run(90, event="push"), self.sample_noop_jobs()),
            (self.sample_noop_run(90, conclusion="failure"), self.sample_noop_jobs()),
            (self.sample_noop_run(90, status="in_progress"), self.sample_noop_jobs()),
            (self.sample_noop_run(90, run_attempt=2), self.sample_noop_jobs()),
            (self.sample_noop_run(90, repository=dict(full_name="fork/oasis7")), self.sample_noop_jobs()),
            (self.sample_noop_run(90), []),
            (self.sample_noop_run(90), [dict(id=1, name="select", status="completed", conclusion="skipped")]),
            (self.sample_noop_run(90), self.sample_noop_jobs("required-gate")),
            (
                self.sample_noop_run(90),
                [
                    dict(id=1, name="select", status="completed", conclusion="skipped"),
                    dict(id=2, name="required-gate-label-noop", status="completed", conclusion="failure"),
                ],
            ),
        ]
        for bad_run, bad_jobs in negatives:
            routes = {
                ("GET", "/repos/nil-studio/oasis7/actions/runs/90"): bad_run,
                ("GET", "/repos/nil-studio/oasis7/actions/runs/90/attempts/1/jobs?per_page=100&page=1"): {
                    "total_count": len(bad_jobs),
                    "jobs": bad_jobs,
                },
            }
            factory, calls = self.make_api(routes)
            self.assertEqual(
                self.mod["run_cleanup"](
                    {
                        "REPOSITORY": "nil-studio/oasis7",
                        "GITHUB_TOKEN": "tok",
                        "EVENT_NAME": "workflow_run",
                        "WORKFLOW_RUN_ID": "90",
                    },
                    api_factory=factory,
                ),
                [],
            )
            self.assertFalse(any(m == "DELETE" for m, _ in calls))
            with self.assertRaises(SystemExit):
                self.mod["run_cleanup"](
                    {
                        "REPOSITORY": "nil-studio/oasis7",
                        "GITHUB_TOKEN": "tok",
                        "EVENT_NAME": "workflow_dispatch",
                        "INPUT_RUN_ID": "90",
                    },
                    api_factory=factory,
                )

    def test_workflow_dispatch_sweeps_open_pr_skipped_label_noops_only(self):
        sha = "b" * 40
        routes = {
            ("GET", "/repos/nil-studio/oasis7/pulls?state=open&per_page=100&page=1"): [
                {"number": 10480, "head": {"sha": sha}}
            ],
            ("GET", f"/repos/nil-studio/oasis7/actions/runs?head_sha={sha}&event=pull_request&per_page=100&page=1"): {
                "total_count": 2,
                "workflow_runs": [
                    self.sample_noop_run(101, head_sha=sha),
                    self.sample_noop_run(102, head_sha=sha, conclusion="success"),
                ],
            },
            ("GET", "/repos/nil-studio/oasis7/actions/runs/101"): self.sample_noop_run(101, head_sha=sha),
            ("GET", "/repos/nil-studio/oasis7/actions/runs/101/attempts/1/jobs?per_page=100&page=1"): {
                "total_count": 3,
                "jobs": self.sample_noop_jobs(),
            },
        }
        factory, calls = self.make_api(routes)
        deleted = self.mod["run_cleanup"](
            {
                "REPOSITORY": "nil-studio/oasis7",
                "GITHUB_TOKEN": "tok",
                "EVENT_NAME": "workflow_dispatch",
                "INPUT_RUN_ID": "",
            },
            api_factory=factory,
        )
        self.assertEqual(deleted, [101])
        self.assertEqual([p for m, p in calls if m == "DELETE"], ["/repos/nil-studio/oasis7/actions/runs/101"])


if __name__ == "__main__":
    unittest.main()
