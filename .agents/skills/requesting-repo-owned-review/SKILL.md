---
name: requesting-repo-owned-review
description: Use when arranging or responding to review for an oasis7 change.
---

# requesting-repo-owned-review

通用规则见 [开发流程规范](../../../doc/engineering/workflow/source-of-truth.md)。

按复杂度和风险选择审阅对象，需要独立评审时可另开评审会话或交给其他合适的审阅者，不要求固定角色组合。强制独立评审范围按[验证与评审](../../../doc/engineering/workflow/source-of-truth.md#3-验证与评审)执行，评审者须具备对应能力且未实施该部分；其他变更按实际风险选择，不因普通兼容调整一律增加独立评审。

提供具体问题、版本、diff、验证和风险。记录版本、结论、阻断发现及处置即可，不要求 packet、epoch、派工回执或 ledger 等额外评审证明链；按需交接上下文不构成新的准入或完成条件。

涉及[架构方案定稿前与实施中的复杂度审查](../../../doc/engineering/workflow/source-of-truth.md#architecture-design-review)的变更，先用 [reviewing-architecture-design](../reviewing-architecture-design/SKILL.md) 核对实际设计与已有独立结论；结构性风险不能由局部 diff/CI 通过替代。既有等价独评直接复用，普通 PR 不增加评审轮次。

## 审阅合同与实现

先读当前需求/设计和 diff，再跟到受影响的调用方、状态变换与最终消费者，不只审改动行。按两条线检查，可由同一审阅者完成，不增加固定角色或轮次：

1. 合同是否成立：沿“适用条款 → 触发输入/状态 → 实际消费者 → 正/负例”追一条最短路径。核对权限、身份、失败/恢复及真正的业务效果；分清 accepted/committed、unknown/failed、produced/delivered。先核对该条款是当前支持范围还是未实现目标，不把目标说明当作已上线行为。
2. 实现是否可靠：检查仓库规范、已有能力复用、重复状态/逻辑、错误传播、兼容与可维护性；结合[PR 评审检查项](../../../.github/instructions/pr-review.instructions.md)、[小而完整的 PR](../../../doc/engineering/workflow/source-of-truth.md#small-complete-pr)、[预计 PR 边界](../../../doc/engineering/workflow/source-of-truth.md#planned-pr-scope)、[切片与熔断规范](../../../doc/engineering/workflow/pr-slicing-and-circuit-breaker.md)和[代码任务规模建议](../../../doc/engineering/workflow/source-of-truth.md#code-task-file-limit)核对实际范围。适用逐片计划的 PR，应将 `Slice-Type`、`Allowed-Crates`、`Planned-Slice: k/N` 与当前有效计划的交付物、依赖和验收对齐；`Planned-Slice` 仅作人工关联，未建单的独立简单 PR 可填 `N/A`。无说明的拆分、跨片打包、越出锁定白名单或将新业务/宿主实现及跨层切流伪装为 Chore，按实际违反的合同指出；合理调整须保留原因和剩余验收承接，更新计划不自动扩大当前白名单，不按 30 文件建议或固定 PR 数量机械阻断。安全等效实现不因写法不同而判错；风格意见不能掩盖合同偏差。合同本身有缺陷时走既有[设计检查](../../../doc/engineering/workflow/source-of-truth.md#root-cause-design-check)，不在评审中偷偷新增产品要求。

对已拆定范围，核对关联 Issue 的[PR 实施清单](../../../doc/engineering/workflow/source-of-truth.md#planned-pr-checklist)能定位本次结果、计划边界和实际 PR；评审中或尚未合入的项不得提前勾选。已勾选项须有实际合入及本片验收依据，局部合入还须按实际范围保留未完验收接续项或后继任务。未合入关闭、替代或取消不算交付；有效剩余范围继续跟踪，经有效决定取消的范围转历史说明。计划调整保留已完成历史与剩余验收去向，父项组合及环境义务不被清单替代。不要求尚未启动批次预建 PR，也不以清单取代原生子 Issue。

缺陷结论给出具体位置、可核对的触发条件或可达路径、影响和依据，区分事实与假设。可由代码确认的风险可直接报告，无需以事故或运行复现为前提；疑点写明待核查条件，不把证据不足的疑点写成确定缺陷。回归建议说明什么行为会判红，可对照[独立预期值与恢复场景](../../../testing-manual.md#regression-oracle)，不要求另填追踪表。

## 处理反馈与复审

简化建议应指出具体冗余、重复维护点或可复用实现，并给出保留所需行为与边界的改法。代码行数、实现数量和个人偏好本身不构成阻断依据。

反馈先核对事实、影响及与本次结果的关系；新发现按[范围变化的处置](../../../doc/engineering/workflow/source-of-truth.md#task-scope-change)判断归属。不影响明确验收、且未揭示实际风险的纯简化建议按非阻断处理；未完成本次明确的简化目标，或涉及正确性、安全和数据丢失等问题，仍按验收要求及通用规范处理。修复阻断项，或以可复核事实说明不适用；非阻断建议可说明理由后不改。已有取舍记录不自动免于当前约束和风险的核对。

复审关注实际变化和受影响部分；描述更新或同版本 CI 重跑不触发全量重审。CI 和评审可并行，合入前汇总实际结果。

## Related methods

- [executing-project-tasks](../executing-project-tasks/SKILL.md)
- [verification-before-completion](../verification-before-completion/SKILL.md)
- [systematic-debugging](../systematic-debugging/SKILL.md)

## Known Failure Modes

局部失败只阻塞依赖动作，其他已授权工作继续。目标或外部影响扩大时确认新增部分；远程结果不明先查询，不重复创建或伪造完成。不以 Task、Project、模型观测或 receipt 代替真实结果。
