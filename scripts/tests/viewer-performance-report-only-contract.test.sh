#!/usr/bin/env bash
set -euo pipefail

repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
helper="$repo_root/scripts/viewer-performance-report-only.sh"
probe_source="$repo_root/crates/oasis7_viewer/scripts/viewer-performance-probe.mjs"
workflow="$repo_root/.github/workflows/rust.yml"
tmp_root=$(mktemp -d)
trap 'rm -rf "$tmp_root"' EXIT

grep -Fq 'case "--out-dir": options.outDir = next(); break;' "$probe_source"
grep -Fq 'case "--max-ready-ms": options.thresholds.maxReadyMs = Number(next()); break;' "$probe_source"
grep -Fq 'summary.artifacts = { summaryJson: summaryJsonPath, summaryMarkdown: summaryMdPath, screenshot: screenshotPath };' "$probe_source"
grep -Fq "path: output/ci/viewer-performance/**" "$workflow"
grep -Fq "if-no-files-found: error" "$workflow"

make_probe() {
  local mode="$1"
  local probe="$tmp_root/probe-$mode.sh"
  cat >"$probe" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
out_dir=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --out-dir) out_dir="$2"; shift 2 ;;
    *) shift ;;
  esac
done

write_artifacts() {
  mkdir -p "$out_dir/web-dist"
  : >"$out_dir/viewer-performance.png"
  : >"$out_dir/summary.md"
}

blocking_pass_gates='{"id":"frame_samples","status":"pass"},{"id":"interaction_samples","status":"pass"},{"id":"dom_content_loaded_ms","status":"pass"},{"id":"load_event_ms","status":"pass"},{"id":"ready_ms","status":"pass"},{"id":"pixel_world_runtime_status","status":"pass"},{"id":"pixel_world_runtime_source","status":"pass"},{"id":"rendered_canvas_count","status":"pass"},{"id":"fallback_shell_count","status":"pass"}'

