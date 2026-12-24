# oasis7：性能测试补测矩阵（2026-06-09）

- 统一性能需求契约：[编译、运行时与前端性能遥测及预算需求](performance-telemetry-and-budgets.prd.md)（`PRD-TESTING-PERF-001`）
- 统一性能系统设计：[编译、运行时与前端性能遥测及预算系统设计](performance-telemetry-and-budgets.design.md)
- 相邻测试资产瘦身契约：[测试资产瘦身、分片成本均衡与语义硬化需求](test-asset-slimming-and-hardening.prd.md)（`PRD-TESTING-SLIM-001`）

## 目的
- 基于仓库现有功能面与已接入测试，整理“哪些性能测试已经有”“哪些地方更值得补”“适合进哪个测试层级”。
- 本表回答“性能测试该补到哪里最划算”，不是要求“每个功能都补一套独立性能测试”。

## 使用原则
- 性能测试优先覆盖高频路径、长时路径、发布敏感路径和已知易退化热点，不要求覆盖所有功能。
- 功能正确性仍主要由 `commit / required / full`、Web 闭环、契约测试和发布 gate 承担；性能测试负责补“慢了、卡了、抖了、长跑崩了”这类风险。
- 建议 tier 含义：
  - `required-scoped`: 仅在 changed-path 命中时进入默认 PR gate
  - `full-scoped`: 仅在较重改动或 full-tier 抽样时进入
  - `release`: 发布或高风险合流前必须覆盖
  - `on-demand`: 默认不进 PR gate，按改动面或故障排查补跑

