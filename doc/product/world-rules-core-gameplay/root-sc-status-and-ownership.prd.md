# 世界规则与核心玩法 — 根成功标准语义归属与状态

## 文档身份

- 所属产品模块：世界规则与玩法系统
- 上位产品 PRD：[`prd.md`](prd.md)
- 生命周期：`active`
- Owner role：`producer_system_designer`
- Last reviewed：2026-11-22
- 专业域权威：[`doc/world-runtime/prd.md`](../../world-runtime/prd.md)、[`doc/p2p/prd.md`](../../p2p/prd.md)、[`doc/game/prd.md`](../../game/prd.md)、[`doc/world-simulator/prd.md`](../../world-simulator/prd.md)
- 结构裁剪：理由：本文按 #6507 专项承接根 PRD `SC-1` 至 `SC-34` 的主责组合映射与独立状态卡，不重复抄录上位根 PRD 体验叙事；范围：仅覆盖本专题既有根成功标准映射表与独立范围状态卡；风险：阅读单条状态卡时若脱离原 SC 适用条件易误判完成度，故各卡均回链上位 `prd.md#sc-*` 并保留剩余范围；映射：[玩家体验与决策归属](#71-全部-sc-的主责与组合关系)、[验收与证据状态卡](#72-既存根独立范围的状态卡)。

本文按 #6507 原样承接根 PRD [`prd.md`](prd.md) 原第 7 节（根成功标准的语义归属与状态），保留全部既有 REQ/SC/AC 锚点、Trace ID 与验收边界。

## 设计适用性与生命周期闭合

- 设计判定：`simple-topic-exemption`（`PRD-only-sufficient`）。
- 设计适用性理由：本专题 PRD 按 #6507 从根 PRD [`prd.md`](prd.md) 拆出承载既有根成功标准/节点经济合同的逐项接收与状态摘要，不新增独立交互稿；对应专业系统设计与验证义务仍由各配对专业 `*.design.md` 承接。

## 7. 根成功标准的语义归属与状态

本节只为既有 SC-1 至 SC-34 补充追踪，不增删产品承诺。§1–5 的原文、适用条件及 §5.1 的专业 owner、证据和测试层级继续有效。组合要求复用既有叶子的唯一 Trace；同义的预览/漂移/幂等/恢复/多入口条件不因出现在多个 SC 而另发身份。只有未被现有叶子拥有的独立范围在 §7.2 声明一次 Trace；其验收仍是原 SC 中对应条件，不另造一套 AC。

SC-25 的 capability/cutover/五类旧工作补充条款在排版上紧随 SC-26，语义仍归属工厂能力生命周期；不能当作首局叶子已覆盖它们。映射不等于设计、实现或组合验收完成。状态只对所列范围成立，不能用一个局部 green 代签其他义务或整个 SC。

### 7.1 全部 SC 的主责与组合关系

