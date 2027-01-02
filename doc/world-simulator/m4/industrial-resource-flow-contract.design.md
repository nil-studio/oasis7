# M4 工业资源流转合同设计

- 对应需求文档: `doc/world-simulator/m4/industrial-resource-flow-contract.prd.md`
- 当前任务状态与历史变更：GitHub task issue evidence 与 Git history。

<a id="1-设计定位"></a>
## 1. 目标与设计定位

将工业生产、材料账本与物流、电力 owner 归属收敛为一个可下钻的 M4 专业入口；它只整理现行合同，不改变 runtime、WASM、Viewer 或玩法行为。

## 2. 设计结构

- 工业规则层：Recipe/Product/Factory 模块与工厂状态。
- 资源流转层：多账本、调运约束、在途结算与兼容。
- 方案经济层：按同一 root/revision 对齐 planned/admissible/committed/actual 成本、损耗、产出价值与终端结算，不替代价格或数值平衡权威。
- 电力归属层：owner-held electricity、辐射电厂、Location pool 与储能路径下线。
- 可读性债务层：保留 GitHub #2166 quote 缺口，避免把历史设计文本误读为已实现 UI/ABI。
- 追溯层：completed source triplets 由 Git history 与 GitHub task evidence 追溯。

### 2.1 需求承接与分配表

