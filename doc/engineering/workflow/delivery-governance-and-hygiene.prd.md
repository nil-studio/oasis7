# 交付治理、代码卫生与三层度量需求

- 文档 ID：`PRD-ENGINEERING-037`
- 状态：`active`
- 主责：`repository_health_engineer`；具体业务切片边界与暗发布工单生命周期由各模块负责人协同维护
- 上游：[engineering 主 PRD](../prd.md#PRD-ENGINEERING-037)
- 配对系统设计：[交付治理、代码卫生与三层度量系统设计](delivery-governance-and-hygiene.design.md)
- 关联流程权威：[开发流程规范](source-of-truth.md)、[暗发布切片、契约锁边界与熔断规范](pr-slicing-and-circuit-breaker.md)、[Issue 五类与交接](issue-and-handoff.md)、[项目拆解与并行开发](parallel-decomposition.md)
- 审读基线：`nil-studio/oasis7@68cd29b5d344f3b1c3b8b61f61bebce7a672c80f`

## 1. 定位、目标与非目标

### 1.1 目标

在高并发多会话并行开发模式下，工程治理平台需要将开发流程规范转化为**秒级前置阻断、演进期无自锁、全链路可量化**的自动化护栏：
1. 在编码与 PR 入口约束单次变更的爆炸半径（切片类型、Crate 白名单、架构环跨度与业务需求关联）；
2. 对暗发布过渡代码（`// dark:` 与非测试 `#[allow(dead_code)]`）实施绑定开放工单的生命周期追踪，同时防止“先合入 PR、后关闭 Issue”锁死主干 `push` 历史区间回扫；
3. 保持受管工作树零临时状态文件污染与统一空白字符卫生；
4. 提供一键式的三层开发体系全景统计与严格校验 CLI，实时度量第一层需求、第二层系统设计与第三层代码/工单/PR 的端到端对齐度。

产品适用性：N/A；reason=本专题定义面向研发交付、代码卫生与仓库可观测性的工程治理产品能力，不涉及游戏内世界状态、经济系统或外部玩家交互；scope=`pr-boundary-gate`、`check-rust-hygiene`、工作树卫生门禁及三层开发体系全景报表工具。

### 1.2 非目标

- 不替代 `source-of-truth.md` 的通用协作授权原则，也不新增人工审批委员会或本地 `.pm` 任务台账。
- 不将机械行数上限或建议的 30 文件任务规模异化为逼迫开发者删减测试或切碎原子语义的教条。
- 不在主干历史区间回扫中因正常关单动作追溯惩罚已合入的历史提交。

## 2. 核心用户与高频场景

| 角色 | 高频使用场景 | 期望平台行为 |
| --- | --- | --- |
| 功能开发者 / Coding Agent | 开启跨层任务并创建前置契约 Draft PR，或分片合入暗发布代码 | 空提交契约 Draft 秒级校验元数据并免跑重型编译；`// dark: #<issue>` 在工单开放期合法放行，关单后新增引用在 PR 阶段被精准拦截 |
| 主干值守与发布维护者 | PR 合入 `main` 后立即关闭对应跟踪 Issue，触发 `main` push 门禁回扫 | `push` 宽区间回扫对历史已合入的关单标记自动降级为 `WARN` 提示而不阻断主干流水线，消除 `range_base` 死锁 |
| 架构与治理负责人 | 定期盘点三层体系健康度、孤儿需求、未核实状态卡及工单/PR 归属率 | 单条离线或带 `--github` 的命令即可输出终端摘要与结构化 JSON 报表，并支持 `--strict` 作为自动化健康探针 |

## 3. 稳定需求与验收条款

<a id="req-gov-slice-001"></a>
### REQ-GOV-SLICE-001：PR 切片边界、契约锁白名单与架构环爆炸半径门禁

Trace ID: O7-REQ-e7396138-4d49-4c25-81de-5c5f90b55b3a

每个非豁免 PR 必须显式声明合法的 `Slice-Type`（`Dark` / `Adapter` / `Cutover` / `Bugfix` / `Docs` / `Chore` / `CI-Release`）与 `Allowed-Crates`，并受对应有效增删行上限、单 PR 最多 6 个 workspace 成员、PR 切片四环（`L0–L3`）最大跨度不超过 2（禁止 `L0` 直穿 `L3`）、英文标题/提交信息、只读控制面锁及 `Merge-Hold` 物理阻断保护；零文件改动的契约 Draft 在元数据与 `Trace-Refs` 校验通过后短路放行。

- 系统设计状态：已覆盖
- 系统设计依据：[PR 切片、环跨度与控制面锁门禁设计](delivery-governance-and-hygiene.design.md#pr-boundary-and-ring-gate)
- 实现状态：已实现待验证
- 实现与验证依据：[`scripts/check-pr-boundaries.sh`](../../../scripts/check-pr-boundaries.sh)、[`scripts/governance/pr-boundary-limits.sh`](../../../scripts/governance/pr-boundary-limits.sh)、[`.github/workflows/pr-boundary-gate.yml`](../../../.github/workflows/pr-boundary-gate.yml)
- 核对日期与基线：`2026-12-21`；基线 `nil-studio/oasis7@68cd29b5d344f3b1c3b8b61f61bebce7a672c80f`
- 剩余范围：随新拆包持续同步 `L0–L3` 切片环映射并观测工程平台模块补齐后的切片归属分布

<a id="ac-gov-slice-001"></a>
#### AC-GOV-SLICE-001：切片越界阻断与零改动契约短路验收

Trace refs: O7-REQ-e7396138-4d49-4c25-81de-5c5f90b55b3a；对应 [REQ-GOV-SLICE-001](#req-gov-slice-001)。

1. 修改超出 `Allowed-Crates`、`[Slice: Docs]` 触碰 `crates/` 或 `scripts/`、单 PR 触碰超过 6 个包或同时包含 `L0` 与 `L3` 包、或非锁有效行数超出对应切片阈值时，`scripts/check-pr-boundaries.sh` 在无 `pr-boundary-override` 标签下必须失败阻断。
2. 携带 `Merge-Hold: active` 或暂停标签的 PR 即使拥有 `pr-boundary-override` 也必须被物理阻断。
3. `0` 文件变更的 Draft PR 仅校验元数据与已声明 `Trace-Refs`，不触发重型业务编译矩阵。

<a id="req-gov-hygiene-001"></a>
### REQ-GOV-HYGIENE-001：暗发布过渡标记工单绑定与 PR/Push 分层阻断策略

Trace ID: O7-REQ-2e3c8193-af1e-4844-aaac-1f1f884d97c2

首方 Rust 源码中不得存在悬空的 `src/*.rs` 孤儿模块文件；所有过渡态 `// dark: #<issue>` 与非测试 `#[allow(dead_code)]`（不含显式声明结构性原因的 `// keep(dead_code): <reason>`）必须绑定真实开放的 GitHub Issue。门禁须支持按事件分层执行：`pull_request` 阶段对关联已关闭 Issue 的标记执行严格阻断（`error`），而 `main` 分支 `push` 历史区间回扫对“合入时开放、回扫时已关闭”的工单降级为告警（`warn`），防止先合入后关单锁死主干 `range_base`。

- 系统设计状态：已覆盖
- 系统设计依据：[代码卫生扫描与关单策略分层设计](delivery-governance-and-hygiene.design.md#rust-hygiene-and-closed-issue-policy)
- 实现状态：已实现待验证
- 实现与验证依据：[`scripts/check-rust-hygiene.py`](../../../scripts/check-rust-hygiene.py)、[`scripts/tests/check-governance-hygiene-gate.test.py`](../../../scripts/tests/check-governance-hygiene-gate.test.py)、[`scripts/tests/check-governance-hygiene-push-range.test.py`](../../../scripts/tests/check-governance-hygiene-push-range.test.py)
- 核对日期与基线：`2026-12-21`；基线 `nil-studio/oasis7@68cd29b5d344f3b1c3b8b61f61bebce7a672c80f`（PR `#10266` 落地 `--closed-issue-policy`，PR `#10267`/`#10286`/`#10289`/`#10290` 清零全仓存量关单标记）
- 剩余范围：后续周期性关单后的增量过渡标记退役巡检

<a id="ac-gov-hygiene-001"></a>
#### AC-GOV-HYGIENE-001：孤儿源码、无单号死码与分层关单策略验收

Trace refs: O7-REQ-2e3c8193-af1e-4844-aaac-1f1f884d97c2；对应 [REQ-GOV-HYGIENE-001](#req-gov-hygiene-001)。

1. 未挂载到模块树的 `src/*.rs`、无 `#<issue>` 且无 `keep(dead_code)` 说明的非测试 `#[allow(dead_code)]` 在本地与 CI 均返回非零。
2. `--closed-issue-policy error`（PR 默认）遇到已关闭 Issue 返回退出码 `1`；`--closed-issue-policy warn`（`main` push 回扫）输出 `[WARN]` 诊断并返回退出码 `0`，且不影响语法错误或未绑定单号违规的硬阻断。

<a id="req-gov-hygiene-002"></a>
### REQ-GOV-HYGIENE-002：工作树洁净度、禁入过程目录与空白字符门禁

Trace ID: O7-REQ-f19458c6-3341-4270-821c-1d23eb7da44a

版本库必须拦截本地过程与会话目录（如 `.pm/` 活跃台账、未授权 `.codex/` 私有状态、`session.meta`、未受控 `*.log` 及临时运行回执）入仓，并保持受管文本文件的尾随空白、文件尾换行与冲突标记清洁，确保跨平台 checkout 与增量 diff 确定性。

- 系统设计状态：已覆盖
- 系统设计依据：[工作树禁入产物与空白字符卫生设计](delivery-governance-and-hygiene.design.md#worktree-and-whitespace-hygiene)
- 实现状态：已实现待验证
- 实现与验证依据：[`scripts/check-governance-hygiene.py`](../../../scripts/check-governance-hygiene.py)、[`scripts/tests/check-governance-hygiene-whitespace.test.py`](../../../scripts/tests/check-governance-hygiene-whitespace.test.py)
- 核对日期与基线：`2026-12-21`；基线 `nil-studio/oasis7@68cd29b5d344f3b1c3b8b61f61bebce7a672c80f`
- 剩余范围：新增工具临时输出目录时同步纳入 `.gitignore` 与卫生门禁回归

<a id="ac-gov-hygiene-002"></a>
#### AC-GOV-HYGIENE-002：禁入路径与空白退化拦截验收

Trace refs: O7-REQ-f19458c6-3341-4270-821c-1d23eb7da44a；对应 [REQ-GOV-HYGIENE-002](#req-gov-hygiene-002)。

1. 向受管 Git 索引添加禁入过程文件或引入尾随空白/合并冲突标记时，`check-governance-hygiene` 与 `git diff --check` 必须在 baseline 预检阶段失败并给出精确路径。

<a id="req-gov-trace-002"></a>
### REQ-GOV-TRACE-002：三层开发体系全景统计与端到端对齐度审计报表

Trace ID: O7-REQ-c1f4d7bb-38c4-44ee-8931-9744bf81d1ac

仓库必须提供固化的三层开发体系一键统计与审计工具（支持人类可读终端摘要与机器可读 `--format json`），单次运行即可汇总：第一层双状态卡分布与滞后未核实叶卡数、第二层系统设计覆盖率与孤儿 `O7-REQ-*` 数、第三层 71+ workspace crate 架构环映射完整度、代码 `// dark:` / `allow(dead_code)` 合规计数，以及可选的 GitHub 开放 Issue 标签合规性与业务 PR 可见正文 `Trace-Refs` 达标率；在 `--strict` 模式下任一核心不变量退化必须返回非零退出码。

- 系统设计状态：已覆盖
- 系统设计依据：[跨层追踪与三层度量引擎设计](delivery-governance-and-hygiene.design.md#trace-gate-and-three-tier-report)
- 实现状态：已实现待验证
- 实现与验证依据：[`scripts/check-governance-hygiene-three-tier-report.py`](../../../scripts/check-governance-hygiene-three-tier-report.py)、[`scripts/tests/check-governance-hygiene-three-tier-report.test.py`](../../../scripts/tests/check-governance-hygiene-three-tier-report.test.py)
- 核对日期与基线：`2026-12-21`；基线 `nil-studio/oasis7@68cd29b5d344f3b1c3b8b61f61bebce7a672c80f`（PR `#10345` 固化入仓并纳入 `baseline` 自动单测发现）
- 剩余范围：当前报表的双状态卡分布与二层孤儿 ID 检查仅遍历 `doc/product/`（工程平台域目前仅统计 `professional_declared_ids` 声明数与全仓确定性格式/唯一性错误）；将工程平台 PRD 的状态卡与二层设计承接纳入报表聚合与 `--strict` 检查属于后续待实现范围

<a id="ac-gov-trace-002"></a>
#### AC-GOV-TRACE-002：离线/在线三层报表汇总与 `--strict` 门禁验收

Trace refs: O7-REQ-c1f4d7bb-38c4-44ee-8931-9744bf81d1ac；对应 [REQ-GOV-TRACE-002](#req-gov-trace-002)。

1. 离线运行输出稳定的 `layer1_product`、`layer2_design_and_trace`、`layer3_execution_and_code` 三层分段及顶层 `schema_version`、`head`、`ok`、`blocking_findings` 字段的 JSON，不发起隐式网络请求。
2. 传入 `--github` 或离线 `--github-issues-json` / `--github-prs-json` 快照时，准确检出缺 `type:*` 标签、互斥 `implementation:*` 标签冲突、引用未声明 `O7-REQ-*` 以及仅在 HTML 注释中含有 `Trace-Refs` 而可见正文缺失的违规业务 PR，并在 `--strict` 下返回非零。

## 4. 设计覆盖与实现状态总表

| 需求条款 | Trace ID / 引用 | 系统设计状态 | 实现状态 | 关键入口与测试依据 |
| --- | --- | --- | --- | --- |
| [REQ-GOV-SLICE-001](#req-gov-slice-001) | `O7-REQ-e7396138-4d49-4c25-81de-5c5f90b55b3a` | 已覆盖 | 已实现待验证 | `scripts/check-pr-boundaries.sh`、`pr-boundary-gate.yml` |
| [REQ-GOV-HYGIENE-001](#req-gov-hygiene-001) | `O7-REQ-2e3c8193-af1e-4844-aaac-1f1f884d97c2` | 已覆盖 | 已实现待验证 | `scripts/check-rust-hygiene.py`、`check-governance-hygiene-push-range.test.py` |
| [REQ-GOV-HYGIENE-002](#req-gov-hygiene-002) | `O7-REQ-f19458c6-3341-4270-821c-1d23eb7da44a` | 已覆盖 | 已实现待验证 | `scripts/check-governance-hygiene.py`、`check-governance-hygiene-whitespace.test.py` |
| [REQ-GOV-TRACE-001](../doc-governance/cross-layer-requirements-traceability.prd.md#req-gov-trace-001) | `O7-REQ-276983b3-3187-405e-8453-e2785f01c5e6` | 已覆盖 | 已实现待验证 | `scripts/requirement-trace.py`、`requirement-trace.test.py` |
| [REQ-GOV-TRACE-002](#req-gov-trace-002) | `O7-REQ-c1f4d7bb-38c4-44ee-8931-9744bf81d1ac` | 已覆盖 | 已实现待验证 | `scripts/check-governance-hygiene-three-tier-report.py` 及同名 `.test.py` |

## 5. 相邻权威与维护触发

- 通用协作流程、语言写作、最小完整改动与工作区清理语义仍由 [开发流程规范](source-of-truth.md) 唯一定义；切片阈值同步维护于 [切片分册](pr-slicing-and-circuit-breaker.md) 与 `scripts/governance/pr-boundary-limits.sh`。
- Issue 五类定义与 dot 交接状态机由 [Issue 五类与交接](issue-and-handoff.md) 定义；并行子任务拆分由 [项目拆解与并行开发](parallel-decomposition.md) 定义；包源与 ECS 自动发布安全边界由 [包源与归档安全](package-source-security.md) 定义。它们的自动化检查与系统设计验证映射统一收敛于配对的 [交付治理系统设计](delivery-governance-and-hygiene.design.md)。
