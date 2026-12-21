---
name: verification-before-completion
description: Use when reporting oasis7 verification or completion.
---

# verification-before-completion

通用规则见[开发流程规范](../../../doc/engineering/workflow/source-of-truth.md)与 `testing-manual.md`。

1. **按风险选测并核对真实输出：** 本地先跑轻量检查，重型 Rust 构建由 PR CI 承接（见[本地 Rust 验证分工](../../../doc/engineering/workflow/source-of-truth.md#local-rust-validation)）。直接检查退出码与输出，记录命令、受测版本、结果与未覆盖项；失败、取消、缺失、未知或应执行却 skipped 均不算通过。当前 source HEAD 的必需 CI 绿色不因无关 `main` 前进而自动失效；旧版本结果不代表新 HEAD 或新合并组合。
2. **根因与交付终点对齐：** 缺陷修复按[设计检查与修复](../../../doc/engineering/workflow/source-of-truth.md#root-cause-design-check)核对设计结论。按实际终点报告状态：交付 PR 时注明是否已合入；报“可合入”前核对必需 CI、适用评审与阻断项；报“已合入代码交付”前确认 PR 已 merged 并核对提交；剩余部署/多 PR 义务如实列出。

## 按消费者给出验证结论

静默等待退出 0 仍须复核版本、门禁和评审。1 仅将日志片段作为诊断数据，2 核对新 HEAD，3 按 `status` 处置 Draft/运行中断/已合入或关闭/合并冲突/新增 Hold 或新增评论评审反馈，4 查权限与注册，124 查未完成项。

先按[独立预期值](../../../testing-manual.md#regression-oracle)核对断言能否检出原问题，再按实际涉及的层级报告证据（不笼统合称“全通过”）：

| 实际证据 | 可以说明 | 不能代替 |
| --- | --- | --- |
| fixture / component / mock 通过 | 固定输入与受测接缝的行为 | 真实接线、持久化、授权或 Runtime |
| 真实界面截图与可见状态 | 指定版本/状态/视口的呈现 | 键盘、屏幕阅读器、native 控件或业务结果 |
| transport ACK / 受理状态 | 对应层收到或接受请求 | canonical committed result 或业务成功 |
| 原请求权威回执 | 身份与合同校验后的原操作结果 | 下游生产/交付/玩家成果（除非一并核对） |
| 恢复回读 | 当前读权限下历史/结果可恢复 | 恢复后可写或正向推进（见[正向继续合同](../../../testing-manual.md#request-recovery-regression)） |

## Related methods

- [executing-project-tasks](../executing-project-tasks/SKILL.md)
- [requesting-repo-owned-review](../requesting-repo-owned-review/SKILL.md)
- [systematic-debugging](../systematic-debugging/SKILL.md)

## Known Failure Modes

局部失败只阻塞依赖动作，其他已授权工作继续。目标或外部影响扩大时确认新增部分；远程结果不明先查询，不重复创建或伪造完成。不以 Task、Project、模型观测或 receipt 代替真实结果。
