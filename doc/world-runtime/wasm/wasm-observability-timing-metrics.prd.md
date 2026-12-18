# oasis7 Runtime：WASM 可观测性与耗时指标

- 专业 owner：`wasm_platform_engineer`；状态：active professional authority（目标合同不等于已实现）。
- 对应设计文档：`doc/world-runtime/wasm/wasm-observability-timing-metrics.design.md`；稳定证据入口：[`evidence.md`](evidence.md)。
- 内容审读基线：`nil-studio/oasis7`，源提交 `9c41d57b4436f71f0cf9b481043d882cfdc551ed`；内容整理日期：2026-09-26。
- 独立审读与实际实现/测试候选证据由该 task evidence 记录；此处不预报审读通过、runtime capability、发布或 full proof。下方既有条款仍有效；仅显式日期/历史基线条款按其证据范围解释。

<a id="sr2-acceptance"></a>
## SR2 具体目标验收与专业承接

> **SR2 领域用例共用边界**：`OBS-01..03` 的目标字段、算法、恢复条件与跨域外部接收器统一由 [本地 observation window 合同](wasm-observability-timing-metrics.design.md#sr2-metrics-contract)承接；`required` codec/deterministic fixture 与 `full` actual finality/candidate artifacts 属于不同验证层，本次仅文档采纳、未运行。

<a id="sr2-domain-case-1"></a>

### OBS-01 专业接受条件

输入：restart 窗口/reset、counter 回退、zero traffic。断言：checked delta 缩窗、`reset=true`、无 fabricated p95。精确设计与外部接收器见 [OBS-01 合同](wasm-observability-timing-metrics.design.md#sr2-metrics-contract)。

<a id="sr2-domain-case-2"></a>

### OBS-02 专业接受条件

输入：poisoned metrics lock、top11、large/default payload。断言：degraded 而主调用继续；top10 + `truncated`；64/128 KiB budgets。精确设计与外部接收器见 [OBS-02 合同](wasm-observability-timing-metrics.design.md#sr2-metrics-contract)。

<a id="sr2-domain-case-3"></a>

### OBS-03 专业接受条件

Trace refs: O7-REQ-cf672e18-ed16-42a3-9338-ab7b965ac607；产品承接子范围：[REQ-DWE-001](../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-001)（仅要求本地 timing 不进入 world/replay/执行身份或计费，不以观测可用性证明确定性提交）。

输入：`dry_run` 无 timing、`repeat=0`、private payload、timing 变化。断言：显式 missing/error；无 secret；execution ID/charge 不变。精确设计与外部接收器见 [OBS-03 合同](wasm-observability-timing-metrics.design.md#sr2-metrics-contract)。

既有所有成功标准、验收、limits、公式、historical identities 和能力限制保留；下表逐项承接到 [精确 target 设计](wasm-observability-timing-metrics.design.md#sr2-metrics-contract)，typed 字段共用 [interface types](wasm-interface.md#sr2-types)；build/signature/SDK/metrics 局部结果均不证明 canonical 世界效果。

> <a id="obs-prd-sr2-shared"></a>**下表 21 项条款共用设计接收与 `#7378` 验证边界：**
> - **设计接收**：各行均承接至 `[本地 observation window 合同](wasm-observability-timing-metrics.design.md#sr2-metrics-contract)`，下方第 1–6 章继续规定各条款内具体 limits / policy / tooling。
> - **验证与历史测试清退边界**：原 `oasis7-node-wasm-metrics-monitor.test.sh` 已按 `#7378` 清退（现行本地窗口回归见 Python 套件 `[oasis7-node-wasm-metrics-monitor.test.py](../../../scripts/tests/oasis7-node-wasm-metrics-monitor.test.py)`），逐项精确目标验证场景见配对设计 `§11.1`；本次仅文档采纳，运行 proof 未执行。

| 原 obligation identity（下方完整原文） | 具体承接结果 / 适用条件 | 精确设计 receiver | 验证范围 / evidence |
| --- | --- | --- | --- |
| [SC-1 原文](#sr2-obligation-sc-1) | SC-1：`/v1/chain/status.wasm` 稳定暴露 `build/executor/router` 三组 machine-readable 指标并与节点生命周期累计同步 | [本域合同](wasm-observability-timing-metrics.design.md#sr2-metrics-contract) | 同表首 [`#7378` 与验证边界](#obs-prd-sr2-shared) |
| [SC-2 原文](#sr2-obligation-sc-2) | SC-2：执行器区分 `memory cache hit`、`disk cache hit`、`compile miss` 三条路径并提供对应 wall-clock timing 聚合 | [本域合同](wasm-observability-timing-metrics.design.md#sr2-metrics-contract) | 同表首 [`#7378` 与验证边界](#obs-prd-sr2-shared) |
| [SC-3 原文](#sr2-obligation-sc-3) | SC-3：build suite 输出 `total_build_wall_ms` 与至少 3 个阶段耗时字段 | [本域合同](wasm-observability-timing-metrics.design.md#sr2-metrics-contract) | 同表首 [`#7378` 与验证边界](#obs-prd-sr2-shared) |
| [SC-4 原文](#sr2-obligation-sc-4) | SC-4：router 提供 prepared subscription 与 parse-each-time 的 timing 对比入口 | [本域合同](wasm-observability-timing-metrics.design.md#sr2-metrics-contract) | 同表首 [`#7378` 与验证边界](#obs-prd-sr2-shared) |
| [SC-5 原文](#sr2-obligation-sc-5) | SC-5：默认 status payload 禁写 `trace_id`、原始 payload 或无界 `module_id` 明细，满足 bounded cardinality 与确定性隔离 | [本域合同](wasm-observability-timing-metrics.design.md#sr2-metrics-contract) | 同表首 [`#7378` 与验证边界](#obs-prd-sr2-shared) |
| [PRD-WORLD_RUNTIME-036 原文](#sr2-obligation-prd-world_runtime-036) | PRD-WORLD_RUNTIME-036：WASM build/executor/router 输出有界累计 timing 指标与 status 快照，支撑热点归因 | [本域合同](wasm-observability-timing-metrics.design.md#sr2-metrics-contract) | 同表首 [`#7378` 与验证边界](#obs-prd-sr2-shared) |
| [AC-1 原文](#sr2-obligation-ac-1) | AC-1：`tools/wasm_build_suite` 输出 `total_build_wall_ms` 与阶段耗时字段，且 dry-run 与真实构建在 schema 上可区分 | [本域合同](wasm-observability-timing-metrics.design.md#sr2-metrics-contract) | 同表首 [`#7378` 与验证边界](#obs-prd-sr2-shared) |
| [AC-2 原文](#sr2-obligation-ac-2) | AC-2：`oasis7_wasm_executor` 区分三类缓存路径并为 `compile/deserialize/instantiate/entrypoint/decode` 提供累计耗时或固定 bucket | [本域合同](wasm-observability-timing-metrics.design.md#sr2-metrics-contract) | 同表首 [`#7378` 与验证边界](#obs-prd-sr2-shared) |
| [AC-3 原文](#sr2-obligation-ac-3) | AC-3：`oasis7_wasm_router` 输出 prepare/match timing 与 counter，覆盖 `prepared-hit`、`parse-fallback` 与 `regex-compile` | [本域合同](wasm-observability-timing-metrics.design.md#sr2-metrics-contract) | 同表首 [`#7378` 与验证边界](#obs-prd-sr2-shared) |
| [AC-4 原文](#sr2-obligation-ac-4) | AC-4：`/v1/chain/status` 新增 `wasm` section，沿用共享 snapshot 语义，不进入世界状态或共识数据 | [本域合同](wasm-observability-timing-metrics.design.md#sr2-metrics-contract) | 同表首 [`#7378` 与验证边界](#obs-prd-sr2-shared) |
| [AC-5 原文](#sr2-obligation-ac-5) | AC-5：默认 status payload 不含 `trace_id`、原始 bytes 或无界 `module_id` map；模块级明细限 top-N 或显式 allowlist | [本域合同](wasm-observability-timing-metrics.design.md#sr2-metrics-contract) | 同表首 [`#7378` 与验证边界](#obs-prd-sr2-shared) |
| [AC-6 原文](#sr2-obligation-ac-6) | AC-6：节点或 status lock 降级时 `degraded_reason` 显式说明不可用，模块执行本身不失败 | [本域合同](wasm-observability-timing-metrics.design.md#sr2-metrics-contract) | 同表首 [`#7378` 与验证边界](#obs-prd-sr2-shared) |
| [AC-7 原文](#sr2-obligation-ac-7) | AC-7：仓库提供可复用 summary 入口，把累计快照转为窗口 delta、bucket-derived p50/p95 与热点摘要 | [本域合同](wasm-observability-timing-metrics.design.md#sr2-metrics-contract) | 同表首 [`#7378` 与验证边界](#obs-prd-sr2-shared) |
| [AC-8 原文](#sr2-obligation-ac-8) | AC-8：与 `TASK-WORLD_RUNTIME-060` perf probe、`chain-status-traffic-metrics` 及 `runtime-release-gate-metrics-template` 兼容 | [本域合同](wasm-observability-timing-metrics.design.md#sr2-metrics-contract) | 同表首 [`#7378` 与验证边界](#obs-prd-sr2-shared) |
| [NFR-1 原文](#sr2-obligation-nfr-1) | NFR-1：默认 `/v1/chain/status.wasm` payload 保持 bounded cardinality，不随模块总数线性增长 | [本域合同](wasm-observability-timing-metrics.design.md#sr2-metrics-contract) | 同表首 [`#7378` 与验证边界](#obs-prd-sr2-shared) |
| [NFR-2 原文](#sr2-obligation-nfr-2) | NFR-2：观测写入不改变确定性执行输出，仅限本地观测层 | [本域合同](wasm-observability-timing-metrics.design.md#sr2-metrics-contract) | 同表首 [`#7378` 与验证边界](#obs-prd-sr2-shared) |
| [NFR-3 原文](#sr2-obligation-nfr-3) | NFR-3：默认状态下对 release perf probe 的额外 wall-clock 开销目标 `<=10%` | [本域合同](wasm-observability-timing-metrics.design.md#sr2-metrics-contract) | 同表首 [`#7378` 与验证边界](#obs-prd-sr2-shared) |
| [NFR-4 原文](#sr2-obligation-nfr-4) | NFR-4：status payload 单次稳定序列化预算默认 `<=64 KiB`、开启 top-N 后 `<=128 KiB` | [本域合同](wasm-observability-timing-metrics.design.md#sr2-metrics-contract) | 同表首 [`#7378` 与验证边界](#obs-prd-sr2-shared) |
| [NFR-5 原文](#sr2-obligation-nfr-5) | NFR-5：计时字段统一使用毫秒或微秒语义并显式标注单位 | [本域合同](wasm-observability-timing-metrics.design.md#sr2-metrics-contract) | 同表首 [`#7378` 与验证边界](#obs-prd-sr2-shared) |
| [NFR-6 原文](#sr2-obligation-nfr-6) | NFR-6：模块级明细默认上限 `top 10`，不含原始 payload 内容 | [本域合同](wasm-observability-timing-metrics.design.md#sr2-metrics-contract) | 同表首 [`#7378` 与验证边界](#obs-prd-sr2-shared) |
| [PRD-WORLD_RUNTIME-037 原文](#sr2-obligation-prd-world_runtime-037) | PRD-WORLD_RUNTIME-037（`test_tier_required`）：覆盖 observe runner 测试、代表模块 spec、wrapper shell 检查与 JSON/Markdown 汇总，保障模块级 contract/perf 证据与新模块接入 | [本域合同](wasm-observability-timing-metrics.design.md#sr2-metrics-contract) | 同表首 [`#7378` 与验证边界](#obs-prd-sr2-shared) |

目标 acceptance 另外要求：有效 `ModuleExecutionReceiptV1` 仅 `committed_success`；canonical no-effect 由 runtime `IntentDecisionV1` 区分；world branch、`member_generation`、decimal U64 与 UTF8 byte bound 全链一致；receipt core 不包含递归 block proof。migration/state/schedule/replay 精确字段由 interface 独占，运行发布点由 lifecycle/executor 独占。观测不可进入计费/世界 hash；Docker 构建 proof 与 external release finality 独立；SDK 旧 `wasm-1` optional/default 不变。完整 DC5 attachment 由 GWSC/schema 接收，SC9 全部 8 cells 与 provider/headed proof 不裁剪。

## 1. Executive Summary
- Problem Statement: 当前 WASM 体系的性能证据分散在 `build receipt`、本地 ignored perf probe 与零散 status 字段里，无法持续回答“慢在构建、缓存、执行还是路由过滤”。当 release regression、CI 漂移或节点侧热点出现时，owner 仍要靠临时日志和本地复现拆解。
- Proposed Solution: 为 `tools/wasm_build_suite`、`oasis7_wasm_executor`、`oasis7_wasm_router` 建立统一的 cumulative observability snapshot，并通过 `/v1/chain/status.wasm` 与 repo-owned summary 脚本输出稳定的 timing / cache / failure 指标，让性能归因进入正式 runtime 观测面。
- Success Criteria:
<a id="sr2-obligation-sc-1"></a>
### SC-1 原始条款

  - SC-1: `/v1/chain/status.wasm` 必须稳定暴露 `build/executor/router` 三组 machine-readable 指标，并与节点生命周期累计同步。
<a id="sr2-obligation-sc-2"></a>
### SC-2 原始条款

  - SC-2: 执行器必须区分 `memory cache hit`、`disk cache hit`、`compile miss` 三条路径，并提供对应的 wall-clock timing 聚合。
<a id="sr2-obligation-sc-3"></a>
### SC-3 原始条款

  - SC-3: build suite 必须输出 `total_build_wall_ms` 与至少 3 个阶段耗时字段，确保 canonical build 不再只有 hash/size 而无 cost 证据。
<a id="sr2-obligation-sc-4"></a>
### SC-4 原始条款

  - SC-4: router 必须提供 prepared subscription 与 parse-each-time 的 timing 对比入口，保证 `TASK-WORLD_RUNTIME-060` 的优化收益能持续复核。
<a id="sr2-obligation-sc-5"></a>
### SC-5 原始条款

Trace refs: O7-REQ-cf672e18-ed16-42a3-9338-ab7b965ac607；产品承接子范围：[REQ-DWE-001](../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-001)（确定性隔离边界同 `OBS-03`）。

  - SC-5: 指标设计不得把 `trace_id`、原始 payload 或无界 `module_id` 明细直接写入默认 status payload，默认口径需满足 bounded cardinality 与 deterministic isolation。

## 2. User Experience & Functionality
- User Personas:
  - `wasm_platform_engineer`: 需要持续判断热点在 build、compile cache、executor 还是 router，而不是每次重新插桩。
  - `runtime_engineer`: 需要将 `/v1/chain/status` 中的 WASM timing 与 storage/traffic 一起纳入候选与 incident 复核。
  - `qa_engineer`: 需要把 perf regressions 收敛为固定验收字段，而不是依赖临时 perf probe 日志截图。
  - 节点运营者: 需要知道节点当前 WASM 热点是冷启动编译、磁盘反序列化还是持续执行超时。
- User Scenarios & Frequency:
  - release 前复核：每次涉及 `tools/wasm_build_suite`、`oasis7_wasm_executor`、`oasis7_wasm_router` 或 `/v1/chain/status` 结构改动时执行。
  - CI / candidate incident：当 canonical build、executor timeout 或 router filter regression 被怀疑时执行。
  - 节点侧巡检：节点启动、模块更新或负载异常后按需查看 `/v1/chain/status.wasm` 与窗口 summary。
  - 热点回归验证：每次热路径优化后执行，确认收益进入稳定观测面而非只停留在一次性 perf probe。
- User Stories:
<a id="sr2-obligation-prd-world_runtime-036"></a>
### PRD-WORLD_RUNTIME-036 原始条款

  - PRD-WORLD_RUNTIME-036: As a `wasm_platform_engineer` / `runtime_engineer` / `qa_engineer`, I want the WASM build, executor, and router paths to emit bounded cumulative timing metrics and status snapshots, so that hotspot attribution no longer depends on ad hoc logs or ignored local perf probes.
- Critical User Flows:
  1. `build suite 构建模块 -> 记录 total/cargo/canonicalize/receipt timings -> 写入 metadata/receipt -> summary 脚本归档`
  2. `runtime 执行 module call -> 区分 memory cache hit / disk cache hit / compile miss -> 记录 compile/instantiate/call/decode timings -> 聚合到 executor snapshot`
  3. `router 准备订阅或匹配过滤器 -> 记录 prepare/match timing -> 更新 bounded counters/buckets -> 暴露给 status payload`
  4. `节点轮询 /v1/chain/status -> 读取 wasm snapshot -> 外部脚本做窗口 delta / p50 / p95 / top hotspot 汇总 -> 输出 summary.md/json`
- Functional Specification Matrix:
| 功能点 | 字段定义 | 按钮/动作行为 | 状态转换 | 排序/计算规则 | 权限逻辑 |
| --- | --- | --- | --- | --- | --- |
| build timing snapshot | `total_build_wall_ms`、`cargo_build_ms`、`canonicalize_ms`、`hash_ms`、`receipt_write_ms`、`wasm_size_bytes` | canonical build 完成后写入 metadata/receipt；dry-run 不写真实 timing | `pending -> built -> reported` | 默认按模块构建完成时间写入；summary 按模块与 runner 汇总 | 仅 canonical build / verify 入口可写 |
| executor cumulative snapshot | `calls_total`、`memory_cache_hits`、`disk_cache_hits`、`compile_misses`、`compile_ms_total`、`deserialize_ms_total`、`instantiate_ms_total`、`entrypoint_call_ms_total`、`decode_ms_total`、`failure_by_code`、`call_wall_ms_buckets` | 每次 `ModuleSandbox::call` 更新累计计数与固定 bucket | `cold -> warming -> hot -> degraded` | 默认只保留 totals、sum、bucket；不得记录原始 trace | runtime / node 进程本地写，status 只读 |
| router timing snapshot | `prepare_ms_total`、`match_ms_total`、`prepare_ms_buckets`、`match_ms_buckets`、`regex_compile_ms_total`、`prepared_hits`、`parse_fallbacks` | 准备订阅与匹配过滤器时更新累计指标 | `unprepared -> prepared -> matching` | 仅保留 bounded counters 与固定 bucket；按 stage 聚合 | 仅 router 路径写入 |
| status payload | `/v1/chain/status.wasm.build`、`/executor`、`/router`、`metrics_available`、`degraded_reason`、`observed_since_unix_ms` | 节点响应 status 请求时返回当前快照 | `available -> degraded -> unavailable` | 只暴露 bounded snapshot；不内嵌原始日志 | 节点读接口对观察者开放，写入限本地进程 |
| external summary | `window_ms`、`delta_calls`、`delta_compile_ms`、`delta_timeout_count`、`top_modules`、`p50/p95 buckets` | repo-owned 脚本读取 status samples 后输出 summary.md/json | `sampling -> aggregated -> archived` | 按窗口差分累计 counters；重启/reset 需缩窗 | 仅 operator/QA 脚本写 summary |
- Acceptance Criteria:
<a id="sr2-obligation-ac-1"></a>
### AC-1 原始条款

  - AC-1: `tools/wasm_build_suite` 必须为 canonical build 输出 `total_build_wall_ms` 与阶段耗时字段，且 dry-run 与真实构建在 schema 上可区分。
<a id="sr2-obligation-ac-2"></a>
### AC-2 原始条款

  - AC-2: `oasis7_wasm_executor` 必须区分 memory-cache hit、disk-cache hit、compile miss 三类路径，并为 `compile/deserialize/instantiate/entrypoint/decode` 提供累计耗时或固定 bucket。
<a id="sr2-obligation-ac-3"></a>
### AC-3 原始条款

  - AC-3: `oasis7_wasm_router` 必须输出 subscription prepare 与 filter match 的 timing/counter 指标，至少覆盖 prepared-hit、parse-fallback 与 regex-compile 三类信号。
<a id="sr2-obligation-ac-4"></a>
### AC-4 原始条款

Trace refs: O7-REQ-cf672e18-ed16-42a3-9338-ab7b965ac607；产品承接子范围：[REQ-DWE-001](../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-001)（确定性隔离边界同 `OBS-03`）。

  - AC-4: `/v1/chain/status` 必须新增 `wasm` section，并沿用 storage/traffic 的共享 snapshot 语义，不得把 timing 指标直接写入世界状态或共识数据。
<a id="sr2-obligation-ac-5"></a>
### AC-5 原始条款

  - AC-5: 默认 status payload 不得包含 `trace_id`、原始 input/output bytes、无界 `module_id -> metrics` map；若需要模块级明细，必须限制为 top-N 或显式 allowlist。
<a id="sr2-obligation-ac-6"></a>
### AC-6 原始条款

  - AC-6: 节点或 status lock 降级时，`degraded_reason` 必须显式说明 WASM metrics 不可用，但模块执行本身不得因此失败。
<a id="sr2-obligation-ac-7"></a>
### AC-7 原始条款

  - AC-7: repo 内必须提供可复用的 summary 入口，把 cumulative snapshot 转成窗口 delta、bucket-derived p50/p95 与热点摘要。
<a id="sr2-obligation-ac-8"></a>
### AC-8 原始条款

  - AC-8: 观测设计必须与现有 `TASK-WORLD_RUNTIME-060` perf probe、`chain-status-traffic-metrics` status snapshot 模式、`runtime-release-gate-metrics-template` 兼容，不得再引入一套平行口径。
- Non-Goals:
  - 不在本专题中定义新的 WASM ABI 或 host function 能力。
  - 不把 tracing span、open telemetry exporter 或远端 metrics backend 一并纳入首期范围。
  - 不在首期默认暴露逐 `trace_id` 或逐 payload 的超高基数明细。

### 模块本地 contract / perf 观测

全局 build/executor/router/status 指标与模块本地 contract/perf 观测是同一权威的两层，而不是两套平行体系：
- 每个模块可提供 `<module-dir>/observability/module_observe.json`，声明 build 参数、subscriptions、contract cases、router probes 与 `repeat >= 1` 的采样配置。
- `tools/wasm_module_observe` 是通用 spec-driven runner；`scripts/oasis7-wasm-module-observe.sh` 提供 `--spec` / `--manifest-path` 入口。
- runner 构建模块、执行 case、验证 prepared/fallback router probe，并复用现有 build/executor/router metrics delta，输出 machine-readable JSON 与人可读 Markdown。
- `_templates/module_observe.json` 是复制模板，`m1_rule_move/observability/module_observe.json` 是代表样例；模块差异只能通过 spec/fixture 表达，runner 不得增加 module-specific 分支。
- assertion failure 必须报告 case、期望和实际差异；`repeat=0`、无效路径、无法解码的要求字段必须显式失败。
- summary 默认 bounded，不转储原始 payload 或逐 trace 数据；模块本地 timing 同样不进入 world、consensus 或 replay state。

## 3. AI System Requirements (If Applicable)
- Tool Requirements: `tools/wasm_build_suite`、`oasis7_wasm_executor`、`oasis7_wasm_router`、`oasis7_chain_runtime` status payload、repo-owned summary script。
- Evaluation Strategy: 以“是否能稳定区分 build/compile/cache/execute/router 热点”与“是否能在 status/summary 中输出 machine-readable 证据”为主，不以一次性 benchmark 截图代替正式验收。

## 4. Technical Specifications
- Architecture Overview: WASM observability 采用与 storage/traffic 一致的本地 cumulative snapshot 模型。build timing 进入 metadata/receipt；executor/router timing 在进程内聚合为共享 snapshot；`oasis7_chain_runtime` 负责通过 `/v1/chain/status.wasm` 暴露 bounded machine-readable 状态；外部脚本再将累计 counters 转换为窗口 summary。
- Integration Points: `tools/wasm_build_suite/src/lib.rs`、`crates/oasis7_wasm_executor/src/lib.rs`、`crates/oasis7_wasm_router/src/lib.rs`、`crates/oasis7_chain_runtime/src/host/status_payload.rs`、`crates/oasis7_chain_runtime/src/host/storage_metrics.rs`、`doc/world-runtime/templates/runtime-release-gate-metrics-template.md`、`tools/wasm_module_observe`、`scripts/oasis7-wasm-module-observe.sh`、`crates/oasis7_builtin_wasm_modules/_templates/module_observe.json`、`crates/oasis7_builtin_wasm_modules/m1_rule_move/observability/module_observe.json` 及对应 GitHub task issue / Project。
- Edge Cases & Error Handling:
  - metrics lock 中毒：返回 `degraded_reason`，不得阻断正常 module call。
  - 节点重启 / `observed_since_unix_ms` 变化：外部 summary 自动缩窗，避免负 delta 或跨重启伪增量。
  - 冷启动 compile storm：允许 counters 快速增长，status payload 保持 bounded size。
  - 无模块执行流量：`metrics_available=false` 或 counters 保持 0，脚本不得伪造 p95。
  - 指标 schema 升级：保持 machine-readable 向后兼容或显式版本字段，避免 summary 静默误读。
  - build dry-run：显式标记无真实 timing，禁止输出伪 `0ms success`。
  - top-N 裁剪：超过上限时保留 `truncated=true` 或等价信号，禁止静默丢弃。
- Non-Functional Requirements:
<a id="sr2-obligation-nfr-1"></a>
### NFR-1 原始条款

  - NFR-1: 默认 `/v1/chain/status.wasm` payload 必须保持 bounded cardinality，未启用模块级 top-N 时不得随模块总数线性增长。
<a id="sr2-obligation-nfr-2"></a>
### NFR-2 原始条款

Trace refs: O7-REQ-cf672e18-ed16-42a3-9338-ab7b965ac607；产品承接子范围：[REQ-DWE-001](../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-001)（确定性隔离边界同 `OBS-03`）。

  - NFR-2: 观测写入不得改变 deterministic execution 输出；所有 timing/metrics 仅限本地观测层，不得进入共识数据、world state 或 replay contract。
<a id="sr2-obligation-nfr-3"></a>
### NFR-3 原始条款

  - NFR-3: 默认状态下，WASM metrics instrumentation 对现有 release perf probe 的额外 wall-clock 开销目标不高于 `10%`。
<a id="sr2-obligation-nfr-4"></a>
### NFR-4 原始条款

  - NFR-4: status payload 在默认配置下必须可在单次请求中稳定序列化，建议预算 `<=64 KiB`；开启 bounded top-N 明细后建议预算 `<=128 KiB`。
<a id="sr2-obligation-nfr-5"></a>
### NFR-5 原始条款

  - NFR-5: 计时字段必须统一使用毫秒或微秒语义并显式标注单位，禁止不同子系统混用无单位整数。
<a id="sr2-obligation-nfr-6"></a>
### NFR-6 原始条款

  - NFR-6: 模块级明细若存在，默认上限不得超过 `top 10`，且不得包含原始 payload 内容。
- Security & Privacy: timing/metrics 输出不得暴露原始请求内容、私钥、auth proof 或其他敏感 payload；任何调试级明细保持显式 env-gated，不进入默认 public status surface。

## 5. Risks & Roadmap
- Phased Rollout: MVP（snapshot schema、status surface 与首期 timing）→ v1.1（window summary、bucket-derived p50/p95 与 top-N hotspot）→ v2.0（纳入 release gate / candidate evidence 模板）。
- Technical Risks: 过度细粒度埋点造成观测本身过重；全量暴露 `module_id` 明细导致 status 无界增长；跨子系统时间单位或采样口径不一致导致错误归因；metrics 锁或刷新失败反向影响 runtime 可用性。

## 6. Validation & Decision Record

观测 schema、summary/runner 和边界回归的稳定证据入口见 [`evidence.md`](evidence.md)。计时样本、候选判断、任务状态及实时阻塞统一由 GitHub task issue / Project 与 Git history 追溯。

<a id="sr2-obligation-prd-world_runtime-037"></a>
### PRD-WORLD_RUNTIME-037 原始条款

| PRD-ID | 对应任务 | 测试层级 | 验证方法 | 回归影响范围 |
| --- | --- | --- | --- | --- |
| PRD-WORLD_RUNTIME-036 | `wasm-observability-timing-metrics` | `test_tier_required` | 设计文档审查、`doc-governance-check`、状态字段/schema 校验用例、summary 脚本 dry-run | WASM build/executor/router 热点归因、节点 status 可观测性 |
| PRD-WORLD_RUNTIME-037 | `wasm-module-observability-standardization` | `test_tier_required` | observe runner tests、代表模块 spec、wrapper shell check、JSON/Markdown summary | 模块级 contract/perf 证据与新模块接入 |

| 决策ID | 选定方案 | 备选方案（否决） | 依据 |
| --- | --- | --- | --- |
| DEC-WMTM-001 | 复用 storage/traffic 的 cumulative snapshot -> status payload -> external summary 模式 | 直接把 perf probe 日志提升为正式指标来源 | 现有 status/summary 模式已被节点与 triad 流量观测验证，维护成本更低。 |
| DEC-WMTM-002 | 默认只暴露 bounded totals/buckets，模块级明细采用 top-N / allowlist | 默认输出全量 `module_id -> timing` map | 默认全量明细会造成 status payload 与 cardinality 无界增长。 |
| DEC-WMTM-003 | timing 指标只留在本地观测面，不进入 world state / replay contract | 把 timing 直接落入事件或状态供全链回放 | wall-clock timing 不具确定性，进入 world state 会破坏 replay contract。 |
| DEC-WMTM-004 | 在同一权威中组合全局 status 指标与 module-local observe | 长期保留 module observability 独立三件套 | 两层复用相同 build/executor/router metrics，合并可避免 schema 与验收口径分叉。 |