case "${PROBE_MODE:?}" in
  threshold_miss)
    write_artifacts
    cat >"$out_dir/summary.json" <<JSON
{"status":"fail","scenario":{"name":"dense"},"metrics":{"fpsAvg":38.5,"readyMs":810.45},"gates":[$blocking_pass_gates,{"id":"fps_avg","status":"fail"},{"id":"frame_p95_ms","status":"fail"},{"id":"frame_p99_ms","status":"fail"},{"id":"long_task_count","status":"fail"},{"id":"long_task_total_ms","status":"fail"},{"id":"interaction_p95_ms","status":"fail"}],"browser":{"userAgent":"fixture"},"viewport":{"width":1,"height":1},"artifacts":{"summaryJson":"$out_dir/summary.json","summaryMarkdown":"$out_dir/summary.md","screenshot":"$out_dir/viewer-performance.png"}}
JSON
    exit 1
    ;;
  pass)
    write_artifacts
    cat >"$out_dir/summary.json" <<JSON
{"status":"pass","scenario":{"name":"dense"},"metrics":{"fpsAvg":60,"readyMs":420.1},"gates":[$blocking_pass_gates,{"id":"fps_avg","status":"pass"}],"browser":{"userAgent":"fixture"},"viewport":{"width":1,"height":1},"artifacts":{"summaryJson":"$out_dir/summary.json","summaryMarkdown":"$out_dir/summary.md","screenshot":"$out_dir/viewer-performance.png"}}
JSON
    exit 0
    ;;
  blocking_ready_fail)
    write_artifacts
    cat >"$out_dir/summary.json" <<JSON
{"status":"fail","scenario":{"name":"dense"},"metrics":{"fpsAvg":38.5,"readyMs":6200},"gates":[{"id":"frame_samples","status":"pass"},{"id":"interaction_samples","status":"pass"},{"id":"dom_content_loaded_ms","status":"pass"},{"id":"load_event_ms","status":"pass"},{"id":"ready_ms","status":"fail"},{"id":"pixel_world_runtime_status","status":"pass"},{"id":"pixel_world_runtime_source","status":"pass"},{"id":"rendered_canvas_count","status":"pass"},{"id":"fallback_shell_count","status":"pass"},{"id":"fps_avg","status":"fail"}],"browser":{"userAgent":"fixture"},"viewport":{"width":1,"height":1},"artifacts":{"summaryJson":"$out_dir/summary.json","summaryMarkdown":"$out_dir/summary.md","screenshot":"$out_dir/viewer-performance.png"}}
JSON
    exit 1
    ;;
  blocking_ready_skip)
    write_artifacts
    cat >"$out_dir/summary.json" <<JSON
{"status":"pass","scenario":{"name":"dense"},"metrics":{"fpsAvg":60,"readyMs":null},"gates":[{"id":"frame_samples","status":"pass"},{"id":"interaction_samples","status":"pass"},{"id":"dom_content_loaded_ms","status":"pass"},{"id":"load_event_ms","status":"pass"},{"id":"ready_ms","status":"skip"},{"id":"pixel_world_runtime_status","status":"pass"},{"id":"pixel_world_runtime_source","status":"pass"},{"id":"rendered_canvas_count","status":"pass"},{"id":"fallback_shell_count","status":"pass"},{"id":"fps_avg","status":"pass"}],"browser":{"userAgent":"fixture"},"viewport":{"width":1,"height":1},"artifacts":{"summaryJson":"$out_dir/summary.json","summaryMarkdown":"$out_dir/summary.md","screenshot":"$out_dir/viewer-performance.png"}}
JSON
    exit 0
    ;;
  blocking_runtime_fail)
    write_artifacts
    cat >"$out_dir/summary.json" <<JSON
{"status":"fail","scenario":{"name":"dense"},"metrics":{"fpsAvg":38.5,"readyMs":510},"gates":[{"id":"frame_samples","status":"pass"},{"id":"interaction_samples","status":"pass"},{"id":"dom_content_loaded_ms","status":"pass"},{"id":"load_event_ms","status":"pass"},{"id":"ready_ms","status":"pass"},{"id":"pixel_world_runtime_status","status":"fail"},{"id":"pixel_world_runtime_source","status":"fail"},{"id":"rendered_canvas_count","status":"fail"},{"id":"fallback_shell_count","status":"fail"},{"id":"fps_avg","status":"fail"}],"browser":{"userAgent":"fixture"},"viewport":{"width":1,"height":1},"artifacts":{"summaryJson":"$out_dir/summary.json","summaryMarkdown":"$out_dir/summary.md","screenshot":"$out_dir/viewer-performance.png"}}
JSON
    exit 1
    ;;
  blocking_gate_missing)
    write_artifacts
    cat >"$out_dir/summary.json" <<JSON
{"status":"fail","scenario":{"name":"dense"},"metrics":{"fpsAvg":38.5},"gates":[{"id":"fps_avg","status":"fail"}],"browser":{"userAgent":"fixture"},"viewport":{"width":1,"height":1},"artifacts":{"summaryJson":"$out_dir/summary.json","summaryMarkdown":"$out_dir/summary.md","screenshot":"$out_dir/viewer-performance.png"}}
JSON
    exit 1
    ;;
  frame_samples_swiftshader_miss)
    write_artifacts
    cat >"$out_dir/summary.json" <<JSON
{"status":"fail","scenario":{"name":"dense"},"metrics":{"fpsAvg":31.2,"frameSamples":78,"readyMs":640.0},"gates":[{"id":"frame_samples","status":"fail","actual":78,"threshold":90},{"id":"interaction_samples","status":"pass"},{"id":"dom_content_loaded_ms","status":"pass"},{"id":"load_event_ms","status":"pass"},{"id":"ready_ms","status":"pass"},{"id":"pixel_world_runtime_status","status":"pass"},{"id":"pixel_world_runtime_source","status":"pass"},{"id":"rendered_canvas_count","status":"pass"},{"id":"fallback_shell_count","status":"pass"},{"id":"fps_avg","status":"fail"}],"browser":{"userAgent":"fixture"},"viewport":{"width":1,"height":1},"artifacts":{"summaryJson":"$out_dir/summary.json","summaryMarkdown":"$out_dir/summary.md","screenshot":"$out_dir/viewer-performance.png"}}
JSON
    exit 1
    ;;
  frame_samples_zero)
    write_artifacts
    cat >"$out_dir/summary.json" <<JSON
{"status":"fail","scenario":{"name":"dense"},"metrics":{"fpsAvg":0,"frameSamples":0,"readyMs":640.0},"gates":[{"id":"frame_samples","status":"fail","actual":0,"threshold":90},{"id":"interaction_samples","status":"pass"},{"id":"dom_content_loaded_ms","status":"pass"},{"id":"load_event_ms","status":"pass"},{"id":"ready_ms","status":"pass"},{"id":"pixel_world_runtime_status","status":"pass"},{"id":"pixel_world_runtime_source","status":"pass"},{"id":"rendered_canvas_count","status":"pass"},{"id":"fallback_shell_count","status":"pass"}],"browser":{"userAgent":"fixture"},"viewport":{"width":1,"height":1},"artifacts":{"summaryJson":"$out_dir/summary.json","summaryMarkdown":"$out_dir/summary.md","screenshot":"$out_dir/viewer-performance.png"}}
JSON
    exit 1
    ;;
  frame_samples_skip)
    write_artifacts
    cat >"$out_dir/summary.json" <<JSON
{"status":"pass","scenario":{"name":"dense"},"metrics":{"fpsAvg":60,"readyMs":420.0},"gates":[{"id":"frame_samples","status":"skip","actual":null,"threshold":90},{"id":"interaction_samples","status":"pass"},{"id":"dom_content_loaded_ms","status":"pass"},{"id":"load_event_ms","status":"pass"},{"id":"ready_ms","status":"pass"},{"id":"pixel_world_runtime_status","status":"pass"},{"id":"pixel_world_runtime_source","status":"pass"},{"id":"rendered_canvas_count","status":"pass"},{"id":"fallback_shell_count","status":"pass"}],"browser":{"userAgent":"fixture"},"viewport":{"width":1,"height":1},"artifacts":{"summaryJson":"$out_dir/summary.json","summaryMarkdown":"$out_dir/summary.md","screenshot":"$out_dir/viewer-performance.png"}}
JSON
    exit 0
    ;;
  frame_samples_missing)
    write_artifacts
    cat >"$out_dir/summary.json" <<JSON
{"status":"pass","scenario":{"name":"dense"},"metrics":{"fpsAvg":60,"readyMs":420.0},"gates":[{"id":"interaction_samples","status":"pass"},{"id":"dom_content_loaded_ms","status":"pass"},{"id":"load_event_ms","status":"pass"},{"id":"ready_ms","status":"pass"},{"id":"pixel_world_runtime_status","status":"pass"},{"id":"pixel_world_runtime_source","status":"pass"},{"id":"rendered_canvas_count","status":"pass"},{"id":"fallback_shell_count","status":"pass"}],"browser":{"userAgent":"fixture"},"viewport":{"width":1,"height":1},"artifacts":{"summaryJson":"$out_dir/summary.json","summaryMarkdown":"$out_dir/summary.md","screenshot":"$out_dir/viewer-performance.png"}}
JSON
    exit 0
    ;;
  missing_summary) exit 1 ;;
  invalid_summary)
    mkdir -p "$out_dir"
    printf '{invalid json\n' >"$out_dir/summary.json"
    exit 1
    ;;
