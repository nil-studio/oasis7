# CI 瘦身、同源熔断与安全退场系统设计

- 状态：`active`
- 主责：`repository_health_engineer`；全量健康与发布回执边界与 `qa_engineer` 协同审读
- 配对需求文档：[CI 瘦身、同源熔断与安全退场需求](ci-slimming-and-retirement.prd.md)（`PRD-TESTING-CI-SLIM-001`）
- 配套运营规程：[CI 瘦身治理原则、分级裁剪方案与安全退场标准流程](ci-slimming-and-retirement-governance.md)
- 相邻系统设计：[CI 分级执行设计](ci-tiered-execution.design.md)、[CI 控制面通用引擎与业务策略解耦](ci-engine-and-policy-decoupling.design.md)、[版本化 CI 独立基础包设计](ci-versioned-foundation-package.design.md)
- 审读基线：`nil-studio/oasis7@8fe65a551a4c0b8063b7c4224050d6154c83a211`

## 1. 问题、目标与非目标

### 1.1 问题与设计目标

在受 `policy_sha` 零信任基线保护的 CI 架构中，日常 PR 运行在合并提交上，但规划器、结果判定器（`verify-gate` / `full-result`）与固定红线元测试（`FIXED_TESTS`）均从 `origin/main` 提取执行。若元测试锁死演进态工作流结构，或周期全量任务在主干静止期无差别每 4 小时拉起重型矩阵（并在确定性故障时无限重试），会造成算力严重浪费与自我演进死锁。

本设计实现：
1. **防自锁双层元测试架构与跨 `policy_sha` 安全退场状态机**，支撑工作流五档裁剪与过渡代码平滑清退；
2. **基于四元组完整验证身份的 `periodic-full` 同源 24 小时保鲜抑制与双态失败熔断状态机**，严格隔离“调度节流观察”与“发布放行凭证”。

### 1.2 非目标

- 不改变 `required-gate` 对“所有已选中必要组必须真实 `success`、意外 `skipped` 必须阻断”的铁律。
- 不为节省算力而在候选 PR 上信任旧 `HEAD` 或草稿态跳过结果。

## 2. 上游约束与需求承接

### 2.1 需求承接与分配表

