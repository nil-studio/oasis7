---
name: requesting-repo-owned-review
description: Use when arranging or responding to review for an oasis7 change.
---

# requesting-repo-owned-review

通用规则见[开发流程规范](../../../doc/engineering/workflow/source-of-truth.md)。

按复杂度和风险选择具备对应能力且未实施该部分的审阅者；强制独立评审范围按[§3 验证与评审](../../../doc/engineering/workflow/source-of-truth.md#3-验证与评审)执行，不要求固定角色组合或额外证明链（packet/epoch/ledger）。涉及[架构复杂度审查](../../../doc/engineering/workflow/source-of-truth.md#architecture-design-review)的变更先用 [reviewing-architecture-design](../reviewing-architecture-design/SKILL.md) 核对设计结论，既有等价独评直接复用。

## 审阅合同与实现

先读需求/设计与 diff，再跟到受影响调用方、状态变换与最终消费者，沿两条线核对（可由同一审阅者完成）：

1. **合同是否成立：** 沿“适用条款 → 触发输入/状态 → 实际消费者 → 正/负例”追最短路径，核对权限、身份、失败/恢复与真实业务效果（区分 accepted/committed、unknown/failed、produced/delivered），不把未实现目标当作当前行为。
2. **实现与范围是否可靠：** 核对复用、重复逻辑、错误传播、兼容与可维护性，并按[PR 评审检查项](../../../.github/instructions/pr-review.instructions.md)、[切片与熔断规范](../../../doc/engineering/workflow/pr-slicing-and-circuit-breaker.md)与[PR 实施 checklist](../../../doc/engineering/workflow/source-of-truth.md#planned-pr-checklist)核对实际范围、白名单/类型边界及清单状态。安全等效实现不因风格判错；合同本身有缺陷走[设计检查](../../../doc/engineering/workflow/source-of-truth.md#root-cause-design-check)。

缺陷结论须给出位置、触发路径、影响与依据（区分事实与待核查疑点）；回归建议说明判红行为，参考[独立预期值与恢复场景](../../../testing-manual.md#regression-oracle)。

## 处理反馈与复审

简化建议须指出具体冗余/可复用实现及保留行为的改法，行数与偏好不构成阻断。反馈先核对事实与归属（新发现按[范围变化的处置](../../../doc/engineering/workflow/source-of-truth.md#task-scope-change)处理）：阻断项修复或用事实说明不适用，非阻断建议说明理由后可不改。复审只关注实际变化与受影响部分；描述更新或同版本 CI 重跑不触发全量重审。

## Related methods

- [executing-project-tasks](../executing-project-tasks/SKILL.md)
- [verification-before-completion](../verification-before-completion/SKILL.md)
- [systematic-debugging](../systematic-debugging/SKILL.md)

## Known Failure Modes

局部失败只阻塞依赖动作，其他已授权工作继续。目标或外部影响扩大时确认新增部分；远程结果不明先查询，不重复创建或伪造完成。不以 Task、Project、模型观测或 receipt 代替真实结果。
