# Agent 所有权与持续经营

## 文档身份

- 所属产品模块：世界规则与玩法系统
- 上位产品 PRD：[`prd.md`](prd.md)
- 生命周期：`active`
- Owner role：`producer_system_designer`
- Last reviewed：2026-12-17
- 专业域权威：[`Agent claim 经济合同`][r3]、[`doc/world-runtime/prd.md`][r1]、[`doc/world-simulator/prd.md`][r2]、[`doc/testing/prd.md`][r5]

本文承载玩家取得、维持和结束 Agent 控制权，以及 Agent 资产、团队扩张和经济连续性的长期产品承诺。它补充首局与持续游玩、间接控制和成熟世界成长分册，但不冻结经济数值、状态字段、身份实现、界面结构、运营操作、测试步骤或当前放行结论。

## 设计适用性与生命周期闭合

- 设计判定：`simple-topic-exemption`（`PRD-only-sufficient`）。
- 历史设计判定 Issue：#3680。
- 设计适用性理由：本 PRD 直接承载控制权确认、失去控制后的连续性和重认领的产品承诺；独立 design 会重复 ownership authority。
- 历史设计判定记录：本次分类见 [Issue #3680 C4 设计判定](https://github.com/nil-studio/oasis7/issues/3680#issuecomment-5652452993)，本次闭合要求见 [Issue #3680 accepted repair](https://github.com/nil-studio/oasis7/issues/3680#issuecomment-5652870280)。
<a id="1-产品承诺"></a>
本节的产品体验设计豁免不等于专业系统设计不适用；各要求的技术覆盖与实现证据分别按下列状态摘要核对。

## 1. 产品目标与承诺

玩家通过经济认领取得 Agent 控制权时，必须作出明确、非零且可理解的承诺，并持续看见控制权的成本、义务、风险和下一次选择。首个支持路径可以降低进入门槛，但不会把经济认领变成免费、可套现或可无限复制的能力。

本分册的 upfront、upkeep 与认领资助承诺适用于形成经济认领的路径。首次注册或控制绑定须按其真实权威结果解释，不能仅因玩家已能操作 Agent 就宣称已承担经济认领的维护费用；也不能由当前没有经济认领推断历史义务已结清。首聊是否解锁与经济认领是否存在分别判断，具体边界由 [Agent claim 经济合同](../../game/gameplay/gameplay-agent-claim-economy-contract.prd.md#first-chat-unlock-boundary) 维护。

玩家只能把已绑定或已拥有的 Agent 视为自己的可操作对象；共享世界中的其他 Agent 可以构成世界背景与机会，但不会被误导为当前玩家的控制权。

<a id="2-玩家边界与组合关系"></a>
## 2. 玩家体验边界与组合关系

- 在确认前，玩家能读懂取得控制权的主要投入、持续义务、候选差异或风险，以及继续、比较、等待或补足条件等下一步。
- 取得后，玩家能理解控制权是否有效、何时需要维持、可能因何种可读原因失去或主动结束，以及相应的恢复或重新选择路径。
- 首个支持路径只帮助受支持玩家完成首个明确承诺；它不产生自由可转移财富，不绕过后续容量、维护、反滥用或世界权威边界。
- Agent 所有权保持排他、可归因和可审计；玩家不能通过旁路、误认世界实体或静默自动提交获得控制权。
- 更高的 Agent 容量属于长期成长的受限选择，不是默认囤积权，也不替代区域贡献、专业化或世界治理的其他前置条件。

### 2.1 首个 Agent 认领承诺包

首个 Agent 认领是一次持续参与世界的承诺，而不只是回答“能否支付”的解锁。玩家确认前必须能依据一个连贯的承诺包回答以下问题：

- 当前候选为何适合或不适合当前目标：其可理解的用途、与其他候选的主要差异，以及这项差异对第一个目标的帮助或风险。
- 此次确认的非零 upfront 成本，以及确认后能够支撑多久的 upkeep runway；持续义务不得被包装为一次性取得。
- 哪些可读条件会导致主动结束、进入风险状态或被回收，从而保留什么、失去什么；玩家必须能看见补足、恢复、重新选择或安全结束的下一步。
- 当前最好的替代决策：比较其他候选、等待一个可理解的条件，或先解决资金/世界 blocker；当没有安全替代时也必须明确说明，不能把立即确认伪装为唯一无代价选择。

受限的首个认领资助只帮助符合条件的玩家承担这次 `slot-1` 的非零 claim/upkeep 承诺，且不能转成自由财富、设施/材料库存、liquid starter OC 或持续补贴。它与完成 Agent 已存在后、为首次对话授予 liquid starter OC 的独立首聊解锁不同：后者不支付或延长 claim/upkeep，也不将认领变成免费或设施补贴。具体 bucket、资格、余额、回收计算和对话 gate 由专业域维护；跨模块来源与 sink 边界见[资源模型与跨模块 provenance](prd.md#resource-model-and-cross-module-provenance)。

### 2.2 结束、失去控制与不可套利续接

主动结束、到期、回收或其他失去控制权的结果必须是同一条持久世界因果链中的不同可读原因，而不是让玩家以更换候选、身份表面或短暂退出重置世界承诺的入口。玩家可以结束当前控制关系，也可以在专业合同允许的条件下走向恢复、重新选择或安全停止；但不能要求系统把结束解释为“从未认领”，不能把已消耗或受限的支持重新铸造成新的自由余额，也不能以结束来规避已确认的欠费、处罚、交付或争议处理。

结束或失去控制时，玩家必须能读到以下最小结果包：

- 发生的原因、其生效范围和当前控制权为何不再有效；正常主动结束不得被伪装为惩罚，惩罚、回收或争议中的限制也不得被伪装为玩家自愿放弃。
- 哪些世界结果、历史 receipt、已完成交付和未决义务仍持续，哪些仅随控制权停止；历史可审计不等同于仍可操作、仍有资格或可重复领取支持。
- 当前可用的恢复、重新选择、申诉或安全停止路径，以及尚未满足时的可读 blocker 和下一次可决策点。不存在安全恢复时，系统必须明确停止，不能显示会静默授予新 claim、重开首次支持或绕过结算的假动作。

为避免 churn 套利，任何重新取得控制权都必须按当时的权威资格、容量、资源、治理和反滥用规则重新评估；不能仅因玩家曾结束控制关系、曾拥有其他 Agent、曾使用首个支持或持有历史 receipt 而自动通过。世界可以保留玩家的历史、关系和已产生后果，让后续选择具有情境与涌现价值；但这些持久记录不能自动升级为控制权、免费 upkeep、额外容量、可转移财富或对其他玩家 Agent 的权限。

### 2.3 恢复选项的比较与降级边界

当权威世界已确定同一受阻状态存在多个可用恢复路径时，玩家必须得到可比较的选项集，而非只有一个笼统的“可恢复”提示。每个已发布选项至少说明：路径种类、定性时间、定性资源投入、定性风险、仍能保留的主要收益，以及推荐该路径的原因。该信息帮助玩家在保留现有经营线、承受再投入和改变后续方向之间作出选择；它不是隐藏数值、成功保证或自动动作。

- 对当前已支持的 `repair`、`rebuild`、`pivot` 路径族，三条路径同时可用时必须分别发布，且使用稳定顺序；不得因推荐其中一条而静默删除其他可行路径。
- 每条选项的定性字段必须可读并能彼此区分。未知或新增枚举可用人类可读的降级标签表达，但不能把原始内部标识、空白字段或未解释的技术错误当作玩家决策信息。
- 若权威状态没有可用路径、只提供旧式摘要，或无法构成完整的可比较选项集，玩家必须看到“尚未发布/不可用”的真实状态或既有摘要，并继续看到当前 blocker 与下一次可决策点；客户端、Agent 建议或历史快照不得臆造缺失选项。旧式摘要可以保留权威来源原文（包括旧路径标签），但它只承担兼容展示，不属于结构化比较项、不能满足 AS-8；本节的可读降级标签要求只约束结构化比较项。
- 比较、推荐和显示本身不确认、排队、执行或保留任一路径。玩家仍须通过相应的权威动作与资格、资源、治理和反滥用校验；推荐失败、状态变化或重连后必须重新以当前权威事实评估。

这一边界保持以下原则：

- world-first：控制权变化以权威世界事实而非客户端叙述为准。
- emergence-first：玩家可在同一规则下重建关系和策略，而不能复制补贴或权限。
- persistent / auditable：结束、未决义务和新选择连续可追溯。
- extensible：未来的恢复或争议机制可以增加受限路径，但必须满足同样的资格重评、非重置和可读结果包。

<a id="agent-asset-economy"></a>
### 2.4 Agent 资产、团队与经济连续性

Agent 的取得、维护、容量、转让条件与关联经济权利属于世界规则与玩法系统的产品主责。Agent 可以成为长期持有、扩张和转让的经营资产，但取得与维持团队必须承担显著的时间、资源、维护、授权和协调复杂度；它不是无成本的线性囤积权。自治、委托、授权重评与责任归因的消费边界见[Agent 自治、委托与责任连续性][r4]。

- 早期体验以一个可理解的主 Agent 为经营锚点；后续可以形成团队、设施角色和授权层级，但组织层级不能取消小规模玩家的独立路线、绕过区域/治理资格，或把成员数量自动转为额外世界权力。
- 额外 Agent 是可持有、可调度且可转让的长期经营资产；玩家或组织取得额外 Agent 的常态路径是向世界内工业能力下单制造，订单消耗显著资源、占用适用产能并经历可读交付时间。
- Agent 的供给主要受工业、物流、设施与交付约束，而不是由普通治理 quota 直接发放或扩张；适用资格与安全边界仍可限制订单，但不能把治理影响力伪装成无成本 Agent 供给。
- 受规则约束的控制、经济、经营角色和关联资产权益可以随转让条件发生变化；转让生效后的自治范围、旧授权失效和新目标取得由[智能体专题][r4]消费并继续定义，不能由经济转让本身推导出额外世界权力。

<a id="agent-manufacturing-policy"></a>
#### 2.4.1 额外 Agent 的首版制造政策与玩家选择

玩家已有一个可经营的主 Agent，只有在扩大经营值得付出材料、等待和长期维护成本时才制造额外 Agent。以下是本次设计提出的首版实施政策，尚未实现或经过数值平衡/玩家验收；不是历史运营政策或此前 owner 批准的记录。精确配方、数值和计价只在[制造首版专业政策][r6]维护，本产品分册拥有其玩家含义。

- **范围与配方**：首版只提供一种标准 Agent，每张订单制造一个，通过已有装配工厂和既有工业材料链完成。玩家或组织须有可核验的设施操作、材料支出和取得 Agent 的权限。首版从自营设施起步；第三方公开撮合、跨账号代扣和远程成品运输不在首版支持范围，不能借制造订单推导其权限。组织名义本身不授权成员资产。
- **成本**：制造投入和经济认领费用分别披露。材料与制造电力是生产投入；取得控制权还需原有的非零激活费、押金和首期维护费。首个注册主 Agent 即使没有经济 claim，制造的仍是额外 Agent，按额外槽位计价且不得使用首个认领受限余额、自动启动补足或再领首聊支持。首版不新增制造服务费，也不因此减免物料、电力或既有设施维护。
- **产能**：制造与普通工业共享真实设施，制造最多占一个允许的生产槽，并为普通工业保留至少一个槽。已有订单计入取得容量；不能同时下多单或改走普通认领绕过上限。单主 Agent 可以继续原有采集、生产和成长路线，制造不成为首局或基础经营的强制前置。
- **正常决策**：报价先展示所需材料及去向、一次性费用/可退押金、持续维护、产能占用、交付位置、预计世界时间和最长等待窗口。玩家可以先补料、等待空闲产能、维持单主 Agent，或明确确认这一单。报价和推荐无世界效果；确认才预留资源与容量，生产开始才消耗制造投入，权威交付才创建 Agent 并取得控制权。
- **取得后的控制**：原主 Agent 保持经营锚点；交付后的额外 Agent 有可验证的独立控制来源，原主体无需重新领取启动支持即可明确选择它查看获准信息和提交直接意图。自治和委托仍须按既有规则显式建立；claim 释放/回收或当前 owner 来源失效后，旧控制不能靠制造历史、旧授权或重连继续，原成本和责任仍保留。
- **等待与退出**：确认后尚未生产可在期限内取消并原路解除全部预留；开始生产后不能通过取消取回已经消耗的材料/电力。生产完成但资格、授权或交付条件不满足时显示“待交付”，在固定窗口内允许补条件、恢复或按已确认的报废政策结束；不收未交付 Agent 的维护费，也不把半成品显示为可操作 Agent。首版报废没有材料返还或转卖收益，这项损失必须在确认前展示。
- **失败与连续性**：每次状态变化显示主因、已消耗/仍占用/可返还部分和下一次可决策点。技术提交失败保留最后权威状态；结果未知先查询原订单。权限变化不转移受益人、不删历史、不产生部分交付，失败重试也不能再次扣款、制造或发放。完成的 Agent 在同一世界保留制造来源，维护与既有授权/协调边界从真实交付起继续生效。

### 2.5 可验证的控制权与恢复要求

<a id="aos-shared-review-baselines"></a>
> **本节状态卡共同适用边界与静态审读基线：**
> - **共同证据边界**：`REQ-WR-AOS-001`～`005` 及对应 `AC-WR-AOS-001`～`005` 均沿用原覆盖条件；各轮均仅只读核对源码、断言与文档，未运行 Rust、Runtime、正式交易/玩家入口、模型或真人验收（已有测试正文与历史样本均保留原候选范围，不视为同候选新运行证据；不由设计覆盖升格实现状态）。
> - **基线 `B-ef28`（`001`、`002`、`003`，2026-10-15）**：需求、专业设计与静态源码固定 `ef28aa8461e45fe277ca2ec28b485a1c9a0ac0ad`；其余实现交付 PR 与适用运行记录未逐条核定（[核对任务 #4698](https://github.com/nil-studio/oasis7/issues/4698) 仅记录审查）。
> - **设计核对基线 `B-d53e`（`002`、`003`，2026-11-05）**：固定已合入基线 `d53e6e745d68c88f59d9aca009cd94451fb6be44` 与当次专业设计及验证方法（仅做设计与静态审读，原实现/历史证据不升格）。

<a id="req-wr-aos-001"></a>
### REQ-WR-AOS-001：首个经济认领必须是可比较的非零承诺

Trace ID: O7-REQ-612f4d3d-e831-48f9-9dfc-f0844690e6cf

- 系统设计状态：已覆盖
- 实现状态：部分实现
- 系统设计依据：[逐候选承诺包](../../game/gameplay/gameplay-agent-claim-economy-contract.design.md#claim-choice-commitment)、[确认重验](../../game/gameplay/gameplay-agent-claim-economy-contract.design.md#claim-confirmation-revalidation)与[原件恢复][r8]已给出真实来源、用途差异、完整费用/runway、当前取得 guard、竞争拒绝与恢复。本次 UIUX 与图稿将 upfront 示例统一为 activation 4 + bond 8 + first upkeep 2 = 14，明确首期计入与只读恢复边界；三图静态渲染及对应索引已独立核对，设计交付物一致。
- 设计验证方法：[CLAIM-01/02/04](../../testing/manual/agent-claim-and-stewardship-acceptance.manual.md#claim-01-choice)按同候选分层验证。
- 实现与验证依据：已交付非零 activation/bond/upkeep 的只读计算、slot 限制、资金来源拆分，以及 `#11199` 全链规范所有者账户 `oc:pk:<64-lowercase-hex>` 统一落账与 `ocagentclaimauth:v1:` Ed25519 所有者签名准入（`crates/oasis7_world_state_records/src/main_token_account.rs`、`crates/oasis7_client_api/src/runtime_action_auth_agent_claim.rs`、`crates/oasis7_chain_live_services/src/host/agent_claim_api.rs`、`crates/oasis7_node_types/src/consensus_action_payload.rs`、`crates/oasis7_runtime/src/world/claim_acquisition_admission.rs` 及闭环回归 `crates/oasis7_runtime/src/tests/canonical_account_and_claim_auth_tests.rs`）；不把此计算等同完整候选比较读面。 实现定位：[代码](https://github.com/nil-studio/oasis7/blob/ef28aa8461e45fe277ca2ec28b485a1c9a0ac0ad/crates/oasis7/src/runtime/agent_claims.rs#L66-L118)；断言/历史样本：[证据](https://github.com/nil-studio/oasis7/blob/ef28aa8461e45fe277ca2ec28b485a1c9a0ac0ad/crates/oasis7/src/runtime/tests/agent_claims.rs#L188-L240)。
- 核对日期与基线：`2026-12-27`；基线 `nil-studio/oasis7@b42b468c01e408f0bb88df5f6e452f4ed32ea5fa`（增量登记 [#10864](https://github.com/nil-studio/oasis7/issues/10864) [PR #10869](https://github.com/nil-studio/oasis7/pull/10869)..[PR #11015](https://github.com/nil-studio/oasis7/pull/11015) `e87b186954ba` 闭合创世直通与运行时金库回充，以及 [#10866](https://github.com/nil-studio/oasis7/issues/10866) [PR #10958](https://github.com/nil-studio/oasis7/pull/10958)..[PR #11157](https://github.com/nil-studio/oasis7/pull/11157) `dc8eedef` 全链路 `u128` 账本/Viewer BigInt `decimals = 9` 展示与 [PR #11174](https://github.com/nil-studio/oasis7/pull/11174) `b42b468c` `100/200/25 × 10^9` 认领基数及 `0.1 OC` 首聊 `STARTER_OC_CLAIM_AMOUNT` 量纲切流；保留 2026-11-05 设计核对 `862120b23dd6f6df18e5daad426485e029647d3c` 与 2026-10-15 实现 `B-ef28` [同本节共同基线](#aos-shared-review-baselines)）。
- 剩余范围：设计交付物已补齐并核对；[UIUX R-GAME-04](../../world-simulator/viewer/viewer-gameplay-details-uiux.design.md#r-game-04)及其 claim-ready/claim-lifecycle 图使用完整的 4+8+2=14，恢复图明确只比较、不提交。实现/验证仍需正式逐候选用途/能力/目标 producer、多候选完整理由、实际取得 profile 的确认条款绑定/漂移拒绝、历史结果与各入口同候选接线；既有兼容 snapshot 与数值计算不代签玩家理解或完整链路。

- 适用条件：当前取得 Agent 的路径将形成经济认领；单纯首次注册或控制绑定不自动满足这一条件。
- 要求：玩家在确认首个经济认领前必须能比较候选用途与差异、非零 upfront 成本、确认后的 upkeep runway、失去控制权的可读触发，以及等待、补足或选择其他候选的替代路径；预览或本地提交不能单独产生控制权、自由财富或持久义务。
- 专业权威：[`Agent claim 经济合同`][r3]、[`doc/world-runtime/prd.md`][r1]
- 验收：[AC-WR-AOS-001](#ac-wr-aos-001)

<a id="ac-wr-aos-001"></a>
### AC-WR-AOS-001：确认前显示承诺包且不产生旁路效果

Trace refs: O7-REQ-612f4d3d-e831-48f9-9dfc-f0844690e6cf；声明：[REQ-WR-AOS-001](#req-wr-aos-001)；适用范围沿用本 AC 原覆盖条件。

- 给定：玩家看到一个将形成经济认领、仍可比较的首个 Agent 候选，其授权、成本、upkeep、失去控制权触发和替代路径均已声明。
- 当：玩家尚未完成权威确认，或确认时任一前置条件已发生变化。
- 则：玩家能读到非零承诺、持续成本和下一步；系统保持待决或原子拒绝并返回当前 blocker，不产生控制权、自由余额、容量豁免或部分扣减。

<a id="req-wr-aos-002"></a>
### REQ-WR-AOS-002：失去控制权后的恢复不能重置世界承诺

Trace ID: O7-REQ-8b94a27c-bbae-4349-94c1-f1f40f46e287

- 系统设计状态：已覆盖
- 实现状态：部分实现
- 系统设计依据：[失权原因、原账与责任连续性](../../game/gameplay/gameplay-agent-claim-economy-contract.design.md#claim-loss-continuity)及[当前重新准入与恢复][r8]承接主动释放、欠费/闲置、资金来源失效、真正适用的限制、原义务和当前读权。旧 native、制造来源、保护治理和独立经济处置各保其原 scope，不新增通用资产处罚或申诉权。
- 设计验证方法：[CLAIM-03/04](../../testing/manual/agent-claim-and-stewardship-acceptance.manual.md#claim-03-loss)覆盖边界、争抢、原件与 snapshot+非空 suffix。
- 实现与验证依据：已交付 upkeep/grace、主动释放、闲置回收的独立原因、restricted/liquid 退款拆分，以及 `#11199` `ReleaseAgentClaim` 的 `ocagentclaimreleaseauth:v1:` 所有者签名鉴权与冷却到期押金原路退回 `AgentClaimState.owner_account_id`（`oc:pk:<64-lowercase-hex>`，可直接由对应私钥签名 `TransferMainToken` 转出，`crates/oasis7_world_state_publications/src/world/agent_claim_terminal_publication.rs`、`crates/oasis7_runtime/src/world/claim_release_admission.rs`、`crates/oasis7_runtime/src/tests/canonical_account_and_claim_auth_tests.rs`）。 实现定位：[代码](https://github.com/nil-studio/oasis7/blob/ef28aa8461e45fe277ca2ec28b485a1c9a0ac0ad/crates/oasis7/src/runtime/world/agent_claims.rs#L89-L242)；断言/历史样本：[证据](https://github.com/nil-studio/oasis7/blob/ef28aa8461e45fe277ca2ec28b485a1c9a0ac0ad/crates/oasis7/src/runtime/tests/agent_claims.rs#L328-L480)。
- 核对日期与基线：2026-11-05 设计 `B-d53e` / 2026-10-15 实现 `B-ef28`（[同本节共同基线](#aos-shared-review-baselines)）。
- 剩余范围：设计义务已形成准确专业组合；实现仍须落实正式原结果/责任索引及有权读面、跨旧 claim/制造/当前来源失效的实际 consumer、终态与未决交付/处罚的连续性、合法 reissue 与重认领防自动重复、当前救济和完整恢复。历史 upkeep/退款子范围不代签这些组合；依 CLAIM-03/04 取得实际 same-candidate 正反/恢复与入口证据，未执行。


- 要求：主动结束、到期、回收和争议限制必须区分原因与范围，保留已确认结果和未决义务，并只提供按当前资格重新评估的恢复、重新选择、申诉或安全停止路径。
- 专业权威：[`doc/world-runtime/prd.md`][r1]、[`doc/world-simulator/prd.md`][r2]
- 验收：[AC-WR-AOS-002](#ac-wr-aos-002)

<a id="ac-wr-aos-002"></a>
### AC-WR-AOS-002：结束与重认领保持连续且不可套利

Trace refs: O7-REQ-8b94a27c-bbae-4349-94c1-f1f40f46e287；声明：[REQ-WR-AOS-002](#req-wr-aos-002)；适用范围沿用本 AC 原覆盖条件。

- 给定：一个已生效的 Agent 控制关系进入主动结束、到期、回收或争议限制之一。
- 当：玩家查看结果并尝试恢复或重新认领。
- 则：结果显示原因、范围、历史 receipt、未决义务和真实可用路径；新的控制权必须重新通过当前资格、资源、容量和反滥用校验，重复请求不能重放支持、权限、财富或世界效果。

<a id="req-wr-aos-003"></a>
### REQ-WR-AOS-003：团队扩张必须保留取得、维护与授权边界

Trace ID: O7-REQ-f247bdc7-f4ae-4893-a35e-6840fab7f465

- 系统设计状态：已覆盖
- 实现状态：部分实现
- 系统设计依据：[制造与团队成长接收](../../world-runtime/runtime/agent-industrial-manufacturing.design.md#manufacturing-team-growth-reception)精确组合已有取得/维护、共享容量、主绑定和独立控制来源、显式授权及 D/O/C/原预算约束。原 IA/CF 自治、委托和责任 authority 保留，不新增团队收费或自动世界权力。
- 设计验证方法：[MFG-V08](../../testing/manual/agent-industrial-manufacturing-system-acceptance.manual.md#mfg-v08)以同候选对照单主经营、合法扩张、拒绝与恢复。
- 实现与验证依据：已交付按当前已持有数量计算 slot/cap、追加成本与持续 upkeep 的有限团队规模切片。 实现定位：[代码](https://github.com/nil-studio/oasis7/blob/ef28aa8461e45fe277ca2ec28b485a1c9a0ac0ad/crates/oasis7/src/runtime/agent_claims.rs#L47-L118)、[代码](https://github.com/nil-studio/oasis7/blob/ef28aa8461e45fe277ca2ec28b485a1c9a0ac0ad/crates/oasis7/src/runtime/world/agent_claims.rs#L12-L37)；断言/历史样本：[证据](https://github.com/nil-studio/oasis7/blob/ef28aa8461e45fe277ca2ec28b485a1c9a0ac0ad/crates/oasis7/src/runtime/tests/agent_claims.rs#L277-L325)；并随 [#10878](https://github.com/nil-studio/oasis7/issues/10878)（[PR #10917](https://github.com/nil-studio/oasis7/pull/10917) `1585ab938b80`、[PR #10947](https://github.com/nil-studio/oasis7/pull/10947) `d4c632b12e14`）在 [`claim_acquisition_admission.rs`](../../../crates/oasis7_runtime/src/world/claim_acquisition_admission.rs) 接入星区特许契约沉淀的 `agent_acquisition` 声望准入校验（缺省无损回退既有 `reputation_scores`），在 [`fleet_coordination.rs`](../../../crates/oasis7_world_gameplay_projection/src/fleet_coordination.rs) 与 [`flywheel_fleet_projection.rs`](../../../crates/oasis7_runtime_host/src/viewer/runtime_live/flywheel_fleet_projection.rs) 按真实挂载槽位派生 `Scout / Hauler / Operator / Command` 车队职能且不自动放大自治权限（单测见 [`fleet_coordination_tests.rs`](../../../crates/oasis7_world_gameplay_projection/src/fleet_coordination_tests.rs)）。
- 核对日期与基线：`2026-12-25`；基线 `nil-studio/oasis7@7a5378a112d6687404f6b846c33ecee39fe4ddd3`（增量登记 `#10917`/`#10947` 扩编情境声望准入与槽位职能分工投影；保留 2026-11-05 设计 `B-d53e` / 2026-10-15 实现 `B-ef28` [同本节共同基线](#aos-shared-review-baselines)）。
- 剩余范围：设计承接已明确；实现仍须完成真实制造/交付与当前 owner/source/identity consumer、全部竞争取得与授权 writer 的共享约束、原预算/未结责任及三端读面，并取得 MFG-V08 与原 V02/04/05/06/07、CF 方法的适用组合证据。现有 slot/cap/upkeep 切片不证明团队协同已实现；单主路线、真实额外成员和玩家理解仍分别验证。


- 要求：从一个主 Agent 扩张到团队时，每个额外 Agent 都必须经过当时有效的取得资格，并承担可读的取得、维护、授权和协调约束；团队成员数量不得自动放大自治范围、产能或世界权力，小规模独立路线必须继续可用。
- 专业权威：[`doc/game/prd.md`](../../game/prd.md)、[`doc/world-runtime/prd.md`][r1]、[`doc/world-simulator/prd.md`][r2]
- 验收：[AC-WR-AOS-003](#ac-wr-aos-003)

<a id="ac-wr-aos-003"></a>
### AC-WR-AOS-003：团队扩张不静默复制权力或自动产能

Trace refs: O7-REQ-f247bdc7-f4ae-4893-a35e-6840fab7f465；声明：[REQ-WR-AOS-003](#req-wr-aos-003)；适用范围沿用本 AC 原覆盖条件。

- 给定：玩家或组织从一个可操作的主 Agent 比较并申请一个或多个额外 Agent。
- 当：扩张前后分别检查取得、维护、授权、协调和独立经营路径。
- 则：每个额外 Agent 的取得与持续经营约束均可被追踪；团队扩张不静默扩大自治/责任范围、世界权力或自动产能，且玩家仍能选择小规模独立路线。Agent 专题的自治、委托与责任结果由其自身 authority 消费并验证，不由本条重复立法。

<a id="req-wr-aos-004"></a>
### REQ-WR-AOS-004：额外 Agent 常态供给必须通过工业订单表达

Trace ID: O7-REQ-e7deec0c-7c4b-4f08-a2df-db2839cda928

- 系统设计状态：已覆盖
- 实现状态：未实现
- 系统设计依据：[制造报价与承诺](../../world-runtime/runtime/agent-industrial-manufacturing.design.md#des-agent-mfg-001)、[资源/产能预留](../../world-runtime/runtime/agent-industrial-manufacturing.design.md#des-agent-mfg-002)、[生产与失败处置](../../world-runtime/runtime/agent-industrial-manufacturing.design.md#des-agent-mfg-003)、[交付原子身份与 claim](../../world-runtime/runtime/agent-industrial-manufacturing.design.md#des-agent-mfg-004)、[唯一性与权限变化](../../world-runtime/runtime/agent-industrial-manufacturing.design.md#des-agent-mfg-005)、[恢复兼容](../../world-runtime/runtime/agent-industrial-manufacturing.design.md#des-agent-mfg-006)、[跨入口读面及单主 Agent 路线](../../world-runtime/runtime/agent-industrial-manufacturing.design.md#des-agent-mfg-007)。这些条款承接本条首版的准确义务，专业政策的数值假设仍待实施后的平衡/玩家验证；不由已覆盖推断已实现。
- 实现与验证依据：固定基线下，[现有十一配方](../../../crates/oasis7_agent_api/src/world_quote/recipe_catalog.rs)及[工业完成准备器](../../../crates/oasis7_world_state/src/state/industry_transition/recipe_lifecycle.rs)只产材料/receipt；[Agent 身份准备器](../../../crates/oasis7_world_state/src/state/core_policy_transition.rs)承接 AgentRegistered，[claim 原子准备器](../../../crates/oasis7_world_state_publications/src/world/agent_claim_economic_publication.rs)要求目标已存在，[穷尽 publication 路由](../../../crates/oasis7_runtime/src/world/event_processing/publication.rs)没有制造订单/Agent 交付差量。已核对通用工业与既有 claim 两条正面生产链，不能由其存在、RegisterAgent 加 ClaimAgent 的组合或 snapshot 恢复声称制造已实现。当前只静态审读源码；历史 claim/工业测试仅承接原子范围（注：[#10878](https://github.com/nil-studio/oasis7/issues/10878) [PR #10917](https://github.com/nil-studio/oasis7/pull/10917) `1585ab938b80` / [PR #10947](https://github.com/nil-studio/oasis7/pull/10947) `d4c632b12e14` 仅在 [`claim_acquisition_admission.rs`](../../../crates/oasis7_runtime/src/world/claim_acquisition_admission.rs) 与 [`fleet_coordination.rs`](../../../crates/oasis7_world_gameplay_projection/src/fleet_coordination.rs) 补充 `ClaimAgent` 星区特许声望准入查找与已持有车队槽位职能投影，未引入工业制造订单或额外 Agent 交付状态机）。
- 核对日期与基线：`2026-12-27`；基线 `nil-studio/oasis7@b42b468c01e408f0bb88df5f6e452f4ed32ea5fa`（增量核对 `#10917`/`#10947` 与 [#10866](https://github.com/nil-studio/oasis7/issues/10866) [PR #11174](https://github.com/nil-studio/oasis7/pull/11174) `b42b468c` `agent_claim_quote` 整 `OC` 向上取整锁定 `slot-2 = 488 × 10^9` 原子单位报价，未改变工业制造订单未实现边界；保留 2026-10-19 静态源码 `e4bfdb8d2f03a3ccdc4a61a622881c19dbd272c6` [同本节共同基线](#aos-shared-review-baselines)）。
- 剩余范围：实现正式订单与 policy resolver、覆盖全部冲突入口的资源/取得容量预留守卫、合法生产进度、一次交付的身份/claim/控制来源/费用原子发布、正式 Service 与 host 的制造 owner 来源鉴权、释放/新认领后的来源失效与更新、持久恢复及适用 Viewer/API/Agent 读面；按[未来验证矩阵](../../world-runtime/runtime/agent-industrial-manufacturing.design.md#manufacturing-validation)补齐独立证据。首版之外的第三方撮合、远程交付、定制与经济转让未纳入设计覆盖。[#4850](https://github.com/nil-studio/oasis7/issues/4850)继续跟踪实现与验收，设计补齐不关闭该任务。

- 适用范围：已有一个主 Agent 的玩家或可核验经营主体，按[首版制造政策](#agent-manufacturing-policy)申请额外 Agent；首次注册或返回不经此路径。
- 要求：正式工业订单必须在确认前给出配方、制造投入、非零认领承诺、产能、时间和损失政策；确认/开工/完成/交付各自保留真实效果边界。当前资源与取得容量的全部适用守卫通过后才能预留，唯一权威交付才能创建额外身份并取得控制权；重复、跨请求、等待、失权和恢复不允许部分或重复供给。取得后维护、授权与协调义务持续，普通治理 quota 不直接发放或替代工业约束，单主 Agent/小规模独立路线继续有效。
- 专业权威：[`制造首版经济政策`][r6]、[`doc/world-runtime/prd.md`][r1]、[`doc/world-simulator/prd.md`][r2]
- 验收：[AC-WR-AOS-004](#ac-wr-aos-004)

<a id="ac-wr-aos-004"></a>
### AC-WR-AOS-004：工业供给不以治理 quota 或无成本路径替代

Trace refs: O7-REQ-e7deec0c-7c4b-4f08-a2df-db2839cda928；声明：[REQ-WR-AOS-004](#req-wr-aos-004)。

- 给定：玩家或组织已有合法主 Agent、可用工业和取得资格，比较一张首版世界内工业订单。
- 当：报价、确认、生产、交付、取消、失权、失败/等待或重试恢复发生。
- 则：下列结果分别可观察，只有全部适用义务获得同候选证据才可判定通过；Agent 专题的授权与责任结果只作为消费条件，不把工业订单变成新的委托权威。
- 验收源：[制造系统验收手册](../../testing/manual/agent-industrial-manufacturing-system-acceptance.manual.md)的 MFG-V01 至 MFG-V07；场景尚未执行，不是实现或运行证据。

| 验收情境 | 必须观察的结果 |
| --- | --- |
| 比较与单主 Agent 路线 | 确认前能分别读懂配方/制造投入、认领费/押金/维护、产能、交付位置/时间、最大损失和等待/不扩张选项；查看报价不预留或扣费，既有普通工业仍可继续 |
| 确认与容量竞争 | 缺任一必要投入/权限/产能/取得名额不产生部分预留；与普通生产、资金转移、其他认领及保供/组织处置竞争时不重复承诺同一资源；主 Agent 只注册、cap=2 且第二个制造完成后，普通 claim 第三个也必须被拒绝 |
| 完整生产与交付 | 消耗与进度可追溯；只有一次完整交付才创建唯一 Agent、来源、claim 与当前合法控制事实，并从真实交付起承担维护；目标没有 starter 记录时原合法主体仍可通过正式鉴权入口查看/指令，其他主体拒绝；生产完成/界面受理不被展示为交付 |
| 取消、等待与损失 | 开工前原路解冻，开工后不退已消耗投入；失权停产不累计合法生产进度，待交付有确定窗口/下一步；报废只结清未结部分，不自动转卖、返料或更换受益人 |
| 重复与恢复 | 同单换请求、重复 quote/lot、断线丢响应、权限变化和持久恢复只返回或继续原结果，不重复扣款、发 Agent、开启 slot-1 资助或创建控制旁路；释放/回收后旧 owner/source/grant 不复活，合法新认领与同主体身份恢复使用当前来源，主绑定和历史义务不被改写 |
| 持续义务与跨入口含义 | 主绑定与经济 claim 分开；取得后的维护/授权/协调保持，quota 不能直接生成供给。Viewer/API/Agent 只对实际支持范围表达同义阶段、未知和下一步，未实现入口如实不可用 |

<a id="req-wr-aos-005"></a>
### REQ-WR-AOS-005：经济转让必须重评资格并保留连续性

Trace ID: O7-REQ-42168149-c979-4211-9777-2d72f7050147

- 系统设计状态：已覆盖
- 实现状态：未实现
- 系统设计依据：[精确形成与授权](../../world-runtime/runtime/agent-economic-transfer-and-disposition.design.md#ad-authority-formation)、[五门槛及两阶段生效](../../world-runtime/runtime/agent-economic-transfer-and-disposition.design.md#ad-transfer-gates)、[真实资产/责任连续性](../../world-runtime/runtime/agent-economic-transfer-and-disposition.design.md#ad-economic-inventory-continuity)、[owner 与完整控制切点](../../world-runtime/runtime/agent-economic-transfer-and-disposition.design.md#ad-effective-owner-generation)、[原子恢复](../../world-runtime/runtime/agent-economic-transfer-and-disposition.design.md#ad-transaction-recovery)及[控制与历史接收](../../world-runtime/runtime/indirect-control-agency-execution-and-continuation.design.md#agent-disposition-control-history-consumer)承接全部当前条件、共享容量、真实资金与原义务、失败/过期/待决、唯一交割和跨入口历史。
- 关联专业政策：具体费用/期间选择只由原 [Gameplay 首版政策候选](../../game/gameplay/gameplay-agent-claim-economy-contract.prd.md#agent-disposition-policy)维护并随本组供原 owner 评审采纳。
- 设计验证方法：[AD02–AD08 验收方法](../../testing/manual/agent-economic-disposition-acceptance.manual.md#agent-disposition-transfer)分别对账五门槛、原债费/退款、控制/历史、未知并发和完整字节/费用。
- 设计核对基线：2026-11-05 固定 `b3658f94a7755fc766fbefe95e83a24566e6068c` 接收当次专业设计与方法修订（历史实现依据保持原范围）。
- 实现与验证依据：已补齐当前基线 Runtime 生产源码清单并沿[穷尽领域事件分派](https://github.com/nil-studio/oasis7/blob/6463975178f3d32ef6d8e19e14f0b24f1c7f9471/crates/oasis7/src/runtime/state.rs#L1008-L1140)、[模块输出](https://github.com/nil-studio/oasis7/blob/6463975178f3d32ef6d8e19e14f0b24f1c7f9471/crates/oasis7/src/runtime/world/module_runtime.rs#L156-L217)及[模块/回执消费边界](https://github.com/nil-studio/oasis7/blob/6463975178f3d32ef6d8e19e14f0b24f1c7f9471/crates/oasis7/src/runtime/world/event_processing.rs#L801-L884)闭合允许的状态写入。[claim/release action 合同](https://github.com/nil-studio/oasis7/blob/6463975178f3d32ef6d8e19e14f0b24f1c7f9471/crates/oasis7_agent_api/src/world_action/action.rs#L309-L322)及[claim API preflight 与提交](https://github.com/nil-studio/oasis7/blob/6463975178f3d32ef6d8e19e14f0b24f1c7f9471/crates/oasis7_chain_runtime/src/bin/oasis7_chain_runtime/agent_claim_api.rs#L127-L184)只有既有目标认领/释放合同；[claim 准备与报价重验](https://github.com/nil-studio/oasis7/blob/6463975178f3d32ef6d8e19e14f0b24f1c7f9471/crates/oasis7/src/runtime/world/agent_claim_economic_publication.rs#L91-L139)重验认领身份、容量与资金报价，经[claim publication 路由](https://github.com/nil-studio/oasis7/blob/6463975178f3d32ef6d8e19e14f0b24f1c7f9471/crates/oasis7/src/runtime/world/event_processing/publication.rs#L155-L170)、[state/journal 安装与事件路由](https://github.com/nil-studio/oasis7/blob/6463975178f3d32ef6d8e19e14f0b24f1c7f9471/crates/oasis7/src/runtime/world/event_processing/publication.rs#L414-L447)发布。[终态删除 claim、退款账本安装][r7]删除旧 claim 并安装退款账本，没有目标新持有人；[普通经济合同资源/声誉结算](https://github.com/nil-studio/oasis7/blob/6463975178f3d32ef6d8e19e14f0b24f1c7f9471/crates/oasis7/src/runtime/world/economic_contract_publication.rs#L180-L226)只结资源与声誉。[claim/upkeep 原子重试回放测试正文](https://github.com/nil-studio/oasis7/blob/6463975178f3d32ef6d8e19e14f0b24f1c7f9471/crates/oasis7/src/runtime/tests/agent_claims/raw_claim_monetary_publication_transaction_regressions.rs#L65-L128)含 claim/upkeep 失败不变、重试和回放断言，但本轮未运行，也不证明 Agent 经济转让的五门槛与未决义务连续性。 [claim事件全部消费分支](https://github.com/nil-studio/oasis7/blob/6463975178f3d32ef6d8e19e14f0b24f1c7f9471/crates/oasis7/src/runtime/state/apply_domain_event_gameplay_claims.rs#L9-L29)仅有创建/维护、轻生命周期、释放/回收；[新owner赋值](https://github.com/nil-studio/oasis7/blob/6463975178f3d32ef6d8e19e14f0b24f1c7f9471/crates/oasis7/src/runtime/world/agent_claim_economic_publication.rs#L211-L247)只属于未认领目标首次claim，[释放终态][r7]删除旧claim。当前权威 Runtime 未实现保留转让双方与未决义务的原子经济转让合同。 前轮 `3c0a31a6` 已读取 claim quote、upkeep/grace/reclaim 与测试定义；对应业务 CI job 为 skipped 的既有限界保留，本轮无新增运行结果。
- 核对日期与基线：2026-10-17 固定 `6463975178f3d32ef6d8e19e14f0b24f1c7f9471` 逐文件 Git blob 校验（[同本节共同基线](#aos-shared-review-baselines)）。（2026-12-28 增量登记 `#11110` / `#11368` 规则门控 `restricted_starter_claim_balance` 严禁混入非氪金协作托管与 `liquid OC` 流水零扩槽资格穿透护栏）
- 剩余范围：待实现已设计的正式经济处置入口、精确接受与当前 authority、完整域索引/全部 writer 和 owner 依赖、真实 liquid/受限退款/已付期间/容量原账、每阶段权威 guard 与完整 Final 发布、原配置留存和跨入口当前读模型；按 AD02–AD08 取得同候选证据。release 后另行 claim、资源合同、旧 grant 失效或重配置 ACK 不替代该合同；snapshot/replay 只恢复原结果。候选首版政策尚不构成历史批准或业务可用，设计接收不改变原未实现判断。

- 要求：Agent 的经济转让只能在当时有效的资格、容量、资源、治理和反滥用条件下生效，并保留既有身份、来源、审计历史、已生效结果和未决义务；经济转让本身不得推导额外自治、委托或世界权力。
- 专业权威：[`Agent claim 经济合同`][r3]、[`doc/world-runtime/prd.md`][r1]、[`doc/world-simulator/prd.md`][r2]
- 验收：[AC-WR-AOS-005](#ac-wr-aos-005)

<a id="ac-wr-aos-005"></a>
### AC-WR-AOS-005：转让生效点区分经济权利与 Agent 委托权威

Trace refs: O7-REQ-42168149-c979-4211-9777-2d72f7050147；声明：[REQ-WR-AOS-005](#req-wr-aos-005)；适用范围沿用本 AC 原覆盖条件。

- 给定：一个 Agent 的经济转让请求带有转让人、目标持有人、适用范围和待决义务。
- 当：提交、重连重试、资格变化或转让生效点发生变化。
- 则：权威结果只有在以下五类当前门槛全部通过后才生效：资格、容量、资源、治理、反滥用。任一门槛失败、过期或待决时，结果必须标明对应门槛、原因类别、当前 blocker 和下一步；不得产生部分转让、部分经济效果或隐含权限，重连、重复提交和旧请求重放不能绕过重新校验。转让前后的身份、来源、审计历史、已生效结果和未决义务连续可追溯。自治范围、旧授权失效、新目标和责任归因由 Agent 专题消费/验证，不能由经济转让条款重复授予或删除。

## 3. 权威边界

| 层级 | 本产品分册拥有 | 下层专业域拥有 |
| --- | --- | --- |
| 玩家价值 | Agent 控制权是可理解、可承诺、可维持和可结束的世界参与能力 | `game` 拥有经济规则、玩法保证和专业验收 |
| 权威状态 | 所有权、成本和失去控制权的结果属于同一权威世界因果链 | `world-runtime` 拥有校验、记账、状态、审计和恢复合同 |
| 玩家表达 | 玩家能够识别自己的 Agent、报价、风险与下一步 | `world-simulator` 拥有身份、Agent、Viewer 与 API 表达实现 |
| 验证 | 组合证据证明玩家没有免费、误认或不可解释的控制权路径 | `testing` 与 QA 拥有测试矩阵、样本和当前 verdict |

专业合同以 [`gameplay-agent-claim-economy-contract.prd.md`][r3] 为主入口。本分册不复制费用、倍率、余额来源、状态机、治理门禁、运营入口、字段或任务证据。

## 4. 组合验收

- AS-1：代表性首个控制权路径贯通可读报价、玩家明确确认、权威取得、玩家可见的有效控制权与下一步；首个路径不被包装成免费取得。
- AS-2：玩家能区分自己的可操作 Agent、未绑定 Agent 与其他玩家的 Agent；世界中存在其他实体不能替代自己的绑定或所有权证据。
- AS-3：代表性维持、主动结束或失去控制权路径能说明主要原因、保留或失去的结果，以及可用的恢复、重新选择或安全停止路径。
- AS-4：支持首个控制权的受限帮助不产生可转移财富、无限补贴、所有权旁路或对后续成长边界的豁免。
- AS-5：产品、game、runtime、Agent/Viewer 与 testing 指向同一候选和权威事实；局部 UI、运营记录或文档迁移不能单独证明产品承诺通过。
- AS-6：首个认领样例在确认前证明候选用途/差异、upfront 成本、确认后 upkeep runway、回收或失去触发、恢复/重新选择以及等待或替代动作；受限认领资助与 liquid starter OC 首聊解锁在同一因果链中仍可明确区分，且不产生免费认领或持续补贴含义。
- AS-7：主动结束、到期/回收和受争议限制的样例可区分原因与生效范围；每条路径保留历史 receipt 与未决义务的可审计连续性，并明确控制权停止后的恢复、重新选择、申诉或安全停止。重新取得控制权按当时资格重新评估，不能重置首个支持、逃避既有义务、取得额外容量或把历史记录转换为权限/财富。
- AS-8：代表性多路径恢复状态发布稳定、可区分的 `repair`、`rebuild`、`pivot` 比较项，每项含时间、资源、风险、保留收益和推荐原因；未知值可读降级，缺失/旧式资料不臆造选项，且查看或推荐不执行权威动作。
- AS-9：从一个主 Agent 扩张到团队的样例满足 [AC-WR-AOS-003](#ac-wr-aos-003)，额外 Agent 的取得、维护、授权和协调约束可追踪，自治/责任不会被静默放大，且小规模独立路线仍可继续；[智能体专题][r4]只消费其自治与责任结果。
- AS-10：额外 Agent 的世界内工业订单样例满足 [AC-WR-AOS-004](#ac-wr-aos-004)，资源、适用产能、交付时间、取得后的维护/授权/协调约束可追踪；普通治理 quota 不直接发放 Agent，且早期一个主 Agent 的经营锚点保持不变。
- AS-11：经济转让样例满足 [AC-WR-AOS-005](#ac-wr-aos-005)，资格、容量、资源、治理、反滥用五类门槛逐项可验证，且每类通过、失败、过期或待决结果均有 blocker 与下一步；转让生效点、身份/来源/历史/未决义务连续性可追踪，重试不能旁路或产生部分效果。[智能体专题][r4]只消费自治、旧授权失效、新目标和责任归因结果。

### 4.1 验收追踪

| 成功标准 | 专业 owner | 专业域 PRD-ID | 验证证据 | 测试层级 |
| --- | --- | --- | --- | --- |
| AS-1 / AS-3 | gameplay_designer / runtime_engineer / viewer_engineer | PRD-GAME-011 / PRD-WORLD_RUNTIME-001 | 报价、确认、持有、结束或回收的组合证据 | test_tier_required |
| AS-2 | agent_engineer / viewer_engineer / qa_engineer | PRD-GAME-011 / PRD-WORLD_SIMULATOR-001 / PRD-TESTING-003 | 当前玩家绑定/所有权与共享世界 Agent 可读边界 | test_tier_required |
| AS-4 | producer_system_designer / gameplay_designer / runtime_engineer / qa_engineer | PRD-GAME-011 / PRD-WORLD_RUNTIME-001 / PRD-TESTING-003 | 非免费、不可旁路和反滥用的权威与玩家可读证据 | test_tier_required |
| AS-5 | producer_system_designer / qa_engineer | PRD-GAME-011 / PRD-TESTING-003 | 同候选跨域组合审计 | test_tier_full |
| AS-6 | gameplay_designer / runtime_engineer / viewer_engineer / qa_engineer | PRD-GAME-011 / PRD-WORLD_RUNTIME-001 / PRD-WORLD_SIMULATOR-001 / PRD-TESTING-003 | 首个认领承诺包、持续成本、失去/恢复、替代决策与两类启动支持边界的组合证据 | test_tier_required |
| AS-7 | producer_system_designer / gameplay_designer / runtime_engineer / agent_engineer / viewer_engineer / qa_engineer | PRD-GAME-011 / PRD-WORLD_RUNTIME-001 / PRD-WORLD_SIMULATOR-001 / PRD-TESTING-003 | 结束/回收/争议限制的原因和范围、历史与义务连续性、可读恢复/停止、以及重新认领资格重评和反 churn 套利的组合证据 | test_tier_full |
| AS-8 | producer_system_designer / runtime_engineer / viewer_engineer / qa_engineer | PRD-WORLD_RUNTIME-001 / PRD-WORLD_SIMULATOR-001 / PRD-TESTING-003 | 权威恢复选项的完整发布、定性比较、未知/缺失降级与非执行边界 | test_tier_required |
| AS-9 | producer_system_designer / gameplay_designer / agent_engineer / runtime_engineer / qa_engineer | PRD-GAME-011 / PRD-WORLD_RUNTIME-001 / PRD-WORLD_SIMULATOR-016 / PRD-TESTING-003 | 主 Agent 到团队的取得、维护、授权、协调约束；自治/责任不因团队扩张静默放大；小规模独立路线与 Agent 专题消费边界 | test_tier_required |
| AS-10 | producer_system_designer / gameplay_designer / agent_engineer / runtime_engineer / qa_engineer | PRD-GAME-011 / PRD-WORLD_RUNTIME-001 / PRD-WORLD_SIMULATOR-016 / PRD-TESTING-003 | 工业订单的资源/产能/交付约束、治理 quota 非直接供给、取得后维护/授权/协调持续义务与早期单 Agent 锚点 | test_tier_full |
| AS-11 | producer_system_designer / gameplay_designer / agent_engineer / runtime_engineer / viewer_engineer / qa_engineer | PRD-GAME-011 / PRD-WORLD_RUNTIME-001 / PRD-WORLD_SIMULATOR-016 / PRD-TESTING-003 | 资格、容量、资源、治理、反滥用五门槛逐项重评；通过/失败/过期/待决 blocker、下一步、非部分生效与不可重放；转让生效点、经济连续性与身份/来源/历史/未决义务保留；自治、授权和责任由 Agent 专题消费 | test_tier_full |

## 5. Non-Goals

- 不冻结费用、倍率、宽限期、容量或回收参数。
- 不定义账本 bucket、资金 provenance、管理员权限、签名阈值、CLI 或运营 runbook。
- 不承诺免费 Agent、可转移启动财富、无限补贴、默认多 Agent 囤积或自动认领。
- 不把主动结束、短暂退出、候选切换或历史 receipt 视为重置首次支持、逃避既有义务、取得额外容量或转移控制权的机制。
- 不冻结恢复路径的数值成本、时长、成功率、排序算法、状态字段、API、界面布局或翻译字典，也不把比较卡或 Agent 推荐承诺为动作已提交、资源已保留或结果必然成功。
- 不以本文或历史任务状态声明当前 preview、可玩性或公开发行已经通过。

## 全量语义追踪

<a id="aos-semantic-trace-defaults"></a>
> **表注：** 下表各行除表内玩法主锚点外，均共同联合 [`doc/world-runtime/prd.md`][r1]、[`doc/world-simulator/prd.md`][r2] 与 [`doc/testing/prd.md`][r5] 取证；`003`～`005` 共同由 `producer_system_designer / gameplay_designer / agent_engineer / runtime_engineer / qa_engineer` 联审（标 `五角色联审`，`005` 另加 `viewer_engineer`）。

| REQ / AC | 专业 owner | 专业权威 | 验证证据 | 测试层级 |
| --- | --- | --- | --- | --- |
| [REQ-WR-AOS-001](#req-wr-aos-001) / [AC-WR-AOS-001](#ac-wr-aos-001) | `producer_system_designer` | [`Agent claim 经济合同`][r9] | 本专题对应要求、验收与专业 authority 的可导航追踪证据 | `test_tier_required` |
| [REQ-WR-AOS-002](#req-wr-aos-002) / [AC-WR-AOS-002](#ac-wr-aos-002) | `producer_system_designer` | [`Agent claim 经济合同`][r9] | 本专题对应要求、验收与专业 authority 的可导航追踪证据 | `test_tier_required` |
| [REQ-WR-AOS-003](#req-wr-aos-003) / [AC-WR-AOS-003](#ac-wr-aos-003) | 五角色联审 | [`game PRD`](../../game/prd.md#3-player-facing-authority-boundary)、[`团队成长接收`](../../world-runtime/runtime/agent-industrial-manufacturing.design.md#manufacturing-team-growth-reception) | 主 Agent 到团队的扩张样例；额外 Agent 的取得/维护/授权/协调约束、非静默权力与小规模独立路线；Agent 专题只消费自治/责任结果 | `test_tier_required` |
| [REQ-WR-AOS-004](#req-wr-aos-004) / [AC-WR-AOS-004](#ac-wr-aos-004) | 五角色联审 | [`制造首版经济政策`][r6] | 世界内工业订单的资源/产能/交付、治理 quota 非直接供给、交付后的维护/授权/协调与早期单 Agent 锚点 | `test_tier_full` |
| [REQ-WR-AOS-005](#req-wr-aos-005) / [AC-WR-AOS-005](#ac-wr-aos-005) | 五角色联审 + `viewer_engineer` | [`Agent claim 经济合同`][r9]、[`转让生效设计`](../../world-runtime/runtime/agent-economic-transfer-and-disposition.design.md#ad-transfer-gates) | 资格、容量、资源、治理、反滥用五门槛逐项重评；通过/失败/过期/待决 blocker、下一步、非部分生效与不可重放；转让生效点、身份、来源、审计历史、已生效结果和未决义务连续性；Agent 专题消费自治/授权/责任结果而不重复立法 | `test_tier_full` |

## 未决问题与证据边界

费用、维护/回收参数、团队容量、恢复成本与完整经济转让的专业设计和同候选证据须分别核对；本文的非零承诺与连续性要求不因这些缺口取消，也不因存在比较卡或历史任务而视为已实现。

核对责任由本文 Owner role 联合所列专业 owner 承担；解除触发是相应功能进入实现或对外 claim 评审前，按本条 REQ/AC 核定专业承接、固定候选与实际证据。未核清前保留上列缺口，不用结构检查推导完成。

[r1]: ../../world-runtime/prd.md
[r2]: ../../world-simulator/prd.md
[r3]: ../../game/gameplay/gameplay-agent-claim-economy-contract.prd.md
[r4]: ../agents-world-simulation/agent-authority-ownership-and-accountability.prd.md#agent-delegation-boundary
[r5]: ../../testing/prd.md
[r6]: ../../game/gameplay/gameplay-agent-claim-economy-contract.prd.md#agent-manufacturing-v1
[r7]: https://github.com/nil-studio/oasis7/blob/6463975178f3d32ef6d8e19e14f0b24f1c7f9471/crates/oasis7/src/runtime/world/agent_claim_terminal_publication.rs#L221-L234

[r8]: ../../game/gameplay/gameplay-agent-claim-economy-contract.design.md#claim-current-recovery
[r9]: ../../game/gameplay/gameplay-agent-claim-economy-contract.prd.md#public-claim-boundary