| 上游条款（`path#fragment`） | 本设计条款（`#anchor`） | 具体 obligation 与适用条件 | 验证方法与证据 | 未覆盖范围与产品适用性 |
| --- | --- | --- | --- | --- |
| Trace refs: `O7-REQ-3bd60c13-370b-46e4-808f-dd152592d309`；[REQ-CI-SLIM-001](ci-slimming-and-retirement.prd.md#req-ci-slim-001) | [五档裁剪分类、元测试解耦与跨版本退场状态机](#slimming-classification-and-retirement-engine) | 隔离受信 `FIXED_TESTS` 单调安全不变量与候选 `EVOLVING_POLICY_TESTS` 拓扑演进断言，校验全树零未知路径、可执行 Job 显式超时与 Draft 五态安全转换，支撑死流与过渡脚手架无死锁退场 | 工作流拓扑、超时守卫与路径闭合单测：[`scripts/tests/ci-workflow.test.py`](../../../scripts/tests/ci-workflow.test.py)、[`scripts/tests/ci-workflow-guards-and-timeouts.test.py`](../../../scripts/tests/ci-workflow-guards-and-timeouts.test.py)、[`scripts/tests/ci-workflow-cache-and-local-check.test.py`](../../../scripts/tests/ci-workflow-cache-and-local-check.test.py) | 产品适用性：N/A；reason=CI 工作流生命周期治理、元测试防自锁分层与 Draft 门禁状态机；scope=`.github/workflows/*.yml`、`scripts/ci-required-scope.json` 与工作流契约测试 |
| Trace refs: `O7-REQ-2113fa30-ccde-4e17-9488-633c48d0fe13`；[REQ-CI-SLIM-002](ci-slimming-and-retirement.prd.md#req-ci-slim-002) | [同源四元组幂等保鲜、失败熔断与发布核验分离](#same-sha-idempotency-and-circuit-breaker) | 按 `(source_sha, policy_sha, definition_digest, workflow_id)` 执行 24 小时 `same_sha_verified` 抑制及 `deterministic_failure_circuit_break` / `transient_failure_circuit_break` 熔断，保持失败态 `health` 标红且 `verify_receipt` 仅采信真实全量绿灯回执 | Python 与原生 Rust 同源幂等/熔断契约单测：[`scripts/tests/ci-full-result-idempotency.test.py`](../../../scripts/tests/ci-full-result-idempotency.test.py)、[`scripts/tests/ci-full-result.test.py`](../../../scripts/tests/ci-full-result.test.py)、[`tools/oasis7-ci/tests/full_result_contracts.rs`](../../../tools/oasis7-ci/tests/full_result_contracts.rs) | 产品适用性：N/A；reason=主干周期全量回归调度节流、故障止血与发布回执校验隔离；scope=`rust-full.yml`、`scripts/ci-full-result.py` 与 `tools/oasis7-ci/src/full_result_decision.rs` |

## 3. 当前状态、目标状态与差距

| 子系统 | 当前状态（基线 `8fe65a55`） | 目标状态 | 剩余差距与维护边界 |
| --- | --- | --- | --- |
| 工作流资产与过渡脚手架清退 | 活跃 `.github/workflows/*.yml` 已收敛为 21 个文件（16 个独立工作流 + 5 个 `_reusable-*.yml`，含 `#10513` 新增的标签幂等清理工作流 `rust-label-noop-cleanup.yml`）；`pr-fast-preview.yml`、`ecs-build-metrics.yml`、`codeql-rust-model-diagnostic.yml` 已删除，`codeql.yml` 已移出 PR 同步路径，`#10297`/`#10298` 已清退 7,755 行过渡影子代码，`#10322`/`#10372`/`#10525` 已完成 `ci_version = "1.6.0"` 封版、拆离动态耗时表、退役旧 5 分片 `v1` 协议并关闭 `#10250` | 持续保持零 0 运行死流、零无阻断权高频陪跑、过渡开关 TTL 不超过双版本窗口 | 无未结切换缺口；单 owner 不分片模式与跨 `policy_sha` `N <-> N-1` 验证器分层按常态安全边界维护 |
| `periodic-full` 同源保鲜与熔断 | `scripts/ci-full-result.py` 与 `tools/oasis7-ci/src/full_result_decision.rs` 均已实现 `SAME_SHA_FRESHNESS_SECONDS = 86400` 及三类跳过/熔断判定，并接入 `rust-full.yml` | 静止期零无效重复重跑、故障期不刷爆账单且绝不掩盖主线红灯或伪造发版资格 | 下游 `ecs-packages.yml`、`release-packages.yml`、`testnet-packages.yml` 升级时持续通过契约单测守护 `verify` 只读回执链路 |

## 4. 边界、组件结构与设计条款

<a id="slimming-classification-and-retirement-engine"></a>
### 4.1 五档裁剪分类、元测试解耦与跨版本退场状态机

1. **元测试防自锁双层隔离**：
   - **`FIXED_TESTS`（驻留 `policy_sha` 强制执行）**：仅校验单调外部安全不变量——全树未知路径 `UnknownInputsError` fail-closed、跨分支缓存写隔离、门禁回执防伪造、选中分片无交集且并集完整、以及所有可执行 Job 显式声明有界 `timeout-minutes`；严禁硬编码演进态 Job `needs:` 拓扑快照、YAML 绝对行号或候选旧测试函数名列表。
   - **`EVOLVING_POLICY_TESTS`（随候选同 PR 演进）**：承载常规工作流步骤组织、容器摘要、分片配额与路由断言，使不触碰 `policy_sha` 硬核校验器的常规瘦身可在**单个 `[Slice: Chore]` PR** 内原子完成。
2. **跨 `policy_sha` 两阶段退场协议（`PR-A -> PR-B`）**：
   - 当拟退役的 Job 或逻辑组仍被当前 `origin/main` 的 `verify_gate.rs` 或 `ci-full-result.py` 硬性要求存在时，`PR-A` 先在受信验证器中落盘受版本号或显式退役映射门控的兼容分支（未启用前旧节点 100% 强制）；`PR-A` 合入成为新 `policy_sha` 后，`PR-B` 再启用新版本并物理删除旧工作流/节点及配套 `ci-required-scope.json` 死路径规则。
3. **Draft PR 算力短路与五态安全门禁**：
   - Draft PR 跳过重型编译与测试矩阵，但 `required-gate` 与边界门禁对 `ready_for_review` 事件强制重估当前最新 `HEAD` `SHA`，任何被选中必要组若处于草稿残留 `skipped` 状态一律按失败阻断。

<a id="same-sha-idempotency-and-circuit-breaker"></a>
### 4.2 同源四元组幂等保鲜、失败熔断与发布核验分离

`periodic-admission` 在每次定时 cron 唤醒时计算当前完整验证身份 $I = (\text{source\_sha}, \text{policy\_sha}, \text{definition\_digest}, \text{workflow\_id})$，并扫描历史运行与回执序列：

1. **四元组精确匹配与 `same_sha_verified` 保鲜**：
   - 仅当四个分量全部相等（因此工作流定义变更、`policy_sha` 前进或 `main` 合入新代码均会立即失效旧身份），且距离最近一次真实成功 `oasis7.ci-full-result/v1` 回执的时间差 $\Delta t \le 86400\text{s}$ 时，准入器返回 `admit=false, reason="same_sha_verified"` 并写出带 `observed_at` 时间戳的轻量观察产物。
2. **确定性与瞬态故障分类熔断**：
   - 若同一身份 $I$ 最近一次真实运行因测试断言、编译、配置或脚本错误结束（确定性失败），后续定时唤醒直接返回 `admit=false, reason="deterministic_failure_circuit_break"`；
   - 若因 `timed_out`、`cancelled`、`startup_failure` 或无失败 step 的 runner 失联结束（瞬态故障），仅放行 **1 次** 自动重试；若再次失败则转入 `transient_failure_circuit_break` 停止继续空转。
3. **`health()` 与 `verify_receipt()` 的双轨判定契约**：

| 当前主干验证身份状态 | `periodic_decision` 定时准入 | `health()` 主线健康度判定 | `verify_receipt()` 发版放行判定 | 手动 `workflow_dispatch` |
| --- | --- | --- | --- | --- |
| 4 小时到期且无同源记录（或已超 24h） | `admit=true`（启动完整回归） | 按在途预算与上轮状态判定 | 仅接受 30 天内同 SHA 真实成功回执 | 强制启动完整回归 |
| 24h 内已有同四元组真实成功回执 | `admit=false`（`same_sha_verified`） | **健康（Green）**（识别有效 `observed_at`） | **仅校验底层真实成功回执**（拒绝仅凭跳过观察放行） | 强制启动完整回归 |
| 同四元组命中确定性失败熔断 | `admit=false`（`deterministic_failure_circuit_break`） | **不健康（Red，持续告警）** | **拒绝放行（Fail-closed）** | 强制启动完整回归 |
| 同四元组重试后命中瞬态失败熔断 | `admit=false`（`transient_failure_circuit_break`） | **不健康（Red，持续告警）** | **拒绝放行（Fail-closed）** | 强制启动完整回归 |

## 5. 验证与回归保护

- **同源保鲜与熔断双端一致性回归**：[`scripts/tests/ci-full-result-idempotency.test.py`](../../../scripts/tests/ci-full-result-idempotency.test.py) 与 [`tools/oasis7-ci/tests/full_result_contracts.rs`](../../../tools/oasis7-ci/tests/full_result_contracts.rs) 覆盖 24h 边界内外、`policy_sha`/`definition_digest` 漂移重跑、确定性单次即熔断、瞬态重试一次后熔断、熔断期间 `health()` 保持失败以及 `verify` 拒绝伪造/跳过回执的正反例。
- **工作流守卫与全树路径回归**：[`scripts/tests/ci-workflow-guards-and-timeouts.test.py`](../../../scripts/tests/ci-workflow-guards-and-timeouts.test.py) 与 `scripts/check-ci-scope-paths.py` 在每次 `baseline` / `workflow-governance` 中自动核验无悬空路径引用与超时配置完整性。

## 6. 设计决策与长期风险

| 决策 | 选定方案与依据 | 风险与缓释措施 |
| --- | --- | --- |
| 保鲜键绑定完整四元组而非仅 `source_sha` | 若仅比较 `source_sha`，当基础镜像摘要、策略规则或工作流模板修复合入时可能漏跑新控制面下的全量验证 | 控制面提交会重置四元组并触发一次真实全量回归，属预期安全成本 |
| 熔断跳过期间 `health()` 持续标红 | 若熔断跳过被记为“最近一次运行绿色/跳过正常”，会掩盖主线已损坏的事实 | 值守与发布脚本读取 `health()` 即获知确切失败 run 链接，修复合入新 SHA 后自动解除熔断 |
