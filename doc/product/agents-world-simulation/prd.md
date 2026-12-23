# 智能体、世界模拟与交互 PRD

## 文档身份

- 产品模块：智能体、世界模拟与交互
- 产品模块 slug：`agents-world-simulation`
- 产品层唯一 PRD：`doc/product/agents-world-simulation/prd.md`
- 产品模块总入口：`doc/product/README.md`
- Product PRD-ID：`PRD-PRODUCT-003`
- 生命周期：`active`
- Owner role：`producer_system_designer`
- Last reviewed：`2026-12-20`
- 后继文档：`无`
- 下层专业域：[`doc/world-simulator/prd.md`](../../world-simulator/prd.md)

本文只承载场景、Agent/provider 决策、权威世界状态与可交互表达的产品组合。Viewer、Launcher、provider 与模拟合同由 `world-simulator` 专业域拥有。

### 活跃产品专题

- [外部 Agent Runtime 接入与持续游玩](external-agent-runtime-play.prd.md)：明确用户带 OpenClaw、Codex 等 Runtime 接入的产品目标、职责边界、首期完整游戏流程与分别验收；[配对产品设计](external-agent-runtime-play.design.md)承接接入、委托、运行和恢复体验。
- [玩家与外部 Runtime 的持续协作](player-runtime-collaboration.prd.md)：细化 Web/桌面玩家与 OpenClaw/Codex 的任务绑定、目标版本确认、进度汇报、双向问答、授权申请及离线恢复；[配对产品设计](player-runtime-collaboration.design.md)承接协作交互。
- [Agent/provider 体验连续性](provider-agent-experience-continuity.prd.md)：只收敛玩家体验承诺；provider 组合的场景范围、评估方法与结论仍由专业域权威文档维护。
- [网页自带模型连接](self-supplied-model-connection.prd.md)：承接玩家使用自己的 DeepSeek/OpenRouter 推理 Key 连接第一方执行方的目标体验；[配对产品设计](self-supplied-model-connection.design.md)区分凭证接收、检查、开始与停止，不声明当前已支持。
- [玩家可读的世界舞台](player-readable-world-stage.prd.md)：约束正式世界表面的首读层级、空间关系来源、可归因玩家因果与按需诊断边界。
- [玩家可读表面的连续性](player-readable-surface-continuity.prd.md)：约束 viewport、信息密度、语言与连接状态变化时，主要决策面仍可读、可操作且可恢复。
- [Agent 对话与 Prompt 控制](agent-conversation-and-prompt-control.prd.md)：区分一次对话、预设/草稿与持续 Prompt/目标调整，并配对承载跨 surface 产品交互设计。
- [Agent 自治、委托与责任连续性](agent-authority-ownership-and-accountability.prd.md)：承载自治模式、预授权、转让后的有效委托与身份连续性、异议/override 与因果责任边界；团队资产扩张与经济义务由玩法模块主责。
- [Provider、学习认证与情报连续性](provider-learning-intelligence-and-cadence.prd.md)：可选择的认证 provider、固定权威节奏、可审计训练/重训与有期限情报的长期产品边界。

## 1. 产品承诺

玩家进入的是场景、Agent 意图、世界事件和交互反馈相互对应的持久模拟，而不是一次性聊天或本地假世界。

Agent 的意图在进入世界后必须经过统一权威裁决；并发冲突、重复提交或跨入口重试不得产生重复世界效果，并必须留下玩家可理解、可回放的接受、拒绝、改道或替代原因。

## 2. 范围与玩家边界

覆盖可重现场景、Agent/LLM provider 权威、世界事件流、进入世界后的主 Web 界面、交互连续性和反馈。玩家可以观察、发起被允许的意图并看到权威结果；不能把 mock、本地演示或未授权 provider 输出当作世界状态。下载、启动、模式选择、真实后端核验、升级与重新进入由 [`玩家接入与发行`](../player-entry-distribution/prd.md) 主责，本模块只消费这些入口提供的世界上下文并保证进入后的语义连续。

Agent 可以基于世界观测、工业物流、市场、风险与治理约束形成计划，但这些输入可能延迟、过期或不完整；当其影响当前决策时，产品必须区分当前事实与陈旧/不确定情报，并允许刷新、纠正或重排，不能把缓存信息伪装成实时真值。

模型、provider 或配置只影响 Agent 如何提出决策，不改变世界规则与执行权威；推理配置缺失、无效或不可用时，必须产生可诊断的阻塞或失败，不得伪造成功或用静默替代策略改写世界状态。

### 2.1 玩家与可控制 Agent 的承诺边界

玩家对 Agent 的直接策略控制来自当前账号已绑定或按权威规则认领的 Agent；共享世界中可见的其他 Agent、未绑定 Agent 或默认选中对象不因此成为“我的 Agent”。

正常注册/首次角色绑定与经济 ClaimAgent 分开：注册/绑定不额外收取经济 claim 费用，也不表示免费获得额外资产或维护豁免。进入经济认领前，玩家必须能理解一次性承诺、持续维护、可维持时间和主要失去控制风险，并在认领、比较候选、等待或先补足资源之间作出可读选择。面向首个认领的受限启动帮助只能降低进入摩擦，不得被表达为免费控制、通用补贴或可转让资产。

若持续承诺无法维持或所有权不再成立，体验必须如实说明状态、恢复/释放或重新规划的下一步，而不是静默保留、静默清退或把别人的 Agent 当作玩家可操作对象。详细的认领报价、维护、回收与反滥用专业合同见 [`PRD-GAME-011`](../../game/gameplay/gameplay-agent-claim-economy-contract.prd.md)，产品层不复制其字段、数值或状态机。

### 2.2 跨域闭环

`世界观测与工业/市场/物流/风险约束 -> Agent 形成意图与理由 -> runtime 统一校验、冲突裁决和提交 -> 世界事件/资源/治理状态更新 -> Viewer 或 pure API 回写 accepted intent、执行状态、主因果、成本/进展、阻塞与下一步 -> 玩家纠正、打断或重排`

Agent 不得绕过世界规则与基础设施约束；当工业、市场或治理数据实质影响当前 Agent 意图或玩家可见结果时，必须进入可追踪的因果反馈。

<a id="external-runtime-play"></a>
### 2.3 外部 Agent Runtime 的产品目标

玩家可以把已有的 OpenClaw、Codex 等 Agent Runtime 接入 oasis7，在高层目标、有效委托和已说明的预算范围内，驱动合法绑定的游戏 Agent 持续、自主地推进游戏任务。接入需要形成观察、合法能力、行动、权威反馈和下一轮决策的完整经历，允许玩家调整持续目标并在断连/重启后核对原结果继续。

