# oasis7 Viewer：当前 Web 性能采集与评测 Harness（2026-06-02）

- 可变 task 状态与历史: PR、实际 CI 与评审记录（Issue 按需）
- 上游统一性能需求契约: [编译、运行时与前端性能遥测及预算需求](performance-telemetry-and-budgets.prd.md#req-perf-web-001)
- 配对系统设计: [编译、运行时与前端性能遥测及预算系统设计](performance-telemetry-and-budgets.design.md#viewer-web-perf-probe-and-gate)

Trace refs: O7-REQ-5c2fa480-57b8-4c7b-90ff-cfe74d69cdf8；本专项文档细化 `REQ-PERF-WEB-001` 的浏览器端采样字段、缺样本三态判读与 CLI 用法。

## 目标
- Problem Statement: 当前 `crates/oasis7_viewer` canonical `viewer` Web 入口使用时出现卡顿感，而历史 `viewer-owr4-stress` / `perf_probe` 入口已经不再是活跃实现，缺少可执行的当前 viewer 性能门禁。
- Proposed Solution: 新增 `scripts/viewer-performance-probe.sh` / `crates/oasis7_viewer/scripts/viewer-performance-probe.mjs`，使用 repo 既有 `agent-browser` 链路在真实浏览器里注入合成高密度快照，采集场景注入就绪耗时（`readyMs`）、rAF frame timing、FPS、Long Task、DOMContentLoaded/load event、可信交互延迟、像素世界运行态/DOM 规模与截图，并输出 JSON/Markdown gate 结果。
- Success Criteria:
  - SC-1: harness 可从 repo root 和 `crates/oasis7_viewer` 两处启动。
  - SC-2: 输出 `summary.json`、`summary.md`、截图，并在 gate fail 时返回非零退出。
  - SC-3: 核心指标统计与 gate 判定有 Vitest 覆盖。
  - SC-4: `testing-manual.md` 不再把历史 `viewer-owr4-stress` 作为当前活跃 Viewer 性能入口。
  - SC-5: 可选 interaction p95 与 `readyMs` 在统计、gate 与 Markdown 中一致区分缺样本和有效 `0 ms`，按下文缺样本合同验收。

## 范围
- In scope:
  - Browser-side FPS and frame interval p50 / p95 / p99 / max.
  - Long Task count / total / max when browser exposes `PerformanceObserver`.
  - DOMContentLoaded / load event readiness timing plus scene injection `readyMs` (`metrics.readyMs` and `baselines.{idle,dense}[].readyMs`).
  - Optional interaction latency fields in the artifact schema.
  - Pixel-world WASM runtime status/source, rendered canvas/fallback shell counts, DOM node count, interactive element count, viewport/browser metadata and screenshot.
  - `smoke` (`maxReadyMs: 5000 ms`) and `release` (`maxReadyMs: 3000 ms`) threshold profiles plus CLI threshold overrides (including `--max-ready-ms`).
- Out of scope:
  - GPU timestamp, drawcall, VRAM, WebGL pass timing, or external telemetry systems.
  - Runtime rule changes or LLM behavior tuning.
  - Reviving deleted `viewer-owr4-stress` as an active operator surface.

## 接口 / 数据
- Active commands:
  - 先执行 `npm --prefix crates/oasis7_viewer run build:viewer:visual-test`；probe 只从 `.viewer-test-dist/` 读取显式测试产物，release 产物不含测试 API。
  - `./scripts/viewer-performance-probe.sh --profile smoke`
  - `./scripts/viewer-performance-probe.sh --profile release --duration-ms 8000`
  - `npm --prefix crates/oasis7_viewer run test:performance -- --profile smoke`
- Artifacts:
  - `output/playwright/viewer-performance/<run-id>/summary.json`
  - `output/playwright/viewer-performance/<run-id>/summary.md`
  - `output/playwright/viewer-performance/<run-id>/viewer-performance.png`
- Gate fields（共 15 项）:
  - 9 项确定性加载、采样完备性与像素世界运行态子门禁（CI `viewer-performance-report-only.sh` 强阻断）：`frame_samples`、`dom_content_loaded_ms`、`load_event_ms`、`ready_ms`、`interaction_samples`、`pixel_world_runtime_status`、`pixel_world_runtime_source`、`rendered_canvas_count`、`fallback_shell_count`
  - 6 项在无 GPU 托管 SwiftShader 环境下受软渲染限制的时序子门禁（CI `report-only` 告警，探针直跑仍返回非零）：`fps_avg`、`frame_p95_ms`、`frame_p99_ms`、`long_task_count`、`long_task_total_ms`、`interaction_p95_ms`

### 可选交互指标与 `readyMs` 的缺样本与采样语义

本节规范源自历史跟踪 [#3425](https://github.com/nil-studio/oasis7/issues/3425) / [#4429](https://github.com/nil-studio/oasis7/issues/4429) 并经 [#10824](https://github.com/nil-studio/oasis7/issues/10824) 扩展至 `readyMs`。当前 `crates/oasis7_viewer/scripts/viewer-performance-probe.mjs` 已采集场景注入 `readyMs` 与浏览器可信 Enter→DOM/两帧交互样本，`crates/oasis7_viewer/software_safe_src/performance_metrics.test.js` 区分无样本/非法负值时 `ready_ms` 与 `interaction_p95_ms` gate 保持 `skip`（而 `interaction_samples` 样本数门禁为 `fail`）；该浏览器端指标不升格为 Runtime/网络性能或正式 P6 证据。`summarizeViewerPerformance → evaluateViewerPerformance → buildViewerPerformanceMarkdown` 必须保留同一三态语义，不能在数值转换时把缺失值 `null` 变成 `0`。

| 原始输入（`interactionLatencies` / `readyMs`） | `metrics` 导出字段 | 对应 gate（`interaction_p95_ms` / `ready_ms`）的 `actual` / `status` | Markdown 判读 |
| --- | --- | --- | --- |
| 缺失、`[]`、`null`、`NaN` 或负值 | `interactionSamples=0, interactionP95Ms=null` / `readyMs=null` | `null` / `skip` | 指标和 gate actual 显示未采样或缺值占位 `-`，保留 `skip`（与样本数门禁或 CI 阻断包装校验区分），不得显示为 `0 ms` 或单项 `pass` |
| 有效 `[0]` 或 `readyMs=0` | `interactionSamples=1, interactionP95Ms=0` / `readyMs=0` | `0` / `pass`（按阈值 `<=` 判定） | 显示有效 `0 ms` 与 `pass`，不得当作缺样本 |
| 有效非负样本且超过阈值 | 实际样本统计值 / 实际 `readyMs` | 实际值 / `fail` | 显示实际值与 `fail` 判定，不得跳过 |

交互延迟或 `readyMs` 在无样本时单项 gate 保持 `skip`；但在托管 CI 包装器 `scripts/viewer-performance-report-only.sh` 中，9 项确定性阻断子门禁（含 `ready_ms`、`interaction_samples`、DOM 加载与像素世界运行态/画布计数）要求必须显式存在且为 `pass`（任一 `fail`、`skip` 或缺失，以及产物损坏或进程崩溃伪造 `pass`，均直接非零阻断 `required-gate`），仅 6 项 SwiftShader 时序门禁在无 GPU 托管容器上保持 `report-only` 告警（与[性能补测矩阵](performance-coverage-gap-matrix-2026-06-09.md)及上游 [REQ-PERF-WEB-001](performance-telemetry-and-budgets.prd.md#req-perf-web-001) 一致）。

## 里程碑
- VCPH-1: 新增当前 `crates/oasis7_viewer` 可执行浏览器性能 probe。
- VCPH-2: 新增核心指标统计与 gate 判定单测。
- VCPH-3: 增加 repo root wrapper 与 npm script。
- VCPH-4: 更新 `testing-manual.md`，移除旧 `viewer-owr4-stress` 作为当前活跃入口的口径。
- VCPH-5: 正式发布 `metrics.readyMs` / `ready_ms` 子门禁并完成托管 CI 9 阻断 / 6 SwiftShader `report-only` 分层校准（`#10824` / `#10833`）。

## 风险
- Browser automation infra failure must be reported separately from performance gate failure.
- Headless browser timing under SwiftShader software rendering differs from headed GPU sessions; CI keeps `rendererEligibility.eligible = false` explicit and restricts `report-only` tolerance strictly to the 6 CPU-bound timing gates.
- Long Task support depends on browser `PerformanceObserver`; missing support should not be treated as a pass for frame timing gates.

## 验证
- SC-5 定向回归：在 `crates/oasis7_viewer/software_safe_src/performance_metrics.test.js`（`npm --prefix crates/oasis7_viewer run test:perf-harness`）与 `scripts/tests/viewer-performance-report-only-contract.test.sh` 中，串联验证三态缺样本防伪与 CI 9 阻断 / 6 `report-only` 边界。
- Required narrow checks:
  - `npm --prefix crates/oasis7_viewer run test:perf-harness`
  - `bash ./scripts/tests/viewer-performance-report-only-contract.test.sh`
  - `./scripts/viewer-performance-probe.sh --profile smoke --duration-ms 1000 --min-frame-samples 20 --min-fps 20`
  - `git diff --check`
- Broader follow-up when chasing player-visible lag:
  - Run the release profile in a headed GPU browser (`rendererEligibility.eligible = true`) and compare `summary.json` between commits.
  - Preserve failing summaries as lag signatures before changing UI layout or rendering behavior.
