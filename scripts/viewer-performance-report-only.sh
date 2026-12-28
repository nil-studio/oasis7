#!/usr/bin/env bash
set -euo pipefail

repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
probe_command="${OASIS7_VIEWER_PERFORMANCE_PROBE_COMMAND:-$repo_root/scripts/viewer-performance-probe.sh}"
run_id="$(date -u +%Y%m%dT%H%M%SZ)-$$"
artifact_dir="${OASIS7_VIEWER_PERFORMANCE_ARTIFACT_DIR:-$repo_root/output/ci/viewer-performance/$run_id}"
if [[ "${OASIS7_LOCAL_CHECK:-0}" == 1 ]]; then
  probe_command="$repo_root/scripts/viewer-performance-probe.sh"
  artifact_dir="$(node "$repo_root/crates/oasis7_viewer/scripts/viewer-local-output.mjs" report performance)"
fi
summary_json="$artifact_dir/summary.json"

mkdir -p "$artifact_dir"
set +e
"$probe_command" --profile smoke --out-dir "$artifact_dir"
probe_status=$?
set -e

if [[ ! -s "$summary_json" ]]; then
  echo "viewer performance collection failure: missing summary.json artifact_dir=$artifact_dir probe_exit=$probe_status" >&2
  exit 1
fi

summary_eval=""
if ! summary_eval=$(python3 - "$summary_json" "$artifact_dir" <<'PY'
import json
import pathlib
import sys

REPORT_ONLY_TIMING_GATES = {
    "frame_samples",
    "fps_avg",
    "frame_p95_ms",
    "frame_p99_ms",
    "long_task_count",
    "long_task_total_ms",
    "interaction_p95_ms",
}
REQUIRED_SAMPLE_FLOOR_GATES = {
    "frame_samples",
}
BLOCKING_GATES = {
    "interaction_samples",
    "dom_content_loaded_ms",
    "load_event_ms",
    "ready_ms",
    "pixel_world_runtime_status",
    "pixel_world_runtime_source",
    "rendered_canvas_count",
    "fallback_shell_count",
}

summary_path = pathlib.Path(sys.argv[1])
artifact_dir = pathlib.Path(sys.argv[2])
try:
    summary = json.loads(summary_path.read_text(encoding="utf-8"))
except Exception as exc:
    raise SystemExit(f"invalid summary.json: {exc}")

status = summary.get("status")
if status not in {"pass", "fail"}:
    raise SystemExit(f"invalid summary status: {status!r}")
for field in ("scenario", "metrics", "gates", "browser", "viewport", "artifacts"):
    if field not in summary:
        raise SystemExit(f"missing summary field: {field}")
gates = summary["gates"]
if not isinstance(gates, list) or not gates:
    raise SystemExit("missing measured gate samples")

seen_gate_ids = set()
blocking_issues = []
report_only_misses = []
for gate in gates:
    if not isinstance(gate, dict):
        raise SystemExit("invalid gate entry")
    gate_id = gate.get("id")
    gate_status = gate.get("status")
    if not isinstance(gate_id, str) or not gate_id or gate_status not in {"pass", "fail", "skip"}:
        raise SystemExit(f"invalid gate record: {gate!r}")
    seen_gate_ids.add(gate_id)
    if gate_id in BLOCKING_GATES:
        if gate_status != "pass":
            blocking_issues.append(f"{gate_id}={gate_status}")
    elif gate_id in REQUIRED_SAMPLE_FLOOR_GATES:
        if gate_status == "skip":
            blocking_issues.append(f"{gate_id}=skip")
        else:
            actual = gate.get("actual")
            metrics_obj = summary.get("metrics") if isinstance(summary.get("metrics"), dict) else {}
            metric_samples = metrics_obj.get("frameSamples")
            if isinstance(actual, (int, float)) and not isinstance(actual, bool):
                has_positive_samples = actual > 0
            elif "actual" in gate:
                has_positive_samples = False
            elif isinstance(metric_samples, (int, float)) and not isinstance(metric_samples, bool):
                has_positive_samples = metric_samples > 0
            else:
                has_positive_samples = gate_status == "pass"
            if not has_positive_samples:
                blocking_issues.append(f"{gate_id}=zero")
            elif gate_status == "fail":
                report_only_misses.append(gate_id)
    elif gate_id in REPORT_ONLY_TIMING_GATES:
        if gate_status == "fail":
            report_only_misses.append(gate_id)
    elif gate_status == "fail":
        blocking_issues.append(f"{gate_id}={gate_status}")

for missing_gate in sorted((BLOCKING_GATES | REQUIRED_SAMPLE_FLOOR_GATES) - seen_gate_ids):
    blocking_issues.append(f"{missing_gate}=missing")

artifacts = summary["artifacts"]
if not isinstance(artifacts, dict):
    raise SystemExit("invalid artifacts field")
for name in ("summaryJson", "summaryMarkdown", "screenshot"):
    artifact = artifacts.get(name)
    if not isinstance(artifact, str) or not pathlib.Path(artifact).is_file():
        raise SystemExit(f"missing {name} artifact")
if not (artifact_dir / "web-dist").is_dir():
    raise SystemExit("missing web-dist reproduction artifact")

if blocking_issues:
    print("blocking:" + ",".join(blocking_issues))
elif status == "fail":
    if not report_only_misses:
        raise SystemExit("failing summary without failed gates")
    print("report_only:" + ",".join(report_only_misses))
else:
    print("pass")
PY
); then
  echo "viewer performance collection failure: invalid summary artifact_dir=$artifact_dir probe_exit=$probe_status" >&2
  exit 1
fi

case "$summary_eval" in
  blocking:*)
    blocking_gates="${summary_eval#blocking:}"
    echo "viewer performance blocking gate failure: gates=$blocking_gates artifact_dir=$artifact_dir probe_exit=$probe_status" >&2
    exit 1
    ;;
  report_only:*)
    report_only_gates="${summary_eval#report_only:}"
    echo "viewer performance threshold miss (report-only): gates=$report_only_gates artifact_dir=$artifact_dir probe_exit=$probe_status"
    exit 0
    ;;
esac

if [[ "$probe_status" -ne 0 ]]; then
  echo "viewer performance collection failure: passing summary with probe failure artifact_dir=$artifact_dir probe_exit=$probe_status" >&2
  exit 1
fi

echo "viewer performance report: pass artifact_dir=$artifact_dir"