| 原成功标准 | 复用的既有要求 | 根独立范围与组合验收 |
| --- | --- | --- |
| [SC-1](prd.md#sc-1) | [REQ-FIRST-INDUSTRIAL-001](first-session-and-continuation.prd.md#req-first-industrial-001)（Trace refs: O7-REQ-68214dc7-c00b-4c0d-8c3b-c1c24fb52502）；[REQ-FIRST-INDUSTRIAL-007](first-session-and-continuation.prd.md#req-first-industrial-007)（Trace refs: O7-REQ-df0617cf-2ab6-40ca-934b-f050d6a66812）；[REQ-WR-PE-001](playability-evidence-and-claim-boundaries.prd.md#req-wr-pe-001)（Trace refs: O7-REQ-d2b0b0b0-51b3-4dc6-a6a5-de4c1a3ac4f3） | 组合验收：按原 SC 的完整适用条件核对所列主责义务，不新造概括性身份；当前各叶子状态分别成立，不加总为完成。 首局/后引导/跨阶段概述及专业总纲继续适用，工业样本不外推所有场景。 |
| [SC-2](prd.md#sc-2) | [REQ-FIRST-INDUSTRIAL-004](first-session-and-continuation.prd.md#req-first-industrial-004)（Trace refs: O7-REQ-81c0bc21-36ef-400d-9398-31859b9a08b2）；[REQ-WR-IA-001](indirect-control-agency-and-continuation.prd.md#req-wr-ia-001)（Trace refs: O7-REQ-e3193bfb-799b-4a55-bb9d-c7fa59e90185） | 组合验收：按原 SC 的完整适用条件核对所列主责义务，不新造概括性身份；当前各叶子状态分别成立，不加总为完成。 首局/后引导/跨阶段概述及专业总纲继续适用，工业样本不外推所有场景。 |
| [SC-3](prd.md#sc-3) | [REQ-FIRST-INDUSTRIAL-008](first-session-and-continuation.prd.md#req-first-industrial-008)（Trace refs: O7-REQ-757636b1-c9e9-4e7a-97d1-460de105daf3）；[REQ-WR-MW-001](mature-world-progression.prd.md#req-wr-mw-001)（Trace refs: O7-REQ-bc53557b-b03d-465f-a11d-3b3a33ae29ce） | 组合验收：按原 SC 的完整适用条件核对所列主责义务，不新造概括性身份；当前各叶子状态分别成立，不加总为完成。 首局/后引导/跨阶段概述及专业总纲继续适用，工业样本不外推所有场景。 |
| [SC-4](prd.md#sc-4) | 没有将相邻叶子身份扩大为本条全部义务。 | 追踪验收判据：要求到专业 PRD-ID 与真实证据可回链，由 §5.1 owner 负责；不是新增玩法功能。 |
| [SC-5](prd.md#sc-5) | [REQ-WR-IA-001](indirect-control-agency-and-continuation.prd.md#req-wr-ia-001)（Trace refs: O7-REQ-e3193bfb-799b-4a55-bb9d-c7fa59e90185）；[REQ-WR-IA-003](indirect-control-agency-and-continuation.prd.md#req-wr-ia-003)（Trace refs: O7-REQ-b38abaf7-824d-47b7-a954-bcdb57897376） | [canonical 替代比较](#root-sc5-altcompare)；[替代的明确授权与无效果预览](#root-sc5-altauth)；[替代失效与单次结果](#root-sc5-altrepeat)。其余通用重复、恢复和入口条件复用左列/原 SC，不重复分配身份。 |
| [SC-6](prd.md#sc-6) | [REQ-WR-IA-001](indirect-control-agency-and-continuation.prd.md#req-wr-ia-001)（Trace refs: O7-REQ-e3193bfb-799b-4a55-bb9d-c7fa59e90185）；[REQ-WR-IA-002](indirect-control-agency-and-continuation.prd.md#req-wr-ia-002)（Trace refs: O7-REQ-ebb0248c-1dca-4d58-a283-8d198fb6cf63）；[REQ-WR-IA-003](indirect-control-agency-and-continuation.prd.md#req-wr-ia-003)（Trace refs: O7-REQ-b38abaf7-824d-47b7-a954-bcdb57897376）；[REQ-WR-PE-002](playability-evidence-and-claim-boundaries.prd.md#req-wr-pe-002)（Trace refs: O7-REQ-1a903b9b-03df-4ae2-86f2-2a767affc9c1） | 组合验收：按原 SC 的完整适用条件核对所列主责义务，不新造概括性身份；当前各叶子状态分别成立，不加总为完成。 |
| [SC-7](prd.md#sc-7) | 没有将相邻叶子身份扩大为本条全部义务。 | [持续的单一权威时间线](#root-sc7-time)；[跨粒度物理真值一致](#root-sc7-scale)。其余通用重复、恢复和入口条件复用左列/原 SC，不重复分配身份。 |
| [SC-8](prd.md#sc-8) | 没有将相邻叶子身份扩大为本条全部义务。 | [Data 授权的可读预览](#root-sc8-dataread)；[Data 中途失效与合法结算](#root-sc8-datacommit)；[Data 重试与历史 provenance](#root-sc8-datareplay)。其余通用重复、恢复和入口条件复用左列/原 SC，不重复分配身份。 |
| [SC-9](prd.md#sc-9) | [REQ-WR-MW-001](mature-world-progression.prd.md#req-wr-mw-001)（Trace refs: O7-REQ-bc53557b-b03d-465f-a11d-3b3a33ae29ce）；[REQ-WR-MW-002](mature-world-progression.prd.md#req-wr-mw-002)（Trace refs: O7-REQ-5d55db85-0a00-4354-af2a-37c9f8d5b182）；[REQ-WR-MW-004](mature-world-progression.prd.md#req-wr-mw-004)（Trace refs: O7-REQ-33e8fa74-7e9d-45ae-82e9-93274f84f026） | 组合验收：按原 SC 的完整适用条件核对所列主责义务，不新造概括性身份；当前各叶子状态分别成立，不加总为完成。 |
| [SC-10](prd.md#sc-10) | [REQ-WR-MW-001](mature-world-progression.prd.md#req-wr-mw-001)（Trace refs: O7-REQ-bc53557b-b03d-465f-a11d-3b3a33ae29ce）；[REQ-WR-PE-001](playability-evidence-and-claim-boundaries.prd.md#req-wr-pe-001)（Trace refs: O7-REQ-d2b0b0b0-51b3-4dc6-a6a5-de4c1a3ac4f3）；[REQ-FIRST-INDUSTRIAL-008](first-session-and-continuation.prd.md#req-first-industrial-008)（Trace refs: O7-REQ-757636b1-c9e9-4e7a-97d1-460de105daf3） | 组合验收：按原 SC 的完整适用条件核对所列主责义务，不新造概括性身份；当前各叶子状态分别成立，不加总为完成。 |
| [SC-11](prd.md#sc-11) | [REQ-FIRST-BRANCH-001](first-session-and-continuation.prd.md#req-first-branch-001)（Trace refs: O7-REQ-4c622b94-22bd-4559-9595-6b134bdc00b1）；[REQ-FIRST-BRANCH-002](first-session-and-continuation.prd.md#req-first-branch-002)（Trace refs: O7-REQ-2e82fef6-bbb5-43b6-a7d0-833905e8e8a3）；[REQ-WR-IA-002](indirect-control-agency-and-continuation.prd.md#req-wr-ia-002)（Trace refs: O7-REQ-ebb0248c-1dca-4d58-a283-8d198fb6cf63） | 组合验收：按原 SC 的完整适用条件核对所列主责义务，不新造概括性身份；当前各叶子状态分别成立，不加总为完成。 首局/后引导/跨阶段概述及专业总纲继续适用，工业样本不外推所有场景。 |
| [SC-12](prd.md#sc-12) | [REQ-WR-IA-002](indirect-control-agency-and-continuation.prd.md#req-wr-ia-002)（Trace refs: O7-REQ-ebb0248c-1dca-4d58-a283-8d198fb6cf63） | [普通成长不要求持续在线](#root-sc12-session)；[高风险响应与授权恢复可读](#root-sc12-window)。其余通用重复、恢复和入口条件复用左列/原 SC，不重复分配身份。 |
| [SC-13](prd.md#sc-13) | [REQ-WR-CC-001](chartered-conflict-soft-seasons-and-recovery.prd.md#req-wr-cc-001)（Trace refs: O7-REQ-2e68a48f-4a44-4135-9268-e17c6f32d0b3）；[REQ-WR-CC-002](chartered-conflict-soft-seasons-and-recovery.prd.md#req-wr-cc-002)（Trace refs: O7-REQ-19ea1035-2d0a-43fc-a3a8-b0309030273c）；[REQ-WR-CC-003](chartered-conflict-soft-seasons-and-recovery.prd.md#req-wr-cc-003)（Trace refs: O7-REQ-eedaa5cf-e91e-48df-9c33-158774b40168）；[REQ-WR-CC-004](chartered-conflict-soft-seasons-and-recovery.prd.md#req-wr-cc-004)（Trace refs: O7-REQ-a2b47612-d2c2-4331-811e-58a61366b64d）；[REQ-WR-CC-005](chartered-conflict-soft-seasons-and-recovery.prd.md#req-wr-cc-005)（Trace refs: O7-REQ-ce9fbace-7fc6-4973-8bcf-8b58e11b3339） | 组合验收：按原 SC 的完整适用条件核对所列主责义务，不新造概括性身份；当前各叶子状态分别成立，不加总为完成。 |
| [SC-14](prd.md#sc-14) | [REQ-WR-CR-001](communication-contracts-reputation-and-rd-continuity.prd.md#req-wr-cr-001)（Trace refs: O7-REQ-16ef3247-1587-4cd8-84ab-03a9bb18a17f）；[REQ-WR-CR-002](communication-contracts-reputation-and-rd-continuity.prd.md#req-wr-cr-002)（Trace refs: O7-REQ-805fc92a-bbcb-4e77-b2d8-e40105522a0d）；[REQ-WR-CR-003](communication-contracts-reputation-and-rd-continuity.prd.md#req-wr-cr-003)（Trace refs: O7-REQ-5197cd23-8409-4cea-860a-96d2048c7905） | 组合验收：按原 SC 的完整适用条件核对所列主责义务，不新造概括性身份；当前各叶子状态分别成立，不加总为完成。 |
| [SC-15](prd.md#sc-15) | [REQ-WR-OC-001](organization-continuity-dissolution-and-dormancy-protection.prd.md#req-wr-oc-001)（Trace refs: O7-REQ-366c9e94-4bd6-41f8-93dd-8d87f163f21a）；[REQ-WR-OC-002](organization-continuity-dissolution-and-dormancy-protection.prd.md#req-wr-oc-002)（Trace refs: O7-REQ-6e6d890d-c94d-4b43-9947-bfccf2f066e3）；[REQ-WR-OC-003](organization-continuity-dissolution-and-dormancy-protection.prd.md#req-wr-oc-003)（Trace refs: O7-REQ-b59a4fa5-9b5f-4119-abf6-7c0f2b4f4268） | 组合验收：按原 SC 的完整适用条件核对所列主责义务，不新造概括性身份；当前各叶子状态分别成立，不加总为完成。 |
| [SC-16](prd.md#sc-16) | [REQ-WR-IA-001](indirect-control-agency-and-continuation.prd.md#req-wr-ia-001)（Trace refs: O7-REQ-e3193bfb-799b-4a55-bb9d-c7fa59e90185）；[REQ-FIRST-INDUSTRIAL-005](first-session-and-continuation.prd.md#req-first-industrial-005)（Trace refs: O7-REQ-9a0630f6-b261-420b-85a1-1dd426cf3b48）；[REQ-WR-AOS-001](agent-ownership-and-stewardship.prd.md#req-wr-aos-001)（Trace refs: O7-REQ-612f4d3d-e831-48f9-9dfc-f0844690e6cf）；[REQ-WR-AOS-002](agent-ownership-and-stewardship.prd.md#req-wr-aos-002)（Trace refs: O7-REQ-8b94a27c-bbae-4349-94c1-f1f40f46e287）；[REQ-WR-CR-001](communication-contracts-reputation-and-rd-continuity.prd.md#req-wr-cr-001)（Trace refs: O7-REQ-16ef3247-1587-4cd8-84ab-03a9bb18a17f）；[REQ-SC31-006](industrial-demand-goals-and-settlement.prd.md#req-sc31-006)（Trace refs: O7-REQ-544d08be-9d56-4106-bd80-89c46786bfdf） | [通用 pending 不取得资源或生产顺位](#root-sc16-pending)；[报价余额与运行保障分离](#root-sc16-runway)。领域承诺、合同和需求漂移特例继续复用左列；通用接受/结算表达、重验和幂等不另发身份。 |
| [SC-17](prd.md#sc-17) | [REQ-WR-GCB-001](governed-common-decisions-and-constitutional-boundaries.prd.md#req-wr-gcb-001)（Trace refs: O7-REQ-f282f0ef-655c-4e41-a1b6-fa37482d663b）；[REQ-WR-GCB-002](governed-common-decisions-and-constitutional-boundaries.prd.md#req-wr-gcb-002)（Trace refs: O7-REQ-79b6687e-3b8c-42a3-a266-df4d191fec06）；[REQ-WR-GCB-003](governed-common-decisions-and-constitutional-boundaries.prd.md#req-wr-gcb-003)（Trace refs: O7-REQ-4f6597ff-8e34-4d12-bb60-060df0e09595）；[REQ-WR-GCB-004](governed-common-decisions-and-constitutional-boundaries.prd.md#req-wr-gcb-004)（Trace refs: O7-REQ-b584b2ab-bc38-43a1-a8fd-1b89dc3d20cd）；[REQ-WR-GCB-005](governed-common-decisions-and-constitutional-boundaries.prd.md#req-wr-gcb-005)（Trace refs: O7-REQ-4b64b7c5-9819-4932-a1ad-3cdb09fa82e5）；[REQ-WR-GCB-006](governed-common-decisions-and-constitutional-boundaries.prd.md#req-wr-gcb-006)（Trace refs: O7-REQ-c3d848a8-0668-408a-99ca-ef08a7c64be8） | 组合验收：按原 SC 的完整适用条件核对所列主责义务，不新造概括性身份；当前各叶子状态分别成立，不加总为完成。 |
| [SC-18](prd.md#sc-18) | [REQ-WR-GR-001](governed-regional-capabilities-and-extensions.prd.md#req-wr-gr-001)（Trace refs: O7-REQ-d34e2dec-9ad4-44a8-9ba7-7931956e39b8）；[REQ-WR-GR-002](governed-regional-capabilities-and-extensions.prd.md#req-wr-gr-002)（Trace refs: O7-REQ-ce8c31b1-5294-4acd-a65f-2012bcbef911）；[REQ-WR-GR-003](governed-regional-capabilities-and-extensions.prd.md#req-wr-gr-003)（Trace refs: O7-REQ-ac12295b-63a5-4440-9924-deaedafd7965） | 组合验收：按原 SC 的完整适用条件核对所列主责义务，不新造概括性身份；当前各叶子状态分别成立，不加总为完成。 |
| [SC-19](prd.md#sc-19) | [REQ-WR-CC-003](chartered-conflict-soft-seasons-and-recovery.prd.md#req-wr-cc-003)（Trace refs: O7-REQ-eedaa5cf-e91e-48df-9c33-158774b40168）；[REQ-WR-GCB-006](governed-common-decisions-and-constitutional-boundaries.prd.md#req-wr-gcb-006)（Trace refs: O7-REQ-c3d848a8-0668-408a-99ca-ef08a7c64be8） | 复用 CC-003 的 [AC-6](chartered-conflict-soft-seasons-and-recovery.prd.md#ac-6)（containment、禁止 reset/历史重写/选择性 bailout）与 [AC-7](chartered-conflict-soft-seasons-and-recovery.prd.md#ac-7)（恢复结果与下一步），并保留 GCB-006 的高影响动作边界；不另发危机身份。 |
| [SC-20](prd.md#sc-20) | [REQ-FIRST-INDUSTRIAL-005](first-session-and-continuation.prd.md#req-first-industrial-005)（Trace refs: O7-REQ-9a0630f6-b261-420b-85a1-1dd426cf3b48） | [工业任务的投入与结果处置](#root-sc20-jobdispose)；[工业任务续接与因果换向](#root-sc20-jobcontinue)。其余通用重复、恢复和入口条件复用左列/原 SC，不重复分配身份。 |
| [SC-21](prd.md#sc-21) | [REQ-FIRST-INDUSTRIAL-003](first-session-and-continuation.prd.md#req-first-industrial-003)（Trace refs: O7-REQ-d4944a59-ccf3-4f96-95ac-45c0ca50cf51）；[REQ-SC31-002](industrial-demand-goals-and-settlement.prd.md#req-sc31-002)（Trace refs: O7-REQ-3c8dcb96-cb2b-4ec8-824a-5cb50b75f060）；[REQ-SC31-003](industrial-demand-goals-and-settlement.prd.md#req-sc31-003)（Trace refs: O7-REQ-ebb96559-33a9-4029-af82-a709c71225e0）；[REQ-SC31-004](industrial-demand-goals-and-settlement.prd.md#req-sc31-004)（Trace refs: O7-REQ-32d009e3-a57c-4994-8876-4cbc7517b2a3） | [批次适用与已到达输入](#root-sc21-batch)；[多输入 join 与 partial kit](#root-sc21-join)；[共享容量公平分配与重评](#root-sc21-capacity)；[端到端 service window](#root-sc21-service)；[冻结计划与实际诊断归因](#root-sc21-diagnostic)；[合法执行单位与 partial recipe](#root-sc21-quantum)；[同 cycle 多输出原子结算](#root-sc21-fanout)；[有限缓冲与背压](#root-sc21-backpressure)；[工业 cutover 的旧工作处置](#root-sc21-cutover)；[有限终端账本与失效处置](#root-sc21-terminal)。其余通用重复、恢复和入口条件复用左列/原 SC，不重复分配身份。 source/refinement→handoff 的既有准备义务复用 FIRST-INDUSTRIAL-003；跨阶段组合仍须全部满足。 |
| [SC-22](prd.md#sc-22) | 没有将相邻叶子身份扩大为本条全部义务。 | [维护与停机的受支持选择](#root-sc22-maintchoice)；[维护 unknown 的提交边界](#root-sc22-maintunknown)。其余通用重复、恢复和入口条件复用左列/原 SC，不重复分配身份。 |
| [SC-23](prd.md#sc-23) | [REQ-FIRST-INDUSTRIAL-002](first-session-and-continuation.prd.md#req-first-industrial-002)（Trace refs: O7-REQ-b99516b0-4b36-4aa1-84e4-efc07837cd95）；[REQ-FIRST-INDUSTRIAL-005](first-session-and-continuation.prd.md#req-first-industrial-005)（Trace refs: O7-REQ-9a0630f6-b261-420b-85a1-1dd426cf3b48） | [建设报价身份与承诺包](#root-sc23-buildquote)；[四类建设 power mode 边界](#root-sc23-buildpower)。其余通用重复、恢复和入口条件复用左列/原 SC，不重复分配身份。 |
| [SC-24](prd.md#sc-24) | [REQ-FIRST-INDUSTRIAL-005](first-session-and-continuation.prd.md#req-first-industrial-005)（Trace refs: O7-REQ-9a0630f6-b261-420b-85a1-1dd426cf3b48） | [六状态配方准入](#root-sc24-recipestate)；[任务不可变配方版本与绑定](#root-sc24-recipeversion)；[配方生命周期六类工作处置](#root-sc24-recipedispose)。其余通用重复、恢复和入口条件复用左列/原 SC，不重复分配身份。 |
| [SC-25](prd.md#sc-25) | 没有将相邻叶子身份扩大为本条全部义务。 | [已建成工厂能力选择](#root-sc25-factorychoice)；[工业任务续接与因果换向](#root-sc20-jobcontinue) + [工业 cutover 的旧工作处置](#root-sc21-cutover)（组合复用，未新发工厂 cutover 身份）；[五类存量工作合法处置](#root-sc25-factorydispose)；[工厂状态与单次变更](#root-sc25-factorystate)。其余通用重复、恢复和入口条件复用左列/原 SC，不重复分配身份。 |
| [SC-26](prd.md#sc-26) | [REQ-FIRST-INDUSTRIAL-001](first-session-and-continuation.prd.md#req-first-industrial-001)（Trace refs: O7-REQ-68214dc7-c00b-4c0d-8c3b-c1c24fb52502）；[REQ-FIRST-INDUSTRIAL-002](first-session-and-continuation.prd.md#req-first-industrial-002)（Trace refs: O7-REQ-b99516b0-4b36-4aa1-84e4-efc07837cd95）；[REQ-FIRST-INDUSTRIAL-003](first-session-and-continuation.prd.md#req-first-industrial-003)（Trace refs: O7-REQ-d4944a59-ccf3-4f96-95ac-45c0ca50cf51）；[REQ-FIRST-INDUSTRIAL-004](first-session-and-continuation.prd.md#req-first-industrial-004)（Trace refs: O7-REQ-81c0bc21-36ef-400d-9398-31859b9a08b2）；[REQ-FIRST-INDUSTRIAL-005](first-session-and-continuation.prd.md#req-first-industrial-005)（Trace refs: O7-REQ-9a0630f6-b261-420b-85a1-1dd426cf3b48）；[REQ-FIRST-INDUSTRIAL-006](first-session-and-continuation.prd.md#req-first-industrial-006)（Trace refs: O7-REQ-d0041aa9-1dfb-46a0-95e0-67417b39bfa3）；[REQ-FIRST-INDUSTRIAL-007](first-session-and-continuation.prd.md#req-first-industrial-007)（Trace refs: O7-REQ-df0617cf-2ab6-40ca-934b-f050d6a66812）；[REQ-FIRST-INDUSTRIAL-008](first-session-and-continuation.prd.md#req-first-industrial-008)（Trace refs: O7-REQ-757636b1-c9e9-4e7a-97d1-460de105daf3） | 组合验收：按原 SC 的完整适用条件核对所列主责义务，不新造概括性身份；当前各叶子状态分别成立，不加总为完成。 |
| [SC-27](prd.md#sc-27) | [REQ-FIRST-INDUSTRIAL-001](first-session-and-continuation.prd.md#req-first-industrial-001)（Trace refs: O7-REQ-68214dc7-c00b-4c0d-8c3b-c1c24fb52502）；[REQ-FIRST-INDUSTRIAL-005](first-session-and-continuation.prd.md#req-first-industrial-005)（Trace refs: O7-REQ-9a0630f6-b261-420b-85a1-1dd426cf3b48） | [同快照配方候选发现](#root-sc27-discover)。其余通用重复、恢复和入口条件复用左列/原 SC，不重复分配身份。 |
| [SC-28](prd.md#sc-28) | [REQ-FIRST-INDUSTRIAL-002](first-session-and-continuation.prd.md#req-first-industrial-002)（Trace refs: O7-REQ-b99516b0-4b36-4aa1-84e4-efc07837cd95）；[REQ-FIRST-INDUSTRIAL-004](first-session-and-continuation.prd.md#req-first-industrial-004)（Trace refs: O7-REQ-81c0bc21-36ef-400d-9398-31859b9a08b2）；[REQ-FIRST-INDUSTRIAL-005](first-session-and-continuation.prd.md#req-first-industrial-005)（Trace refs: O7-REQ-9a0630f6-b261-420b-85a1-1dd426cf3b48）；[REQ-WR-PE-002](playability-evidence-and-claim-boundaries.prd.md#req-wr-pe-002)（Trace refs: O7-REQ-1a903b9b-03df-4ae2-86f2-2a767affc9c1）；[REQ-WR-PE-003](playability-evidence-and-claim-boundaries.prd.md#req-wr-pe-003)（Trace refs: O7-REQ-bacdddac-0615-4447-9242-0145c1cc4e07） | [完整代表性执行档案](#root-sc28-profile)。其余通用重复、恢复和入口条件复用左列/原 SC，不重复分配身份。 原 deterministic fixture 及正负情境为组合验收，未新发“测试样本功能”身份。 |
| [SC-29](prd.md#sc-29) | 没有将相邻叶子身份扩大为本条全部义务。 | [同目标双站点比较](#root-sc29-sitecompare)；[advisory topology 与建造前置分离](#root-sc29-siteadvisory)。其余通用重复、恢复和入口条件复用左列/原 SC，不重复分配身份。 因果换站点及五类旧工作还须满足本根的工业续接、能力cutover/存量保护；不因重连而绕过。 |
| [SC-30](prd.md#sc-30) | 没有将相邻叶子身份扩大为本条全部义务。 | [合法替代与 no_legal_substitute](#root-sc30-subchoice)；[替代决定与实际 conversion 分离](#root-sc30-subsettle)；[替代因果与防套利](#root-sc30-subcause)。其余通用重复、恢复和入口条件复用左列/原 SC，不重复分配身份。 |
| [SC-31](prd.md#sc-31) | [REQ-SC31-001](industrial-demand-goals-and-settlement.prd.md#req-sc31-001)（Trace refs: O7-REQ-bfd4b2f4-6b21-4c4a-961d-387b220e762f）；[REQ-SC31-002](industrial-demand-goals-and-settlement.prd.md#req-sc31-002)（Trace refs: O7-REQ-3c8dcb96-cb2b-4ec8-824a-5cb50b75f060）；[REQ-SC31-003](industrial-demand-goals-and-settlement.prd.md#req-sc31-003)（Trace refs: O7-REQ-ebb96559-33a9-4029-af82-a709c71225e0）；[REQ-SC31-004](industrial-demand-goals-and-settlement.prd.md#req-sc31-004)（Trace refs: O7-REQ-32d009e3-a57c-4994-8876-4cbc7517b2a3）；[REQ-SC31-005](industrial-demand-goals-and-settlement.prd.md#req-sc31-005)（Trace refs: O7-REQ-62129528-2238-4733-8b8e-d226dc40943d）；[REQ-SC31-006](industrial-demand-goals-and-settlement.prd.md#req-sc31-006)（Trace refs: O7-REQ-544d08be-9d56-4106-bd80-89c46786bfdf）；[REQ-SC31-007](industrial-demand-goals-and-settlement.prd.md#req-sc31-007)（Trace refs: O7-REQ-1e60706a-d6b6-43e8-b3f9-86af391700fd）；[REQ-SC31-008](industrial-demand-goals-and-settlement.prd.md#req-sc31-008)（Trace refs: O7-REQ-34f477af-5903-48fd-8889-ceb8b1028ef3）；[REQ-SC31-009](industrial-demand-goals-and-settlement.prd.md#req-sc31-009)（Trace refs: O7-REQ-7737ac31-a377-46ec-b912-9aadc0ac7fd2） | 组合验收：按原 SC 的完整适用条件核对所列主责义务，不新造概括性身份；当前各叶子状态分别成立，不加总为完成。 |
| [SC-32](prd.md#sc-32) | 没有将相邻叶子身份扩大为本条全部义务。 | [native 制度互斥分类与冻结](#root-sc32-institution)；[唯一治理批准的制度试点](#root-sc32-pilot)；[owner-bound budget 玩家读面](#root-sc32-budgetread)；[预算与世界效果原子单次提交](#root-sc32-budgetcommit)。其余通用重复、恢复和入口条件复用左列/原 SC，不重复分配身份。 |
| [SC-33](prd.md#sc-33) | [REQ-WR-PE-002](playability-evidence-and-claim-boundaries.prd.md#req-wr-pe-002)（Trace refs: O7-REQ-1a903b9b-03df-4ae2-86f2-2a767affc9c1）；[REQ-WR-PE-003](playability-evidence-and-claim-boundaries.prd.md#req-wr-pe-003)（Trace refs: O7-REQ-bacdddac-0615-4447-9242-0145c1cc4e07） | [可选外部性 profile 与 legacy 边界](#root-sc33-extscope)；[外部性处置与其他事实隔离](#root-sc33-extdispose)。其余通用重复、恢复和入口条件复用左列/原 SC，不重复分配身份。 |
| [SC-34](prd.md#sc-34) | [REQ-WR-GCB-001](governed-common-decisions-and-constitutional-boundaries.prd.md#req-wr-gcb-001)（Trace refs: O7-REQ-f282f0ef-655c-4e41-a1b6-fa37482d663b）；[REQ-WR-GCB-002](governed-common-decisions-and-constitutional-boundaries.prd.md#req-wr-gcb-002)（Trace refs: O7-REQ-79b6687e-3b8c-42a3-a266-df4d191fec06）；[REQ-WR-GCB-003](governed-common-decisions-and-constitutional-boundaries.prd.md#req-wr-gcb-003)（Trace refs: O7-REQ-4f6597ff-8e34-4d12-bb60-060df0e09595）；[REQ-WR-GCB-006](governed-common-decisions-and-constitutional-boundaries.prd.md#req-wr-gcb-006)（Trace refs: O7-REQ-c3d848a8-0668-408a-99ca-ef08a7c64be8）；[REQ-WR-ES-003](market-normal-state-and-emergency-supply.prd.md#req-wr-es-003)（Trace refs: O7-REQ-51922b18-cc1e-4894-9c12-66c0a6def6d1）；[REQ-WR-ES-004](market-normal-state-and-emergency-supply.prd.md#req-wr-es-004)（Trace refs: O7-REQ-c17942de-f8ae-44fe-8525-88560dccf0a3）；[REQ-WR-MW-005](mature-world-progression.prd.md#req-wr-mw-005)（Trace refs: O7-REQ-65c69f9e-3752-4b41-b2de-ed99092994e5）；[REQ-WR-PE-002](playability-evidence-and-claim-boundaries.prd.md#req-wr-pe-002)（Trace refs: O7-REQ-1a903b9b-03df-4ae2-86f2-2a767affc9c1）；[REQ-WR-PE-003](playability-evidence-and-claim-boundaries.prd.md#req-wr-pe-003)（Trace refs: O7-REQ-bacdddac-0615-4447-9242-0145c1cc4e07）；[REQ-ENTRY-CANDIDATE-001](../player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-candidate-001)（Trace refs: O7-REQ-6b906d19-8858-4b62-9526-5952cfc9ad8b）；[REQ-ENTRY-CLAIM-001](../player-entry-distribution/release-communications-and-public-claims.prd.md#req-entry-claim-001)（Trace refs: O7-REQ-e20ed8c7-6f8d-400a-a883-57b2e772acff）；[REQ-ENTRY-CLAIM-003](../player-entry-distribution/release-communications-and-public-claims.prd.md#req-entry-claim-003)（Trace refs: O7-REQ-f9218cff-4a0e-4a40-8a2f-133d9c824385） | 组合验收：按原 SC 的完整适用条件核对所列主责义务，不新造概括性身份；当前各叶子状态分别成立，不加总为完成。 原 AR-4、MW-10/MW-12 为组合来源；公开claim服从 entry 主责和同候选专业证据。 |

### 7.2 既存根独立范围的状态卡

以下状态仅反映实际核定深度。`未核实` 不等于 `未设计` 或 `未实现`，更不是技术豁免。相关专业 PRD、架构导航或目标合同的存在不单独证明设计已覆盖；专业 owner 后续补具体方案或核定既有精确双向承接时再更新对应状态。真实执行和组合验收另有固定候选/环境证据。

> **本节状态卡共同设计核对说明与审读基线：**
> - **共同设计核对 A（Runtime 事务与预览边界）：** 已核对 [Runtime 事务模型](../../world-runtime/design.md#621-explicit-transaction-and-typed-delta-model)、[处置与幂等](../../world-runtime/design.md#622-disposition-and-idempotency-contract)与 [M4 预览到承诺](../../world-simulator/m4/industrial-resource-flow-contract.design.md#64-预览到承诺的关联)；通用事务与报价机制不自动构成跨粒度或 purpose/scope 玩家结果的精确承接。
> - **共同设计核对 B（M4 工业报价与恢复边界）：** 已核对 [M4 工业设计 §6](../../world-simulator/m4/industrial-resource-flow-contract.design.md#industrial-quote-calculation-design)、[方案绑定](../../world-simulator/m4/industrial-resource-flow-contract.design.md#starter-quote-submit-binding)与[恢复映射](../../world-simulator/m4/industrial-resource-flow-contract.design.md#request-outcome-observation-separation)（未直接锚定对应 root SC）。
> - **共同静态审读基线：**
>   - `8a9d6b78` 基线（2026-10-17）：固定 `main` `8a9d6b78c6fc94f1676cb29537c7af97665c3d0d` 逐 Git blob 校验（相对 `e27f4d9` 业务源码无变化，不含 `#4865` 未合入代码，已读完整 SC-5/SC-32 与 §5.1 适用条件；仅静态审读环境，未运行模型、Runtime、业务测试或部署验收，测试源码不标 PASS）。
>   - `8bbce1b1 / PR #4844` 基线（2026-10-17）：实现源码固定 `main` `8bbce1b1252a98366ba3dfa8abb3f46c881e2375`，需求候选固定 PR #4844 `278eab5ead2a5fceb67a0e27a38303bbb3a1459d`（148 份来源逐 Git blob 核对、250/250 runtime 与 37 内置 producer 同版，或与前轮 `e90829da59bb8a064820d4e4ce3688018a351fb8` 逐 blob 复验一致；仅只读静态审读环境，未执行业务/GUI/模型运行或部署验收）。
>   - `3c0a31a6` 系列基线（2026-10-17）：需求、设计与静态源码固定 `3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9`（含与 `0ec10379419b0aaedb9d16157b81c92f4e6e3495` 或 `main` `bab8990cef3b42fe5a0a5538b5dd0c80ca3b19f5` / 文档叠加 `aca7acec18d23ebc1d6ac444d7fdf4630380b389` 的逐 Git blob 核对；仅静态审读环境，未把旧引用重标为当前运行证据，未执行业务运行或 GUI 实测验收）。

<a id="root-sc5-altcompare"></a>
#### 功能状态卡：canonical 替代比较

Trace ID: O7-REQ-d76b49a6-01a7-46db-968b-23bfd35fc295

- 主责范围：仅 [SC-5](prd.md#sc-5) 的“未支持细粒度请求的单个或多个安全 canonical 候选必须可比较目标/范围、成本、风险、后果、可撤回性与推荐理由；没有安全替代时停止”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：已覆盖
- 实现状态：未实现
- 系统设计依据：2026-10-19 设计核对：[原请求与候选](../../world-runtime/runtime/safe-canonical-alternative-confirmation.design.md#alternative-candidates)。专题 §2.1 与 §11.1 按原 Trace ID 承接本条义务并列出目标验证；该结论仅为设计覆盖，代码实现与运行证据仍按本卡实现状态及剩余范围记录。
- 实现与验证依据：在已核正式canonical/legacy chat与第一方native SDK范围，producer直接goal或已授权工具选择；不存在本适用对象的候选生成/比较consumer。原子工具拒绝及abort保留，不能替代候选为空的专业停止。 证据：[sc5](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/doc/product/world-rules-core-gameplay/prd.md#L645-L646)；[chain-entry](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7/src/viewer/runtime_live/control_plane/canonical_agent_chat.rs#L8-L131)；[legacy-entry](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7/src/viewer/runtime_live/control_plane/agent_chat.rs#L37-L321)；[sdk-tools](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7_agent_harness/src/native_task_tools.rs#L41-L155)；[sdk-policy](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7_agent_harness/src/native_task_tools.rs#L208-L241)；[private-route](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7_chain_runtime/src/bin/oasis7_chain_runtime/world_service_private_goal.rs#L389-L431)；[goal-ui](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7_viewer/software_safe_src/viewer_canonical_goal_module.js#L1-L75)。
- 核对日期与基线：2026-10-17（同本节 `8a9d6b78` 静态审读基线与环境，未执行业务运行验收）。
- 剩余范围：未支持细粒度原请求→安全单/多canonical候选及全部比较字段；无安全替代停止。当前正式canonical/legacy chat与第一方native SDK；不包含未经提供的外部自定义adapter/artifact，也不是所有未来模块的全仓否定。 SC-5 required与full的跨入口并发、权限收缩/替换、原请求到唯一receipt关联尚无专业实现闭包。 实施待安排： [Refs #4867](https://github.com/nil-studio/oasis7/issues/4867)；本状态审查不关闭该任务。

<a id="root-sc5-altauth"></a>
#### 功能状态卡：替代的明确授权与无效果预览

Trace ID: O7-REQ-7326a105-57ef-4cf4-823c-2755c539671b

- 主责范围：仅 [SC-5](prd.md#sc-5) 的“确认前无世界效果；新增承诺或不可逆后果取得对应范围明确授权，不能隐式继承越界权限”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：已覆盖
- 实现状态：未实现
- 系统设计依据：2026-10-19 设计核对：[明确确认协议](../../world-runtime/runtime/safe-canonical-alternative-confirmation.design.md#alternative-confirmation)。专题 §2.1 与 §11.1 按原 Trace ID 承接本条义务并列出目标验证；该结论仅为设计覆盖，代码实现与运行证据仍按本卡实现状态及剩余范围记录。
- 实现与验证依据：当前签名chat直接接受goal；SDK通用quote只读，工具执行按既有授权；未形成安全替代预览→玩家确认→新增范围授权命令。provider advisory 的 proposed producer 仅 cfg(test)；普通chat生产虽连续记录 proposed/submitted/accepted，但同一次record调用不构成独立玩家确认。 证据：[owner-admission](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7/src/world_service/agent_chat.rs#L15-L140)；[chat-lifecycle](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7/src/runtime/world/agent_intent.rs#L382-L639)；[intent-writer](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7/src/runtime/world/agent_intent_publication.rs#L10-L48)；[advisory](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7/src/runtime/world/agent_intent_terminal.rs#L80-L166)；[sdk-tools](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7_agent_harness/src/native_task_tools.rs#L41-L155)；[chain-entry](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7/src/viewer/runtime_live/control_plane/canonical_agent_chat.rs#L8-L131)；[private-route](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7_chain_runtime/src/bin/oasis7_chain_runtime/world_service_private_goal.rs#L389-L431)。
- 核对日期与基线：2026-10-17（同本节 `8a9d6b78` 静态审读基线与环境，未执行业务运行验收）。
- 剩余范围：确认前无世界效果；新承诺/不可逆后果对应范围明确授权。当前正式canonical/legacy chat与第一方native SDK；不包含未经提供的外部自定义adapter/artifact，也不是所有未来模块的全仓否定。 SC-5 required与full的跨入口并发、权限收缩/替换、原请求到唯一receipt关联尚无专业实现闭包。 实施待安排： [Refs #4867](https://github.com/nil-studio/oasis7/issues/4867)；本状态审查不关闭该任务。

<a id="root-sc5-altrepeat"></a>
#### 功能状态卡：替代失效与单次结果

Trace ID: O7-REQ-ea9640b0-fb39-4fde-9ec1-69e25c448ba5

- 主责范围：仅 [SC-5](prd.md#sc-5) 的“拒绝、过期、权限变化、并发确认、重连或重试不静默执行或重复结果；原请求、替代和结果保持可审计关联”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：已覆盖
- 实现状态：未实现
- 系统设计依据：2026-10-19 设计核对：[唯一执行与结果协议](../../world-runtime/runtime/safe-canonical-alternative-confirmation.design.md#alternative-consumption)。专题 §2.1 与 §11.1 按原 Trace ID 承接本条义务并列出目标验证；该结论仅为设计覆盖，代码实现与运行证据仍按本卡实现状态及剩余范围记录。
- 实现与验证依据：普通chat nonce/replacement/digest和原operation恢复、receipt完成已存在；专业替代身份及确认消费路径不成立，不能据通用重放给本卡partial。 证据：[owner-admission](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7/src/world_service/agent_chat.rs#L15-L140)；[owner-read](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7/src/world_service/agent_chat.rs#L142-L226)；[intent-producer](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7/src/runtime/world/agent_intent.rs#L102-L190)；[chat-lifecycle](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7/src/runtime/world/agent_intent.rs#L382-L639)；[intent-writer](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7/src/runtime/world/agent_intent_publication.rs#L10-L48)；[terminal](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7/src/runtime/world/agent_intent_terminal.rs#L168-L358)；[sdk-recover](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7_agent_harness/src/native_task_sdk.rs#L99-L138)；[goal-ui](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7_viewer/software_safe_src/viewer_canonical_goal_module.js#L1-L75)。
- 核对日期与基线：2026-10-17（同本节 `8a9d6b78` 静态审读基线与环境，未执行业务运行验收）。
- 剩余范围：拒绝/过期/权限变化/并发/重连/retry单次且原请求→替代→结果审计关联。当前正式canonical/legacy chat与第一方native SDK；不包含未经提供的外部自定义adapter/artifact，也不是所有未来模块的全仓否定。 SC-5 required与full的跨入口并发、权限收缩/替换、原请求到唯一receipt关联尚无专业实现闭包。 实施待安排： [Refs #4867](https://github.com/nil-studio/oasis7/issues/4867)；本状态审查不关闭该任务。

<a id="root-sc7-time"></a>
#### 功能状态卡：持续的单一权威时间线

Trace ID: O7-REQ-83d8d112-36ea-4481-9fcc-47ee0c0dcbd4

- 主责范围：仅 [SC-7](prd.md#sc-7) 的“没有直接玩家输入时仍按世界规则推进；不冻结 tick 时长或产生第二条时间线”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：未核实
- 实现状态：部分实现
- 系统设计依据：同本节共同设计核对 A（Runtime 事务与预览边界，未直接锚定本条 root SC）。
- 实现与验证依据：2026-10-17 有界源码/记录续核：formal successor绑定qualified parent snapshot/time与原committed context，旧tick不可重写。 NodeRuntimeExecutionDriver begin/finish→World formal execution→committed-context step。 formal retention开启时要求精确已资格父状态及前进height；普通step不能插入同一formal执行。 直接支持单一权威logical timeline子范围；普通step即使队列空也处理due jobs/cycles，但没有据此证明正式网络无人输入会持续产生committed tick。 证据：[formal_execution_tick.rs:15–91](https://github.com/nil-studio/oasis7/blob/0ec10379419b0aaedb9d16157b81c92f4e6e3495/crates/oasis7/src/runtime/world/formal_execution_tick.rs#L15-L91)；[step.rs:378–414](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/step.rs#L378-L414)；[step.rs:510–553](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/step.rs#L510-L553)；[driver_formal_tick.rs:1–36](https://github.com/nil-studio/oasis7/blob/0ec10379419b0aaedb9d16157b81c92f4e6e3495/crates/oasis7_chain_runtime/src/bin/oasis7_chain_runtime/execution_bridge/driver_formal_tick.rs#L1-L36)；[driver.rs:615–632](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_chain_runtime/src/bin/oasis7_chain_runtime/execution_bridge/driver.rs#L615-L632)；[driver.rs:747–756](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_chain_runtime/src/bin/oasis7_chain_runtime/execution_bridge/driver.rs#L747-L756)。本次仅静态检查，未运行业务测试或实际操作，不宣称完整验收。
- 核对日期与基线：2026-10-17（同本节 `3c0a31a6 / 0ec10379` 静态审读基线与环境，未重标旧引用为运行验收）。
- 剩余范围：无人玩家输入的正式调度持续性、tick时长/暂停语义与实际恢复样本仍未验证；freshDevLocal/bootstrap不代签formal。

<a id="root-sc7-scale"></a>
#### 功能状态卡：跨粒度物理真值一致

Trace ID: O7-REQ-5514d066-856a-49e9-9c34-ad0ea3408c99

- 主责范围：仅 [SC-7](prd.md#sc-7) 的“同一行动在 gameplay/runtime/Agent/Viewer 的粗粒度与表现映射保持距离、顺序、成本、持久化结果一致”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：未核实
- 实现状态：部分实现
- 系统设计依据：同本节共同设计核对 A（Runtime 事务与预览边界，未直接锚定本条 root SC）。
- 实现与验证依据：已核实同一移动结果的位置投影子范围：[Agent动作映射](https://github.com/nil-studio/oasis7/blob/d0b1a039c2056c2f13703093862582984c7c3601/crates/oasis7/src/viewer/runtime_live/llm_sidecar_runtime_support.rs#L93-L112)将MoveAgent目标转换为Runtime坐标；[权威移动事件](https://github.com/nil-studio/oasis7/blob/d0b1a039c2056c2f13703093862582984c7c3601/crates/oasis7_runtime/src/world/event_processing/action_to_event_core.rs#L60-L96)依据当前cell生成from/to；[权威位置更新](https://github.com/nil-studio/oasis7/blob/d0b1a039c2056c2f13703093862582984c7c3601/crates/oasis7_runtime/src/state/core_policy_transition.rs#L57-L62)及[cell安装](https://github.com/nil-studio/oasis7/blob/d0b1a039c2056c2f13703093862582984c7c3601/crates/oasis7_runtime/src/state/core_policy_transition.rs#L163-L170)保存同一to；[快照读取](https://github.com/nil-studio/oasis7/blob/d0b1a039c2056c2f13703093862582984c7c3601/crates/oasis7/src/viewer/runtime_live/control_blocking.rs#L175-L185)与[实际投影调用](https://github.com/nil-studio/oasis7/blob/d0b1a039c2056c2f13703093862582984c7c3601/crates/oasis7/src/viewer/runtime_live/control_blocking.rs#L346-L358)把该Runtime状态交给[Viewer位置/资源投影](https://github.com/nil-studio/oasis7/blob/d0b1a039c2056c2f13703093862582984c7c3601/crates/oasis7/src/viewer/runtime_live/mapping.rs#L39-L92)。成本与完整跨粒度一致性不能据此推出：[移动事件表现映射](https://github.com/nil-studio/oasis7/blob/d0b1a039c2056c2f13703093862582984c7c3601/crates/oasis7/src/viewer/runtime_live/mapping.rs#L279-L289)使用snapshot config重新计算electricity_cost，而该Runtime事件/位置transition并未提供同名已扣成本。 本轮仅静态源码核查，不宣称运行验收。
- 核对日期与基线：2026-10-18；需求、设计及源码固定 `d0b1a039c2056c2f13703093862582984c7c3601`；逐文件Git blob与行号核对。本轮只读静态审查，未运行模型、Runtime、测试或真人验收；core拆分和存储合入不作为业务完成证明。
- 剩余范围：仍需同一实际行动在gameplay、Runtime、Agent和Viewer四层的距离、顺序、实际扣费与持久化/恢复结果逐项对账，以及正式配置下映射成本与权威扣费的来源一致性。当前只证Runtime移动终点到Viewer投影，不据两个实现代码差异直接断言所有正式路径均成本错误，也不把展示估算当权威已扣成本；原SC-7成功/失败、通用重复/恢复与入口条件不变。
- 本次明确的目标子合同：[拒绝移动结算边界](../../world-runtime/design.md#rejected-movement-settlement)。系统设计已覆盖本子合同；storage 0.2 候选已在 event era 0 实现失败移动不扣距离费/不推进电池位置，并有模块/Runtime 组合回归。旧状态和旧工件仍须显式兼容核验及受治理的迁移/激活，不得隐式重置或冒充新版本；当前正式 Skill/GameClient cognition 入口未接入 M1 sandbox，独立玩家实玩尚未验收。整体状态仍按上列，不据该候选子范围或既有位置投影推导原 SC-7 的完整跨层验收、已交付或部署能力。

<a id="root-sc8-dataread"></a>
#### 功能状态卡：Data 授权的可读预览

Trace ID: O7-REQ-6bd89114-455c-490b-9b21-425fa90df866

- 主责范围：仅 [SC-8](prd.md#sc-8) 的“预览不授予访问或收益；owner、recipient/使用主体、purpose、scope、授权状态可读”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：未核实
- 实现状态：部分实现
- 系统设计依据：同本节共同设计核对 A（Runtime 事务与预览边界，未直接锚定本条 root SC）。
- 实现与验证依据：2026-10-17 有界源码/记录续核：self_collection预览明确collector=owner=recipient、data_use及self_owned_no_grant_required，并计算电力与Data。 handle_collect_data Preflight→data_collection_preflight→CollectDataPreflight响应。 collector来自当前授权绑定与quote state；仅self-owned无需grant分支，非跨主体purpose/scope授权预览。 Preflight直接返回报价，不产生资源/授权/收益效果；不宣称所有内部状态无变化，authorize_collect_data在预览也消费auth nonce，因此仅证明无资源/授权收益效果。 证据：[player_gameplay.rs:49–101](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/viewer/runtime_live/player_gameplay.rs#L49-L101)；[collect_data.rs:112–140](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/viewer/runtime_live/collect_data.rs#L112-L140)；[collect_data.rs:274–308](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/viewer/runtime_live/collect_data.rs#L274-L308)。本次仅静态检查，未运行业务测试或实际操作，不宣称完整验收。
- 核对日期与基线：2026-10-17（同本节 `3c0a31a6 / 0ec10379` 静态审读基线与环境，未重标旧引用为运行验收）。
- 剩余范围：跨主体owner/recipient/purpose/scope、当前grant状态可读及全部入口预览语义未闭合；self_collection不能代签跨主体访问授权。

<a id="root-sc8-datacommit"></a>
#### 功能状态卡：Data 中途失效与合法结算

Trace ID: O7-REQ-ebcc34f8-5db5-46f7-85fb-30b44b8b797f

- 主责范围：仅 [SC-8](prd.md#sc-8) 的“提交至结算间授权失效或不能证明有效时原子拒绝或可读待决，无 sink、收益或隐性义务；合法结算只产生一次 receipt 支持的使用/转移”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：未核实
- 实现状态：部分实现
- 系统设计依据：同本节共同设计核对 A（Runtime 事务与预览边界，未直接锚定本条 root SC）。
- 实现与验证依据：2026-10-17 固定候选静态复核：成功Data合同结算的实际action转换在会计转移前重新检查当前creator→counterparty permission，缺失即ActionRejected，直接支持结算时失效拒绝子范围；purpose/scope、未知授权待决、全部receipt单次使用/转移与跨域原子性尚未核清。 源码/测试定位：[data_access_control.rs:297–370](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/tests/data_access_control.rs#L297-L370)；[data_access_control.rs:371–450](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/tests/data_access_control.rs#L371-L450)；[action_to_event_policy_contract.rs:1080–1118](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/event_processing/action_to_event_policy_contract.rs#L1080-L1118)。测试定义不等于执行通过；本次未运行业务测试，同候选 CI 的业务测试组 skipped，不能代签本卡验收。
- 核对日期与基线：2026-10-17（同本节 `3c0a31a6` 静态审读基线与环境，未执行业务运行验收）。
- 剩余范围：提交至结算间授权失效或不能证明有效时原子拒绝或可读待决，无 sink、收益或隐性义务；合法结算只产生一次 receipt 支持的使用/转移的精确专业分配/验证关系、当前实现和实际验收仍由 §5.1 对应 owner 核定；不得以根 SC 的局部或历史结果代签。

<a id="root-sc8-datareplay"></a>
#### 功能状态卡：Data 重试与历史 provenance

Trace ID: O7-REQ-c549ec3e-5dc6-4e27-9285-4e326b0fc5d3

- 主责范围：仅 [SC-8](prd.md#sc-8) 的“重试、重连、重复提交、历史 receipt 重放不复活授权或复制结果；后续撤销保留既有合法 provenance，提供重新授权或替代路径”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：未核实
- 实现状态：部分实现
- 系统设计依据：同本节共同设计核对 A（Runtime 事务与预览边界，未直接锚定本条 root SC）。
- 实现与验证依据：2026-10-17 有界源码/记录续核：Authenticated Data collection把当前player/key nonce与资源变更一起准备，nonce不前进即拒绝。 DataCollectedAuthenticated→PreparedEconomyDataEvent→状态install，DataAccessGranted/Revoked另走permission set更新。 结算前重验签名、唯一当前starter player/key→collector绑定；不是历史receipt授权。 直接支持已签名Data采集重复结果拒绝子范围；撤销会移除当前grantee，但历史provenance及重授权界面尚未证实。 证据：[economy_data_publication.rs:83–155](https://github.com/nil-studio/oasis7/blob/0ec10379419b0aaedb9d16157b81c92f4e6e3495/crates/oasis7/src/runtime/world/economy_data_publication.rs#L83-L155)；[economy_data_publication.rs:166–206](https://github.com/nil-studio/oasis7/blob/0ec10379419b0aaedb9d16157b81c92f4e6e3495/crates/oasis7/src/runtime/world/economy_data_publication.rs#L166-L206)；[economy_data_publication.rs:242–260](https://github.com/nil-studio/oasis7/blob/0ec10379419b0aaedb9d16157b81c92f4e6e3495/crates/oasis7/src/runtime/world/economy_data_publication.rs#L242-L260)。本次仅静态检查，未运行业务测试或实际操作，不宣称完整验收。
- 核对日期与基线：2026-10-17（同本节 `3c0a31a6 / 0ec10379` 静态审读基线与环境，未重标旧引用为运行验收）。
- 剩余范围：grant撤销后历史receipt不复活权限、合法provenance保留和可读重新授权/替代仍需专门链；不把self_collection nonce当所有Data access重放证明。

<a id="root-sc12-session"></a>
#### 功能状态卡：普通成长不要求持续在线

Trace ID: O7-REQ-036e47a9-59dd-4ef7-a99b-a942544d723a

- 主责范围：仅 [SC-12](prd.md#sc-12) 的“短命令/复盘和有界离线授权可维持普通成长；较长区域、外交、治理会话是自愿扩展，不要求先掌握全部系统”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：未核实
- 实现状态：未核实
- 系统设计依据：已核对 [玩法总纲设计](../../game/gameplay/gameplay-top-level-design.design.md#2-设计结构)、[间接控制设计](../../game/gameplay/gameplay-indirect-control-agency-contract.design.md#agency-interruption-hooks)。总纲是微/中/长循环与接线导航，间接控制设计提供意图/因果/恢复保证；这些设计的存在及局部叶子覆盖尚不能证明本独立范围具有精确分配、所有外部依赖与验证闭环。相关设计的存在不代表本要求已完整覆盖。
- 实现与验证依据：当前已追到普通 step 按世界 tick 处理到期工业任务、物流及 gameplay cycle（[step.rs:378–411](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7_runtime/src/world/step.rs#L378-L411)），授权执行检查当前 grant 的动作/对象、期限和预算（[agent_delegation.rs:319–383](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7_runtime/src/world/agent_delegation.rs#L319-L383)），且 native Agent 消费当前授权（[native_task_sdk.rs:271–303](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7_agent_harness/src/native_task_sdk.rs#L271-L303)）。这些证明已有世界推进和有界授权生产基础；仍不能将“无浏览器连接参数”或一般后台调度等同于代表性首局、持续目标、成熟世界中通过短命令/复盘与离线授权维持普通成长。未定位同一适用成长 profile 的离场触发、离线继续执行及回流普通成长消费者组合；不以未运行测试为唯一未知理由。
- 核对日期与基线：2026-10-18；需求、专业设计及源码固定 main `97ceafff06d0a76b79eef8e34fc4c49f470ceb05`；本轮逐文件内容重算 Git blob 与完整固定树核对，行界与原要求锚点已验证；只读静态审查，未执行模型、Runtime、业务测试或 GUI 验收。
- 剩余范围：仍须核清原 SC-12 三类代表性情境中的短命令/复盘→明确离线授权→独立世界推进→回流成长真实链，以及无需先掌握全部系统、区域/外交/治理长会话自愿性的实际消费者。当前授权/调度不构成这些产品结果的直接部分交付；未证明不存在实现，故不判未实现。原阶段、成功/失败条件及 test_tier_required 不变。

<a id="root-sc12-window"></a>
#### 功能状态卡：高风险响应与授权恢复可读

Trace ID: O7-REQ-890efa7a-b296-4d48-8b11-7199ad4e200e

- 主责范围：仅 [SC-12](prd.md#sc-12) 的“高风险窗口可预期且有界，授权范围与恢复路径可读；不以持续在线换取基本成长、恢复或资格”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：未核实
- 实现状态：部分实现
- 系统设计依据：已核对 [玩法总纲设计](../../game/gameplay/gameplay-top-level-design.design.md#2-设计结构)、[间接控制设计](../../game/gameplay/gameplay-indirect-control-agency-contract.design.md#agency-interruption-hooks)。总纲是微/中/长循环与接线导航，间接控制设计提供意图/因果/恢复保证；这些设计的存在及局部叶子覆盖尚不能证明本独立范围具有精确分配、所有外部依赖与验证闭环。相关设计的存在不代表本要求已完整覆盖。
- 实现与验证依据：直接子义务“授权范围可读”已有原生签名客户端生产链：Runtime 输出对应 Agent 的完整 grant、已用与剩余额度（[agent_delegation.rs:640–662](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7_runtime/src/world/agent_delegation.rs#L640-L662)）；服务校验签名与读取 scope 后构造 committed projection（[world_service_operations.rs:234–312](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7_chain_runtime/src/bin/oasis7_chain_runtime/world_service_operations.rs#L234-L312)、[committed.rs:17–28](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7_world_service/src/projection/committed.rs#L17-L28)），认证投影读取该授权（[projection.rs:50–76](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7_world_service/src/projection.rs#L50-L76)）；普通 CLI capabilities 命令实际调用并打印（[commands.rs:54–64](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7_game_client/src/commands.rs#L54-L64)），客户端读取签名原始 view，输出授权对象/动作/期间/预算及 revoked、not_yet_valid、expired、exhausted、current 状态，并明确仍须 admission（[device_client.rs:120–176](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7_game_client/src/device_client.rs#L120-L176)）。Agent SDK另消费当下有效授权（[native_task_sdk.rs:271–303](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7_agent_harness/src/native_task_sdk.rs#L271-L303)），但不以SDK过滤代替玩家读面。本 partial 仅对应上述原生入口授权可读子范围，不表示高风险响应或离线资格已闭合。危机有到期生产逻辑（[gameplay_loop.rs:438–501](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7_runtime/src/world/gameplay_loop.rs#L438-L501)），但事件投影只保留生命周期与freshness等字段（[major_world_event.rs:589–664](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7_runtime/src/major_world_event.rs#L589-L664)），不能由此推导窗口预告、剩余响应时间和恢复路径可读。
- 核对日期与基线：2026-10-18；需求、专业设计及源码固定 main `97ceafff06d0a76b79eef8e34fc4c49f470ceb05`；本轮逐文件内容重算 Git blob 与完整固定树核对，行界与原要求锚点已验证；只读静态审查，未执行模型、Runtime、业务测试或 GUI 验收。
- 剩余范围：未闭合：高风险窗口可预期且有界的玩家呈现、失效授权后的完整恢复路径，以及不以持续在线换取基本成长/恢复/资格。原生 capabilities 的状态标签不等于完整恢复操作，不能推广为所有 Viewer/profile。仍需同候选、原适用情境的通知/期限/授权变更/离线回流消费者与验证证据；本轮未运行测试，不宣称验收通过。

<a id="root-sc16-pending"></a>
#### 功能状态卡：通用 pending 不取得资源或生产顺位

Trace ID: O7-REQ-67149303-7f84-47ad-830f-8d655b6a64c7

- 主责范围：仅 [SC-16](prd.md#sc-16) 与[原跨资源阶段表/条件报价](prd.md#跨资源承诺、失效与重复提交边界) 的“尚未通过所属专业域当前资源/规则校验的请求送达、入队或 pending，不产生资源 hold、sink、设施、生产顺位或持续义务；不把 transport 的 accepted 命名当成领域承诺”。验收仍沿原 SC、原阶段表及报价段的成功/失败条件；不新增 AC、资源数值或运行保证。合同、需求漂移和首个认领的具体特例继续复用 §7.1 的叶子主责。
- 系统设计状态：未核实
- 实现状态：部分实现
- 系统设计依据：已核对 [M4 预览到承诺](../../world-simulator/m4/industrial-resource-flow-contract.design.md#64-预览到承诺的关联)及[报价计算](../../world-simulator/m4/industrial-resource-flow-contract.design.md#industrial-quote-calculation-design)。M4 §6.4 区分预览、pending和Runtime颁发的承诺；现有分配只声明IA001/首局局部消费，不能据此证明所有资源/资格/设施路径的入队都没有hold/sink/生产顺位。 本轮重读确认上述设计有相关阶段/制度条款，但尚无本卡全部独立义务的精确反向分配与验证关系；不由相邻叶子或泛 SC-32 文字提升本卡设计状态。
- 实现与验证依据：2026-10-17 有界源码/记录续核：World submit仅分配action id并入pending ActionEnvelope；领域preflight/事件发布在step执行。 submit_action/submit_recipe_action_with_origin→pending queue→action_to_event→preflight→accepted/event publication。 入队不新增资源权限；enforce_pending_action_limit仍可能改变队列，不称无任何状态变化。 该直接queue路径不写资源hold/sink、设施或已接受领域生产顺位；collect_data服务ack明确received并等待committed outcome。 证据：[actions.rs:9–52](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/actions.rs#L9-L52)；[step.rs:386–405](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/step.rs#L386-L405)；[collect_data.rs:103–110](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/viewer/runtime_live/collect_data.rs#L103-L110)。本次仅静态检查，未运行业务测试或实际操作，不宣称完整验收。
- 核对日期与基线：2026-10-17（同本节 `3c0a31a6 / 0ec10379` 静态审读基线与环境，未重标旧引用为运行验收）。
- 剩余范围：所有上游pre-submit/资源域、队列公平与设施持续义务仍需逐入口；不能把transport accepted当领域承诺。

<a id="root-sc16-runway"></a>
#### 功能状态卡：报价余额与运行保障分离

Trace ID: O7-REQ-84a63552-d68d-48eb-80dc-23cff7531242

- 主责范围：仅 [SC-16](prd.md#sc-16) 与[原跨资源阶段表/条件报价](prd.md#跨资源承诺、失效与重复提交边界) 的“electricity_after 仅为当次报价预计扣减后余额，不等同 Agent 或设施运行 runway，也不能单独保证持续生产或不停机；两者影响当前决定时分别说明余额、runway/风险及真实恢复或暂缓路径”。验收仍沿原 SC、原阶段表及报价段的成功/失败条件；不新增 AC、资源数值或运行保证。合同、需求漂移和首个认领的具体特例继续复用 §7.1 的叶子主责。
- 系统设计状态：未核实
- 实现状态：部分实现
- 系统设计依据：已核对 [M4 预览到承诺](../../world-simulator/m4/industrial-resource-flow-contract.design.md#64-预览到承诺的关联)及[报价计算](../../world-simulator/m4/industrial-resource-flow-contract.design.md#industrial-quote-calculation-design)。M4报价设计可定位owner电力与账本计算，产品根已区分余额/runway；尚未核定所有适用quote消费者、专业runway来源及风险/恢复解释的精确设计和验证关系。
- 实现与验证依据：2026-10-17 有界源码/记录续核：排产报价电力来自Runtime builder余额−canonical plan，battery runway从Agent power/idle cost独立计算。 schedule_recipe_quote→kernel runtime signals→ScheduleRecipeQuotePreflight→ScheduleRecipeQuoteCard并列展示余额与runway。 验签/会话/当前owner及factory builder一致，报价无排产；runway不是电力余额保证。 已实现余额与runway分离的直接读面；producer low/elevated与restore_power_before_scheduling未匹配UI normal/critical/shutdown与restore_power文案，风险恢复消费存在边界。 证据：[schedule_recipe_quote.rs:13–49](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/viewer/runtime_live/schedule_recipe_quote.rs#L13-L49)；[schedule_recipe_quote.rs:186–214](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/viewer/runtime_live/schedule_recipe_quote.rs#L186-L214)；[actions_schedule_quote.rs:148–190](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/simulator/kernel/actions_schedule_quote.rs#L148-L190)；[schedule_recipe_quote_card.jsx:3–19](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_viewer/software_safe_src/schedule_recipe_quote_card.jsx#L3-L19)。本次仅静态检查，未运行业务测试或实际操作，不宣称完整验收。
- 核对日期与基线：2026-10-17（同本节 `3c0a31a6 / 0ec10379` 静态审读基线与环境，未重标旧引用为运行验收）。
- 剩余范围：全部quote、formal权威来源及风险/真实恢复路径仍未闭合；静态字段/枚举差异未执行为运行失败。 风险/恢复 token 显示错配跟踪 [#4846](https://github.com/nil-studio/oasis7/issues/4846)（静态定位、未运行复现，开发另行安排）；本卡不自动关闭该问题。

<a id="root-sc20-jobdispose"></a>
#### 功能状态卡：工业任务的投入与结果处置

Trace ID: O7-REQ-eacc6e2c-a75b-4c2b-b32b-f24e15832f95

- 主责范围：仅 [SC-20](prd.md#sc-20) 的“报价无效果、提交单次承诺或原子拒绝；完成/阻塞/中止按专业规则守恒处置投入、在制、产物和副产物，不同时退款与完成”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：未核实
- 实现状态：部分实现
- 系统设计依据：同本节共同设计核对 B（M4 工业报价与恢复边界，未直接锚定本条 root SC）。
- 实现与验证依据：2026-10-17 固定基线静态追链：在既有完成路径单次守恒处置之外，本轮核清模块生产的 product_validation 拒绝会发 FactoryProductionBlocked；准备层记录 consumed_lost（投入及电力已消费且损失）、清除 pending 并记 settled，重复一致处置幂等、冲突拒绝；Viewer gameplay snapshot 输出当前请求者的 consumed/lost 与 next_action。该失败处置是原任务投入与结果处置的直接子范围。 [economy.rs:650–704](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/economy.rs#L650-L704)；[recipe_lifecycle.rs:579–721](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/state/industry_transition/recipe_lifecycle.rs#L579-L721)；[gameplay_snapshot.rs:340–358](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/viewer/runtime_live/gameplay_snapshot.rs#L340-L358)；[recipe_lifecycle.rs:369–577](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/state/industry_transition/recipe_lifecycle.rs#L369-L577)；[publication.rs:198–220](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/event_processing/publication.rs#L198-L220)；[publication.rs:398–446](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/event_processing/publication.rs#L398-L446)。本轮未运行业务测试、正式入口或真人验收；测试定义及此前结构 CI 不能作为本卡验收通过。
- 核对日期与基线：2026-10-17；需求与源码固定 `3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9`；复查 main `bab8990cef3b42fe5a0a5538b5dd0c80ca3b19f5` 仅文档增量，相关源码未变；本轮仅静态追链。
- 剩余范围：未核清其他中止/取消、WIP 退款、全 bucket 处置、parent-linked 补偿与跨入口完整验收；本轮 product_validation 的 next_recheck 为 None，不证明所有有界恢复义务。

<a id="root-sc20-jobcontinue"></a>
#### 功能状态卡：工业任务续接与因果换向

Trace ID: O7-REQ-15abc2d8-2dc7-43ed-bb20-895dc11e8452

- 主责范围：仅 [SC-20](prd.md#sc-20) 的“同因果恢复保持 root continuation，因果变更建立链接 revision/candidate 且 W=0；换向/停机/权限变化/重连/replay 不静默迁移取消或重复效果”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：已覆盖
- 实现状态：部分实现
- 系统设计依据：2026-10-19 设计核对：[身份与因果](../../world-runtime/runtime/industrial-work-graph-and-recipe-lifecycle.design.md#industrial-identity)。专题 §2.1 与 §11.1 按原 Trace ID 承接本条义务并列出目标验证；该结论仅为设计覆盖，代码实现与运行证据仍按本卡实现状态及剩余范围记录。
- 实现与验证依据：2026-11-17 静态核对 main `197de1b2f2a29afc60ff192530bd34bde8640fc3`。原生工业路径已有[全限定 root/child 引用和工作状态](https://github.com/nil-studio/oasis7/blob/197de1b2f2a29afc60ff192530bd34bde8640fc3/crates/oasis7_agent_api/src/world_action/industrial_work.rs)、[准入](https://github.com/nil-studio/oasis7/blob/197de1b2f2a29afc60ff192530bd34bde8640fc3/crates/oasis7_world_state/src/world_rules/industrial_work_admission.rs)及[准确 root/job 完成关联](https://github.com/nil-studio/oasis7/blob/197de1b2f2a29afc60ff192530bd34bde8640fc3/crates/oasis7_world_state/src/world_rules/industrial_completion.rs)，可以保留已接受工作与原输入身份；完整因果换向 revision/segment、所有暂停/失权路径和通用模块消费者仍未由此证明。 [局部测试定义](https://github.com/nil-studio/oasis7/blob/197de1b2f2a29afc60ff192530bd34bde8640fc3/crates/oasis7_runtime/src/world_rules/industrial_work_admission/tests.rs)仅作为实现定位；本轮未运行业务测试，不宣称同候选验收通过。
- 历史实现与验证依据（2026-10-17）：当前默认/内置模块生产路径静态闭合：现有job snapshot与私有Task goal_revision各有自己的身份；工业root/child revision并未进入该schema或生产写点，因此恢复同一job不等于恢复本卡工业因果关系。 [authority-root](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/doc/world-runtime/prd.md#L398-L409)；[job-schema](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state.rs#L189-L220)；[native-recipe-command](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/world/event_processing/action_to_event_economy.rs#L435-L584)；[recipe-pause](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state/industry_transition/recipe_lifecycle.rs#L15-L75)；[private-goal](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_agent_api/src/game/goal.rs#L1-L60)；[restore](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/world/persistence.rs#L732-L766)；[viewer-projection](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/viewer/runtime_live/gameplay_snapshot.rs#L291-L375)。本轮未运行业务测试、模型或部署；测试定义与历史CI不代签本卡。
- 历史核对日期与基线：2026-10-17（同本节 `8bbce1b1 / PR #4844` 前轮 `e90829da` 复验静态审读基线）。
- 剩余范围：复用上述原生子集，在本卡完整适用范围内补齐并验证：同因果恢复保持工业root continuation；因果变更形成parent-linked revision/candidate且W=0；换向/停机/权限变化/重连/replay不静默迁移取消或重复效果。结论限当前仓库默认/内置模块，不推断未提供的线上自定义artifact；原SC与§5.1验收义务全部保留。 实施待安排： [Refs #4856](https://github.com/nil-studio/oasis7/issues/4856)；本状态审查不关闭该任务。

<a id="root-sc21-batch"></a>
#### 功能状态卡：批次适用与已到达输入

Trace ID: O7-REQ-93f437ea-48eb-4f07-9af2-751faac09ec7

- 主责范围：仅 [SC-21](prd.md#sc-21) 的“下游只消费已结算且到达适用账本、满足规格/品质的中间品；未知/不兼容在 sink/进度前 fail closed，不推断、降级、混料或免费 salvage”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：未核实
- 实现状态：部分实现
- 系统设计依据：同本节共同设计核对 B（M4 工业报价与恢复边界，未直接锚定本条 root SC）。
- 实现与验证依据：2026-10-17 第四轮生产链静态复核：已核清显式绑定物流路径所对应材料 kind 的 ScheduleRecipe 输入子链：MaterialTransitCompleted 核 pending 身份、到期、实际收货与损耗后才写目的账本和 completed path；排程检查 completed route、目标 input ledger 与材料 kind，path 分配拒绝未完成/耗尽/不足并与实际材料、电力 sink 原子安装。该证据直接支持这些已绑定 kind 的已到达账本输入准入，不再只引用普通完成 receipt。 精确源码：[material_transit.rs:185–271](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/state/industry_transition/material_transit.rs#L185-L271)；[action_to_event_economy.rs:581–735](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/event_processing/action_to_event_economy.rs#L581-L735)；[logistics_path_authority.rs:24–141](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/state/logistics_path_authority.rs#L24-L141)；[recipe_lifecycle.rs:203–310](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/state/industry_transition/recipe_lifecycle.rs#L203-L310)；[publication.rs:198–220](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/event_processing/publication.rs#L198-L220)；[publication.rs:398–446](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/event_processing/publication.rs#L398-L446)；[schedule_recipe_quote.rs:19–40](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_proto/src/viewer/schedule_recipe_quote.rs#L19-L40)。本轮生产切片的交付 PR 映射尚未核清；本轮未执行业务测试；本判定基于直接实现子范围，不把未运行作为保留未知的理由，也不以相邻机制代签本卡。
- 核对日期与基线：2026-10-17（同本节 `3c0a31a6 / bab8990c` 静态审读基线与环境，未执行业务/GUI 验收）。
- 剩余范围：本子范围仅限显式绑定的 completed route/path 所对应 kind；path_ids 为空时不分配路径 authority，allocator 只遍历 paths_by_kind、不要求每个 required kind 都有路径，因此未绑定 kind 也不能据此证明已到达或具有 batch provenance。规格/quality/custody 的权威判定、未知/不适用三态及玩家读面、跨阶段隔离/复验/返工仍未闭合；不得把 kind 相等当作品质适用。 原 SC/§5.1 适用验收全部保留；运行与跨入口完整验收仍待执行。

<a id="root-sc21-join"></a>
#### 功能状态卡：多输入 join 与 partial kit

Trace ID: O7-REQ-6e7590d6-923d-407a-93df-eef373cccaea

- 主责范围：仅 [SC-21](prd.md#sc-21) 的“canonical join 绑定完整 parent-edge/receipt set；默认齐套前无 sink/WIP/进度；显式 staged intake 逐 parent 单次消费并保留 remaining obligations，缺失/换线不得隐藏 partial kit 或复用 receipt”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：已覆盖
- 实现状态：部分实现
- 系统设计依据：2026-10-19 设计核对：[join](../../world-runtime/runtime/industrial-work-graph-and-recipe-lifecycle.design.md#industrial-join)。专题 §2.1 与 §11.1 按原 Trace ID 承接本条义务并列出目标验证；该结论仅为设计覆盖，代码实现与运行证据仍按本卡实现状态及剩余范围记录。
- 实现与验证依据：2026-11-17 静态核对 main `197de1b2f2a29afc60ff192530bd34bde8640fc3`。原生[准入](https://github.com/nil-studio/oasis7/blob/197de1b2f2a29afc60ff192530bd34bde8640fc3/crates/oasis7_world_state/src/world_rules/industrial_work_admission.rs)建立受证据约束的 parent slot；[启动消费者](https://github.com/nil-studio/oasis7/blob/197de1b2f2a29afc60ff192530bd34bde8640fc3/crates/oasis7_world_state/src/world_rules/industrial_work_start.rs)核对完整输入、owner/recipe 基线后原子消费托管 lot 并绑定同一 root/job。这是默认齐套后单次 sink 的局部实现；完整多阶段 parent-edge/receipt 闭包、staged intake、互等处置与模块入口组合仍须补齐。 [局部测试定义](https://github.com/nil-studio/oasis7/blob/197de1b2f2a29afc60ff192530bd34bde8640fc3/crates/oasis7_runtime/src/world_rules/industrial_work_admission/tests/lifecycle.rs)仅作为实现定位；本轮未运行业务测试，不宣称同候选验收通过。
- 历史实现与验证依据（2026-10-17）：当前默认/内置模块生产路径静态闭合：path allocator确实扣settled path remaining quantity，但required parent set/join identity不能由consume stack或path id推导；atomic材料扣减在普通job范围，不是本卡canonical join直接子合同。 [authority-root](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/doc/world-runtime/prd.md#L398-L409)；[m4-authority](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/doc/world-simulator/m4/industrial-resource-flow-contract.prd.md#L78-L110)；[plan-schema](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_wasm_abi/src/economy.rs#L215-L230)；[recipe-sink](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state/industry_transition/recipe_lifecycle.rs#L270-L350)；[recipe-complete](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state/industry_transition/recipe_lifecycle.rs#L369-L577)；[restore](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/world/persistence.rs#L732-L766)。本轮未运行业务测试、模型或部署；测试定义与历史CI不代签本卡。
- 历史核对日期与基线：2026-10-17（同本节 `8bbce1b1 / PR #4844` 前轮 `e90829da` 复验静态审读基线）。
- 剩余范围：复用上述原生子集，在本卡完整适用范围内补齐并验证：canonical join绑定完整稳定parent-edge/receipt set及candidate/batch；staged-intake互等/cycle fail-closed及可读单次disposition保留原SC正文义务；默认完整齐套验证前不sink/WIP/进度；仅显式staged intake逐parent单次消费并保留remaining obligations；缺失/失效/换线/重放保留partial kit，不复用receipt。结论限当前仓库默认/内置模块，不推断未提供的线上自定义artifact；原SC与§5.1验收义务全部保留。 实施待安排： [Refs #4856](https://github.com/nil-studio/oasis7/issues/4856)；本状态审查不关闭该任务。

<a id="root-sc21-capacity"></a>
#### 功能状态卡：共享容量公平分配与重评

Trace ID: O7-REQ-7f40ee7a-192f-4579-a69d-9946a6e4d5bf

- 主责范围：仅 [SC-21](prd.md#sc-21) 的“同一权威快照为争用意图给完整/部分/延期/拒绝；不超额 hold、不靠提交/重试插队，释放/过期单次重评且有效意图不被无说明无限跳过”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：已覆盖
- 实现状态：未实现
- 系统设计依据：2026-10-19 设计核对：[分配](../../world-runtime/runtime/industrial-work-graph-and-recipe-lifecycle.design.md#industrial-allocation)。专题 §2.1 与 §11.1 按原 Trace ID 承接本条义务并列出目标验证；该结论仅为设计覆盖，代码实现与运行证据仍按本卡实现状态及剩余范围记录。
- 实现与验证依据：当前默认/内置模块生产路径静态闭合：原SC正文L240适用前提是两个以上已接受且有效的下游意图进入同一allocation domain。当前提交逐请求按工厂pending数返回FactoryBusy；物理TransferMaterial单action按route.available/reserved+amount准入、完成释放reservation，到期job排序只决定完成处理。已核实际Action→path resolver→transit reducer→install，该链没有accepted下游contender集合及映射，故不把单action不超配扩成该前提内直接子义务；不额外加root前提。 [m4-authority](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/doc/world-simulator/m4/industrial-resource-flow-contract.prd.md#L78-L110)；[native-recipe-command](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/world/event_processing/action_to_event_economy.rs#L435-L584)；[recipe-start](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state/industry_transition/recipe_lifecycle.rs#L183-L220)；[recipe-producer](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/world/economy.rs#L373-L433)；[job-schema](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state.rs#L189-L220)；[transit-admission](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/world/event_processing/action_to_event_core.rs#L553-L610)；[transit-reserve](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state/industry_transition/material_transit.rs#L44-L115)；[transit-release](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state/industry_transition/material_transit.rs#L276-L285)；[transit-install](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state/industry_transition/material_transit.rs#L382-L410)；[api-projection](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/world_service/projection.rs#L10-L140)。本轮未运行业务测试、模型或部署；测试定义与历史CI不代签本卡。
- 核对日期与基线：2026-10-17（同本节 `8bbce1b1 / PR #4844` 前轮 `e90829da` 复验静态审读基线与环境，未执行运行验收）。
- 剩余范围：在本卡完整适用范围内交付并验证：同一权威snapshot评完整contender集，给full/partial/defer/reject；总hold不超额且稳定身份决定公平顺序，不靠提交/重试插队；释放/过期单次重评并保留identity/lineage；有效意图不得无限无说明跳过，读面给理由/下一复查。结论限当前仓库默认/内置模块，不推断未提供的线上自定义artifact；原SC与§5.1验收义务全部保留。 实施待安排： [Refs #4856](https://github.com/nil-studio/oasis7/issues/4856)；本状态审查不关闭该任务。

<a id="root-sc21-service"></a>
#### 功能状态卡：端到端 service window

Trace ID: O7-REQ-a3562631-35fa-4581-86e3-589e530ad253

- 主责范围：仅 [SC-21](prd.md#sc-21) 的“绑定 stage/edge/buffer/terminal reservation chain、权威时界与 none/soft/hard；每边界重验，expiry/release/renewal 不重复或靠 replay 延长，production on-time 不冒充 delivery”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：已覆盖
- 实现状态：未实现
- 系统设计依据：2026-10-19 设计核对：[服务窗口](../../world-runtime/runtime/industrial-work-graph-and-recipe-lifecycle.design.md#industrial-window)。专题 §2.1 与 §11.1 按原 Trace ID 承接本条义务并列出目标验证；该结论仅为设计覆盖，代码实现与运行证据仍按本卡实现状态及剩余范围记录。
- 实现与验证依据：当前默认/内置模块生产路径静态闭合：ready_at只是单job到期时间；事件不含window/lease/terminal/delivery identity，故既无reservation chain也不能生成边界窗口结果。 [authority-root](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/doc/world-runtime/prd.md#L398-L409)；[m4-authority](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/doc/world-simulator/m4/industrial-resource-flow-contract.prd.md#L78-L110)；[job-schema](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state.rs#L189-L220)；[recipe-producer](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/world/economy.rs#L373-L433)；[recipe-complete](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state/industry_transition/recipe_lifecycle.rs#L369-L577)；[restore](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/world/persistence.rs#L732-L766)。本轮未运行业务测试、模型或部署；测试定义与历史CI不代签本卡。
- 核对日期与基线：2026-10-17（同本节 `8bbce1b1 / PR #4844` 前轮 `e90829da` 复验静态审读基线与环境，未执行运行验收）。
- 剩余范围：在本卡完整适用范围内交付并验证：独立window绑定stage/edge/buffer/terminal mandatory reservation chain；none/soft/hard与权威time/order，每个irreversible边界重验；expiry/release/renewal单次且replay不延长；production on-time不冒充delivery finality。结论限当前仓库默认/内置模块，不推断未提供的线上自定义artifact；原SC与§5.1验收义务全部保留。 实施待安排： [Refs #4856](https://github.com/nil-studio/oasis7/issues/4856)；本状态审查不关闭该任务。

<a id="root-sc21-diagnostic"></a>
#### 功能状态卡：冻结计划与实际诊断归因

Trace ID: O7-REQ-3373ec45-3ce8-4539-8bdd-f85acca2c252

- 主责范围：仅 [SC-21](prd.md#sc-21) 的“diagnostic window 绑定 candidate/config epoch 与 journal/state-root；accepted 原子冻结 baseline，replan 链接 revision，actual 不跨 revision 回填，互斥 bucket、损耗补偿和主/派生 blocker 不重计，缺证据 unknown”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：已覆盖
- 实现状态：未实现
- 系统设计依据：2026-10-19 设计核对：[诊断](../../world-runtime/runtime/industrial-work-graph-and-recipe-lifecycle.design.md#industrial-diagnostic)。专题 §2.1 与 §11.1 按原 Trace ID 承接本条义务并列出目标验证；该结论仅为设计覆盖，代码实现与运行证据仍按本卡实现状态及剩余范围记录。
- 实现与验证依据：当前默认/内置模块生产路径静态闭合：job冻结plan以及last_completed_canonical_snapshot支持普通配方一致性；没有diagnostic window和工业revision归属、baseline/bucket聚合producer，Viewer当前factory blocker不是本卡diagnostic账本。 [authority-root](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/doc/world-runtime/prd.md#L398-L409)；[m4-authority](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/doc/world-simulator/m4/industrial-resource-flow-contract.prd.md#L78-L110)；[job-schema](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state.rs#L189-L220)；[recipe-sink](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state/industry_transition/recipe_lifecycle.rs#L270-L350)；[recipe-complete](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state/industry_transition/recipe_lifecycle.rs#L369-L577)；[viewer-projection](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/viewer/runtime_live/gameplay_snapshot.rs#L291-L375)；[restore](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/world/persistence.rs#L732-L766)。本轮未运行业务测试、模型或部署；测试定义与历史CI不代签本卡。
- 核对日期与基线：2026-10-17（同本节 `8bbce1b1 / PR #4844` 前轮 `e90829da` 复验静态审读基线与环境，未执行运行验收）。
- 剩余范围：在本卡完整适用范围内交付并验证：window绑定candidate/config epoch与journal/state-root；accepted原子冻结baseline，replan链接revision；actual不跨revision回填，互斥bucket；损耗补偿与主/派生blocker不重计，缺证据unknown。结论限当前仓库默认/内置模块，不推断未提供的线上自定义artifact；原SC与§5.1验收义务全部保留。 实施待安排： [Refs #4856](https://github.com/nil-studio/oasis7/issues/4856)；本状态审查不关闭该任务。

<a id="root-sc21-quantum"></a>
#### 功能状态卡：合法执行单位与 partial recipe

Trace ID: O7-REQ-baa1e6b2-1a46-47a3-b75c-a0e9cf8b154c

- 主责范围：仅 [SC-21](prd.md#sc-21) 的“recipe/factory profile 明示执行单位、full/partial、量化和 residual；requested/committed/executed/unmet 可追溯，不足合法单位不扣料、产半批或计稳定进度”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：未核实
- 实现状态：部分实现
- 系统设计依据：同本节共同设计核对 B（M4 工业报价与恢复边界，未直接锚定本条 root SC）。
- 实现与验证依据：2026-10-17 第四轮生产链静态复核：内置 native 路径用 canonical recipe ID 和正 u32 批数构造整批配比，输入/主副产物/电力按相同整数缩放；零批在 plan 构造和实际 ScheduleRecipe/reducer 均拒绝，入料不足先拒绝而非偷偷执行半批。Viewer 请求拒绝非正整数并展示批数、成品与电力，实际 action 使用同一 builtin plan。 精确源码：[recipe_catalog.rs:7–24](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_agent_api/src/world_quote/recipe_catalog.rs#L7-L24)；[recipe_catalog.rs:127–136](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_agent_api/src/world_quote/recipe_catalog.rs#L127-L136)；[gameplay_actions.rs:225–239](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/viewer/gameplay_actions.rs#L225-L239)；[action_to_event_economy.rs:490–520](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/event_processing/action_to_event_economy.rs#L490-L520)；[action_to_event_economy.rs:703–735](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/event_processing/action_to_event_economy.rs#L703-L735)；[recipe_lifecycle.rs:217–260](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/state/industry_transition/recipe_lifecycle.rs#L217-L260)；[schedule_recipe_quote_request.js:1–8](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_viewer/software_safe_src/schedule_recipe_quote_request.js#L1-L8)；[schedule_recipe_quote.rs:196–230](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/viewer/runtime_live/schedule_recipe_quote.rs#L196-L230)；[schedule_recipe_quote_card.jsx:10–18](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_viewer/software_safe_src/schedule_recipe_quote_card.jsx#L10-L18)。本轮生产切片的交付 PR 映射尚未核清；本轮未执行业务测试；本判定基于直接实现子范围，不把未运行作为保留未知的理由，也不以相邻机制代签本卡。
- 核对日期与基线：2026-10-17（同本节 `3c0a31a6 / bab8990c` 静态审读基线与环境，未执行业务/GUI 验收）。
- 剩余范围：只确认内置 native 整批子范围，不将其泛化为所有 module/custom profile。专业 full-only/partial 声明、requested/committed/executed/unmet 全层对账和 residual 处置及其跨入口投影仍未闭合；模块模板的整数减批不等于完整 profile 策略。 原 SC/§5.1 适用验收全部保留；运行与跨入口完整验收仍待执行。
- 本次明确的目标子合同：[已知产物 stack 超限准入](../../world-simulator/m4/industrial-resource-flow-contract.design.md#known-product-stack-admission)。系统设计已覆盖本子合同，整体状态仍按上列；候选代码 `cf8834a81e1ac71ca1c2e2faf23a8390535961c8` 已接通 quote、native 与 module 排产的投入前检查，仅对当前 active 内置标准 validator 的精确代码摘要所绑定的已知上限拒绝，缺失、自定义或摘要变化的规则仍保留未知。真实标准铁 WASM 的166批结算、回执与恢复已验证，167批提前拒绝及模块排产接线有回归覆盖；其他标准 validator 的完整实测、正式 Skill 实玩与整体跨入口验收仍未完成，不据候选实现宣称已交付、部署或本卡整体已验证。

<a id="root-sc21-fanout"></a>
#### 功能状态卡：同 cycle 多输出原子结算

Trace ID: O7-REQ-885f0bc7-d049-49f2-bff4-a372ee06489c

- 主责范围：仅 [SC-21](prd.md#sc-21) 的“主/副产物属于同 output bundle，默认全部 branch 原子预检/结算；只有显式 split fan-out 可逐 branch 单次结算并保留 failed-leg pending/residual，不丢失复制或伪造完成”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：未核实
- 实现状态：部分实现
- 系统设计依据：同本节共同设计核对 B（M4 工业报价与恢复边界，未直接锚定本条 root SC）。
- 实现与验证依据：2026-10-17 固定基线静态追链：已核清普通 RecipeCompleted 完成路径：produce 与 byproducts 同属一个 pending job/完成 receipt，二者先与启动承诺一致性比较，再合并同 kind 数量检查非法值与 i64 溢出，准备全部账本更新后经 publication 一次安装；settled job 防重复结算。这直接覆盖同任务主/副产物合并预检、原子入账与单次完成子范围。这里的 output capacity helper 是数值容量检查，不能称物理 buffer/terminal 容量已实现。 [step.rs:735–749](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/step.rs#L735-L749)；[economy.rs:684–704](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/economy.rs#L684-L704)；[recipe_lifecycle.rs:369–577](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/state/industry_transition/recipe_lifecycle.rs#L369-L577)；[apply_domain_event_industry_helpers.rs:87–119](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/state/apply_domain_event_industry_helpers.rs#L87-L119)；[publication.rs:198–220](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/event_processing/publication.rs#L198-L220)；[publication.rs:398–446](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/event_processing/publication.rs#L398-L446)。本轮未运行业务测试、正式入口或真人验收；测试定义及此前结构 CI 不能作为本卡验收通过。
- 核对日期与基线：2026-10-17；需求与源码固定 `3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9`；复查 main `bab8990cef3b42fe5a0a5538b5dd0c80ca3b19f5` 仅文档增量，相关源码未变；本轮仅静态追链。
- 剩余范围：仍未核清多目的地 branch 的权威 output-bundle 身份、物理容量/终端准入、显式 split fan-out、failed-leg pending/residual 与全部恢复边界；需相应生产调用链及固定候选负例/端到端验收。

<a id="root-sc21-backpressure"></a>
#### 功能状态卡：有限缓冲与背压

Trace ID: O7-REQ-65e2849e-3b51-4440-a5dd-78cdd7c0692a

- 主责范围：仅 [SC-21](prd.md#sc-21) 的“下游不可用或缓冲满按声明规则保持、入缓冲或原子拒绝，不静默丢弃、瞬移、无限堆积或伪造完成”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：已覆盖
- 实现状态：未实现
- 系统设计依据：2026-10-19 设计核对：[背压](../../world-runtime/runtime/industrial-work-graph-and-recipe-lifecycle.design.md#industrial-backpressure-terminal)。专题 §2.1 与 §11.1 按原 Trace ID 承接本条义务并列出目标验证；该结论仅为设计覆盖，代码实现与运行证据仍按本卡实现状态及剩余范围记录。
- 实现与验证依据：当前默认/内置模块生产路径静态闭合：原SC正文L238限定每条中间品边：下游不可用或buffer满时拒绝新的上游承诺。现有显式route不可用/满可在物理运输launch前拒绝并保持源材料，但该单transit guard不观察recipe的下游阶段/目的buffer，也不反馈阻止新的上游生产承诺；recipe completion仍在普通账本checked_add后直接产出。数值溢出拒绝不是物理有限buffer，本卡适用范围内背压producer尚未建立。 [m4-authority](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/doc/world-simulator/m4/industrial-resource-flow-contract.prd.md#L78-L110)；[plan-schema](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_wasm_abi/src/economy.rs#L215-L230)；[recipe-producer](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/world/economy.rs#L373-L433)；[recipe-complete](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state/industry_transition/recipe_lifecycle.rs#L369-L577)；[output-capacity](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state/apply_domain_event_industry_helpers.rs#L87-L119)；[transit-admission](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/world/event_processing/action_to_event_core.rs#L553-L610)；[route-plan](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/world/logistics.rs#L214-L242)；[transit-reserve](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state/industry_transition/material_transit.rs#L44-L115)；[logistics-write](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state/industry_transition/material_transit.rs#L151-L271)。本轮未运行业务测试、模型或部署；测试定义与历史CI不代签本卡。
- 核对日期与基线：2026-10-17（同本节 `8bbce1b1 / PR #4844` 前轮 `e90829da` 复验静态审读基线与环境，未执行运行验收）。
- 剩余范围：在本卡完整适用范围内交付并验证：每条中间品边声明有限buffer和确定性背压规则；下游不可用/满时保持未消费投入、入有余量buffer或原子拒绝；不丢弃/瞬移/无限堆积/自动改道/伪造下游完成。结论限当前仓库默认/内置模块，不推断未提供的线上自定义artifact；原SC与§5.1验收义务全部保留。 实施待安排： [Refs #4856](https://github.com/nil-studio/oasis7/issues/4856)；本状态审查不关闭该任务。

<a id="root-sc21-cutover"></a>
#### 功能状态卡：工业 cutover 的旧工作处置

Trace ID: O7-REQ-38521519-d028-4768-abc5-723e239192c4

- 主责范围：仅 [SC-21](prd.md#sc-21) 的“单一 cutover 为旧 hold、在制、在途和缓冲批次产生一次显式处置；不支持的迁移 fail closed，支持的 handoff/conversion 保留父 receipt、数量与损耗”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 共同因果条件：[工业任务续接与因果换向](#root-sc20-jobcontinue)（Trace refs: O7-REQ-15abc2d8-2dc7-43ed-bb20-895dc11e8452）；这里不重复声明其身份。
- 系统设计状态：已覆盖
- 实现状态：未实现
- 系统设计依据：2026-10-19 设计核对：[cutover](../../world-runtime/runtime/industrial-work-graph-and-recipe-lifecycle.design.md#industrial-cutover)。专题 §2.1 与 §11.1 按原 Trace ID 承接本条义务并列出目标验证；该结论仅为设计覆盖，代码实现与运行证据仍按本卡实现状态及剩余范围记录。
- 实现与验证依据：当前默认/内置模块生产路径静态闭合：工厂pause及普通recipe pending/settled、transit receipt各独立工作；没有cutover boundary或old/new candidate parent linkage，不能把停机或重新ScheduleRecipe称作cutover。 [authority-root](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/doc/world-runtime/prd.md#L398-L409)；[m4-authority](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/doc/world-simulator/m4/industrial-resource-flow-contract.prd.md#L78-L110)；[job-schema](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state.rs#L189-L220)；[recipe-pause](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state/industry_transition/recipe_lifecycle.rs#L15-L75)；[recipe-complete](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state/industry_transition/recipe_lifecycle.rs#L369-L577)；[logistics-write](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state/industry_transition/material_transit.rs#L151-L271)；[restore](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/world/persistence.rs#L732-L766)。本轮未运行业务测试、模型或部署；测试定义与历史CI不代签本卡。
- 核对日期与基线：2026-10-17（同本节 `8bbce1b1 / PR #4844` 前轮 `e90829da` 复验静态审读基线与环境，未执行运行验收）。
- 剩余范围：在本卡完整适用范围内交付并验证：单一权威cutover区分旧/新候选并固定稳定顺序；旧hold/WIP/transit/buffer各显式单次处置；不支持迁移fail closed；支持handoff/conversion保留父receipt、旧新身份、数量/损耗/原因；恢复与replay不重复释放/生产/交付或重开旧候选。结论限当前仓库默认/内置模块，不推断未提供的线上自定义artifact；原SC与§5.1验收义务全部保留。 实施待安排： [Refs #4856](https://github.com/nil-studio/oasis7/issues/4856)；本状态审查不关闭该任务。

<a id="root-sc21-terminal"></a>
#### 功能状态卡：有限终端账本与失效处置

Trace ID: O7-REQ-012b7904-2468-48c6-996d-14698aa7f798

- 主责范围：仅 [SC-21](prd.md#sc-21) 的“最终产物仅进入 owner-bound 有限账本、明确交付承诺或受支持的 hold/quarantine；终端失效保持有界 blocked/待交付或原子拒绝，不产生无限库存”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：已覆盖
- 实现状态：部分实现
- 系统设计依据：2026-10-19 设计核对：[终端](../../world-runtime/runtime/industrial-work-graph-and-recipe-lifecycle.design.md#industrial-backpressure-terminal)。专题 §2.1 与 §11.1 按原 Trace ID 承接本条义务并列出目标验证；该结论仅为设计覆盖，代码实现与运行证据仍按本卡实现状态及剩余范围记录。
- 实现与验证依据：2026-11-17 静态核对 main `197de1b2f2a29afc60ff192530bd34bde8640fc3`。原生[输出容量守卫](https://github.com/nil-studio/oasis7/blob/197de1b2f2a29afc60ff192530bd34bde8640fc3/crates/oasis7_world_state/src/world_rules/industrial_work_start.rs)按各材料计入同目的账本余额及 pending outputs；[完成守卫](https://github.com/nil-studio/oasis7/blob/197de1b2f2a29afc60ff192530bd34bde8640fc3/crates/oasis7_world_state/src/world_rules/industrial_completion.rs)重核准确 root/job、owner、原目的地和有限容量。这是有限终端的直接子集；全部 delivery/hold/quarantine、跨工作处置及跨入口恢复尚未完成本卡验收。 [局部测试定义](https://github.com/nil-studio/oasis7/blob/197de1b2f2a29afc60ff192530bd34bde8640fc3/crates/oasis7_runtime/src/world_rules/industrial_work_admission/tests/lifecycle.rs)仅作为实现定位；本轮未运行业务测试，不宣称同候选验收通过。
- 历史实现与验证依据（2026-10-17）：当前默认/内置模块生产路径静态闭合：factory output ledger绑定与单job完成receipt确已存在，但该ledger没有产品意义的有限capacity/disposition；i64上界不是terminal admission。不得以owner-bound一词将缺少“有限”的整个子承诺算已实现。 [authority-root](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/doc/world-runtime/prd.md#L398-L409)；[m4-authority](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/doc/world-simulator/m4/industrial-resource-flow-contract.prd.md#L78-L110)；[recipe-start](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state/industry_transition/recipe_lifecycle.rs#L183-L220)；[recipe-complete](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state/industry_transition/recipe_lifecycle.rs#L369-L577)；[output-capacity](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state/apply_domain_event_industry_helpers.rs#L87-L119)；[logistics-write](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state/industry_transition/material_transit.rs#L151-L271)；[restore](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/world/persistence.rs#L732-L766)。本轮未运行业务测试、模型或部署；测试定义与历史CI不代签本卡。
- 历史核对日期与基线：2026-10-17（同本节 `8bbce1b1 / PR #4844` 前轮 `e90829da` 复验静态审读基线）。
- 剩余范围：复用上述原生子集，在本卡完整适用范围内补齐并验证：最终产物仅进入owner-bound有限ledger/buffer、明确delivery或支持hold/quarantine；terminal owner/容量/资格失效时有界blocked/待交付或产出前原子拒绝；production与delivery/market/service/需求/奖励settlement分离；无无限库存与重复容量释放，恢复保留义务。结论限当前仓库默认/内置模块，不推断未提供的线上自定义artifact；原SC与§5.1验收义务全部保留。 实施待安排： [Refs #4856](https://github.com/nil-studio/oasis7/issues/4856)；本状态审查不关闭该任务。

<a id="root-sc22-maintchoice"></a>
#### 功能状态卡：维护与停机的受支持选择

Trace ID: O7-REQ-cfbe031b-99ce-419b-a3b4-bc63e066e085

- 主责范围：仅 [SC-22](prd.md#sc-22) 的“排产前比较 maintain_before_run/run_at_risk/reduce_load/defer 中实际支持者，并说明成本/占用、产出/复查、风险、可撤回性与推荐理由”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：未核实
- 实现状态：部分实现
- 系统设计依据：同本节共同设计核对 B（M4 工业报价与恢复边界，未直接锚定本条 root SC）。
- 实现与验证依据：2026-10-17 固定候选静态复核：FactoryMaintained生产准备校验operator/正数parts/耐久上限，实际扣硬件并修复durability，直接覆盖受支持维护选择；维护/停机/替换/回收四类玩家比较、撤回和全部副作用边界尚未闭合。 源码/测试定位：[factory_lifecycle.rs:574–645](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/state/industry_transition/factory_lifecycle.rs#L574-L645)；[factory_lifecycle.rs:662–757](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/state/industry_transition/factory_lifecycle.rs#L662-L757)；[factory_lifecycle.rs:41–73](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/state/industry_transition/factory_lifecycle.rs#L41-L73)。测试定义不等于执行通过；本次未运行业务测试，同候选 CI 的业务测试组 skipped，不能代签本卡验收。
- 核对日期与基线：2026-10-17（同本节 `3c0a31a6` 静态审读基线与环境，未执行业务运行验收）。
- 剩余范围：排产前比较 maintain_before_run/run_at_risk/reduce_load/defer 中实际支持者，并说明成本/占用、产出/复查、风险、可撤回性与推荐理由的精确专业分配/验证关系、当前实现和实际验收仍由 §5.1 对应 owner 核定；不得以根 SC 的局部或历史结果代签。

<a id="root-sc22-maintunknown"></a>
#### 功能状态卡：维护 unknown 的提交边界

Trace ID: O7-REQ-2684e207-9424-41df-93a5-80bd8f541251

- 主责范围：仅 [SC-22](prd.md#sc-22) 的“maintenance_not_tracked 不伪造安全；unknown 时不可逆候选不得 selectable，原子拒绝或无隐式 hold 的有界 pending；只有明确 profile 支持的 at-risk/unknown 路径可显示”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：未核实
- 实现状态：部分实现
- 系统设计依据：同本节共同设计核对 B（M4 工业报价与恢复边界，未直接锚定本条 root SC）。
- 实现与验证依据：2026-10-17 第四轮生产链静态复核：已核清实际 Viewer 报价链的直接展示子义务：ScheduleRecipeQuoteGameplayPanel 接到 quote card，卡片明确显示“本次预估未跟踪维护压力”，并把风险标为电力风险；server 从当前 runtime 形成 preflight，经 DTO 到该读面。该“不伪造维护已跟踪”的限定展示已实现。 精确源码：[actions_schedule_quote.rs:183–226](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/simulator/kernel/actions_schedule_quote.rs#L183-L226)；[schedule_recipe_quote.rs:196–230](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/viewer/runtime_live/schedule_recipe_quote.rs#L196-L230)；[schedule_recipe_quote.rs:19–40](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_proto/src/viewer/schedule_recipe_quote.rs#L19-L40)；[legacy_core.js:198–207](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_viewer/software_safe_src/legacy_core.js#L198-L207)；[viewer_quote_protocol_facade.js:36–39](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_viewer/software_safe_src/viewer_quote_protocol_facade.js#L36-L39)；[schedule_recipe_quote_state.js:3–8](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_viewer/software_safe_src/schedule_recipe_quote_state.js#L3-L8)；[viewer_app.jsx:2698–2705](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_viewer/software_safe_src/viewer_app.jsx#L2698-L2705)；[gameplay_quote_panels.jsx:9–14](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_viewer/software_safe_src/gameplay_quote_panels.jsx#L9-L14)；[schedule_recipe_quote_card.jsx:4–18](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_viewer/software_safe_src/schedule_recipe_quote_card.jsx#L4-L18)；[action_to_event_economy.rs:435–585](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/event_processing/action_to_event_economy.rs#L435-L585)。本轮生产切片的交付 PR 映射尚未核清；本轮未执行业务测试；本判定基于直接实现子范围，不把未运行作为保留未知的理由，也不以相邻机制代签本卡。
- 核对日期与基线：2026-10-17（同本节 `3c0a31a6 / bab8990c` 静态审读基线与环境，未执行业务/GUI 验收）。
- 剩余范围：未核清 maintenance unknown 对不可逆候选的 selectable/提交 gate、无隐式 hold 的有界 pending/next_recheck 与 profile 明示 at-risk 路径。现有 simulator quote 用 unchanged/continue_production 等字段，实际 ScheduleRecipe 准入没有在已审链中消费 maintenance unknown authority；UI 告知不能代签提交安全或 pure API/Agent 同义。 原 SC/§5.1 适用验收全部保留；运行与跨入口完整验收仍待执行。

<a id="root-sc23-buildquote"></a>
#### 功能状态卡：建设报价身份与承诺包

Trace ID: O7-REQ-4507fa71-95c4-404a-969a-c15c08dbeccc

- 主责范围：仅 [SC-23](prd.md#sc-23) 的“报价只读绑定 owner/site/kind/id、candidate/config/world revision、quote correlation；比较真实建造/补料/移站/补电/延期，公开全部输入、电力、boundary、blocker 和目标关联”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：未核实
- 实现状态：部分实现
- 系统设计依据：同本节共同设计核对 B（M4 工业报价与恢复边界，未直接锚定本条 root SC）。
- 实现与验证依据：2026-10-17 固定候选静态复核：公开construction quote在私有World clone上校验唯一grant、绑定decision、调用真实action_to_event，读取材料/电力和site authority返回conditional报价，直接支持无写入报价与承诺包子范围；多候选比较、correlation与所有入口字段闭环仍未核清。 源码/测试定位：[builtin_factory_quote.rs:10–100](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/builtin_factory_quote.rs#L10-L100)；[receipts.rs:1–90](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/tests/economy_factory_lifecycle/receipts.rs#L1-L90)。测试定义不等于执行通过；本次未运行业务测试，同候选 CI 的业务测试组 skipped，不能代签本卡验收。
- 核对日期与基线：2026-10-17（同本节 `3c0a31a6` 静态审读基线与环境，未执行业务运行验收）。
- 剩余范围：报价只读绑定 owner/site/kind/id、candidate/config/world revision、quote correlation；比较真实建造/补料/移站/补电/延期，公开全部输入、电力、boundary、blocker 和目标关联的精确专业分配/验证关系、当前实现和实际验收仍由 §5.1 对应 owner 核定；不得以根 SC 的局部或历史结果代签。

<a id="root-sc23-buildpower"></a>
#### 功能状态卡：四类建设 power mode 边界

Trace ID: O7-REQ-8931e5de-af90-4c6a-8c2e-d21930e1a4ef

- 主责范围：仅 [SC-23](prd.md#sc-23) 的“各 mode 的 sink/hold/revalidation/best-effort/争用/unknown 分别验证；建设、配方、维护和 battery runway 分层，PowerPlant 仅 profile output boundary 后生效，入口事实同义”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：未核实
- 实现状态：部分实现
- 系统设计依据：同本节共同设计核对 B（M4 工业报价与恢复边界，未直接锚定本条 root SC）。
- 实现与验证依据：2026-10-17 固定候选静态复核：真实建设action生成power obligation；FactoryBuildStarted准备层明确要求StartOnlySink、校验canonical power profile修订/金额/mode一致，并从builder实际扣Electricity，直接覆盖StartOnlySink子范围；其他三种mode、争用/unknown、PowerPlant output boundary及跨入口分层尚未核清。 源码/测试定位：[builtin_factory_quote.rs:10–100](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/builtin_factory_quote.rs#L10-L100)；[receipts.rs:1–90](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/tests/economy_factory_lifecycle/receipts.rs#L1-L90)；[action_to_event_economy_factory.rs:195–321](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/event_processing/action_to_event_economy_factory.rs#L195-L321)；[factory_lifecycle.rs:290–344](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/state/industry_transition/factory_lifecycle.rs#L290-L344)；[factory_lifecycle.rs:390–410](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/state/industry_transition/factory_lifecycle.rs#L390-L410)。测试定义不等于执行通过；本次未运行业务测试，同候选 CI 的业务测试组 skipped，不能代签本卡验收。
- 核对日期与基线：2026-10-17（同本节 `3c0a31a6` 静态审读基线与环境，未执行业务运行验收）。
- 剩余范围：各 mode 的 sink/hold/revalidation/best-effort/争用/unknown 分别验证；建设、配方、维护和 battery runway 分层，PowerPlant 仅 profile output boundary 后生效，入口事实同义的精确专业分配/验证关系、当前实现和实际验收仍由 §5.1 对应 owner 核定；不得以根 SC 的局部或历史结果代签。

<a id="root-sc24-recipestate"></a>
#### 功能状态卡：六状态配方准入

Trace ID: O7-REQ-e912cdd3-0222-4a88-b920-983a4118a6d1

- 主责范围：仅 [SC-24](prd.md#sc-24) 的“pending_validation/validated_pending_admission/active/restricted/retiring/retired 及转换可读；blocker reason 不新增状态，生效前无效果，Agent 只在授权内提议确认”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：已覆盖
- 实现状态：未实现
- 系统设计依据：2026-10-19 设计核对：[配方转换](../../world-runtime/runtime/industrial-work-graph-and-recipe-lifecycle.design.md#recipe-lifecycle)。专题 §2.1 与 §11.1 按原 Trace ID 承接本条义务并列出目标验证；该结论仅为设计覆盖，代码实现与运行证据仍按本卡实现状态及剩余范围记录。
- 实现与验证依据：当前默认/内置模块生产路径静态闭合：RecipeProfileV1实际是四字段调参profile，治理和module release写同一map，schedule只读stage_gate/tags；模块发布状态不等于配方六状态。通用operator gate不代签六状态workflow内Agent权限承诺。 [profile-schema](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_wasm_abi/src/economy.rs#L75-L86)；[profile-govern](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/world/event_processing/action_to_event_economy_profiles.rs#L154-L201)；[profile-write](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state/module_release_transition.rs#L605-L623)；[profile-install](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state/module_release_transition.rs#L61-L69)；[profile-release](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/world/module_actions/release_support.rs#L512-L532)；[profile-bootstrap](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/world/resources.rs#L888-L898)；[native-recipe-command](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/world/event_processing/action_to_event_economy.rs#L435-L584)；[profile-projection](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state/projection.rs#L730-L748)；[restore](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/world/persistence.rs#L732-L766)。本轮未运行业务测试、模型或部署；测试定义与历史CI不代签本卡。
- 核对日期与基线：2026-10-17（同本节 `8bbce1b1 / PR #4844` 前轮 `e90829da` 复验静态审读基线与环境，未执行运行验收）。
- 剩余范围：在本卡完整适用范围内交付并验证：pending_validation/validated_pending_admission/active/restricted/retiring/retired与转换可读；blocker reason不新增状态；生效前无recipe效果；Agent仅在授权内提议/确认。结论限当前仓库默认/内置模块，不推断未提供的线上自定义artifact；原SC与§5.1验收义务全部保留。 实施待安排： [Refs #4856](https://github.com/nil-studio/oasis7/issues/4856)；本状态审查不关闭该任务。

<a id="root-sc24-recipeversion"></a>
#### 功能状态卡：任务不可变配方版本与绑定

Trace ID: O7-REQ-70481f2f-9b55-4b99-afde-b4d451843d1d

- 主责范围：仅 [SC-24](prd.md#sc-24) 的“每个 accepted 任务固定不可变 recipe version/authority，并与 factory capability、输入批次、物流路径、output bundle 和 terminal purpose 关联”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 共同因果条件：[工业任务续接与因果换向](#root-sc20-jobcontinue)（Trace refs: O7-REQ-15abc2d8-2dc7-43ed-bb20-895dc11e8452）；这里不重复声明其身份。
- 系统设计状态：未核实
- 实现状态：部分实现
- 系统设计依据：同本节共同设计核对 B（M4 工业报价与恢复边界，未直接锚定本条 root SC）。
- 实现与验证依据：2026-10-17 固定候选静态复核：RecipeStarted 将任务的 recipe ID、产物、输出账本与物流路线/路径等保存为 RecipeJobState；RecipeCompleted 要求其与 pending commitment 一致，直接支持任务配方 ID、产物与物流路径绑定的一部分。CommittedRecipeOrigin 是可选的共识提交关联元数据，不提供 recipe profile version，也不能作为配方 authority 的证据；每个 accepted 任务的不可变版本/authority、factory capability、输入批次谱系及 terminal purpose 的完整关联仍未核清。源码/测试定位：[state.rs:189–220](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/state.rs#L189-L220)；[recipe_lifecycle.rs:330–353](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/state/industry_transition/recipe_lifecycle.rs#L330-L353)；[recipe_lifecycle.rs:438–454](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/state/industry_transition/recipe_lifecycle.rs#L438-L454)；[events.rs:78–103](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/events.rs#L78-L103)；[actions.rs:15–40](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/actions.rs#L15-L40)；[receipts.rs:1–90](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/tests/economy_factory_lifecycle/receipts.rs#L1-L90)。测试定义不等于执行通过；本次未运行业务测试，同候选 CI 的业务测试组 skipped，不能代签本卡验收。
- 核对日期与基线：2026-10-17（同本节 `3c0a31a6` 静态审读基线与环境，未执行业务运行验收）。
- 剩余范围：核清每个 accepted 任务的不可变 recipe version/authority、factory capability、输入批次谱系与 terminal purpose 的完整关联，以及已有任务配方 ID、产物和物流路径绑定在全部适用入口、失败与恢复条件下的验收；精确专业分配/验证关系仍由 §5.1 对应 owner 核定，不得以根 SC 的局部或历史结果代签。

<a id="root-sc24-recipedispose"></a>
#### 功能状态卡：配方生命周期六类工作处置

Trace ID: O7-REQ-df2f1a58-f435-4e86-b6c1-810f13f8267d

- 主责范围：仅 [SC-24](prd.md#sc-24) 的“新排程、accepted未sink、WIP、transit、buffer、terminal-pending 分别按状态和 profile 处置；retiring/retired 禁止新排程保留历史，successor 不自动迁移，terminal义务不静默改绑或提前结算”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：已覆盖
- 实现状态：未实现
- 系统设计依据：2026-10-19 设计核对：[动作矩阵](../../world-runtime/runtime/industrial-work-graph-and-recipe-lifecycle.design.md#recipe-work-disposition)。专题 §2.1 与 §11.1 按原 Trace ID 承接本条义务并列出目标验证；该结论仅为设计覆盖，代码实现与运行证据仍按本卡实现状态及剩余范围记录。
- 实现与验证依据：当前默认/内置模块生产路径静态闭合：配方治理不产生retiring/retired/successor状态；ScheduleRecipe没有按这些状态分类consumer。retired_factory检查属于设施回收，product_validation单job consumed_lost属于失败处置，都不构成本卡recipe lifecycle六类工作处置。 [profile-schema](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_wasm_abi/src/economy.rs#L75-L86)；[profile-write](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state/module_release_transition.rs#L605-L623)；[profile-release](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/world/module_actions/release_support.rs#L512-L532)；[native-recipe-command](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/world/event_processing/action_to_event_economy.rs#L435-L584)；[recipe-pause](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state/industry_transition/recipe_lifecycle.rs#L15-L75)；[recipe-complete](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state/industry_transition/recipe_lifecycle.rs#L369-L577)；[logistics-write](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state/industry_transition/material_transit.rs#L151-L271)；[profile-projection](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state/projection.rs#L730-L748)；[restore](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/world/persistence.rs#L732-L766)。本轮未运行业务测试、模型或部署；测试定义与历史CI不代签本卡。
- 核对日期与基线：2026-10-17（同本节 `8bbce1b1 / PR #4844` 前轮 `e90829da` 复验静态审读基线与环境，未执行运行验收）。
- 剩余范围：在本卡完整适用范围内交付并验证：新排程/accepted未sink/WIP/transit/buffer/terminal-pending按recipe状态与profile分别处置；retiring/retired阻止新排程且保留历史；successor不自动迁移旧工作；terminal数量/recipient/destination/admission/capacity/provenance不静默改绑或提前结算。结论限当前仓库默认/内置模块，不推断未提供的线上自定义artifact；原SC与§5.1验收义务全部保留。 实施待安排： [Refs #4856](https://github.com/nil-studio/oasis7/issues/4856)；本状态审查不关闭该任务。

<a id="root-sc25-factorychoice"></a>
#### 功能状态卡：已建成工厂能力选择

Trace ID: O7-REQ-8a215d9f-cefc-4d06-82f3-935c44454558

- 主责范围：仅 [SC-25](prd.md#sc-25) 的“比较真实 upgrade/reconfigure/run_current/reduce_or_defer/retire_and_rebuild/defer，明确成本、占用、产出、时延、风险、可撤回性及推荐理由”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：未核实
- 实现状态：未实现
- 系统设计依据：同本节共同设计核对 B（M4 工业报价与恢复边界，未直接锚定本条 root SC）。
- 实现与验证依据：2026-10-17 固定main静态生产链复核（当前仓库默认/内置合同）：当前动作只提供独立维护/回收/暂停/排程；M4 factory模板返回建厂decision，现有producer未建立这组可比较能力候选。 单动作报价与job不含能力候选和五类存量承诺；目标root/window/terminal等仍明确未具备。 普通quote确只读且动作会重验，但缺能力选择身份/选择提交consumer；不把相邻报价当该前提内交付。 正向入口与实际写点：[action-family](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_agent_api/src/world_action/action.rs#L486-L560)；[abi-profile](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_wasm_abi/src/economy.rs#L48-L127)；[viewer-consumer](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_viewer/software_safe_src/schedule_recipe_quote_card.jsx#L10-L28)；[recipe-quote](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_agent_api/src/world_quote/recipe.rs#L2-L78)；[factory-quote](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_agent_api/src/world_quote/factory.rs#L2-L112)；[job-schema](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state.rs#L189-L220)；[authority-root](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/doc/world-runtime/prd.md#L398-L409)；[quote-producer](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/world/builtin_recipe_quote.rs#L11-L119)；[native-recipe-command](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/world/event_processing/action_to_event_economy.rs#L435-L584)；[module-recipe-command](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/world/economy.rs#L129-L370)。本轮未执行业务/GUI/Agent验收；不把既有普通quote、维护/回收、profile治理、job去重或文档治理PR当作本卡已交付子义务。
- 核对日期与基线：2026-10-17（同本节 `8bbce1b1 / PR #4844` 148 源静态审读基线与环境，未执行业务/部署验收）。
- 剩余范围：实现本卡专业合同：当前工厂能力的upgrade/reconfigure/run_current/reduce_or_defer/retire_and_rebuild/defer比较；逐候选成本、机会成本、影响五类存量、撤回性、风险/recheck；只读预览→fresh authority提交/unknown fail closed。原SC及§5.1全部适用验收保持，需随后取得同候选Viewer/pure API/Agent与恢复/重放证据。结论限当前默认内置路径，不覆盖未提供的线上自定义artifact。

<a id="root-sc25-factorydispose"></a>
#### 功能状态卡：五类存量工作合法处置

Trace ID: O7-REQ-aa02140c-4e3d-411e-97ba-28ad19830c5b

- 主责范围：仅 [SC-25](prd.md#sc-25) 的“accepted-unstarted/WIP/transit/buffer/terminal-pending 各仅 profile支持的单次处置；retiring/retired 禁新排程，successor需授权fresh conversion，不静默退款/销毁/复制或提前terminal settlement”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：未核实
- 实现状态：部分实现
- 系统设计依据：同本节共同设计核对 B（M4 工业报价与恢复边界，未直接锚定本条 root SC）。
- 实现与验证依据：2026-10-17 第四轮生产链静态复核：已核清退役禁止新排程的直接子义务：回收 dispatcher 与 reducer 均拒绝仍有 pending recipe 的工厂；成功后移除 factory、记录 retired identity，RecipeStarted reducer 拒绝 retired factory。现有回收不会把在制 recipe 静默当作完成或退款。 精确源码：[action_to_event_economy.rs:356–435](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/event_processing/action_to_event_economy.rs#L356-L435)；[factory_lifecycle.rs:694–713](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/state/industry_transition/factory_lifecycle.rs#L694-L713)；[factory_lifecycle.rs:744–813](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/state/industry_transition/factory_lifecycle.rs#L744-L813)；[recipe_lifecycle.rs:148–160](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/state/industry_transition/recipe_lifecycle.rs#L148-L160)；[apply_domain_event_industry.rs:25–40](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/state/apply_domain_event_industry.rs#L25-L40)；[publication.rs:198–220](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/event_processing/publication.rs#L198-L220)。本轮生产切片的交付 PR 映射尚未核清；本轮未执行业务测试；本判定基于直接实现子范围，不把未运行作为保留未知的理由，也不以相邻机制代签本卡。
- 核对日期与基线：2026-10-17（同本节 `3c0a31a6 / bab8990c` 静态审读基线与环境，未执行业务/GUI 验收）。
- 剩余范围：这只覆盖无 active recipe 时回收及 retired 禁新排程，不是五类存量逐项处置。accepted-unstarted/WIP/transit/buffer/terminal-pending 的 profile 处置 receipt、retiring 阶段、successor 授权/fresh conversion 与 terminal recipient/admission/capacity/provenance 保持链仍未闭合。 原 SC/§5.1 适用验收全部保留；运行与跨入口完整验收仍待执行。

<a id="root-sc25-factorystate"></a>
#### 功能状态卡：工厂状态与单次变更

Trace ID: O7-REQ-df369b38-4338-4207-b6e0-60cfba3f12cb

- 主责范围：仅 [SC-25](prd.md#sc-25) 的“operational/reconfiguration_pending/reconfiguring/degraded/retiring/retired 产品状态可读；degraded 新工作须 profile at-risk；upgrade/retire/release/cutover/replay 不重复或复活旧candidate”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：未核实
- 实现状态：部分实现
- 系统设计依据：同本节共同设计核对 B（M4 工业报价与恢复边界，未直接锚定本条 root SC）。
- 实现与验证依据：2026-10-17 第四轮生产链静态复核：已核清 native 工厂回收的单次变更/不复活子范围：FactoryRecycled 与持久 recycle receipt 比对，冲突拒绝；同 retired identity 重放不再 credit，成功持久化 retired set；BuildFactory 准入和 build-start/built reducer 均拒绝复活 retired ID。 精确源码：[factory_lifecycle.rs:122–156](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/state/industry_transition/factory_lifecycle.rs#L122-L156)；[factory_lifecycle.rs:672–690](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/state/industry_transition/factory_lifecycle.rs#L672-L690)；[factory_lifecycle.rs:797–813](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/state/industry_transition/factory_lifecycle.rs#L797-L813)；[factory_lifecycle.rs:205–211](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/state/industry_transition/factory_lifecycle.rs#L205-L211)；[factory_lifecycle.rs:472–478](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/state/industry_transition/factory_lifecycle.rs#L472-L478)；[action_to_event_economy_factory.rs:75–83](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/event_processing/action_to_event_economy_factory.rs#L75-L83)；[industry_state.rs:196–239](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/state/industry_state.rs#L196-L239)；[publication.rs:398–446](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/event_processing/publication.rs#L398-L446)。本轮生产切片的交付 PR 映射尚未核清；本轮未执行业务测试；本判定基于直接实现子范围，不把未运行作为保留未知的理由，也不以相邻机制代签本卡。
- 核对日期与基线：2026-10-17（同本节 `3c0a31a6 / bab8990c` 静态审读基线与环境，未执行业务/GUI 验收）。
- 剩余范围：现有 FactoryProductionStatus 为 Idle/Running/Blocked/Paused，不等于六类 capability 产品状态；尚未核清六状态读面、degraded at-risk 新工作、upgrade/reconfigure canonical cutover 和 candidate/旧 reservation/W 隔离。回收幂等不代签全部生命周期。 原 SC/§5.1 适用验收全部保留；运行与跨入口完整验收仍待执行。

<a id="root-sc27-discover"></a>
#### 功能状态卡：同快照配方候选发现

Trace ID: O7-REQ-d0c8d71e-dae0-405f-8b01-c6d573eaf719

- 主责范围：仅 [SC-27](prd.md#sc-27) 的“factory-ready/recipe-missing 后候选来自同权威快照，available/blocked/unknown 互异且同名版本不合并；目标、fit、输入、物流、电力、maintenance、output/terminal、风险/下一步可读”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：未核实
- 实现状态：未实现
- 系统设计依据：同本节共同设计核对 B（M4 工业报价与恢复边界，未直接锚定本条 root SC）。
- 实现与验证依据：2026-10-17 固定main静态生产链复核（当前仓库默认/内置合同）：固定首局gate与按调用者recipe ID选一项的quote不生成可发现版本集合；同名版本分离与三态producer未交付。 已有DTO只表达单项排程与短缺/电力，不能承载版本候选全部authority。 已有Task base/delivery drift是单quote范围；缺discovery result identity和available选择consumer，不能以task pin替代。 正向入口与实际写点：[starter-gate](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state/starter_industrial.rs#L27-L210)；[recipe-quote](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_agent_api/src/world_quote/recipe.rs#L2-L78)；[abi-profile](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_wasm_abi/src/economy.rs#L48-L127)；[abi-plan](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_wasm_abi/src/economy.rs#L209-L244)；[viewer-dto](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_proto/src/viewer/schedule_recipe_quote.rs#L5-L40)；[viewer-consumer](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_viewer/software_safe_src/schedule_recipe_quote_card.jsx#L10-L28)；[task-quote](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_chain_runtime/src/bin/oasis7_chain_runtime/world_service_private_recipe_quote.rs#L5-L78)；[task-quote-schema](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_client_api/src/world_service/task_recipe_quote.rs#L14-L89)；[native-recipe-command](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/world/event_processing/action_to_event_economy.rs#L435-L584)。本轮未执行业务/GUI/Agent验收；不把既有普通quote、维护/回收、profile治理、job去重或文档治理PR当作本卡已交付子义务。
- 核对日期与基线：2026-10-17（同本节 `8bbce1b1 / PR #4844` 148 源静态审读基线与环境，未执行业务/部署验收）。
- 剩余范围：实现本卡专业合同：factory-ready/recipe-missing驱动同快照版本化候选及三态；每候选完整fit/input/logistics/power/maintenance/output/terminal/risk/recheck；available选择fresh提交；blocked/unknown只读且漂移重发现。原SC及§5.1全部适用验收保持，需随后取得同候选Viewer/pure API/Agent与恢复/重放证据。结论限当前默认内置路径，不覆盖未提供的线上自定义artifact。

<a id="root-sc28-profile"></a>
#### 功能状态卡：完整代表性执行档案

Trace ID: O7-REQ-6951ebb2-04c7-4a7e-a3af-338856dce117

- 主责范围：仅 [SC-28](prd.md#sc-28) 的“同 candidate 的 factory/pinned recipe、两类原料batch/quality/custody、物流、cycle、power、主副产物bundle、terminal与progression完整只读投影；缺authority显示incomplete/unknown/blocked”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：已覆盖
- 实现状态：未实现
- 系统设计依据：[完整可编辑档案 RI-01](../../world-runtime/runtime/representative-industrial-execution-profile.design.md#rie-profile)把已选原生配方、工厂、两类批次/品质/保管、有限物流、合法周期、电力与主副产物收成同一候选；[正常链及两种完成边界 RI-02](../../world-runtime/runtime/representative-industrial-execution-profile.design.md#rie-completion)、[失败恢复 RI-03](../../world-runtime/runtime/representative-industrial-execution-profile.design.md#rie-recovery)与[三阶段 full 扩展 RI-04](../../world-runtime/runtime/representative-industrial-execution-profile.design.md#rie-full)分别承接真实效果、终端用途、幂等/切换和跨窗口 lineage；[Viewer 同义投影](../../world-simulator/viewer/viewer-economic-targets-uiux.design.md#t-eco-04-root-sc28-profile)只消费该原件。样本参数、用途及有限组合策略为本 PR 待 owner 采纳的设计选择，不是历史批准或现成运行能力。
- 设计验证方法：[RIE-M01–04](../../testing/manual/representative-industrial-execution-profile.manual.md#rie-m01)分别核具体档案与独立守恒、P/T 正常路径和三入口、单变量失败/恢复、三阶段多分支/cutover/长期恢复；保留原 SC-28 与 §5.1 的 required/full 义务，设计走查不代签运行、素材或真人理解。
- 本次设计核对：2026-11-06；输入 main `37f7719f6a68b23c6f8f6632571d82ce33a1b4e6` 与本次目标档案及方法；仅接收本卡设计，原 Trace、SC 正文、实现状态/依据、历史基线和剩余实现范围保留。
- 既有设计复核边界（历史保留）：已核对 [M4 工业设计 §6](../../world-simulator/m4/industrial-resource-flow-contract.design.md#industrial-quote-calculation-design)、[方案绑定](../../world-simulator/m4/industrial-resource-flow-contract.design.md#starter-quote-submit-binding)与[恢复映射](../../world-simulator/m4/industrial-resource-flow-contract.design.md#request-outcome-observation-separation)。这些设计精确承接的是报价净缺口/消费账本、首局同参数提交和未知结果恢复；其分配表显式排除完整工业执行系统。对应 M4 专业 PRD 有更广目标，不能据此将本独立义务的系统设计判为完整。相关设计的存在不代表本要求已完整覆盖。
- 实现与验证依据：2026-10-17 固定main静态生产链复核（当前仓库默认/内置合同）：存在材料kind/quantity、周期、电力和主副产物；required-parent batch/custody、bundle/terminal identity是明确目标；未组成完整profile producer。 报价的rejection和维护not tracked不等于完整profile completeness gating；profile-specific DTO/consumer未交付。 现有production milestone不是完整profile terminal-admission，两完成边界/因果新candidate不能由job完成代签。 正向入口与实际写点：[abi-profile](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_wasm_abi/src/economy.rs#L48-L127)；[abi-plan](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_wasm_abi/src/economy.rs#L209-L244)；[job-schema](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state.rs#L189-L220)；[recipe-quote](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_agent_api/src/world_quote/recipe.rs#L2-L78)；[authority-root](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/doc/world-runtime/prd.md#L398-L409)；[viewer-dto](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_proto/src/viewer/schedule_recipe_quote.rs#L5-L40)；[viewer-consumer](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_viewer/software_safe_src/schedule_recipe_quote_card.jsx#L10-L28)；[api-projection](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/world_service/projection.rs#L10-L140)；[recipe-write](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state/industry_transition/recipe_lifecycle.rs#L325-L577)；[logistics-write](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state/industry_transition/material_transit.rs#L151-L271)；[viewer-projection](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/viewer/runtime_live/gameplay_snapshot.rs#L291-L375)。本轮未执行业务/GUI/Agent验收；不把既有普通quote、维护/回收、profile治理、job去重或文档治理PR当作本卡已交付子义务。
- 核对日期与基线：2026-10-17（同本节 `8bbce1b1 / PR #4844` 148 源静态审读基线与环境，未执行业务/部署验收）。
- 剩余范围：实现本卡专业合同：同candidate完整factory/pinned recipe/两类input batch-quality-custody/logistics/cycle/power/output/terminal/progression投影；任一authority缺失即incomplete/unknown/blocked，不宣称可排程或交付；两类完成边界、无选择无hold、因果新candidate W=0及三入口同义。原SC及§5.1全部适用验收保持，需随后取得同候选Viewer/pure API/Agent与恢复/重放证据。结论限当前默认内置路径，不覆盖未提供的线上自定义artifact。

<a id="root-sc29-sitecompare"></a>
#### 功能状态卡：同目标双站点比较

Trace ID: O7-REQ-982fc046-c8dc-43d1-bc0c-8b6bd3e0244b

- 主责范围：仅 [SC-29](prd.md#sc-29) 的“至少两个合法site比较输入/输出路径、容量损耗、电力、terminal、建设成本、交付风险和扩张机会成本，available/blocked/unknown可分”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：未核实
- 实现状态：未实现
- 系统设计依据：同本节共同设计核对 B（M4 工业报价与恢复边界，未直接锚定本条 root SC）。
- 实现与验证依据：2026-10-17 固定main静态生产链复核（当前仓库默认/内置合同）：单site建造quote可给真实成本/authority，但没有同目标site候选集合及比较producer。 建设DTO只给建设事实与成本；缺同目标输入输出拓扑与terminal/机会成本聚合。 既有读面不消费site比较DTO，不把注册站点或手填单站点报价称为比较交付。 正向入口与实际写点：[factory-quote](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_agent_api/src/world_quote/factory.rs#L2-L112)；[factory-admission](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/world/event_processing/action_to_event_economy_factory.rs#L7-L323)；[abi-profile](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_wasm_abi/src/economy.rs#L48-L127)；[authority-root](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/doc/world-runtime/prd.md#L398-L409)；[viewer-consumer](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_viewer/software_safe_src/schedule_recipe_quote_card.jsx#L10-L28)；[api-projection](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/world_service/projection.rs#L10-L140)；[viewer-projection](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/viewer/runtime_live/gameplay_snapshot.rs#L291-L375)。本轮未执行业务/GUI/Agent验收；不把既有普通quote、维护/回收、profile治理、job去重或文档治理PR当作本卡已交付子义务。
- 核对日期与基线：2026-10-17（同本节 `8bbce1b1 / PR #4844` 148 源静态审读基线与环境，未执行业务/部署验收）。
- 剩余范围：实现本卡专业合同：同工业目标至少两个合法site比较且三态分离；input/output paths、capacity/loss、power/terminal、风险与扩张机会成本；玩家同义可读选择、明确blocker/recheck/恢复。原SC及§5.1全部适用验收保持，需随后取得同候选Viewer/pure API/Agent与恢复/重放证据。结论限当前默认内置路径，不覆盖未提供的线上自定义artifact。

<a id="root-sc29-siteadvisory"></a>
#### 功能状态卡：advisory topology 与建造前置分离

Trace ID: O7-REQ-328d5c5c-24d4-4bf6-bfd5-d1f968c9fdd2

- 主责范围：仅 [SC-29](prd.md#sc-29) 的“未固定recipe的特定topology仅advisory；只有site facts/profile construction prerequisite进入BuildFactory重验，advisory漂移不阻断建厂而在recipe discovery/ScheduleRecipe重读”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：未核实
- 实现状态：部分实现
- 系统设计依据：同本节共同设计核对 B（M4 工业报价与恢复边界，未直接锚定本条 root SC）。
- 实现与验证依据：2026-10-17 固定main静态复核：原根PRD建造提交条款直接要求fresh site/profile验证和进入ScheduleRecipe后读取recipe topology，不冻结runtime schema。当前[BuildFactory实际准入](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/world/event_processing/action_to_event_economy_factory.rs#L97-L323)从当前authority验证owner/access、location/chunk、factory profile、建设电力和材料，并冻结site/profile义务；[ScheduleRecipe实际准入](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/world/event_processing/action_to_event_economy.rs#L528-L735)另行读取recipe fit/stage、input ledger与显式物流path authority。两者直接支持本卡上述有限子范围，故部分实现，不要求特定DTO名字才承认。单site quote没有完整advisory/recipe-bound construction分类；[固定Assembler额外gate](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/world/event_processing/action_to_event_economy_factory.rs#L7-L13)还依赖starter feasibility，因此不能证明所有unpinned advisory漂移不阻建造。普通quote与profile字段不能代签该剩余跨阶段语义。当前仅静态审读，未取得本卡同候选全量运行证据；本轮未执行业务/GUI/Agent验收。
- 核对日期与基线：2026-10-17（同本节 `8bbce1b1 / PR #4844` 148 源静态审读基线与环境，未执行业务/部署验收）。
- 剩余范围：补齐未固定recipe时advisory estimate与site/profile-declared construction prerequisite的权威分类及unknown/blocked读面；证明仅建设前置漂移才重报价/原子拒绝、unpinned advisory漂移不阻BuildFactory，并在discovery/ScheduleRecipe重读完整input/output/capacity/power/terminal topology；处理固定Assembler额外feasibility gate适用边界。保留原SC/§5.1验收，不把当前site/profile与排程子范围扩大为完整合同。

<a id="root-sc30-subchoice"></a>
#### 功能状态卡：合法替代与 no_legal_substitute

Trace ID: O7-REQ-8a79f47e-f132-4467-8d09-d0ceacaac868

- 主责范围：仅 [SC-30](prd.md#sc-30) 的“区分同料换来源、显式异料替代、换配方；比较数量/ratio/rounding/residual、损耗、power/物流/terminal、value、风险/W/复查；默认禁止异料，未知不伪装degraded安全”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：已覆盖
- 实现状态：未实现
- 系统设计依据：2026-10-19 设计核对：[候选与规则](../../world-runtime/runtime/recipe-substitution-decision-and-conversion.design.md#substitution-candidates)、[接口](../../world-runtime/runtime/recipe-substitution-decision-and-conversion.design.md#substitution-model)。专题 §2.1 与 §11.1 按原 Trace ID 承接本条义务并列出目标验证；该结论仅为设计覆盖，代码实现与运行证据仍按本卡实现状态及剩余范围记录。
- 实现与验证依据：2026-10-17 固定main静态生产链复核（当前仓库默认/内置合同）：当前RecipeProfile及plan为固定材料配比/输入，既有动作无该分类producer或candidate DTO。 单项排程成本可读，但非替代候选的比例、residual或全产出影响比较。 现有材料不足或固定kind检查不能当成profile-declared substitution资格判断；该结果consumer未交付。 正向入口与实际写点：[abi-profile](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_wasm_abi/src/economy.rs#L48-L127)；[abi-plan](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_wasm_abi/src/economy.rs#L209-L244)；[action-family](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_agent_api/src/world_action/action.rs#L486-L560)；[recipe-quote](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_agent_api/src/world_quote/recipe.rs#L2-L78)；[viewer-dto](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_proto/src/viewer/schedule_recipe_quote.rs#L5-L40)；[viewer-consumer](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_viewer/software_safe_src/schedule_recipe_quote_card.jsx#L10-L28)；[native-recipe-command](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/world/event_processing/action_to_event_economy.rs#L435-L584)。本轮未执行业务/GUI/Agent验收；不把既有普通quote、维护/回收、profile治理、job去重或文档治理PR当作本卡已交付子义务。
- 核对日期与基线：2026-10-17（同本节 `8bbce1b1 / PR #4844` 148 源静态审读基线与环境，未执行业务/部署验收）。
- 剩余范围：实现本卡专业合同：同料换来源/显式异料替代/换配方权威分类；ratio/rounding/residual、损耗/占用/value/risk/W/recheck可比较；默认禁止异料，缺authority/provenance返回unknown/blocked/no_legal_substitute。原SC及§5.1全部适用验收保持，需随后取得同候选Viewer/pure API/Agent与恢复/重放证据。结论限当前默认内置路径，不覆盖未提供的线上自定义artifact。 实施待安排： [Refs #4858](https://github.com/nil-studio/oasis7/issues/4858)；本状态审查不关闭该任务。

<a id="root-sc30-subsettle"></a>
#### 功能状态卡：替代决定与实际 conversion 分离

Trace ID: O7-REQ-300c6cbb-49f5-4858-a749-309991d5a5d0

- 主责范围：仅 [SC-30](prd.md#sc-30) 的“preview无效果，确认fresh后一次decision；decision-only无sink/credit/conversion/W/reward；实际conversion须profile支持且有linked exactly-once settlement/provenance”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：已覆盖
- 实现状态：未实现
- 系统设计依据：2026-10-19 设计核对：[明确确认](../../world-runtime/runtime/recipe-substitution-decision-and-conversion.design.md#substitution-decision)、[转换](../../world-runtime/runtime/recipe-substitution-decision-and-conversion.design.md#substitution-conversion)、[事务恢复](../../world-runtime/runtime/recipe-substitution-decision-and-conversion.design.md#substitution-persistence)。专题 §2.1 与 §11.1 按原 Trace ID 承接本条义务并列出目标验证；该结论仅为设计覆盖，代码实现与运行证据仍按本卡实现状态及剩余范围记录。
- 实现与验证依据：2026-10-17 固定main静态生产链复核（当前仓库默认/内置合同）：当前readonly quote只有ScheduleRecipe preview，实际动作产RecipeStarted直接sink；没有替代决定的持久记录或consumer。 现有生产启动/完成是sink/credit路径，不是无效果替代decision；不能将普通报价幂等视为替代确认。 profile没有substitution/conversion政策，当前per-job写点无该linked receipt；通用回放不补造字段。 正向入口与实际写点：[quote-producer](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/world/builtin_recipe_quote.rs#L11-L119)；[action-family](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_agent_api/src/world_action/action.rs#L486-L560)；[job-schema](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state.rs#L189-L220)；[native-recipe-command](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/world/event_processing/action_to_event_economy.rs#L435-L584)；[recipe-write](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state/industry_transition/recipe_lifecycle.rs#L325-L577)；[abi-profile](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_wasm_abi/src/economy.rs#L48-L127)；[authority-root](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/doc/world-runtime/prd.md#L398-L409)。本轮未执行业务/GUI/Agent验收；不把既有普通quote、维护/回收、profile治理、job去重或文档治理PR当作本卡已交付子义务。
- 核对日期与基线：2026-10-17（同本节 `8bbce1b1 / PR #4844` 148 源静态审读基线与环境，未执行业务/部署验收）。
- 剩余范围：实现本卡专业合同：替代preview无效果→确认fresh后唯一decision-only；decision-only无sink/credit/conversion/W/reward；仅profile支持实际conversion且独立linked exactly-once settlement/provenance。原SC及§5.1全部适用验收保持，需随后取得同候选Viewer/pure API/Agent与恢复/重放证据。结论限当前默认内置路径，不覆盖未提供的线上自定义artifact。 实施待安排： [Refs #4858](https://github.com/nil-studio/oasis7/issues/4858)；本状态审查不关闭该任务。

<a id="root-sc30-subcause"></a>
#### 功能状态卡：替代因果与防套利

Trace ID: O7-REQ-84ea0d88-f33b-4ac1-9722-ca4892df9152

- 主责范围：仅 [SC-30](prd.md#sc-30) 的“仅全产出因果不变的profile替代保留pinned recipe并建child decision，其余新candidate W=0；首sink后仅支持的单次处置，重试/切换/拆分不复制或套利”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：已覆盖
- 实现状态：未实现
- 系统设计依据：2026-10-19 设计核对：[因果与存量](../../world-runtime/runtime/recipe-substitution-decision-and-conversion.design.md#substitution-causality)、[转换](../../world-runtime/runtime/recipe-substitution-decision-and-conversion.design.md#substitution-conversion)、[恢复](../../world-runtime/runtime/recipe-substitution-decision-and-conversion.design.md#substitution-persistence)。专题 §2.1 与 §11.1 按原 Trace ID 承接本条义务并列出目标验证；该结论仅为设计覆盖，代码实现与运行证据仍按本卡实现状态及剩余范围记录。
- 实现与验证依据：2026-10-17 固定main静态生产链复核（当前仓库默认/内置合同）：当前plan固定产出、电力、时长，不提供质量/terminal/value-class全因果等价判定或替代child身份。 Runtime正面说明当前无root/revision/parent-child，ordinary committed_recipe_origin不是专业替代candidate lineage。 当前recipe/transit各自settle去重；无替代policy、lineage与互斥conversion/处置consumer，故不能代签替代套利边界。 正向入口与实际写点：[abi-profile](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_wasm_abi/src/economy.rs#L48-L127)；[abi-plan](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_wasm_abi/src/economy.rs#L209-L244)；[job-schema](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state.rs#L189-L220)；[authority-root](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/doc/world-runtime/prd.md#L398-L409)；[recipe-write](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state/industry_transition/recipe_lifecycle.rs#L325-L577)；[action-family](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7_agent_api/src/world_action/action.rs#L486-L560)；[logistics-write](https://github.com/nil-studio/oasis7/blob/8bbce1b1252a98366ba3dfa8abb3f46c881e2375/crates/oasis7/src/runtime/state/industry_transition/material_transit.rs#L151-L271)。本轮未执行业务/GUI/Agent验收；不把既有普通quote、维护/回收、profile治理、job去重或文档治理PR当作本卡已交付子义务。
- 核对日期与基线：2026-10-17（同本节 `8bbce1b1 / PR #4844` 148 源静态审读基线与环境，未执行业务/部署验收）。
- 剩余范围：实现本卡专业合同：全产出因果等价判定才保留pinned recipe和child decision；其他替代/换配方parent-linked新candidate W=0；首sink后按profile单次rework/conversion/return/hold/salvage并防切换拆分套利。原SC及§5.1全部适用验收保持，需随后取得同候选Viewer/pure API/Agent与恢复/重放证据。结论限当前默认内置路径，不覆盖未提供的线上自定义artifact。 实施待安排： [Refs #4858](https://github.com/nil-studio/oasis7/issues/4858)；本状态审查不关闭该任务。

<a id="root-sc32-institution"></a>
#### 功能状态卡：native 制度互斥分类与冻结

Trace ID: O7-REQ-90614e34-bbc7-42df-b355-7ce0b34ccdc3

- 主责范围：仅 [SC-32](prd.md#sc-32) 的“Alliance=Compatibility keep、War=Defer、Governance=Kernel keep、EconomicContract=Compatibility keep；未完成互斥分类不得新增native制度action/state”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：未核实
- 实现状态：未核实
- 系统设计依据：已核对 [Runtime 制度迁移](../../world-runtime/design.md#61-institution-migration-test)、[事务模型](../../world-runtime/design.md#621-explicit-transaction-and-typed-delta-model)。Runtime 已有制度迁移/事务架构；产品四类分类、唯一 pilot、owner/payer 读面与 budget 单次结算需分别核对，架构 current 不等于每条玩家义务已获完整专业承接。相关设计的存在不代表本要求已完整覆盖。 本轮重读确认上述设计有相关阶段/制度条款，但尚无本卡全部独立义务的精确反向分配与验证关系；不由相邻叶子或泛 SC-32 文字提升本卡设计状态。
- 实现与验证依据：mapping已固定而非待冻结；真实native actions、prepared写点和module发布分工明确。剩余未知是完整Action/State归属与新增变更的专业确认/冻结实践，不是缺一个runtime枚举或自动阻断器；当前既有写点不单独证明全部兼容/冻结义务。 证据：[contract](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/doc/product/world-rules-core-gameplay/prd.md#L549-L582)；[sc32](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/doc/product/world-rules-core-gameplay/prd.md#L706-L750)；[native-dispatch](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7/src/runtime/state.rs#L1098-L1139)；[native-writer](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7/src/runtime/state/apply_domain_event_gameplay.rs#L7-L50)；[contract-action](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7/src/runtime/world/event_processing/action_to_event_policy_contract.rs#L793-L1003)；[checker](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/scripts/product-doc-governance-check.py#L172-L360)；[migration](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/doc/world-runtime/design.md#L125-L176)。
- 核对日期与基线：2026-10-17（同本节 `8a9d6b78` 静态审读基线与环境，未执行业务运行验收）。
- 剩余范围：四个既有native制度精确互斥分类，未分类不得新增native action/state。未核范围具体保留，不把政策、设计和通用能力提升为制度迁移事实。 需按实际变更批准记录或已选pilot manifest/activation、旧结果连续性证据重新核对；不以缺运行证据单独否定源码。

<a id="root-sc32-pilot"></a>
#### 功能状态卡：唯一治理批准的制度试点

Trace ID: O7-REQ-f081f96d-f95a-4538-b0b7-3edf23ff772a

- 主责范围：仅 [SC-32](prd.md#sc-32) 的“Alliance或EconomicContract择一于合法activation转Module candidate，另一保持兼容；不绕过L0/L1，旧snapshot/replay/玩家结果/单世界连续，版本ABI和失败恢复须验证”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：未核实
- 实现状态：未核实
- 系统设计依据：已核对 [Runtime 制度迁移](../../world-runtime/design.md#61-institution-migration-test)、[事务模型](../../world-runtime/design.md#621-explicit-transaction-and-typed-delta-model)。Runtime 已有制度迁移/事务架构；产品四类分类、唯一 pilot、owner/payer 读面与 budget 单次结算需分别核对，架构 current 不等于每条玩家义务已获完整专业承接。相关设计的存在不代表本要求已完整覆盖。 本轮重读确认上述设计有相关阶段/制度条款，但尚无本卡全部独立义务的精确反向分配与验证关系；不由相邻叶子或泛 SC-32 文字提升本卡设计状态。
- 实现与验证依据：当前政策允许选择前无candidate；已审通用release与module writer不产生可识别制度选择。实际唯一governed manifest/activation及相应连续证据未建立，条件未启动与代码缺失分别保留，不推定已经迁移，不因未选直接判未实现。 证据：[contract](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/doc/product/world-rules-core-gameplay/prd.md#L549-L582)；[migration](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/doc/world-runtime/design.md#L125-L176)；[release](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7/src/runtime/world/module_actions/release_actions.rs#L206-L327)；[release-approval](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7/src/runtime/world/module_actions/release_support.rs#L102-L139)；[module-writer](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7/src/runtime/world/module_runtime_publication.rs#L11-L103)；[governance](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7/src/runtime/world/governance_meta_publication.rs#L238-L401)；[native-writer](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7/src/runtime/state/apply_domain_event_gameplay.rs#L7-L50)。
- 核对日期与基线：2026-10-17（同本节 `8a9d6b78` 静态审读基线与环境，未执行业务运行验收）。
- 剩余范围：条件满足后选择唯一Alliance/EconomicContract，合法activation、另一兼容，L0/L1/ownerbudget/receipt及旧snapshot/replay/ABI恢复。未核范围具体保留，不把政策、设计和通用能力提升为制度迁移事实。 需按实际变更批准记录或已选pilot manifest/activation、旧结果连续性证据重新核对；不以缺运行证据单独否定源码。

<a id="root-sc32-budgetread"></a>
#### 功能状态卡：owner-bound budget 玩家读面

Trace ID: O7-REQ-96cb1655-2ca3-445f-af2e-9f113e6f3e8e

- 主责范围：仅 [SC-32](prd.md#sc-32) 的“owner/payer、quote、affordability、unknown/degraded可解释；执行预算与Electricity/Data等资源分离，不隐式转移payer或预算”。这里的 execution budget 是能力执行计量，不替代玩家委托给 Agent 的授权累计额度。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：未核实
- 实现状态：部分实现
- 系统设计依据：已核对 [Runtime 制度迁移](../../world-runtime/design.md#61-institution-migration-test)、[事务模型](../../world-runtime/design.md#621-explicit-transaction-and-typed-delta-model)。Runtime 已有制度迁移/事务架构；产品四类分类、唯一 pilot、owner/payer 读面与 budget 单次结算需分别核对，架构 current 不等于每条玩家义务已获完整专业承接。相关设计的存在不代表本要求已完整覆盖。
- 实现与验证依据：2026-10-17固定main只读续核：已定位直接CapabilityGrantV2 execution-budget链，不再仅依赖module所有权测试。CapabilityBudgetAccount按subject+grant_id键保存remaining/reserved/spent，与artifact-owner Data/Electricity费用分离；Agent owner_binding/generation由live identity校验。Catalog携带subject/audience/能力scope，authorization receipt携带budget_before/after；governed quote仅units及模块/schema/有效期。以上是局部底层读出/quote切片，catalog未投影预算、quote未给owner/payer或affordability四态，未定位玩家端完整消费。 定位：[capability_authorization](https://github.com/nil-studio/oasis7/blob/6463975178f3d32ef6d8e19e14f0b24f1c7f9471/crates/oasis7/src/runtime/capability_authorization.rs#L150-L166)；[capability_catalog](https://github.com/nil-studio/oasis7/blob/6463975178f3d32ef6d8e19e14f0b24f1c7f9471/crates/oasis7/src/runtime/world/capability_catalog.rs#L111-L218)；[cognition_command](https://github.com/nil-studio/oasis7/blob/6463975178f3d32ef6d8e19e14f0b24f1c7f9471/crates/oasis7/src/runtime/world/cognition_command.rs#L19-L65)；[capability_authorization](https://github.com/nil-studio/oasis7/blob/6463975178f3d32ef6d8e19e14f0b24f1c7f9471/crates/oasis7/src/runtime/capability_authorization.rs#L216-L260)。
- 核对日期与基线：2026-10-17；需求/设计/静态实现固定 `6463975178f3d32ef6d8e19e14f0b24f1c7f9471`；引用源码逐文件 Git blob 校验。本轮未运行测试或产品验收。
- 剩余范围：补全Agent及Module/System的owner/payer映射、能力scope/是否计费/预算影响、affordable/insufficient/unknown/degraded与复查修复路径，贯通真实Viewer/API或能力预览/提交结果；不得以原始账本getter、snapshot或Data/Electricity资源费替代玩家execution-budget读面。保留SC-32适用条件和test_tier_full；本次未运行。

<a id="root-sc32-budgetcommit"></a>
#### 功能状态卡：预算与世界效果原子单次提交

Trace ID: O7-REQ-70e55a1f-7087-41e8-918d-7d1989c0155a

- 主责范围：仅 [SC-32](prd.md#sc-32) 的“preview/stale/deny/无效果失败不debit，actual effect+debit+receipt原子一次；retry/replay不重复扣费/credit，owner失配或unknown不能透支”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：未核实
- 实现状态：部分实现
- 系统设计依据：已核对 [Runtime 制度迁移](../../world-runtime/design.md#61-institution-migration-test)、[事务模型](../../world-runtime/design.md#621-explicit-transaction-and-typed-delta-model)。Runtime 已有制度迁移/事务架构；产品四类分类、唯一 pilot、owner/payer 读面与 budget 单次结算需分别核对，架构 current 不等于每条玩家义务已获完整专业承接。相关设计的存在不代表本要求已完整覆盖。
- 实现与验证依据：2026-10-17固定main只读续核：execute_trusted_module_command在sandbox前按subject/grant账户检查和reservation，staged输出验证后按确定性logical units结算，CommandCommitted将budget/grant/nonce/authorization receipt/effect links同批准备发布；post-prepare失败、insufficient、owner失配、nonce重试和snapshot/replay均有直接源码/定向fixture。governed wrapper另有preview/no-effect免费门，但调用定位仅本身和测试，adapter直接trusted路径未经过该门。排队effect及授权receipt不能替代外部effect已完成；专业设计亦明确持久提交/outbox/恢复整体仍partial。 定位：[capability_authorization_command](https://github.com/nil-studio/oasis7/blob/6463975178f3d32ef6d8e19e14f0b24f1c7f9471/crates/oasis7/src/runtime/world/capability_authorization_command.rs#L263-L416)；[cognition_command](https://github.com/nil-studio/oasis7/blob/6463975178f3d32ef6d8e19e14f0b24f1c7f9471/crates/oasis7/src/runtime/world/cognition_command.rs#L72-L194)；[provider_loopback_adapter](https://github.com/nil-studio/oasis7/blob/6463975178f3d32ef6d8e19e14f0b24f1c7f9471/crates/oasis7/src/simulator/provider_loopback_adapter.rs#L16-L100)；[capability_grant_v2](https://github.com/nil-studio/oasis7/blob/6463975178f3d32ef6d8e19e14f0b24f1c7f9471/crates/oasis7/src/runtime/tests/capability_grant_v2.rs#L1080-L1127)。
- 核对日期与基线：2026-10-17；需求/设计/静态实现固定 `6463975178f3d32ef6d8e19e14f0b24f1c7f9471`；引用源码逐文件 Git blob 校验。本轮未运行测试或产品验收。
- 剩余范围：继续贯通全部适用生产入口preview/stale/deny/no-effect无扣账与零预算操作；核准实际effect和receipt边界、外部effect completion及持久unknown恢复，给出同候选test_tier_full单次结算/重连/restore/replay/no-credit证据。已定位直接实现但全义务未闭合，故部分实现而非仅欠验收的待验证。

<a id="root-sc33-extscope"></a>
#### 功能状态卡：可选外部性 profile 与 legacy 边界

Trace ID: O7-REQ-e6f4ffa7-0b1b-4d0e-b7a3-8ca38c8d0244

- 主责范围：仅 [SC-33](prd.md#sc-33) 的“只适用明确industrial_externality/operational_mitigation profile；legacy无profile不变，scope/authority缺失或过期unknown/blocked不可选不可逆动作，不能获得区域或治理权”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：已覆盖
- 实现状态：未实现
- 系统设计依据：2026-10-19 设计核对：[Profile与授权模型](../../world-runtime/runtime/industrial-externality-and-mitigation.design.md#externality-profile)。专题 §2.1 与 §11.1 按原 Trace ID 承接本条义务并列出目标验证；该结论仅为设计覆盖，代码实现与运行证据仍按本卡实现状态及剩余范围记录。
- 实现与验证依据：已读当前default/builtin profile→plan→recipe写链；没有工业外部性scope/authority分支。radiation source、crisis containment和标签不能代替该可选facet。 [profiles](https://github.com/nil-studio/oasis7/blob/e27f4d990bc4d481097c003ff75afc582fd8f65d/crates/oasis7_wasm_abi/src/economy.rs#L75-L122)；[recipe-template](https://github.com/nil-studio/oasis7/blob/e27f4d990bc4d481097c003ff75afc582fd8f65d/crates/oasis7_builtin_wasm_modules/_templates/m4_recipe_module_template.rs#L27-L84)；[dispatcher](https://github.com/nil-studio/oasis7/blob/e27f4d990bc4d481097c003ff75afc582fd8f65d/crates/oasis7/src/runtime/world/event_processing.rs#L379-L478)；[publication](https://github.com/nil-studio/oasis7/blob/e27f4d990bc4d481097c003ff75afc582fd8f65d/crates/oasis7/src/runtime/world/event_processing/publication.rs#L170-L221)；[externality-authority](https://github.com/nil-studio/oasis7/blob/e27f4d990bc4d481097c003ff75afc582fd8f65d/doc/game/gameplay/gameplay-industrial-externality-contract.prd.md#L1-L53)；[restore](https://github.com/nil-studio/oasis7/blob/e27f4d990bc4d481097c003ff75afc582fd8f65d/crates/oasis7/src/runtime/world/persistence.rs#L735-L785)。仅当前默认/内置路径静态审读，未运行业务测试或正式玩家验收。
- 核对日期与基线：2026-10-17；需求固定 PR #4844 `5d03f1fcda523b071c2d75f634165af344ca7b6b`；实现固定 main `e27f4d990bc4d481097c003ff75afc582fd8f65d`；所引源码逐 Git blob 复验，与前轮同源部分复用；无新运行验收。
- 剩余范围：明确industrial_externality/operational_mitigation profile才启用：实际RecipeProfile/FactoryProfile及内置M4 plan没有此facet与启用consumer；legacy无profile不变：现有legacy仍运行是邻域既有事实；没有引入新facet后的分支/兼容合同，不能用未实施即未变化作partial；scope/authority缺失过期unknown/blocked且不授区域治理权：当前排程guard处理普通工厂/配方/材料/电力，不读取mitigation authority，无法对声明该profile的case作要求的判断。结论限当前仓库默认/内置及已审正式路径；未提供的线上自定义artifact不在本轮结论范围。 实施待安排： [Refs #4862](https://github.com/nil-studio/oasis7/issues/4862)；本状态审查不关闭该任务。

<a id="root-sc33-extdispose"></a>
#### 功能状态卡：外部性处置与其他事实隔离

Trace ID: O7-REQ-bd83785c-d414-4bd7-b291-41a4d7272aa3

- 主责范围：仅 [SC-33](prd.md#sc-33) 的“preview只读，submit fresh，linked production/externality disposition一次；quality/custody/byproduct/maintenance/settlement/W不被改写，WIP/transit/buffer/terminal保持root/revision及义务单次处置”。验收沿用原 SC 对应的适用条件、成功/失败边界和 §5.1 测试层级；不创建新 AC 或缩小原文。
- 系统设计状态：已覆盖
- 实现状态：未实现
- 系统设计依据：2026-10-19 设计核对：[联合结果及处置协议](../../world-runtime/runtime/industrial-externality-and-mitigation.design.md#externality-commit)。专题 §2.1 与 §11.1 按原 Trace ID 承接本条义务并列出目标验证；该结论仅为设计覆盖，代码实现与运行证据仍按本卡实现状态及剩余范围记录。
- 实现与验证依据：外部性disposition与生产/终端的独立事实链尚未建立；工业recipe/transit普通恢复只承接自身合同。 [profiles](https://github.com/nil-studio/oasis7/blob/e27f4d990bc4d481097c003ff75afc582fd8f65d/crates/oasis7_wasm_abi/src/economy.rs#L75-L122)；[recipe-template](https://github.com/nil-studio/oasis7/blob/e27f4d990bc4d481097c003ff75afc582fd8f65d/crates/oasis7_builtin_wasm_modules/_templates/m4_recipe_module_template.rs#L27-L84)；[publication](https://github.com/nil-studio/oasis7/blob/e27f4d990bc4d481097c003ff75afc582fd8f65d/crates/oasis7/src/runtime/world/event_processing/publication.rs#L170-L221)；[loss-write](https://github.com/nil-studio/oasis7/blob/e27f4d990bc4d481097c003ff75afc582fd8f65d/crates/oasis7/src/runtime/state/industry_transition/recipe_lifecycle.rs#L580-L700)；[logistics-write](https://github.com/nil-studio/oasis7/blob/e27f4d990bc4d481097c003ff75afc582fd8f65d/crates/oasis7/src/runtime/state/industry_transition/material_transit.rs#L44-L115)；[externality-authority](https://github.com/nil-studio/oasis7/blob/e27f4d990bc4d481097c003ff75afc582fd8f65d/doc/game/gameplay/gameplay-industrial-externality-contract.prd.md#L1-L53)；[snapshot](https://github.com/nil-studio/oasis7/blob/e27f4d990bc4d481097c003ff75afc582fd8f65d/crates/oasis7/src/runtime/world/persistence.rs#L306-L380)；[restore](https://github.com/nil-studio/oasis7/blob/e27f4d990bc4d481097c003ff75afc582fd8f65d/crates/oasis7/src/runtime/world/persistence.rs#L735-L785)。仅当前默认/内置路径静态审读，未运行业务测试或正式玩家验收。
- 核对日期与基线：2026-10-17；需求固定 PR #4844 `5d03f1fcda523b071c2d75f634165af344ca7b6b`；实现固定 main `e27f4d990bc4d481097c003ff75afc582fd8f65d`；所引源码逐 Git blob 复验，与前轮同源部分复用；无新运行验收。
- 剩余范围：preview只读、submit fresh、linked production/externality各一次：普通quote与生产receipt存在，但没有externality intent/disposition身份及linked写点；不把通用只读和job exactly-once当外部性完成；quality/custody/byproduct/maintenance/settlement/W互不改写：不存在外部性处置producer可证明隔离；当前材料/维护/物流分别写不等同新facet隔离已交付；WIP/transit/buffer/terminal保持root/revision和既有义务单次处置：普通pending job/transit有独立结算，没有externality profile变化的root/revision/WIP及terminal处置consumer。结论限当前仓库默认/内置及已审正式路径；未提供的线上自定义artifact不在本轮结论范围。 实施待安排： [Refs #4862](https://github.com/nil-studio/oasis7/issues/4862)；本状态审查不关闭该任务。
