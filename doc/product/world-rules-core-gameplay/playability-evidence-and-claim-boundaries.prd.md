# 可玩性证据与承诺边界

## 文档身份

- 所属产品模块：世界规则与玩法系统
- 上位产品 PRD：[`prd.md`](prd.md)
- 生命周期：`active`
- Owner role：`producer_system_designer`
- Last reviewed：2026-12-17
- 专业域权威：[`doc/game/prd.md`][r8]、[`doc/testing/prd.md`][r7]、[`testing-manual.md`][r5]

本文承载“玩家为何值得继续、当前能据此作出多强结论”的长期产品边界。它不定义测试脚本、证据字段、产物 schema、角色调度、PRD-TESTING ID、具体玩法数值或当前 release verdict；这些由 `game`、`testing`、相关实现专业域与根 `README.md` 分别拥有。

## 设计适用性与生命周期闭合

- 设计判定：`simple-topic-exemption`（`PRD-only-sufficient`）。
- 历史设计判定 Issue：#3680。
- 设计适用性理由：本 PRD 是证据层级与产品 claim 的判断合同，不定义独立玩家交互；测试、LiveOps 和发行 authority 保留相应实现与证据职责。
- 历史设计判定记录：本次分类见 [Issue #3680 C4 设计判定](https://github.com/nil-studio/oasis7/issues/3680#issuecomment-5652452993)，本次闭合要求见 [Issue #3680 accepted repair](https://github.com/nil-studio/oasis7/issues/3680#issuecomment-5652870280)。
本节的产品体验设计豁免不等于专业系统设计不适用；各要求的技术覆盖与实现证据分别按下列状态摘要核对。

## 1. 产品目标

oasis7 的持续世界、自动化回归或活跃模拟本身都不是可玩性的替代品。产品需要让玩家从自己的行动中获得可理解、可归因且能打开下一决策的世界后果，并在此基础上形成继续游玩的理由。

因此，产品结论必须同时回答：

1. 玩家采取了什么行动，系统是否接受并正确解释；
2. 世界因该行动发生了什么可归因的变化；
3. 该变化为玩家带来了什么新选择、恢复弹性、区域价值或下一次回访理由；
4. 当前证据只支持哪一级结论，仍缺少什么验证。

## 2. 玩家杠杆与持续价值

玩家杠杆必须形成同一条因果链：

`玩家行动 -> 可归因的世界变化 -> 新选择或可持续价值 -> 下一决策或回访理由`

- 环境事件、其他组织活动、Agent 自主推进、世界时间流逝、库存或吞吐增长，不能替代玩家自身影响的证明。
- 若样例只能证明世界在动，而无法证明玩家行动导致了可解释后果，则它只能说明环境活跃，不能支持“玩家已有效参与”或“值得继续玩”的产品结论。
- 首局、持续能力与成熟世界成长分别需要与其阶段相称的杠杆和继续理由；一次动作成功、单一指标改善或静态内容展示不能代签这些结果。
- 产品不要求每位玩家走同一条路线，但每条受支持路线都应让玩家理解主要收益、风险或约束、恢复选择以及下一次可决策点。

## 3. 分层证据与非替代边界

可玩性结论使用分层证据，而非单一“通过/失败”信号：

- 自动化与受控探针可以证明规则、可达性、回归和部分因果链没有失效，但不能单独证明玩家会愿意继续。
- 内部 synthetic 评审（`L4A`）可以暴露不同玩家视角下的困惑、断点或可能的继续动机；它仍是内部假设，不等于真实操作或外部玩家意愿。
- 具身 Agent 试玩（`L4B`）可以证明 Agent 已在真实入口执行操作并提供受限的继续游玩观察；它不能代替真实人类在真实环境、时间与机会成本下的意愿。
- 受控外部真实人类或真实环境信号（`L5`）才可回答相应范围内的外部玩家反应；它也不能被扩写为广泛市场成功或长期留存已获证明。

低层证据通过而高层证据缺失、冲突或被阻断时，产品结论必须停留在较低层，不得把自动化、内部评审、Agent 试玩或历史样例包装成更强的玩家价值承诺。

## 4. 产品结论边界

指标分三类：

- 技术硬约束：权威结果、守恒、授权、accepted/committed 区分、幂等及同世界资产/里程碑连续性；实际失败阻断相应能力开放。
- 体验结构检查：证明因果、真实选择、可执行恢复与继续路径；真人理解和动机另行观察。
- 诊断量：操作量、动作族、内容量、时长、等待比例及步骤重复。

18 操作、6 动作族、8 内容单元、30 分钟和 25% 等待不能作为通用最低通关门槛。

fixture、live 自动化和真人记录分别汇总；结构代理计数及默认 hook/replay 分数不能称为真人有效决策或回访意愿。

首轮以 5–8 名目标测试者两次会话定位卡点，逐人记录独立完成、提示后完成、他人代操作、未完成或未覆盖，并说明真实选择改变了什么；同一选择跨快照去重。自然未出现的事故记为未观察。约定第二次会话证明接续，自发回访另记；报告原始人数和情境，不从小样本推导 D1/D7 留存。技术可用、体验可理解、愿意继续分别判定。

`producer_system_designer` 可以基于当前、同一体验目标的分层证据给出 `go`、`watch`、`hold` 或 `block` 的产品建议，但必须说明已证明与尚未证明的范围。

- `go`：仅表示在明确的体验目标、玩家入口和证据窗口内可以继续下一阶段决策；不自动升级公开发布、技术预览或长期留存 claim。
- `watch`：已有正向或不足以定论的信号，需要继续观察、补样或验证解释。
- `hold`：高层证据缺失、相互冲突，或玩家杠杆/继续理由尚未成立，不能扩大产品结论。
- `block`：发现玩家无法形成可理解因果链、关键行动无可恢复路径，或现有 claim 与证据边界冲突；应先回到对应产品或专业域问题处理。

每个结论必须绑定其 formal 玩家入口和当前证据窗口。`viewer` 与 `pure_api` 的证据不能互相代签；当前公开状态与对外 claim envelope 仍由根 `README.md` 和玩家接入与发行模块拥有。

### 4.1 结论比较单位

产品建议只能比较同一结论比较单位内的证据：`体验目标 + formal 玩家入口 + 候选版本或明确变更范围 + 证据窗口`。当体验或结论对运行平台、设备或兼容环境敏感时，适用环境必须进入明确变更范围，并成为该比较单位的一部分；非平台敏感体验不强制按环境拆分。其中任一适用项不同，信号都只能作为相邻观察，不能与当前单位合并后升级结论。

- 同一入口上的不同候选版本，或同一候选版本上的不同体验目标，必须分别说明其已证明与未证明范围；不得以一个单位的正向信号抵消另一个单位的断点。
- 若平台、设备或兼容环境会改变玩家可进入性、可执行体验或结论解释，结论必须明确其适用环境；一个环境的正向信号不得抵消另一环境的阻断或未验证状态。若环境不会改变该体验或结论，不必人为拆分比较单位。
- 当变更范围无法辨识，或证据无法回链到一个结论比较单位时，该信号只能支持 `watch`，不能支持 `go`；若它正被用于支撑既有较强 claim，则该 claim 应降为 `hold`，直至范围重新可比。
- 本规则定义产品结论的比较语义；兼容范围只约束何时可以比较或合并证据，不把工程脚本可执行性当作玩家价值证据，也不新增测试字段、产物 schema、版本标识格式或当前 release verdict；这些仍由相应专业域维护。

### 4.2 可验证的玩家因果与结论要求

<a id="pe-shared-review-baselines"></a>
> **测试两域权威：** [`doc/testing/prd.md`][r7]、[`testing-manual.md`][r5]。
> **本节状态卡共同适用边界与静态审读基线：**
> - **共同证据与局部导航边界**：`REQ-WR-PE-001`～`003` 及对应 `AC-WR-PE-001`～`003` 均沿用原覆盖条件；所有核对均为只读静态审读，未执行产品运行、L4/L5 或真人验收（实际实现交付 PR 映射未逐条核清，固定生产源码仅作交付子范围依据，不因缺运行证据抹去已证子范围，亦不由设计接收升格原要求或实现状态）。卡末“局部专业设计导航”仅承担各段局部职责与待执行方法，完整设计接收以各卡系统设计依据的专业组合为准。
> - **静态源码审读基线 `B-3c0a`（`001`～`003`，2026-10-17）**：需求、专业设计与静态源码固定 `3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9`（后续对比 `main` 仅文档变化，源码依据继续适用）。
> - **专业接收设计核对基线（2026-11-05）**：`001` 固定已合入基线 `69f8483182d3427bbd5964f1b8d655a8583ec450` 与总纲组合接收；`002`、`003` 固定已合入基线 `d53e6e745d68c88f59d9aca009cd94451fb6be44` 与当次专业接收。

<a id="req-wr-pe-001"></a>
### REQ-WR-PE-001：玩家行动必须打开可理解的下一决策

Trace ID: O7-REQ-d2b0b0b0-51b3-4dc6-a6a5-de4c1a3ac4f3

- 系统设计状态：已覆盖
- 实现状态：部分实现
- 系统设计依据：[已采纳路径的玩家因果与组合接收](../../game/gameplay/gameplay-top-level-design.design.md#playability-path-composition)按原主题与阶段，将首局/持续工业、成熟成长/恢复/认可、共同形成/交换/持续服务、R&D、区域设施/charter/tenure/levy、工业创造/许可/跨区交付/保供、普通治理和独立恢复/组织连续性接回同一行动→真实效果→保留价值或义务→合法下一选择。接受、候选、分配、通过提案和技术安装均不代签各自真实结果；规则、费用、资格和恢复仍由原专题唯一拥有。
- 关联专业依赖：[首局选择](../../game/gameplay/gameplay-decision-delegation-return.design.md#des-adopt-001)、[有效委托](../../game/gameplay/gameplay-decision-delegation-return.design.md#des-adopt-002)、[原结果归因](../../game/gameplay/gameplay-decision-delegation-return.design.md#des-adopt-003)、[真实后继/回访](../../game/gameplay/gameplay-decision-delegation-return.design.md#des-adopt-004)、[成熟成果与成长](../../world-runtime/runtime/mature-world-regional-contribution.design.md#contribution-continuing-growth)、[交付受阻后的恢复分叉](../../world-runtime/runtime/production-recovery-comparison.design.md#mature-delivery-recovery-comparison)、[已采纳地方机会的实际消费](../../world-runtime/runtime/recognition-opportunity-settlement.design.md#recognition-consumers)继续保留已核的具体局部承接，其余主题依赖由总纲组合准确指向原合同；不把导航或局部实现当作全路径证据。
- 设计验证方法：[原结果与自测](../../testing/manual/agent-runtime-self-playtest.manual.md#st-03)、[成熟成长MRC09/10](../../testing/manual/mature-world-regional-contribution.manual.md#mrc-m09)、[交付恢复PRC08/09](../../testing/manual/production-recovery-comparison-acceptance.manual.md#production-recovery-08)、[地方机会RO03/05–08](../../testing/manual/recognition-opportunity-acceptance.manual.md#recognition-opportunity-03)、[真人理解/继续][r1]保留各自局部方法；完整后果类型按[逐主题验证映射](../../game/gameplay/gameplay-top-level-design.design.md#playability-path-verification)分别核正常结果、适用失败/漂移与原件未知/重连，保留各自独立oracle；同一局部正例不代签其它路径，真人理解与继续意愿另行取证。
- 实现与验证依据：canonical starter production_only路径已有玩家来源绑定的配方结算、owner输出和持久里程碑，实际snapshot/Viewer展示消耗、产出和下一Assembler候选，并明确仍需当前材料/电力/授权；这是本条玩家行动→因果结果→新选择的确切子范围。 [实际完成路径增加owner output ledger余额并记录持久starter milestone/settlement summary。](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/state/industry_transition/recipe_lifecycle.rs#L454-L575) [实际milestone匹配且Assembler authority合法时开放open_assembler_candidate_only，非只读静态文案。](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/state/starter_industrial.rs#L159-L207) [owner/site/origin/正量产出重验后把持久settlement投影到实际player feasibility。](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/viewer/runtime_live/starter_industrial_outcome.rs#L11-L85) [实际组件展示结算投入、数量、owner及有条件的下一候选。](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_viewer/software_safe_src/industrial_starter_outcome_card.jsx#L3-L24) [主Viewer挂载工业成果卡，非孤立组件。](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_viewer/software_safe_src/viewer_app.jsx#L2690-L2700)
- 增量实现补充（2026-12-19）：已随 [#9839](https://github.com/nil-studio/oasis7/issues/9839)（[#9922](https://github.com/nil-studio/oasis7/pull/9922) `c6084b52`、[#9965](https://github.com/nil-studio/oasis7/pull/9965) `9997948f`、[#10053](https://github.com/nil-studio/oasis7/pull/10053) `68fc13ec`，承接 [M4 产物挂载与输出背压](../../world-simulator/m4/industrial-resource-flow-contract.design.md#m4-item-capability-and-output-backpressure)）在 Runtime、Viewer `FactoryCapabilityBackpressureCard` 与 `oasis7_pure_api_client` 落地 `CommissionCapability` 四类产物显式挂载及副产物 `OutputContainerFull` 双路径守恒出清（`ClearByproductToSink` 与 `4:1 BackfillSlagSubgrade`），补齐中高级产物从纯整数库存转为可归因规则杠杆的子范围；并随 [#10877](https://github.com/nil-studio/oasis7/issues/10877)（[PR #10916](https://github.com/nil-studio/oasis7/pull/10916) `2feb94521d67`、[PR #10946](https://github.com/nil-studio/oasis7/pull/10946) `d63ef98bc334`）在 [`subsurface_mask.rs`](../../../crates/oasis7_runtime/src/domains/industrial/subsurface_mask.rs)、[`capability_backpressure_host.rs`](../../../crates/oasis7_runtime_host/src/viewer/runtime_live/capability_backpressure_host.rs)、[`gameplay_snapshot_lane.rs`](../../../crates/oasis7_runtime_host/src/viewer/runtime_live/gameplay_snapshot_lane.rs) 与 [`subsurface_discovery_surface.jsx`](../../../crates/oasis7_viewer/software_safe_src/subsurface_discovery_surface.jsx) 接入规则门控 `ActiveV1` 有限 `SensorPack` 勘探消耗退役、轮转星区特许契约履约升级 `verified_charter_contribution`（解除 `grind_only_flag`）及前端耐久徽章与履约按钮（单测见 [`subsurface_discovery_surface.test.jsx`](../../../crates/oasis7_viewer/software_safe_src/subsurface_discovery_surface.test.jsx)）；Epic [#9834](https://github.com/nil-studio/oasis7/issues/9834) 与 Phase 3 [#10874](https://github.com/nil-studio/oasis7/issues/10874) 代码切片已收口转测，同候选 L4B/L5 真人体验验证仍独立取证、不由代码合入代签。
- 核对日期与基线：`2026-12-25`；基线 `nil-studio/oasis7@7a5378a112d6687404f6b846c33ecee39fe4ddd3`（增量登记 `#10916`/`#10946` Phase 3 探针损耗与星区特许履约决策回路；保留 2026-12-19 `68fc13ec`、原组合设计 `69f84831` 与静态基线 `B-3c0a` [同本节共同基线][r3]）。；2026-12-28 增量登记 `#11109` / `#11251` Wave P4-2 老兵教条、快速走廊、防刷三轨实绩与双入口 `TacticalDigestV1` / 本地脱敏 `ChronicleCardV1` 及 `#11110` / `#11368` Wave P4-3 非氪金 `liquid OC` 协作托管、组织三阶协作里程碑与和平篇章纪念碑代码收口，`REQ-WR-PE-002` L4B/L5 真人验收继续由 `#11048` 独立承载
- 剩余范围：组合设计保留各原主题的适用条件；terminal-admission 正向专题、mode、战争和后续设施按原边界，组织连续性保留 draft 目标输入，不据未实现改为不适用。实施仍须将完整玩家归因/结果/后继和原未知结果恢复接到真实 formal 入口，并取得对应候选、主题及后果类型的实际证据；原首局候选不证明建成/稳定产能/实际交付，micro_depot opaque reference 不证明压力认证，认领图稿既有缺口也不由本次组合抹去。技术通过、玩家理解与愿意继续分别验证，本轮无业务或真人运行。

- 要求：每个受支持的游玩路径都必须形成“玩家行动 -> 可归因世界变化 -> 新选择或持续价值 -> 下一决策/回访理由”的链路；环境活跃、Agent 自主推进或静态展示不能代替玩家杠杆。
- 专业权威：[`doc/game/prd.md`][r8]、[`首局与持续游玩`][r6]
- 验收：[AC-WR-PE-001](#ac-wr-pe-001)

<a id="ac-wr-pe-001"></a>
### AC-WR-PE-001：动作后玩家能归因并继续选择

Trace refs: O7-REQ-d2b0b0b0-51b3-4dc6-a6a5-de4c1a3ac4f3；声明：[REQ-WR-PE-001](#req-wr-pe-001)；适用范围沿用本 AC 原覆盖条件。

- 给定：一个有明确 formal 玩家入口、体验目标和初始状态的代表性路径。
- 当：玩家完成一项被权威接受的行动并回到结果界面。
- 则：结果能说明行动造成的世界变化、收益/风险或 blocker，并提供至少一个真实下一选择或恢复路径；若变化来自环境或自动化而非玩家，样例不能声称玩家已有效参与。

<a id="req-wr-pe-002"></a>
### REQ-WR-PE-002：证据层级不得越级代签玩家价值

Trace ID: O7-REQ-1a903b9b-03df-4ae2-86f2-2a767affc9c1

- 系统设计状态：已覆盖
- 实现状态：未实现
- 系统设计依据：[L4独立判断](../../testing/design.md#l4-judgment-boundary)与[跨证据消费者接收][d1]组合[总纲评审分层][d2]及[评分证据边界][d3]，明确原L4结果/评分、玩法评审、真人观察、汇总和发布材料各自能支持的结论；低层不能代签L5或广泛市场成功，缺失/冲突和独立阻断保持。
- 设计验证方法：[L4-C03/C04][r4]、[SourceScene核对][r2]及[真人独立评估][r1]核原来源、独立判定和消费者声明；评分、运行、人工结论不互相代签。
- 实现与验证依据：L4B runner确有watch/hold与human-equivalence文字、scaffold内部人类佐证说明；但未认定为本条防层级代签的直接交付：它仍以step/progress/ACK自动推导Agent继续与玩家杠杆。 [现行合同禁止step/progress/ACK自动生成Agent继续或杠杆分；旧runner产物默认为unreviewed且不覆盖已评审verdict。](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/doc/testing/prd.md#L183-L190) [真实runner summary writer把单次正向结果限定watch、负向hold并输出human_equivalence_note，不把本次Agent动作当作真人意愿。](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/scripts/run-playability-l4b-agent.sh#L522-L590) [既有summary更新直接替换combined_stage_recommendation并写入human_equivalence_note；未读取比较单位或已有独立blocker，已由现行合同保留的实现缺口，非新finding。](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/scripts/run-playability-l4b-agent.sh#L697-L739)
- 基线：`d53e6e74` / `B-3c0a`（[共同基线][r3]）；2026-12-20 主干 `453132a1` 拆包后源码复核。
- 剩余范围：必要证据消费者的设计和方法已组合接收；真实runner/summary/公开claim接线及当前证据仍须逐项落实。旧runner以world-step/progress和submit ACK生成leverage pass、human note层级歧义及默认构建/session等已披露实施缺口继续按原#4438关闭决定和PR4641合同保留，关闭不表示修复；本轮无真实L4/L5执行或公开结论升级。

- 要求：自动化、受控探针、L4A synthetic 和 L4B 具身 Agent 只能支持各自层级的规则、困惑或受限继续游玩结论；只有相应范围的 L5 真实人类/真实环境信号才可支持外部玩家反应，且不能扩写为广泛市场成功。
- 专业权威：同[测试两域权威][r3]。
- 验收：[AC-WR-PE-002](#ac-wr-pe-002)

- 局部专业设计导航：[评分子链][d3]仅说明评分来源、尝试与评审归属保留及数值不可越级代签。

- 局部专业设计导航：[玩法总纲的总纲评审证据分层][d2]仅接收本专题评审将结构回归、live/provider、L4A/L4B 和 L5 的证明范围分开；低层不能代签真人继续意愿。

<a id="ac-wr-pe-002"></a>
### AC-WR-PE-002：低层正向证据保持低层结论

Trace refs: O7-REQ-1a903b9b-03df-4ae2-86f2-2a767affc9c1；声明：[REQ-WR-PE-002](#req-wr-pe-002)；适用范围沿用本 AC 原覆盖条件。

- 给定：自动化规则探针通过，或 L4A/L4B 样例出现正向继续信号，但没有相应 L5 证据。
- 当：产品评审准备给出玩家价值、公开可用性或长期留存结论。
- 则：结论明确停留在已覆盖层级，记录缺失/冲突证据，并保持 watch、hold 或 block；不得把世界在动、Agent 完成操作或内部模拟包装为真实玩家愿意继续。

<a id="req-wr-pe-003"></a>
### REQ-WR-PE-003：产品建议必须绑定同一比较单位

Trace ID: O7-REQ-bacdddac-0615-4447-9242-0145c1cc4e07

- 系统设计状态：已覆盖
- 实现状态：部分实现
- 系统设计依据：[L4结果记录](../../testing/design.md#l4-result-record)与[完整比较单位的消费][d1]组合[总纲比较单位][d4]及[评分与产品比较的区别][d5]，绑定体验目标、formal入口、候选或明确变更范围、窗口及影响解释的环境；错配只作相邻观察，未知watch/更强claim时hold，其他单位阻断不被均值抵消。
- 设计验证方法：[L4-C03/C04][r4]、[候选/来源反例][r2]及[真人准备与复测](../../testing/manual/first-session-human-playtest.manual.md#human-study-retest)逐个改变入口、目标、候选/范围、窗口和适用环境，保留旧阻断和新尝试的各自结果。
- 实现与验证依据：L4 scaffold实际记录git_head、formal_surfaces、run_id、known_blockers和证据路径；runner实际记录起止时间、target_claim/change_scope及原始状态路径，构成比较单位的部分归属资料。 [现行合同明确PR4641仅文档承接、#4438按决定关闭而实现未修；current_attempt和事实/体验判断须分离。](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/doc/testing/prd.md#L147-L195) [真实scaffold writer写git_head、formal_surfaces、run_id、known_blockers与artifact路径；这些是已交付证据归属记录，不是完整comparison-unit判定。](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/scripts/prepare-playability-l4-review.sh#L429-L482) [manifest读入只提取output_dir/card_path/summary_path，未校验git_head/formal_surfaces与当前run。](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/scripts/run-playability-l4b-agent.sh#L124-L152)
- 基线：`d53e6e74` / `B-3c0a`（[共同基线][r3]）；2026-12-20 主干 `453132a1` 拆包后源码复核。
- 剩余范围：比较规则与现有消费者设计已承接；已查summary updater未核git_head/formal_surfaces、直接写单run watch/hold及其他消费接线仍属实施/验证剩余。沿原#4438关闭决定与PR4641合同保留该缺口，不声称已修复或发生实际错误发布；按同一比较单位取得真实结果与修复复测，本轮未执行。

- 要求：`go/watch/hold/block` 只能比较同一体验目标、formal 玩家入口、候选版本/变更范围、证据窗口及适用环境（若环境影响解释）的证据；范围不明或证据不可回链时不得升级结论。
- 专业权威：同[测试两域权威][r3]。
- 验收：[AC-WR-PE-003](#ac-wr-pe-003)

- 局部专业设计导航：[评分子链][d5]仅说明描述性评分组与产品比较单位的区别及独立阻断保留。

- 局部专业设计导航：[玩法总纲的总纲评审比较单位][d4]仅接收本专题建议固定体验目标、formal 入口、候选或明确变更范围、证据窗口；环境影响解释时纳入范围。

<a id="ac-wr-pe-003"></a>
### AC-WR-PE-003：不匹配样本不能抵消阻断

Trace refs: O7-REQ-bacdddac-0615-4447-9242-0145c1cc4e07；声明：[REQ-WR-PE-003](#req-wr-pe-003)；适用范围沿用本 AC 原覆盖条件。

- 给定：两个样本在入口、体验目标、候选版本、证据窗口或适用环境中至少有一项不同。
- 当：评审尝试合并证据或提升产品建议。
- 则：系统将其标为相邻观察；范围不明只能支持 `watch`，若被用来支撑更强 claim 则降为 `hold`，不同环境或入口的阻断不能被另一单位的正向信号抵消。

## 5. 与相邻产品专题的边界

- [`首局与持续游玩`][r6]定义首局信任、后引导和首次持续能力的具体产品结果；本文定义这些结果可被作出何种可玩性结论。
- [`成熟世界成长与区域参与`](mature-world-progression.prd.md)定义成熟世界中的独立成长与区域价值；本文要求其样例不能把世界活跃误写为玩家杠杆。
- `doc/testing/governance/` 保留分层测试机制、详细证据规则、operator 入口、评审卡和专业验收；本文只链接其结论边界，不复制或改写其专业权威。
- 当前公开可用性、发行阶段和社区承诺不由本文升级；它们必须遵守根 `README.md` 与 `player-entry-distribution` 的独立权威。

## 6. 组合验收

- PE-1：代表性样例能够用同一条因果链说明玩家行动、可归因世界变化、新选择或价值，以及下一决策或回访理由。
- PE-2：任何仅证明自动化通过、世界活跃或内部模拟正面的样例，均不会被表述为已证明真实玩家愿意继续。
- PE-3：产品结论明确标明其支持的层级、体验目标、formal 玩家入口、候选版本或明确变更范围、证据窗口和未证明部分；当体验或结论对运行平台、设备或兼容环境敏感时，明确变更范围必须说明适用环境。只有同一结论比较单位内的证据可以合并，低层证据不越级代签 `L4A`、`L4B` 或 `L5`。
- PE-4：`go/watch/hold/block` 建议不会扩大公开状态、发行就绪或长期留存承诺，并在证据冲突或玩家杠杆缺失时保持 `hold` 或 `block`。

### 6.1 验收追踪

| 成功标准 | 专业 owner | 专业域权威 | 验证证据 | 测试层级 |
| --- | --- | --- | --- | --- |
| PE-1 | producer_system_designer / gameplay_designer / qa_engineer | `doc/game/prd.md`; `doc/testing/prd.md` | player leverage 与 world-activity 区分的代表性样例 | test_tier_full |
| PE-2 / PE-3 | producer_system_designer / qa_engineer | `doc/testing/prd.md`; `testing-manual.md` | 分层证据、non-substitution、结论比较单位（含条件化兼容范围）与 formal-surface 组合审计 | test_tier_required |
| PE-4 | producer_system_designer / qa_engineer / liveops_community | 根 `README.md`; `doc/testing/prd.md`; `doc/product/player-entry-distribution/prd.md` | 当前证据窗口、产品建议与公开 claim 边界对账 | test_tier_full |

具体测试命令、卡片字段、角色触发矩阵、执行记录和当前 verdict 均由专业域与 GitHub task issue evidence 维护。

## 7. Non-Goals

- 不把内部评审、Agent 试玩或外部信号变成新的正式玩家角色、发行等级或默认 release gate。
- 不定义玩法数值、UI 表现、Agent 行为、测试脚本、证据 schema 或人工/自动化执行顺序。
- 不以本产品分册、历史任务完成态或旧样例宣称当前版本已证明好玩、已可公开发行或已具备长期留存。

## 全量语义追踪

<a id="pe-semantic-trace-defaults"></a>
> **表注：** 下表各行均由 `producer_system_designer` 主责（标 `同表首`），除表内主锚点外均共同联合 [`doc/testing/prd.md`][r7] 与 [`testing-manual.md`][r5] 取证；`验证证据` 列标 `同表首追踪要求` 的行均核对本专题对应要求、验收与专业 authority 的可导航追踪证据。

| REQ / AC | 专业 owner | 专业权威 | 验证证据 | 测试层级 |
| --- | --- | --- | --- | --- |
| [REQ-WR-PE-001](#req-wr-pe-001) / [AC-WR-PE-001](#ac-wr-pe-001) | 同表首 | [`doc/game/prd.md`][r9] | 同表首追踪要求 | `test_tier_required` |
| [REQ-WR-PE-002](#req-wr-pe-002) / [AC-WR-PE-002](#ac-wr-pe-002) | 同表首 | [`doc/game/prd.md`][r9]、[`L4 独立判断`](../../testing/design.md#l4-judgment-boundary) | 同表首追踪要求 | `test_tier_required` |
| [REQ-WR-PE-003](#req-wr-pe-003) / [AC-WR-PE-003](#ac-wr-pe-003) | 同表首 | [`doc/game/prd.md`][r9]、[`L4 结果记录`](../../testing/design.md#l4-result-record) | 同表首追踪要求 | `test_tier_required` |

## 未决问题与证据边界

每项产品建议仍需匹配实际意图、入口、候选版本/观察窗口与环境；低层证据不能替代玩家价值或扩大公开结论。尚未核清的样本与专业承接保持未核实，不据文档检查填补证据。

核对责任由本文 Owner role 联合所列专业 owner 承担；解除触发是相应功能进入实现或对外 claim 评审前，按本条 REQ/AC 核定专业承接、固定候选与实际证据。未核清前保留上列缺口，不用结构检查推导完成。

[r1]: ../../testing/manual/first-session-human-playtest.manual.md#human-study-assessment
[r2]: ../../testing/manual/agent-runtime-self-playtest.manual.md#source-scene-check
[r3]: #pe-shared-review-baselines
[r4]: ../../../testing-manual.md#l4-toolchain-validation
[r5]: ../../../testing-manual.md
[r6]: first-session-and-continuation.prd.md
[r7]: ../../testing/prd.md
[r8]: ../../game/prd.md
[d1]: ../../testing/design.md#playability-evidence-consumer-reception
[d2]: ../../game/gameplay/gameplay-top-level-design.design.md#evidence-layer-boundary
[d3]: ../../testing/playability/playability-evidence.design.md#feedback-score-evidence-boundary
[d4]: ../../game/gameplay/gameplay-top-level-design.design.md#comparison-unit-boundary
[d5]: ../../testing/playability/playability-evidence.design.md#feedback-score-comparison-boundary
[r9]: ../../game/prd.md#3-player-facing-authority-boundary
