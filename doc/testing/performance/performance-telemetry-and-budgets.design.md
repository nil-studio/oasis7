# 编译、运行时与前端性能遥测及预算系统设计

- 状态：`active`
- 主责：`qa_engineer`；编译门禁与 CI 规划器接线与 `repository_health_engineer` 协同，Runtime 遥测快照与 `runtime_engineer` 协同
- 配对需求文档：[编译、运行时与前端性能遥测及预算需求](performance-telemetry-and-budgets.prd.md)（`PRD-TESTING-PERF-001`）、[Viewer 当前 Web 性能采集与评测 Harness](viewer-current-web-performance-harness-2026-06-02.prd.md)
- 专项深钻与覆盖矩阵：[Compile Metrics V2 冷暖检查设计](compile-metrics-v2-warm-check.design.md)、[性能测试补测矩阵](performance-coverage-gap-matrix-2026-06-09.md)
- 审读基线：`nil-studio/oasis7@2b923e0ae3da919b7fcfb9d6ad818e827cfa12a5`

## 1. 问题、目标与非目标

### 1.1 问题与设计目标

工程与产品运行时的性能采集横跨构建期（Cargo 依赖图与冷暖检查）、服务端/模拟步进期（Runtime tick 四阶段与外部 LLM API 调用）以及客户端渲染期（Viewer Web 场景就绪、帧率、长任务与 DOM 交互）。三类遥测共享两个核心工程挑战：
1. **混杂信号失真**：若不隔离运行目录与包装器环境变量，编译缓存会污染冷暖对比；若不剥离外部 LLM API 网络往返，模型抖动会淹没本地步进热路径退化；若不区分未采集（`null`）与 `0 ms` 或把功能/加载/产物失灵与无头软件渲染 CPU 时序抖动混为一谈，门禁要么漏放渲染器退化与损坏工具链、要么因托管 Runner SwiftShader 软渲染开销频繁误拦正常 PR；
2. **门禁成本与反馈速度权衡**：全仓冷编译、多节点 P2P 长跑与真实浏览器渲染开销显著高于普通单测，必须通过精细的触发分层（`on-demand` / `required-scoped` 子门禁分层阻断 / `full-scoped` / `release`）守住日常 PR 10 分钟反馈预算。

本设计建立三大性能子系统的隔离采集架构、结构化摘要 schema 校验边界以及与 `oasis7-ci` 规划器的门禁衔接机制。

### 1.2 非目标

- 不在此设计中定义具体业务玩法数值平衡或 GPU 原生着色器底层剖析器（已退役的历史 native `perf_probe` / `viewer-owr4-stress` 不再恢复）。
- 不为尚未采集固定样本的 `touch-*` 触源码增量场景预设默认阻断阈值，也不将无头 SwiftShader 软件渲染（`rendererEligibility.eligible = false`）样本冒充为真实 GPU 硬件帧率基线。

## 2. 上游约束与需求承接

### 2.1 需求承接与分配表

