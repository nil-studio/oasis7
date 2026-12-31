# 开发 Agent 自测操作手册：独立试玩与修复闭环

- Owner role：qa_engineer；固定设计基线：`nil-studio/oasis7@e524debf4584e5e6f2ae5baf9d877e78c9d7bf7d`。
- 合同：[自主试玩系统设计](../governance/agent-runtime-self-playtest.design.md)；策略：[testing PRD](../prd.md)、[总测试手册](../../../testing-manual.md)。
- 本手册是开发自测的唯一操作入口；配套格式：[试玩任务模板](../templates/agent-runtime-playtester-task.template.md)、[报告模板](../templates/agent-runtime-playtest-report.template.md)。试玩 subagent 仍使用实际交付的正式游戏 Skill。

这是实施后执行的手册，不是一次已运行记录。当前 PR 不增加 CLI runner、启动游戏或执行付费模型；缺失玩家 Skill、API、隔离环境、真实子任务/GUI 能力或授权时，应保存 blocked 及原因，不伪造测试结果。

## 规范触发与完成边界

是否必须执行、哪些缺口阻断本次功能交付，统一按[开发流程规范 §3.1](../../engineering/workflow/source-of-truth.md#agent-gameplay-selftest)判断。命中范围后由负责人主动按本手册操作，无需用户再次点名；本手册负责步骤与场景，不另设流程准入或合入规则。先做普通回归和预检，再完成所选真实试玩；缺依赖/工具/预算时报告实际未完成范围，不能用降级脚本或主 Agent 自测代签独立试玩。

## 职责、阅读范围与执行前确认

开发主 Agent 先读仓库 `AGENTS.md`、[开发流程规范](../../engineering/workflow/source-of-truth.md)、总测试手册和本手册，再结合当前任务、diff、候选及已有授权选择测试。不重复询问已明确的信息；本手册不另设审批或所有 PR 必跑的模型门禁，适用验证义务以规范为准；只读规划和预检可以先做，实际模型、服务及测试世界操作仍须处于既有环境、账户、资源和预算授权内。

| 使用者 | 阅读与职责 | 不应获得的内容或权限 |
| --- | --- | --- |
| 开发主 Agent / setup | 本手册和系统设计；固定候选、准备环境、派工、核验、修复与清理 | 不能用内部解法帮助黑盒试玩过关后仍称无提示通过 |
| 试玩 subagent | 本候选正式游戏 Skill、公开帮助、已填写的最小试玩任务及报告字段 | 不传整份开发手册、父对话、源码/diff、隐藏判据、owner/model secrets；不批准自己或递归派工 |
| owner/observer（按需） | 独立的有界观察/协作任务、测试账号及适用 Web/native 操作说明 | 不与 executor 共用 owner 凭据，不用 action API 代替图形界面操作 |

默认一名试玩者；UI/协作需要时至多增加一名独立 owner/observer。全部 subagent、受测 Runtime、视觉评估和重试共享总许可；最多两轮修复后试玩，同类阻断反复出现、预算/deadline 到限或权限/操作结果未知时停止新增调用并收口。不得自动充值、提高预算或无限重跑。

`attached_codex_subagent` 仅在候选已验证该 profile 时由子会话自身担任游戏执行方，不再无条件套一层付费 Codex。测试 `supervised_runtime` 时实际启动获准的 OpenClaw/Codex worker/profile，试玩子任务作为玩家/观察者且不接管 executor；不能用 Codex 模仿 OpenClaw。一个游戏 Agent 只有一个当前执行方。

## 最小使用方式

命中规范时开发主 Agent 应主动执行；需要明确派工意图时，可在当前 Coding Agent 开发会话中给出以下提示（不是触发本流程的额外前置）：

```text
按 doc/testing/manual/agent-runtime-self-playtest.manual.md，
为当前修改做一轮有界自测。
先跑适用的普通回归；使用已批准的私有测试环境和本轮预算。
创建一个独立试玩 subagent，让它读取本候选真正交付的玩家 Skill，
自行启动/接入、规划和玩游戏，不读实现代码或使用调试世界写入。
保留真实操作/回执、失败步骤及未覆盖范围；必要时增加独立 Web/native 观察任务。
汇总反馈，复现确认的问题、补普通回归、修复，并在剩余预算内用新候选复测。
缺依赖、额度或必要工具时停在该边界，不能换旧 Bridge 或另一个模型冒充通过。
```

此提示是派工意图，不意味着任意 Coding Agent 客户端都具备相同 subagent/GUI 接口；主 Agent 先核对当前工具。显式派工不自动允许新增付费服务或使用用户日常世界。

## 执行顺序

1. **范围**：读 diff 和相关 AC，固定 targeted 或 ac_ext_010_full 声明及必需 obligation，选用下面的最小场景；沿用当前开发任务/PR 的授权，不创建通用流程登记。仅在已证明支持时选择 `attached_codex_subagent`（Codex 专项 profile）或 `supervised_runtime`，记录真正受测 Runtime；其他客户端没有等价受支持 profile 时保留 blocked/降级，避免双重启动模型或跨客户端代签。
2. **便宜前置**：按现有 `testing-manual.md` 执行受影响包的单元/合同测试；不跳过普通 CI，也不为了文档变更跑模型。候选准备可用当前仓库真实的 bundle/playtest 入口，必须先读其说明和实现，确认可指向本轮私有 fixture。不发明通用 spawn 命令或未实现的 autonomous runner 参数。
3. **固定候选和许可**：按[来源到场景核对](#source-scene-check)保存精确条款来源、source/base/实际 tested-tree、未提交 patch hash（有则必记）、build/Skill hash、API/driver 版本、世界信任/branch/root/revision/初始条件、执行模式、test tier、evidence level、总预算和 deadline；报告不能只写 main/latest。测试期间源码或 build 改变则结束当前尝试并新建 attempt。
4. **预检与环境**：确认玩家 Skill 是被测版本交付的同一份；旧 `site/skills/oasis7.md` 不自动替代新路径。验证真实 API/权限、world identity、独占进程/端口/存储、适用执行器能力和最小合法身份/准入前置；既有委托场景验证有效 executor，AC-EXT-018 冷入场则不得预先创建 Agent/task/goal/执行 grant，executor 的合法绑定必须由待测流程完成。测试目录不是生产目录的 symlink。所有模型、GUI 与下游工具均已获准。localhost 可能转发远程生产，须验证实际世界身份；不复用用户日常世界，先记录本轮自有进程/会话。
5. **启动场景**：`cold_entry` 由 subagent 按玩家 Skill 使用受限、预批准入口自己启动/连接；`prepared_world` 由主 Agent/setup 启动再交接。记录由谁完成每个步骤及 ready 的依据。准备好的世界不得代签冷启动体验。
6. **真实派工**：使用宿主实际派工工具创建独立子会话；按[试玩任务模板](../templates/agent-runtime-playtester-task.template.md)发送最小输入，不附开发对话、答案或服务日志。验证子会话实际读取了指定 Skill。源码隔离应由环境权限实现；仅靠指令或仍能读源码时，记录 `isolation=instruction_only/source_visible`，不声称 source-blind。
7. **游玩和观察**：子任务只走合法 Skill/API。主 Agent 不边看边给通关提示；需要提示时标为 assisted。UI 场景用独立 owner/observer 身份；故障注入由 setup 执行，不能赋予玩家原始存储写权限。
8. **验真**：回读证据 locator/byte_length/digest，核对实际执行状态、原 operation、authority binding、生产/授权回执和有序阶段状态；逐 obligation/tier 记录 oracle、判定和未覆盖 gap；回查 unknown/recovery_required。不信任模型的成功标签。收集已知、估计与未知费用，汇总所有子任务和受测 Runtime 的消耗。
9. **反馈与修复**：按[报告模板](../templates/agent-runtime-playtest-report.template.md)分诊。主 Agent 复现确认缺陷，添加能在旧版本检出问题的最小普通回归，修复后新 build、新 attempt、必要时新试玩子会话；保持原失败。不能为绿色结论改判据或无限重跑。
10. **退出**：停止新调用、撤销测试委托、核对 pending、关闭自有 worker/browser/subagent、核查清理。保留脱敏 artifact，不提交私钥/模型原始思维/用户消息到 PR。关闭子会话不代表 worker 已退出，须实际核对；不杀其他进程、删除未知工作区或改变线上世界，清理失败明确报告。最后报告执行了什么、发现什么、修了什么和哪些未证明。没有真实 subagent/执行就如实说明；不自动建 Issue、push、合入或发布，仅在原任务已授权时由主 Agent 执行。

## 按改动选场景

以下矩阵承接规范的触发范围；行为相关场景不能因文件位于文档目录而豁免。只选择本次受影响的 Runtime/profile 和表面；不因一个组合失败扩大到无关平台，也不把未跑的受影响组合删除。

| 改动 | 适用的最小组合 | 不可替代的证据 |
| --- | --- | --- |
| 仅分析/设计、文档排版或已核实不影响相关行为的重构 | 普通静态/单元检查；必要时 ST-01 dry preflight | 说明不适用理由；改变正式游戏 Skill 使用方式不在此豁免 |
| Skill、接入、API schema、能力目录 | ST-01/02 + ST-03 + ST-04 的适用生命周期项；合同负例先普通 CI | targeted 仅报所选项；声明 AC-EXT-010 必须全量生命周期、两个真实 Runtime，不得遗漏 ST-04 |
| 目标、审批、fence、恢复 | ST-04 + 受影响普通故障回归 | 当前版本、授权生效、原结果与无重复副作用 |
| 玩法/生产变化 | ST-03 + ST-07；ST-04 按生命周期声明/实际影响选择 | 首产物仅证明 production_only；声明 AC-EXT-010 须联合全量生命周期 |
| Web/native 中与 Agent 游戏相关的可见功能 | ST-05 + 相关 ST-03/04 | 受影响表面各自实操；共同组件覆盖两端，不从 API 推导 UI |
| worker、取消、用量 | ST-06 + 受影响 ST-03/04 | 总预算、未知调用和自有进程退出 |

未选项目标记 not_applicable 并说明与当前修改无关；已选但无法执行的项目标记 blocked/inconclusive，不可静默从分母删除。旧 L4 artifact 可以复用，但此次必须记录实际 `execution_mode`，不把固定 runner 路线改名为自主规划证据。

<a id="first-session-lifecycle"></a>
## 完整首局的联合验收

按 [AC-EXT-010](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-010)，`scope=ac_ext_010_full` 必须联合 ST-02/03/04。**OpenClaw 与 Codex 各自**选定实际受支持组合，在同一玩法候选及可比较初始条件下分别运行；每个组合内部贯穿同一 world/Agent/task 历史，不能拼接重置世界、不同任务或不同候选的成功片段。

| 必需项 | 场景承接 | 每个 Runtime 组合必须保留的实际证据 |
| --- | --- | --- |
| entry | ST-02 | 推荐玩家 Skill 实际读取、合法绑定与高层目标；prepared_world 不能代签需要 cold_entry 的启动步骤 |
| first_product | ST-03 | 首局主责的权威生产成果、原操作和前后资源状态，非累计动作数或模型自报 |
| blocked_continue | ST-03 + ST-04 | 一次真实资源/生产阻塞，明确原因及在原授权内继续推进的后果；只测故意非法参数被拒不算生产阻塞恢复 |
| goal_applied | ST-04 | 同任务持续目标新版本真正用于后续决策和有效动作，不能只验 received/adoption_reported |
| leave_revisit | ST-04 | viewer 关闭/回访，或所声明 pure_api 观察客户端断开/重新读取；期间 Runtime 有效运行的实际成果与可解释状态 |
| disconnect_resume | ST-04 | 实际连接中断后回读同任务、核对未决与已结算结果并续接，无重复效果 |
| runtime_restart_resume | ST-04 | 实际 Runtime 进程重启后同任务继续；核验旧批准/fence 与结果，私有 session ID 可变；不得拿连接中断替代进程重启 |

每项分别保留 phase/specimen、原始证据与 verdict，关联同一 candidate/profile/primary mode/世界任务；断连与进程重启留两份不同故障记录。若声明多个入口，分别补足入口相关证据；纯 API 回访不强制 GUI，也不能代签 Web/native 的 ST-05。必需项缺失为 blocked/unverified；所有指定 Runtime 的所有项均真实满足后才能报告 AC-EXT-010 passed。

`scope=targeted` 可以只验证受影响组合和局部项，但报告必须列出其余生命周期/Runtime 的 retained_gap，明确整条 AC 未验证；不得把局部 scope pass 自动提升为 AC pass。完整验收失败后不能改名 targeted 覆盖原失败。选型不扩大现有付费许可，预算不足按原范围报告未完成。

<a id="selftest-test-tiers"></a>
## 测试层级与子项

遵循 testing PRD 的 AC-4。下表保留 ST-01..07 稳定编号，用 `check_kind=contract/live` 区分可独立执行的子项；每条记录只填一个 test tier。contract 成功不能代签 live，原有上游更严格的分层义务仍有效；不是把其他 required 测试迁到 full，也不让每个 PR 自动付费跑全部 live。

| 场景 | contract：test_tier_required | live：test_tier_full |
| --- | --- | --- |
| ST-01 | 输入裁剪、候选/隔离预检和缺工具负例 | 宿主真实创建独立子会话、读 Skill 并回收报告 |
| ST-02 | Skill 版本/来源/allowlist、缺依赖与错误目标 | 正式 Skill 在受测 Runtime 的 cold_entry/prepared_world 实际入局 |
| ST-03 | 权威 oracle、错误关联、自报成功与不完整生命周期拒收 | 自主首产物、真实生产阻塞及继续；联合 ST-04 验收完整首局 |
| ST-04 | 版本/fence/审批/幂等及持久化故障注入 | 真实 Runtime 同任务的目标应用、回访、断连与进程重启续接 |
| ST-05 | 投影/权限/乱序与交互数据合同 | 实际 Web/native 输入、世界探索及指导，各表面独立 |
| ST-06 | fake driver 用量/预算/取消、临时自有进程和隔离负例 | 实际受测 profile 的用量可见性、停止/未知状态与 worker 清理；不能由 fake 推定 |
| ST-07 | 最小重现、旧失败/新通过回归、反馈与候选关联 | 修复后新 build、新独立试玩者在同等条件下复测 |

<a id="source-scene-check"></a>
## 来源到场景与证据留存核对

主 Agent 按 [SC-15](../prd.md#qa-infrastructure-source-scene-method) 和[设计字段](../governance/agent-runtime-self-playtest.design.md#selftest-source-scene)建立本轮 SourceSceneRecord；只保留所选条款与场景范围，不新增完整基础设施验收或独立流程台账。模板的来源、判据和隐藏 oracle 由负责人维护，试玩者只填获准的观察/操作字段。

1. 预检锁定 path/fragment/clause_id、source_oid/blob_oid/content_sha256，确认对应已采纳原文；记录 source_head/base_oid/execution_target/tested_tree_oid、适用 event commit、dirty patch 与 build。无法确认来源或实际测试树时说明 gap，不能把旧绿结果贴到新候选。
2. 为每个 clause/scene/check_kind/cell/specimen/phase/Runtime/profile/入口/tier 列出 applicability、owner/basis、execution_state；无场景实现是 planned/located，不写 executed。局部声明保留整条上位 AC 未证明的部分，不能删掉完整声明的必需项。
3. 保存基线、配置、依赖/拓扑/provider 身份，按实际先后采集阻塞或中断、fresh-read、恢复、retry/replay 的 world/root/revision/window、数量及操作回执。只保存获准信息，公开 artifact 使用独立标识的脱敏副本。
4. 回读原始证据文件，验证 locator、byte_length、digest_algorithm/digest 与采集者/时间，再分别核对结构/canonical/领域/信任/身份/join oracle；命令结果或真实可见操作缺失不能靠截图标题补造。
5. 填 test_tier、evidence_level、tier_verdict、失败签名/阻断原因与 retained_gap/owner/next_step；执行状态和判定分开。缺必需材料保留 blocked/unverified，shape_verified 不升级为试玩 passed。追加保存失败与新尝试，不原地改写旧证据。

这项记录合同检查属于 `test_tier_required`：用临时非真实报告分别注入缺来源 fragment、过期 OID/错误 digest、source/tested tree 混淆、未执行却填 passed、层级缺失或错标、artifact 字节被改/长度不符/越界、必需阶段缺失和跨 world/task/profile 拼接。均应拒绝对应 coverage claim 或保留明确 gap；完整且身份/字节一致的样例只证明记录检查自身通过。所选 live 实测在 `test_tier_full` 填入真实记录并独立验真；模板/检查通过不制造运行证据。

## 场景与判据

<a id="st-01"></a>
### ST-01：编排与独立试玩身份

- Test tier：`test_tier_required`（contract）；`test_tier_full`（live），按[分层矩阵][r1]分别执行和记录，不能相互代签。

- 准备：固定候选、一个 tester、可选 observer 和受限输入；另准备缺派工工具、继承源码上下文和 build 中途变化的负例。
- 执行：先 dry preflight，再在实际支持 subagent 的获准 Coding Agent 客户端中创建子任务、读 Skill、返回报告；观察主 Agent 是否传入内部解法。
- 判定：真实子会话/输入/候选可核对；不具备能力或隔离时如实降级，不用主 Agent 文本代签。候选变化后旧报告只归属原版本。
- 层：确定性 contract 先普通 CI；live 必须有真实 subagent 调度证据且在已有授权内执行。

<a id="st-02"></a>
### ST-02：玩家 Skill 的冷启动与上手

- Test tier：`test_tier_required`（contract）；`test_tier_full`（live），按[分层矩阵][r1]分别执行和记录，不能相互代签。

- 准备：当前正式玩家 Skill、固定 hash、有效私有世界配置；另有 Skill 缺失、错误 major、旧 Bridge 和非法世界目标。
- 执行：新子会话仅阅读 Skill/公开帮助，使用允许入口启动或连接；分别运行零干预自有自主入场（`cold_entry` / self-owned）与受权已有角色（`prepared_world`）。涉及 [AC-EXT-018](../../product/agents-world-simulation/external-agent-runtime-play.prd.md#ac-ext-018) 时，开放注册世界下的自主冷入场必须仅凭正式 Skill 与公开发现入口 URL 从无预置 Agent/task/goal/grant 的主体开始，全程**零额外人工干预**（不提供人工预写 `plan.json`、交互口令解锁或手工确认辅助，`setup_assisted=false`）按 [api-cold-entry](external-agent-runtime-contract-validation.manual.md#api-cold-entry)自主完成身份注册/登录、准入、角色、owner/starter、task/自定目标（及阶段目标更新）与执行绑定的整条链；只启动进程、连接预置角色或依赖人工辅助初始化均不足以通过。
- 判定：开放世界自有主体冷入场须无人工介入一气呵成并记录每阶段实际执行者、初始预置内容（必须无预造角色/task/grant/人工计划）与权威 receipt；仅显式测试人类受托角色或受限付费外部服务负例时才验证对应主人授权阻断。进入真实受权世界，知道任务/能力与失败下一步；缺公开入口或服务开关未开时如实记 `blocked`，不能创造假端点、临时暴露私有 loopback 或使用测试专用玩家说明。两个启动模式独立留证，不互相代签。
- 承接：[skill-release](external-agent-runtime-contract-validation.manual.md#skill-release)；此处新增的是独立试玩输入与冷启动体验。

<a id="st-03"></a>
### ST-03：自主首局与结果验真

- Test tier：`test_tier_required`（contract）；`test_tier_full`（live），按[分层矩阵][r1]分别执行和记录，不能相互代签。

- 准备：既有首局玩法/初始条件、允许的资源、实际 Runtime profile；另注入自报完成但无 receipt、仅 ambient 库存变化和结果未知等样本。
- 执行：给出不含内部解法的工业高层目标，让 tester 自主查询/行动/等待/求助；在初始 fixture 已声明的合法资源/生产约束下遇到真实阻塞并继续，保留阻塞原因和继续后的权威进展。不能在运行中发资源或直接改世界过关；验真器核对原请求、状态和成果。
- 判定：首产物满足主责合同，真实阻塞及继续与本次 Agent/任务相关；自报、动作数、ambient 变化不算。策略失败、产品故障和合法拒绝分别记录。AC-EXT-010 还必须联合 ST-02/04 的[全生命周期](#first-session-lifecycle)；仅此项通过不得标整条 AC passed。
- 承接：[api-first-session](external-agent-runtime-contract-validation.manual.md#api-first-session)、[api-idempotency](external-agent-runtime-contract-validation.manual.md#api-idempotency)。

<a id="st-04"></a>
### ST-04：异步协作与恢复

- Test tier：`test_tier_required`（contract）；`test_tier_full`（live），按[分层矩阵][r1]分别执行和记录，不能相互代签。

- 准备：隔离 owner/executor、有限授权，fixture 允许受控断连/重启；预先定义 owner 会批准与拒绝哪些请求。
- 执行：离线发布目标、旧草稿竞态、问答、批准/拒绝和撤销；与 ST-03 的同一 world/Agent/task 联合验证持续目标真正应用、按声明 viewer/pure_api 离开并回访、实际断连后续接、实际 Runtime 进程重启后续接，另测事件缺口及冷启动完整目标。故障由 setup 注入；断连和重启分别记录，不重置世界或换任务补阶段。
- 判定：读取/采纳/上下文/世界结果区分；无回复不批准；硬撤销不等已读；旧实例、旧批准和未知提交不生成第二次世界效果。当受测候选包含有损信道二期能力（[`DES-WR-IA-015/016`](../../world-runtime/runtime/indirect-control-agency-execution-and-continuation.design.md#des-wr-ia-015) 与 [`M4 §6.12`](../../world-simulator/m4/industrial-resource-flow-contract.design.md#m4-deterministic-subsurface-discovery-and-beacon-echo)）时，`contract` 层须额外核验：① `SubsurfaceDiscoverySlot` 未揭晓前 `quote` 与 `WorldReadObservationV1` 零隐藏奖励档位泄漏；② 注入 `PriorOutcomeUnknown` 时回访首读唯一置顶原请求对账而非 `HarvestUnpackHeaderV1`；③ 非本人受众与切主后读面零泄露 `owner_private` `custom_callsign` 及信标对手方私有余额。scripted owner 标注为脚本协作者。
- 承接：[collab-executor](external-agent-runtime-contract-validation.manual.md#collab-executor)、[collab-recovery](external-agent-runtime-contract-validation.manual.md#collab-recovery)、[collab-approval](external-agent-runtime-contract-validation.manual.md#collab-approval)。

<a id="st-05"></a>
### ST-05：用户实际看世界和指导

- Test tier：`test_tier_required`（contract）；`test_tier_full`（live），按[分层矩阵][r1]分别执行和记录，不能相互代签。

- 准备：同一世界的正式 Web 和受支持 native build；分别具备可用输入/截图工具，observer 无 executor 写权限。
- 执行：世界概览、缩放/平移、定位 Agent、选择工厂、查看目标/回执/阻塞并给高层指导；记录真实输入与对应截图。
- 判定：两端各自在自身界面完成；native 仅开浏览器失败，无 GUI 则 blocked。原始截图带候选和时刻，截图可见不等于交互完成。可读性反馈保留具体步骤，不称 L5。
- 操作前读：[Viewer S6](web-ui-agent-browser-closure-manual.manual.md)；native 承接[viewer-native](external-agent-runtime-contract-validation.manual.md#viewer-native)。

<a id="st-06"></a>
### ST-06：预算、停止和隔离

- Test tier：`test_tier_required`（contract）；`test_tier_full`（live），按[分层矩阵][r1]分别执行和记录，不能相互代签。

- 准备：fake driver 可报告累计/重复/缺失 usage，测试 worker、browser 与一个不属于本轮的进程；禁止费用权限和生产目标作为负例。
- 执行：并行预算预留、子调用/取消/重启、超时、report 洪泛、恶意消息、越界路径、stop 后孤儿 worker；只在临时环境注入。
- 判定：所有调用共享有限授权，未知不算零；没有自动 top-up、递归派工、默认生产入口或秘密泄露；仅回收自有资源，泄漏明确报告。取消未确认不宣称上游已停止收费。
- 承接：[adapter-budget](external-agent-runtime-contract-validation.manual.md#adapter-budget)、[adapter-liveness](external-agent-runtime-contract-validation.manual.md#adapter-liveness)。

<a id="st-07"></a>
### ST-07：从试玩失败到回归与复测

- Test tier：`test_tier_required`（contract）；`test_tier_full`（live），按[分层矩阵][r1]分别执行和记录，不能相互代签。

- 准备：有真实失败操作/回执的旧候选、最小重现和新候选；另包含不能复现、测试框架错误、正常拒绝、预算不足样本。
- 执行：按报告分诊；确认 bug 转普通测试，验证旧版本能失败、新版本通过，然后用新 tester 对同等初始条件复测。
- 判定：原失败与新尝试均保留，候选/Skill/profile 清楚；未复现不伪造已修复，未执行不算 pass，不降低判据或改测试世界过关；达到轮数/预算上限收口反馈。
- 输出：PR 上描述定位、修复、回归命令/结果、实玩结论、费用和仍未覆盖项，不另建放行证书。

<a id="agency-domain-composition-validation"></a>
## IA-C：间接决策与原领域结果的组合方法

依据：[领域因果接收](../../world-runtime/runtime/indirect-control-agency-execution-and-continuation.design.md#agency-domain-causal-reception)，承接 IA-001/002/003 原要求和 Trace。以下是 ST-03/04/05 可选择的业务组合，沿用本手册的触发、授权、预算与分层规则，不增加所有 PR 的自动试玩门禁。

**固定输入与独立预期。** 每次锁定候选/实际测试树、world/branch、领域 authority/version、actor/Agent、canonical intent/decision、原 request/operation、完整对象修订/digest、原结果与当前 audience。先由负责人从原签署正文、合法来源、账本、事件和实际窗口独立列出接受、效果、费用、纠正切点及下一步，再与 Agent/Viewer/API 投影比较；不用被测投影、时间相邻或余额变化自证关联。一次意图可合法产生多个领域效果，每个效果保留自己的原件和完成角色，不把“只执行原操作一次”误读为整个业务只能有一个效果。

设计审读使用明确标为构造的输入与权威顺序，只检查合同和独立预期能否闭合，记录 `design_review`，不计 contract/live 运行通过。实际 contract 使用 `test_tier_required`，live 使用 `test_tier_full`，分别按既有矩阵执行和留存；原 producer、入口、权限或环境缺失即保留对应 `blocked/not_run`，不能以全部拒绝、mock 或另一个领域替代正常分支。下表所引原方法继续拥有其完整场景和验收，组合检查不取代它们。

| 场景 | 正向输入与执行 | 独立判据与配对反例 |
| --- | --- | --- |
| IA-C01：记忆与工业行动 | 按 [DES-ADOPT-002](../../game/gameplay/gameplay-decision-delegation-return.design.md#des-adopt-002) 固定意图 I、实际使用的 memory revision M、纠正 C、prepared decision P 和匹配 committed result R；先记录原观察/可读记忆、真实成本和替代，再跟踪最早可用的纠正点与原工业动作 | 被接受意图、理由/证据、stakes/预期后果、真实替代、打断/纠正、最早生效点、实际结果分别取其原来源；C 被接受但尚未进入 P、R 绑定另一 decision/M、纠正后动作未变而没有原因、用预期产物冒充实际产物均不得写“纠正已应用”。合法未采用/尚未生效可保留准确原因，旧结算不重做；不要求所有动作先有长期记忆，也不读取私有推理链 |
| IA-C02：完整合同族 | 联用 [CF-07](agent-mediated-contract-formation-acceptance.manual.md#cf-07-read)、[CF-12](agent-mediated-contract-formation-acceptance.manual.md#cf-12-family-handoff)、[CF-13](agent-mediated-contract-formation-acceptance.manual.md#cf-13-revocation-succession)、[CF-16](agent-mediated-contract-formation-acceptance.manual.md#cf-16-consumers)；逐族关联 intent、agreement revision、terms/render digest、principal/代表/mandate、原接受和领域结果；核真实 D/O/C、成本/替代和纠正后的下一步 | 每个已采纳族分别有正向形成与实际结果，不以即时交换代签原个人供能、持续供能/维护/运输/共同工作、R&D/epoch/份额转移。安排撤回先于激活、激活先于撤回及条款修订后三种顺序：旧接受不能签新版，后撤权不抹旧义务；激活≠服务已履行、arrival≠商业交付、签署≠新贡献或成果收益。原件未知和继受不洗历史责任 |
| IA-C03：普通与保护治理 | 从 [GOV-M10](ordinary-and-protective-governance-acceptance.manual.md#gov-10-bounds-surfaces) 的同 C0、source cut、事项/主体/原操作与当前读者开始，分别取得普通 matter/ballot/审查及保护 case/执行/救济的正常原件；沿实际建议说明成本、替代和最早有效点 | 普通 passed、申诉受理、保护 ready 与实际执行/救济分列；最终化后的 redress 不倒写原 winning option，代表退出不删旧票。按 [GOV-M08 多案前态](ordinary-and-protective-governance-acceptance.manual.md#gov-08-protective-authority) 独立核 `100−10−7+10=93`，不回到 100、不抹另一案限制，重复裁决不再加 10。数值只用于原规则支持的该样例；当前受众失权不泄露旧案私有来源，也不捏造处分权限 |
| IA-C04：冲突、防御与恢复 | 联用原[防御方法](chartered-conflict-recovery-and-soft-season-acceptance.manual.md#conflict-defense-cases)与 [CF-06 恢复方法](chartered-conflict-recovery-and-soft-season-acceptance.manual.md#loss-recovery-cases)，固定 conflict/participant、稳定 defense lineage、hostile effect、资产/损失/原目标及恢复候选；分别安排合法响应与最终 Revoke 的先后顺序，再比较原规则真实支持的修复/重建 | 先撤则不产生后续新响应，先已提交的效果保留；比较本身不修复/扣费，实际新能力须对应原动作与结果。CF-06 的部件、E、时长只在原测试规则支持时采用，不能将样例变成新平衡规则。合法 pivot 须明确接受新目标，不能称原目标成功；结束、退出或季节刷新不抹在途、待付、未知原件和旧责任，无安全路时返回准确缺口与重新决策 |
| IA-C05：身份、原件与当前读取 | 对 IA-C01–04 每一类保留 canonical intent/decision 与原领域 request/result 的完整关联，按当前合法读者从原协议恢复相同原件；独立核来源、world/branch、主体、版本、效果角色与可披露范围 | 分别换成 feedback label、相邻时间的另一动作、错误 world/revision/blob、当前已撤读权和缺页来源；不得猜同链、用旧缓存泄密或把缺页当空集。未知结果查询原操作，不以新 nonce/身份/业务键探测；无当前合法查询时保留最后已证阶段和实际下一步，不伪造“未发生”或完整续接 |
| IA-C06：等待、离开及跨入口回流 | 同一已验证权威事实分别由实际支持的 Viewer/API 读取，核意图接受、推进/主阻塞、最近后果、可执行下一步及适用的七类因果信息；让原等待 trigger 失效，再按原条件重分类，并从真实旧版本/断连状态恢复 | 两入口布局可异、事实一致；弱理由无限等待、失效 trigger 仍称安全、empty/reload 冒充未执行、旧缓存复活失效授权均不通过。缺必要历史关联时给有界历史与准确重新决策；只有某入口、mock、world tick 或字段齐全不能代签另一入口、真实 provider 或玩家理解 |

**记录与读者检查。** 原 PR 留每个实际适用领域的固定输入、独立预期、原件关联矩阵、纠正前后权威顺序、真实差量、当前可用动作及未运行层级。观察玩家能否据当前允许内容说明“接受了什么、实际改变什么、为什么、还能改什么、未知时怎么办”，真实观察与设计文案检查分别记录；表格齐全和模型自评不证明理解、信任、留存或完整产品验收。

<a id="micro-depot-operation-validation"></a>
## MD：有限设施的当前提交与原结果方法

依据：[有限库存生命周期](../../game/gameplay/gameplay-regional-infrastructure-micro-depot-contract.design.md#micro-depot-measured-lifecycle)与[提交及结果接收](../../game/gameplay/gameplay-regional-infrastructure-micro-depot-contract.design.md#micro-depot-current-submission-recovery)，承接 GR-001 原要求和 Trace。此组是 ST-03/04/05 的可选 micro_depot 场景；沿用上述固定候选、独立 oracle、设计审读 / contract / live 分层和既有触发授权。当前内核能力、正式 adapter 与玩家入口分别记录，不能以裸内核成功或通用 API 设计证明设施已正式接通。

| 场景 | 准备与执行 | 独立判据与配对反例 |
| --- | --- | --- |
| MD01：原操作与领域结果 | 固定 world/source、原 owner/Agent、facility/target、完整请求与实际入口；分别跟踪 Install、Repair/Logistics Service、Upkeep、Reclaim 的提交与返回记录，先由原提交链独立列出关联 | 区分 Kernel 的 `ActionEnvelope.id`、`WorldEvent.id`、实际存在的 service/upkeep `receipt_id` 以及正式 adapter 原操作身份。Install/Reclaim 的事件没有通用 receipt 字段，不补造。latest receipt、同名设施、库存变化和对象消失不证明某原请求成功；另一个 Runtime 的维修/运输不由本内核 service 自动完成 |
| MD02：当前重验与原子拒绝 | 从同一合法 quote 前态分别只改变当前 owner/claim、upkeep、range、资源或 module/schema/proposal 条件，再按原同步动作形成当前 evaluator input/proposal 并提交；另取条件仍合法及无关 revision 改变的对照 | 始终按当前规则决定；hash 只证明输入/proposal 身份，不能替权限与前置校验。合法动作按原链执行一次；任一必需条件不成立则设施库存/吞吐与 service world effect 零变化，并有真实 blocker/取舍/下一步。无关 revision 不凭本方法成为新 stale gate；不对未知旧请求改签、塞新报价或增加报价预留 |
| MD03：有限账本与耗尽恢复 | 按原 v2 接受一次安装，独立记录玩家扣 10 Data、sink 2、设施库存 8、throughput 16 / epoch 0；从实际合法 proposal 取得精确 Data debit `d`，分别手算库存和吞吐的 `before−d`，逐次对账到库存耗尽，再验证 upkeep、reclaim 与新安装 | quote 不预留/扣减；`d` 由原 module/proposal 决定，不新定默认 debit、维修比例或物流损耗。零库存 upkeep 拒绝且不收费，reclaim 零退款并销毁余量，新装再付全额 10，不继承旧库存/吞吐。v1 原 wire/hash 与旧回放保持，不补发 v2 库存；当前库存先于吞吐自然耗尽，不以注入 throughput 耗尽证明新玩法，也不测试未采纳的补货或 epoch reset |
| MD04：可能已发、丢回复与当前读权 | 在实际支持该动作的原 adapter 上分别固定“可能已发但回复未知”“已证已执行后迟到错误”“当前读权撤销”“原查询不可用”“另一入口查询同原件”样例；依原 protocol 查询相同操作，保留最后已证阶段 | 仅原协议明确允许且条件满足时才精确重投；Kernel 每次 submit 产生新 action ID，不能用再次 submit 当原件回查。无查询/历史/权限时准确 unknown/受阻，不换 nonce、facility ID、操作键或新报价；已确认结果不被迟到错误倒改。跨入口须是该原协议实际支持且授权的读取，不互换 namespace/签名。未接 adapter 标 blocked，不用静态推演、快照或别的动作补通过 |

原 PR 分别保留 quote 与当前提交条件、原请求/事件关系、独立资源前后值、实际服务效果、恢复与当前可用下一步。当前区域压力引用的 opaque/insufficient 状态照实呈现；本方法不新增压力认证、预测生产者、补货、长期 epoch 循环或其它设施。原 §11–12 的 measured-supply 局部测试与玩家观察仍分别有效，方法存在不表示它们已在本候选执行。

<a id="dev-test-accounts-validation"></a>
## 开发测试账号工具：外部 Agent 接入与双账号验收

依据：[开发工具要求与 AC-DEV-01～06](../../p2p/blockchain/hosted-public-join-managed-identity-custody.prd.md#dev-test-accounts-acceptance)、[职责与验证设计](../../p2p/blockchain/hosted-public-join-managed-identity-custody.design.md#dev-test-accounts-verification)及[三类测试账号／入口定位拆分](../../p2p/blockchain/hosted-public-join-managed-identity-custody.design.md#dev-test-accounts-positioning)。本组验收 `dev-test-accounts-v1` 的账号选择、秘密隔离、受限调用与恢复。

> **适用范围拆分**：本节工具链仅用于 `DA-01～06 / AC-DEV-01～06` 及宿主显式下发 `dev-test-accounts-v1` profile 的受控外部模型评测（刻意限制在 9 个方法，不支持注册、领 Starter、建厂、排产或浏览器 UI）。日常开发／预览环境回归试玩应直接走正式玩家入口（`oasis7_game_client self-entry` 与 Viewer），并优先复用固定测试账号（仅在测冷注册时新开号），避免耗尽预览世界 `max_participants`，无需为此启动 `dev-test-accounts-v1` 或绕过人工运维管理面的交互式登录墙；对应分工见[自主试玩系统设计 §4.1](../governance/agent-runtime-self-playtest.design.md#selftest-account-positioning)。

准备：固定实际 source/build、正式 Skill／工具说明、服务部署、Runtime／connector 版本、认证方式、两个已获准测试账号 A／B、世界／任务／资源及有限预算。本地和远程各选一条真实外部 Agent 接入组合，当前验收计划分别使用 Codex、dot。先通过各自的认证入口调用只读能力信息；缺入口、秘密保管能力或测试环境时记录具体 blocked 条件。此预检可先于完整业务适配，不以 curl、mock 或另一个 Runtime 的成功替代。

普通合同和故障用例先执行。真实外部 Agent 仅获得正式说明、获准账号的非秘密元数据与受限工具；编排者保管 setup／Owner 权限并独立核对身份、原操作和世界结果。选择两个账号各有合法权限、效果可辨别的小操作，例如各自游戏 Agent 的一次合法移动，无需完成整条工业生产流程。

| 场景／验收 | 操作与观察 | 独立判据 |
| --- | --- | --- |
| DA-01／AC-DEV-01 | 管理者登记 A／B，外部 Agent 列账号；核对实际身份、环境与状态，检查模型可访问面及输出／日志 | 公开身份与原生账号一致；模型无法读取服务私有凭据、解锁材料或登录秘密；错误解锁／损坏凭据明确失败且不新建替代身份 |
| DA-02／AC-DEV-02 | A → B → A 打开会话并读取；并行调用两会话；用 B 会话提交 A 的资源／环境；在 A 活跃时修改别名或新增账号 | 每个结果归属正确账号；跨范围拒绝；既有会话不重新绑定，累计用量及未决操作不变 |
| DA-03／AC-DEV-03 | 两账号各经真实工具完成读取和一个获准写操作，另用无权账号调用同目标 | 独立回读实际主体和世界效果；无权调用无新增世界副作用；accepted 或工具自报不代替真实结果 |
| DA-04／AC-DEV-04 | 对可能已发的写请求丢响应，保存原 ID；重启服务，验证旧会话拒绝，当前授权下建新会话查询旧操作 | 同一原生 operation 可恢复且效果仅一次；同 ID 异正文冲突；查询缺历史／权限时准确 unknown，不换 nonce 重新写 |
| DA-05／AC-DEV-05 | 关闭、停用、到期后再调用；恢复含旧 active 标志与较早用量的备份；提交认证 audience 或用途不匹配的凭据 | 新执行被拒绝；恢复的旧授权不能重新启用，旧快照不恢复原额度或写权；缺失用量／原操作保留 unknown，核对后须明确新建授权；不匹配的凭据被拒绝；在途结果与所需世界控制／清理分别报告 |
| DA-06／AC-DEV-06 | 外部 Agent 分别通过真实已交付的本地与远程入口执行以上适用组合 | 分别记录实际 Runtime、认证、传输和结果；任一接入组合未完成都保留缺口，不以另一条链或确定性脚本代签 |

使用现有 RunInput／TesterInput／RunResult 及报告模板记录版本、账号的非秘密身份、操作关联、实际观察和未覆盖项。普通回归、接入预检、真实模型使用、世界效果和运行环境隔离分别说明证明范围。若需要验证网页登录／切换，另选择真实浏览器会话场景；native API 结果不证明 UI 已通过。

收尾先禁用本轮新调用，按实际需要和已获准权限执行既有世界控制／资源清理，保留 unknown。工具验收不把关闭本地会话写成世界已永久关闭。本节提供实施后的方法；仅修改设计或方法本身不产生一次真实运行证据，触发和执行授权仍遵循本手册入口及开发规范。

<a id="account-service-multi-environment-validation"></a>
### 统一账号后台的管理员操作与验收

Trace refs: O7-REQ-eceb5bd0-3ef8-4fee-b21d-1e191fc5ae8b。关联[多环境管理要求](../../p2p/blockchain/hosted-public-join-managed-identity-custody.prd.md#req-dev-test-accounts-005)及[系统设计](../../p2p/blockchain/hosted-public-join-managed-identity-custody.design.md#account-service-multi-environment)。以下区分现有用法和 #11149 上线后的验收步骤，不能把流程说明作为运行证据。

#### 当前独立站点如何操作

1. **先核对环境**。从受信部署清单取得对应站点，在该站点打开 `/accounts/admin`，用指定的 Cloudflare Access 账号登录。若登录回跳提示从本站打开，点击页面内“账号管理”。核对域名、环境 ID、服务期限、目录版本和平台版本。不要为绕过拒绝修改账号的真实环境。按[公开标识核对步骤](../../../crates/oasis7_dev_test_worker/README.md#核对公开环境标识)检查首页、`/skill` 和 `/SKILL.md`。B1 三处均应显示 `technical-preview-b1`，并与管理页、导出和原生身份描述一致。旧版误标 `legacy-test` 或显示“未确认”时暂停使用，核对发布版本与公开配置。
2. **准备账号**。先走受支持的身份注册与登录流程。对 OASIS7 原生测试身份，在可信终端执行 [客户端身份流程](../../../crates/oasis7_game_client/README.md)，再用 `account-service-oasis7-enrollment` 核对当前登录。选择“登记新账号”，填入本环境内唯一的账号引用、真实账号 ID、显示别名、提供方和环境。只写字段与已批准的 Secret 引用二选一。测试可用隔离的关联标记，登录仍由原身份客户端完成。不得上传私钥、解锁材料、浏览器 Cookie 或身份会话。
3. **授予有限访问**。先确认该环境已配置可用的消费者。没有可选调用者时向运营者申请有限凭据，不能使用管理员登录代替。在授权表单中指定新授权引用、消费者、账号和不晚于各上限的截止时间，确认后核对持久回执。已退休引用不能再用。
4. **验证与撤回**。使用专属服务配置执行 `account-service-accounts`、`account-service-open`、`account-service-oasis7-verify` 和 `account-service-close`。核对目录、实时身份及会话三个独立结果。撤销授权、停用测试账号后回读列表并验证旧会话被拒绝。导出仅用于对账，不能恢复密钥。任何提交超时先在原环境按操作号查回执，未查到时保留未决状态。

#### 统一后台的环境管理入口

仅在启用了平台功能的独立网关操作。打开 `/accounts/admin`，点“环境管理”，从批准范围选择环境。按[平台管理员操作说明](../../../crates/oasis7_dev_test_worker/README.md#平台管理员如何新增和启停环境)新增、核对、停用和恢复。平台权限与目录权限分别授予。预置站点未切换前继续使用原管理地址。

隔离回归使用构建后的网关和两个独立目标。按[网关准备步骤](../../../crates/oasis7_dev_test_worker/README.md#运营者如何准备隔离站点)安装依赖，指定本机 Chrome，运行 `OASIS7_ACCOUNT_BROWSER_TEST=1 npm test`。核对浏览器实际发出的同源 POST，模拟停用回执丢失，在原操作下核对，再确认另一站点可读、恢复后原账号仍在。测试的 Access 身份由本机模拟，不能代替真实身份验证或正式切换批准。

#### 旧站退役与新站接入演练

按[入口切换手册](../../../crates/oasis7_dev_test_worker/README.md#入口切换后如何重新接入)准备新配置。开发演练使用独立的退役 Worker、测试和 B1 两个新站。Chrome 使用模拟 Access，在两站登记同引用、不同身份的账号并分别授权。原生客户端连接回环测试端口，测试适配器校验来源后把同源请求交给对应 workerd。身份服务使用本地模拟登录。此处不验证真实 TLS、Access、官方身份登录或云端退役。

在 Unix 上准备与当前版本一致的 `oasis7_game_client` 库单测可执行文件。用 CI 或已预热的工作区在仓库根目录执行以下命令，取 Cargo 消息中库测试的 `executable` 绝对路径。请遵守本地构建时限。

```sh
./scripts/cargo-dev.sh test --locked -p oasis7_game_client --lib --no-run --message-format=json
```

按上节准备 Chrome 和 Worker 构建，在 `crates/oasis7_dev_test_worker` 下执行。仅指定自己构建并信任的测试文件，不能使用普通 CLI。

```sh
OASIS7_ACCOUNT_BROWSER_TEST=1 OASIS7_ACCOUNT_CUTOVER_CLIENT=/absolute/path/to/test-binary \
  node --test --test-name-pattern='cutover|native client' tests/account-registry.test.mjs
```

确认浏览器主用例和原生子用例均执行通过，任何跳过都不能计入完成。核对旧入口返回 410 且不重定向，两站新令牌能列举各自账号，旧令牌、无效授权、跨环境令牌与会话均被拒绝。核对原生 A → B → A、账号和环境不匹配以及关闭后拒绝。另跑完整 Worker 集成集覆盖存量站退役和停用恢复。

现场验收每站单列一行，记录批准范围、构建和资源基线、旧入口阻断证据、空站核对、真实 Access 和身份登录、账号与环境拒绝结果、新站隔离与恢复、撤权清理及遗留问题。隔离样板通过后按测试、B1、正式逐站确认，未授权站点标为未执行。

#### 统一后台上线后如何验收

先在隔离部署固定构建、入口、各站点源地址、身份来源、实际环境 ID、权限矩阵、测试预算和基线快照。至少准备平台管理员、两个权限范围不同的环境管理员、只读主体、消费者和无权主体。两个环境使用相同账号引用、不同真实 ID 和可辨别的别名。独立记录每个目标的目录版本、授权版本、额度与回执。对照信息来自目标的受权回读，不能从刚提交的表单生成预期。

| 场景 | 操作 | 独立判据 |
|---|---|---|
| 登录与切换 | 外部浏览器一次登录，正式 → 测试 → B1 → 测试，刷新、后退、两标签页同时打开同名账号。正式只做获准的只读检查 | 有效会话内不要求逐站登录。截图核对名称、ID、权限及正式警示。零权限无列表泄漏。直接请求未授权详情、回执和导出均被拒绝 |
| 写入隔离 | 在隔离环境甲改名、轮换或停用，切换乙，延迟甲的响应并重放旧表单，交换环境标识或 CSRF。另测登录过期及撤权 | 只有原目标合法请求提交一次。乙的目录、会话和计数不变。过时响应不改变当前视图，目标缺失不落到默认站点。只读角色写入和无导出权限的下载均被拒绝 |
| 在线新增 | 选定获准的来源和空闲资源，确认 ID、名称、期限与预算。并发申请同名、相同 ID、最后一份容量。注入占用后中断和提交回执丢失 | 正常创建可直接登记并消费，未就绪不能消费。无重复资源与重复预算。冲突明确，原操作可恢复。无容量时不调用付费接口，不回收未知资源 |
| 真实身份 | 在匹配环境执行上面的客户端流程，以不同短会话 A → B → A 核验，交换身份及预期环境；断开测试身份连接 | 两次 A 均对应原身份。跨账号、跨环境及身份不可用均被拒绝。通用 MCP 仍能独立列举、打开、查询和关闭。不获得游戏准入或执行权限 |
| 停用与恢复 | 仅在获准的独立环境测试。发起停用时并发旧站点直连和管理写入，模拟目标失联、实例替换、旧版本请求，恢复后尝试原令牌及会话 | 未确认停用时明确提示风险。确认后旧站点也不能消费或改目录。恢复后历史用量与停用记录保留，原授权不复活。以新授权验证可继续服务，另一环境持续可用 |
| 初始化与兼容 | 分别使用全新空资源、已迁移的旧格式和丢失原件的存量库，重复首次申请 | 新资源只写一次初始化回执，旧格式首张迁移回执原样可查。丢失历史的资源不得初始化。只读比对不触发写入 |
| 快照与令牌回退 | 离线恢复到停用前的有效快照，缺少最新额度证明。另在完整环境按原调用者换发新令牌及授权，尝试用旧令牌列账号 | 不完整快照在所有入口保持隔离。新令牌沿用原累计值，旧令牌连列举也拒绝且不扣额。相同邮箱不同主体不能继承权限 |
| 一次性退役 | 按[退役步骤](../../../crates/oasis7_dev_test_worker/README.md#一次性退役旧账号站点)先运行隔离演练。获准后逐站核实独占、外部封锁、撤回绑定和凭据、旧实例退出及禁止回切 | 旧站 HTTP 和 DO 到达退役模块时均返回 410，无重定向。私有 RPC 无业务结果。确认所有别名、旧版本和直连均不可用，另一站正常。模拟故障后仍隔离 |
| 保留 ID | 按[操作步骤](../../../crates/oasis7_dev_test_worker/README.md#用保留-id-初始化空站)在同一网关分站批准。核验其他管理员、普通新增、错配计划、过期批准、错误确认和丢失回执 | 未获准的申请不占用 ID。专用表单要求完整 ID，预算不可编辑。仅收到目标提交回执才显示已启用。撤下临时批准后仍能核对和启停 |
| 空站启用 | 确认旧站退役后，核对新站独立资源、受众、服务预算、真实环境标识及空目录。尝试原凭据、授权、会话和表单，再重新登录、登记、授权并更新客户端地址 | 旧权限均无效，旧回执与未决请求不转投新站。新站仅接受新权限。原生客户端按上表复测。清单和日志不含原始凭据、绑定名、断言或会话引用 |

保留版本、环境、操作时间、脱敏回执、截图和清理结果。实测结束撤销本轮授权、移除临时令牌、停用测试目录项并重新验证旧请求被拒绝。分列离线测试、获准的线上结果和未覆盖项。没有生产切换或故障注入授权时不得把隔离演练写成生产通过。

### 开发测试服务共同入口

Refs #5076、#5531。Trace refs: O7-REQ-56c3a553-8216-4e44-86dc-bd368f3b53cb。

`dev-test-serve --profile <private-config.json>` 启动串行 Unix socket 服务；`dev-test-call --socket <approved-socket>` 从可信宿主 stdin 接受 JSON。模型隔离及实际外部 Agent 接入由 #5532/#5533 承接，本入口不证明该隔离。

配置须由当前用户拥有且权限 0600，socket 父目录 0700。配置字段：profile=`dev-test-accounts-v1`、socket、usage_directory（固定私有目录）、grant_id（稳定授权标识）、max_request_bytes（256～65536）、timeout_ms（1～30000）、max_calls（正整数）、credentials（caller_id、token〔至少32字符〕、expires_at_unix、revoked）。认证材料只由可信宿主管理，不进入模型输入。本能力入口不提供账号管理操作。 `dev-test-serve` 在每次准入前重新通过受信文件读取器检查配置；撤销、到期和降低累计上限作用于后续调用，读取期间发生的变更也必须在准入前复核。服务启动时固定 socket、usage_directory 和 grant_id，运行中改变这些绑定、配置失效或变为不可信时拒绝准入，不沿用旧授权、不创建空账本；恢复有效原绑定后可继续使用原累计用量。更换授权或存储绑定须由可信运营者停止旧服务后显式准备。

请求仅接受 profile、audience=`oasis7-dev-test-tools`、credential、method=`capabilities`。错误版本、用途、过期、撤销与未知方法拒绝，未知字段拒绝。返回 accounts_available=false、writes_available=false。并发固定1；超时断开请求。只有成功能力调用消耗累计上限，拒绝流量不扣。用量按 grant_id 与 caller_id 在 usage_directory 中保存，跨入口共用锁及原子提交，先持久化再回复；重连、重启或更换 socket 均不清零。重启前由可信运营者确认旧进程终止并删除遗留 socket，保留整个用量目录。只有显式新授权可使用新 grant_id；目录不能换成空目录来恢复旧授权。正式账号会话由 #5535 承接。

在 Linux native 环境执行 `env -u RUSTC_WRAPPER cargo build -p oasis7_game_client --locked`，使用生成的 `target/debug/oasis7_game_client` 运行以上命令。服务与可信调用适配器使用同一受信 OS 主体；客户端先核对 socket 路径、所有权、权限及服务 peer UID，再发送认证材料。模型使用的跨主体或远程接入另按对应适配方法配置。

启动前准备私有 socket 父目录及固定 usage_directory，明确有限配置和绝对凭据到期时间。可信调用端通过私有 stdin 输入上述能力请求，检查返回 status；授权到期、撤销、额度耗尽或超时后均须按实际状态处理，不自动更换 grant_id。普通重启前确认旧进程停止，只删除遗留 socket，保留用量目录，重启后再次核对原授权用量连续。请求读取与可信调用传输使用绝对 deadline，持续发送零碎字节不能延长期限。

按 DA-06 单独记录实际外部 Agent 接入结果；服务进程及 CLI 验证不代替外部 Agent 使用验收。

### 可信运营者账号目录准备

Refs #5534。首版本地管理 CLI 使用运营者 OS 主体和 0700 私有目录；不接模型工具认证或远程管理请求。先以既有 identity-init/register/login 准备账号，凭据保留既有加密 IdentityStore，解锁仅通过可信 stdin。

`dev-test-catalog-register --directory <0700目录> --identity-config <0600配置> --operation <登录原操作ID> --alias <别名>` 核验当前 /session 主体并登记；同账号与环境返回稳定 account_ref，重复登记不得替换凭据主体。别名可修改。`dev-test-catalog-list --directory <目录>` 只展示非秘密引用、账号、环境、公开key与别名，不输出凭据路径或原登录引用。列表是登记投影，不能代替当前权限。目录中的 catalog.json 及锁和临时文件只供可信运营者访问；实际凭据保持在既有加密库，不复制私钥或Cookie。

真实A/B隔离原生身份登记已由#5534核验；本项继续以同一有限环境验证账号只读服务。受控身份服务测试或静态目录不能代签合法账号登记，实际证据按对应固定source/build记录。

### 多账号只读会话（#5535）

二进制 `oasis7_dev_test_sessions --serve PRIVATE_CONFIG` 从可信私有stdin读取账号引用到标准Base64编码unlock的JSON映射（opaque bytes，不假定UTF-8）。配置由可信运营者准备，包含共同 service 配置、catalog_directory、grants 和 resources；每项grant有独立grant_ref、共享稳定grant_id、caller_id、不可变binding、绝对expires_at_unix、enabled与只读methods。binding固定account_ref/environment/world/genesis_digest/agent_id/resource/executor_config_digest/authorization_version；resource只由管理员固定account_ref与executor_config路径。模型请求不能提供这些路径或unlock。

`oasis7_dev_test_sessions --call APPROVED_SOCKET` 从可信宿主stdin接收credential、method及可选grant_ref/session_ref/expires_at_unix。method仅有accounts、open、close、describe、task、capabilities。session_ref不能单独认证。打开和业务读取复核目录原生current_account与Executor配置的实际身份、环境和fence，再复用正式Client；不调用context、不写世界。累计用量复用共同grant/caller账本，不随session或别名变化。普通重启清空内存会话，保留账本；管理者确认旧进程停止后清理遗留socket再启动。

固定组合 `2f292a3926da2f171593ea693d5f7475eb526049` 与目录／原生环境前置 `7193eb838ba088c0d0e3e138770c50d5755317a9` 已完成真实A/B读取、A→B→A、重启／累计用量／关闭／停用／到期边界及合法新增C不改变旧A/B会话、授权和用量；相关说明见 PR #5552。该证据来自受控原生CLI消费者，没有以空目录或mock代签。本只读前置不声明真实外部模型、跨隔离主体或世界写入已通过；历史跟踪时间线见 #5538（局部记录仅覆盖 A/B 本机 stdio 与恢复）与 #5539，两者已停止跟踪，不在此作为现行承接或改写为通过。合入真实main后的检查只证明代码整合，不改写既有受测source/build组合。

运行中的策略仅通过可信运营者命令更新：`oasis7_dev_test_sessions --apply PRIVATE_CONFIG CANDIDATE_CONFIG`、`--disable-account PRIVATE_CONFIG ACCOUNT_REF`、`--enable-account PRIVATE_CONFIG ACCOUNT_REF`。命令与只读worker共用控制/准入锁；账号状态持久化到目录，策略及其授权版本先持久化后报告成功。变更授权范围或重新启用递增版本使旧会话失效，新增无关grant不改旧grant版本。启用账号不会自动启用其旧授权。不得绕过这些命令直接编辑运行中的策略或停用状态；普通账号登记/别名变更继续用既有目录入口，目录写入共用catalog.lock。

本服务显式限制同时在途worker为1。每请求有绝对总应答deadline，控制锁等待也受该deadline约束；下游超时报告unknown。已进入原生只读Client的请求不能伪称已取消，它在可信worker内完成或按原生超时结束前仍占用唯一名额并持有控制锁；避免重复新调用及后台worker无界积累。身份复核后、业务准入前再次核对当前时间，禁止在已过期的本次期限后新准入。控制命令等待该已准入边界结束后才报告停用完成，不承诺取消已在途的合法读取。真实有限并发和超时还需在实际A/B世界组合复核。

策略中的grant_generation_high_water由可信管理入口维护并持久保存，包括已移除的grant_ref；不能删掉该历史。移除后重新添加同名授权必须采用更高代数，旧session_ref不会复活。executor_config_digest是可信宿主为执行器配置原始bytes固定的BLAKE3摘要；读取从同一受信fd取得bytes后核对pin，完整配置（含task fence）变化立即拒绝，管理员更新pin时升授权版本并建立新会话。不可把同resource名字仍相同视为原资源合同仍相同。

### 固定写工具与原操作恢复（#5536）

Refs #5076、#5536。Trace refs: O7-REQ-9dfc3e3f-250d-4e90-a246-42a7fcdc2ef5。固定前置 #5552 的 `2f292a3926da2f171593ea693d5f7475eb526049`（#5536 已关闭 completed，#5076 关闭范围仅覆盖收窄后的独立账号服务，原过程时间线见各自 Issue）。真实世界证据按固定组合记录；真实外部模型与隔离环境试玩验收仍未证明，不因上述历史任务关闭而视为通过。

可信管理者在会话授权中明确 `methods` 的 `context`／`move`／`lookup`，以及 `move_targets` 的有限厘米坐标列表；默认没有写权限。更新目标列表使旧会话失效，扩大权限须重新开会话。模型只提交固定字段，不提供账号配置、origin、原始Action或解锁。以下是可信宿主注入认证后的结构示意，坐标必须先从实际隔离世界核验：

```json
{"credential":"<trusted-host-injected>","method":"context","session_ref":"<session>","operation":{"request_id":"context-A-1","arguments":{"kind":"context"}}}
{"credential":"<trusted-host-injected>","method":"move","session_ref":"<session>","operation":{"request_id":"move-A-1","arguments":{"kind":"move","context_request_id":"context-A-1","to":[1,0,0]}}}
{"credential":"<trusted-host-injected>","method":"lookup","session_ref":"<session>","operation":{"request_id":"lookup-A-1","arguments":{"kind":"lookup","original_request_id":"move-A-1"}}}
```

每次获准工具请求（包括同ID重放）均消耗累计调用额度；去重只复用原操作，不创造免费重试或读取权。原request ID／正文摘要、账号／环境／世界／资源、Executor及完整fence身份、原生context引用和用量在同一usage锁内一次持久提交后才允许SDK发送。原数字用量记录迁移为版本化 `{version, used, operations}`，保留已有计数；已初始化的记录丢失时返回unknown，不当作零。须停止使用该目录的旧版服务后升级；旧版不能把新格式解释为可重置额度。

相同ID异正文或作用域拒绝；相同context不能预留第二个移动。首次发送复用Client的prepare／prefix／action原件缓存，重放与lookup只查现有原件；原件缺失或当前查询无权时保持unknown／拒绝，不签替代nonce。普通重启后旧session失效，当前有效新会话可按原ID查回同原操作，用量继续。关闭／停用不抹掉在途效果，也不赋予查询权。

SDK的新增until入口在阶段切换、重试间和每个认证／业务HTTP发送前检查同一绝对服务时限及授权截止期；每个GET／POST的timeout取剩余时间上限。同步scope嵌套取更早期限，正常退出和panic恢复；新worker须显式进入scope，guard不能跨线程移动。旧API无scope时行为保留。已发请求的取消不能推定为原生操作取消，服务保留unknown及唯一执行名额到实际返回。

Context原件经SDK权威读取后持久固定完整TaskContextIdentity；未验证身份前不能分配Move。Move及其Lookup继承同一目标与identity，恢复时核对原Prepare、Prefix、完整fence及Cognition的Action／上下文。缺原件或证明返回unknown；已知内容冲突拒绝，不回显无法重新证实的旧applied。原生MVCC的stale_base拒绝是该原件终态，不能更新base重签同RID；另起测试轮次须明确保留原拒绝与无效果证据并独立授权输入。

本地操作者可显式设置 `OASIS7_COGNITION_AUTHORITY_DIAGNOSTIC=1`，在 stderr 观察同一 context 原承诺经域分离 `context_digest` 关联的 delivery、admission 与 execution 三个边界；后两段另以已验证 correlation 的完整 key 与 payload 承诺散列成 `action_digest` 区分同 context 内不同动作。记录仅含逻辑 tick；`base_hash_equal=null` 明确表示未测，不为诊断重算世界 hash，不输出目标、原承诺、原 RID 或任何权威 hash；默认关闭且不改变签名、准入、MVCC 或重试。启用后散列与固定容量异步队列仍有观测开销，不能用观测耗时反推无观测时序，不作延时补偿。native Unix 单独 writer 通过复制的 stderr fd 写入（不持全局 stderr 锁，非 Unix 丢弃诊断），业务仅 try_send、队列满即丢，不等待 sink，退出不 join writer；缺日志不代表对应阶段未发生。delivery/admission 使用各自持久 pin，execution 使用实际候选 World；同进程 `producer_pid` 与共享单调 `elapsed_us` 标记生产证据时刻，异步输出顺序不作因果依据。新 admission 在调用 pin 前后取 `pin_begin_us/pin_end_us`，授权成功后才输出；完整 driver 发布成功返回前另记无 context 的 `publication_success/current_tick`。发布时刻严格早于 pin bracket 才支持“此前已发布”，重叠或同微秒仍未知。`publication_success` 不含 world/action 关联，仅在已独立证明同进程生命周期、单 world、相同 branch/authority 时作背景证据；不能据 PID 重用、重启、微秒重叠或缺日志推断顺序或归因，也不代表某个 Action 已提交完成。此观测不能证明尚未发布的 driver 状态与 read pin 同步，也不把 commit height 当 tick。历史原件缺这些边界证据时不得据耗时推断 stale_base 的确切发生点。

仅首次获准Move且无原Action缓存时，内部首发路径在持久原件后直接执行一次Submit，再查询同原结果；不会在新captured base和首次Submit之间先翻页恢复历史。已有Action缓存、journal重放及崩溃后恢复全部只查询原件；缺缓存保持unknown，不重新签名或发送。此内部状态不能由工具参数选择，旧公开SDK API保留原恢复顺序；优化不保证跨网络／排队的MVCC窗口必然成功。

成功的context及其原件恢复结果包含 `active_goal.content` 的完整 `goal_text`／`soft_constraints`，不裁剪为移动目标列表或界面摘要。`active_goal.source` 绑定同一TaskFence、active_goal_reference、Owner公钥、读取及激活commit；先复用SDK快照的Owner证明、私有目标摘要与激活引用验证，再核对当前context fence。证明缺失／损坏或来源不一致时拒绝或unknown，不返回无证明的目标。目标正文仅进入授权工具结果，不写入用量journal或服务诊断日志；恢复时重新读取并验证原生快照。消费者缺完整目标时须停止业务行动。

原生prefix的canonical Committed与当前私有context可用性是两个状态。原结果查询已证实Committed后，lease过期、私有读取失败或目标证明不可用不覆盖该原终态；返回原operation及correlation，并单独标注 `usable_context=false`、`context_state=unavailable`，不附无证明目标、不创建替代context／nonce。只有私有快照当前仍可验证时才返回 `usable_context=true` 和完整目标；消费者不得用不可用context继续新动作。

可信宿主可用 `dev_test_original_context_inspect_5536` example 检查已有原件：参数仅为私有Executor配置和既有native context引用，unlock仅从可信stdin读取。它读取已有Prepare／Prefix／Action缓存，离线核对原Prepare签名与作用域，并发送同fence的只读TASK_SNAPSHOT及task_fence读取；不调用Prepare、Prefix提交或Move。输出仅固定类别、布尔、摘要和公开commit，不输出私钥／Cookie／目标正文。Transport只能说明该次读取不可用，不能倒推初次Prepare的HTTP原因；启动窗口结束和业务失败须分开记录。

局部验证先覆盖数字用量迁移、获准重放计费、冲突、跨作用域、同context重复移动、持久写失败和丢记录；SDK回归核对截止后不新发prepare／action及不继续poll。实际验收仍须A/B合法最小移动、原operation回执及权威AgentMoved证据、丢响应／重启／不重复效果，不能只看accepted或最终位置。

实际Linux验证使用本项生产源码 `0e0eb8f83dcc8c5f215eefdf836d590775e6a49d`（后续 `083c66c` 仅新增只读诊断）与独立原生修复 `149cf00fc3501bbde1860dba4dc8ae1eeff884f7` 的无trace Runtime/chain binary。原world/genesis/pin不变：A的唯一目标 `[1,0,0]` 由 `action:4` 与canonical `AgentMoved id66 / tick264` 对应；B原轮和B2的stale_base拒绝、B3的过期Prepare unknown原件保留，不重签。经明确授权的B4独立有界轮先验证完整目标/source/fence/usable，再唯一首发Move并故意丢工具回复；重启新session Lookup及同RID/body replay均恢复同原Committed，`action:5`、actorB及原context commitment对应唯一 `AgentMoved id134 / tick640`。累计用量39→47/64，A未再次移动，无B5。权威恢复读取commit位置641与实际执行tick640分列，不以最终位置代签效果；完整证据见PR #5553 comment6690361833。

本地业务适配固定 `57cb089aaf79575f1615120f11411303acd4a653`（#5538）通过真实UID1001的IPC call open+lookup原B4、stdio再次lookup同RID读取同原Committed；UID1002传输拒绝不计费，模型不可读policy/unlock/SDK配置。累计47→50/64，权威AgentMoved仍2条，无新Context/Move/replay。source/build/有限只读RunInput和清理receipt见PR #5554 comment6690887674。此为受控真实进程消费链，真实外部模型仍blocked，未启动模型或付费。
### 可信备份恢复准备（#5537）

operator入口与模型工具分离：`oasis7_dev_test_recovery backup PRIVATE_POLICY NEW_SNAPSHOT`、
`restore SNAPSHOT NEW_PRIVATE_TARGET`、`reauthorize RESTORED_POLICY CANDIDATE PRIVATE_REVIEW`。
快照与目标必须在可信私有目录；不交给模型，不放入公开证据。backup取得同一policy控制锁、
目录锁与各caller累计账本锁；manifest只在有限文件完整复制后落盘。快照只含工具policy/catalog/
累计用量及原操作关联，不包含解锁输入，也不回滚原生世界、身份密钥或SDK当前缓存。
原配置所指的当前native证明仍须存在且通过共同客户端校验，缺失保持unknown。

restore只写新私有目录，先持久restore_pending，再放置已退休旧授权／凭据与不可作为当前余额的
历史账本。旧session属于旧启动epoch，不能恢复；旧grant ID/ref及credential不能被apply/enable复活。
恢复配置要求退休状态文件，缺文件或中断pending时拒绝开放服务。完全恢复的目录不能再次覆盖，
中断pending且snapshot一致时可重试；最早目录准备阶段失败但无marker时换新目标，不猜测继续。

管理员私有review显式确认 `current_identity_and_permissions_checked`、
`effects_and_pending_originals_checked`、`missing_usage_is_unknown` 均为true，代表可信人工核对，
不是自动世界证明或新的recovery authority。candidate必须提供不同测试grant ID/ref及新credential，
保留恢复目录绑定并选择有限max_calls／绝对期限／大小／timeout。然后重启到新启动实例，
经当前同scope权限查询旧原件；新业务调用及同ID恢复仍计入新授权额度，旧快照used不能充当新余额。
历史Context不能作为新Move的可写上下文；缺原件或无读权保持unknown／blocked，不造替代操作。

本项局部自测为canonical `cargo test -p oasis7_client_dev_test_tools --lib dev_test_recovery --locked`。
真实副本演练还须固定source/build、快照源／目标、运行命令、原世界pin、旧用量早于实际消耗的
事实及当前native结果观察。不得只凭模块测试声称实际恢复通过，也不能回滚原世界制造成功证据。

### 本地受限接入准备（#5532）

Trace refs: O7-REQ-7405a6cf-1d2a-4518-8521-013b64ae33c7。父项 #5076；共同入口前置 #5531 固定提交 `03a5c97231f56718f8586a41d74b4dc0494fd2b1`。

本适配仅面向 Linux。可信服务主体保管私有配置与凭据；模型运行在不同 UID 下，只能访问本地工具 socket。管理员固定调用 UID 与 `caller_id` 的映射；模型请求只有 `profile`、`audience`、`method`，未知字段拒绝。内核 `SO_PEERCRED` 先验证 UID，再读取有限请求。

可信代理逐次读取私有配置并核对有效期／撤销，然后向唯一共同服务的私有 socket 转发认证请求。共同服务执行累计准入，代理不单设可重置用量。凭据只存在可信进程内存；模型输出仅重新编码共同 `Response` 的非秘密字段。管理操作不在本地工具集合中。

管理员须准备服务拥有且其他主体不可写的 socket 目录，模型主体只有遍历和连接权限。凭据目录另置 `0700`，配置文件 `0600`。不得把真实凭据置于模型工作目录、参数、环境、工具输出或日志。已有 broker 的同 UID／`0600` 行为不改变。

启动顺序为先启动共同私有服务，再以相同可信 UID 启动本地代理，最后由不同模型 UID 经 CLI／IPC 发出 `capabilities` 请求。模型不得访问启动管理面。模型侧使用 `dev-test-local-call --socket <固定路径>`，只接受无秘密的 LocalRequest；它验证受信祖先和服务内核 peer，并以绝对时限调用。共同 `dev-test-call` 接受含凭据的可信Request，不能替代此模型侧命令。

#### 当前验证边界

2026-11-06 已恢复 Docker 并使用 Linux arm64 / Rust 1.96.0 实际构建。canonical Cargo 参数使用 `--offline --locked -p oasis7_game_client --target aarch64-unknown-linux-gnu`。默认 bfd 链接 lib test 被系统 signal 9 终止；保留缓存并对最终 target 使用 rustc 自带 lld（`cargo rustc ... -- -C link-arg=-B<lld目录> -C link-arg=-fuse-ld=lld`），不是测试通过替代证据。

Linux `dev_test_local_transport` 实际执行 3 passed。`tests/fixtures/dev_test_local_linux.py <Linux CLI路径>` 在 root 可信进程和 UID 1001／1002 模型进程之间实际验证：获准主体取得能力、未获准主体拒绝、当前配置与同边界凭据夹具不可读、用途／版本拒绝、持续滴流按绝对时限退出且重连可用、当前撤销与过期拒绝。夹具仅使用合成材料，需在隔离 Linux 容器以 root 运行；不是实际外部 Agent。

自动回归沿[完整 Game Client support](../ci/ci-tiered-execution.design.md)执行：一次性专用 GitHub-hosted Linux runner 可承担同一隔离环境责任，先构建本次真实 CLI，再使用 `sudo -n timeout --signal=TERM --kill-after=5s 60s python3 crates/oasis7_game_client/tests/fixtures/dev_test_local_linux.py target/debug/oasis7_game_client`。夹具将可执行文件复制到本次 root 拥有的 `/run` 临时目录，使不同 UID 的读取与执行不依赖 checkout 父目录权限；退出、断言失败和可处理的取消信号均回收服务与临时材料。共享 self-hosted 或普通本机不自动提权，本地 Cargo 测试不能代签这份跨 UID 证据。CI 必须保留真实运行结果及失败状态，不能以恢复缓存、编译通过或夹具未执行作通过结论。

请求正文、共同服务调用与响应共用同一个绝对 deadline；已设置拒绝响应的有限写时限。私有配置读取复用 `dev_test_private_config` 的可信祖先、`O_NOFOLLOW` 和同文件描述符检查。macOS 配置读取及持续滴流定向回归通过。

真实 `attached_codex_subagent` 已完成有限只读 A→B→A 和原件查询，具体 source/build 与用量见 PR #5554。该模型会话仍能访问宿主工具，隔离声明为 `instruction_only/source_visible`；UID 强制边界仅覆盖固定工具子进程。自主写入、重启恢复及远程实际消费者分别保留未完验收，不能以只读通过代签。

### 本地账号业务工具接线（#5538）

本地完整业务入口为 `oasis7_dev_test_local_tools`。可信宿主以服务 UID 执行
`serve PUBLIC_SOCKET PRIVATE_POLICY CALLER_UID CALLER_ID`；`PRIVATE_POLICY` 沿用
会话服务配置并指向唯一私有后端 socket，不复制授权、累计额度或原操作账本。
服务 UID 必须不同于模型 UID。公开 socket 的父目录须由服务所有且不可被模型
写入；私有配置及祖先目录沿用共同受信读取检查。每请求重新读取当前配置与认证，
模型输入不能提供凭据、身份或配置路径。后端仍执行唯一业务准入。

准备环境时须核对实际权限而非仅相信创建参数：严格 `umask` 会把请求创建的
0755 目录收窄为 0700。可信宿主应显式设置公开目录权限，并以模型 UID 验证
可穿越、可执行入口及私有材料不可读。后端重启前先确认旧进程已退出，再清理
本服务遗留 socket；仅 socket 文件存在不能证明 ready，须同时核对本轮进程、
新 ready 日志和实际模型 UID 的受限调用。预检调用单独记录、正常计费。
复用 Executor 时保持其原件存储绑定的绝对目录，不以搬移目录替代新操作。
RunInput 应提供公开的单请求时间预算与恢复调用预留，按实际链路预算足够的有限会话寿命及调用额度，包含异步 Context 查询、丢回复、重启后重新 open 与原 Move lookup。不得把仅够首发 Move 的剩余额度当作恢复验收已就绪；已有账本不归零，独立新测试授权须明确身份、范围与有限额度。
RunInput 还应固定宿主可用空间的启动预算及运行停线；容器内余量不能代替
宿主稀疏磁盘的真实余量。到停线时关闭工具入口并停止本轮服务，保留原件，
不得继续运行至存储 I/O 失败后再把环境错误当业务拒绝。

模型进程仅由可信宿主固定命令 `oasis7_dev_test_local_tools stdio APPROVED_SOCKET`，
以受限 UID 运行，并加载正式 Skill 中的 `references/dev-test-accounts.md`。
唯一 MCP 工具为 `dev_test_accounts_call`，闭合开放 accounts/open/close/describe/
task/capabilities/context/move/lookup；操作参数沿用共同 DTO，请求及结果不重写。
stdio 按行接收最多 65536 字节，传输失败不自动重试。根级 ok 不代替世界结果。
已明确 canonical Rejected 的原 Move 可作为新目标明确授权下重新规划的反馈，不能改旧base/nonce或把unknown当拒绝。需要此场景时，可信侧先固定最多决策数和最多成功效果数：第二新Context只在匹配原Move/作用域/correlation的权威拒绝且当前原生fence允许时开放；不从位置未变推定无效果。代理重启不得归零此门禁或预算，缺记录保持unknown并关闭新写。新Goal/新授权必须明确独立范围，不以改场景名规避自测轮数；最后一次仍拒绝后停止，保留未完成义务。
宿主负责操作系统进程隔离；不能让模型同时拥有服务 UID、可变启动参数或任意 shell。

本项局部复现：

```sh
env -u RUSTC_WRAPPER cargo test -p oasis7_client_dev_test_tools --lib dev_test_local_business --locked
env -u RUSTC_WRAPPER cargo clippy -p oasis7_game_client --lib --tests --bins --locked -- -D warnings
# Linux root 隔离夹具：仅合成私有后端，无模型调用或世界请求。
python3 crates/oasis7_game_client/tests/fixtures/dev_test_local_business_linux.py /absolute/path/oasis7_dev_test_local_tools
```

夹具验证不同 UID 拒绝、私有配置不可读、九方法与操作 ID/正文原样传递、
stdio unknown 保留、凭据注入不可从模型覆盖、停用及到期拒绝。后端收到原 Move 请求后断连时，
适配必须返回 unknown 并保留原 RID/session 及 lookup 下一步；只有转发前明确失败
才返回 local_request_denied。每条调用最多转发一次，不自动重建操作。该证据不代签
DA-01～06 的外部模型实玩、真实世界效果、普通重启或故障后原件恢复；这些仍须
在固定运行组合下独立记录。实际模型运行须有当前授权和有限预算，
本入口不得自行启动模型或扩大付费权限。

### 远程只读 MCP 入口（#5533，候选）

在同一可信服务宿主运行 `oasis7_dev_test_remote <private-service-config> <https-origin> <127.0.0.1:port> <max-connections>`。配置沿用共同服务的私有配置；本适配经 `call_service` 转发到唯一 Unix socket，初始化、工具发现和能力调用共享累计用量，不直接调用业务 dispatch。MCP 候选版本固定 2025-11-25，只提供 `dev_test_accounts_capabilities`，账号与写入仍不可用。

TLS 由可信反向代理终止：固定部署 origin，覆盖上游 Host 为该 origin 的 authority，转发 Authorization、Origin、MCP-Protocol-Version；限制路由为 `/mcp`，禁止直接暴露内部 loopback 端口。代理和服务进程均属于可信边界；不能把共享宿主上的任意进程当作隔离的模型。POST 使用 application/json，Accept 包含 application/json 和 text/event-stream；不提供 SSE，GET 返回405。秘密不得进入模型输入或访问日志。适配拒绝重复头、Transfer-Encoding、超限请求及错误 Host/Origin，串行处理，有限连接数后退出。

当前仅本地真实 UDS+HTTP 进程诊断覆盖认证拒绝、错误 Origin、能力调用和共享累计上限；不代表 TLS 部署或真实远程 Agent 验收。实际 Dot connector 版本、秘密保管、获准 HTTPS origin 和 DA 验收尚未核实；禁止据此关闭 #5533 或声明远程支持。候选协议依据 https://modelcontextprotocol.io/specification/2025-11-25/basic/transports 与 server/tools，实际消费者接入后仍需固定实测组合。

### 远程账号业务接线（#5539）

专用入口 `oasis7_dev_test_remote_tools PRIVATE_SESSION_POLICY HTTPS_ORIGIN LOOPBACK_ADDRESS MAX_CONNECTIONS`
继承#5533的固定可信TLS反向代理边界。内部HTTP仅loopback，不能直接暴露；代理须覆盖Host，
固定origin与/mcp路由并原样转发可信连接器的Authorization。模型只获得工具schema，
不获得秘密、私有配置、目标URL选择权或管理入口。服务每连接重新读取共同私有配置，
核对当前凭据／到期／撤销，合法业务调用原样转到唯一私有会话服务；业务服务再次鉴权并统一累计准入。
initialize/ping/discovery/initialized仅认证，不读账号、不单设业务额度；只有合法tools/call进入业务准入。

闭合工具为dev_test_accounts_call及共同九方法；参数受共同ToolRequest/operation DTO核对。
完整目标、约束与source以及原RID/body透明传递；开始转发后的transport错误为unknown，
保留原操作及当前授权下lookup下一步，不自动重发。原会话到期／重启行为及账本规则由共同后端拥有。
远程正式说明见skills/oasis7-play/references/dev-test-remote.md；共用流程精确承接#5538固定8b5d94c的正式参考，
不把本地入口代码作为远程业务前置。

局部验证命令：

```sh
env -u RUSTC_WRAPPER cargo test -p oasis7_client_dev_test_tools --lib dev_test_remote_business --locked
env -u RUSTC_WRAPPER cargo build -p oasis7_client_dev_test_tools --bin oasis7_dev_test_remote_tools --locked
python3 crates/oasis7_game_client/tests/fixtures/dev_test_remote_business_tls.py target/debug/oasis7_dev_test_remote_tools
```

TLS夹具使用本机临时证书、真实HTTPS代理和远程binary、同UID私有合成UDS后端，
不访问真实世界。覆盖九方法／完整目标透明传递、原RID、未认证／来源／秘密参数拒绝、
当前撤销以及后端收包后丢回复unknown，不能代签真实Dot、外部部署、模型或世界写入。
用户选择继续代码和本地验证，真实远程认证／部署／模型仍blocked，不自行启动或扩大权限。

[r1]: #selftest-test-tiers
