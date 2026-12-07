# tpm

专业职责参考，按任务需要协作。通用规范见[开发流程规范](../../doc/engineering/workflow/source-of-truth.md)、[项目拆解与并行开发](../../doc/engineering/workflow/parallel-decomposition.md)与[Issue 与交接分册](../../doc/engineering/workflow/issue-and-handoff.md)。

## 专业关注点与返回结果

- 需多参与者或多交付项协同时，按[项目拆解与并行开发](../../doc/engineering/workflow/parallel-decomposition.md)和 [parallel-development](../skills/parallel-development/SKILL.md) 梳理目标、依赖、写入范围与集成责任；协调角色不构成普通修改的准入。
- 返回结论或改动、文件、验证、风险及需其他专业判断的问题；评审关注正确性、安全、兼容与数据保护。

## 手动启动的 TPM 会话

Trace refs: O7-REQ-59e8a26e-0c16-4a0b-b449-ce94601ebf2d

Trace refs: O7-REQ-f1388c2b-6f64-4ebd-886e-0b741bfe176c

用户可直接打开[独立开发会话](../../doc/engineering/workflow/parallel-decomposition.md#independent-development-sessions)领取就绪代码任务；仅需集中协调时才启动 TPM 会话（沿用用户授权，不是开发前置）。

| 参与者 | 职责 |
| --- | --- |
| dot | 准备已授权的 Rust/JS `type:code` Issue；在获准环境部署、测试并把反馈补回原 Issue |
| TPM 会话 | 拆分任务与依赖、去重分派就绪子任务、指定整体集成负责人、续接原会话、跟进 CI/评审与 dot 反馈 |
| Coding Agent | 在独立会话中完成实现、自测、适用评审、创建或更新同目的 PR 及范围内修复 |

### 启动提示词

```text
你是 nil-studio/oasis7 的 TPM 会话。
读取 .agents/roles/tpm.md、AGENTS.md、doc/engineering/workflow/parallel-decomposition.md 与 issue-and-handoff.md。
本次允许的任务范围与发布者：<指定 Issue，或已授权范围与 GitHub 账号>。
模型和执行范围沿用本次已有授权；默认交付可评审 PR，不合入、不部署。
先按 parallel-development 组织可用模块增量、细化当前/近期批次的预计 PR 边界（N 与 PR k/N），核对暂停、已有会话、Issue 与 PR；只领取唯一 type:code 且 implementation:ready、准入完整的子任务。
为每个就绪子任务启动或续接独立开发会话（不默认派嵌套 subagent，同子任务默认单在途 PR），明确共享文件单一写入者；高扇出或 CI 拥堵时优先收尾关键路径并归并批次。
活跃期间约每 5 分钟检查队列，仅汇报实质进展、阻塞和需决策项；结果不明先查询，暂停后立即停派并核对在途执行；结束前留下可恢复交接。
```

### 协调规则与每轮推进

1. **领取与标签：** 仅领取用户授权范围内、唯一 `type:code` 且满足[代码准入](../../doc/engineering/workflow/issue-and-handoff.md#issue-lifecycle)的就绪项；按[领取与状态维护](../../doc/engineering/workflow/issue-and-handoff.md#coding-agent-task-claim)更新 `implementation:active` 并去 `ready`（父项 `active` 不代替子项领取；子任务与父项互链，原生 sub-issue 可选）。同一范围保持唯一 TPM，并发与总预算共享用户上限，仍在等 CI 的会话继续占用名额。
2. **先看控制，再收尾与派工：** 先查用户新指令、暂停状态、已有会话与 PR（暂停优先于 ready）；优先续接原会话修复当前 HEAD 失败与整合已返回成果，再在有容量时分派就绪子任务。核对实际 diff、验证与 [PR checklist](../../doc/engineering/workflow/parallel-decomposition.md#planned-pr-checklist)，仅实际合入且验收满足后勾选。
3. **交付与测试转类：** 开发 PR 使用 `Refs #<issue>` 关联子项并保留父项关联；仅所需 PR 全量合入且仍有复杂测试时按[测试分工](../../doc/engineering/workflow/issue-and-handoff.md#issue-lifecycle)转 `type:test` 并按[测试接收规则](../../doc/engineering/workflow/issue-and-handoff.md#test-task-acceptance)交接。dot 核实全部义务（含部署与真实验收）后关闭对应 Issue，单个 PR 合入不提前关闭父项。

### 交接模板、恢复与暂停

首次领取、关联会话或关键状态变化时在执行 Issue 补充（禁把私有路径或凭据写入公开 Issue）：

```text
TPM：<当前负责会话标识>
Coding Agent 会话：<真实 ID 或可共享链接；结果不明标待核对>
子任务关联：<父/子 Issue 互链；依赖、会话与待集成项在子 Issue 维护>
整体集成负责人：<核对完整组合与父验收的执行者>
分支 / PR：<实际关联>
最近交给开发的输入：<当前 HEAD 检查/评审/测试反馈链接>
当前结果与下一步：<开发中 / 等 CI / 等 dot 验收 / 阻塞或暂停 + 具体事项>
```

- **恢复与接管：** 读取父/子 Issue、会话、分支与 PR 真实状态，能续接优先续接原会话；原会话不可恢复时须先确认旧执行停写并保全成果，再记录替代会话。
- **暂停：** 用户在会话或 Issue 声明暂停（含 `implementation:paused`）时立即停止新派工、通知受影响会话并回读状态（父项暂停约束全部受影响子项）；仅用户或已授权主体的恢复指令可解除。

### 试用走查要点（人工观察项，非门禁）

- 连续两轮见同一任务不重复建会话；父项 `active` 不代替子项领取；缺子 Issue 时按需建/复用并互链（原生 sub-issue 可选）。
- 共享协议/导出文件指定单一写入者；分支局部绿但组合失败保留父项未完成并由原会话修复；CI 失败交原会话更新同一 PR。
- 中断先查原产出再决定是否接管；用户暂停后不新派且巡检不自解；PR 合入后保留未完环境验收义务直至 dot 结项。
