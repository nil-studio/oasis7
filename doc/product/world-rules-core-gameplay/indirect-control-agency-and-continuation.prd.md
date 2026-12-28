# 间接控制下的玩家能动性与续接

## 文档身份

- 所属产品模块：世界规则与玩法系统
- 上位产品 PRD：[`prd.md`](prd.md)
- 生命周期：`active`
- Owner role：`producer_system_designer`
- Last reviewed：2026-12-17
- 专业域权威：[`PRD-GAME-014`][r1]、[`doc/world-runtime/prd.md`][r2]、[`doc/world-simulator/prd.md`][r3]、[`doc/testing/prd.md`][r5]

本文是长期产品分册，承载玩家通过 Agent 间接推动世界时的能动性、因果可读性、干预与续接承诺。它补充 [`首局与持续游玩`](first-session-and-continuation.prd.md)，但不重复后者拥有的首局引导、首次持续能力与成长承接，也不冻结字段、状态枚举、UI/API、runtime/Agent 实现、测试步骤、任务状态或历史 verdict。

## 设计适用性与生命周期闭合

- 设计判定：`simple-topic-exemption`（`PRD-only-sufficient`）。
- 产品权威边界：本 PRD 是本专题唯一的产品权威，直接承载玩家价值、产品承诺、REQ/AC 与组合验收；本专题不设置配对产品 design。其他专业 PRD 或 design 只是依赖，不重定义本文的产品语义。
- 专业合同委托：[`PRD-GAME-014`][r1] 继续拥有玩法保证、字段/状态/失败签名与专业验收；[`DES-WR-IA`](../../world-runtime/runtime/indirect-control-agency-execution-and-continuation.design.md) 仅承接跨 runtime、Agent、Viewer/API 与 QA 的技术边界和验证映射。上述专业文档不把实现状态、任务或证据迁入本文，也不能替代本文的产品 authority。
- 历史设计判定 Issue：#3680。
- 设计适用性理由：本 PRD 已直接承载产品承诺与 REQ/AC；独立 design 不增加新的信息分层、交互状态编排或策略取舍，专业文档只保留其各自的玩法和技术合同。
- 历史设计判定记录：本次分类见 [Issue #3680 C4 设计判定](https://github.com/nil-studio/oasis7/issues/3680#issuecomment-5652452993)，本次闭合要求见 [Issue #3680 accepted repair](https://github.com/nil-studio/oasis7/issues/3680#issuecomment-5652870280)。
本节的产品体验设计豁免不等于专业系统设计不适用；各要求的技术覆盖与实现证据分别按下列状态摘要核对。

## 1. 产品承诺

玩家通过目标与 Agent 间接推动持续世界时，始终能理解自己正在追求什么、系统是否接受并如何推进、当前后果或阻塞为何发生，以及现在可以如何继续、改道或恢复；离开后返回仍可从这一决策链继续，而不是旁观不可解释的自动行为。

间接控制不是第一人称逐帧操控，也不是让 Agent 隐藏过程后替玩家做完一切。Agent 可以在世界规则、资源、权限和治理边界内自主执行，但玩家必须保有理解主要因果、修正方向和作出下一次决定的能力。

## 2. 玩家体验边界

- 每个受支持的玩家意图形成可读闭环：`选择目标或行动 -> 接受或拒绝 -> 推进或阻塞 -> 可读后果 -> 下一决策或恢复`。
- 对显式推进或 step 意图，请求被排队或接受必须与观察到的完成分开表达；反馈应能关联当前请求。适用完成窗口内没有观察到进展时，必须表达为本次窗口的无进展而不是成功或永久失败，并保留下一决策。
- 被接受的控制只取得一次真实处理机会，不保证 Agent 必然产生行动或世界事件。等待、空结果、自动调度、界面计数或重新加载都不能被包装成玩家已经推进；玩家应看到最近可信状态并保有等待、改道、修正或重新聚焦的下一决策。
- 玩家能够把当前世界变化归因到自己的主意图，读懂主要付出、进展或无进展、阻塞与下一步；世界仍在运行或存在原始日志不能代替这一结果。
- 当前路线不可行、被改道或不再值得等待时，玩家保有下一次决策权，能够理解原因并选择等待、修复、改道、重新聚焦，或安全结束当前意图后重新定目标。
- 玩家可以暂时探索或离开，但能够重新聚焦；重连或回流后能够恢复当前目标、主要阻塞、最近后果与可执行下一步，而不是回到无目标观察。
- 当 Agent 使用长期记忆影响当前决定时，玩家能够理解相关记忆的来源和作用，并能提交纠正或重排当前意图；纠正是否接受、影响范围及生效结果由 Agent 与 Viewer 专业合同拥有。
- 对记忆驱动、社交、治理或冲突决策，玩家能够沿同一因果链理解：被接受的意图、Agent 的可读理由/证据、stakes 与预期后果、替代方向、可用的打断或纠正、最早生效点及纠正后的结果。请求或提案被接受只代表进入权威处理，不代表世界规则已经应用、后果已经发生或提案已经结算。
- Viewer 与 pure API 等正式玩家入口以同一权威世界事实支撑上述体验；入口布局、字段和实现机制可以不同，但不能制造不同的意图、因果或下一步真值。

## 3. 权威与组合关系

| 层级 | 本产品分册拥有 | 下层专业域拥有 |
| --- | --- | --- |
| 玩家价值 | 间接控制仍然保有可理解、可干预、可恢复的玩家能动性 | `game` 定义玩法规则、保证项、失败签名与专业验收 |
| 权威执行 | 玩家意图、世界后果和阻塞处于同一可解释因果链 | `world-runtime` 定义权威状态、校验、执行、回放与恢复合同 |
| 玩家入口与 Agent | 正式入口能够表达同一意图、因果、干预和续接结果 | `world-simulator`、Agent 与 Viewer 专业文档定义 API/UI、记忆和交互实现 |
| 验证 | 组合证据必须证明玩家能理解并继续决策 | `testing` 与 QA 权威拥有测试矩阵、命令、样本和当前 verdict |

`PRD-GAME-014` 的长期产品承诺由本文承载；其专业合同以 [`gameplay-indirect-control-agency-contract.prd.md`][r1] 为主入口，继续拥有玩法保证、失败判据与专业验证。IA-1 至 IA-7 只裁定组合体验，不能替代该专业合同；本分册不复制其中的字段矩阵、状态 taxonomy、bounded-response 规则、API parity、失败签名或任务证据。

## 4. 组合验收

- IA-1：代表性流程能够证明 `玩家意图 -> Agent 解释与执行 -> 权威规则校验 -> 世界后果 -> 可读因果 -> 下一决策或恢复` 形成同一条端到端链路。
- IA-2：正式玩家入口都能回答四个问题：玩家要求了什么、系统是否接受、为什么当前这样推进或阻塞、现在最有效的下一步是什么。
- IA-3：路线被阻塞、替换或改道时，玩家能够理解原因并使用至少一种有效的干预、重排、fallback 或恢复路径；没有安全路径时能够返回新的决策面。
- IA-4：离开和返回后，玩家能够从最近有效意图、主要阻塞、最近后果和下一步继续，而不依赖原始日志重建上下文。
- IA-5：记忆驱动的行动能够说明相关记忆为何影响当前决定，并提供可理解的纠正结果；未使用长期记忆的流程不因此被要求引入记忆系统。
- IA-6：产品层、game、runtime、Agent/Viewer 与 testing 的证据指向同一候选和权威事实；任一局部 green、文档建档或世界持续 tick 都不能单独证明本产品承诺通过。
- IA-7：代表性记忆驱动、社交、治理或冲突决策可用同一 receipt 证明意图接受、理由、stakes、替代、纠正、生效点与纠正结果，并明确请求/提案接受与权威应用的边界。

### 4.1 验收追踪

> **表注：** 下表各标准均由 `gameplay_designer` 参与，共同依托 `doc/game/prd.md`（`PRD-GAME-014`），除 `IA-1` 外均含 `qa_engineer` 与 `PRD-TESTING-003`（`doc/testing/prd.md`）。

| 成功标准 | 附加专业 owner | 附加 PRD-ID | 附加权威文档 | 验证证据 | 测试层级 |
| --- | --- | --- | --- | --- | --- |
| IA-1 | runtime_engineer / agent_engineer / viewer_engineer | PRD-WORLD_RUNTIME-001 / PRD-WORLD_SIMULATOR-001 | `doc/world-runtime/prd.md`; `doc/world-simulator/prd.md` | 同一意图贯通 Agent、权威校验、世界后果、玩家因果与下一步的组合证据 | test_tier_full |
| IA-2 | viewer_engineer | PRD-WORLD_SIMULATOR-001 | `doc/world-simulator/prd.md` | Viewer 与 pure API 各自入口的意图、接受、主因果和下一步对账 | test_tier_full |
| IA-3 | runtime_engineer / agent_engineer | PRD-WORLD_RUNTIME-001 | `doc/world-runtime/prd.md` | 阻塞、替换、改道、fallback、重排及无安全路径时返回决策面的证据 | test_tier_required |
| IA-4 | runtime_engineer / viewer_engineer | PRD-WORLD_RUNTIME-001 / PRD-WORLD_SIMULATOR-001 | `doc/world-runtime/prd.md`; `doc/world-simulator/prd.md` | 重连或回流后的意图、阻塞、后果与下一步恢复证据 | test_tier_required |
| IA-5 | agent_engineer / viewer_engineer | PRD-WORLD_SIMULATOR-001 | `doc/world-simulator/prd.md` | 记忆来源、当前用途、纠正与结果可读性证据 | test_tier_required |
| IA-6 | producer_system_designer / runtime_engineer / agent_engineer / viewer_engineer | PRD-WORLD_RUNTIME-001 / PRD-WORLD_SIMULATOR-001 | `doc/world-runtime/prd.md`; `doc/world-simulator/prd.md` | 同候选跨域组合审计；产品文档、局部测试或世界 tick 不得代签 | test_tier_full |
| IA-7 | runtime_engineer / agent_engineer / viewer_engineer | PRD-WORLD_RUNTIME-001 / PRD-WORLD_SIMULATOR-001 | `doc/world-runtime/prd.md`; `doc/world-simulator/prd.md` | 跨动作 causal-decision receipt、请求/提案接受与权威应用边界、纠正生效与结果的组合证据 | test_tier_required |

### 4.2 产品要求与叶子验收

<a id="ia-shared-review-baselines"></a>
> **本节状态卡共同性质、权威与静态审读基线：**
> - **共同要求属性与专业权威**：`REQ-WR-IA-001`～`003` 均为 `目标要求`，专业权威均联合 [`PRD-GAME-014`][r1]、[`doc/world-runtime/prd.md`][r2] 与 [`doc/world-simulator/prd.md`][r3]；对应 `AC-WR-IA-001`～`003` 适用范围均沿用原覆盖条件。验证方法均按设计审读、contract 与 live 分层，实际玩家理解另留观察证据。
> - **`B-25b3`（`001`～`003` 设计接收核对，2026-11-05）**：固定 `25b3e4d658616e453f2773c34b5b3e56a6729597` 加本次专业条款/方法增量（仅接收目标设计与验证方法，不改变既有实现判断、原源码候选与历史核对日期，未运行或补造通过结果）。
> - **`B-ef28`（`001`、`002` 实现静态审读，2026-10-15）**：需求、专业设计与静态源码固定 `ef28aa8461e45fe277ca2ec28b485a1c9a0ac0ad`（只读源码和断言，未运行 Rust、正式入口或真人验收；历史样本以原候选/环境为准，其余交付 PR 未逐条核定，[核对任务 #4698](https://github.com/nil-studio/oasis7/issues/4698) 仅记录审查）。
> - **`B-3c0a`（`003` 实现静态审读，2026-10-17）**：需求、专业设计与静态源码固定 `3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9`（仅 GitHub 只读源码及 CI 日志审查，未运行 Rust 或正式玩家入口；同 SHA CI 业务 job 为 skipped，不记为测试通过，交付 PR 完整映射未核清）。

<a id="req-wr-ia-001"></a>
### REQ-WR-IA-001：间接控制必须区分意图接受与世界生效

Trace ID: O7-REQ-e3193bfb-799b-4a55-bb9d-c7fa59e90185

- 系统设计状态：已覆盖
- 实现状态：部分实现
- 系统设计依据：[DES-WR-IA-001](../../world-runtime/runtime/indirect-control-agency-execution-and-continuation.design.md#des-wr-ia-001)与[领域因果接收][r7]共同承接原意图、领域请求和结果的准确关联；[提交前可读性](../../game/gameplay/gameplay-indirect-control-agency-contract.design.md#1-intent-legibility-beforeat-commit)、[因果回执](../../game/gameplay/gameplay-indirect-control-agency-contract.design.md#2-execution-acknowledgement-with-causality)、[打断](../../game/gameplay/gameplay-indirect-control-agency-contract.design.md#agency-interruption-hooks)与[有界后果](../../game/gameplay/gameplay-indirect-control-agency-contract.design.md#4-bounded-consequence-readability)保留原玩家保证（接受、实际推进、领域后果和下一步分别取源，不把局部实现或解释提升为世界效果）。
- 系统设计验证方法：[领域组合方法][r4] IA-C01–06 核对各原领域正常、拒绝、纠正、错误原件及回流对照与七类信息。
- 实现与验证依据：已交付 exact intent/digest 重试和 `accepted→completed` 边界（completion 要求完整 authority tuple、effect intent 与先前已提交匹配 receipt）：[agent_intent.rs#L222-L261](https://github.com/nil-studio/oasis7/blob/ef28aa8461e45fe277ca2ec28b485a1c9a0ac0ad/crates/oasis7/src/runtime/world/agent_intent.rs#L222-L261)、[agent_intent_terminal.rs#L289-L381](https://github.com/nil-studio/oasis7/blob/ef28aa8461e45fe277ca2ec28b485a1c9a0ac0ad/crates/oasis7/src/runtime/world/agent_intent_terminal.rs#L289-L381)；测试定义：[agent_intent_v2.rs#L615-L711](https://github.com/nil-studio/oasis7/blob/ef28aa8461e45fe277ca2ec28b485a1c9a0ac0ad/crates/oasis7/src/runtime/tests/agent_intent_v2.rs#L615-L711)；并随 [#9838][r8]（[#9885](https://github.com/nil-studio/oasis7/pull/9885) `e6d053c5`、[#9920](https://github.com/nil-studio/oasis7/pull/9920) `8a5cbac1`、[#10094][r6] `6c44d05c`）落地工业 `StandingPolicyV1` 激活状态与具体提交边界原子护栏分离；并随 [#10878](https://github.com/nil-studio/oasis7/issues/10878)（[PR #10917](https://github.com/nil-studio/oasis7/pull/10917) `1585ab938b80`、[PR #10947](https://github.com/nil-studio/oasis7/pull/10947) `d4c632b12e14`）在 [`standing_policy.rs`](../../../crates/oasis7_agent_api/src/standing_policy.rs)、[`fleet_relay_arbitration.rs`](../../../crates/oasis7_world_state_control/src/fleet_relay_arbitration.rs) 与 [`standing_policy_runtime.rs`](../../../crates/oasis7_runtime/src/world/standing_policy_runtime.rs) 落地 `StandingPolicyRelayEdgeV1` 最小批次阈值 `BelowRelayThreshold` 有界待命（不伪装为已调运结算）及 `evaluate_fleet_relay_priority` 共享电力让行判定。
- 核对日期与基线：`2026-12-25`；基线 `nil-studio/oasis7@7a5378a112d6687404f6b846c33ecee39fe4ddd3`（增量登记 `#10917`/`#10947` 车队接力最小批次待命与电力让行边界；保留 2026-11-05 设计 `B-25b3` / 2026-10-15 实现 `B-ef28` [同本节共同基线](#ia-shared-review-baselines)，静态审读环境，未执行验收）。
- 剩余范围：已核对 canonical intent accepted、exact retry 与 matching committed receipt completion；所有意图类型、领域结算、真实 provider 和各正式入口接线与实证仍待补齐。
- 适用条件：玩家通过 Agent 提交目标、行动、step、社交、治理或冲突意图。
- 要求：产品必须让玩家分别看到意图被接受/拒绝、当前推进或阻塞、权威世界后果和下一步；接受或排队不得被表达为行动已发生或结果已结算。
- 理由与上位承诺：让玩家知道行动是否仍有机会改变世界，避免把等待、空结果或界面计数误认成推进（承接间接控制下的玩家能动性与续接）。
- 验收：[AC-WR-IA-001](#ac-wr-ia-001)。

<a id="req-wr-ia-002"></a>
### REQ-WR-IA-002：阻塞、离开与回流必须保留下一次决策

Trace ID: O7-REQ-ebb0248c-1dca-4d58-a283-8d198fb6cf63

- 系统设计状态：已覆盖
- 实现状态：部分实现
- 系统设计依据：[等待与 fallback](../../world-runtime/runtime/indirect-control-agency-execution-and-continuation.design.md#des-wr-ia-003)、[离开与回流](../../world-runtime/runtime/indirect-control-agency-execution-and-continuation.design.md#des-wr-ia-006)及[领域因果接收][r7]共同规定原等待 trigger 失效后重分类、纠正生效顺序、原结果查询、当前权限及可执行下一决策（无安全路、旧版本缺关联或原件未知均保留准确边界，不由重连恢复旧执行权）。
- 系统设计验证方法：[领域组合方法][r4] IA-C05/06 联用 IA-C01–04 原领域切点逐项核对等待失效、原件未知、当前失权、跨入口回流与旧责任保留。
- 实现与验证依据：已交付 pending feedback 的不安全等待说明、enabled action 过滤、修复/改道比较及无可用路径时返回 goal selection 的投影：[gameplay_snapshot_fallback.rs#L6-L31](https://github.com/nil-studio/oasis7/blob/ef28aa8461e45fe277ca2ec28b485a1c9a0ac0ad/crates/oasis7/src/viewer/runtime_live/gameplay_snapshot_fallback.rs#L6-L31)、[#L42-L76](https://github.com/nil-studio/oasis7/blob/ef28aa8461e45fe277ca2ec28b485a1c9a0ac0ad/crates/oasis7/src/viewer/runtime_live/gameplay_snapshot_fallback.rs#L42-L76)、[#L123-L182](https://github.com/nil-studio/oasis7/blob/ef28aa8461e45fe277ca2ec28b485a1c9a0ac0ad/crates/oasis7/src/viewer/runtime_live/gameplay_snapshot_fallback.rs#L123-L182)；测试定义：[#L188-L224](https://github.com/nil-studio/oasis7/blob/ef28aa8461e45fe277ca2ec28b485a1c9a0ac0ad/crates/oasis7/src/viewer/runtime_live/gameplay_snapshot_fallback.rs#L188-L224)；并随 [#9838][r8]（[#10043](https://github.com/nil-studio/oasis7/pull/10043) `8e07d083`、[#10094][r6] `6c44d05c`）在共享投影层、Viewer `StandingPolicyDilemmaSurface` 与 `oasis7_pure_api_client` `player_summary` 落地回访 `DilemmaInboxView`（含 `SnapshotFallbackWithGap` 缺口标注与 `PriorOutcomeUnknown` 唯一原请求对账）；并随 [#10878](https://github.com/nil-studio/oasis7/issues/10878)（[PR #10917](https://github.com/nil-studio/oasis7/pull/10917) `1585ab938b80`、[PR #10947](https://github.com/nil-studio/oasis7/pull/10947) `d4c632b12e14`）在 [`fleet_coordination.rs`](../../../crates/oasis7_world_gameplay_projection/src/fleet_coordination.rs)、[`flywheel_snapshot_projection.rs`](../../../crates/oasis7_runtime_host/src/viewer/runtime_live/flywheel_snapshot_projection.rs) 与 [`standing_policy_dilemma_surface.jsx`](../../../crates/oasis7_viewer/software_safe_src/standing_policy_dilemma_surface.jsx) 接入跨车队 `apply_fleet_dilemma_priority`（确保 `PriorOutcomeUnknown` 与 `>= 7` 纪元闲置回收预警优先占据 `<= 2` 活跃卡片槽位）及折叠车队待裁决摘要栏（单测见 [`standing_policy_dilemma_surface.test.jsx`](../../../crates/oasis7_viewer/software_safe_src/standing_policy_dilemma_surface.test.jsx)）。
- 核对日期与基线：`2026-12-25`；基线 `nil-studio/oasis7@7a5378a112d6687404f6b846c33ecee39fe4ddd3`（增量登记 `#10917`/`#10947` 多机体 Dilemma 优先级排序与折叠待裁决摘要；保留 2026-11-05 设计 `B-25b3` / 2026-10-15 实现 `B-ef28` [同本节共同基线](#ia-shared-review-baselines)，静态审读环境，未执行验收）。
- 剩余范围：跨版本恢复、真实可执行领域动作、全部重连入口与当前权限变化仍未闭合。
- 适用条件：路线不可行、被改道、玩家暂时离开或重新连接。
- 要求：产品必须保留当前目标、主要阻塞、最近后果和可执行下一步，并允许玩家等待、修复、改道、重新聚焦或安全结束意图；无安全路径时必须返回新的决策面。
- 理由与上位承诺：持续世界可自主运行，但不能把玩家降格为无法解释的旁观者（承接玩家续接、恢复与可干预性）。
- 验收：[AC-WR-IA-002](#ac-wr-ia-002)。

<a id="req-wr-ia-003"></a>
### REQ-WR-IA-003：关键间接决策必须保留可读因果与纠正结果

Trace ID: O7-REQ-b38abaf7-824d-47b7-a954-bcdb57897376

- 系统设计状态：已覆盖
- 实现状态：部分实现
- 系统设计依据：[原七类因果合同](../../world-runtime/runtime/indirect-control-agency-execution-and-continuation.design.md#des-wr-ia-007)及[领域因果接收][r7]将记忆驱动工业、交流与 Agent 代表完整合同族、普通及保护治理、区域冲突/防御/恢复接回同一已验证意图—原领域结果关联，[即时交换读面](../../world-runtime/runtime/agent-mediated-contract-formation.design.md#contract-formation-read)继续有效（理由/证据、stakes/预期、真实替代、纠正切点和实际结果明确各自来源，不新增业务 receipt 或索取私有推理）。
- 系统设计验证方法：[领域组合方法][r4] IA-C01–04 核四类决策七类信息与纠正结果，IA-C05/06 核身份、当前读者与两入口。
- 实现与验证依据：已交付局部因果 receipt 生产与 owner 读面（cognition 提交调用 `finish_agent_causal_commit` 按同 action domain event refs 生成 actual consequence 并保留 reason/evidence/stakes/alternative/correction refs，snapshot 按当前 intent 关联 receipt 与私有 memory correction，接受纠正与实际效果分层；显式 supported 动作限 `Move/Factory/Transfer/Recipe`，不外推全部社交/治理/冲突链）：[gameplay_snapshot.rs#L46-L123](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/viewer/runtime_live/gameplay_snapshot.rs#L46-L123)、[#L166-L205](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/viewer/runtime_live/gameplay_snapshot.rs#L166-L205)、[cognition_persistence.rs#L1037-L1046](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/cognition_persistence.rs#L1037-L1046)、[agent_delegation.rs#L664-L801](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/runtime/world/agent_delegation.rs#L664-L801)、[player_agency_projection.rs#L101-L194](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/viewer/runtime_live/player_agency_projection.rs#L101-L194)、[control_blocking.rs#L373-L413](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/viewer/runtime_live/control_blocking.rs#L373-L413)、[llm_sidecar_memory_correction.rs#L29-L48](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/viewer/runtime_live/llm_sidecar_memory_correction.rs#L29-L48)；测试定义：[agent_memory_correction_control.rs#L898-L965](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/viewer/runtime_live/tests/agent_memory_correction_control.rs#L898-L965)；并随 [#10878](https://github.com/nil-studio/oasis7/issues/10878)（[PR #10917](https://github.com/nil-studio/oasis7/pull/10917) `1585ab938b80`、[PR #10947](https://github.com/nil-studio/oasis7/pull/10947) `d4c632b12e14`）在 [`fleet_coordination.rs`](../../../crates/oasis7_world_gameplay_projection/src/fleet_coordination.rs)、[`flywheel_fleet_projection.rs`](../../../crates/oasis7_runtime_host/src/viewer/runtime_live/flywheel_fleet_projection.rs) 与 [`pixel_world_tactical_units.js`](../../../crates/oasis7_viewer/software_safe_src/pixel_world_tactical_units.js) 基于已提交领域事件血缘组装 `RelayChainCreditV1` 跨机体接力因果归因并投影真实槽位职能标签（单测见 [`fleet_coordination_tests.rs`](../../../crates/oasis7_world_gameplay_projection/src/fleet_coordination_tests.rs)）。
- 核对日期与基线：`2026-12-25`；基线 `nil-studio/oasis7@7a5378a112d6687404f6b846c33ecee39fe4ddd3`（增量登记 `#10917`/`#10947` 跨机体接力事件血缘归因 `RelayChainCreditV1`；保留 2026-11-05 设计 `B-25b3` / 2026-10-17 实现 `B-3c0a` [同本节共同基线](#ia-shared-review-baselines)，静态审读环境，未执行验收）。
- 剩余范围：社交/治理/冲突动作尚未进入所读 producer 显式 supported 集，须核清各类 reason/evidence/stakes/alternative 真实输入、纠正最早生效点与权威结果，并补齐真实 provider、正式玩家可理解性与跨入口组合验收。
- 适用条件：记忆驱动、社交、治理或冲突等会改变玩家取舍的 Agent 决策。
- 要求：产品必须让玩家沿同一因果链理解被接受的意图、Agent 理由/证据、stakes、预期后果、替代方向、打断/纠正点及纠正后的结果；提案接受不得被表达为权威规则已应用。
- 理由与上位承诺：高层控制仍应让玩家能修正方向并理解代价，而非只看到自动化结果（承接可理解、可干预、可恢复的玩家能动性）。
- 验收：[AC-WR-IA-003](#ac-wr-ia-003)。

<a id="ac-wr-ia-001"></a>
### AC-WR-IA-001：接受、推进、后果和下一步保持可区分

Trace refs: O7-REQ-e3193bfb-799b-4a55-bb9d-c7fa59e90185；声明：[REQ-WR-IA-001](#req-wr-ia-001)。

- 给定：一个玩家提交的目标或 step 意图。
- 当：请求被接受、排队、处理、产生空结果或被阻塞。
- 则：正式入口分别表达接受/拒绝、推进/阻塞、可读后果和下一步；等待、空结果、自动调度、界面计数或重新加载不被包装为世界已推进。

<a id="ac-wr-ia-002"></a>
### AC-WR-IA-002：阻塞和回流保留有效恢复动作

Trace refs: O7-REQ-ebb0248c-1dca-4d58-a283-8d198fb6cf63；声明：[REQ-WR-IA-002](#req-wr-ia-002)。

- 给定：玩家离开后路线失效、被替换、改道或当前目标受到阻塞。
- 当：玩家返回、重连或主动查看当前意图。
- 则：玩家能看到当前目标、主要阻塞、最近后果和可执行下一步，并能等待、修复、改道、重新聚焦或安全结束；没有安全路径时返回新的决策面。

<a id="ac-wr-ia-003"></a>
### AC-WR-IA-003：因果解释和纠正结果可追溯

Trace refs: O7-REQ-b38abaf7-824d-47b7-a954-bcdb57897376；声明：[REQ-WR-IA-003](#req-wr-ia-003)。

- 给定：一次记忆驱动、社交、治理或冲突决策及其替代方向。
- 当：玩家查看 Agent 理由、提交纠正或打断，并等待权威结果。
- 则：同一 causal-decision receipt 能说明意图、理由/证据、stakes、预期后果、替代、最早生效点和纠正结果，并明确请求/提案接受与权威应用的边界。

### 4.3 未决问题与证据边界

- 尚未决定：哪些间接控制路径进入当前可验证产品入口，以及各入口何时具备同候选的 Agent、runtime、Viewer 和 QA 证据；影响 IA-1 至 IA-7 的当前 verdict，决策负责角色为 `producer_system_designer` 联合 gameplay、Agent、runtime、Viewer 与 QA，触发条件是进入实现或公开 claim 审查前，解决前临时不承诺所有间接控制路径均已支持。
- 本分册证据只能证明指定意图类型、入口、版本/窗口和环境中的因果与续接行为；单次 Agent 行动、持续 world tick、文档建档或局部 green 不能证明玩家理解、完整 API parity 或发行 readiness。

## 5. Non-Goals

- 不把 oasis7 改成第一人称逐帧操控、逐块建造或以增加动作数量代替能动性。
- 不冻结 UI 布局、API 字段、状态枚举、tick、数值、runtime/Agent 实现、测试矩阵或任务状态。
- 不把本分册或 `PRD-GAME-014` 建档包装成留存、active-LLM readiness、QA gate 或公开发行已经通过。
- 不承诺复杂预测、完整分支模拟或完整记忆编辑系统。

## 全量语义追踪

> **表注：** 下表各行除 [`PRD-GAME-014`][r9] 外，均共同联合 [`doc/world-runtime/prd.md`][r2]、[`doc/world-simulator/prd.md`][r3] 与 [`doc/testing/prd.md`][r5] 取证；`验证证据` 均核对本专题对应要求、验收与专业 authority 的可导航追踪证据。

| REQ / AC | 专业 owner | 专业权威 | 验证证据 | 测试层级 |
| --- | --- | --- | --- | --- |
| [REQ-WR-IA-001](#req-wr-ia-001) / [AC-WR-IA-001](#ac-wr-ia-001) | `producer_system_designer` | [`PRD-GAME-014`][r9] | 同表首追踪要求 | `test_tier_required` |
| [REQ-WR-IA-002](#req-wr-ia-002) / [AC-WR-IA-002](#ac-wr-ia-002) | `producer_system_designer` | [`PRD-GAME-014`][r9] | 同表首追踪要求 | `test_tier_required` |
| [REQ-WR-IA-003](#req-wr-ia-003) / [AC-WR-IA-003](#ac-wr-ia-003) | `producer_system_designer` | [`PRD-GAME-014`][r9] | 同表首追踪要求 | `test_tier_required` |

[r1]: ../../game/gameplay/gameplay-indirect-control-agency-contract.prd.md
[r2]: ../../world-runtime/prd.md
[r3]: ../../world-simulator/prd.md
[r4]: ../../testing/manual/agent-runtime-self-playtest.manual.md#agency-domain-composition-validation
[r5]: ../../testing/prd.md
[r6]: https://github.com/nil-studio/oasis7/pull/10094

[r7]: ../../world-runtime/runtime/indirect-control-agency-execution-and-continuation.design.md#agency-domain-causal-reception
[r8]: https://github.com/nil-studio/oasis7/issues/9838
[r9]: ../../game/gameplay/gameplay-indirect-control-agency-contract.prd.md#1-executive-summary
