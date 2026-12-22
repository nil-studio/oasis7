---
applyTo: "**"
---

## PR review

- 先理解业务背景与改动动机，再核对正确性、边界与影响面。
- 涉及新核心抽象、协议、跨层迁移或重复适配时，按[架构复杂度审查](../../doc/engineering/workflow/source-of-truth.md#architecture-design-review)核对已有设计评审与演进场景；普通小 PR 不强制加审。
- 按[PR 描述要求](../../doc/engineering/workflow/source-of-truth.md#pr-description)核对非自动依赖机器人 PR 的英文标题是否携带与正文 `Slice-Type` 一致的 `[Slice: <Slice-Type>]` 标签，以及正文能否独立说明问题、实际变化、验证覆盖和剩余项并与当前 diff 和证据一致；缺项、状态过期或混杂历史过程时指出修正（等价清楚结构即可）。
- 涉及代码时，对照[小而完整的 PR](../../doc/engineering/workflow/source-of-truth.md#small-complete-pr)、[预计 PR 边界](../../doc/engineering/workflow/source-of-truth.md#planned-pr-scope)、[切片与熔断规范](../../doc/engineering/workflow/pr-slicing-and-circuit-breaker.md)与[30 文件规模建议](../../doc/engineering/workflow/source-of-truth.md#code-task-file-limit)核对实际范围、白名单/环/行数/活跃路径红线及 `Planned-Slice` 计划归属（禁止将新业务/宿主实现或跨层切流伪装为 `Chore`；30 文件与预计 `N` 不作机械数量门禁）。
- 有切片计划时，按[PR 实施 checklist](../../doc/engineering/workflow/source-of-truth.md#planned-pr-checklist)核对对应条目：未合入或本片验收未满足不得勾选，局部交付/关闭不计完整交付。
- 新增/修改文字及评审意见本身遵循[语言与写作要求](../../doc/engineering/workflow/source-of-truth.md#language-and-writing)。
