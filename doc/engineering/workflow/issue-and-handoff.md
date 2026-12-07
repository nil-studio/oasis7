# Issue 五类、测试接收与 dot/Coding Agent 交接

本分册由[开发流程规范](source-of-truth.md)挂接，仅在建单、Triage、类型转换、合入后复杂测试交接或使用 dot/TPM 代码队列时按需阅读。通用规则仍以 `source-of-truth.md` 为准。

<a id="issue-lifecycle"></a>
## 1. Issue 五类与转换

Trace ID: O7-REQ-1a003dc5-18f2-4cd3-adbb-d1b95316086e

新建或转换的 Issue 只允许以下五类，每项恰有一个 `type:*` 标签（表主交付物，非执行状态），分类须与正文一致：

| 类型 / 唯一标签 | 准入与必要内容 | 完成或转换依据 |
| --- | --- | --- |
| 缺陷 / `type:defect` | 待 Triage 实际问题：预期/实际、影响、版本/环境、复现或观察证据、已知与未知 | 查重并经设计/实现判断后转文档/代码/测试/决策；证据不足保留缺陷并写补证条件 |
| 文档 / `type:document` | 明确文档缺口、主责文件、范围与核验方式 | 文档交付完成；仍需实现且满足代码准入时转代码，否则按义务结项 |
| 代码 / `type:code` | 新功能须引适用要求与完善系统设计（产品不适用按[适用关系](../doc-governance/system-design-writing-standard.design.md#22-适用关系与显式-na)显式说明）；明确 bug 可引既有约定、偏差与复现证据直接修复 | 开发完成实现与本项测试、所需 PR 合入后按剩余复杂测试转类或结项；设计缺口按主规范 §2.2 处理 |
| 测试 / `type:test` | 独立测试需求或开发 PR 合入后剩余复杂测试：对象、版本/环境、范围、方法、预期、权限与退出条件 | 交付实际覆盖、结果、未测范围与缺陷承接并按退出条件结项（CI 不代签真实体验） |
| 决策 / `type:decision` | 需 owner 决定的问题：选项、取舍、推荐、影响及等待期间可继续工作 | 记录有权决定者真实结论及来源，需落设计转文档（不得猜测或把沉默当批准） |

五份表单位于 `.github/ISSUE_TEMPLATE/`，API/Agent 建单须提供等价字段（设计或 bug 证据不能写“待补”）。复杂代码父项实施前须拆出[可验证的代码任务](parallel-decomposition.md#verifiable-code-task)。

- **转换沿用原 Issue ID：** 更新唯一标签与当前目标，保留历史与未完义务，发一条实质 comment 记录旧→新类型、依据、已完成与剩余验收及下一责任人；先回读状态、认领与暂停，标签与正文一致前不得领取。非代码不保留可消费的 `implementation:ready`，转代码也不自动 ready；已关闭项复发新建关联缺陷，不擅自重开。
- **开发测试 vs 合入后复杂测试：** 开发者随 PR 完成适用单测及无外部依赖集成测试（可由 PR CI 执行）。仅当约定实现、开发测试、评审完成且所需 PR **全量合入**，仍余需正式部署、真实外部系统、专门资源或持续观测的复杂测试时，才沿用原 ID 转 `type:test`（保留合入 PR/提交、开发测试证据与剩余条件并移除 `implementation:ready`）；无剩余复杂测试直接按授权关闭。
- **入口与存量：** 网页表单不拦截 API 建单；创建者写后回读，Triage 与领取者接手前核对唯一类型、正文与依赖。`code-development` 仅作旧搜索兼容，不代替 `type:code`；存量补类先只读盘点，不按标题猜类、不重开已关闭项。

<a id="test-task-acceptance"></a>
### 测试任务的接收与完成

每项测试明确一名当前负责人，操作见[测试 Issue 接收与验收](../../../testing-manual.md#test-issue-acceptance)：

- **接收与认领：** 核实原目标、未完义务、候选版本/环境、已有认领与暂停（代码转入须确认 PR 已合入且开发测试完成），确认可执行后留下并回读测试认领；被写为下一责任人不等于已接收，`implementation:active` 不代表测试已领，测试不入代码 ready 队列。换人前确认旧执行已停并交接剩余覆盖。
- **验证与反馈：** 只执行尚缺或受影响的验证；候选/环境变化保留旧结论身份并复测受影响项。代码转入发现同源实现缺陷时转回 `type:code` 续接原开发修复合入后再复测；独立测试发现的问题补回同源开放实现项或另建关联缺陷，测试项保留剩余覆盖。
- **结论与关闭：** 记录版本、环境、覆盖、结果、未测范围与缺陷承接。代码转入须满足全部原义务后关闭；独立测试按原退出条件结项。有效证据已全覆盖且具权限时，当前负责人可同轮合并记录接收、结论并关闭（必要独立验证不可替代）。

<a id="coding-agent-issue-handoff"></a>
## 2. 可选的 dot 与 Coding Agent Issue 交接

Trace ID: O7-REQ-59e8a26e-0c16-4a0b-b449-ce94601ebf2d

用户采用此方式时，dot 将已授权开发目标、范围、来源、验收、依赖与交付终点写入 Issue，交由独立 Coding Agent 会话直接领取或经 [TPM 会话](../../../.agents/roles/tpm.md#手动启动的-tpm-会话)去重派发（dot 不直接启动开发执行，后续修复优先续接原会话）。

仅唯一 `type:code`、正文完整、依赖/授权具备且按[预计 PR 边界](parallel-decomposition.md#planned-pr-scope)补齐本轮切片计划的 Issue 可入 ready；复杂父项通过[子 Issue](parallel-decomposition.md#code-task-sub-issues)定位就绪子项，父项 ready/active 不代替子项准入与领取。状态标签（不授予权限）：

| 标签 | 协作含义 |
| --- | --- |
| `implementation:ready` | 实现条件具备，尚未确认领取 |
| `implementation:active` | 已被接手；实时进展以会话和 PR 为准 |
| `implementation:blocked` | 存在明确依赖或障碍，记录原因及解除条件 |
| `implementation:paused` | 暂停派工与执行；须有权恢复指令方可继续 |

<a id="coding-agent-task-claim"></a>
**领取与状态维护：** 实际领取者按[日常开发](source-of-truth.md#2-日常开发)核实认领与暂停、确认开工记录后，加 `implementation:active`、去 `implementation:ready` 并回读确认（保留其他标签）。写入失败或权限不足先回读并在认领记录注明待同步，不因标签未同步重复领取。`blocked`/`paused` 可与 `active` 并存；有效暂停阻止后续执行，不得靠巡检自行解除。PR 用 `Refs #<issue>` 关联；dot 核实整体义务（含部署与真实验收）后关闭 Issue。
