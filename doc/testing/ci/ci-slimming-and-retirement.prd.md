# CI 瘦身、同源熔断与安全退场需求

- 文档 ID：`PRD-TESTING-CI-SLIM-001`
- 状态：`active`
- 主责：`repository_health_engineer`；涉及门禁覆盖去向、分支保护检查调整或发布资格回执联动时与 `qa_engineer` 及对应模块负责人协同审读
- 上游：[testing 主 PRD](../prd.md#testing-sc-2)
- 配对系统设计：[CI 瘦身、同源熔断与安全退场系统设计](ci-slimming-and-retirement.design.md)
- 运营规程与处置基线分册：[CI 瘦身治理原则、分级裁剪方案与安全退场标准流程](ci-slimming-and-retirement-governance.md)
- 相邻契约：[CI 分级执行 PRD](ci-tiered-execution.prd.md)、[CI 控制面引擎、独立基础包与构建产物需求](ci-control-plane-and-artifacts.prd.md)
- 审读基线：`nil-studio/oasis7@8fe65a551a4c0b8063b7c4224050d6154c83a211`

## 1. 定位、目标与非目标

### 1.1 目标

随着门禁与过渡迁移脚手架累积，CI 体系若只有“准入新增”而无“信噪比评估、重复空转熔断与无自锁退场”产品能力，将导致无合并拦截权的陪跑检查拖慢日常 PR、主干空闲期周期全量重复空烧算力，以及快照式元测试锁死对僵尸工作流和过渡脚本的删减重构。

本需求定义 CI 生命周期治理的两项核心能力：
1. **四维信噪比量化评估、五档分级裁剪与跨 `policy_sha` 五步无自锁退场**：确保留在日常 `pull_request` 同步路径上的每一项检查都具备真实缺陷拦截价值，且死流、全跳过过渡流与已完成历史使命的影子脚手架可在不破坏受信基线隔离的前提下安全清退；
2. **周期全量回归（`periodic-full`）同主干 SHA 24 小时保鲜抑制与失败熔断止血**：在消除主干无新提交期间重复重回归浪费的同时，严守主线健康告警（`health`）与发布资格核验（`verify`）的安全边界。

产品适用性：N/A；reason=本专题约束研发流水线算力效率、主干周期回归幂等熔断与过期工作流安全退场，不改变游戏产品功能或外部玩家体验；scope=`.github/workflows/*.yml`、`scripts/ci-full-result.py`、`tools/oasis7-ci/src/full_result_decision.rs` 及 CI 元测试分层（`FIXED_TESTS` / `EVOLVING_POLICY_TESTS`）。

### 1.2 非目标

- 不以“瘦身降耗时”为由削减受影响业务代码的断言强度、故障恢复场景或跨平台发布前必跑验证。
- 不将 `same_sha_verified` 跳过观察记录冒充为可授予发布资格的真实全量运行成功回执。
- 不在缺乏真实运行样本或未核清下游打包/发布消费者前盲目物理删除活跃工作流。

## 2. 核心用户与高频场景

| 角色 | 高频使用场景 | 期望平台行为 |
| --- | --- | --- |
| 日常 PR 开发者 | 提交 Draft PR 锁边界或推送普通代码修改 | Draft 态免跑重型算力且不制造假红灯；转为 Ready 后对最新 `HEAD` 完整运行高信噪比门禁，不被零阻断权的 advisory 任务（如旧 PR 同步 CodeQL）拖慢 |
| CI 与仓库健康维护者 | 清理已完成切流使命的过渡预览工作流、旧版分片分支或影子治理脚本 | `FIXED_TESTS` 只守安全单调不变量而不锁死 YAML 行号/旧函数名，按五步 SOP 单片或双片平滑退场，零 `UnknownInputsError` 或 `policy_sha` 死锁 |
| 主干值守与发布负责人 | 周末或夜间 `main` 无新提交时观察 `rust-full.yml` 定时触发，或执行版本打包 `verify` | 24 小时内同验证身份已绿时自动输出 `same_sha_verified` 跳过重跑且 `health` 保持健康；遇确定性失败自动熔断止血但持续标红告警；发版 `verify` 仍严格核验 30 天内真实成功回执 |

## 3. 稳定需求与验收条款

<a id="req-ci-slim-001"></a>
### REQ-CI-SLIM-001：工作流四维信噪比评估、五档裁剪与零元治理自锁退场契约

Trace ID: O7-REQ-3bd60c13-370b-46e4-808f-dd152592d309

所有存量工作流巡检与新增门禁提案必须按**触发频次、Runner 墙钟/计费核时、真实业务缺陷拦截数、假阳性/自锁占比**四维口径归入五档处置（保留守卫 `Keep`、降频外迁 `Demote`、条件收窄 `Narrow Scope`、止血加固 `Fix & Circuit-Break`、退役清退 `Retire & Delete`）。受信 `policy_sha` 执行的 `FIXED_TESTS` 严禁冻结演进态工作流拓扑快照、YAML 行号或候选旧测试函数清单；任何降频或物理退役均须先核实验证义务承接去向与全链路消费者，确保全树零未登记路径残留且 Draft → Ready 状态转换完整覆盖当前最新 `HEAD`。

- 系统设计状态：已覆盖
- 系统设计依据：[五档裁剪分类、元测试解耦与跨版本退场状态机](ci-slimming-and-retirement.design.md#slimming-classification-and-retirement-engine)
- 实现状态：已验证
- 实现与验证依据：[`scripts/tests/ci-workflow.test.py`](../../../scripts/tests/ci-workflow.test.py)、[`scripts/tests/ci-workflow-guards-and-timeouts.test.py`](../../../scripts/tests/ci-workflow-guards-and-timeouts.test.py)、[`scripts/check-ci-scope-paths.py`](../../../scripts/check-ci-scope-paths.py)、[`doc/testing/ci/ci-slimming-and-retirement-governance.md`](ci-slimming-and-retirement-governance.md#workflow-disposition-baseline)
- 核对日期与基线：`2026-12-28`；基线 `nil-studio/oasis7@49a6295aa882b34617f578e95c3f78032136e5b1`。增量复核：`#11162`、`#11197` 补齐 CodeQL 输入路由，`#11312` 清理旧 Viewer 入口，工作流仍为 21 份。原验收基线 `2026-12-24` / `a7a7dc4ed4`（含 `codeql.yml` PR 陪跑降频外迁、`#8043`/`#10297`/`#10298` 僵尸工作流与影子治理脚手架清退、`#10372`/`#10412`/`#10525`/`#10823` `ci_version = "1.6.0"` 封版切流，以及 PR `#10922` `baseline` 两阶段并行文档门禁加速、PR `#10923`/`#10929` 拆包与旧包退役路径闭合及 PR `#10949` `phase4_readiness.py` 双写控制面同构复核；当前 `.github/workflows/*.yml` 共 21 个文件：16 个独立工作流与 5 个 `_reusable-*.yml` 均与运营分册逐项闭合）；环境：Hosted Linux CI（`baseline` / `workflow-governance` 门禁）及本地 `ci-workflow.test.py`、`ci-workflow-guards-and-timeouts.test.py`（29 项）与 `check-ci-scope-paths.py` 契约测试；验收范围：四维评估与 21 个工作流五档处置基线对齐、`FIXED_TESTS` / `EVOLVING_POLICY_TESTS` 防自锁双层隔离、全树零未知路径及 Draft 至 Ready 五态安全转换契约（见 `AC-CI-SLIM-001`）
- 剩余范围：无（单 owner 不分片 `artifact-v1` `partitions=["all"]` 模式与 `verify_gate` 跨 `policy_sha` `N <-> N-1` 兼容层属受控安全边界；后续常规工作流演进按五步退场 SOP 推进）

<a id="ac-ci-slim-001"></a>
#### AC-CI-SLIM-001：无自锁退场、全树路径闭合与 Draft 转换完整性验收

Trace refs: O7-REQ-3bd60c13-370b-46e4-808f-dd152592d309；对应 [REQ-CI-SLIM-001](#req-ci-slim-001)。

1. 删除已无调用方的过渡工作流或演进脚本并同步更新 `ci-required-scope.json` 与 `EVOLVING_POLICY_TESTS` 后，`check-ci-scope-paths.py` 对 `git ls-tree -rz HEAD` 保持零未知路径，且受信 `FIXED_TESTS` 不发生快照自锁失败。
2. 调整 Draft 跳过逻辑必须通过 `Draft 新建/推送`、`ready_for_review`、`Ready 后新推送`、`converted_to_draft` 与 `已选中必要任务意外 skipped` 五类状态转换契约测试，绝不允许草稿态跳过结果直接放行 Ready PR。

<a id="req-ci-slim-002"></a>
### REQ-CI-SLIM-002：`periodic-full` 同主干 SHA 保鲜抑制、失败熔断与发布回执分离契约

Trace ID: O7-REQ-2113fa30-ccde-4e17-9488-633c48d0fe13

周期完整回归（`rust-full.yml`）准入器必须按四元组完整验证身份 `(source_sha, policy_sha, definition_digest, workflow_id)` 执行同源幂等与熔断裁决：
1. **同源 24 小时保鲜抑制**：当 `main` 无新提交且同一验证身份在 `SAME_SHA_FRESHNESS_SECONDS`（`86,400` 秒）内已有真实成功 `oasis7.ci-full-result/v1` 回执时，输出 `same_sha_verified` 观察记录并跳过重型矩阵；`health()` 在保鲜窗内认可该观察为健康，而发布资格校验 `verify`（`verify_receipt`）必须继续严格核验 30 天内真实全量成功回执（拒绝将跳过观察记录本身当作发布凭证）；
2. **确定性与瞬态失败熔断止血**：同一验证身份确认为确定性失败且 `main` 无新提交时触发 `deterministic_failure_circuit_break` 停止空转重跑，平台瞬态故障允许有界单次重试后触发 `transient_failure_circuit_break`；**两种失败熔断状态下 `health()` 与 `verify` 必须持续保持失败（red）阻断**，直至新提交修复或手动 `workflow_dispatch` 强制重验成功。

- 系统设计状态：已覆盖
- 系统设计依据：[同源四元组幂等保鲜、失败熔断与发布核验分离设计](ci-slimming-and-retirement.design.md#same-sha-idempotency-and-circuit-breaker)
- 实现状态：已验证
- 实现与验证依据：[`scripts/ci-full-result.py`](../../../scripts/ci-full-result.py)、[`tools/oasis7-ci/src/full_result_decision.rs`](../../../tools/oasis7-ci/src/full_result_decision.rs)、[`scripts/tests/ci-full-result-idempotency.test.py`](../../../scripts/tests/ci-full-result-idempotency.test.py)、[`tools/oasis7-ci/tests/full_result_contracts.rs`](../../../tools/oasis7-ci/tests/full_result_contracts.rs)
- 核对日期与基线：`2026-12-28`；基线 `nil-studio/oasis7@49a6295aa882b34617f578e95c3f78032136e5b1`。增量复核：`#11002` 补测当前尝试已有失败任务时立即退出，并区分历史失败与新一轮重跑。原验收基线 `2026-12-24` / `a7a7dc4ed4`（含 `#10537` 工作流超时守卫、`#10720` `ci-full-result.py` 多分块有界 HTTP 读取组装与截断分页集合恢复，以及 `#10923`/`#10929` `check-ci-scope-paths.py` 拆包与退役包作用域同步复核）；环境：Hosted Linux CI（`rust-full.yml` `periodic-full` 线上调度）及本地 `ci-full-result.test.py`、`ci-full-result-idempotency.test.py` 与 `oasis7-ci` `full_result_contracts` 契约测试套件；验收范围：四元组身份 24 小时 `same_sha_verified` 保鲜跳过、确定性/瞬态失败熔断期间 `health()` 持续标红、手动 `workflow_dispatch` 绕过重验及 `verify_receipt` 30 天真实全量成功回执核验（见 `AC-CI-SLIM-002`）
- 剩余范围：无

<a id="ac-ci-slim-002"></a>
#### AC-CI-SLIM-002：保鲜跳过、失败标红保持与发布资格防伪验收

Trace refs: O7-REQ-2113fa30-ccde-4e17-9488-633c48d0fe13；对应 [REQ-CI-SLIM-002](#req-ci-slim-002)。

1. 同一 `(source_sha, policy_sha, definition_digest, workflow_id)` 在 24 小时内已有真实绿灯回执时，`periodic_decision` 返回 `same_sha_verified` 且 `health()` 返回健康；超过 24 小时或任一身份分量变化（如 `policy_sha` 或 `definition_digest` 更新）时必须重新准入执行真实全量回归。
2. 仅存在 `same_sha_verified` 观察产物而无底层真实全量成功回执，或处于 `deterministic_failure_circuit_break` / `transient_failure_circuit_break` 时，`verify_receipt` 必须拒绝授予发布资格，且失败熔断期间 `health()` 必须持续返回非健康状态。
3. 手动 `workflow_dispatch` 始终绕过同源跳过与熔断抑制，允许操作者强制发起真实重验。

## 4. 相邻权威与维护触发

- 现存工作流逐项处置基线表、五步退场操作清单与 9 项全链路消费者核查模板：维护于 [CI 瘦身治理运营分册](ci-slimming-and-retirement-governance.md)，避免在需求文档与规程分册间复制逐文件大表。
- 新增或物理删除 `.github/workflows/*.yml` 文件时，须在同一 PR 同步刷新运营分册基线表与 `ci-required-scope.json` 路径规则。