esac
EOF
  chmod +x "$probe"
  printf '%s\n' "$probe"
}

run_probe() {
  local mode="$1"
  local out_dir="$tmp_root/$mode"
  local probe
  probe=$(make_probe "$mode")
  PROBE_MODE="$mode" \
  OASIS7_LOCAL_CHECK=0 \
  OASIS7_VIEWER_PERFORMANCE_PROBE_COMMAND="$probe" \
  OASIS7_VIEWER_PERFORMANCE_ARTIFACT_DIR="$out_dir" \
    "$helper" >"$tmp_root/$mode.log" 2>&1
}

if ! run_probe threshold_miss; then
  echo "SwiftShader timing threshold miss must remain report-only when all 9 blocking gates pass" >&2
  exit 1
fi
grep -Fq 'viewer performance threshold miss (report-only)' "$tmp_root/threshold_miss.log"
grep -Fq "artifact_dir=$tmp_root/threshold_miss" "$tmp_root/threshold_miss.log"

if ! run_probe frame_samples_swiftshader_miss; then
  echo "contended SwiftShader positive frame_samples miss (e.g. 78 < 90) must remain report-only" >&2
  exit 1
fi
grep -Fq 'gates=frame_samples,fps_avg' "$tmp_root/frame_samples_swiftshader_miss.log"

if run_probe pass; then :; else
  echo "valid passing collection must pass" >&2
  exit 1
fi

for pair in \
  "blocking_ready_fail:ready_ms=fail" \
  "blocking_ready_skip:ready_ms=skip" \
  "blocking_runtime_fail:pixel_world_runtime_status=fail" \
  "blocking_gate_missing:ready_ms=missing" \
  "frame_samples_zero:frame_samples=zero" \
  "frame_samples_skip:frame_samples=skip" \
  "frame_samples_missing:frame_samples=missing"; do
  mode="${pair%%:*}"
  expected_token="${pair#*:}"
  if run_probe "$mode"; then
    echo "$mode must block viewer-performance-report-only" >&2
    exit 1
  fi
  grep -Fq 'viewer performance blocking gate failure' "$tmp_root/$mode.log"
  grep -Fq "$expected_token" "$tmp_root/$mode.log"
done

for mode in missing_summary invalid_summary; do
  if run_probe "$mode"; then
    echo "$mode must block required-gate collection" >&2
    exit 1
  fi
  grep -Fq 'viewer performance collection failure' "$tmp_root/$mode.log"
done

echo "viewer-performance-report-only contract: passed"