外部 Agent 作为合法参与主体像人类玩家一样零额外人工干预自行入场游玩，与作为执行方接受人类玩家授权代控可以并存；统一按当前身份、资源归属和权限关系判定，不引入互斥 mode。自主入场的[唯一要求与验收](external-agent-runtime-play.prd.md#req-ext-018)包括从可信公开入口自主完成注册/登录、世界准入、取得自身角色、自行设定与更新目标、持续行动及原身份恢复（开放注册世界内遵循与人类玩家同等的服务端自动化准入、配额与反滥用规则，不附加额外人工审批或本地手工计划前置；仅人类玩家委托自有角色或触及需外部主体授权的受限资源时保留对应主人确认），不把 prepared-world 执行证据当成冷入场交付。

本节与 SC-14 的首期范围、用户流程、**官方 Skill 引导 + 可直接调用的标准 Game API** 及叶子验收由[外部 Runtime 产品分册](external-agent-runtime-play.prd.md#external-runtime-canonical-interface)拥有。外部 Runtime 主动读取观察、发现能力、提交并追读权威结果；原 Provider callback/Bridge 仅是可替换的既有实现，不能代签完整产品能力。OpenClaw 与 Codex 是分别取证的首批目标；产品目标不表示当前已经支持或默认启用。`viewer` / `pure_api` 仍是玩家访问模式，`headless_agent` / `player_parity` 是执行 lane；关闭观战界面后的持续执行以 Runtime、连接、预算和独立委托仍有效为条件。认领/维护、工业成果、自治与授权、公开状态继续消费各自主责条款。

玩家与外部 Runtime 通过持久化的游戏任务、目标、消息和有效委托协作，而非由网页直接控制某个聊天进程。目标保存、执行方读取、采纳声明、实际用于新决策和世界结果分别表达；普通聊天不自动改目标或授权。具体协作功能与验收见[持续协作分册](player-runtime-collaboration.prd.md#player-runtime-collaboration)，其[局部功能清单](player-runtime-collaboration.prd.md#collaboration-feature-catalog)细化外部 Runtime 主清单已有承诺，不重编主功能编号。

## 3. 权威与冲突处理

| 产品层拥有 | 专业域权威 |
| --- | --- |
| 场景、Agent/provider、世界状态到交互模拟的端到端承诺 | `doc/world-simulator/prd.md` 拥有 Viewer、Launcher、Agent/provider、场景和验证合同；`doc/game/prd.md` 拥有间接控制与玩家能动性；`doc/world-runtime/prd.md` 拥有权威执行和冲突语义 |

产品 PRD 不代替具体模式、API、UI 的专业合同、默认 provider 配置或实际支持判定；冲突时由对应 `agent_engineer`、`viewer_engineer` 或 runtime owner 与产品 owner 共同裁决。

相邻产品组合依赖：工业、市场、物流和治理的产品语义由 [`世界规则与玩法系统`](../world-rules-core-gameplay/prd.md) 拥有；[`权威世界基础设施`](../world-infrastructure/prd.md) 提供最终性、确定性执行与状态连续性保证；本模块消费两者形成可解释的 Agent 决策与反馈闭环，但不能以相邻产品 PRD 代替 `game` / `runtime` / `world-simulator` 的专业规则与验证证据。

Agent 团队资产扩张、容量与转让后的经济义务由玩法模块的[Agent 所有权与持续经营](../world-rules-core-gameplay/agent-ownership-and-stewardship.prd.md)主责；本模块只消费其结果，并独立定义有效委托与责任连续性。



## 既有统一生成合同的有限产品接收

本节为 [unified 原需求](../../world-simulator/scenario/unified-world-seed-fragment-runtime.prd.md#3-requirements)中的既有消费者承诺登记精确身份；各卡范围由原句来源限定，本节保留原产品范围；正式接线现由[统一设计的四项选择](../../world-simulator/scenario/unified-world-seed-fragment-runtime.design.md#unified-decisions)承接，产品层不重复定义参数或权限。已采用的本地子范围继续沿原边界，设计覆盖、代码接线与实际验收分别判断。

> **本节状态卡共同基线与默认约定：** 四张状态卡均只接收所引原 `R*` 的玩家/Agent/入口结果（原专业约束、条件及排除项保持），对应验收仅取所链原 `AC*` 中与本卡对应的切片（不能用其他 AC 的局部通过代签）；`系统设计状态：已覆盖` 仅代表各卡原范围的设计覆盖（设计验证均沿用 [原 requirement 反向分配与正反例](../../world-simulator/scenario/unified-world-seed-fragment-runtime.design.md#unified-verification-plan)，本次未运行）。四卡核对日期与基线统一为 `2026-11-05` 设计对照 `cca8cda97cf121ebc1e25e96d6b0204a421323ea` / `2026-10-18` 静态源码复核 `d0b1a039c2056c2f13703093862582984c7c3601`（逐文件 Git blob 只读核对，未执行业务测试或现场验收，测试定义不等于通过）。

<a id="canonical-seed-consumer"></a>
### 功能状态卡：统一世界种子的跨入口引用

Trace ID: O7-REQ-f8497929-34dc-4193-a435-7dbe60bf0e4c

- 主责范围与成功标准：每个大世界有唯一 canonical world_seed；genesis/manifest/runtime snapshot 有可验证引用，local/public testnet、launcher、Viewer 与 provider 引用同一世界种子或派生证明。
- 原义接收来源：[原 R1](../../world-simulator/scenario/unified-world-seed-fragment-runtime.prd.md#r1-统一世界种子)。
- 对应验收：原 [AC1/AC5][aws-url-9]。
- 系统设计状态：已覆盖
- 系统设计依据：[固定输入与 checkpoint 绑定](../../world-simulator/scenario/unified-world-seed-fragment-runtime.design.md#unified-seed-binding)；覆盖canonical seed、完整生成上下文及原初始化授权的唯一来源。
- 实现状态：部分实现
- 实现与验证依据：2026-10-18固定源码只读复核：Simulator沿chunk_runtime.world_seed生成manifest；Runtime普通投影仍由world/chain/config hash派生独立seed并标记runtime_agent_chunk_v1。正式初始入口接外部snapshot/journal，校验world/chain/genesis身份，已绑定资源上下文会保留，不能把普通派生路径外推为所有正式工件。 定位：[Simulator账本投影](https://github.com/nil-studio/oasis7/blob/d0b1a039c2056c2f13703093862582984c7c3601/crates/oasis7_simulator/src/chain_resource.rs#L23-L128)；[Runtime资源派生](https://github.com/nil-studio/oasis7/blob/d0b1a039c2056c2f13703093862582984c7c3601/crates/oasis7_runtime_kernel/src/chain_resource.rs#L21-L103)；[外部初始工件](https://github.com/nil-studio/oasis7/blob/d0b1a039c2056c2f13703093862582984c7c3601/crates/oasis7_chain_runtime/src/bin/oasis7_chain_runtime/world_initialization.rs#L49-L82)；[正式初始检查点边界][aws-url-3]；[外部资源上下文保留](https://github.com/nil-studio/oasis7/blob/d0b1a039c2056c2f13703093862582984c7c3601/crates/oasis7_runtime/src/world/persistence.rs#L306-L324)。（2026-12-20 拆包后当前代码落点：[`oasis7_chain_runtime/world_initialization.rs`](https://github.com/nil-studio/oasis7/blob/453132a1fe460a76aab3ebf2133ba15e7c50b240/crates/oasis7_chain_runtime/src/host/world_initialization.rs), [`oasis7_chain_runtime/formal_initial.rs`][r1]）。
- 核对日期与基线：2026-12-20 主干 [`453132a1`][r2] 拆包后源码复核（保留原静态核对基线，未执行终态现场验收）。
- 剩余范围：R1 的正式 seed 来源与承载已由专业设计选定；尚缺实际正式初始工件的canonical seed权威来源与launcher、local/public testnet、Viewer、Provider各自引用的同候选对账；已见多种seed机制不是跨入口一致验收。

<a id="formal-generated-world-entry"></a>
### 功能状态卡：正式入口消费生成世界事实

Trace ID: O7-REQ-212aa59b-6d97-43a7-8fd7-35d441489281

- 主责范围与成功标准：runtime live 不自造独立资源世界；正式可玩入口不把 runtime 坐标锚点当正式资源地点；starter-safe chunk 提供 starter spawn、nearby resource pocket 与初始可见目标。
- 原义接收来源：[原 R3](../../world-simulator/scenario/unified-world-seed-fragment-runtime.prd.md#r3-runtime-live-消费世界生成事实)。
- 对应验收：原 [AC2][aws-url-9]。
- 系统设计状态：已覆盖
- 系统设计依据：[中心 starter、真实地点与失败边界](../../world-simulator/scenario/unified-world-seed-fragment-runtime.design.md#51-world-bootstrap)；覆盖固定几何中心、已提交资源、逻辑 frag 地点与空世界阻塞。
- 实现状态：部分实现
- 实现与验证依据：2026-10-18固定源码只读复核：入口明确区分WorldService、generated sidecar、scenario和本地默认；sidecar真实加载Simulator地点，普通默认仍使用seed-model坐标加固定物料bootstrap。WorldService优先返回空的本地镜像等待权威读取，不经sidecar生成；正式激活只接外部身份绑定工件。sidecar测试定义只覆盖其局部映射。 定位：[入口分流](https://github.com/nil-studio/oasis7/blob/d0b1a039c2056c2f13703093862582984c7c3601/crates/oasis7/src/viewer/runtime_live/support.rs#L365-L406)；[sidecar加载][aws-url-4]；[本地默认初始化](https://github.com/nil-studio/oasis7/blob/d0b1a039c2056c2f13703093862582984c7c3601/crates/oasis7/src/viewer/runtime_live/support.rs#L575-L654)；[正式初始检查点边界][aws-url-3]；[sidecar测试定义](https://github.com/nil-studio/oasis7/blob/d0b1a039c2056c2f13703093862582984c7c3601/crates/oasis7/src/viewer/runtime_live/tests/snapshot_generated_world.rs#L14-L80)。（2026-12-20 拆包后当前代码落点：[`oasis7_legacy_viewer_host/support.rs`](https://github.com/nil-studio/oasis7/blob/453132a1fe460a76aab3ebf2133ba15e7c50b240/crates/oasis7_legacy_viewer_host/src/viewer/runtime_live/support.rs), [`oasis7_legacy_viewer_host/snapshot_generated_world.rs`](https://github.com/nil-studio/oasis7/blob/453132a1fe460a76aab3ebf2133ba15e7c50b240/crates/oasis7_legacy_viewer_host/src/viewer/runtime_live/tests/snapshot_generated_world.rs), [`oasis7_chain_runtime/formal_initial.rs`][r1]）。
- 核对日期与基线：2026-12-20 主干 [`453132a1`][r2] 拆包后源码复核（保留原静态核对基线，未执行终态现场验收）。
- 剩余范围：R3 的中心 starter 与失败边界已由专业设计选定；待核正式工件生成者与启用配置、starter-safe地点/附近资源/初始目标及compat锚点标识；本地bootstrap与sidecar有实际接线，但不能代签正式可玩入口。

<a id="first-claim-generated-context"></a>
### 功能状态卡：首次认领的生成来源与失败边界

Trace ID: O7-REQ-7853375e-94b6-4c6c-8d6b-c486a4277dd4

- 主责范围与成功标准：claim_first_agent 绑定统一大世界 starter-safe spawn；OC/LLM 可为 onboarding grant，世界物料与可采资源来自 starter chunk；生成失败显示明确阻塞错误，不展示空快照或假地点。
- 原义接收来源：[原 R4](../../world-simulator/scenario/unified-world-seed-fragment-runtime.prd.md#r4-新用户入口)。
- 对应验收：原 [AC2/AC3][aws-url-9]。
- 系统设计状态：已覆盖
- 系统设计依据：[原注册/绑定与独立 grant](../../world-simulator/scenario/unified-world-seed-fragment-runtime.design.md#unified-claim-flow)；覆盖正式来源、当前前置重验、原操作恢复与分别成立的注册/领取结果。
- 实现状态：部分实现
- 实现与验证依据：2026-10-18固定源码只读复核：本地/legacy新注册映射从固定本地seed-model取spawn，失败返回starter_spawn_location_missing；已存在未绑定starter可直接绑定而跳过生成。WorldService在该映射之前独立提交并返回，因此此错误不证明正式service的生成失败边界，亦不证明正式world_seed/commit/物料来源绑定。 定位：[本地首次注册映射](https://github.com/nil-studio/oasis7/blob/d0b1a039c2056c2f13703093862582984c7c3601/crates/oasis7/src/viewer/gameplay_actions.rs#L84-L95)；[固定本地seed模型](https://github.com/nil-studio/oasis7/blob/d0b1a039c2056c2f13703093862582984c7c3601/crates/oasis7/src/viewer/gameplay_actions.rs#L278-L327)；[WorldService先行分支](https://github.com/nil-studio/oasis7/blob/d0b1a039c2056c2f13703093862582984c7c3601/crates/oasis7/src/viewer/runtime_live/player_gameplay.rs#L479-L518)；[既有Agent绑定与legacy提交](https://github.com/nil-studio/oasis7/blob/d0b1a039c2056c2f13703093862582984c7c3601/crates/oasis7/src/viewer/runtime_live/player_gameplay.rs#L686-L765)。（2026-12-20 拆包后当前代码落点：[`oasis7_client_api/gameplay_actions.rs`](https://github.com/nil-studio/oasis7/blob/453132a1fe460a76aab3ebf2133ba15e7c50b240/crates/oasis7_client_api/src/gameplay_actions.rs), [`oasis7_legacy_viewer_host/player_gameplay.rs`](https://github.com/nil-studio/oasis7/blob/453132a1fe460a76aab3ebf2133ba15e7c50b240/crates/oasis7_legacy_viewer_host/src/viewer/runtime_live/player_gameplay.rs)）。
- 核对日期与基线：2026-12-20 主干 [`453132a1`][r2] 拆包后源码复核（保留原静态核对基线，未执行终态现场验收）。
- 剩余范围：只接收R4原生成上下文与失败反馈，不改变claim经济合同。需补正式WorldService执行包及其starter生成来源→注册/绑定→资源context的证据，并验证生成失败如何返回且在页面阻塞；现有本地错误传播不覆盖这条正式链，也不推断所有首次绑定都重新生成。

<a id="shared-snapshot-resource-observation"></a>
### 功能状态卡：Viewer与Provider的同快照资源观察

Trace ID: O7-REQ-fd8b7e31-afa8-4361-81f0-849c07099dfd

- 主责范围与成功标准：Viewer locations、fragment terrain、资源摘要与 provider observation 来自同一 snapshot，location/resource IDs 一致；可隐藏低层 frag 细节，不把派生锚点误标为正式资源地点。
- 原义接收来源：[原 R5](../../world-simulator/scenario/unified-world-seed-fragment-runtime.prd.md#r5-viewer-与-provider-观察一致)。
- 对应验收：原 [AC4][aws-url-9]。
- 系统设计状态：已覆盖
- 系统设计依据：[同切点、同身份与受权资源观察](../../world-simulator/scenario/unified-world-seed-fragment-runtime.design.md#unified-observation)；覆盖Viewer/Provider 的共同 provenance、资源身份、当前余额及缺证/失权处理。
- 实现状态：部分实现
- 实现与验证依据：2026-10-18固定源码只读复核：Viewer以runtime snapshot复制资源manifest/delta；Provider shadow从Runtime state或canonical service projection重建（#10296 29a4c2b53 已移除离线 shadow 重建，#10329 14b7c631a 已切至共享种子与 Runtime 事实读取），共用地点mapper，但shadow资源manifest/delta及chunk_runtime仍为Default；Provider resource_summary实际取Agent self_resources。共享地点ID机制不等于同一snapshot identity或附近fragment remaining摘要。 定位：[Viewer资源投影](https://github.com/nil-studio/oasis7/blob/d0b1a039c2056c2f13703093862582984c7c3601/crates/oasis7/src/viewer/runtime_live/control_blocking.rs#L445-L467)；[Provider shadow输入](https://github.com/nil-studio/oasis7/blob/d0b1a039c2056c2f13703093862582984c7c3601/crates/oasis7/src/viewer/runtime_live/llm_sidecar_runtime_support.rs#L9-L47)；[地点映射](https://github.com/nil-studio/oasis7/blob/d0b1a039c2056c2f13703093862582984c7c3601/crates/oasis7/src/viewer/runtime_live/mapping.rs#L40-L83)；[Provider自资源摘要](https://github.com/nil-studio/oasis7/blob/d0b1a039c2056c2f13703093862582984c7c3601/crates/oasis7/src/viewer/runtime_live/llm_sidecar_provider_observation.rs#L125-L138)。（2026-12-20 拆包后当前代码落点：[`oasis7_legacy_viewer_host/control_blocking.rs`](https://github.com/nil-studio/oasis7/blob/453132a1fe460a76aab3ebf2133ba15e7c50b240/crates/oasis7_legacy_viewer_host/src/viewer/runtime_live/control_blocking.rs), [`oasis7_legacy_viewer_host/llm_sidecar_runtime_support.rs`](https://github.com/nil-studio/oasis7/blob/453132a1fe460a76aab3ebf2133ba15e7c50b240/crates/oasis7_legacy_viewer_host/src/viewer/runtime_live/llm_sidecar_runtime_support.rs), [`oasis7_legacy_viewer_host/mapping.rs`](https://github.com/nil-studio/oasis7/blob/453132a1fe460a76aab3ebf2133ba15e7c50b240/crates/oasis7_legacy_viewer_host/src/viewer/runtime_live/mapping.rs), [`oasis7_legacy_viewer_host/llm_sidecar_provider_observation.rs`](https://github.com/nil-studio/oasis7/blob/453132a1fe460a76aab3ebf2133ba15e7c50b240/crates/oasis7_legacy_viewer_host/src/viewer/runtime_live/llm_sidecar_provider_observation.rs)）。
- 核对日期与基线：2026-12-20 主干 [`453132a1`][r2] 拆包后源码复核（保留原静态核对基线，未执行终态现场验收）。
- 剩余范围：只接收R5原观察一致性，不新增权限或DTO模型。待取得同一正式snapshot/record切点下Viewer locations/terrain/资源摘要与Provider真实输出、共同seed/version和location/resource IDs，以及派生锚点不会误标正式资源的证据；自资源摘要和共享mapper不代签组合。

## 4. 路线图

1. 可重现场景：初始状态、资源变化、关键事件与验收证据一致。
2. 权威 Agent 闭环：provider 和 Agent 意图不绕过世界校验。
3. 多入口等价：主 Web、Launcher 与 pure API 在权威状态与核心动作上一致。
4. 外部 Runtime 游玩：从契约验证推进到 OpenClaw、Codex 各自完成代表性首局，再按实际证据扩展持续玩法与 Runtime 范围；阶段范围见[产品分册](external-agent-runtime-play.prd.md#22-阶段目标)。

<a name="5-done：成功标准与验收"></a>

## 5. Done：成功标准与验收

SC-1～SC-14 的成功标准原文及独立组合状态见 §5.2；§5.1 保留对应六列验收责任与原测试层级。


### 5.1 验收追踪

| 成功标准 | 专业 owner | 专业域 PRD-ID | 权威文档 | 验证证据 | 测试层级 |
| --- | --- | --- | --- | --- | --- |
| SC-1 | runtime_engineer | PRD-WORLD_SIMULATOR-001/002/003 | `doc/world-simulator/prd.md` | 场景初始化、事件与回放证据 | test_tier_required |
| SC-2 | agent_engineer | PRD-WORLD_SIMULATOR-016-019 / PRD-WORLD_SIMULATOR-036 | `doc/world-simulator/prd.md`；`doc/world-simulator/llm/decision-provider-contract.prd.md`；[builtin 输入完整性][aws-url-11]与[参数说明一致性][r7] | live provider 和权威行为闭环；builtin 的[输入完整性验收](../../world-simulator/llm/decision-provider-contract.prd.md#ac-builtin-input-integrity)与[参数一致性验收](../../world-simulator/llm/decision-provider-contract.prd.md#ac-builtin-parameter-consistency)分别提供专业证据，不代签完整玩家体验或其它 provider 支持 | test_tier_required |
| SC-3 | viewer_engineer | PRD-WORLD_SIMULATOR-039/041/046 | `doc/world-simulator/prd.md` | 主 Web Viewer 真实世界交互证据 | test_tier_required |
| SC-4 | qa_engineer | PRD-WORLD_SIMULATOR-020-031 | `doc/world-simulator/prd.md` | 模式、转移与多入口 claim 回归 | test_tier_required |
| SC-5 | runtime_engineer / agent_engineer / gameplay_designer / viewer_engineer / qa_engineer | PRD-WORLD_SIMULATOR-001 / PRD-WORLD_RUNTIME-001 / PRD-GAME-008 / PRD-TESTING-003 | `doc/world-simulator/prd.md`; `doc/world-runtime/prd.md`; `doc/game/prd.md`; `doc/testing/prd.md` | 等价重排序、冲突、重复投递、重试与 replay 的 accepted/rejected 集合、单次效果，以及 Viewer/pure API 解释一致性证据，包含 S6 玩家 surface 核对 | test_tier_full |
| SC-6 | agent_engineer / viewer_engineer | PRD-WORLD_SIMULATOR-016 / PRD-WORLD_SIMULATOR-036 | `doc/world-simulator/prd.md`；`doc/world-simulator/llm/decision-provider-contract.prd.md`；[builtin 当前输入与不足处理][aws-url-11] | 观测新鲜度、不确定性与刷新/纠正/重排路径证据，包含正式玩家 surface 的 S6 交互闭环；builtin 必需输入与配置不足另按[专业验收](../../world-simulator/llm/decision-provider-contract.prd.md#ac-builtin-input-integrity)取证，局部 fixture 不代签 S6 | test_tier_required |
| SC-7 | agent_engineer / gameplay_designer / runtime_engineer / viewer_engineer | PRD-WORLD_SIMULATOR-001 / PRD-WORLD_SIMULATOR-016 / PRD-GAME-014 / PRD-WORLD_RUNTIME-001 | `doc/world-simulator/prd.md`; `doc/game/prd.md`; `doc/world-runtime/prd.md`; `doc/product/world-rules-core-gameplay/prd.md`; `doc/product/world-infrastructure/prd.md` | Agent 工业约束到权威后果与玩家反馈的端到端证据；工业、市场、物流和治理的产品语义由 `doc/product/world-rules-core-gameplay/prd.md` 提供，`doc/product/world-infrastructure/prd.md` 仅提供最终性、确定性执行与状态连续性保证 | test_tier_required |
| SC-8 | producer_system_designer / gameplay_designer / agent_engineer / viewer_engineer / qa_engineer | PRD-GAME-011 / PRD-WORLD_SIMULATOR-016 / PRD-WORLD_SIMULATOR-039 / PRD-TESTING-003 | `doc/game/gameplay/gameplay-agent-claim-economy-contract.prd.md`; `doc/world-simulator/prd.md`; `doc/testing/prd.md` | 账号绑定/认领可读性、首次承诺与持续维护选择、受限启动帮助边界，以及无法维持时的恢复/释放/重规划玩家 surface 证据；不复制数值、字段或状态机 | test_tier_required |
| SC-9 | producer_system_designer / agent_engineer / viewer_engineer / qa_engineer | PRD-WORLD_SIMULATOR-016 / PRD-WORLD_SIMULATOR-039 / PRD-TESTING-003 | `doc/product/agents-world-simulation/agent-conversation-and-prompt-control.prd.md`; `doc/world-simulator/prd.md`; `doc/testing/prd.md` | 对话、草稿、默认/override、accepted/applied/rejected/blocked 与窄屏可达性对账 | test_tier_required |
| SC-10 | producer_system_designer / viewer_engineer / qa_engineer | PRD-WORLD_SIMULATOR-001 / PRD-TESTING-003 | `doc/product/agents-world-simulation/player-readable-surface-continuity.prd.md`; `doc/world-simulator/prd.md`; `doc/testing/prd.md` | desktop、窄屏/低高度、双语 fallback 与断连恢复中的决策锚点、权威结果和下一步对账 | test_tier_required |
| SC-11 | producer_system_designer / agent_engineer / gameplay_designer / runtime_engineer / viewer_engineer / qa_engineer | PRD-GAME-011 / PRD-GAME-014 / PRD-WORLD_RUNTIME-001 / PRD-WORLD_SIMULATOR-001 / PRD-TESTING-003 | `doc/product/agents-world-simulation/agent-authority-ownership-and-accountability.prd.md`; `doc/world-runtime/runtime/indirect-control-agency-execution-and-continuation.design.md`; `doc/game/prd.md`; `doc/world-runtime/prd.md`; `doc/world-simulator/prd.md`; `doc/testing/prd.md` | 自治/授权、规模、转让、异议/override、责任 receipt 和正式 surface 可读性的组合证据；系统边界追踪见 DES-WR-IA-010..012 | test_tier_required |
| SC-12 | producer_system_designer / agent_engineer / runtime_engineer / viewer_engineer / qa_engineer | PRD-WORLD_SIMULATOR-016 / PRD-WORLD_RUNTIME-001 / PRD-TESTING-003 | `doc/product/agents-world-simulation/provider-learning-intelligence-and-cadence.prd.md`; `doc/world-simulator/prd.md`; `doc/world-runtime/prd.md`; `doc/testing/prd.md` | provider 准入/暂停、固定 cadence、训练/认证/重训历史、情报私有期/披露/公共 baseline 与 freshness 的组合证据 | test_tier_full |
| SC-13 | producer_system_designer / game_visual_interaction_designer / viewer_engineer / gameplay_designer / qa_engineer | PRD-GAME-014 / PRD-WORLD_SIMULATOR-001 / PRD-TESTING-003 | `doc/product/agents-world-simulation/player-readable-world-stage.prd.md`; `doc/game/prd.md`; `doc/world-simulator/prd.md`; `doc/testing/prd.md` | 世界舞台、Web/native 分别交互、区域/Fragment 下钻、定位选择、合法指导与回执、terrain 非直接动作与当前 claim 分离证据 | test_tier_required |
| SC-14 | producer_system_designer / agent_engineer / gameplay_designer / runtime_engineer / viewer_engineer / qa_engineer | PRD-WORLD_SIMULATOR-016 / PRD-WORLD_SIMULATOR-038 / PRD-GAME-014 / PRD-WORLD_RUNTIME-001 / PRD-TESTING-003 | `doc/product/agents-world-simulation/external-agent-runtime-play.prd.md`; `doc/product/agents-world-simulation/player-runtime-collaboration.prd.md`; `doc/world-simulator/llm/provider-agent-experience-parity.prd.md`; `doc/world-simulator/prd.md`; `doc/game/prd.md`; `doc/world-runtime/prd.md`; `doc/testing/prd.md` | 两真实 Runtime 分别用 Skill/Game API 完成首局、目标、反馈与恢复；Web 和桌面客户端分别完成世界交互、Agent 定位与合法指导；同一任务的目标接收/采纳、问答、授权和离线恢复分别有证据；旧 Bridge 非默认前置，支持范围绑定版本、玩法、入口与证据窗口 | test_tier_full |

### 5.2 根成功标准的组合状态与审读边界

根 SC 保持原汇总语义与 §5.1 六列验收层级；以下摘要不新增产品能力。已由专题拥有的义务复用其唯一 Trace，不为根汇总重复声明。SC-1 的固定场景重现由本根拥有，单独声明一次。叶级设计/实现状态分别见精确要求块；本节的“未核实”针对整个根组合，不覆盖或降级已确认的叶级切片。§5.1 的验证证据列是应取得的方法/证据目标，不是本轮已执行结果。

> **本节状态卡共同基线与默认约定：** `SC-1`～`SC-14` 各卡功能点范围均由本卡成功标准原文与 §5.1 对应行共同限定；凡标 `系统设计状态：未核实` 的卡片（`SC-2`～`SC-14`），其系统设计依据均同 §5.1 组合覆盖约定（叶项已确认条款仅证明子范围，尚不能判定整个根组合覆盖）。未单独标注`核对日期与基线`的卡片默认适用 `2026-10-17` `3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9` 静态审读基线（`0ec10379419b0aaedb9d16157b81c92f4e6e3495` 仅作 delta 参考）；标注 `97ceafff`（`2026-10-18`，`97ceafff06d0a76b79eef8e34fc4c49f470ceb05`）或 `8a9d6b78`（`2026-10-17`，`8a9d6b78c6fc94f1676cb29537c7af97665c3d0d`，不含未合并 `#4865`）的卡片按各自完整 tree Git blob 静态核验。全节均为只读静态审读环境，未运行模型、Runtime、浏览器或业务验收，测试源码与历史 CI/QA 报告不代签当前候选 PASS。

<a id="sc-agent-001"></a>
#### 功能状态卡：SC-1 组合

- SC-1：关键场景可从固定初始状态重现到相同权威事件和交互结果。

Trace ID: O7-REQ-3cf9f857-8083-4527-9648-95e9425a8448

- 功能点：SC-1。
- 系统设计状态：部分覆盖
- 系统设计依据：[场景加载约束](../../world-simulator/scenario/scenario-files.design.md#scenario-loading-design)及[生成来源与固定输入重建](../../world-simulator/scenario/scenario-files.design.md#generated-world-provenance-design)承接初始化与来源重建切片；五列承接及六列验证反链本SC。
- 初始化切片补充：[分块生成既有义务与验证](../../world-simulator/scenario/chunked-fragment-generation.design.md#chunk-generation-existing-obligations)接收同一有效 seed/config/chunk trigger order 的初始化确定性；只补反链，不改变本卡组合状态或全部权威事件及交互重现的剩余范围。该专题的[回放规范冲突](../../world-simulator/scenario/chunked-fragment-generation.design.md#chunk-replay-conflict-register)仍待裁决，不由本反链消解。
- 实现状态：部分实现
- 实现与验证依据：已追到真实场景生成与保存/加载链：[生成CLI真实调用](https://github.com/nil-studio/oasis7/blob/d0b1a039c2056c2f13703093862582984c7c3601/crates/oasis7_ops_tools/src/bin/oasis7_generate_world_artifact.rs#L51-L92)由scenario读取初始化seed/config，调用initialize_kernel并save_to_dir，记录来源摘要；[generated sidecar实际加载][aws-url-4]读取保存世界的snapshot.config/model/chunk_runtime；但[Runtime重建边界](https://github.com/nil-studio/oasis7/blob/d0b1a039c2056c2f13703093862582984c7c3601/crates/oasis7/src/viewer/runtime_live/support.rs#L461-L495)随后新建hardened Runtime并设置固定资源/材料，不是该初态原样恢复，不能仅凭save/load判定固定初态事件重现。[formal输入边界](https://github.com/nil-studio/oasis7/blob/d0b1a039c2056c2f13703093862582984c7c3601/crates/oasis7_chain_runtime/src/bin/oasis7_chain_runtime/world_initialization.rs#L49-L63)仍接收外部准备snapshot/journal；该local sidecar路径不是正式初始世界来源绑定或全部关键场景事件与交互结果重现。（2026-12-20 拆包后代码与演练证据补充：[`oasis7_ops_tools/oasis7_generate_world_artifact.rs`](https://github.com/nil-studio/oasis7/blob/b94d76d8868f4be7e390ebebd1fb10088dd46986/crates/oasis7_ops_tools/src/bin/oasis7_generate_world_artifact.rs)、[`oasis7_legacy_viewer_host/generated_world_writer.rs`](https://github.com/nil-studio/oasis7/blob/b94d76d8868f4be7e390ebebd1fb10088dd46986/crates/oasis7_legacy_viewer_host/src/viewer/runtime_live/generated_world_writer.rs)、[`oasis7_legacy_viewer_host/support.rs`](https://github.com/nil-studio/oasis7/blob/b94d76d8868f4be7e390ebebd1fb10088dd46986/crates/oasis7_legacy_viewer_host/src/viewer/runtime_live/support.rs)、[`oasis7_legacy_viewer_host/snapshot_generated_world.rs`](https://github.com/nil-studio/oasis7/blob/b94d76d8868f4be7e390ebebd1fb10088dd46986/crates/oasis7_legacy_viewer_host/src/viewer/runtime_live/tests/snapshot_generated_world.rs)、[`oasis7_chain_runtime/world_initialization.rs`](https://github.com/nil-studio/oasis7/blob/b94d76d8868f4be7e390ebebd1fb10088dd46986/crates/oasis7_chain_runtime/src/host/world_initialization.rs)、[`oasis7_chain_runtime/preview_world_init.rs`](https://github.com/nil-studio/oasis7/blob/b94d76d8868f4be7e390ebebd1fb10088dd46986/crates/oasis7_chain_runtime/src/host/preview_world_init.rs)、[`oasis7_chain_runtime/preview_world_init_origin.rs`](https://github.com/nil-studio/oasis7/blob/b94d76d8868f4be7e390ebebd1fb10088dd46986/crates/oasis7_chain_runtime/src/host/preview_world_init_origin.rs) 与 [`oasis7_simulator/chunking.rs`](https://github.com/nil-studio/oasis7/blob/b94d76d8868f4be7e390ebebd1fb10088dd46986/crates/oasis7_simulator/src/tests/chunking.rs) 已交付预览引导来源校验与分块初始化确定性子链；[public-testnet 资源增量回放证据](../../testing/evidence/public-testnet-resource-delta-replay-2026-07-05.md)已在高度 92 验证 `resource_delta_replay_ready=pass` 与共识/manifest 哈希一致，另有[有界重试原请求回执恢复证据](../../testing/evidence/native-task-production-2026-10-13/bounded-retry/README.md)仅覆盖跨进程重复提交的原 receipt 回读与单次资源增量幂等恢复（不作为从固定初态重新执行的重放等价证明）；验收方法见[新世界预览引导手册](../../testing/manual/fresh-world-preview-bootstrap.manual.md)、[生产恢复对照手册](../../testing/manual/production-recovery-comparison-acceptance.manual.md)与[核心与 Viewer 套件手册](../../testing/manual/testing-manual-core-and-viewer-suites.manual.md) `S1/S2/S7`）。
- 核对日期与基线：2026-12-20 主干 [`b94d76d8`][r3] 拆包源码与演练证据复核（保留原 2026-10-18 `d0b1a039c2056c2f13703093862582984c7c3601` 静态审查基线；带日期窗口证据不代签当前候选全范围终态 PASS）。
- 剩余范围：待闭合生成 seed/config/trigger order 与 formal 初始 snapshot/journal 的统一 provenance 绑定（当前 `preview_world_init` 仅服务 DevLocal 预览引导）、`chunk-replay-conflict-register` 规范冲突裁决闭环，以及固定初态下重新执行后全量权威事件与跨入口交互结果的完整重放等价验收。

<a id="sc-agent-002"></a>
#### 功能状态卡：SC-2 组合

- SC-2：Agent/provider 的输入、决策、世界接受或拒绝及玩家反馈可追踪。

Trace refs: O7-REQ-aad7b341-83b1-4402-8ebc-8540db36ccfb（[REQ-EXT-003](external-agent-runtime-play.prd.md#req-ext-003)）; O7-REQ-bd792456-4b98-4891-b5e3-e24b1de4f1a1（[REQ-EXT-004](external-agent-runtime-play.prd.md#req-ext-004)）; O7-REQ-a27895ed-2ca4-45cc-901a-466befd02cf7（[REQ-EXT-005](external-agent-runtime-play.prd.md#req-ext-005)）

- 功能点：SC-2。
- 系统设计状态：未核实
- 系统设计依据：同 §5.1。
- 实现状态：部分实现
- 实现与验证依据：[builtin真实初始化](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7/src/viewer/runtime_live/llm_sidecar_runner.rs#L246-L310)连接 LlmAgentBehavior；[Required请求](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7_model_provider/src/openai_payload.rs#L730-L754)→[SDK失败停止](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7_model_provider/src/legacy.rs#L280-L324)→[typed turn消费](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7/src/simulator/llm_agent/decision_flow.rs#L346-L373)直接覆盖已接收工具协议/类型化输入子范围。[改写记录](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7/src/simulator/llm_agent/behavior_prompt.rs#L278-L342)→[结果回灌][aws-url-5]→[下一轮last_action][aws-url-6]保留from/to/reason。[CLI结果生产][aws-url-1]→[四map统计](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7_provider_tools/src/bin/oasis7_llm_agent_demo/oasis7_llm_agent_demo_cli.rs#L479-L506)→[报告输出](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7_provider_tools/src/bin/oasis7_llm_agent_demo/oasis7_llm_agent_demo_runtime.rs#L272-L285)覆盖llm_bootstrap报告子范围，first_action_tick是首次结果而非首次成功。静态实现切片不等于完整玩家因果链或本候选验收通过。
- 基线：2026-10-18 `97ceafff`。
- 剩余范围：各声明provider及外部Runtime的输入/context revision→决策→同operation/intent/receipt→玩家反馈全链仍未核齐；不以builtin代签。当前输入完整性仍须核清最终请求预算与必需材料保留：llm_prompt_assembly可截断required context，不能以已有预算计数宣称完整；参数正文/schema/parser/Runtime四方一致尚未逐参数闭合。报告未发生动作缺key与可空字段兼容、全部行为验收未执行；改写回执不证明成本预览。

<a id="sc-agent-002-builtin-input-integrity"></a>
##### SC-2 已接收子范围：builtin 当前输入完整性

Trace ID: O7-REQ-d1ea0352-7f1a-426b-907a-cf41571a1e7f

本条只为 §5.1 SC-2/SC-6 已接收的 [builtin 当前输入完整性目标][aws-url-11]登记跨层身份：实际请求保留当前必需输入，配置不足时在模型调用前停止并给出既有无副作用失败与恢复路径。完整目标、适用条件与独立验收仍见该专业原文及其 [AC](../../world-simulator/llm/decision-provider-contract.prd.md#ac-builtin-input-integrity)，技术预算、输入投影与字段合同不转移到产品层。对应专业条款为[必要输入与预算流程](../../world-simulator/llm/decision-provider-contract.design.md#des-builtin-input-integrity)及[计划验证组](../../world-simulator/llm/decision-provider-contract.design.md#ver-builtin-input-integrity)；这些定位不改变本根 SC 的未核实状态、原证据基线或剩余组合范围，不证明实现修复、完整玩家体验或其它 provider 支持。

<a id="sc-agent-002-builtin-parameter-consistency"></a>
##### SC-2 已接收子范围：builtin 参数说明一致性

Trace ID: O7-REQ-be4bb896-dc4f-41d1-9f87-c381049ac190

本条只为 §5.1 SC-2 已接收的 [builtin 参数说明一致性目标][r7]登记跨层身份：同一次请求的文字、schema、parser 与 Runtime 表达同一治理合法参数合同，不因修复说明漂移而扩大合法域。完整目标及独立验收仍见该专业原文与其 [AC](../../world-simulator/llm/decision-provider-contract.prd.md#ac-builtin-parameter-consistency)，正式数值及技术消费关系继续归原专业 authority。对应专业条款为[治理约束消费关系](../../world-simulator/llm/decision-provider-contract.design.md#des-builtin-parameter-consistency)及[计划验证组](../../world-simulator/llm/decision-provider-contract.design.md#ver-builtin-parameter-consistency)；这些定位不改变本根 SC 的未核实状态、原证据基线或剩余组合范围，不证明四方实现已一致或真实模型选择。

<!-- r18-shared-lfo-boundary -->
注：以下 8 条 `llm-factory-strategy-optimization` 已接收子范围（SC-2 四条、SC-7 四条）共享同一边界声明：各条只为原 SC 已接收结果登记精确身份，完整适用条件、技术机制和参数真值仍由所列专业义务及其独立验收拥有；所列设计承接与计划验证不改变本根组合的未核实状态、原证据基线或剩余范围，不证明实现、玩家体验或其它 provider 已通过。

<a id="sc-agent-002-factory-metrics"></a>
##### SC-2 已接收子范围：builtin 动作触发、成败与首达可分辨

Trace ID: O7-REQ-ff9e304a-1782-434c-a344-f5377affe3a3

报告可独立判断建厂/排产是否触发、成败次数与首达 tick。

见上文边界注：[专业义务](../../world-simulator/llm/llm-factory-strategy-optimization.prd.md#lfo-metrics) / [独立验收](../../world-simulator/llm/llm-factory-strategy-optimization.prd.md#ac-lfo-metrics)；四个报告 map 保留原语义，不新增触发率分母或首次成功 tick。

[设计承接](../../world-simulator/llm/llm-factory-strategy-optimization.design.md#des-lfo-metrics) / [计划验证](../../world-simulator/llm/llm-factory-strategy-optimization.design.md#ver-lfo-metrics)（边界同上）。

<a id="sc-agent-002-factory-tool-only"></a>
##### SC-2 已接收子范围：builtin 最终决策工具协议

Trace ID: O7-REQ-67e3afba-3cce-4e00-b84e-7be5960020f0

builtin 最终决策经既定工具提交，缺 function_call 不成为有效最终决策。

见上文边界注：[专业义务](../../world-simulator/llm/llm-factory-strategy-optimization.prd.md#lfo-tool-only) / [独立验收](../../world-simulator/llm/llm-factory-strategy-optimization.prd.md#ac-lfo-tool-only)；LFO7 的 required、查询工具与 guardrail/修复边界保持，不扩大工具或动作集合。

[设计承接](../../world-simulator/llm/llm-factory-strategy-optimization.design.md#des-lfo-tool-only) / [计划验证](../../world-simulator/llm/llm-factory-strategy-optimization.design.md#ver-lfo-tool-only)（边界同上）。

<a id="sc-agent-002-factory-typed-input"></a>
##### SC-2 已接收子范围：builtin 类型化决策输入单路径

Trace ID: O7-REQ-265317d7-916b-439e-8668-30123bbfdaab

builtin 行为层消费类型化 turn，SDK 解析失败不启用 raw-body JSON 后备入口。

见上文边界注：[专业义务](../../world-simulator/llm/llm-factory-strategy-optimization.prd.md#lfo-typed-input) / [独立验收](../../world-simulator/llm/llm-factory-strategy-optimization.prd.md#ac-lfo-typed-input)；LFO9 删除字符串往返不删除 tool 参数/决策语义校验；output 仍供 trace/debug。

[设计承接](../../world-simulator/llm/llm-factory-strategy-optimization.design.md#des-lfo-typed-input) / [计划验证](../../world-simulator/llm/llm-factory-strategy-optimization.design.md#ver-lfo-typed-input)（边界同上）。

<a id="sc-agent-002-factory-rewrite-receipt"></a>
##### SC-2 已接收子范围：builtin 改写原因可追踪

Trace ID: O7-REQ-876ef676-3032-4d78-989a-9d5af5971f43

builtin 的决策改写保留 from/to/reason，并在 trace 与下一轮语境解释原请求为何变化。

见上文边界注：[专业义务](../../world-simulator/llm/llm-factory-strategy-optimization.prd.md#lfo-rewrite-receipt) / [独立验收](../../world-simulator/llm/llm-factory-strategy-optimization.prd.md#ac-lfo-rewrite-receipt)；LFO11 的已有 decision_rewrite 与两个 future quote diagnostics 分开，回执不证明成本预览。

[设计承接](../../world-simulator/llm/llm-factory-strategy-optimization.design.md#des-lfo-rewrite-receipt) / [计划验证](../../world-simulator/llm/llm-factory-strategy-optimization.design.md#ver-lfo-rewrite-receipt)（边界同上）。

<a id="sc-agent-003"></a>
#### 功能状态卡：SC-3 组合

- SC-3：主 Web 入口呈现真实世界状态、核心动作和结构化失败。

Trace refs: O7-REQ-24cbdd98-cf69-4f7b-8342-6216b1b91616（[REQ-AGENT-STAGE-001](player-readable-world-stage.prd.md#req-agent-stage-001)）; O7-REQ-41b03765-cccf-4a1f-814c-7b498dc975f6（[REQ-AGENT-SURFACE-003](player-readable-surface-continuity.prd.md#req-agent-surface-003)）; O7-REQ-e3a70494-b3f3-4220-a654-6c9f07cdb8a4（[REQ-AGENT-SURFACE-004](player-readable-surface-continuity.prd.md#req-agent-surface-004)）

- 功能点：SC-3。
- 系统设计状态：未核实
- 系统设计依据：同 §5.1。
- 实现状态：部分实现
- 实现与验证依据：[会话主体选择](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/viewer/runtime_live/control_blocking.rs#L194-L220)→[WorldSnapshot/player_gameplay生产][aws-url-7]→[同snapshot玩家摘要][aws-url-8]→[Web host实际消费][aws-url-2]构成当前Web状态子链；[接受等待/世界约束/拒绝读取](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_viewer/software_safe_src/viewer_feedback_module.js#L475-L553)区分反馈语义。此直接子范围不是将HTTP错误码与任意UI拼接。
- 剩余范围：主Web全部核心动作的结构化失败到可执行恢复仍未核齐；formal profile的read authority、每类行动的提交/回读与同玩家scope还需逐项连通，不能由runtime-live子范围宣称正式全动作闭合。

<a id="sc-agent-004"></a>
#### 功能状态卡：SC-4 组合

- SC-4：Launcher、Viewer 与 pure API 不会将不同模式的证据或 claim 混为同一事实。

Trace refs: O7-REQ-f3f198ce-2afd-4487-a99e-9f371bdd8264（[REQ-ENTRY-MODE-001](../player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-001)）；O7-REQ-94ed85c5-c05d-4385-a919-687bfd66b270（[REQ-ENTRY-MODE-002](../player-entry-distribution/access-modes-and-release-readiness.prd.md#req-entry-mode-002)）；O7-REQ-21f1c7b1-8be0-438e-8f92-d4d1b34be0e6（[REQ-AGENT-PARITY-001](provider-agent-experience-continuity.prd.md#req-agent-parity-001)）

- 功能点：SC-4。
- 系统设计状态：未核实
- 系统设计依据：同 §5.1。
- 实现状态：部分实现
- 实现与验证依据：[Viewer来源authority](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7/src/viewer/runtime_live/world_view_source.rs#L7-L73)区分local_bound、formal_verified、signed_service_assertion并绑定世界/权限版本；[Provider mode合同](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7_agent_api/src/provider.rs#L12-L35)及观察校验限制模式数据。[专业报告输出](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/scripts/provider-parity-p0.sh#L884-L978)独立区分benchmark/parity/release blocked，[部署配置边界](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7_launcher_backend/src/bin/oasis7_game_launcher/hosted_model_client/config.rs#L10-L22)（`8a9d6b78` 历史快照；`oasis7_launcher_backend` 原 `hosted_model_client` 本地托管模型执行已随 [#10018](https://github.com/nil-studio/oasis7/pull/10018) / `ba35057e7` 退役为 `management_only`，后经 [#10131](https://github.com/nil-studio/oasis7/pull/10131) / `2eb7700df` 与 [#10140](https://github.com/nil-studio/oasis7/pull/10140) / `1bb09ddba` 移除托管会话模型执行栈及 Launcher 对 `oasis7_model_provider` 的依赖）不把配置视为 public support attestation。（2026-12-20/21 拆包与发布绑定补充：[`oasis7_legacy_viewer_host/world_view_source.rs`](https://github.com/nil-studio/oasis7/blob/b94d76d8868f4be7e390ebebd1fb10088dd46986/crates/oasis7_legacy_viewer_host/src/viewer/runtime_live/world_view_source.rs)（#10385 `29ec3d728` 进一步将恢复与服务视图绑定至 `verified_view` 已验证发布）、[`oasis7_agent_api/provider.rs`](https://github.com/nil-studio/oasis7/blob/b94d76d8868f4be7e390ebebd1fb10088dd46986/crates/oasis7_agent_api/src/provider.rs) 与 [`network-tier-public-testnet-readiness.sh`](https://github.com/nil-studio/oasis7/blob/b94d76d8868f4be7e390ebebd1fb10088dd46986/scripts/network-tier-public-testnet-readiness.sh) 已承载同世界来源与分层准入校验；[public-testnet 同世界多入口接入证据](../../testing/evidence/public-testnet-same-world-hosted-entry-2026-07-05.json)在高度 1620 验证 Launcher、Viewer 与 pure API 零人工拷库接入同一托管世界，[API 与 Viewer 投影对账证据](../../testing/evidence/public-testnet-api-viewer-projection-2026-07-05.json)、[公开声明边界复核][r4]、[双模式重认证证据][r5]与[pure API 共享可玩等价证据](../../testing/evidence/pure-api-shared-player-gameplay-parity-2026-04-28.md)已验证跨模式声明与 `does_not_claim` 隔离；验收方法见[发行与证据手册](../../testing/manual/testing-manual-release-and-evidence.manual.md) `RC01–RC10` 与[声明来源与逐入口接收验证](../../testing/manual/external-agent-runtime-contract-validation.manual.md#parity-declaration-consumption-validation)）。
- 核对日期与基线：2026-12-20 主干 [`b94d76d8`][r3] 拆包源码与演练证据复核（保留原 2026-10-17 `8a9d6b78` 静态基线；历史窗口证据不代签当前候选全入口终态 PASS）。
- 剩余范围：尚缺由 Launcher、Viewer 与 pure API 在产品运行态共同消费的统一支持声明、版本/模式/provider 组合与证据窗口读取器；专业报告与世界来源校验到产品内受限/退化说明的统一消费链仍待闭环，pure API 当前支持承诺仍不能由 Viewer source 标签代签。

<a id="sc-agent-005"></a>
#### 功能状态卡：SC-5 组合

- SC-5：固定场景中以不同但等价的提交顺序重放同一冲突裁决窗口的并发意图，并加入重复投递或跨入口重试时，accepted/rejected 集合、单次权威世界效果及接受、拒绝或替代原因保持确定且在 replay、Viewer 与 pure API 上语义一致。

Trace refs: O7-REQ-41b03765-cccf-4a1f-814c-7b498dc975f6（[REQ-AGENT-SURFACE-003](player-readable-surface-continuity.prd.md#req-agent-surface-003)）; O7-REQ-e3a70494-b3f3-4220-a654-6c9f07cdb8a4（[REQ-AGENT-SURFACE-004](player-readable-surface-continuity.prd.md#req-agent-surface-004)）；O7-REQ-cf672e18-ed16-42a3-9338-ab7b965ac607（[REQ-DWE-001](../world-infrastructure/deterministic-world-execution.prd.md#req-dwe-001)）；O7-REQ-4fcbad4f-f576-4bcf-b4fc-b027967b0405（[REQ-DWE-002](../world-infrastructure/deterministic-world-execution.prd.md#req-dwe-002)）；O7-REQ-78948fd8-29dc-4e9b-8a38-321ed37b7ad6（[REQ-DWE-003](../world-infrastructure/deterministic-world-execution.prd.md#req-dwe-003)）。

- 功能点：SC-5。
- 系统设计状态：未核实
- 系统设计依据：同 §5.1。
- 实现状态：未核实
- 实现与验证依据：[批裁决实现](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7_simulator/src/kernel/step.rs#L100-L160)在同batch排序envelope，[冲突权威](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7_simulator/src/kernel/step.rs#L273-L363)选择winner并产生拒绝原因；[runner消费](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7/src/simulator/runner.rs#L683-L755)把报告按action ID回接ActionResult。此为可调用实现，尚未核到实际场景/配置启用该batch入口；[现有demo生产入口][aws-url-1]走tick_decide_only与单动作执行，[Runtime队列](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7_runtime/src/world/actions.rs#L9-L54)是独立ActionEnvelope入口，不能直接把两者拼成同一冲突窗口。未以搜索零结果断言无实现。（2026-12-20 拆包后代码与边界证据复核：[`oasis7_simulator/step.rs`](https://github.com/nil-studio/oasis7/blob/b94d76d8868f4be7e390ebebd1fb10088dd46986/crates/oasis7_simulator/src/kernel/step.rs)、[`oasis7_runtime_host/runner.rs`](https://github.com/nil-studio/oasis7/blob/b94d76d8868f4be7e390ebebd1fb10088dd46986/crates/oasis7_runtime_host/src/runner.rs) 与 [`oasis7_runtime/actions.rs`](https://github.com/nil-studio/oasis7/blob/b94d76d8868f4be7e390ebebd1fb10088dd46986/crates/oasis7_runtime/src/world/actions.rs) 中 `step_batch` 仍无真实生产调用方，且 `#4867` 安全替代叶卡仍未实现；[原生执行幂等去重证据][r6]仅覆盖单请求重复查询去重，验收方法见[意图结果读回验证](../../testing/manual/external-agent-runtime-contract-validation.manual.md#api-intent-results) `IR01–06`）。
- 核对日期与基线：2026-12-20 主干 [`b94d76d8`][r3] 拆包源码与证据边界复核（保留原 2026-10-18 `97ceafff` 静态基线及真实 producer 接线前置锁定）。
- 剩余范围：具体未知是固定场景生产配置→同窗口意图batch的启用及稳定身份、跨入口重复/重试如何保留该身份并只产生一次权威效果、该同一batch/receipt在replay、Viewer与pure API的accepted/rejected及替代原因reader。需将可调用批裁决接到原成功标准的真实producer后再判直接partial；不把普通去重、单槽chat替代或已排序输入确定性代签等价提交顺序。未执行test_tier_full或重放验收。

<a id="sc-agent-006"></a>
#### 功能状态卡：SC-6 组合

- SC-6：Agent 基于过期或不完整观测做出决定时，正式体验能标记情报新鲜度或不确定性，并提供刷新、纠正或重排路径；不得让 stale observation 静默驱动长期行动。

Trace refs: O7-REQ-aad7b341-83b1-4402-8ebc-8540db36ccfb（[REQ-EXT-003](external-agent-runtime-play.prd.md#req-ext-003)）; O7-REQ-dc313559-e262-478c-8a8d-ee2f9817e5e7（[REQ-AGENT-LEARNING-002](provider-learning-intelligence-and-cadence.prd.md#req-agent-learning-002)）

- 功能点：SC-6。
- 系统设计状态：未核实
- 系统设计依据：同 §5.1。
- 实现状态：部分实现
- 实现与验证依据：[当前观测生产](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7/src/viewer/runtime_live/llm_sidecar_cognition.rs#L172-L183)及[上下文封装](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7/src/viewer/runtime_live/llm_sidecar_cognition.rs#L738-L789)把world_time及replan父身份放入provider请求；[Runtime旧基线拒绝](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7_runtime/src/world/cognition_persistence.rs#L468-L481)核对base_tick/world_hash/manifest并记录精确拒绝。[拒绝到重排](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7/src/viewer/runtime_live/control_plane/provider_action.rs#L323-L385)→[有界父请求replan](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7/src/viewer/runtime_live/llm_sidecar_runtime_feedback.rs#L94-L136)→[新观测context生成](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7/src/viewer/runtime_live/llm_sidecar_cognition.rs#L402-L437)构成runtime-live已捕获基线过期时停止原行动、重新观察/决策的直接子链；耗尽返回明确诊断，未把空间对象freshness拼作认知输入证据。
- 基线：2026-10-18 `97ceafff`。
- 剩余范围：尚未核齐正式玩家表面的同一provider observation新鲜度/不确定性标记、可执行刷新/纠正/重排入口与结果回读，以及陈旧情报但世界base仍一致时的TTL/来源语义。builtin当前输入完整性仍有required context截断边界，不能以stale-base拒绝或物理调用预算代签；各声明provider、认证/情报历史与跨表面组合验收仍未知。本轮未运行模型或业务验收。

Trace refs: O7-REQ-d1ea0352-7f1a-426b-907a-cf41571a1e7f；仅引用 §5.1 已接收的 [builtin 当前输入完整性子范围](#sc-agent-002-builtin-input-integrity)，不另发身份，也不以该子范围代签 SC-6 的正式 surface 与各 provider 组合。

<a id="sc-agent-007"></a>
#### 功能状态卡：SC-7 组合

- SC-7：至少一条 Agent 驱动的工业闭环可端到端验证：Agent 消费资源、物流、市场、威胁或治理约束形成意图，runtime 接受或拒绝并更新权威世界，玩家随后能读到主因果、成本/进展、阻塞和下一步。

Trace refs: O7-REQ-bd792456-4b98-4891-b5e3-e24b1de4f1a1（[REQ-EXT-004](external-agent-runtime-play.prd.md#req-ext-004)）; O7-REQ-a27895ed-2ca4-45cc-901a-466befd02cf7（[REQ-EXT-005](external-agent-runtime-play.prd.md#req-ext-005)）; O7-REQ-7283b901-ea06-49e3-956d-2bad46b6c89d（[REQ-EXT-010](external-agent-runtime-play.prd.md#req-ext-010)）

- 功能点：SC-7。
- 系统设计状态：未核实
- 系统设计依据：同 §5.1。
- 实现状态：部分实现
- 实现与验证依据：按原已接收LFO11旧builtin子范围，[内嵌等待解析改写](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7/src/simulator/llm_agent/decision_flow.rs#L504-L576)把execute_until.action的wait/wait_ticks变为最小harvest_radiation并产生回执；[行为层真实消费](https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7/src/simulator/llm_agent/behavior_loop.rs#L475-L540)经过guardrail形成可执行Act/持续条件，[CLI行动执行与反馈][aws-url-1]把结果返还同Agent。[回灌拒绝/改写][aws-url-5]与[下轮上下文][aws-url-6]构成直接恢复子链，足以认部分实现；这不把demo、本地bridge回退或内嵌等待处理称为正式工业闭环已验收，也不是native durable Wait或provider失败fallback。
- 基线：2026-10-18 `97ceafff`。
- 剩余范围：仍须在至少一条真实Agent工业任务中连通约束输入→决策→Runtime接受/拒绝→权威效果→同玩家主因果、成本/进展、blocker与下一步；两个外部Runtime的声明组合另取证。完整失败反循环/建厂排产收敛未验证；精炼净收益/电力机会成本、硬件缺口、目标关联及电力runway/下一步可负担性的恢复建议reader未闭合，不能以通用quote或decision_rewrite代签。源码存在不是真实模型策略或端到端PASS。

<a id="sc-agent-007-factory-recovery"></a>
##### SC-7 已接收子范围：builtin 失败恢复与反循环

Trace ID: O7-REQ-fffbfcf7-4ab2-46b5-9771-bc14276f9521

失败原因驱动补救并避免无效重复，使 builtin 工业策略收敛到建厂和排产。

见上文边界注：[专业义务](../../world-simulator/llm/llm-factory-strategy-optimization.prd.md#lfo-recovery) / [独立验收](../../world-simulator/llm/llm-factory-strategy-optimization.prd.md#ac-lfo-recovery)；恢复目标为原强制要求；初版四项映射仍是建议，N 与模板下限不在此重定。

[设计承接](../../world-simulator/llm/llm-factory-strategy-optimization.design.md#des-lfo-recovery) / [计划验证](../../world-simulator/llm/llm-factory-strategy-optimization.design.md#ver-lfo-recovery)（边界同上）。

<a id="sc-agent-007-factory-nested-wait"></a>
##### SC-7 已接收子范围：builtin 已解析内嵌等待的既定处理

Trace ID: O7-REQ-bdf9e6ce-431b-4bbc-a1d0-4eaecab050e1

旧 builtin lane 的 execute_until 内嵌 wait/wait_ticks 按已选最小动作改写继续推进。

见上文边界注：[专业义务](../../world-simulator/llm/llm-factory-strategy-optimization.prd.md#lfo-nested-wait) / [独立验收](../../world-simulator/llm/llm-factory-strategy-optimization.prd.md#ac-lfo-nested-wait)；仅限 LFO11 已解析的内嵌等待；不是 provider 失败 fallback，也不是 native durable Wait。

[设计承接](../../world-simulator/llm/llm-factory-strategy-optimization.design.md#des-lfo-nested-wait) / [计划验证](../../world-simulator/llm/llm-factory-strategy-optimization.design.md#ver-lfo-nested-wait)（边界同上）。

<a id="sc-agent-007-factory-refine-preview"></a>
##### SC-7 已接收子范围：builtin 精炼恢复价值可读

Trace ID: O7-REQ-46cda05b-3486-48e6-a30c-75123ff2822f

硬件不足恢复建议让玩家读到精炼净收益、电力机会成本、硬件缺口与首目标关联。

见上文边界注：[专业义务](../../world-simulator/llm/llm-factory-strategy-optimization.prd.md#lfo-refine-preview) / [独立验收](../../world-simulator/llm/llm-factory-strategy-optimization.prd.md#ac-lfo-refine-preview)；strategy hint 或未来升级 schema 路线；缺预览保留 refine_quote_missing，不宣称当前公共 observation 已有字段。

[设计承接](../../world-simulator/llm/llm-factory-strategy-optimization.design.md#des-lfo-refine-preview) / [计划验证](../../world-simulator/llm/llm-factory-strategy-optimization.design.md#ver-lfo-refine-preview)（边界同上）。

<a id="sc-agent-007-factory-power-preview"></a>
##### SC-7 已接收子范围：builtin 电力恢复生存价值可读

Trace ID: O7-REQ-a66aa3a6-7e7b-49f7-9cef-51c94c229179

电力恢复建议让玩家读到恢复后 runway、下一步可负担性和防停机收益。

见上文边界注：[专业义务](../../world-simulator/llm/llm-factory-strategy-optimization.prd.md#lfo-power-preview) / [独立验收](../../world-simulator/llm/llm-factory-strategy-optimization.prd.md#ac-lfo-power-preview)；power_survival_quote_missing 仍是 future routed diagnostic；不新增公共 last_action/schema 字段。

[设计承接](../../world-simulator/llm/llm-factory-strategy-optimization.design.md#des-lfo-power-preview) / [计划验证](../../world-simulator/llm/llm-factory-strategy-optimization.design.md#ver-lfo-power-preview)（边界同上）。

<a id="sc-agent-008"></a>
#### 功能状态卡：SC-8 组合

- SC-8：正式玩家 surface 能区分当前账号绑定/权威认领的可控制 Agent 与共享世界中的其他或未绑定 Agent；首次认领前可读一次性承诺、持续维护、可维持时间和主要风险，并在无法维持时给出真实的恢复、释放或重新规划下一步；受限启动帮助不会被表达为免费控制、通用补贴或可转让资产。

Trace refs: O7-REQ-612f4d3d-e831-48f9-9dfc-f0844690e6cf（[REQ-WR-AOS-001](../world-rules-core-gameplay/agent-ownership-and-stewardship.prd.md#req-wr-aos-001)）；O7-REQ-8b94a27c-bbae-4349-94c1-f1f40f46e287（[REQ-WR-AOS-002](../world-rules-core-gameplay/agent-ownership-and-stewardship.prd.md#req-wr-aos-002)）。

- 功能点：SC-8。
- 系统设计状态：未核实
- 系统设计依据：同 §5.1。
- 实现状态：部分实现
- 实现与验证依据：[绑定映射producer](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/viewer/runtime_live/mapping.rs#L120-L127)→[当前会话/绑定待同步/其他/未绑定分类](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_viewer/software_safe_src/viewer_agent_claim_display_model.js#L53-L115)→[Agent列表真实badge](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_viewer/software_safe_src/viewer_app.jsx#L2257-L2285)直接交付SC-8的账号区分子范围；[认领action actor约束](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_viewer/software_safe_src/viewer_agent_claim_display_model.js#L143-L157)要求claimer匹配当前boundAgent。
- 剩余范围：首次认领承诺、持续维护/可维持时间/风险及无法维持后的恢复/释放/重新规划尚需完整权威quote→表面→行动链；受限启动帮助资产/补贴边界未由当前session分类证明。formal链认领归属与Web会话映射不能直接等同。

<a id="sc-agent-009"></a>
#### 功能状态卡：SC-9 组合

- SC-9：正式玩家 surface 能区分 Agent 对话、预设/草稿填充与持续 Prompt/目标调整；目标 Agent、内容来源、提交结果和缺失能力边界可读，本地填充或 request acceptance 不会被呈现为已应用。

Trace refs: O7-REQ-14ddd9ba-2d94-48e8-b2e4-0dbae26ddc36（[REQ-PROMPT-001](agent-conversation-and-prompt-control.prd.md#req-prompt-001)）; O7-REQ-a82f1ee8-9d70-442c-9972-5f49f6665293（[REQ-PROMPT-002](agent-conversation-and-prompt-control.prd.md#req-prompt-002)）; O7-REQ-395be972-59c0-4cd2-babc-f582ae659c5d（[REQ-PROMPT-003](agent-conversation-and-prompt-control.prd.md#req-prompt-003)）; O7-REQ-59fca4ef-cd56-44ee-b982-b5eb9e15a111（[REQ-PROMPT-004](agent-conversation-and-prompt-control.prd.md#req-prompt-004)）; O7-REQ-b6140b6c-ca2c-4734-84ce-7963f9385fff（[REQ-PROMPT-005](agent-conversation-and-prompt-control.prd.md#req-prompt-005)）; O7-REQ-6f348a2d-cb87-4838-8447-21c8eebf6d07（[REQ-PROMPT-006](agent-conversation-and-prompt-control.prd.md#req-prompt-006)）; O7-REQ-458146d9-d3c2-4e14-935d-29a91594e8dd（[REQ-PROMPT-007](agent-conversation-and-prompt-control.prd.md#req-prompt-007)）; O7-REQ-a9797fdb-39f7-48fb-9202-9700d9d86159（[REQ-PROMPT-008](agent-conversation-and-prompt-control.prd.md#req-prompt-008)）; O7-REQ-92124092-6021-49e4-8def-33038e20b637（[REQ-PROMPT-009](agent-conversation-and-prompt-control.prd.md#req-prompt-009)）; O7-REQ-3bbcade1-3f73-4899-b324-f857fd27b245（[REQ-PROMPT-010](agent-conversation-and-prompt-control.prd.md#req-prompt-010)）; O7-REQ-36cc9e9d-eaa7-436f-b16b-6f6af089b04c（[REQ-PROMPT-011](agent-conversation-and-prompt-control.prd.md#req-prompt-011)）

- 功能点：SC-9。
- 系统设计状态：未核实
- 系统设计依据：同 §5.1。
- 实现状态：部分实现
- 实现与验证依据：[独立聊天、草稿与Prompt操作](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_viewer/software_safe_src/viewer_app.jsx#L3453-L3636)→[会话/绑定/authority身份](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_viewer/software_safe_src/viewer_prompt_control_module.js#L60-L91)→[权威preview/accepted/applied与scope](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/viewer/runtime_live/control_plane/prompt_control_enhanced.rs#L589-L635)→[结果读取及snapshot刷新](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_viewer/software_safe_src/viewer_prompt_control_module.js#L202-L253)构成同Agent/request的直接链；ack明确runtime-instance且persistence/sync none，未把接受当世界效果。
- 剩余范围：默认/effective与clear提交前来源解释、预设全部来源和各适用入口尚未闭合；ProviderBacked能力边界、迟到反馈/切主体和完整输入可达性需逐项核清。当前runtime-instance应用不代表持久目标或跨Runtime协作采纳。

<a id="sc-agent-010"></a>
#### 功能状态卡：SC-10 组合

- SC-10：正式玩家 surface 在受支持的 viewport、信息密度、语言和连接状态变化中仍能保留当前目标、主要 blocker、可信行动反馈与下一决策；断连恢复、语言或布局变化不会改写权威结果或代签玩家进展。

Trace refs: O7-REQ-20b49f66-b663-41ed-9b52-253ce76ed1ef（[REQ-AGENT-SURFACE-001](player-readable-surface-continuity.prd.md#req-agent-surface-001)）; O7-REQ-d7081137-94a9-4524-b08a-fc3fbfcb9f64（[REQ-AGENT-SURFACE-002](player-readable-surface-continuity.prd.md#req-agent-surface-002)）; O7-REQ-41b03765-cccf-4a1f-814c-7b498dc975f6（[REQ-AGENT-SURFACE-003](player-readable-surface-continuity.prd.md#req-agent-surface-003)）; O7-REQ-e3a70494-b3f3-4220-a654-6c9f07cdb8a4（[REQ-AGENT-SURFACE-004](player-readable-surface-continuity.prd.md#req-agent-surface-004)）; O7-REQ-e393156d-2326-4d75-a0cb-ffba6ed74e5d（[REQ-AGENT-SURFACE-005](player-readable-surface-continuity.prd.md#req-agent-surface-005)）

- 功能点：SC-10。
- 系统设计状态：未核实
- 系统设计依据：同 §5.1。
- 实现状态：部分实现
- 实现与验证依据：[snapshot生产][aws-url-7]→[当前玩家摘要][aws-url-8]→[host输入][aws-url-2]；[context loss停止旧会话](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_viewer/software_safe_src/pixel_world_host.jsx#L967-L985)及[获准目标/原回执保留与重试](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_viewer/software_safe_src/pixel_world_host.jsx#L1280-L1301)是SC-10直接恢复子链，未改写权威结果。
- 剩余范围：完整viewport/密度/语言/连接中/恢复失败的四个决策锚点实现仍未核齐；断连unknown原请求lookup、身份scope变化清除和恢复下一步须各入口核查。renderer恢复不代签网络恢复或进展。

<a id="sc-agent-011"></a>
#### 功能状态卡：SC-11 组合

- SC-11：玩家可在高自治和有界授权模式间作出可读选择；严重后果只在有效的提前授权或后续有效确认下执行。Agent 团队扩张、转让、异议、owner override 与组织责任保持身份连续、授权边界和可审计因果，不把 Agent 当作责任替身。

Trace refs: O7-REQ-bd548350-7fce-4026-aeec-5b26a10b86ad（[REQ-AGENT-AUTH-001](agent-authority-ownership-and-accountability.prd.md#req-agent-auth-001)）; O7-REQ-be254f99-9b66-47b1-ad7f-4a356d296b2a（[REQ-AGENT-AUTH-002](agent-authority-ownership-and-accountability.prd.md#req-agent-auth-002)）

- 功能点：SC-11。
- 系统设计状态：未核实
- 系统设计依据：同 §5.1。
- 实现状态：部分实现
- 实现与验证依据：[native grant来源](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7/src/runtime/world/agent_delegation.rs#L159-L185)绑定starter owner并明确organization_source_unsupported；[exact owner control](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7/src/runtime/world/agent_delegation_controls.rs#L33-L127)重验owner/intent/digest/grant revision；[WorldService签名authority](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7/src/world_service/agent_authority.rs#L7-L65)匹配canonical owner claim与identity。[claim终态](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7/src/runtime/world/agent_claim_terminal_publication.rs#L225-L244)是释放/回收结算，不是团队转让/退休历史组合。（2026-12-20 拆包后产品表面闭环与演练证据补充：[`oasis7_viewer/standing_policy_dilemma_surface.jsx`](https://github.com/nil-studio/oasis7/blob/b94d76d8868f4be7e390ebebd1fb10088dd46986/crates/oasis7_viewer/software_safe_src/standing_policy_dilemma_surface.jsx) 已将 `install_delegation`、`revoke_delegation`、`pause_standing_policy`、`resume_standing_policy` 与 `reconcile_original_request` 接通 [`oasis7_runtime/standing_policy_submission.rs`](https://github.com/nil-studio/oasis7/blob/b94d76d8868f4be7e390ebebd1fb10088dd46986/crates/oasis7_runtime/src/world/standing_policy_submission.rs)、[`oasis7_runtime/standing_policy_runtime.rs`](https://github.com/nil-studio/oasis7/blob/b94d76d8868f4be7e390ebebd1fb10088dd46986/crates/oasis7_runtime/src/world/standing_policy_runtime.rs)、[`oasis7_runtime/owner_delegation_control.rs`](https://github.com/nil-studio/oasis7/blob/b94d76d8868f4be7e390ebebd1fb10088dd46986/crates/oasis7_runtime/src/world/owner_delegation_control.rs)、[`oasis7_runtime/agent_delegation.rs`](https://github.com/nil-studio/oasis7/blob/b94d76d8868f4be7e390ebebd1fb10088dd46986/crates/oasis7_runtime/src/world/agent_delegation.rs)、[`oasis7_runtime/agent_delegation_controls.rs`](https://github.com/nil-studio/oasis7/blob/b94d76d8868f4be7e390ebebd1fb10088dd46986/crates/oasis7_runtime/src/world/agent_delegation_controls.rs)、[`oasis7_runtime/agent_authority.rs`](https://github.com/nil-studio/oasis7/blob/b94d76d8868f4be7e390ebebd1fb10088dd46986/crates/oasis7_runtime/src/service_admission/agent_authority.rs) 及 [`oasis7_world_state/agent_claim_terminal_publication.rs`](https://github.com/nil-studio/oasis7/blob/b94d76d8868f4be7e390ebebd1fb10088dd46986/crates/oasis7_world_state/src/world/agent_claim_terminal_publication.rs)；[受限资助委托生命周期矩阵](../../testing/evidence/game-agent-claim-restricted-grant-lifecycle-matrix-2026-03-29.md)、[认领滥用矩阵](../../testing/evidence/game-agent-claim-abuse-matrix-2026-03-27.md)与[外部任务原生执行 Stop/撤销委托证据][r6]已验证授权边界与 `executor epoch 1 -> 2` 撤销接管；验收手册见[认领与托管手册](../../testing/manual/agent-claim-and-stewardship-acceptance.manual.md) `CLAIM-01..04`、[经济处置手册](../../testing/manual/agent-economic-disposition-acceptance.manual.md) `AD01–AD08` 与[组织托管声誉手册](../../testing/manual/organization-custody-role-reputation-acceptance.manual.md)）。
- 核对日期与基线：2026-12-20 主干 [`b94d76d8`][r3] 拆包源码与演练证据复核（保留原 2026-10-17 `8a9d6b78` 静态基线；未代签当前候选全组合终态 PASS）。
- 剩余范围：尚待交付组织级 issuer 责任链（当前仍为 `organization_source_unsupported`）、`#4867` 细粒度安全规范替代确认流（`root-sc5-*` 仍未实现），以及跨 Viewer / API / Agent 的团队扩张、转让与退役因果历史统一读面（`AD01–AD08` 尚未完成端到端实测签收）。

<a id="sc-agent-012"></a>
#### 功能状态卡：SC-12 组合

- SC-12：代表性 Agent 样例证明可选择 provider profile 只能经证据优先的准入、有限试点/分层/范围与暂停/撤销后使用，且不会改变固定权威节奏或 action slots；训练、认证、重训与情报在可审计、可更新和安全披露边界下形成连续历史，不以现有 Local Provider parity 或局部证据代签当前 readiness。

Trace refs: O7-REQ-86ed9522-e22d-4706-9b1e-3e1452a9fb3c（[REQ-AGENT-LEARNING-001](provider-learning-intelligence-and-cadence.prd.md#req-agent-learning-001)）; O7-REQ-dc313559-e262-478c-8a8d-ee2f9817e5e7（[REQ-AGENT-LEARNING-002](provider-learning-intelligence-and-cadence.prd.md#req-agent-learning-002)）

- 功能点：SC-12。
- 系统设计状态：未核实
- 系统设计依据：同 §5.1。
- 实现状态：未核实
- 实现与验证依据：[proof-bearing bootstrap](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7/src/runtime/world/provider_backed_bootstrap.rs#L19-L80)→[当前catalog](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7/src/runtime/world/capability_catalog.rs#L17-L100)和[授权root](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7/src/runtime/world/capability_authorization_state.rs#L71-L115)闭合普通治理授权与审计事实；[wake公平调度](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/crates/oasis7/src/runtime/cognition_scheduler.rs#L635-L676)仅约束认知wake。[parity报告窄结论](https://github.com/nil-studio/oasis7/blob/8a9d6b78c6fc94f1676cb29537c7af97665c3d0d/scripts/provider-parity-p0.sh#L884-L915)保留not-certified/blocked，非产品学习认证。尚未核到代表性样例中认证状态、有限试点、训练历史、情报安全边界和权威slot使用同一scope/候选的组合绑定。（2026-12-20 拆包后代码与边界证据复核：[`oasis7_runtime/provider_backed_bootstrap.rs`](https://github.com/nil-studio/oasis7/blob/b94d76d8868f4be7e390ebebd1fb10088dd46986/crates/oasis7_runtime/src/world/provider_backed_bootstrap.rs)、[`oasis7_runtime/catalog.rs`](https://github.com/nil-studio/oasis7/blob/b94d76d8868f4be7e390ebebd1fb10088dd46986/crates/oasis7_runtime/src/domains/capability_authz/catalog.rs)、[`oasis7_runtime/capability_authorization_state.rs`](https://github.com/nil-studio/oasis7/blob/b94d76d8868f4be7e390ebebd1fb10088dd46986/crates/oasis7_runtime/src/world/capability_authorization_state.rs) 与 [`oasis7_runtime/cognition_scheduler.rs`](https://github.com/nil-studio/oasis7/blob/b94d76d8868f4be7e390ebebd1fb10088dd46986/crates/oasis7_runtime_kernel/src/cognition_scheduler.rs)；[双模式重认证窄结论证据][r5]仅覆盖 `Local Provider` `latency_class B / keep experimental` 边界，扩展治理手册见[受治理扩展生命周期手册](../../testing/manual/governed-extension-lifecycle.manual.md)）。
- 核对日期与基线：2026-12-20 主干 [`b94d76d8`][r3] 拆包源码与证据边界复核（保留原 2026-10-17 `8a9d6b78` 静态基线及防叶项自动归并锁定）。
- 剩余范围：需串起产品认证状态authority→profile可选性/新意图准入→暂停撤销对待决处理→恢复新scope重确认和正常action slot，及训练provenance/成本历史与情报freshness/安全披露的共同reader。根组合不由LEARNING叶项、普通grant、认知配额或QA parity报告自动归并；本轮无真实样例验收。

<a id="sc-agent-013"></a>
#### 功能状态卡：SC-13 组合

- SC-13：长期世界舞台保持世界、Agent/路线、blocker 与下一步为默认 primary decision surface；真实 Web 和受支持桌面客户端分别可从世界总览浏览区域/Fragment、缩放平移、定位选择与查看对象和事件并返回合法指导；terrain/blocks 不暗示直接 edit/harvest/build，不将长期可视化方向误报为当前 2D/native/zoom 已交付。

Trace refs: O7-REQ-24cbdd98-cf69-4f7b-8342-6216b1b91616（[REQ-AGENT-STAGE-001](player-readable-world-stage.prd.md#req-agent-stage-001)）; O7-REQ-8b88187a-985b-4cf0-a9d4-b6137882ffc3（[REQ-AGENT-STAGE-002](player-readable-world-stage.prd.md#req-agent-stage-002)）; O7-REQ-2ede7851-f1c0-4851-8d6b-5da4afcdefcf（[REQ-AGENT-STAGE-003](player-readable-world-stage.prd.md#req-agent-stage-003)）; O7-REQ-ecbc5765-ec25-4bfe-9aaa-4bbdd0a3064a（[REQ-AGENT-STAGE-004](player-readable-world-stage.prd.md#req-agent-stage-004)）; O7-REQ-9cb09cbd-3c98-4742-a290-ea98a64ab096（[REQ-AGENT-STAGE-005](player-readable-world-stage.prd.md#req-agent-stage-005)）

- 功能点：SC-13。
- 系统设计状态：未核实
- 系统设计依据：同 §5.1。
- 实现状态：部分实现
- 实现与验证依据：[世界snapshot/summary真实输入][aws-url-2]→[对象、路线、可信位置与只读定位](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_viewer/software_safe_src/pixel_world_world_view_inspector.jsx#L4-L37)；[renderer及失败后文本恢复](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_viewer/software_safe_src/pixel_world_host.jsx#L1255-L1301)直接交付Web子范围。[交付范围记录](https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/doc/product/agents-world-simulation/player-readable-world-stage.prd.md#L263-L277)关联#4825/#4834并明确原生容器未实现；不借产品状态替代上述生产代码。
- 剩余范围：受支持native内嵌容器仍需交付；逐端总览/区域/Fragment下钻、平移缩放、事件选择返回合法指导以及世界效果需核完整。只读路线不授权terrain edit/harvest/build；当前Web子范围不证明长期空间表现或R5跨入口共同身份。

<a id="sc-agent-014"></a>
#### 功能状态卡：SC-14 组合

- SC-14：OpenClaw、Codex 各自在声明组合中驱动合法绑定 Agent 完成代表性首局，包括自主多轮决策、合法能力、权威反馈、持续目标应用、无 GUI 运行和恢复；玩家另通过真实 Web 和受支持桌面客户端分别探索同一大世界、定位 Agent、查看权威结果并合法间接指导。玩家与执行方还须能围绕同一任务发布并确认目标、汇报、问答、明确授权及断线后恢复；目标/授权的当前版本不能被旧消息覆盖。API、旧 P0 smoke、模型连通或另一 surface 的证据不代签完整游戏体验。

Trace refs: O7-REQ-b3e367c3-c72d-4959-b599-613ac652dab8（[REQ-EXT-001](external-agent-runtime-play.prd.md#req-ext-001)）; O7-REQ-d30925fe-d798-4056-9641-062255931a61（[REQ-EXT-002](external-agent-runtime-play.prd.md#req-ext-002)）; O7-REQ-aad7b341-83b1-4402-8ebc-8540db36ccfb（[REQ-EXT-003](external-agent-runtime-play.prd.md#req-ext-003)）; O7-REQ-bd792456-4b98-4891-b5e3-e24b1de4f1a1（[REQ-EXT-004](external-agent-runtime-play.prd.md#req-ext-004)）; O7-REQ-a27895ed-2ca4-45cc-901a-466befd02cf7（[REQ-EXT-005](external-agent-runtime-play.prd.md#req-ext-005)）; O7-REQ-091d6c22-fca5-4284-91dd-2edce9ef440b（[REQ-EXT-006](external-agent-runtime-play.prd.md#req-ext-006)）; O7-REQ-c5c90e09-ae74-4d77-9858-a4769562b01e（[REQ-EXT-007](external-agent-runtime-play.prd.md#req-ext-007)）; O7-REQ-4a8be58c-bcda-4efe-b199-1cf9bd9b3330（[REQ-EXT-008](external-agent-runtime-play.prd.md#req-ext-008)）; O7-REQ-cb69c2a7-f13a-42ea-a929-214fa7ff9d43（[REQ-EXT-009](external-agent-runtime-play.prd.md#req-ext-009)）; O7-REQ-7283b901-ea06-49e3-956d-2bad46b6c89d（[REQ-EXT-010](external-agent-runtime-play.prd.md#req-ext-010)）; O7-REQ-a5bbf6e4-3e71-4d48-9eba-68c50867c95c（[REQ-EXT-011](external-agent-runtime-play.prd.md#req-ext-011)）; O7-REQ-8120dffe-17cc-458a-9c70-8121217e6f7b（[REQ-EXT-012](external-agent-runtime-play.prd.md#req-ext-012)）; O7-REQ-7d6cef7f-9419-49ed-b445-663382383458（[REQ-EXT-013](external-agent-runtime-play.prd.md#req-ext-013)）; O7-REQ-68ffc843-8679-4ad9-8cef-10a239a29c73（[REQ-EXT-014](external-agent-runtime-play.prd.md#req-ext-014)）; O7-REQ-ecbc5765-ec25-4bfe-9aaa-4bbdd0a3064a（[REQ-EXT-015](external-agent-runtime-play.prd.md#req-ext-015)）; O7-REQ-2ede7851-f1c0-4851-8d6b-5da4afcdefcf（[REQ-EXT-016](external-agent-runtime-play.prd.md#req-ext-016)）; O7-REQ-9cb09cbd-3c98-4742-a290-ea98a64ab096（[REQ-EXT-017](external-agent-runtime-play.prd.md#req-ext-017)）; O7-REQ-62007da5-b12a-4b8c-98bb-82ab53a35069（[REQ-COLLAB-001](player-runtime-collaboration.prd.md#req-collab-001)）; O7-REQ-edd52061-73c0-433c-9531-30d86b1db459（[REQ-COLLAB-002](player-runtime-collaboration.prd.md#req-collab-002)）; O7-REQ-b100c55e-5c35-46dc-aaf6-e66c02b323d8（[REQ-COLLAB-003](player-runtime-collaboration.prd.md#req-collab-003)）; O7-REQ-2f463269-c3c0-4da1-95f8-90011c35799a（[REQ-COLLAB-004](player-runtime-collaboration.prd.md#req-collab-004)）; O7-REQ-f5341eef-d8f6-42ae-b7b6-751803abd588（[REQ-COLLAB-005](player-runtime-collaboration.prd.md#req-collab-005)）; O7-REQ-6044cb04-5fbb-4c68-81a6-fc57cfdd608a（[REQ-COLLAB-006](player-runtime-collaboration.prd.md#req-collab-006)）; O7-REQ-8dad5caa-d064-4ac8-8c98-40a702b13685（[REQ-COLLAB-007](player-runtime-collaboration.prd.md#req-collab-007)）

Trace refs: O7-REQ-126d54f5-6d4a-4406-8d75-915c04d5d196（[REQ-EXT-018](external-agent-runtime-play.prd.md#req-ext-018)）；SC-14 同时接收外部 Agent 零额外干预合法自主冷入场与自有/受托关系共存的组合义务。受信任本地冷入场编排与 Codex `L4B` 原生执行子链已落地，但两 Runtime 零额外干预自主冷入场及全协作闭环仍未闭合，不由 prepared-world 或单驱动器局部演练代签根组合完成。

- 功能点：SC-14。
- 系统设计状态：未核实
- 系统设计依据：同 §5.1。
- 实现状态：部分实现
- 实现与验证依据：[两Runtime声明profile](https://github.com/nil-studio/oasis7/blob/e27f4d990bc4d481097c003ff75afc582fd8f65d/doc/world-simulator/llm/external-agent-runtime-adapter.design.md#L71-L79)分别规定Codex app-server和OpenClaw Gateway，但声明不是可复现运行证据；[已交付Skill范围](https://github.com/nil-studio/oasis7/blob/e27f4d990bc4d481097c003ff75afc582fd8f65d/skills/oasis7-play/SKILL.md#L1-L25)只承诺prepared-world普通签名客户端。真实第一方执行链及[实际预算生产接线](https://github.com/nil-studio/oasis7/blob/e27f4d990bc4d481097c003ff75afc582fd8f65d/crates/oasis7_agent_harness/src/native_task_sdk.rs#L65-L99)→[持久物理调用预算](https://github.com/nil-studio/oasis7/blob/e27f4d990bc4d481097c003ff75afc582fd8f65d/crates/oasis7_client_storage/src/native_run_budget.rs#L28-L190)已核，不能替代两个driver。[私有路由分派](https://github.com/nil-studio/oasis7/blob/e27f4d990bc4d481097c003ff75afc582fd8f65d/crates/oasis7_chain_runtime/src/bin/oasis7_chain_runtime/world_service_private_goal.rs#L380-L431)、[共享存储实际schema](https://github.com/nil-studio/oasis7/blob/e27f4d990bc4d481097c003ff75afc582fd8f65d/crates/oasis7_client_api/src/world_service/client_state.rs#L8-L27)与[实际HTTP读面](https://github.com/nil-studio/oasis7/blob/e27f4d990bc4d481097c003ff75afc582fd8f65d/crates/oasis7_viewer_runtime/src/game_read_api.rs#L124-L156)正向显示现有任务控制/私有目标/context/原操作读取范围；client_storage迁移未新增正式报告、问答、审批或跨表面协作身份。（2026-12-20 拆包后代码与 `L4B` 演练证据补充：[`oasis7_game_client/cold_entry.rs`](https://github.com/nil-studio/oasis7/blob/b94d76d8868f4be7e390ebebd1fb10088dd46986/crates/oasis7_game_client/src/cold_entry.rs)、[`oasis7_game_client/cold_entry_login.rs`](https://github.com/nil-studio/oasis7/blob/b94d76d8868f4be7e390ebebd1fb10088dd46986/crates/oasis7_game_client/src/cold_entry_login.rs)、[`oasis7_game_client/cold_entry_run.rs`](https://github.com/nil-studio/oasis7/blob/b94d76d8868f4be7e390ebebd1fb10088dd46986/crates/oasis7_game_client/src/cold_entry_run.rs)、[`oasis7_game_client/runtime_broker.rs`](https://github.com/nil-studio/oasis7/blob/b94d76d8868f4be7e390ebebd1fb10088dd46986/crates/oasis7_game_client/src/runtime_broker.rs)、[`skills/oasis7-play/cold-entry.md`](https://github.com/nil-studio/oasis7/blob/b94d76d8868f4be7e390ebebd1fb10088dd46986/skills/oasis7-play/references/cold-entry.md) 与 [`oasis7_chain_runtime/world_service_private_goal.rs`](https://github.com/nil-studio/oasis7/blob/b94d76d8868f4be7e390ebebd1fb10088dd46986/crates/oasis7_chain_runtime/src/host/world_service_private_goal.rs) 已交付 `trusted-cold-entry/v1` 十阶段本地编排与私有目标路由；[Codex L4B 外部任务原生执行证据][r6]已在真实 `NodeRuntime/TCP` 上跑通独立 Codex subagent `ST-02/ST-04`、高度 `45/53` 目标版本采纳与重复提交幂等去重，[原生启动工业链证据](../../testing/evidence/native-task-starter-chain-2026-10-13/README.md)、[原生排产证据](../../testing/evidence/native-task-production-2026-10-13/README.md)与[原生物流证据](../../testing/evidence/native-task-logistics-2026-10-12/README.md)补充了真实工业动作执行切片；验收方法见[外部 Runtime 冷入场验证](../../testing/manual/external-agent-runtime-contract-validation.manual.md#api-cold-entry)、[目标与恢复协作验证](../../testing/manual/external-agent-runtime-contract-validation.manual.md#collab-goals)与[Agent 自试玩手册](../../testing/manual/agent-runtime-self-playtest.manual.md) `ST-01..07`）。
- 核对日期与基线：2026-12-20 主干 [`b94d76d8`][r3] 拆包源码与 `L4B` 演练证据复核（保留原 2026-10-17 `e27f4d990bc4d481097c003ff75afc582fd8f65d` 静态基线；单驱动器与受信任 CLI 证据不代签当前候选全组合终态 PASS）。
- 剩余范围：尚缺 OpenClaw 驱动器真实运行生命周期证据、OpenClaw 与 Codex 零额外人工介入的完整冷入场 Runtime 生命周期验收（受信任 CLI 工作流不代签自主入场闭环）、尚未实现的 [REQ-COLLAB-004](player-runtime-collaboration.prd.md#req-collab-004)（`question/in_reply_to` 阻塞问答）与 [REQ-COLLAB-005](player-runtime-collaboration.prd.md#req-collab-005)（游戏内审批协作）、原生桌面世界舞台容器，以及满足时限预算的完整首局目标闭环（[AC-EXT-010](external-agent-runtime-play.prd.md#ac-ext-010) 全量）。

<a id="req-agent-default-001"></a>
### REQ-AGENT-DEFAULT-001：既有默认机体与能力目标具有准确状态和来源

Trace ID: O7-REQ-f2da1c09-dedf-4118-b3ab-bce6828abb75

本条将既有 [Agent 默认模块专业目标](../../world-runtime/module/agent-default-modules.prd.md)归入本产品模块：默认机体、七类基础能力、槽位/接口扩容与实体 cargo 的原框架义务继续有效，具体规格、数值、模块职责及后续范围仍由原专业条款维护。适用阶段是该原框架的设计、制作与采用，不把它提升为当前首局、所有入口或发行的已交付能力。

- 要求：玩家与 Agent 使用默认机体或基础能力时，必须能区分机体/槽位存在、模块已安装/已激活和该操作实际可用；数量、容量、来源、权限、成本及失败原因以当前权威事实为准。扩容与实体存取遵循原消耗、所有权和容量规则，成功只产生一次实际变化；拒绝、未知、恢复和回放不能凭空增加物品、槽位、能量或权限。基础能力缺失或受限时，应说明受影响操作及当前合法下一步，不能用 installer 成功或模块名称代替完整能力。
- 范围：原机体/槽位模型、七类默认能力与依赖/降级、实体 cargo 的存入/取出/查询、接口扩容的原子消耗及历史一致性。接口道具制造、交易、回收、奖励来源沿原专业 Non-Goals 保持后续；本条不选择来源机制，也不新增初始赠送。只有具有原合法来源的实体才能参与正式能力验收，测试注入单列为组件范围。
- 系统设计状态：已覆盖
- 系统设计依据：[安装与组合](../../world-runtime/module/agent-default-modules.design.md#adm-install-governance)、[机体与槽位](../../world-runtime/module/agent-default-modules.design.md#adm-body-binding)、[接口扩容](../../world-runtime/module/agent-default-modules.design.md#adm-interface-expansion)、[实体存取](../../world-runtime/module/agent-default-modules.design.md#adm-cargo-flow)、[供电与储能](../../world-runtime/module/agent-default-modules.design.md#adm-power-capability)、[感知](../../world-runtime/module/agent-default-modules.design.md#adm-sensor-capability)、[移动](../../world-runtime/module/agent-default-modules.design.md#adm-mobility-capability)、[记忆](../../world-runtime/module/agent-default-modules.design.md#adm-memory-capability)和[依赖降级](../../world-runtime/module/agent-default-modules.design.md#adm-degradation)逐项承接原框架目标；后续接口道具来源不由本条补定，正式消费者与真实运行另行取证。
- 实现状态：部分实现
- 实现与验证依据：固定源码 `4f6f20ece923c5705e26ef879c2b83e0e637b3f9` 的 [AgentState](../../../crates/oasis7_world_state_records/src/agent_state.rs)、[机体扩容](../../../crates/oasis7_runtime/src/world/body.rs)和[原子事件投影](../../../crates/oasis7_world_state/src/state/core_policy_transition.rs)具有槽位初态、接口库存检查和消费/新增槽位子机制；[cargo 模块](../../../crates/oasis7_builtin_wasm_modules/m1_storage_cargo/src/lib.rs)的事件统计不能证明完整实体存取。此处为静态来源核对，未取得本产品组合运行结果。
- 核对日期与基线：2026-11-05；已合入源码 `4f6f20ece923c5705e26ef879c2b83e0e637b3f9` 与本次文档候选。仅作固定源码及设计关系核对，未运行游戏、模型、真实入口或恢复验收；具体当前机制和目标差距由专业设计逐项说明。
- 剩余范围：原 ADM-1～ADM-4 的完整默认组合、合法初始化布局、有限能力配置/算法、原子库存及失败恢复已有具体设计和独立验收方法；完整七能力、新工件/适配、正式实体所有权/容量存取、真实入口及同候选恢复/玩家反馈仍须实现并验证，容量/性能和平衡初值尚未实测。原 ADM-5 道具来源仍属既有后续范围，在采用前单独完成其决定与实现，不据此推导当前来源或初始赠送。文档、设计初值与安装回归不代签当前可玩性。
- 验收：[AC-AGENT-DEFAULT-001](#ac-agent-default-001)。专业消费者为 Runtime/WASM/Agent/Viewer，QA 沿原层级分别验证组件与正式组合。

<a id="ac-agent-default-001"></a>
### AC-AGENT-DEFAULT-001：能力与实体变化可核对

Trace refs: O7-REQ-f2da1c09-dedf-4118-b3ab-bce6828abb75；声明：[REQ-AGENT-DEFAULT-001](#req-agent-default-001)。

在固定候选、实际机体/模块配置和合法实体来源下，验证可用能力、槽位占用、容量与库存前后值和权威结果一致；扩容只消费一个原合法接口实体并增加一个允许槽位，存取不重复保留两端资产。覆盖超容量、缺物品、无权、模块未生效、拒绝、提交未知、重连与回放，失败不产生部分变化，未知先核原结果，恢复不复活已撤权限或重复消耗/产出。缺来源或实现时保留对应未完成层，不以人工注入或后态 snapshot 往返替代正式来源与事件后缀恢复。完整步骤与独立预期见[专业验收手册](../../world-runtime/module/agent-default-modules.manual.md)。

## 6. Non-Goals

- 不在产品层决定 Viewer 组件、Launcher 协议、provider 或 runtime 实现。
- 不将 mock、software-safe、本地回退或单次截图包装为真实产品闭环。
- 不复制 `world-simulator` 专题 PRD、project 任务或测试步骤。

[aws-url-1]: https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7_provider_tools/src/bin/oasis7_llm_agent_demo/oasis7_llm_agent_demo_runtime.rs#L179-L247
[aws-url-2]: https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_viewer/software_safe_src/pixel_world_host.jsx#L44-L65
[aws-url-3]: https://github.com/nil-studio/oasis7/blob/d0b1a039c2056c2f13703093862582984c7c3601/crates/oasis7_chain_runtime/src/bin/oasis7_chain_runtime/execution_bridge/formal_initial.rs#L182-L215
[aws-url-4]: https://github.com/nil-studio/oasis7/blob/d0b1a039c2056c2f13703093862582984c7c3601/crates/oasis7/src/viewer/runtime_live/support.rs#L435-L458
[aws-url-5]: https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7/src/simulator/llm_agent/behavior_loop.rs#L941-L957
[aws-url-6]: https://github.com/nil-studio/oasis7/blob/97ceafff06d0a76b79eef8e34fc4c49f470ceb05/crates/oasis7/src/simulator/llm_agent/behavior_prompt.rs#L122-L141
[aws-url-7]: https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7/src/viewer/runtime_live/control_blocking.rs#L345-L455
[aws-url-8]: https://github.com/nil-studio/oasis7/blob/3c0a31a6e9d1e7b8633e3bcfcb11b89ebfcddbe9/crates/oasis7_viewer/software_safe_src/viewer_feedback_module.js#L332-L380
[aws-url-9]: ../../world-simulator/scenario/unified-world-seed-fragment-runtime.prd.md#5-acceptance-criteria
[aws-url-11]: ../../world-simulator/llm/decision-provider-contract.prd.md#builtin-input-integrity

[r1]: https://github.com/nil-studio/oasis7/blob/453132a1fe460a76aab3ebf2133ba15e7c50b240/crates/oasis7_chain_runtime/src/host/execution_bridge/formal_initial.rs
[r2]: https://github.com/nil-studio/oasis7/blob/453132a1fe460a76aab3ebf2133ba15e7c50b240/Cargo.toml
[r3]: https://github.com/nil-studio/oasis7/blob/b94d76d8868f4be7e390ebebd1fb10088dd46986/Cargo.toml
[r4]: ../../testing/evidence/public-testnet-claims-boundary-review-2026-07-06.md
[r5]: ../../testing/evidence/provider-agent-dual-mode-recertification-evidence-2026-04-07.md
[r6]: ../../testing/evidence/external-task-native-execution-2026-10-12/README.md
[r7]: ../../world-simulator/llm/decision-provider-contract.prd.md#builtin-parameter-consistency
