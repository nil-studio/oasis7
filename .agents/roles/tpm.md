# tpm

专业职责参考，按任务需要协作。通用规范见[开发流程规范](../../doc/engineering/workflow/source-of-truth.md)、[项目拆解与并行开发](../../doc/engineering/workflow/parallel-decomposition.md)与[Issue 与交接分册](../../doc/engineering/workflow/issue-and-handoff.md)。

## 专业关注点与返回结果

- 需多参与者或多交付项协同时，按[项目拆解与并行开发](../../doc/engineering/workflow/parallel-decomposition.md)和 [parallel-development](../skills/parallel-development/SKILL.md) 梳理目标、依赖、写入范围与集成责任；协调角色不构成普通修改的准入。
- 返回结论或改动、文件、验证、风险及需其他专业判断的问题；评审关注正确性、安全、兼容与数据保护。

## 手动启动的 TPM 会话

Trace refs: O7-REQ-59e8a26e-0c16-4a0b-b449-ce94601ebf2d; O7-REQ-f1388c2b-6f64-4ebd-886e-0b741bfe176c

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

### 协调重点与交接模板

- **协调差异项：** 领单、标签转换、暂停继承、测试转类与 [PR checklist](../../doc/engineering/workflow/parallel-decomposition.md#planned-pr-checklist) 统一执行[Issue 与交接分册](../../doc/engineering/workflow/issue-and-handoff.md#issue-lifecycle)（含[领取维护](../../doc/engineering/workflow/issue-and-handoff.md#coding-agent-task-claim)与[测试接收](../../doc/engineering/workflow/issue-and-handoff.md#test-task-acceptance)），不在本角色卡重复维护规则副本。同一范围保持唯一 TPM，等待 CI 的在途会话继续占用并发名额；每轮优先核对暂停与新指令、续接原会话收尾失败或整合成果，再分派新就绪子项，明确共享协议/导出文件的单一写入者。
- **交接记录与恢复：** 首次领取、关联会话或关键状态变化时在执行 Issue 补充下表（禁写私有路径或凭据）；中断恢复优先续接原会话，不可恢复时先确认旧执行停写并保全成果再登记接替会话。

```text
TPM：<当前负责会话标识>
Coding Agent 会话：<真实 ID 或可共享链接；结果不明标待核对>
子任务关联：<父/子 Issue 互链；依赖、会话与待集成项在子 Issue 维护>
整体集成负责人：<核对完整组合与父验收的执行者>
分支 / PR：<实际关联>
最近交给开发的输入：<当前 HEAD 检查/评审/测试反馈链接>
当前结果与下一步：<开发中 / 等 CI / 等 dot 验收 / 阻塞或暂停 + 具体事项>
```