## 补测矩阵
| Surface | 当前已有覆盖 | 当前缺口 | 建议补充 | 建议 tier | 优先级 |
| --- | --- | --- | --- | --- | --- |
| Viewer Web 帧率 / frame time / `readyMs` | `./scripts/viewer-performance-probe.sh --profile smoke/release`；`test:perf-harness` 与 `viewer-performance-report-only-contract.test.sh` 覆盖浏览器指标三态契约与 CI 分层包装。Planner 对 `crates/oasis7_viewer/**` 一般改动选择 `viewer_js_required`，仅命中性能专用路径（probe、`performance_metrics.js`、`viewer-performance-report-only*`）时执行 `viewer_performance_report`（普通 `oasis7_viewer_runtime` 或 `oasis7_chain_runtime` 改动不触发）。`summary.json` / `summary.md` 已正式发布 `metrics.readyMs`、`baselines.{idle,dense}[].readyMs`、`ready_ms`（`smoke <= 5000 ms` / `release <= 3000 ms`）及全部 15 项子门禁；基于 17 轮托管 Linux CI（SwiftShader，`rendererEligibility.eligible = false`）实证校准，**9 项确定性加载、采样完备性与像素世界运行态子门禁**（`frame_samples`、`interaction_samples`、`dom_content_loaded_ms`、`load_event_ms`、`ready_ms`、`pixel_world_runtime_status`、`pixel_world_runtime_source`、`rendered_canvas_count`、`fallback_shell_count`）以及产物缺失/损坏已升格为 **blocking**，仅 **6 项受 SwiftShader CPU 软渲染限制的时序子门禁**（`fps_avg`、`frame_p95_ms`、`frame_p99_ms`、`long_task_count`、`long_task_total_ms`、`interaction_p95_ms`）保留 `report-only` 告警。不替代已退役 native `RenderPerfSummary` / `PerfHotspot` 诊断，也不冒充 Runtime/网络或正式 P6 硬件证据。 | 无 GPU 托管容器固定运行于 SwiftShader 软件渲染，6 项帧率/长任务/交互延迟时序指标反映 CPU 软光栅开销而非真实硬件 GPU 帧率。 | 在具备真实 GPU 的同构 runner 或发布前 headed GPU 会话（`rendererEligibility.eligible = true`）上独立执行 `release` profile 对照；新增 runtime hotspot 语义需由 runtime authority 单独定义。 | `required-scoped`（9 项确定性门禁 + 产物契约 blocking；6 项 SwiftShader 时序门禁 report-only） | P1 |
| Viewer headed Web 真环境渲染 | 有 `agent-browser` 闭环、software-safe contract、build/UI tests | 当前缺少“真实 headed + GPU 路径”的轻量性能回归，容易只测 DOM/contract 不测渲染体感 | 补一条 headed smoke profile，记录 `readyMs`、FPS、frame p95、long task count，并把 SwiftShader/软件渲染继续当环境阻断处理 | `full-scoped` | P2 |
| Viewer 移动端 / 窄屏性能 | 现有手册强调 desktop/mobile 截图与 visual review，但性能 probe 主要围绕当前默认 Viewer Web 入口 | 缺少移动布局下 DOM 规模、ready time、交互响应的独立预算 | 给 `viewer-performance-probe.mjs` 增加 mobile viewport profile，至少落 `readyMs + frame p95 + DOM size` | `on-demand`，稳定后可升 `required-scoped` | P2 |
| Runtime tick / step 热路径 | `RuntimePerfSnapshot` 保留 `tick/decision/action_execution/callback` 四个本地阶段及 512-sample window，输出 samples、budget、last/avg/min/max/p50/p95/p99 与累计 over-budget；默认预算分别为 33/20/20/10 ms。`test_tier_required/full` 覆盖正确性；`llm-longrun-stress.sh` 聚合 tick p95/over-budget；`runtime-module-routing-perf-harness.sh` 覆盖稳定内环。serde default 保持旧 snapshot/report 兼容。 | 现阶段轻量 harness 只覆盖 runtime module routing 内环，尚未扩到更完整 tick/step 预算；冷 `release` 编译耗时仍偏高 | 下一步把更多稳定热路径收进同一 summary/checklist，并评估哪些指标适合变成 scoped gate；schema/consumer 改动须由 runtime owner 做定向 S3 | `required-scoped`（仅限稳定 harness 命中路径）候选 | P1 |
| Runtime 长时稳定性 | `llm-longrun-stress.sh` 聚合 runtime perf health、bottleneck、tick p95/over-budget。health/bottleneck 只使用四个本地阶段：无本地 sample 为 unknown；p95 超预算或 over-budget >= 50,000 ppm 为 warn；p95 > 2×预算或 >= 200,000 ppm 为 critical；bottleneck 取 sampled local stage 中最大 p95。 | 仍偏长窗和按需使用，不适合普通 PR 快速暴露持续退化；这些是诊断/longrun evidence，不是默认 PR latency gate | 增加一个更短的 smoke profile，只盯关键 perf health 指标；在基线与噪音稳定前保持 `full-scoped` | `full-scoped` | P2 |
| Rust 编译效率 / 依赖闭包 / 包体积 | [`ci-compile-metrics.sh`](../../../scripts/ci-compile-metrics.sh) + [`ci-compile-metrics-gate.py`](../../../scripts/ci-compile-metrics-gate.py) 支持本地按需测指定包的 package closure、冷 `cargo check`、可选冷 `cargo build --release`、binary size 与可选 `wasmtime` 缺席检查（独立三平台 `compile-metrics.yml` 手动工作流已下线）；`comparison.json` 的 `metric_rows` 必须是已知指标的唯一行，且每行 `baseline` / `current` 为有限非负数、`delta` 为有限数、`percent` 通常为有限数；唯一的例外是 `cargo_check_warm_seconds` 在 baseline 为零且未选择 warm threshold 时可使用 `percent: null` 并报告为 `n/a`，而选中 warm threshold 时仍须 fail closed，不得伪造百分比；重复、格式或数值错误行在阈值选择前 fail closed。经 [Compile Metrics V2 warm/no-op check design](compile-metrics-v2-warm-check.design.md) 定义的 warm check 仍是未改变源码的第二次 check，不等同于 touched-source 增量编译 | 三平台 current+baseline 冷编译成本高，历史 GitHub Actions 工作流长期低频且维护成本高于收益，已下线；本地脚本目前主要覆盖显式指定的单包 surface；其他关键 crate 的编译膨胀没有统一基线；冷指标之外的 no-op 与 touched-source 内循环尚未形成稳定基线 | 保持 `ci-compile-metrics.sh` 为本地按需诊断入口（供人工排查及统一工程遥测适配器读取）；warm/no-op 仅按设计 opt-in 收集，未提供默认阈值，明确阈值才可启用 warm regression gate；后续若需恢复远端自动化测量或加入 touched-source 场景需单独设计更窄的 changed-path/fixture 触发 | 本地 CLI `on-demand`；warm/no-op `opt-in report-only` | P1 |
| Launcher 运行时启动/健康探测延迟 | 现有测试更多关注 build、bundle、可用性、provider probe 正确性 | 缺少冷启动耗时、provider info/health latency 的回归预算 | 补一个 launcher startup perf smoke，记录 `info_latency_ms`、`health_latency_ms`、首屏 ready/可交互时间 | `on-demand`，稳定后可升 `required-scoped` | P2 |
| P2P / 共识 / 存储短窗性能回归 | `p2p-longrun-soak.sh` / `s10-five-node-game-soak.sh` / release soak gate 已存在，且 release 口径较强 | 日常 PR 默认不跑，很多退化只能到 release 或专项长跑才显现 | 为 `oasis7_node/**`、`oasis7_net/**`、存储/复制热点改动补一条短窗 scoped soak，减少“只在 release 才看到”的回归 | `on-demand` for dev, `release` for high-risk merge path | P1 |
| LLM / provider 回路性能 | `llm-longrun-stress.sh` 已采 `runtime_perf` 聚合；有 trace latency 时，本地 decision/tick 记录 `max(total - llm_api, 0)`，`llm_api` 以独立 1000-ms budget 只作诊断，不进入 local health/bottleneck。已产出 `AgentDecisionTrace` 但缺失 `llm_diagnostics.latency_ms` 时，`RuntimePerfSnapshot` 显式置位 `observability_degraded=true` 并累加 `llm_diagnostics_missing_latency_total`（链状态负载同步报 `runtime_perf_llm_latency_observability_degraded`），由 `oasis7_simulator`、`oasis7_runtime_host` 与 `oasis7_chain_runtime` 单测覆盖。 | 缺少“模型可用但变慢”的短窗预算；容易只知道能跑，不知道延迟在升高 | 补 provider-backed smoke，记录 request latency、extra wait、tick over-budget ratio，并与 builtin/基线做相对对比 | `on-demand`，关键 provider 改动时强制 | P2 |
| WASM 执行器 / module cache 热点 | 仓库里已有 ignored perf probes，如 `oasis7_wasm_executor` / `oasis7_wasm_abi` 的 local perf probe | 这些 probe 没有进入标准回归，热点退化更依赖手工意识 | 把 ignored probe 收敛成可复用的本地 perf checklist，先作为诊断手册，不急着进默认 CI | `on-demand` | P3 |
| 跨 surface 统一预算口径 | 已由 [编译、运行时与前端性能遥测及预算需求](performance-telemetry-and-budgets.prd.md) 收敛编译冷暖检查、Runtime 本地四阶段预算与 Viewer Web 探针三类核心指标契约 | Launcher 启动延迟与分布式短窗 soak 尚未形成独立量化预算表 | 随采样基线成熟按模块将稳定指标纳入统一性能需求与设计契约 | 先文档化，后逐步接 gate | P2 |

