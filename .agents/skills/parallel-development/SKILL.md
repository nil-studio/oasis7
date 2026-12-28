---
name: parallel-development
description: Use when an authorized oasis7 project needs decomposition or has repeated integration blockers. Plan usable increments, split work where delivery benefits, coordinate independent development sessions, and validate integration. Keep simple or tightly coupled changes in the current session.
---

# parallel-development

规则由[任务拆分与并行开发](../../../doc/engineering/workflow/source-of-truth.md#parallel-task-development)与[切片与熔断规范](../../../doc/engineering/workflow/pr-slicing-and-circuit-breaker.md)拥有；本方法提供拆解步骤与可复用模板。

Trace refs: O7-REQ-f1388c2b-6f64-4ebd-886e-0b741bfe176c；承接任务拆分、并行派工及整体集成。

## 1. 核对现状，判断拆分

读父目标及验收、适用设计、当前源码、父子 Issue 与评论、实际会话和在途 PR，确认已有成果、有效认领、暂停与剩余义务；复用现任分工，不重复领取。按[项目拆解](../../../doc/engineering/workflow/source-of-truth.md#project-decomposition)组织可用模块增量、关键依赖与整体验收，只细化当前和近期批次；后续范围保留目标、前置和解除动作。简单修改直接交付。

## 2. 按交付结果建立依赖与切片

按[可验证的代码任务](../../../doc/engineering/workflow/source-of-truth.md#verifiable-code-task)、[关键交付路径](../../../doc/engineering/workflow/source-of-truth.md#delivery-feasibility)、[30 文件规模建议](../../../doc/engineering/workflow/source-of-truth.md#code-task-file-limit)与[预计 PR 边界](../../../doc/engineering/workflow/source-of-truth.md#planned-pr-scope)规划当前及近期批次；共享接口按[接口前置交付](../../../doc/engineering/workflow/source-of-truth.md#interface-prerequisite-delivery)由单一写入者收口并先做定向消费检查。

用以下问题走读拟派发子项（不把通用规则抄进每项正文）：

| 核对问题 | 判断方法 |
| --- | --- |
| 本次范围能否确定？ | 从正文/固定来源确定实际 profile、消费者及条件；未定项写明补齐动作及影响。 |
| 预计 `N` 与逐片边界是否明确？ | 盘点 `crates/*`、`L0..L3` 环、消费者与预计非锁行数/文件数；符合单片硬边界且无拆分收益写 `预计 1 PR`，需串行则列出 `PR 1/N .. PR N/N`；不留“实施时再评估”。 |
| 拆分是否有真实交付收益？ | 核对解除阻塞、独立容量、风险隔离或提前交付；触达同一 Cargo 闭包或共享 CI 控制路径且主要增加协调/重复构建成本时优先归并。 |
| 验收是否保留合同条件？ | 对照主责条款核对成功/拒绝/恢复预期；改变约定先修订主责设计。 |

当前及近期子项用下表（或等价结构）写明预计 `N` 与逐片边界：

| 计划切片 | `Slice-Type` | `Allowed-Crates` 及 `L0..L3` 环 | 预计非锁行数 / 文件数 | 交付物、消费者及验收入口 | 前置与输入版本 | `Active-Path-Impact` / `Non-Goals` |
| --- | --- | --- | --- | --- | --- | --- |
| `PR 1/N` | `Dark` / `Adapter` / `Cutover` / `Bugfix` / `Docs` / `Chore` | 如 `oasis7_runtime (L1)`；纯文档/脚本填 `none` | 如 `~450 LOC / 8 files` | 本片可独立验证的结果及承接验收 | 产物、提供方、固定版本或解除条件 | 零活跃路径改动或精确切流入口；本片不碰范围 |

### 纵向拆分示例

| 范围 | 组织方式 |
| --- | --- |
| 首个可用增量 | 贯通真实入口、业务处理与可观察结果，同步覆盖必需拒绝/恢复验证 |
| 内部步骤 | 共同服务该结果的 reader/预算/owner/回执在同一任务连续完成 |
| PR 批次 | 无拆分收益预计 `PR 1/1`；需串行时按实际阶段排（如 `1/2 Adapter` → `2/2 Cutover`），不凑空切片 |
| 后续增量 | 扩展其余消费者与条件，父项保留全部剩余验收与关键前置 |

## 3. 维护父子 Issue 索引与 PR 实施 checklist

按[子任务关联规则](../../../doc/engineering/workflow/source-of-truth.md#code-task-sub-issues)通过 `#<issue>` 互链、checklist 或按需使用 GitHub 原生 parent/sub-issue 关联父子任务（原生 sub-issue 可选）。父 Issue 放以下简表索引，不复制子项全文、不新建外部台账：

```text
父目标及未完成验收：
已验证模块增量 / 待集成或待验收成果 / 关键阻断：
当前批次 / 后续范围及前置 / 下一步解除动作：
整体集成负责人 / 最终验收入口：
共享文件及其写入负责人：
本轮执行容量与限制：
```

| 子 Issue 及对应结果 / 验收 | 前置及当前阻塞 | 负责人 / 实际会话 | 当前计划的预计 PR 数量与切片 / 实际 PR / 下一步 |
| --- | --- | --- | --- |
| 子 Issue 与可观察结果 | 输入来源及未满足条件 | 实际执行关联 / 待派发 | 计划 `N` 与切片链、在途/已合入 PR、已交付范围与剩余承接 |

承接当前/近期执行范围的子 Issue 正文按[PR 实施清单](../../../doc/engineering/workflow/source-of-truth.md#planned-pr-checklist)维护一份 checklist（仅实际合入且本片验收通过后勾选 `[x]`；格式示例，`#<实际编号>` 替换为真实 PR，不为填清单预建 Draft）：

```markdown
- [ ] PR 1/2 — 适配真实消费者并验证成功/拒绝行为；范围与验收见切片表第 1 项；PR：#<实际编号>（评审中）。
- [ ] PR 2/2 — 切换已验证入口并完成兼容/恢复验收；范围与验收见切片表第 2 项；前置：第 1 项；PR：待创建。
```

仅要求拆分时按[仅拆分时的交付](../../../doc/engineering/workflow/source-of-truth.md#task-decomposition-delivery)在此交付安排。

## 4. 划清写入与运行资源

将共享协议、`Cargo.toml`、`Cargo.lock`、`lib.rs`/`mod.rs`、生成产物和全局索引指定单一写入者。核对真实目录、分支和起始提交，工作区按[日常开发](../../../doc/engineering/workflow/source-of-truth.md#2-日常开发)检查 `git worktree list --porcelain` 并沿用 `scripts/new-task-worktree.sh`。共享工作区仅分派写入/运行输出不重叠的任务，不做全仓格式化或提交他人文件。

## 5. 在独立会话中推进就绪任务

宿主确认接管后台等待后，才可复用执行槽推进已授权独立工作。否则静默阻塞或交接 PR、预期 HEAD 与下一步。恢复先核实版本，依赖切片等前序实际合入。

按[独立开发会话](../../../doc/engineering/workflow/source-of-truth.md#independent-development-sessions)与[验收准备](../../../doc/engineering/workflow/source-of-truth.md#code-task-acceptance-readiness)派发就绪子项（采用代码队列时按[领取与状态维护](../../../doc/engineering/workflow/source-of-truth.md#coding-agent-task-claim)更新标签）。每个子 Issue 原则上只保持一个在途开放 PR；适用锁边界的切片仅为当前 `k/N` 建零改动契约 Draft，其余切片本地堆叠准备。

- **交接最小集：** 引用子 Issue、设计版本与 PR，仅补充本轮目标、工作区、允许写入范围、共享文件负责人及预算，不重复抄写已有合同。并行独立会话与受控 subagent 同样严禁运行 `> 2 min`（`120s`）的本地测试脚本和构建（未经用户明确授权严禁设置 `OASIS7_ALLOW_HEAVY_LOCAL=1`），CI 等待强制统一单次调用 `python3 scripts/governance/wait-pr-ci.py --pr NUMBER --head-sha SHA --json`（严禁使用 `gh run watch` 与 `gh pr checks --watch`）。
- **范围变更与容量调度：** 计划不再成立时先更新受影响计划与剩余承接（不扩大已锁定 `Allowed-Crates`），触发[熔断条件](../../../doc/engineering/workflow/pr-slicing-and-circuit-breaker.md#4-自动熔断阈值与只读拆骨止损协议salvage-protocol)转只读拆骨。高扇出热点或 CI 排队拥堵时优先收尾关键路径与归并批次，暂停新开非关键细碎 PR。

## 6. 回收、整合与验收

1. **按 diff 核对范围：** 对照有效计划与 `PR k/N` 核对 `Slice-Type`、`Allowed-Crates`、消费者与共享文件；越界按[范围变化](../../../doc/engineering/workflow/source-of-truth.md#task-scope-change)纠偏，不以事后改计划掩盖越界。
2. **回写进度与剩余承接：** 按[前置事实与剩余承接](../../../doc/engineering/workflow/source-of-truth.md#decomposition-evidence-and-remainder)和[PR 实施清单](../../../doc/engineering/workflow/source-of-truth.md#planned-pr-checklist)更新已交付范围与未完验收去向，父项同步摘要。
3. **分层验证与集成：** 执行者做局部验证，集成者验证真实组合并保留父目标最终验收。按[验证与评审](../../../doc/engineering/workflow/source-of-truth.md#3-验证与评审)、[测试分工](../../../doc/engineering/workflow/source-of-truth.md#issue-lifecycle)与[交付与状态](../../../doc/engineering/workflow/source-of-truth.md#5-交付状态与清理)推进合入、转测或结项；PR 用 `Refs` 关联子 Issue（阶段交付同挂父项），义务完成后按授权关闭。

## 7. 中断后恢复

从父项索引与子 Issue 核对会话、分支、已整合结果和固定输入版本；确认旧执行停写并保全成果后再换人。旧 PR 已关闭/冻结时读取替代关系与当前承接，不按历史完整范围继续派工。父项暂停传递至受影响子项，局部阻塞保留其他就绪工作。