| 上游条款（`path#fragment`） | 本设计条款（`#anchor`） | 具体 obligation 与适用条件 | 验证方法与证据 | 未覆盖范围与产品适用性 |
| --- | --- | --- | --- | --- |
| Trace refs: `O7-REQ-05e70cca-b222-4b2b-b3cd-2573c3b7270d`；[REQ-PERF-COMP-001](performance-telemetry-and-budgets.prd.md#req-perf-comp-001) | [编译遥测隔离采样与配对门禁](#compile-telemetry-and-gate-contract) | 为每个待测 checkout 分配独立外部 run-owned check/release target，归一离线锁定环境采集冷检查与可选 no-op warm 检查，由 `oasis7-ci compile-metrics-gate` fail-closed 校验唯一指标行、采样身份与显式阈值 | 编译量测契约脚本与原生 Rust 门禁单测：[`scripts/tests/ci-compile-metrics-contract.test.sh`](../../../scripts/tests/ci-compile-metrics-contract.test.sh)、[`tools/oasis7-ci/tests/maint_and_compile_gate.rs`](../../../tools/oasis7-ci/tests/maint_and_compile_gate.rs) | 产品适用性：N/A；reason=Rust 编译闭包、冷暖检查耗时与二进制体积工程遥测；scope=`scripts/ci-compile-metrics.sh`、`scripts/ci-compile-metrics-gate.py` 与 `tools/oasis7-ci/src/compile_metrics_gate.rs`。未覆盖触源码 `touch-*` 增量编译基线 |
| Trace refs: `O7-REQ-b78cfbf1-0c79-4cc0-ae2c-8e97470b2774`；[REQ-PERF-RT-001](performance-telemetry-and-budgets.prd.md#req-perf-rt-001) | [Runtime 四阶段滑动窗口预算、LLM 解耦与内环探针](#runtime-stage-budgets-and-llm-decoupling) | 维护 512 样本窗本地四阶段（`33/20/20/10 ms`）分位数与 `warn`/`critical` 健康状态，剥离有效 `llm_api` 延迟，在已产出决策追踪缺失 `latency_ms` 时累加 `llm_diagnostics_missing_latency_total` 并置位 `observability_degraded` 及节点状态告警，固定模块路由确定性内环探针输出 | 模拟器/宿主/链状态负载回归单测与确定性路由探针：[`crates/oasis7_simulator/src/runtime_perf.rs`](../../../crates/oasis7_simulator/src/runtime_perf.rs)、[`crates/oasis7_runtime_agent_host/src/tests/runner_runtime_perf.rs`](../../../crates/oasis7_runtime_agent_host/src/tests/runner_runtime_perf.rs)、[`crates/oasis7_chain_http_host/src/host/oasis7_chain_runtime_status_payload_runtime_perf_tests.rs`](../../../crates/oasis7_chain_http_host/src/host/oasis7_chain_runtime_status_payload_runtime_perf_tests.rs)、[`scripts/tests/runtime-module-routing-perf-harness.test.py`](../../../scripts/tests/runtime-module-routing-perf-harness.test.py)、[`scripts/tests/provider-parity-p0-runtime-perf.test.sh`](../../../scripts/tests/provider-parity-p0-runtime-perf.test.sh) | 产品适用性：N/A；reason=运行时本地阶段性能遥测结构与模块路由内环基准；scope=`RuntimePerfSnapshot`、`AgentRunner`、`status_payload_observability.rs` 与 `scripts/runtime-module-routing-perf-harness.sh`。不替代发布前多节点 P2P 长跑压测 |
| Trace refs: `O7-REQ-5c2fa480-57b8-4c7b-90ff-cfe74d69cdf8`；[REQ-PERF-WEB-001](performance-telemetry-and-budgets.prd.md#req-perf-web-001) | [Viewer Web 浏览器探针、三态样本判定与分层门禁边界](#viewer-web-perf-probe-and-gate) | 仅从 `.viewer-test-dist/` 加载测试产物采集 `readyMs`、DOM 加载、帧率/长任务、可信交互与像素世界运行态共 15 项子门禁，严格保持 `readyMs` 与 `interactionLatencies` 的 `null`/`skip` vs `0 ms` 三态边界，并在窄性能路径命中时执行“9 项确定性加载/采样/运行态门禁与产物损坏强阻断、6 项 SwiftShader 时序门禁 report-only”包装 | 前端性能聚合单测与分层包装契约测试：[`crates/oasis7_viewer/software_safe_src/performance_metrics.js`](../../../crates/oasis7_viewer/software_safe_src/performance_metrics.js)、[`crates/oasis7_viewer/software_safe_src/performance_metrics.test.js`](../../../crates/oasis7_viewer/software_safe_src/performance_metrics.test.js)、[`scripts/viewer-performance-report-only.sh`](../../../scripts/viewer-performance-report-only.sh)、[`scripts/tests/viewer-performance-report-only-contract.test.sh`](../../../scripts/tests/viewer-performance-report-only-contract.test.sh) | 产品适用性：N/A；reason=Viewer Web 浏览器端性能探针契约与 CI 分层门禁守卫；scope=`crates/oasis7_viewer/software_safe_src/performance_metrics.js`、`crates/oasis7_viewer/scripts/viewer-performance-probe.mjs`、`scripts/viewer-performance-probe.sh` 与 `scripts/viewer-performance-report-only.sh`。真实硬件 GPU headed 渲染剖析属独立 `full-scoped` 覆盖面 |

## 3. 当前状态、目标状态与差距

| 遥测子系统 | 当前状态（基线 `2b923e0a`） | 目标状态 | 剩余差距与演进边界 |
| --- | --- | --- | --- |
| Rust 编译与产物量测 | `ci-compile-metrics.sh` 支持单包依赖闭包、冷 `cargo check`、opt-in `--measure-warm-check`、可选冷 `release` 构建与体积采样；`ci-compile-metrics-gate.py` 委托 `oasis7-ci compile-metrics-gate` 强类型校验；低频高成本的独立三平台 `compile-metrics.yml` 已下线 | 按需本地 CLI 精准诊断大包拆分与 feature 裁剪净收益，零隐式假阈值 | 触源码增量场景（`touch-proto` 等）仅保留在 `compile-metrics-v2-warm-check.design.md` §11 方法规范中，按需立项实现 |
| Runtime 阶段预算与内环基准 | `RuntimePerfSnapshot` 已落地四阶段 512 样本统计、`llm_api` 解耦以及缺失 `llm_diagnostics.latency_ms` 时的 `observability_degraded` / `llm_diagnostics_missing_latency_total` 显式字段与节点 `runtime_perf_llm_latency_observability_degraded` 告警；`runtime-module-routing-perf-harness.sh` 提供稳定内环基准（历史首个 release 基线 `event_avg_ms=5.591`、`action_avg_ms=6.992`） | 关键纯本地热路径具备可机读快速基准，长稳压测聚焦跨节点与长窗退化 | 需进一步评估冷编译开销后再决定是否将路由内环探针纳入窄路径 `required-scoped` |
| Viewer Web 浏览器探针 | `performance_metrics.js` 与 `viewer-performance-probe.mjs` 已完整发布 `metrics.readyMs`、`baselines.{idle,dense}[].readyMs`、`ready_ms`（`smoke <= 5000 ms` / `release <= 3000 ms`）及全部 15 项子门禁；基于 17 轮托管 SwiftShader 实证校准，`viewer-performance-report-only.sh` 已将 9 项确定性加载/采样/运行态子门禁升格为强阻断，仅对 6 项 SwiftShader 时序门禁保留 `report-only` | 在零误伤无 GPU 托管 CI 的前提下，100% 拦截启动超时、采样丢帧/丢交互、WASM 渲染退化与探针产物损坏 | 真实硬件 GPU headed 渲染帧率基准保持在 `full-scoped` / 发布前同构硬件对照层，不将 SwiftShader CPU 软渲染时序当作硬件 FPS 基线 |

## 4. 边界、组件结构与设计条款

<a id="compile-telemetry-and-gate-contract"></a>
### 4.1 编译遥测隔离采样与配对门禁

编译量测由采集层（`scripts/ci-compile-metrics.sh`）与判定层（`scripts/ci-compile-metrics-gate.py` -> `oasis7-ci compile-metrics-gate`）两级组成（冷暖协议细节由 [Compile Metrics V2 专项设计](compile-metrics-v2-warm-check.design.md) 持有）：

1. **目录与环境变量物理隔离**：
   - 采集器在仓库工作区外部创建 run-owned 临时根目录，为 `current` 与可选 `baseline` 分别分配互不重叠的 `check-target` 与 `release-target`（仅 `CARGO_HOME` 注册表源码只读缓存可复用），严禁复用或污染开发者工作区内的 `target/`。
   - 计时前先完成离线宿主依赖预取，计时命令强制固定 `CARGO_INCREMENTAL=0`、卸载 `RUSTC_WRAPPER` 并附加 `--offline --locked`。
2. **冷/暖顺序不变量与源码不可变守卫**：
   - 冷 `cargo check` 永远先执行并写入 `cargo_check_seconds`；开启 `--measure-warm-check` 时紧接同一 `check-target` 执行完全相同参数的第二次 `cargo check` 并写入 `cargo_check_warm_seconds` 与 warm 身份位。
   - 采样前后校验工作区状态，任何期间源码修改立即终止并判为失败。
3. **Fail-Closed 配对比较器**：
   - `comparison.json` 中的 `metric_rows` 必须按已知指标名唯一出现，且 `baseline` / `current` 为有限非负数、`delta` 为有限数；除“未启用 warm 阈值且 `cargo_check_warm_seconds` 基线为 `0` 时允许 `percent: null`（渲染为 `n/a`）”外，任何缺失字段、身份不匹配、非有限数值或阈值下的零基线一律返回非零退出码。

<a id="runtime-stage-budgets-and-llm-decoupling"></a>
### 4.2 Runtime 四阶段滑动窗口预算、LLM 解耦与内环探针

1. **本地四阶段有界采样器（`RuntimePerfSnapshot`）**：
   - 维护固定容量 512 的环形样本窗，分别记录 `tick`（预算 `33 ms`）、`decision`（预算 `20 ms`）、`action_execution`（预算 `20 ms`）与 `callback`（预算 `10 ms`）。
   - 健康度状态机仅消费这四个本地阶段：全部无样本时为 `unknown`；任一已采样阶段 `p95` 超过预算或累计超预算比例 $\ge 50{,}000\text{ ppm}$（5%）时判为 `warn`；`p95` 超过 2 倍预算或超预算比例 $\ge 200{,}000\text{ ppm}$（20%）时判为 `critical`；`bottleneck` 取已采样本地阶段中 `p95` 最大者。
2. **外部模型调用延迟剥离与显式缺失诊断降级标识**：
   - 存在 `AgentDecisionTrace.llm_diagnostics.latency_ms` 时，`sample_llm_api_latency_from_trace` 提取耗时并从对应周期的总 `decision` 与 `tick` 时长中扣除 `llm_api`（下限截断为 `0`），将 `llm_api` 记入独立的 `1000 ms` 诊断通道，避免公网抖动触发本地 Runtime `critical` 误报；无追踪纯本地规则智能体（`decision_trace = None`）以及显式 `latency_ms = Some(0)` 的本地短路决策均保持 `missing_diagnostics_latency = false`。
   - 当已产出的 `AgentDecisionTrace` 缺失 `llm_diagnostics` 或 `latency_ms = None` 时，`AgentRunner::record_decision_runtime_samples` 不伪造扣除额，而是调用 `RuntimePerfCollector::record_missing_llm_api_latency()` 累加 `llm_diagnostics_missing_latency_total` 并在 `RuntimePerfSnapshot` 上置位 `observability_degraded = true`（`#[serde(default)]` 兼容历史快照反序列化，直至 `reset_runtime_perf()` 清零）；`oasis7_chain_runtime` 状态负载观测层检测到 `is_observability_degraded()` 时同步发出 `runtime_perf_llm_latency_observability_degraded` 告警，阻止下游把未解耦样本误判为纯净本地延迟。
3. **确定性模块路由内环探针（`runtime-module-routing-perf-harness.sh`）**：
   - 固定随机种子与合成事件批次，在确定性负载下测量模块路由分发与动作执行平均耗时（`event_avg_ms` / `action_avg_ms`），输出结构化摘要供回归对比，避免整局仿真噪声干扰微架构优化评估。

<a id="viewer-web-perf-probe-and-gate"></a>
### 4.3 Viewer Web 浏览器探针、三态样本判定与分层门禁边界

1. **测试专用 Bundle 与 `readyMs` 端到端采样边界**：
   - 探针强制依赖 `npm --prefix crates/oasis7_viewer run build:viewer:visual-test` 产出的 `.viewer-test-dist/`，等待 `pixelWorldRuntimeStatus === "ready"` 且 `pixelWorldRuntimeSource === "wasm_bindgen_runtime"` 后注入高密度合成世界快照（默认 `smoke` 采样 `idle` 2 轮 + `dense 288 agents / 96 locations` 2 轮）并等待双 `requestAnimationFrame` 落帧，将该端到端场景注入就绪耗时记为 `readyMs`；随后驱动 `rAF` 帧采样、`PerformanceObserver` 长任务统计及可信键盘 Enter 交互采样。生产 `dist` 构建零测试探针侵入。
2. **缺失值与零值的三态代数不变量**：
   - 统计管线 `summarizeViewerPerformance -> evaluateViewerPerformance -> buildViewerPerformanceMarkdown` 对 `interactionLatencies` 与 `readyMs` 一致保留 `null` 与数值 `0` 的类型边界：
     - `interactionLatencies` 为空或未提供时，`interactionSamples = 0`、`interactionP95Ms = null`，`interaction_p95_ms` 门禁为 `skip`（而 `interaction_samples` 门禁为 `fail`）；真实 `[0]` 时记为 `1` 个样本、`0 ms`。
     - `readyMs` 未提供、`null`、`NaN` 或负值时，`metrics.readyMs = null`、`baselines.{idle,dense}[].readyMs = null`，`ready_ms` 门禁为 `skip`；真实 `0` 时记为 `0 ms` 并对比 `maxReadyMs`（`smoke: 5000 ms`、`release: 3000 ms`，支持 `--max-ready-ms` CLI 覆盖），超阈值判为 `fail`。
3. **托管 Linux CI（SwiftShader）17 轮实证噪音校准与子门禁分层**：
   - 对 Hosted Linux CI `viewer-js-required`（Run `51332348978`..`51518745908`，`N = 17`）产出的真实构件校准表明，17/17 轮托管无头容器均运行于 `ANGLE (Google, Vulkan 1.3.0 (SwiftShader Device (Subzero) (0x0000C0DE)), SwiftShader driver)`（`rendererEligibility.eligible = false`）：

| 子门禁 / 指标 | `smoke` 阈值 | 17 轮托管实测（`min / median / max`） | 托管达标率 | CI 分层策略 |
| --- | --- | --- | --- | --- |
| `ready_ms`（`metrics.readyMs`） | `<= 5000 ms` | `40.40 / 810.40 / 1257.00 ms`（峰值裕度 `3.98x`） | `17 / 17`（100%） | **Blocking** |
| `dom_content_loaded_ms` | `<= 3000 ms` | `486.10 / 567.60 / 1179.90 ms`（峰值裕度 `2.54x`） | `17 / 17`（100%） | **Blocking** |
| `load_event_ms` | `<= 3500 ms` | `529.00 / 611.90 / 1241.20 ms`（峰值裕度 `2.82x`） | `17 / 17`（100%） | **Blocking** |
| `frame_samples` / `interaction_samples` | `>= 90` / `>= 1` | `93..122`（中位 `106`）/ 恒为 `20` | `17 / 17`（100%） | **Blocking** |
| `pixel_world_runtime_status` / `source` / `rendered_canvas_count` / `fallback_shell_count` | `ready` / `wasm_bindgen_runtime` / `>= 1` / `<= 0` | `ready` / `wasm_bindgen_runtime` / `1` / `0` | `17 / 17`（100%） | **Blocking** |
| `fps_avg` / `frame_p95_ms` / `frame_p99_ms` | `>= 45` / `<= 24 ms` / `<= 50 ms` | `36.97..48.77`（中位 `42.28`）/ `50.00..116.70 ms` / `66.70..233.40 ms` | `4/17` / `0/17` / `0/17` | `Report-Only`（SwiftShader 软渲染） |
| `long_task_count` / `long_task_total_ms` / `interaction_p95_ms` | `<= 3` / `<= 200 ms` / `<= 200 ms` | `5..6` / `396.00..664.00 ms` / `155.60..580.30 ms`（中位 `367.20 ms`） | `0/17` / `0/17` / `3/17` | `Report-Only`（SwiftShader 软渲染） |

4. **CI 窄路径规划与 `viewer-performance-report-only.sh` 分层退出契约**：
   - `oasis7-ci` 规划器将常规 Viewer 组件改动路由至快速 `viewer_js_required`，仅当变更触及性能探针脚本、`performance_metrics.js` 或其性能契约测试时才调度 `viewer_performance_report`。
   - 包装器严格区分“全部达标”“仅 SwiftShader 时序越界”“9 项确定性门禁退化”与“探针产物失灵”四类状态：

| 探针执行结果与产物状态 | `viewer-performance-report-only.sh` 退出行为 | 设计依据 |
| --- | --- | --- |
| 三件套与 `web-dist` 齐全，9 项阻断子门禁全部 `pass` 且 `summary.status = pass`（`probe_exit = 0`） | 退出码 `0`（`viewer performance report: pass`） | 探针链路、确定性门禁与硬件性能阈值全部健康 |
| 三件套与 `web-dist` 齐全，9 项阻断子门禁全部 `pass`，仅 6 项 SwiftShader 时序子门禁存在 `fail` | 退出码 `0`（输出 `viewer performance threshold miss (report-only)` 并归档完整构件） | 隔离无 GPU 托管容器 SwiftShader CPU 软渲染时序开销，保留卡顿签名供构件审计而不误拦交付 |
| 9 项确定性阻断子门禁中任一项为 `fail`、意外 `skip` 或缺失（即使同时伴随 SwiftShader 时序 `fail`），或出现未知新门禁 `fail` | **非零退出（`viewer performance blocking gate failure`，阻断 `required-gate`）** | 即时拦截场景注入超时、采样丢失、WASM 渲染降级或 fallback shell 回退 |
| `web-dist`、`summary.json`、`summary.md` 或截图缺失，JSON 损坏，或探针进程异常退出却写出 `status = pass` | **非零退出（`viewer performance collection failure`，阻断 `required-gate`）** | 防止探针崩溃、静默空跑或产物写坏导致性能观测失明 |

## 5. 验证与回归保护

- **编译遥测与比较器回归**：[`scripts/tests/ci-compile-metrics-contract.test.sh`](../../../scripts/tests/ci-compile-metrics-contract.test.sh)（使用受控桩 Cargo 验证冷/暖参数身份、外部 target 隔离、源码改动阻断与报告输出）及 [`tools/oasis7-ci/tests/maint_and_compile_gate.rs`](../../../tools/oasis7-ci/tests/maint_and_compile_gate.rs)（验证强类型数值与阈值 fail-closed 逻辑）。
- **Runtime 阶段解耦与路由探针回归**：[`scripts/tests/runtime-module-routing-perf-harness.test.py`](../../../scripts/tests/runtime-module-routing-perf-harness.test.py) 与 [`scripts/tests/provider-parity-p0-runtime-perf.test.sh`](../../../scripts/tests/provider-parity-p0-runtime-perf.test.sh)。
- **前端性能统计与分层门禁边界回归**：[`crates/oasis7_viewer/software_safe_src/performance_metrics.test.js`](../../../crates/oasis7_viewer/software_safe_src/performance_metrics.test.js) 与 [`scripts/tests/viewer-performance-report-only-contract.test.sh`](../../../scripts/tests/viewer-performance-report-only-contract.test.sh)。

## 6. 设计决策与长期风险

| 决策 | 选定方案与依据 | 风险与缓释措施 |
| --- | --- | --- |
| 下线低频三平台 `compile-metrics.yml` 工作流，保留本地 CLI + 强类型 Rust 门禁校验器 | 三平台双 checkout 冷编译单次耗时高且日常少有人触发，保留在 `.github/workflows/` 徒增控制面维护负担；本地按需运行配合 `oasis7-ci compile-metrics-gate` 足以支撑拆包前后精确对照 | 若后续大包解耦完成后需自动防膨胀守卫，优先基于窄路径触发轻量元数据依赖闭包检查，而非全平台冷重编 |
| Viewer 性能 smoke 采用“产物契约 + 9 项确定性加载/采样/运行态门禁强阻断，6 项 SwiftShader 时序门禁 report-only” | 17 轮托管 CI 实证表明无 GPU runner 固定落入 SwiftShader 软渲染，硬卡硬件级 `fps_avg` / `frame_p95_ms` / `interaction_p95_ms` 会导致 76%~100% 假红灯；而 `ready_ms`、DOM 加载、采样数与 WASM 运行态在 17/17 轮均具备 `2.5x~4.0x` 裕度且 100% 稳定 | 真实硬件 GPU 帧率与 P95 交互预算仅在 `rendererEligibility.eligible = true` 的同构硬件 runner 或发布前 headed GPU 会话中作为硬阻断依据 |