<a id="建议优先顺序"></a>
<a id="实施顺序建议"></a>
## 历史补测排序

当次排序与交付建议见 [历史实施与验收记录](https://github.com/nil-studio/oasis7/issues/4065#issuecomment-6162417589)；这是矩阵权威修订来源，不冒充所有原 perf harness 的实施 Task。持续 tier、报告/阻断、预算和有效比较条件由下表与测试入口持有，不由旧 Rank 产生新排期。

<a id="先做哪三项"></a>
## 性能验证合同（不表达排期）
| Surface | 设计依据 | 验证要求与历史样本 | Gate boundary | Rollout caution |
| --- | --- | --- | --- | --- |
| Viewer changed-path scoped 性能 gate | Viewer 是最直接的用户面，掉帧/卡顿最容易被感知；性能专用输入已有 `required-scoped` 分层门禁 | Planner 对一般 Viewer 改动选择 JS required；仅命中性能专用路径时运行 `./scripts/viewer-performance-probe.sh --profile smoke` 并产出含 `metrics.readyMs` / `ready_ms` 的 `summary.json` / `summary.md`。17 轮托管 Linux CI（Run `51332348978`..`51518745908`）实测 `readyMs` 为 `40.40..1257.00 ms`（中位数 `810.40 ms`），9 项确定性加载/采样/像素世界运行态子门禁 `17/17` 达标。任一阻断子门禁 `fail`/`skip`/缺失，或缺失/损坏产物、`web-dist` 缺失、pass summary 下的 probe failure 均直接阻断；仅 6 项 SwiftShader 时序门禁 `fail` 保持 warning/exit 0 | `required-scoped`：9 项确定性子门禁 + 产物契约 **blocking**，6 项 SwiftShader 时序子门禁 `report-only` | 无 GPU 托管容器（`rendererEligibility.eligible = false`）禁止把 SwiftShader 时序波动直接升格为硬件 FPS 阻断；真实 GPU 帧率对比应在 headed GPU runner 上独立执行 |
| Runtime tick/step 轻量 deterministic perf harness | 当前 runtime 性能更多靠 longrun/stress 暴露，反馈太晚；需要一条能日常回归的热路径预算 | `./scripts/runtime-module-routing-perf-harness.sh` 固定历史样本，固定输入输出 `event/action avg ms`；首个 `release` baseline 为 `event_avg_ms=5.591`、`action_avg_ms=6.992`；该样本不证明其他 tick/step 热路径已有稳定基线 | 先保持本地/reporting 入口，再评估 `required-scoped` 候选 | 不要一开始就拿整场景总耗时做 gate，优先选最稳定的内环指标，避免 flaky；冷 `release` 编译成本也要一起纳入 gate 设计 |
| P2P/存储/共识短窗 scoped soak | 这类退化现在太容易拖到 release soak 才暴露，修复成本高；需要前移一条便宜但有代表性的短窗检查 | 为 `oasis7_node/**`、`oasis7_net/**`、复制/存储高风险改动准备一个 reduced-duration soak 命令和统一 summary 判读 | 开发期先 `on-demand`，高风险合流或 release 前强制 | 必须按 changed paths 和风险等级触发，不能把 release 级长跑成本扩散到普通 PR |

## 每项完成定义
- Viewer changed-path scoped 性能 gate:
  - changed-path planner 对一般 Viewer 改动选择 JS required，并对性能专用输入单独选择 `viewer_performance_report`
  - smoke profile 稳定落含 `metrics.readyMs`、`baselines.{idle,dense}[].readyMs` 与 15 项子门禁的 summary 产物
  - 已完成 17 轮托管 SwiftShader 基线校准并将 9 项确定性加载/采样/像素世界运行态子门禁升格为 blocking（6 项 SwiftShader 时序门禁保持 `report-only`）
- Runtime tick/step harness:
  - 至少 1 个稳定 hot path 场景
  - 指标输出可机读
  - 有明确“超预算”判定，但先不要求覆盖所有 runtime 功能
- P2P/短窗 soak:
  - 至少 1 条 reduced-duration 命令
  - summary 字段和 pass/fail 语义固定
  - changed-path/risk-class 触发条件清楚，不污染普通 PR

## 当前不建议做的事
- 不建议把所有性能测试都塞进默认 `required`，否则日常 PR 时延会明显上升，且噪音会很大。
- 不建议为每个功能单独建 perf case；优先围绕关键路径、共享热点和发布风险面抽样。
- 不建议在没有稳定基线前就给所有 surface 设硬阈值；先文档化预算，再逐步 gate 化。
