# 编译、运行时与前端性能遥测及预算需求

- 文档 ID：`PRD-TESTING-PERF-001`
- 状态：`active`
- 主责：`qa_engineer`；编译闭包与 CI 控制面入口与 `repository_health_engineer` 协同，Runtime 热路径预算与 `runtime_engineer` 协同
- 上游：[testing 主 PRD](../prd.md#testing-sc-1)
- 配对系统设计：[编译、运行时与前端性能遥测及预算系统设计](performance-telemetry-and-budgets.design.md)、[Compile Metrics V2 冷暖检查专项设计](compile-metrics-v2-warm-check.design.md)
- 相邻契约与覆盖矩阵：[性能测试补测矩阵](performance-coverage-gap-matrix-2026-06-09.md)、[Viewer 当前 Web 性能采集与评测 Harness](viewer-current-web-performance-harness-2026-06-02.prd.md)
- 审读基线：`nil-studio/oasis7@2b923e0ae3da919b7fcfb9d6ad818e827cfa12a5`

## 1. 定位、目标与非目标

### 1.1 目标

代码功能正确性门禁无法自动拦截“编译闭包悄然膨胀、Runtime 步进内环退化、外部模型高延迟掩盖本地瓶颈、或前端页面在持续快照流下掉帧卡顿”等渐进性能劣化；反之，若在缺乏稳定基线与噪声边界时盲目把所有性能探针塞进全量日常 PR 阻断门禁，又会显著拖慢交付节奏并制造高频假红灯。

本需求文档统一收敛仓库三大核心技术栈（Rust 编译与二进制产物、Runtime 步进与外部 LLM 回路、Viewer Web 浏览器渲染与交互）的性能遥测、机器可读产物结构与分级门禁晋升契约：
1. **编译闭包、冷暖 `cargo check` 与二进制体积遥测契约**：保持离线锁定、运行私有外部 target 隔离的确定性采样身份与 fail-closed 比较器，严格区分 no-op warm 检查与触源码增量重编；
2. **Runtime 本地四阶段预算、外部 LLM 延迟解耦与确定性内环探针契约**：以固定样本窗追踪本地四阶段延迟分布与超预算比率，隔离外部 API 抖动并识别观测降级样本；
3. **Viewer Web 真实浏览器性能探针与 `required-scoped` 分层门禁契约**：在显式测试构建产物上采集场景注入就绪耗时（`readyMs`）、DOM 加载里程碑、帧率、帧间隔分位数、长任务、可信交互延迟与像素世界运行态，严格区分缺样本 `skip` 与有效 `0 ms`，并在无 GPU 托管 Runner（SwiftShader 软件渲染）下实施“9 项确定性加载/采样/运行态门禁与产物损坏强阻断、6 项 CPU 软渲染时序门禁 report-only 告警”的实证分层守卫。

产品适用性：N/A；reason=本专题定义工程编译成本、运行时阶段遥测与前端浏览器探针的量测口径及 CI 分级门禁策略，不直接变更玩家玩法规则；scope=`doc/testing/performance/`、`scripts/ci-compile-metrics*`、`scripts/runtime-module-routing-perf-harness.sh`、`scripts/viewer-performance-probe.sh`、`scripts/viewer-performance-report-only.sh` 及配套测试。

### 1.2 非目标

- 不在基线与托管 Runner 噪音边界收敛前，把受无头软件渲染限制的帧率与交互延迟时序指标无差别升格为日常 PR 的默认阻断门禁。
- 不将无源码改动的 `warm/no-op cargo check` 样本冒充为 `touch-proto` / `touch-node` 等触源码增量编译证据。
- 不将无外部调用耗时追踪字段（observability-degraded）、跳过交互采样或运行于 SwiftShader 软件渲染（`rendererEligibility.eligible = false`）的浏览器 smoke 结果冒充为正式端到端硬件 GPU 压测或发布就绪凭证。

## 2. 核心用户与高频场景

| 角色 | 高频使用场景 | 期望平台行为 |
| --- | --- | --- |
| 架构与编译维护者 | 拆分核心 crate、裁剪 Cargo feature 依赖或评估开发内循环空跑检查开销 | 通过本地按需 `ci-compile-metrics.sh` 获取隔离外部 target 下的冷/暖耗时、依赖闭包与产物大小，配对比较器对身份不匹配或非法指标行严格 fail-closed |
| Runtime 与 AI 工程师 | 修改模块路由热路径或排查长跑中本地步进与外部模型 API 的耗时归属 | 通过 `RuntimePerfSnapshot` 本地四阶段分位数及 `runtime-module-routing-perf-harness.sh` 定向回归验证本地热路径，外部 `llm_api` 延迟单独诊断且不污染本地瓶颈判定 |
| 前端与 QA 工程师 | 修改 Viewer Web 性能探针、渲染指标聚合器或核查页面卡顿签名 | 命中性能输入路径时自动运行 `required-scoped` 浏览器探针并保留 `summary.json`、`summary.md` 与截图；产物缺失/损坏及 9 项确定性加载/采样/像素世界运行态子门禁回归立即阻断，6 项 SwiftShader 时序波动输出结构化 `report-only` 告警 |

## 3. 稳定需求与验收条款

<a id="req-perf-comp-001"></a>
### REQ-PERF-COMP-001：编译闭包、冷暖 `cargo check` 与二进制体积确定性量测契约

Trace ID: O7-REQ-05e70cca-b222-4b2b-b3cd-2573c3b7270d

编译效率量测工具（`scripts/ci-compile-metrics.sh` 与 `scripts/ci-compile-metrics-gate.py` / `oasis7-ci compile-metrics-gate`）必须保持本地按需（`on-demand`）确定性采集契约：
1. **冷/暖运行隔离与环境归一**：每个待测 checkout 使用独立的运行私有外部 check target 目录（release 构建使用独立外部 target），在预取宿主依赖后统一以 `CARGO_INCREMENTAL=0`、清空 `RUSTC_WRAPPER`、`--offline --locked` 执行首次冷 `cargo check`；仅在显式传入 `--measure-warm-check` 时紧接同一外部 check target 执行一次未修改源码的 no-op `cargo check`，采样期间若检测到工作区源码突变必须立即 fail-closed；
2. **配对身份校验与阈值判定**：独立三平台手动工作流（原 `compile-metrics.yml`）退役后，本地 CLI 对比输出 `comparison.json` 必须校验 `metric_rows` 的指标唯一性与有限非负数值语义；warm 检查不设隐式默认阈值，仅在显式提供基线与 warm 阈值且冷暖模式身份一致时执行回归拦截（基线为零且未选阈值时允许 `percent: null` 标记 `n/a`，选中阈值时基线为零或缺失字段一律 fail-closed）。

- 系统设计状态：已覆盖
- 系统设计依据：[编译遥测隔离采样与配对门禁设计](performance-telemetry-and-budgets.design.md#compile-telemetry-and-gate-contract)、[Compile Metrics V2 冷暖检查完整协议](compile-metrics-v2-warm-check.design.md#9-rollout-and-rollback)
- 实现状态：已验证
- 实现与验证依据：[`scripts/ci-compile-metrics.sh`](../../../scripts/ci-compile-metrics.sh)、[`scripts/ci-compile-metrics-gate.py`](../../../scripts/ci-compile-metrics-gate.py)、[`scripts/tests/ci-compile-metrics-contract.test.sh`](../../../scripts/tests/ci-compile-metrics-contract.test.sh)、[`tools/oasis7-ci/tests/maint_and_compile_gate.rs`](../../../tools/oasis7-ci/tests/maint_and_compile_gate.rs)
- 核对日期与基线：`2026-12-28`；基线 `nil-studio/oasis7@49a6295aa882b34617f578e95c3f78032136e5b1`。增量复核：`#11207` 增加本地构建时限，`#11260` 调整产物分片，未重新采集冷暖编译数据。原验收基线 `2026-12-24` / `68d2f503e0`（`ci-compile-metrics-gate.py` 委托 `oasis7-ci compile-metrics-gate` 强类型校验器薄包装，含 PR `#10867`/`#10901` 顺序解包页缓存释放演进后 `ci-compile-metrics-contract.test.sh` 全项契约绿灯复核）；环境：Hosted Linux CI（`workflow-governance`）及本地 `ci-compile-metrics-contract.test.sh` 与 `oasis7-ci` `maint_and_compile_gate` 契约回归；验收范围：运行私有外部 check target 冷/暖采样物理隔离、采样期脏改动 fail-closed、`metric_rows` 唯一有限非负数值校验及显式 warm 阈值配对身份校验闭环（见 `AC-PERF-COMP-001`）
- 剩余范围：无（受控单点源码突变的 `touch-*` 增量编译夹具属独立后续专题，当前契约严禁将 no-op warm 数据外推为增量编译结论）

<a id="ac-perf-comp-001"></a>
#### AC-PERF-COMP-001：冷暖采样隔离与配对比较器 Fail-Closed 验收

Trace refs: O7-REQ-05e70cca-b222-4b2b-b3cd-2573c3b7270d；对应 [REQ-PERF-COMP-001](#req-perf-comp-001)。

1. 默认不带 `--measure-warm-check` 时仅记录冷检查指标；开启后在同一 checkout 私有外部 check target 上顺序记录冷、暖两项独立指标，且 current 与 baseline 绝不共享 target 目录。
2. 重复指标行、`NaN`/`Inf`/负值、采样期工作区脏改动、warm 身份位不一致、或在显式启用 warm 阈值时缺失有效非零基线，均必须返回非零失败状态。

<a id="req-perf-rt-001"></a>
### REQ-PERF-RT-001：Runtime 本地四阶段热路径预算、LLM 延迟解耦与确定性探针契约

Trace ID: O7-REQ-b78cfbf1-0c79-4cc0-ae2c-8e97470b2774

Runtime 性能观测与热路径探针必须遵循以下分层预算与解耦规则：
1. **本地四阶段固定窗口遥测**：`RuntimePerfSnapshot` 必须以 512 样本滑动窗口独立统计 `tick`、`decision`、`action_execution`、`callback` 四个本地阶段的样本数、`last/avg/min/max/p50/p95/p99` 与累计 `over-budget`（默认本地预算分别为 `33 ms`、`20 ms`、`20 ms`、`10 ms`）；`health` 与 `bottleneck` 聚合仅依据已采样的四个本地阶段判定（无样本为 `unknown`；`p95` 超预算或超预算率达到 `50,000 ppm` 为 `warn`；`p95` 超过 2 倍预算或超预算率达到 `200,000 ppm` 为 `critical`）；
2. **外部 LLM API 延迟解耦与显式降级标识**：当 `AgentDecisionTrace.llm_diagnostics.latency_ms` 可用时，本地 `decision` / `tick` 耗时按 `max(total - llm_api, 0)` 剥离外部网络与模型推理耗时，`llm_api` 以独立 `1000 ms` 诊断预算单独记录；当已产出的决策追踪缺失 `llm_diagnostics` 或 `latency_ms` 时，`sample_llm_api_latency_from_trace` 在保持无时钟 IO 零值回退的同时，驱动 `RuntimePerfSnapshot` 累加 `llm_diagnostics_missing_latency_total` 并置位 `observability_degraded = true`（链节点状态负载同步发出 `runtime_perf_llm_latency_observability_degraded` 告警），严格区分无追踪规则智能体/显式 `Some(0)` 跳过调用与诊断缺失未解耦样本；
3. **确定性内环探针与分布式短窗分层**：`scripts/runtime-module-routing-perf-harness.sh` 提供固定输入的确定性模块路由内环基准（输出机器可读 `event_avg_ms` / `action_avg_ms`），保持本地与报告候选层级；P2P/存储/共识长跑压测保持 `on-demand` 与 `release` 分层，不直接塞入普通 PR 默认同步门禁。

- 系统设计状态：已覆盖
- 系统设计依据：[Runtime 四阶段滑动窗口预算、LLM 解耦与内环探针设计](performance-telemetry-and-budgets.design.md#runtime-stage-budgets-and-llm-decoupling)
- 实现状态：已验证
- 实现与验证依据：[`crates/oasis7_simulator/src/runtime_perf.rs`](../../../crates/oasis7_simulator/src/runtime_perf.rs)、[`crates/oasis7_simulator/src/runner_stats.rs`](../../../crates/oasis7_simulator/src/runner_stats.rs)、[`crates/oasis7_runtime_agent_host/src/tests/runner_runtime_perf.rs`](../../../crates/oasis7_runtime_agent_host/src/tests/runner_runtime_perf.rs)、[`crates/oasis7_chain_http_host/src/host/oasis7_chain_runtime_status_payload_runtime_perf_tests.rs`](../../../crates/oasis7_chain_http_host/src/host/oasis7_chain_runtime_status_payload_runtime_perf_tests.rs)、[`scripts/runtime-module-routing-perf-harness.sh`](../../../scripts/runtime-module-routing-perf-harness.sh)、[`scripts/tests/runtime-module-routing-perf-harness.test.py`](../../../scripts/tests/runtime-module-routing-perf-harness.test.py)、[`scripts/tests/provider-parity-p0-runtime-perf.test.sh`](../../../scripts/tests/provider-parity-p0-runtime-perf.test.sh)
- 核对日期与基线：`2026-12-28`；基线 `nil-studio/oasis7@49a6295aa882b34617f578e95c3f78032136e5b1`。增量复核：`#11332` 共享提示预算值，保留本地阶段与模型请求分开计时的边界，未重新采样。原验收基线 `2026-12-24` / `2b923e0ae3`（含 `#10395` `observability_degraded` 告警、外围模块解耦后 `runtime-module-routing-perf-harness.test.py` 本地契约回归绿灯复核）；环境：Hosted Linux CI（`oasis7-required`、`baseline` 与 Runtime 宿主回归套件）及本地 `runtime-module-routing-perf-harness.test.py` 契约测试；验收范围：512 样本四阶段本地滑动窗口预算、`llm_api` 延迟剥离、缺失诊断显式降级标识及 `runtime-module-routing-perf-harness.sh` 确定性内环探针输出（见 `AC-PERF-RT-001`）
- 剩余范围：无

<a id="ac-perf-rt-001"></a>
#### AC-PERF-RT-001：本地阶段归因、API 延迟剥离与内环探针稳定性验收

Trace refs: O7-REQ-b78cfbf1-0c79-4cc0-ae2c-8e97470b2774；对应 [REQ-PERF-RT-001](#req-perf-rt-001)。

1. 注入高 `llm_api` 延迟且携带有效 `latency_ms` 诊断时，本地 `decision` 与 `tick` 健康度保持真实本地耗时判定而不误报本地瓶颈；当已产出的 `AgentDecisionTrace` 缺失 `llm_diagnostics` 或 `latency_ms` 时，`RuntimePerfSnapshot.observability_degraded` 置为 `true` 且 `llm_diagnostics_missing_latency_total` 精确计数，而无追踪规则智能体与显式 `Some(0)` 追踪保持 `observability_degraded = false`。
2. `runtime-module-routing-perf-harness.sh` 在固定输入下稳定产出结构化耗时字段并通过配套契约单测。

<a id="req-perf-web-001"></a>
### REQ-PERF-WEB-001：Viewer Web 浏览器性能探针、缺样本语义与 Scoped 分层门禁契约

Trace ID: O7-REQ-5c2fa480-57b8-4c7b-90ff-cfe74d69cdf8

Viewer Web 性能评测探针（`scripts/viewer-performance-probe.sh`、`crates/oasis7_viewer/scripts/viewer-performance-probe.mjs` 与 `crates/oasis7_viewer/software_safe_src/performance_metrics.js`）及 CI 包装（`scripts/viewer-performance-report-only.sh`）必须满足以下契约：
1. **显式测试产物隔离、`readyMs` 聚合导出与三件套输出**：探针仅读取 `build:viewer:visual-test` 生成的 `.viewer-test-dist/` 显式测试构建产物（不向正式生产构建注入测试钩子），在真实浏览器中输出 `summary.json`、`summary.md` 与页面截图，完整覆盖 15 项子门禁（`frame_samples`、`fps_avg`、`frame_p95_ms`、`frame_p99_ms`、`long_task_count`、`long_task_total_ms`、`dom_content_loaded_ms`、`load_event_ms`、`ready_ms`、`interaction_samples`、`interaction_p95_ms`、`pixel_world_runtime_status`、`pixel_world_runtime_source`、`rendered_canvas_count`、`fallback_shell_count`）以及 `metrics.readyMs`、`baselines.{idle,dense}[].readyMs`、`Ready(ms)` Markdown 行与 `--max-ready-ms` 阈值覆盖（默认 `smoke` `maxReadyMs: 5000 ms`、`release` `maxReadyMs: 3000 ms`）；
2. **可选交互延迟与 `readyMs` 的缺样本三态防伪**：`summarizeViewerPerformance`、`evaluateViewerPerformance` 与 `buildViewerPerformanceMarkdown` 全链路必须严格保留 `null` 与数值 `0` 边界——缺失、空或非法负值的 `interactionLatencies` / `readyMs` 保持为 `null` / `skip`（不得隐式转为 `0 ms` 或伪造门禁 `pass`），真实 `0` 样本按有效 `0 ms` 参与阈值判定，超预算样本判为 `fail`，且交互延迟 `skip` 与 `interaction_samples` 样本数门禁失败明确区分；
3. **窄路径触发与 9 阻断 / 6 SwiftShader Report-Only 实证分层边界**：CI 规划器仅在命中 Viewer 性能专用输入路径时触发 `required-scoped` 性能 smoke（常规 Viewer UI 改动走 `viewer_js_required`）；基于托管无头 Linux Runner（SwiftShader 软件渲染，`rendererEligibility.eligible = false`）连续 17 轮实证基线，包装器必须对 **9 项确定性加载、采样完备性与像素世界运行态子门禁**（`frame_samples`、`interaction_samples`、`dom_content_loaded_ms`、`load_event_ms`、`ready_ms`、`pixel_world_runtime_status`、`pixel_world_runtime_source`、`rendered_canvas_count`、`fallback_shell_count`）执行强阻断（任一 `fail`、意外 `skip` 或字段缺失，以及 `summary.json`/截图/`web-dist` 缺失、JSON 损坏或探针异常退出伪造 `pass`，均返回非零阻断 `required-gate`），仅当失败项全部落于 **6 项受 SwiftShader CPU 软渲染限制的时序子门禁**（`fps_avg`、`frame_p95_ms`、`frame_p99_ms`、`long_task_count`、`long_task_total_ms`、`interaction_p95_ms`）时输出结构化 `report-only` 告警并返回 `0`。

- 系统设计状态：已覆盖
- 系统设计依据：[Viewer Web 浏览器探针、三态样本判定与分层门禁边界设计](performance-telemetry-and-budgets.design.md#viewer-web-perf-probe-and-gate)
- 实现状态：已验证
- 实现与验证依据：[`crates/oasis7_viewer/software_safe_src/performance_metrics.js`](../../../crates/oasis7_viewer/software_safe_src/performance_metrics.js)、[`crates/oasis7_viewer/software_safe_src/performance_metrics.test.js`](../../../crates/oasis7_viewer/software_safe_src/performance_metrics.test.js)、[`crates/oasis7_viewer/scripts/viewer-performance-probe.mjs`](../../../crates/oasis7_viewer/scripts/viewer-performance-probe.mjs)、[`scripts/viewer-performance-probe.sh`](../../../scripts/viewer-performance-probe.sh)、[`scripts/viewer-performance-report-only.sh`](../../../scripts/viewer-performance-report-only.sh)、[`scripts/tests/viewer-performance-report-only-contract.test.sh`](../../../scripts/tests/viewer-performance-report-only-contract.test.sh)
- 核对日期与基线：`2026-12-28`；基线 `nil-studio/oasis7@5945bfdda3de6277f6d2a2341e198f092edd76ca`。增量复核：`#11375` 更新本地网关、浏览器绑定页的中英文显示与测试，性能探针、指标聚合和 CI 包装器均未改动。`#11309` 后，SwiftShader 帧数为正但低于阈值仅告警。包装器契约测试已复跑，零帧、跳过和缺项仍阻断。原验收基线 `2026-12-24` / `a7a7dc4ed4`（PR `#10833` 落地 `readyMs` 三态聚合与 9 阻断 / 6 SwiftShader `report-only` 分层门禁，汇总 Run `51332348978`..`51518745908` 共 17 轮托管 SwiftShader 实测 `readyMs` 中位数 `810.40 ms`、9 项阻断子门禁 `17/17 = 100%` 达标，并经后续 `#10836`/`#10848`/`#10851`/`#10870`/`#10890`/`#10906`/`#10925`/`#10941` Viewer 增量特性 `viewer-js-required` 门禁持续绿灯复核）；环境：Hosted Linux CI（`viewer-js-required` / `viewer_performance_report`）及本地 `performance_metrics.test.js` 与 `viewer-performance-report-only-contract.test.sh` 契约回归；验收范围：`.viewer-test-dist/` 显式测试产物隔离、`readyMs` 与 `interactionLatencies` 三态防伪聚合、9 项确定性阻断子门禁与 6 项 SwiftShader 时序 `report-only` 子门禁分层守卫（见 `AC-PERF-WEB-001`）
- 剩余范围：`AC-PERF-WEB-001` 仍按旧阈值描述 `frame_samples`，待同步 `#11309` 的正样本告警例外（真实 GPU headed 浏览器渲染帧率与硬件交互基准属独立 `full-scoped` / 发布前核验面，不与无 GPU 托管 runner SwiftShader 软件渲染门禁混同）

<a id="ac-perf-web-001"></a>
#### AC-PERF-WEB-001：三态缺样本防伪与 9 阻断 / 6 Report-Only 分层门禁验收

Trace refs: O7-REQ-5c2fa480-57b8-4c7b-90ff-cfe74d69cdf8；对应 [REQ-PERF-WEB-001](#req-perf-web-001) 与 [Viewer 性能 Harness 专项规范](viewer-current-web-performance-harness-2026-06-02.prd.md)。

1. `performance_metrics.test.js` 对 `interactionLatencies` 与 `readyMs` 的省略/空/负值输入、`0` 样本及超阈值样本一致验证 `skip`、`0 ms pass` 与 `fail` 三态语义，绝不把 `null` 强转为 `0`，并验证 `baselines.{idle,dense}[].readyMs` 与 Markdown `Ready(ms)` 输出。
2. `viewer-performance-report-only-contract.test.sh` 验证：当 9 项确定性阻断子门禁全部 `pass` 且仅 6 项 SwiftShader 时序子门禁 `fail` 时，包装器输出 `report-only` 告警并返回 `0`；任一阻断子门禁出现 `fail`、`skip` 或缺失，或摘要/截图/`web-dist` 缺失、JSON 非法、进程异常退出伪造 `pass` 时，必须返回非零阻断。

## 4. 相邻权威与维护触发

- 全功能面性能覆盖现状、建议层级（`required-scoped` / `full-scoped` / `release` / `on-demand`）与优先级速查：维护于 [性能测试补测矩阵](performance-coverage-gap-matrix-2026-06-09.md)。
- 任何将现有 `on-demand` 或 `report-only` 性能指标升格为 PR 默认阻断门禁的变更，必须先提供连续多轮托管 Runner 噪音基线数据并同步更新本需求文档与补测矩阵。