| 上游 requirement / professional acceptance（path#fragment） | 具体 obligation 与适用条件 | 本设计条款（path#anchor） | 外部 owner / dependency | 未覆盖范围 |
| --- | --- | --- | --- | --- |
| [工业报价账本语义][r1] Trace refs: O7-REQ-b99516b0-4b36-4aa1-84e4-efc07837cd95; O7-REQ-9a0630f6-b261-420b-85a1-1dd426cf3b48 | 精炼净变化、逐种缺口、实际消费账本、转移失败无部分效果与物流解释分别成立。 | [报价计算与消费者][r2] | Simulator/Runtime 领域计算、Viewer/Agent 消费者与 QA 独立验收。 | 不改资源种类、规则数值、ABI、供给政策或宣称实现通过。 |
| [REQ-WR-IA-001][r3] Trace refs: O7-REQ-e3193bfb-799b-4a55-bb9d-c7fa59e90185 | 未提交预览可解释，pending 不冒充领域承诺；只有当前支持且 fresh revalidation 通过的动作可提交。 本行产品关联限定为仅意图 pending 不冒充世界/领域承诺的适用部分；原完整阶段范围仍见[跨资源承诺阶段][r4]，其余义务不由本子项代签。 | [报价计算与消费者][r2] | Runtime 颁发权威 identity/outcome，产品拥有玩家阶段语义。 | 不自行生成 root/revision 或扩展完整工业执行系统。 |
| [REQ-FIRST-INDUSTRIAL-005][r5] Trace refs: O7-REQ-9a0630f6-b261-420b-85a1-1dd426cf3b48 | 未提交预览可解释，pending 不冒充领域承诺；只有当前支持且 fresh revalidation 通过的动作可提交。 本行产品关联限定为仅首局报价后 fresh 重验及重复无副作用的适用部分；原完整阶段范围仍见[跨资源承诺阶段][r4]，其余义务不由本子项代签。 | [报价计算与消费者][r2] | Runtime 颁发权威 identity/outcome，产品拥有玩家阶段语义。 | 不自行生成 root/revision 或扩展完整工业执行系统。 |
| [REQ-FIRST-INDUSTRIAL-002][r6] Trace refs: O7-REQ-b99516b0-4b36-4aa1-84e4-efc07837cd95 | 同参数预览/提交与实际消费口径属于同一工业因果链。 | [方案绑定](#starter-quote-submit-binding) | gameplay 参数；M4 报价；Runtime settlement；Viewer/Agent 消费。 | 不新建 Plan/receipt 协议，不开放未接线动作。 |
| [REQ-FIRST-INDUSTRIAL-005][r5] Trace refs: O7-REQ-9a0630f6-b261-420b-85a1-1dd426cf3b48 | 方案适用性与查询身份分开，事实漂移和迟到响应不替换当前方案。 | [方案绑定](#starter-quote-submit-binding) | M4 报价；Runtime 重验；Viewer/Agent 查询关联。 | 不用客户端估算或旧 allowed 代替当前准入。 |
| [REQ-FIRST-INDUSTRIAL-005][r5] Trace refs: O7-REQ-9a0630f6-b261-420b-85a1-1dd426cf3b48 | 结果未知保留原请求核对，重试、回放和换向不复制或误归因既有结果。 | [恢复映射](#request-outcome-observation-separation) | Runtime identity/settlement；Viewer/Agent 恢复。 | 不从缺回执推导未生效，不新增恢复权限。 |
| [报价余额与运行保障分离][r7] Trace refs: O7-REQ-84a63552-d68d-48eb-80dc-23cff7531242 | `ScheduleRecipe` 报价的 `electricity_after` 资源账本余额与 Agent idle battery `runway_*_ticks` 分离，统一输出 `low / elevated` 与 `schedule_now / restore_power_before_scheduling`。 | [电力风险投影](#quote-power-risk-projection) | Simulator/Runtime 报价与 Viewer/Agent 同义投影；QA 独立验收。 | 仅承接配方排产报价子范围；非排产类跨资源报价与完整恢复路径另由上游承接。 |
| [合法执行单位与 partial recipe][r8] Trace refs: O7-REQ-baa1e6b2-1a46-47a3-b75c-a0e9cf8b154c | 当前可证明的主/副产物单 stack 超限在 quote/admission 拒绝，首个 sink/slot 前重验。 | [已知超限准入](#known-product-stack-admission) | M4/Product authority 提供限制与版本；Runtime 准入/完成验证；Viewer/Agent 同义投影。 | 不实现任意 validator 预言、自动拆分或保证未来结算。 |
| [REQ-FIRST-INDUSTRIAL-002][r6] Trace refs: O7-REQ-b99516b0-4b36-4aa1-84e4-efc07837cd95 | 目标系统合同为同站点共址账本提供零距离原子 `direct_handoff`（豁免全局在途槽与距离损耗）并收敛下游差额预置，同时将 `m4_factory_miner_mk1` 与 `PowerPlant` 输出严格归入 `owner Electricity`。 | [共址直交与发电自持环](#m4-colocated-direct-handoff-and-power-loop) | M4/Runtime 账本转移与设施激活结算；Simulator/Viewer 同义报价。 | 已实现待同候选 L4/L5 组合验收（#9835 `3801f568`、#9837 `ecfcf94e` 已合入 `main`）；不跨 `Agent battery` 或 `M1 storage` 串账，不改变 `production_only` 首产物完成判定。 |
| [REQ-WR-PE-001][r9] Trace refs: O7-REQ-d2b0b0b0-51b3-4dc6-a6a5-de4c1a3ac4f3 | 目标系统合同定义 `MountedCapabilitySlot` 显式挂载/退役状态机与工厂 `output_ledger` 有界容器背压及清运/炉渣回填双转移守恒。 | [产物挂载与输出背压](#m4-item-capability-and-output-backpressure) | M4/Runtime `WorldState` 槽位与容量校验；WASM/native 排产准入。 | 已实现待同候选 L4/L5 组合验收（#9839 `68fc13ec` 已合入 `main`）；库存持有无被动修正，禁止静默销毁副产物。 |
| [REQ-FIRST-BRANCH-001][r10] Trace refs: O7-REQ-4c622b94-22bd-4559-9595-6b134bdc00b1 | 目标系统合同在 `RecipeExecutionPlan` 与 `builtin_recipe_quote` 同源冻结 `effective_duration_ticks = div_ceil(b, K)` 及 `durability_ppm` 确定性电耗/槽位台阶。 | [批次工期与耐久台阶](#m4-batch-duration-and-durability-thresholds) | M4 配方计划与 `MaintainFactory` 状态转换；Runtime quote/submit 共用校验。 | 已实现待同候选 L4/L5 组合验收（#9836 `bfca99aa` 已合入 `main`）；历史已启动 job 按原冻结计划回放，不重算旧事件。 |
| [REQ-WR-MW-002][r11] Trace refs: O7-REQ-5d55db85-0a00-4354-af2a-37c9f8d5b182 | 目标系统合同定义碎片材质辐射折旧/产率表、绑定 `ChunkCoord`/`EdgeId` 与 `lead_ticks` 的 `CrisisInstanceV2`，以及站点 `EscrowBeaconSlot` 单次原子撮合与撤单释放。 | [空间危机预警与托管信标](#m4-spatial-hazard-and-escrow-beacon) | Simulator 场景物理参数；Runtime 危机生命周期与托管子账本 CAS。 | 代码已合入 `main`（#9840），待同候选 L4/L5 组合验收；不构成通用双边订单簿或强制参战暴露。 |
| [REQ-WR-MW-002][r11] Trace refs: O7-REQ-5d55db85-0a00-4354-af2a-37c9f8d5b182 | 定义世界种子确定性派生的深层隐藏矿袋/残骸槽位、只读报价防剧透掩码与挂载 `SensorPack` / 累计采矿阈值单次 CAS 揭晓结算。 | [深层地质迷雾与信标救援回响](#m4-deterministic-subsurface-discovery-and-beacon-echo) | Simulator 种子地质生成；M4/Runtime 防剧透报价与单事务揭晓入账。 | 代码与双入口切流已合入（`#10658`、`#10723`），待 L4/L5 体验验收；报价阶段零隐藏档位泄漏，回放幂等零双领。 |
| [REQ-WR-GR-001][r16] Trace refs: O7-REQ-d34e2dec-9ad4-44a8-9ba7-7931956e39b8 | 在 `SiteBeaconFulfilled` 与 `micro_depot` 服务结算时派生只读 `AsyncReliefEchoV1` 救援语境摘要（关联活跃/预警危机与累计独立服务次数，裁剪对手方私有账本）。 | [深层地质迷雾与信标救援回响](#m4-deterministic-subsurface-discovery-and-beacon-echo) | Runtime 托管信标/微仓结算与 `oasis7_world_gameplay_projection` 受众裁剪。 | 代码与双入口切流已合入（`#10705`、`#10725`），待 L4/L5 体验验收；不暴露 taker 私有余额、未公开目标或后续路线。 |
| [REQ-WR-MW-005][r17] Trace refs: O7-REQ-65c69f9e-3752-4b41-b2de-ed99092994e5; O7-REQ-5d55db85-0a00-4354-af2a-37c9f8d5b182 | 规则版本门控下激活 `SensorPack` 有限勘探次数与初级辐射电厂基础折旧，补齐 `extract_silicate_ore`、`water_ice_fuel` 低温冷却剂、`resin_precursor` 树脂合成及 `hardware_part` 组装维护守恒配方。 | [材料三角、装备磨损与风暴红利](#m4-midgame-material-triangle-wear-and-storm-upside) | M4 配方目录与挂载槽位状态机；Runtime 折旧与排产守恒校验。 | 代码与宿主切流已合入（`#10916`、`#10946`），待 `#11048` L4B/L5 体验验收；`LegacyDisabled` 保持 `u32::MAX` 零回放漂移，不引入凭空产出或非守恒销毁。 |
| [REQ-WR-FI-002][r18] Trace refs: O7-REQ-066843dd-9e40-4148-8933-d369d16b55a2; O7-REQ-23640893-de22-4940-9b25-ed08c9ab0f7e | 在启用动态风暴规则的 Tick 尾端按 `(world_seed, chunk_coord, epoch)` 纯函数周期注册 `CrisisInstanceV2`，由 `SensorPack` 控制预警可见性而屏蔽未来种子，并在 `Resolved` 边界单次刷新有期限浅层富矿露头机会。 | [材料三角、装备磨损与风暴红利](#m4-midgame-material-triangle-wear-and-storm-upside) | Runtime 空间危机导演与防剧透地质状态机；Viewer/API 预警投影。 | 代码与宿主切流已合入（`#10918`、`#10948`），待 `#11048` L4B/L5 体验验收；未启用规则下零危机自动注入，不泄漏未进入预警窗的未来风暴序列。 |
| [REQ-WR-ES-001][r19] Trace refs: O7-REQ-918d9050-5f73-40ad-b9d4-aba87233bdd1; O7-REQ-18fe18ca-4920-4fe0-aad3-69b5fc7b80a7; O7-REQ-c17942de-f8ae-44fe-8525-88560dccf0a3 | 区分常态信标交割与风暴活跃窗口内的紧急保供信标履约：基于冻结快照确定性结算风暴期紧急补给证据并在风暴 `Resolved` 后自动退出例外窗口、不迁移待决挂单。 | [材料三角、装备磨损与风暴红利](#m4-midgame-material-triangle-wear-and-storm-upside) | Runtime 托管信标与危机窗口联检；投影与声望证据记录。 | 代码与宿主切流已合入（`#10918`、`#10948`），待 `#11048` L4B/L5 体验验收；风暴退出不没收或自动改价未成交托管资产。 |
| [REQ-WR-MW-005][r17] Trace refs: O7-REQ-b99516b0-4b36-4aa1-84e4-efc07837cd95; O7-REQ-5d55db85-0a00-4354-af2a-37c9f8d5b182; O7-REQ-65c69f9e-3752-4b41-b2de-ed99092994e5 | 零字节改动四条指纹红线与既有 `maintenance_sink` 全路径扣减语义，经 `builtin_or_progression_recipe_plan` 补齐 3 项冶炼炉建材自产、6 项副产物单输入清仓回炉、2 项 Phase 3 前置配方常驻下放、`motor_mk1` 瓶颈标签修正及 13 项 `MaterialProfileV1`。 | [建材自产、废料回炉与门控对齐](#m4-construction-self-production-scrap-recycling-and-phase3-gate-alignment) | `oasis7_agent_api` 静态推进目录；`oasis7_world_state` / `oasis7_runtime` 默认 Profile 目录；`oasis7_world_service` / `oasis7_runtime_world_host` / `oasis7_simulator` 基线硅脉预置。 | 代码与基线切流已合入 `main`（`#11857` `695ad34` 及 `#11829` 终态切流 PR），待 `#11048` L4B/L5 组合验收；存量 `World::new()` 回放哈希、Hot/Paged/Viewer 维护扣费同义性与 `ordinary_starter_offer_digest` 保持 100% 零漂移。 |

## 3. 关键接口 / 入口

- `BuildFactory`、`ScheduleRecipe`、`TransferMaterial`、`ProductValidated`。
- `factory.power.radiation.mk1`、`PowerPlant` 与 owner electricity 入账。
- `MaterialLedgerId`、在途材料事件、模块请求兼容字段。
- `doc/game/gameplay/gameplay-top-level-design.prd.md` 的玩家可读性合同和 GitHub #2166 债务路由。

## 4. 约束与边界

- 不重引 `PowerStorage`、`DrawPower`、`StorePower` 或 Location electricity pool。
- 不从 completed documentation 推断当前 quote、Viewer、LLM/provider、ABI 或 release readiness。
- 不重平衡规则；具体顺序、字段、hash/manifest 与回放语义仍由 runtime/ABI canonical authority 拥有。
- 不把预览、生产 receipt 或客户端估算当作终端价值；成本/价值归因只沿 M4、Recipe/Factory 与 runtime 的既有 receipt/lineage 组合表达。

<a id="5-设计演进计划"></a>
## 5. 设计演进与未决边界

先由专业实现分别收口 quote/readability、兼容与验证，再由对应 owner 更新当前结论；本专题只提供稳定的文档入口与边界。

<a id="industrial-quote-calculation-design"></a>
## 6. 现有报价的领域计算与消费者合同

本节承接 [PRD 的账本与净缺口条款][r1]，只定义待修正或验证的领域映射，不把文档修订当作实现通过。Simulator WorldKernel 与 Runtime World 各从自己的当前权威状态计算；消费者不另算一套“可执行性”。

<a id="quote-power-risk-projection"></a>
### 配方排产报价的电力风险投影

Trace refs: O7-REQ-84a63552-d68d-48eb-80dc-23cff7531242；承接[报价余额与运行保障分离][r7]。

`ScheduleRecipe` 的 `electricity_after` 是当次资源账本余额；`runway_before_ticks / runway_after_ticks` 来自 Agent idle battery，排产本身不扣 battery。消费者保持两者分离及只读报价声明，不从余额推断运行安全。kernel 的 `continue_production_risk=low` 显示低电力风险，`elevated` 显示风险升高并保留警示；后者合并 critical/shutdown，消费者不得擅自细分。`recommended_pre_step=schedule_now` 表示可安排生产，`restore_power_before_scheduling` 表示先恢复电力再排产；中英文保持同义。未知 risk/pre-step 保留待确认和重新请求预估的保守提示，不默认为安全，也不自动排产。UI 与视觉 fixture 使用这两组实际 producer 词表，并覆盖未知值回退；fixture 验证不代替真实 Runtime 或游戏试玩。

### 6.1 Simulator 精炼净变化

对同一个 owner、snapshot 与 BuildFactory 目标，令 `D` 为动作前可用于建厂的 Data、`M` 为精炼投入、`H` 为按现有公式得到的产出、`B` 为该目标的 Data 成本。先验证精炼原有 amount、owner、电力、最小产出和溢出条件，再只读计算：

```text
data_before = D
data_after = D - M + H
shortfall_before = max(B - data_before, 0)
shortfall_after = max(B - data_after, 0)
```

before 不能使用 `D-M`，after 不能从已经截零的 before 只减 gross H。`partial_progress` 要求 `0 < shortfall_after < shortfall_before`；`enough_to_advance` 要求原缺口为正且本次消除该缺口。

当前 `EconomyConfig::sanitized` 的产率上限及 `compute_refine_compound_outputs` 保证合法输入的 `H <= M`，因此 `data_after <= D`；这两种目标进展分类在当前共享 Data 模型不可达，不能要求其正例或为凑正例改变产率/资源种类。

合法转换成功与改善建厂前置分别验收，无改善或恶化走 `poor_power_tradeoff` 并解释净损失。`recommended_refine_amount` 用同一净效果评估，没有有益的合法精炼量时推荐暂缓，不生成 amount=0 的非法精炼动作。保留现有公式和字段名，不重建独立 compound/hardware ResourceKind。

回归从同一合法 snapshot 分叉，以真实 BuildFactory 可负担性核对 before/after；2500 Data、50 Electricity 的默认反例应显示 `0 -> 3`，不再把 5→3 作为预期。合法转换成功须验证净 Data 不增加、缺口不缩小与分类/推荐一致；低电力、最小产出、overflow、已有目标资源与只读不改变世界继续独立验证。

### 6.2 Runtime 材料缺口与消费账本

`market_quote_decision_preview` 消费规范化、按当前材料同一性聚合的需求；每个 kind 先得到 `max(requested - selected_available, 0)`，再进行有溢出保护的总和。独立行情仍按现行 `build_material_market_quotes` 比较 local/world 来源；具体 `ScheduleRecipe` 的缺口与 allowed 则必须使用其实际消费账本，不能把市场覆盖判断当作排产准入。signed `saturating_sub` 仅防溢出，不能替代逐项截零。

报价若用于 ScheduleRecipe，preferred consume ledger 必须与该 factory/recipe 实际 input ledger 一致。当前直接和 module-backed 新提交均从 factory input ledger 扣料；Agent 只表示发起主体时，不能用其余额代替 factory 库存，world ledger 有料也不能绕过该准入。

工厂短缺时 `submission_allowed=false`，world cover 只支持提示受支持的显式补料；材料实际入厂后重新报价与校验，不能通过 `submit_with_world_supply` 隐式补料或切换消费账本。独立市场查询须明示账本与条件边界。

DTO 从同一排产结果生成 contributions、total shortfall、allowed 与 recommendation，Viewer/Agent 在报价到达时读取这份结果，不等额外 snapshot 才展示，也不重算不同账本的短缺；此处是报价修正目标，不宣称现有消费者已满足。

Focused fixtures 分别覆盖本地富余、世界富余、一盈一缺、精确覆盖、普通短缺、重复材料聚合；所有分项/总量非负，盈余不抵销短缺，allowed 与推荐一致。另以 Agent/factory 余额不同及 factory 短缺/world 富余的反例证明实际消费 ledger：补料前排产拒绝且两边库存不变，受支持的显式补料实际入厂后才可重报价、校验并提交。quote 调用不得产生 sink、hold 或世界更新。UI 到达即刷新需 consumer 自己的独立测试，内核通过不能代签。

### 6.3 转移与物流解释

Simulator `TransferResource` 在源扣减前完成 from/to 支持的 ResourceKind、owner、共址、余额与目标入账检查；Location Electricity 提前结构化拒绝。源/目标变化作为同一转移结果发布，后续失败不能留下半转移；自转移不使用两个独立快照相互覆盖。通过公开正数提交验证 Agent→Location 拒绝、原源余额不变、没有 ResourceTransferred，再检查合法 Agent→Agent Electricity、Data、自转移和余额不足。保留既有事件/历史兼容，不改变 ActionRejected 的资源无效果语义。

Runtime 物流 quote 的 path binding 与可执行性分开投影：空 binding 的合法 direct/unbound 路径显示中性“无需已绑定路径”等同义说明，真正 route unavailable 才显示阻塞。priority reason 按 producer 的 route/material/explicit/keyword 分类独立解释；无法提交时不展示无条件 ETA。分别验证合法 direct、真实 unavailable、各 reason 和旧零距离 lane，消费者不得自己新增 route、blocker projection 或默认执行动作。

### 6.4 预览到承诺的关联

首次预览用 candidate/config/snapshot 标识比较对象；新 root/revision 仅在 Runtime 权威 accepted outcome 颁发后进入承诺和 actual 对账。重读已有 operation 时可引用其已颁发 root，不能因第一次预览没有 root 而拒绝解释，也不能为通过预览自行构造 root。请求入队/pending、领域承诺和 receipt-backed settlement 服从[产品阶段合同][r4]。blocked/unknown 候选保留无副作用预览及缺失事实；只有当前支持且 fresh revalidation 通过的动作才可提交。

文档验收检查上述公式、账本与阶段在 PRD/design/消费者说明一致，并运行 `./scripts/doc-governance-check.sh`。未来实现验收复用上述有区分力的离线 fixtures，按实际消费者补 UI/Agent 证据；本节不要求把后续完整工业系统实现作为这次文档交付条件。

<a id="starter-quote-submit-binding"></a>
### 6.5 当前工业方案的预览、提交与实际结果

本节承接首局 [REQ-FIRST-INDUSTRIAL-002][r6]、[005][r5] 及 [AC-FIRST-INDUSTRIAL-003](../../product/world-rules-core-gameplay/first-session-and-continuation.prd.md#ac-first-industrial-003)。它复用本节的领域报价和 Runtime 既有 identity/receipt，不新增全局 Plan 协议、客户端世界写权或另一份成本计算。

```text
当前目标与对象 → 规范动作参数 → 权威只读预览 → 同参数提交并重验
                                      ↓
                         原请求权威结果 → 实际账本与结算
```

| 数据或身份 | 唯一来源与消费责任 | 不得混用 |
| --- | --- | --- |
| 方案内容 | gameplay 规范动作与合法 factory/recipe/batches；Viewer/Agent 展示和提交同一组参数 | 可编辑查询表单不自动配置固定 CTA；不能在提交时替换批量、对象或消费 ledger |
| 查询归属 | 现有 quote 请求关联及对应 candidate/config/snapshot；若缺关联能力，由现有 transport 补最小请求关联 | 相同参数可有多次查询；后到不等于更新，方案内容不是查询 request identity |
| 材料成本与可用量 | Recipe/Factory 的实际需求和有效 factory input ledger，经领域计算产生 contributions/shortfall/allowed | 不用 Agent/world 余额冒充工厂输入，不用其他种类盈余抵销缺口 |
| 电力与预计产出 | 同一领域排产校验/报价提供需求、限制和预计产物；缺失时保留 unknown | UI 不照配方常量补算，更不能将预计产出视为实际入账或收益 |
| 提交与成果归属 | Runtime 原请求 identity/digest、权威 outcome 与对应 action/job/领域 receipt | 查询身份、candidate、player-facing feedback ID、canonical intent 和 settlement ID 不能互换 |

固定方案的参数由现有动作构造入口统一提供给预览与提交，避免两处各自维护常量。服务端会自动选择工厂时，预览复用同一解析规则；不能取列表第一个、用显示名称猜测或另外维护无校验的跨端映射。开放编辑前必须证明编辑值进入同一提交路径和后继预算核对；未接入的编辑维持独立查询语义。submit 在当前 authority 上重验原参数；影响成本、权限、完成边界或目标的变化返回重评/明确拒绝，不自动执行替代方案。

**失效与在途分离。** 参数或对象变化使旧方案报价不再可提交；snapshot 变化使适用性需要复核，但不等于查询从未发出。消费者必须保留原查询归属并把响应标为待复核，或显式将该 attempt 标为已废弃并提供重新查询；不能只清空 quote、置 idle 后无声丢弃仍在途结果。迟到响应只更新它所属且仍被允许展示的上下文，不能覆盖较新的方案/查询；权限失效优先脱敏，保留请求身份不等于保留无权读取的数据。合法响应到达即更新对应预览，不等待另一次 world snapshot 才展示。

**成本与结算对照。** 以同一方案的已发布预览、实际提交参数和原请求结果核对有效消费账本、实际扣减、产物与电力。accepted/scheduled 只证明自身阶段，生产成功按领域 receipt；差异必须指出来自哪个实际执行范围或权威状态变化，不由 UI 强行对齐预期。quote 缺少有效 consume/consume ledger 等字段时，先复用同方案已发布的权威预览；确需扩展只读 DTO 才增加最小兼容字段，并定义旧消费者的 unknown。具有独立 delegation 前提的 native quote 不能被 Viewer 借用来取得额外授权。首产物、稳定能力、Assembler 建成及交付仍独立判定。只有归属精确匹配时成果可解释为本次玩家选择的后果；已证明但未能精确归因的 owner 成果仍可展示为归属成果，不串到新意图。

<a id="request-outcome-observation-separation"></a>
### 6.6 工业请求的未知结果与恢复映射

本节在工业链中应用 [Runtime DES-WR-IA-001](../../world-runtime/runtime/indirect-control-agency-execution-and-continuation.design.md#des-wr-ia-001)、[006](../../world-runtime/runtime/indirect-control-agency-execution-and-continuation.design.md#des-wr-ia-006) 和 [007](../../world-runtime/runtime/indirect-control-agency-execution-and-continuation.design.md#des-wr-ia-007)；请求身份、持久化、授权与领域结算的 authority 仍由原设计拥有，不新增三套玩家状态机。

| 需要分别核对的事实 | 可以证明什么 | 不能据此推导什么 |
| --- | --- | --- |
| 请求处理 | 原请求已收到、接受、拒绝或仍待核对 | 接受或排队不等于工厂开工，更不等于产物已结算 |
| 世界执行与结算 | 明确范围内的动作应用、扣减、生产或结算事实 | 部分 receipt 不证明整个目标完成；排产应用不等于首产物结算 |
| 观察完整性 | 当前结果是否新鲜、完整并适用于同一请求/对象 | 断连、超时、缺回执或陈旧快照不证明世界未生效 |

缺少适用权威证据时显示结果尚未确认；只有权威拒绝或其他明确无效果结果才能标记对应范围未生效。关闭界面、停止后续委托或换目标不取消已提交动作；取消本身也需要其权威结果。先按原请求 identity/digest 核对已有 disposition，精确幂等重试只读原结果或按既有合同安全处理，参数不同不得沿同一身份重做。若原请求核对或安全重试入口不受支持，显示限制而非假恢复按钮。

已结算范围保留原 owner/intent/action/job/receipt 因果，未结算范围按当前授权和前置条件决定继续、重评或终止；当前权限决定可读范围与新执行资格，不追溯改写历史结果。刷新到新 snapshot 不是核对原请求。换向后旧结果迟到仍归原目标，不能用“最近结果”覆盖新意图，也不能重复扣料、产出、里程碑或庆祝。自然离场与回访读取这些已有事实，不由客户端生成离线收益或复活旧授权。

<a id="known-product-stack-admission"></a>
### 6.7 已知产物 stack 超限的报价与准入（目标，未实现）

Trace refs: O7-REQ-baa1e6b2-1a46-47a3-b75c-a0e9cf8b154c；承接[合法执行单位][r8]在 SC-21 中的已知超限子范围。

- 检查对象是实际 `RecipeExecutionPlan.produce` 与 `byproducts` 的**每个输出 stack**，不是累计库存、仓储容量，也不将同 kind 的多个合法 stack 擅自合并。零/负量、溢出、配方与其他准入检查继续适用；本轮不改变配比或引入自动 stack splitting、自动减批。
- 限制必须来自当前有效、实际适用于该 kind 的 product validator 的可信规则/版本绑定。内置常量或 material profile 仅在能证明与该 active validator 的实际规则一致时可用；模块名称、目录提示、旧缓存、其他版本或同 kind 默认值均不足。只对可证明的限制作确定拒绝，缺 validator、任意自定义逻辑或无法证明规则的情况保留“该项未验证”的边界和原有执行/完成验证路径，不全局 fail closed 或谎称安全。
- 当前内置规则的无副作用接线采用审核过的 `(product kind, module ID, exact WASM SHA-256, stack_limit)` 代码事实表：按完成路径相同的选择器解析当前 active manifest，仅精确代码摘要匹配时使用该限制。它不从可变 profile、模块名、version 或更新后的发行清单推导信任；相同名字的新代码必须另行核验，否则该限制为未知。现有 `ProductModuleSpec` 仅是 DTO，并未在激活注册表保存可信限制，故本接线不引入平行可变治理配置或执行任意 WASM。普通准入回归覆盖选择与漂移；真实标准 validator 回归核对每种已知代码的上限及 `limit+1`，既有完成阶段仍使用实际模块裁决。
- 当前 [`builtin_recipe_quote`](../../../crates/oasis7_runtime/src/domains/industrial/recipe_quote.rs) 走克隆 World 的 `action_to_event`，不拥有 sandbox；本合同不要求报价任意执行 WASM，也不将有副作用的 validator 调用改称只读。实现应共用无副作用的有界检查，绑定实际选择的规则身份、版本与计划；若现有接口无法提供可信限制，先补专业 authority 接线，不凭 DTO 推断验证成功。
- 报价解释超限产物、请求数量、适用上限及可重报的方向；提交必须重新解析当时 active validator/规则并检查同一计划。已知超限在 `RecipeStarted` 及其材料/电力 sink、执行 slot 占用前拒绝；不得先扣后补偿、先建 job 再让其阻塞。报价/提交共用判断不等于报价保留版本；规则漂移后按当前事实拒绝或重新报价。经 native 或 module 排产进入同一生产路径时均须覆盖，不用客户端批数裁剪替代权威准入。
- 已准入任务到期取得的 validator 决定是绑定原 job/output 的 Runtime 内部结果，不是 Agent 新发起的 `ValidateProduct` 命令。内部结果继续核对请求 Agent 存在、module/product/stack/limit 与实际决定，并沿原 receipt/attempt 事务投递；不能因原 Agent 具有 native grant 就要求结果再绑定另一份 delegated action，或把有效决定变成新的权限拒绝并造成损失。外部 `ValidateProduct` / `ValidateProductWithModule` 仍经过原有身份、委托与动作准入；内部结果不扩大这些外部权限，也不重收原排产预算。
- 到期逐 stack 的 product validation、attempt/receipt、`FactoryProductionBlocked` 与 settlement 仍保留：其他谓词、运行中规则变化或未来状态可能使已接受任务失败，预检不是最终 validation receipt。未安装适用 validator 的 native 路径不套用示例上限；既有 blocked/WIP 继续原处置，不自动拆分、退款、重启或生成产物。
- 迁移仅作用于启用新准入规则后的新提交；历史 `RecipeStarted`、input/power sink、validation receipt 与 blocked 事件保持原义。恢复/replay 重建原任务和结果，不用当前上限重判历史准入、不重新运行 validator 或复制 sink/产物。实现若需新规则元数据/版本，须沿既有治理激活与历史版本合同接入；本文不新增 schema 或热替换已安装 artifact 的授权。

验证目标（尚未执行）：在资源充分且安装匹配内置铁 validator 的压力初态下，166 批对应 498 铁，不因 500 单 stack 上限拒绝；167 批对应 501 铁，quote 与实际 submit 均拒绝，input/power/slot/job 无新增变化。498 正例仍须满足所有其他主/副产物规则。

另测副产物独立超限、恰好等于上限、同 kind 多个 stack、不适用/缺失/自定义 validator、报价后版本漂移、模块与 native 排产入口；比较拒绝审计与业务无变化，不要求整个 tick 静止。成功任务仍完成一次验证/结算；旧 WIP/blocked 的 snapshot restore/replay 不重新准入或补偿。Viewer/API/Agent 应表达同一 blocker 和未知边界。

<a id="m4-colocated-direct-handoff-and-power-loop"></a>
### 6.8 共址零距离 `direct_handoff` 与采矿发电自持环系统合同（代码已合入，待 L4/L5 组合验收）

Trace refs: O7-REQ-b99516b0-4b36-4aa1-84e4-efc07837cd95; O7-REQ-757636b1-c9e9-4e7a-97d1-460de105daf3；承接 [REQ-FIRST-INDUSTRIAL-002][r6]、[REQ-FIRST-INDUSTRIAL-008](../../product/world-rules-core-gameplay/first-session-and-continuation.prd.md#req-first-industrial-008)，接收 gameplay [`§7.9.1`](../../game/gameplay/gameplay-top-level-design.design.md#starter-causal-ledger-and-energy-loop)。

1. **共址零距离 `direct_handoff` 数据与原子准入**：
   - **判定谓词**：当 `TransferMaterial` 的 `from_ledger` 与 `to_ledger` 归属同一有效 owner/受权操作域，且解析到同一权威空间锚点（`resolve_site_location(from_ledger) == resolve_site_location(to_ledger)`，`distance_km == 0`）时，路由进入 `HandoffMode::DirectColocated`；跨站点或坐标未知继续走既有在途物流路径。
   - **容量与损耗豁免边界**：`DirectColocated` 不占用全局 `max_pending_transits = 2` 在途槽、不分配 `MaterialTransitJob`、不计距离 `bps/km` 损耗；但仍须通过源账本可用余额、目标账本 stack/容器上限、操作主体 `CapabilityGrantV2` 权限及 request digest 幂等校验。
   - **单事务状态写入**：校验通过后在同一 `ExecutionTransaction` 内执行 `source_available -= qty`、`target_available += qty`，并写出携带 `handoff_mode: DirectColocated` 与 `site_id` 的 `MaterialTransferred` 领域 receipt；任一前置失败保持双侧账本零变化，无半转移中间态。
   - **首局差额账本收敛**：在启用新 starter profile 的候选世界中，`builder` 与 `site-assembler` 初始铁锭按 `site-smelter` 首产输出留出 `3..=6` 单位正向缺口，使 `Assembler` 建造或首批 `gear` 排产必须消费经 `DirectColocated` 过账的首炉 `iron_ingot`；`production_only` 首产物完成判定仍固定为匹配 `recipe.smelter.iron_ingot` 的首笔正向生产结算 receipt。
2. **采矿与发电接入 `owner Electricity` 的单边界守恒**：
   - 将内置 `m4_factory_miner_mk1` 与 `PowerPlant`（`factory.power.radiation.mk1` 或碳燃料热电 profile）纳入可渐进解锁的工业目录；矿机产出按站点绑定的碎片矿源账本与输入电力结算。
   - 发电产出仅在 `BuildFactory` 合同唯一声明的激活/周期结算切点向对应 `owner Electricity` 账本执行 checked 累加；严禁写入 `Simulator Agent idle battery` 或已下线的 `Location electricity pool / PowerStorage`，保持三类能源域在 `WorldState` 类型层物理隔离。

<a id="m4-item-capability-and-output-backpressure"></a>
### 6.9 产物显式挂载（`CommissionCapability`）与输出容器有界背压系统合同（代码已合入，待 L4/L5 组合验收）

Trace refs: O7-REQ-d2b0b0b0-51b3-4dc6-a6a5-de4c1a3ac4f3；接收 gameplay [`§7.9.2`](../../game/gameplay/gameplay-top-level-design.design.md#item-capability-and-byproduct-backpressure)。

1. **`MountedCapabilitySlot` 状态模型与动作接口**：
   - `WorldState` 新增按站点/物流边/Agent 索引的有界槽位表 `MountedCapabilitySlot { slot_id, owner_id, host_target: CapabilityHostTarget, kind: CapabilityItemKind, remaining_service_units: u32, commissioned_at_tick: u64, source_receipt_id }`，其中 `CapabilityItemKind` 首期枚举固定为 `LogisticsDrone | SensorPack | ModuleRack | FactoryCore`。
   - **`CommissionCapability` 准入**：验证调用者对 `consume_ledger` 与 `host_target` 均具写权限、`consume_ledger` 与 `host_target` 共址、目标槽位未满且满足前置设施类型；同一事务内从 `consume_ledger` 原子扣减 `1` 件对应工业产物、写入 `MountedCapabilitySlot` 并发布 `CapabilityCommissioned` receipt。仅停留在 `MaterialLedger` 中的库存整数不参与任何能力派生计算。
   - **确定性规则修正查询**：
     - `LogisticsDrone`：该路线/主体有效并发在途上限 `effective_transit_cap = min(profile_hard_cap, base_cap + active_mounted_drones)`，每完成一次在途投递扣减 `1` 单位 `remaining_service_units`，归零后自动转为 `Retired` 并释放槽位修正；
     - `SensorPack`：扩展目标区域 `source_assessment` 的 `fresh_until_tick = assessed_tick + base_ttl + sensor_bonus_ttl`，并授权读取下述 `CrisisInstanceV2` 预警窗口字段；
     - `ModuleRack / FactoryCore`：分别作为既有工厂 `max_concurrent_jobs` 扩槽（`1 -> 2`）及 `micro_depot` 部署的实体材料前置（与既有 `Data` 成本在同一事务联合校验扣减）。
2. **输出容器有界背压与副产物双路径出清**：
   - 工厂状态维护显式 `OutputContainerSpec { max_distinct_slots: u8, per_kind_capacity: BTreeMap<MaterialKind, u64> }`，与 §6.7 单 stack validator 上限独立。
   - `builtin_recipe_quote` 与 `ScheduleRecipe` 在 `RecipeStarted` 前联合核算 `current_output + in_flight_reserved_output + planned_produce_and_byproducts`：若主产物或副产物（`slag`、`waste_resin`、`*scrap`）超出容器剩余容量，准入阶段直接返回结构化拒绝 `OutputContainerFull { blocking_kind, shortfall_capacity }`（对运行中因容器收缩无法落账的既有尾批则置入显式 `FactoryOutputBufferHeld`，禁止静默丢弃）。
   - 提供两条守恒出清动作：`ClearByproductToSink`（校验并扣减固定清运 `Electricity`/运力，从工厂 `output_ledger` 移入站点废料回收账本）与 `BackfillSlagSubgrade`（在同站点提交 `BuildFactory` 或局部路线整备时，按固定兑换率消费已结算 `slag` 抵扣有界上限内的 `structural_frame` 需求，写入同一建设 receipt）。

<a id="m4-batch-duration-and-durability-thresholds"></a>
### 6.10 批次工期阶梯 $D = \lceil b / K \rceil$ 与渐进耐久性能台阶系统合同（代码已合入，待 L4/L5 组合验收）

Trace refs: O7-REQ-4c622b94-22bd-4559-9595-6b134bdc00b1；接收 gameplay [`§7.9.3`](../../game/gameplay/gameplay-top-level-design.design.md#batch-pacing-and-progressive-durability)。

1. **批量工期冻结与三档预设报价**：
   - 每个激活配方/工厂 profile 定义正整数吞吐量子 `throughput_quantum_k: u32`（`K >= 1`）。排产计划生成时计算 `effective_duration_ticks = batches.div_ceil(throughput_quantum_k)`，并在 `RecipeStarted` 事件中连同 `frozen_power_cost` 一起写入不可变 `RecipeExecutionPlan`。
   - `builtin_recipe_quote` 支持单次返回同一快照下的三档规范批量预览（`BatchPreset::Small | Balanced | FullLoad`），逐档输出 `batches`、`effective_duration_ticks`、`total_electricity_cost`、`electricity_after` 与后继建厂/调运可负担性变化；UI 与外部 Agent 直接消费权威字段，禁止前端私自套公式推算。
2. **渐进式确定性 `durability_ppm` 台阶修正**：
   - 工厂 `durability_ppm`（范围 `0..=1_000_000`）在每次 `builtin_recipe_quote` 与 `ScheduleRecipe` 提交重验时按确定性分段表求值：
     - `durability_ppm >= 500_000`：正常档，电耗乘数 `10_000 bps`（无附加），可用并发槽等于工厂已解锁槽位；
     - `200_000 <= durability_ppm < 500_000`：轻度劣化档，`effective_electricity_cost = div_ceil(base_electricity_cost * (10_000 + degraded_power_surcharge_bps), 10_000)`，报价与 receipt 单独列示 `durability_power_surcharge`；
     - `1 <= durability_ppm < 200_000`：临界磨损档，在轻度劣化电耗基础上将 `effective_concurrent_job_slots` 夹紧至 `1`；
     - `durability_ppm == 0`：停机保护档，拒绝一切新 `ScheduleRecipe`（返回 `FactoryDurabilityExhausted`），但保留既有库存读取、`DirectColocated` 转出及 `MaintainFactory`（每消费 `1` 件 `hardware_part` 恢复 `25_000 ppm`，按 `min(requested_parts, ceil((1_000_000 - current) / 25_000))` 实扣）完全可用。
   - **回放与迁移兼容**：新公式仅绑定激活对应规则版本后的新 `RecipeStarted`；快照恢复与历史事件回放直接读取已持久化 `RecipeExecutionPlan` 的原工期与原扣电额，不追溯重算在途或历史已完成任务。

<a id="m4-spatial-hazard-and-escrow-beacon"></a>
### 6.11 碎片材质磨损/产率映射、空间预警危机与托管挂单信标系统合同（代码已合入，待 L4/L5 组合验收）

Trace refs: O7-REQ-5d55db85-0a00-4354-af2a-37c9f8d5b182; O7-REQ-d34e2dec-9ad4-44a8-9ba7-7931956e39b8；承接 [REQ-WR-MW-002][r11]、[REQ-WR-GR-001](../../product/world-rules-core-gameplay/governed-regional-capabilities-and-extensions.prd.md#req-wr-gr-001)，接收 gameplay [`§7.9.4`](../../game/gameplay/gameplay-top-level-design.design.md#spatial-hazard-forecast-and-async-beacon)。

1. **碎片材质到工业产率与折旧乘数的确定性映射**：
   - 站点初始化或锚定至具体 `AsteroidFragment` 时，从权威 `FragmentMaterial` 读取只读环境系数 `(ore_yield_bps_by_kind, ambient_decay_multiplier_m)`：`Metal` 拥有最高铁/铜矿产率与较高辐射折旧乘数 `M > 1`（驱动 `base_decay = 1000 * M ppm`），`Silicate` 取最低基础折旧 `M = 1` 与低品位矿率，`Ice / Carbon / Composite` 分别映射燃料与树脂前驱体产率。系数随场景/规则 manifest 版本固定，不由表现层材质颜色推导。
2. **空间锚定与带提前预警窗口的 `CrisisInstanceV2`**：
   - 扩展危机状态记录 `CrisisInstanceV2 { crisis_id, anchor: SpatialCrisisAnchor, forecast_tick: u64, active_from_tick: u64, active_until_tick: u64, modifier: CrisisRuleModifier, status }`，其中 `SpatialCrisisAnchor` 精确绑定 `Chunk(ChunkCoord)` 或 `LogisticsEdge(EdgeId)`，且保证 `active_from_tick >= forecast_tick + min_lead_ticks`。
   - 在 `[forecast_tick, active_from_tick)` 预警期内不产生任何世界扣损，仅向处于基础观测半径内或已挂载 `SensorPack` 的主体投影空间范围、剩余 `lead_ticks`、生效后修正值（路线 `bps/km` 损耗乘数或周期发电衰减 bps）及本地独立止损预检（如 `micro_depot` 备件/安全电力余量是否覆盖冲击窗口）。
3. **站点托管挂单信标（`EscrowBeaconSlot`）单次 CAS 交割**：
   - 每个站点或 `micro_depot` 维护有界挂单表（如每站点 `<= 4` 个活跃槽位）`EscrowBeaconSlot { beacon_id, site_id, maker_owner_id, side: SellMaterial | BuyMaterial, material_kind, remaining_qty, unit_price_electricity_or_oc, locked_escrow_balance, expires_at_tick, revision }`。
   - `PostSiteBeacon` 在同一事务内从 maker 在该站点的可用库存（卖单）或授权结算账本（买单）原子划转对应数量至 `locked_escrow_balance`（托管期间不可被排产、转移或冲突暴露重复支出）。
   - `FulfillSiteBeacon` 要求 taker Agent 当前物理共址于 `site_id`、挂单未过期、`expected_revision == slot.revision` 且 `fill_qty <= remaining_qty`；单事务完成托管货物与对价的双向守恒交割、递增 `revision`（耗尽则标记 `Closed`）并生成双主体可检索的 `SiteBeaconFulfilled` receipt。`CancelSiteBeacon` 或到期清理仅将未成交 `locked_escrow_balance` 原路退回 maker 原站点账本；相同 `request_identity` 重放只返回原回执，零双花或双倍成交。

<a id="m4-deterministic-subsurface-discovery-and-beacon-echo"></a>
### 6.12 确定性深层地质迷雾揭晓（防报价剧透 Oracle）与信标异步救援回响系统合同（代码已实现，待 L4/L5 体验验收）

Trace refs: O7-REQ-5d55db85-0a00-4354-af2a-37c9f8d5b182; O7-REQ-d34e2dec-9ad4-44a8-9ba7-7931956e39b8; O7-REQ-d2b0b0b0-51b3-4dc6-a6a5-de4c1a3ac4f3；承接 [REQ-WR-MW-002][r11]、[REQ-WR-GR-001][r16] 与 [REQ-WR-PE-001][r9]，接收 gameplay [`§7.10`](../../game/gameplay/gameplay-top-level-design.design.md#lossy-channel-entertainment-flywheel)。

1. **种子确定性深层地质槽位与防报价剧透（Anti-Oracle）准入**：
   - **版本门控激活与旧世界回放兼容**：仅在显式启用该地质规则版本的 `rule_manifest_version` / 世界创世配置下，每个锚定小行星碎片的站点于初始化时由 `(world_seed, site_id, fragment_material, rule_manifest_version)` 纯函数确定性生成隐藏记录 `SubsurfaceDiscoverySlot { revealed: bool, reveal_threshold_batches: u32, bonus_kind: MaterialKind, bonus_qty: u64 }`（不依赖墙钟或节点本地随机数，100% 跨节点回放一致）。未启用该规则版本的存量快照与历史 journal 反序列化时该槽位固定为 `None`（`unrevealed_subsurface_layer: false`），确保既有 `m4_factory_miner_mk1` 历史批次结算与回放哈希零漂移。
   - **只读报价与快照掩码红线**：在 `revealed == false` 期间，`builtin_recipe_quote`、公开快照与未揭晓观察读面必须物理屏蔽 `bonus_kind / bonus_qty / reveal_threshold_batches`，仅输出基准保底产率及布尔标记 `unrevealed_subsurface_layer: true`（克隆 World 预演报价固定在掩码视图上求值），彻底杜绝外部调用者通过零成本反复试探 quote 提前筛矿。
   - **单事务 CAS 揭晓与守恒入账**：仅当主体在该站点执行带有效已挂载 `SensorPack` 的权威深层勘探动作，或该站点 `m4_factory_miner_mk1` 累计已结算批次达到 `reveal_threshold_batches` 且 `revealed == false` 时，在同一提交事务内原子置 `revealed = true`、校验目标输出容器容量（若主输出容器余量不足则转入显式 `FactoryOutputBufferHeld`，严禁静默吞没奖励）、向对应站点输出账本写入 `bonus_qty` 并发布携带 `discovery_origin` 的 `SubsurfacePocketRevealed` receipt；重连、重试或事件重放绝不二次发放。
2. **托管信标与 `micro_depot` 异步救援回响（`AsyncReliefEchoV1`）受众裁剪派生**：
   - 当 `FulfillSiteBeacon` 或 `micro_depot` 补给服务完成单事务结算时，系统结合当前 `site_id` 关联的 `CrisisInstanceV2` 状态（是否处于预警窗口或生效冲击期）确定性生成只读摘要 `AsyncReliefEchoV1 { site_id, beacon_or_depot_id, material_or_service_kind, settled_qty, crisis_relief_context: Option<CrisisKind>, cumulative_distinct_relief_count: u64, settled_at_tick: u64 }`。
   - **隐私与反情报泄漏边界**：向设施 owner 及公开站点徽标投影 `AsyncReliefEchoV1` 时，仅披露脱敏角色类别（如“过境勘探行动体”）与累计救援服务计数，严禁包含 taker 的精确账户余额、私有任务目标、剩余电池续航或后续物流路径。

<a id="m4-midgame-material-triangle-wear-and-storm-upside"></a>
### 6.13 规则门控四碎块材料三角、探针/电厂维护磨损与空间风暴自动导演逆行红利合同（代码已实现，待 L4B/L5 体验验收）

Trace refs: O7-REQ-65c69f9e-3752-4b41-b2de-ed99092994e5; O7-REQ-5d55db85-0a00-4354-af2a-37c9f8d5b182; O7-REQ-066843dd-9e40-4148-8933-d369d16b55a2; O7-REQ-23640893-de22-4940-9b25-ed08c9ab0f7e; O7-REQ-918d9050-5f73-40ad-b9d4-aba87233bdd1; O7-REQ-18fe18ca-4920-4fe0-aad3-69b5fc7b80a7; O7-REQ-c17942de-f8ae-44fe-8525-88560dccf0a3；承接 [REQ-WR-MW-005][r17]、[REQ-WR-MW-002][r11]、[REQ-WR-FI-002][r18]、[REQ-WR-FI-003][r20]、[REQ-WR-ES-001][r19]、[REQ-WR-ES-002][r21] 与 [REQ-WR-ES-004][r22]，接收 gameplay [`§7.11`](../../game/gameplay/gameplay-top-level-design.design.md#midgame-material-fleet-and-peacetime-storm-flywheel)。

1. **四碎块原料互补配方与装备/电厂可持续维护循环**：
   - **规则版本门控磨损**：仅在启用 Phase 3 工业维护规则版本时，新挂载 `SensorPack` 的 `remaining_service_units` 初始化为有界正整数（基准 `4` 次权威深层勘探操作，每次成功 `survey_subsurface_pocket` 扣减 `1` 直至 `0 -> Retired`），且 `factory.power.radiation.mk1` 在每次 `depreciation_tick` 承受有界基础耐久折旧（受所在碎片环境衰减乘数影响）；旧规则版本快照与历史回放保持 `u32::MAX` 与零电厂磨损，确保历史夹具哈希 100% 零漂移。
   - **闭合异质碎片原料死胡同**：在进阶采矿开放列表中纳入 `recipe.miner.extract_silicate_ore`；在内置目录增补三项严格质量守恒配方——（a）`Ice` 碎片高产 `water_ice_fuel` 的**低温冷却稳定批次**（在固定窗口内抵消 `Metal` 碎片 `3×` 环境折旧惩罚或提升热电/冶炼有效吞吐）；（b）`Carbon` 碎片高产 `resin_precursor` 的高效 `polymer_resin` 合成配方；（c）`Assembler MK1` 的 `hardware_part` 现场制造配方（消费 `alloy_plate + gear` 产出标准维修备件，与 `MaintainFactory` `25,000 ppm/part` 恢复曲线无缝咬合）。所有配方输入输出与副产物均记入可审计资源流账本。
2. **种子确定性 `CrisisInstanceV2` 自动导演与风暴后逆行红利**：
   - **纯函数周期生成与信息边界**：启用动态空间风暴规则后，运行时在分页 Tick 尾端按 `(world_seed, chunk_coord, epoch_bucket, rule_manifest_version)` 确定性判定是否调用 `register_spatial_crisis_v2` 注入新风暴（严格推进 `PendingForecast -> Forecast -> Active -> Resolved`）。处于 `PendingForecast` 的未来风暴对所有玩家读面与报价掩码不可见；进入 `Forecast` 窗口后，仅共址或挂载活跃 `SensorPack` 覆盖范围内的主体可读预警详情（[REQ-WR-FI-003][r20]）。
   - **有期限风暴后露头与有界紧急保供分界**：当某 `CrisisInstanceV2` 从 `Active` 正常推进至 `Resolved` 时，单次确定性触发有期限（`expires_at_tick`）的**风暴剥离浅层富矿露头**机会（[REQ-WR-FI-002][r18]，逾期未采自动失效，重放幂等不双发）；在风暴 `[active_from_tick, active_until_tick)` 窗口内于受影响区块完成的 `FulfillSiteBeacon` 交割，依据交割时刻冻结快照标记 `emergency_storm_relief = true`（[REQ-WR-ES-001][r19]、[REQ-WR-ES-002][r21]），供战功与声望消费者单次核验；一旦 `current_tick >= active_until_tick`，风暴例外标记自动退出，未成交挂单保持原托管数量与常态市场语义，不做隐式迁移或强行撮合（[REQ-WR-ES-004][r22]）。

<a id="m4-legacy-refine-isolation-and-pitstop-grace"></a>
### 6.14 旧版 `RefineCompound` 模拟器兼容隔离与健康区主动进站保养保 `W` 合同（当前实现状态：已实现待验证，见 `#11107` / `#11114` / `#11133`）

Trace refs: O7-REQ-b99516b0-4b36-4aa1-84e4-efc07837cd95; O7-REQ-5d55db85-0a00-4354-af2a-37c9f8d5b182；承接 [REQ-FIRST-INDUSTRIAL-002][r6] 与 [REQ-WR-MW-002][r11]，接收 gameplay [`§7.12`](../../game/gameplay/gameplay-top-level-design.design.md#wave-d0-progressive-disclosure-and-pitstop-contracts)。

1. **旧版 `RefineCompound` 玩家表面隔离**：§6.1 所涉 simulator `RefineCompound`（`compound_mass_g / hardware_output` 同映射至 `ResourceKind::Data` 且净 `Data` 不增长、恒为 `poor_power_tradeoff`）明确定位为 simulator 内核历史兼容与回归路径；在启用 M4 类型化材料栈（`MaterialLedgerId`：`iron_ore -> iron_ingot -> gear -> hardware_part`）的正式玩家首局与中期推荐流中，不得将 `RefineCompound` 作为建厂补料主推荐卡片暴露给普通玩家，避免误导新手空耗 `Electricity`。
2. **健康区计划进站保养（Grace-Window Pit-Stop）与 `hardware_part` 消耗闭环**：对齐 [`Runtime 恢复比较 §6.5`](../../world-runtime/runtime/production-recovery-comparison.design.md#planned-pitstop-grace-and-formal-maintain-grant) 的原生维修公式（每单位 `hardware_part` 恢复 `+25,000 ppm` 耐久，上限 `1,000,000 ppm`），在新维护规则 profile 下将主动 `MaintainFactory` 与过载停摆分层结算——当工厂处于健康阈值（`durability_ppm >= 300,000`）主动进站保养并在约定停机窗内恢复时，当前稳定产线窗口 `W` **冻结保留 `100%` 已累计进度**（暂停期间不增长，恢复后无缝续计）；处于黄灯预警区（`150,000 <= durability_ppm < 300,000`）抢修保留 `50% W`；跌破 `< 150,000 ppm` 或发生非计划故障停机则按传统规则重置 `W = 0`。

<a id="m4-construction-self-production-scrap-recycling-and-phase3-gate-alignment"></a>
### 6.15 零指纹破坏的建材自产、废料单输入回炉与 Phase 3 门控对齐合同（已实现，待 `#11048` L4B/L5 体验验收）

Trace refs: O7-REQ-b99516b0-4b36-4aa1-84e4-efc07837cd95; O7-REQ-5d55db85-0a00-4354-af2a-37c9f8d5b182; O7-REQ-65c69f9e-3752-4b41-b2de-ed99092994e5；承接 [建材自产与门控对齐边界][r23]、[REQ-FIRST-INDUSTRIAL-002][r6]、[REQ-WR-MW-002][r11] 与 [REQ-WR-MW-005][r17]，接收 gameplay [`§7.13`](../../game/gameplay/gameplay-top-level-design.design.md#industrial-supply-chain-closure-and-gate-alignment)。

1. **四条冻结指纹红线与非 WASM 推进目录挂载边界**：
   - **零字节改动约束**：实施时严禁修改 [`factory_catalog.rs`](../../../crates/oasis7_agent_api/src/world_quote/factory_catalog.rs)（保护 `action_seed_codegen` 工业序列化闭包指纹）、[`recipe_catalog.rs`](../../../crates/oasis7_agent_api/src/world_quote/recipe_catalog.rs) 11 项内置配方与 `m4_builtin_modules.*` 22 项 WASM 工件清单、[`product_stack_admission.rs`](../../../crates/oasis7_runtime_kernel/src/world/product_stack_admission.rs) 8 项签名上限表，以及 `recipe.smelter.iron_ingot` / `iron_ingot` Profile（保护 [`ordinary_starter.rs`](../../../crates/oasis7_world_state/src/world_rules/ordinary_starter.rs) 的 `ordinary_starter_offer_digest` 首厂包摘要零漂移）。
   - **统一挂载通道**：新增建材与废料回炉配方同 [`mining_power_progression.rs`](../../../crates/oasis7_agent_api/src/world_quote/mining_power_progression.rs) 既有采矿推进配方一致，作为纯 Rust 静态规格并入 `builtin_or_progression_recipe_plan` 与 `builtin_or_progression_paced_recipe_plan`（无需新增独立 WASM crate 或变更 CBOR wire 协议）。

2. **冶炼炉建材自产与副产物单输入回炉规范数值表（共 9 条，基础工期均为 `1 tick`，吞吐量子 $K = 2$，批次预设 `[1, 2, 4]`，零次级副产物）**：

   | `recipe_id`（适用设施标签均为 `smelter`） | 单批输入（扣 `site` 输入账本） | 单批主产出 | 单批耗电 | `stage_gate` 与定量守恒验算 |
   | --- | --- | --- | --- | --- |
   | `recipe.smelter.structural_frame` | `iron_ingot` ×3, `copper_wire` ×1 | `structural_frame` ×2 | 7 | `bootstrap`；4 批整除产出 8 框架，配合直投料（共 `22 iron_ingot + 12 copper_wire + 36 E`）闭环自建首座 `Assembler MK1` 且激活早期铜矿价值 |
   | `recipe.smelter.refractory_brick` | `slag` ×2, `silicate_ore` ×2 | `refractory_brick` ×2 | 6 | `bootstrap`；6 批炼铁产 `18 iron_ingot`（供 12 框架）恰好伴生 `6 slag`，经 3 批本配方就地烧出 `6 refractory_brick`，实现第二座冶炼炉“铁渣 1:1 咬合” |
   | `recipe.smelter.heat_coil` | `copper_wire` ×4, `iron_ingot` ×1 | `heat_coil` ×2 | 6 | `bootstrap`；2 批整除产出 4 加热线圈，补齐自建第二座 `Smelter MK1` 最后一项建材（整厂累计 `20 iron_ingot + 14 copper_wire + 6 silicate_ore`） |
   | `recipe.smelter.reclaim_slag` | `slag` ×4, `carbon_fuel` ×1 | `iron_ingot` ×1 | 6 | `scale_out`；停止扩建冶炼炉后的稳态矿渣终极清仓口（折算铁回收率 `8.3%`，防输出容器饱和） |
   | `recipe.smelter.reclaim_waste_resin` | `waste_resin` ×3, `carbon_fuel` ×1 | `polymer_resin` ×2 | 5 | `bootstrap`；独立出清树脂与控制芯片产线废树脂（有效回收率 `< 33%`，谱半径 `< 1`） |
   | `recipe.smelter.reclaim_assembly_scrap` | `assembly_scrap` ×2 | `iron_ingot` ×2 | 4 | `bootstrap`；单种废料独立出清无人机装配废料（折算铁回收率 `10.0%`） |
   | `recipe.smelter.reclaim_calibration_scrap` | `calibration_scrap` ×2 | `copper_wire` ×2 | 4 | `scale_out`；单种废料独立出清传感器校准废料（折算铜回收率 `16.7%`） |
   | `recipe.smelter.reclaim_precision_scrap` | `precision_scrap` ×2 | `copper_wire` ×3 | 5 | `governance`；单种废料独立出清模块机架精密废料（折算铜回收率 `9.4%`） |
   | `recipe.smelter.reclaim_structural_waste` | `structural_waste` ×2 | `alloy_plate` ×1 | 5 | `governance`；单种废料独立出清工厂核心结构废料（折算合金回收率 `12.5%–16.7%`） |

3. **Phase 3 前置配方常驻下放、维护耗材全路径兼容保持与瓶颈元数据纠偏（3 项最小变更）**：
   - **`extract_silicate_ore` 常驻下放与基线硅脉矿床预置**：将 [`phase3_midgame_economy.rs`](../../../crates/oasis7_agent_api/src/phase3_midgame_economy.rs) 中的 `recipe.miner.extract_silicate_ore`（`fragment_silicate_vein` ×1 → `silicate_ore` ×2，耗电 `4`，`1 tick`，$K = 2$，`stage_gate = "bootstrap"`）与 `MATERIAL_FRAGMENT_SILICATE_VEIN` 并入常驻 `PROGRESSION_MINING_RECIPE_IDS` / `PROGRESSION_VEIN_MATERIAL_KINDS`；同时在新创世基线世界的两类正规矿源入口补齐有界硅脉库存——（a）普通账号开拓地块 [`ordinary_starter.rs`](../../../crates/oasis7_world_service/src/ordinary_starter.rs) `parcel_biome(index)` 在保持铁/铜/碳原储量不降的基础上按分片材质追加第 4 项 `fragment_silicate_vein`（`Metal`: `scale(20)`、`Carbon`: `scale(40)`、`Silicate`: `scale(220)`，与 `FragmentMaterialKind::Silicate` `1.25x` 硅矿产率对齐），（b）正式首局宿主初始化 [`bootstrap.rs`](../../../crates/oasis7_runtime_world_host/src/bootstrap.rs) 为 `SITE_MINER_MK1` 追加 `("fragment_silicate_vein", 24)`，并在 [`power.rs`](../../../crates/oasis7_simulator/src/kernel/power.rs) 补齐 simulator 矿脉重放扣减映射（`1` 单位/批），确保基线世界无需手工注料即可原位采出 `silicate_ore` 供给耐火砖与树脂电子链（存量快照回放不追溯注入）。
   - **`hardware_part` 常驻下放与 `maintenance_sink` 全路径零改动兼容**：将 `recipe.assembler.hardware_part`（`alloy_plate` ×1 + `gear` ×1 → `hardware_part` ×2，耗电 `4`，`1 tick`，$K = 2$，`stage_gate = "scale_out"`）并入 `builtin_or_progression_recipe_plan`；由于首条稳定产线达成后 `IndustryStage` 自动晋升 `ScaleOut`，且前置 `gear` 与 `alloy_plate` 均无 `maintenance_sink`（严格有向无环 DAG），玩家在 `LegacyDisabled` 默认世界即可原位自产 `hardware_part` 供给 `control_chip / motor_mk1` 等 `ScaleOut` 组件排产与 `MaintainFactory`（`+25,000 ppm/part`）。**严禁修改** [`apply_domain_event_industry_helpers.rs`](../../../crates/oasis7_world_state/src/state/apply_domain_event_industry_helpers.rs) `recipe_consume_with_maintenance` / `recipe_consume_with_product_lookup`、[`paged_tick_recipe_native.rs`](../../../crates/oasis7_runtime/src/world/paged_tick_recipe_native.rs)、[`standing_policy_submission.rs`](../../../crates/oasis7_runtime/src/world/standing_policy_submission.rs) 与 [`schedule_readiness.rs`](../../../crates/oasis7_runtime_host/src/viewer/runtime_live/schedule_readiness.rs) `recipe_consume_with_maintenance_sinks` 的既有无条件合并扣减逻辑——既 100% 保持历史 `World::new()` 回放与自定义铁锭 `maintenance_sink` 首厂摘要（`ordinary_starter_offer_digest`）零漂移，又保证 Hot、Paged、常驻方针与 Viewer 就绪度四端扣费语义天然一致。`cryo_coolant_stabilizer` 与 `polymer_from_precursor` 两条碎块比较优势配方继续保留在 `Phase3MidgameRuleModeV1::ActiveV1` 门控内。
   - **`motor_mk1` 瓶颈标签修正**：将 [`bootstrap_economy.rs`](../../../crates/oasis7_runtime/src/domains/industrial/bootstrap_economy.rs) `m4_default_recipe_profiles()` 中 `recipe.assembler.motor_mk1` 的 `bottleneck_tags` 由误标的 `["control_chip"]` 修正为与实际配方输入一致的 `["gear", "copper_wire"]`。

4. **`MaterialProfileV1` 缺口补齐表（共 13 项，`decay_bps_per_tick = 0`，`default_priority = Standard`）**：
   - **基础建材（3 项）**：`structural_frame`、`heat_coil`、`refractory_brick`（`tier = 2`，`category = "construction"`，`stack_limit = 500`，`transport_loss_class = Medium`，支持主基地向新开拓站点调运建材）。
   - **生产副产物（6 项）**：`slag`、`waste_resin`、`assembly_scrap`、`calibration_scrap`、`precision_scrap`、`structural_waste`（`tier = 1`，`category = "byproduct"`，`stack_limit = 1000`，`transport_loss_class = High`，以高跨区路损在经济上引导就地回炉/烧砖而非长途搬运废料）。
   - **矿脉与 Phase 3 专属物料（4 项）**：`fragment_silicate_vein` 并入 `default_progression_vein_material_profiles()`（与铁/铜/碳矿脉同规格）；补齐 `water_ice_fuel`、`resin_precursor`（`tier = 1`，`"ore"`，`stack_limit = 1000`，`High`）与 `cryo_coolant_charge`（`tier = 2`，`"component"`，`stack_limit = 500`，`Low`，鼓励冰区出口低路损成品冷却剂）。

## 11. 验证设计与可追溯性

### 11.1 验证映射表

| 上游 requirement / professional acceptance（path#fragment） | 本设计条款（path#anchor） | 独立 obligation 与适用条件 | 准确验证方法、test/manual source、scenario/layer、candidate/environment | evidence target | 未证明范围 |
| --- | --- | --- | --- | --- | --- |
| [工业报价账本语义][r1] Trace refs: O7-REQ-b99516b0-4b36-4aa1-84e4-efc07837cd95; O7-REQ-9a0630f6-b261-420b-85a1-1dd426cf3b48 | [报价计算与消费者][r2] | 同一快照的真实净余额、逐项缺口、消费账本和失败无部分效果。 | 待执行：扩展 [Simulator 精炼 fixtures][r12]、`simulator/tests/kernel_actions.rs`、`runtime/tests/market_quote_decision_preview.rs` 与 `runtime/tests/logistics_transfer_quote.rs`，按 §6.1–6.3 的正负例绑定实际 candidate；消费者到达态另用 `viewer/runtime_live/tests/transfer_material_quote.rs` 等相应 surface 验证。 | 实施 PR 的 snapshot 分叉、请求/quote/receipt、账本前后值与实际 consumer captures。 | 这些文件是扩展位置，文档未运行业务测试，不代签完整 UI/Agent parity 或发布。 |
| [REQ-WR-IA-001][r3] Trace refs: O7-REQ-e3193bfb-799b-4a55-bb9d-c7fa59e90185 | [报价计算与消费者][r2] | 首次预览不依赖未颁发 root，blocked/unknown 可解释，pending 与 accepted 领域承诺分开。 本行产品关联限定为仅意图 pending 不冒充世界/领域承诺的适用部分；原完整阶段范围仍见[跨资源承诺阶段][r4]，其余义务不由本子项代签。 | 待执行：按 [测试手册][r13] 的当前工业/消费者场景绑定实际 candidate 与受支持动作，分别捕获未提交候选、pending、权威 accepted 和 receipt-backed settlement；缺失阶段明确记录 blocked/unverified。 | 各阶段的实际 request、snapshot、权威 identity/outcome 与 Viewer/Agent 投影。 | 方法不使 target 工业协议、root 或全量动作变成现行能力。 |
| [REQ-FIRST-INDUSTRIAL-005][r5] Trace refs: O7-REQ-9a0630f6-b261-420b-85a1-1dd426cf3b48 | [报价计算与消费者][r2] | 首次预览不依赖未颁发 root，blocked/unknown 可解释，pending 与 accepted 领域承诺分开。 本行产品关联限定为仅首局报价后 fresh 重验及重复无副作用的适用部分；原完整阶段范围仍见[跨资源承诺阶段][r4]，其余义务不由本子项代签。 | 待执行：按 [测试手册][r13] 的当前工业/消费者场景绑定实际 candidate 与受支持动作，分别捕获未提交候选、pending、权威 accepted 和 receipt-backed settlement；缺失阶段明确记录 blocked/unverified。 | 各阶段的实际 request、snapshot、权威 identity/outcome 与 Viewer/Agent 投影。 | 方法不使 target 工业协议、root 或全量动作变成现行能力。 |
| [REQ-FIRST-INDUSTRIAL-002][r6] Trace refs: O7-REQ-b99516b0-4b36-4aa1-84e4-efc07837cd95 | [方案绑定](#starter-quote-submit-binding) | 预览、实际提交参数与有效消费账本保持一致；承接 AC-FIRST-INDUSTRIAL-001 的工业因果链。 | 待执行：扩展 [材料报价 fixtures][r14] 的 §6.2 账本对照，并沿 §6.5 的真实 quote/submit 消费者捕获同参数正例、有效投入及产出；绑定实际 candidate/runtime 与有效授权，字段缺失记录 blocked。 | 实施 PR 的 request/quote/submit、authority、账本差异与 receipt；消费者证据独立记录。 | 领域单测不证明实际 GUI、真实 Agent 自主试玩或真人理解。 |
| [REQ-FIRST-INDUSTRIAL-005][r5] Trace refs: O7-REQ-9a0630f6-b261-420b-85a1-1dd426cf3b48 | [方案绑定](#starter-quote-submit-binding) | 事实漂移、查询失效与响应乱序不导致旧参数提交；承接 AC-FIRST-INDUSTRIAL-003。 | 待执行：按 [测试手册][r13] 在当前 candidate 的 Viewer quote/submit 消费者中执行参数/对象变化、snapshot 更新、查询在途失效、权限失效及旧响应迟到，核对 §6.5 的请求归属和重验；记录未覆盖入口。 | 实施 PR 的查询时序、适用状态、实际提交参数及消费者 captures。 | 固定消息回归不代签 GUI、真实 Agent 自主试玩或真人理解。 |
| [REQ-FIRST-INDUSTRIAL-005][r5] Trace refs: O7-REQ-9a0630f6-b261-420b-85a1-1dd426cf3b48 | [恢复映射](#request-outcome-observation-separation) | 原请求未知不等于未生效；已结算和待决范围分开，恢复不产生重复效果；承接 AC-FIRST-INDUSTRIAL-003。 | 待执行：以 [snapshot_progress.rs](../../../crates/oasis7_runtime_host/src/viewer/runtime_live/tests/snapshot_progress.rs) 为投影回归落点，配合 Runtime `agent_intent_v2.rs` 与 `economy_factory_lifecycle/receipts.rs` 扩展已生效但响应丢失、仍未知、部分结算、换向后旧结果迟到四例；绑定实际 candidate/runtime，恢复入口缺失记录 blocked。 | 实施 PR 的原请求 identity/digest、各范围 disposition/receipt、账本前后值及 Viewer/Agent 各自观察。 | 投影与领域回归不证明全部恢复入口、真实自主试玩或真人理解。 |
| [报价余额与运行保障分离][r7] Trace refs: O7-REQ-84a63552-d68d-48eb-80dc-23cff7531242 | [电力风险投影](#quote-power-risk-projection) | `electricity_after` 与 Agent battery `runway_*_ticks` 分离且不产生排产副作用，风险/预步骤词表与未知保守回退一致。 | 待扩展 [Simulator 报价回归][r12] 与 Viewer 排产报价卡片消费者测试，按 [测试手册][r13] 核对余额/runway 分离与 `low/elevated` 词表。 | 实施 PR 的排产报价 DTO、账本/电池前后快照与 UI 卡片投影记录。 | 未运行业务测试；不代签非排产跨资源报价或真人试玩验收。 |
| [合法执行单位][r8] Trace refs: O7-REQ-baa1e6b2-1a46-47a3-b75c-a0e9cf8b154c | [已知超限准入](#known-product-stack-admission) | 已知主/副产物超限在首个 sink/slot 前拒绝，未知与历史结果不被伪造。 | 待扩展 [Product validation fixtures][r15] 与实际 quote/submit 集成测试，按 §6.7 正负例及 restore/replay 核对。 | 同 snapshot 的计划、规则版本、quote/rejection、材料/电力/slot/job 前后值和历史 receipt。 | 未运行业务测试；任意 validator 的未来成功与全量 SC-21 不由本条证明。 |
| [REQ-FIRST-INDUSTRIAL-002][r6] Trace refs: O7-REQ-b99516b0-4b36-4aa1-84e4-efc07837cd95 | [共址直交与发电自持环](#m4-colocated-direct-handoff-and-power-loop) | 共址零距离 `DirectColocated` 不占全局在途槽且单事务守恒，差额 starter 账本强制首产铁咬合下游，采矿/发电仅入账 `owner Electricity`。 | 待实现后扩展 [材料报价与转移 fixtures][r14] 与 [Simulator 内核回归][r12]，覆盖共址/异址、满在途槽豁免、三能源域隔离及重放幂等。 | 实施切片 PR 的 `MaterialTransferred` receipt、三账本前后快照及电力域隔离断言记录。 | 代码与 CI 确定性回归已合入 `main`（#9835 `3801f568`、#9837 `ecfcf94e`）；不改写既有 `production_only` 历史回放夹具，L4/L5 实玩另验。 |
| [REQ-WR-PE-001][r9] Trace refs: O7-REQ-d2b0b0b0-51b3-4dc6-a6a5-de4c1a3ac4f3 | [产物挂载与输出背压](#m4-item-capability-and-output-backpressure) | 未挂载库存零被动增益，`CommissionCapability` 原子扣件并激活有界修正，`OutputContainerFull` 在首个 sink 前阻断且清运/炉渣回填严格守恒。 | 待实现后扩展 [工业模块校验回归][r15]，核对四类挂载件槽位上限、寿命耗尽退役、副产满容拒绝与双路径出清守恒。 | 实施切片 PR 的槽位状态变更、quote/submit 满容拒绝输出与回填抵扣 receipt。 | 代码与双入口回归已合入 `main`（#9839 `68fc13ec`）；单类挂载件回归不代签全部扩展模块与真人体验。 |
| [REQ-FIRST-BRANCH-001][r10] Trace refs: O7-REQ-4c622b94-22bd-4559-9595-6b134bdc00b1 | [批次工期与耐久台阶](#m4-batch-duration-and-durability-thresholds) | 三档批量 `div_ceil(b, K)` 工期与 `500_000 / 200_000 / 0 ppm` 耐久电耗/槽位台阶在 quote、submit 与 replay 中精确一致。 | 待实现后扩展 [材料报价 fixtures][r14] 与 `MaintainFactory` 生命周期回归，覆盖边界阈值 `500_000`/`499_999`、`200_000`/`199_999`、`0` 及旧快照在途任务恢复。 | 实施切片 PR 的三档报价 DTO、冻结 `RecipeExecutionPlan` 与耐久恢复前后对账。 | 代码与双入口报价回归已合入 `main`（#9836 `bfca99aa`）；算术与状态机正确不代签平衡调优或真人留存完成。 |
| [REQ-WR-MW-002][r11] Trace refs: O7-REQ-5d55db85-0a00-4354-af2a-37c9f8d5b182 | [空间危机预警与托管信标](#m4-spatial-hazard-and-escrow-beacon) | 五材质折旧/产率确定性映射、`CrisisInstanceV2` 预警窗口零提前扣损，以及 `EscrowBeaconSlot` 并发成交/撤单/到期单次守恒。 | 待实现后扩展 [Simulator 内核回归][r12] 与 Runtime 托管 CAS 并发测试，覆盖非共址拒绝、`revision` 竞态、到期释放与重放去重。 | 实施切片 PR 的危机生命周期事件、信标托管子账本流水与双主体 receipt。 | 代码与确定性回归已合入 `main`（#9840）；不代签跨区异步 escrow、多轮谈判合同或 L4/L5 实玩。 |
| [REQ-WR-MW-002][r11] Trace refs: O7-REQ-5d55db85-0a00-4354-af2a-37c9f8d5b182 | [深层地质迷雾与信标救援回响](#m4-deterministic-subsurface-discovery-and-beacon-echo) | 未揭晓前 quote/snapshot 零隐藏矿袋档位泄漏，揭晓事务 `revealed: false -> true` 单次守恒且满容安全转入 `BufferHeld`，跨节点回放哈希一致。 | 确定性地质槽位与满容 `BufferHeld` 内核回归（`#10658`）及 `/v1/game` 防剧透掩码、Viewer/host/CLI 双入口揭晓投影回归（`#10723` [game_read_api_subsurface_tests.rs](../../../crates/oasis7_runtime_host/src/game_read_api_subsurface_tests.rs)、[subsurface_discovery_surface.test.jsx](../../../crates/oasis7_viewer/software_safe_src/subsurface_discovery_surface.test.jsx)）已落地；继续结合 [Simulator 内核回归][r12] 与 [材料报价 fixtures][r14] 核对端到端回放。 | 实施切片 PR 的 quote 掩码快照、`SubsurfacePocketRevealed` 事件与双入口账本守恒断言。 | `SubsurfaceDiscoverySlot` 与 `SubsurfacePocketRevealed` 已随 `#10658` Dark / `#10723` Cutover 完成双入口与站点印记切流，L4/L5 真人试玩待验；不代签动态无限矿脉再生或真人开奖愉悦度。 |
| [REQ-WR-GR-001][r16] Trace refs: O7-REQ-d34e2dec-9ad4-44a8-9ba7-7931956e39b8 | [深层地质迷雾与信标救援回响](#m4-deterministic-subsurface-discovery-and-beacon-echo) | 信标与微仓成交派生的 `AsyncReliefEchoV1` 准确关联同期 `CrisisInstanceV2` 语境与单调计数，且零 taker 私有账本/路线字段外泄。 | 只读投影与受众隐私过滤单测见 [cliffhanger_and_relief_echo_tests.rs](../../../crates/oasis7_world_gameplay_projection/src/cliffhanger_and_relief_echo_tests.rs)（`#10705`）；活跃消费面切流后继续结合 [材料报价 fixtures][r14] 核对危机期/平静期成交及跨受众脱敏断言。 | 实施切片 PR 的双受众投影对比快照与隐私黑名单字段零命中记录。 | `AsyncReliefEchoV1` 只读受众投影与宿主/Viewer `WorldFeed`/捷报徽标/CLI 双入口切流已随 `#10705` Dark / `#10725` Cutover 全量合入，L4/L5 真人试玩待验；不改变既有信标定价、税费或双边合同规则。 |
| [REQ-WR-MW-005][r17] Trace refs: O7-REQ-65c69f9e-3752-4b41-b2de-ed99092994e5; O7-REQ-5d55db85-0a00-4354-af2a-37c9f8d5b182 | [材料三角、装备磨损与风暴红利](#m4-midgame-material-triangle-wear-and-storm-upside) | 新规则版本下四碎块互补配方与 `hardware_part` 制造账本严格守恒，`SensorPack` 按深勘次数递减退役，旧规则版本回放零漂移。 | 配方守恒与探针磨损回归已随 `#10916`、`#10946` 合入；后续结合 [工业模块校验回归][r15]、[宿主能力背压回归](../../../crates/oasis7_runtime_host/src/viewer/runtime_live/tests/capability_backpressure.rs) 与 `#11048` 核对端到端回放。 | `#10916` / `#10946` 的配方输入输出流水、槽位退役事件与回放一致性断言。 | 代码已合入，待 `#11048` L4B/L5 体验验收；局部配方守恒不代签全周期宏观经济平衡或真人留存。 |
| [REQ-WR-FI-002][r18] Trace refs: O7-REQ-066843dd-9e40-4148-8933-d369d16b55a2; O7-REQ-23640893-de22-4940-9b25-ed08c9ab0f7e | [材料三角、装备磨损与风暴红利](#m4-midgame-material-triangle-wear-and-storm-upside) | 种子空间风暴导演在 `PendingForecast` 零剧透、`Forecast` 按探针门控可见、`Resolved` 单次生成有期限浅层露头且逾期自动失效。 | 空间风暴导演与浅层露头重放单测已随 `#10918`、`#10948` 合入；后续结合 [Simulator 内核回归][r12] 与 `#11048` 核对跨快照恢复与露头到期清理。 | `#10918` / `#10948` 的风暴相位迁移轨迹、可见性裁剪对照与露头单次结算 receipt。 | 代码已合入，待 `#11048` L4B/L5 体验验收；不代签跨星区自由航行探索或真人风险偏好体验。 |
| [REQ-WR-ES-001][r19] Trace refs: O7-REQ-918d9050-5f73-40ad-b9d4-aba87233bdd1; O7-REQ-18fe18ca-4920-4fe0-aad3-69b5fc7b80a7; O7-REQ-c17942de-f8ae-44fe-8525-88560dccf0a3 | [材料三角、装备磨损与风暴红利](#m4-midgame-material-triangle-wear-and-storm-upside) | 风暴活跃期与常态期信标履约严格按冻结快照时间戳分界，风暴结束后自动退出紧急标记且未决托管挂单零隐式迁移。 | 风暴窗口冻结快照分界回归已随 `#10918`、`#10948` 合入；后续结合 [材料报价 fixtures][r14] 与 `#11048` 核对双会话紧急信标实机体验。 | `#10918` / `#10948` 的边界 Tick 交割回执与托管余额不变性断言。 | 代码已合入，待 `#11048` L4B/L5 体验验收；单站点紧急信标标记不代签全区域配给制度。 |
| [REQ-WR-MW-005][r17] Trace refs: O7-REQ-b99516b0-4b36-4aa1-84e4-efc07837cd95; O7-REQ-5d55db85-0a00-4354-af2a-37c9f8d5b182; O7-REQ-65c69f9e-3752-4b41-b2de-ed99092994e5 | [建材自产、废料回炉与门控对齐](#m4-construction-self-production-scrap-recycling-and-phase3-gate-alignment) | 四条指纹红线零字节漂移、9 条建材/回炉配方整除守恒且谱半径 `< 1`、既有 `maintenance_sink` 在 Hot/Paged/常驻方针/Viewer 四路径保持无条件同义且由常驻下放的 `hardware_part` 自给闭合。 | 推进目录与 SDK 报价目录回归见 [`native_tools_tests.rs`](../../../crates/oasis7_game_client_sdk/src/native_tools_tests.rs) 及 `supply_chain_progression` 内置单测（`#11857` `695ad34`），无手工注料基线世界硅脉采掘→建材自产→`Assembler MK1`→`hardware_part`→`control_chip` 端到端、默认 Profile 目录与 HTTP 节点重启恢复回归见 [`supply_chain_flywheel_tests.rs`](../../../crates/oasis7_world_service/src/ordinary_starter/supply_chain_flywheel_tests.rs)、[`legacy_claim_tests.rs`](../../../crates/oasis7_world_service/src/ordinary_starter/legacy_claim_tests.rs) 与 [`participant_ordinary_starter_flywheel.rs`](../../../crates/oasis7_chain_http_host/src/host/execution_bridge/tests/participant_ordinary_starter_flywheel.rs)。 | `#11857` 与 `#11829` 终态切流 PR 的零指纹差异校验、基线硅脉原位开采、首厂→装配机→`hardware_part`→组件端到端流水与多路径同义断言。 | 代码与基线切流已合入 `main`，统一交由 `#11048` L4B/L5 真人长周期经济体验验收；自动化守恒回归不代签真人留存。 |

[r1]: industrial-resource-flow-contract.prd.md#industrial-quote-ledger-semantics
[r2]: industrial-resource-flow-contract.design.md#industrial-quote-calculation-design
[r3]: ../../product/world-rules-core-gameplay/indirect-control-agency-and-continuation.prd.md#req-wr-ia-001
[r4]: ../../product/world-rules-core-gameplay/prd.md#跨资源承诺、失效与重复提交边界
[r5]: ../../product/world-rules-core-gameplay/first-session-and-continuation.prd.md#req-first-industrial-005
[r6]: ../../product/world-rules-core-gameplay/first-session-and-continuation.prd.md#req-first-industrial-002
[r7]: ../../product/world-rules-core-gameplay/root-sc-status-and-ownership.prd.md#root-sc16-runway
[r8]: ../../product/world-rules-core-gameplay/root-sc-status-and-ownership.prd.md#root-sc21-quantum
[r9]: ../../product/world-rules-core-gameplay/playability-evidence-and-claim-boundaries.prd.md#req-wr-pe-001
[r10]: ../../product/world-rules-core-gameplay/first-session-and-continuation.prd.md#req-first-branch-001
[r11]: ../../product/world-rules-core-gameplay/mature-world-progression.prd.md#req-wr-mw-002
[r12]: ../../../crates/oasis7_simulator/src/tests/kernel_regressions.rs
[r13]: ../../../testing-manual.md
[r14]: ../../../crates/oasis7_runtime/src/tests/market_quote_decision_preview.rs
[r15]: ../../../crates/oasis7_runtime/src/tests/economy_module_validation_tests.rs
[r16]: ../../product/world-rules-core-gameplay/governed-regional-capabilities-and-extensions.prd.md#req-wr-gr-001
[r17]: ../../product/world-rules-core-gameplay/mature-world-progression.prd.md#req-wr-mw-005
[r18]: ../../product/world-rules-core-gameplay/frontier-expansion-and-world-information-boundaries.prd.md#req-wr-fi-002
[r19]: ../../product/world-rules-core-gameplay/market-normal-state-and-emergency-supply.prd.md#req-wr-es-001
[r20]: ../../product/world-rules-core-gameplay/frontier-expansion-and-world-information-boundaries.prd.md#req-wr-fi-003
[r21]: ../../product/world-rules-core-gameplay/market-normal-state-and-emergency-supply.prd.md#req-wr-es-002
[r22]: ../../product/world-rules-core-gameplay/market-normal-state-and-emergency-supply.prd.md#req-wr-es-004
[r23]: industrial-resource-flow-contract.prd.md#m4-construction-recycling-and-phase3-gating-boundary
