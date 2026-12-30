# SC-32 开放制度 WASM 纵向样板与 institution-migration-v1 系统设计

- 设计 ID：`DES-WR-SC32-V1`
- 状态：`active`（`target` 目标架构与迁移拆解合同；不表示唯一制度试点已被治理选定、运行时已激活或 `institution-migration-v1` 已达 `proven`）。
- Owner role：`runtime_engineer` / `wasm_platform_engineer`；`producer_system_designer` 与 `gameplay_designer` 审查 `SC-32` 制度边界与唯一试点激活条件，`agent_engineer` 审查命令发现与报价上下文，`blockchain_ops_engineer` 审查身份、授权与最终性边界，`qa_engineer` 审查 `test_tier_full` 迁移证据包。
- 固定审读基线：`nil-studio/oasis7@b5569221df18367113379d7eca720a45168b13a4`，2026-12-25（已完成 P0 `oasis7_wasm_abi` 净化、P1-A `SparseTableSchemaV1` 21 张稀疏表泛型化与 P1-B `oasis7_runtime::transaction` + `domains/*` 五大业务限界上下文收口）。§3 源码事实仅对应此提交；实际实现与验收证据由后续代码 PR 记录。
- 上游：[SC-32 开放制度扩展成功标准](../../product/world-rules-core-gameplay/prd.md#sc-32)、[SC-32 四项根成功标准功能状态卡][r1]、[world-runtime Kernel 与制度模块边界](../prd.md#kernelgoverned-physics-与-institution-module-边界)。

## 1. 问题、目标与非目标

<a id="sc32-exemplar-scope"></a>
### 开放制度纵向样板的有界目标

Trace refs: O7-REQ-90614e34-bbc7-42df-b355-7ce0b34ccdc3, O7-REQ-f081f96d-f95a-4538-b0b7-3edf23ff772a, O7-REQ-96cb1655-2ca3-445f-af2e-9f113e6f3e8e, O7-REQ-70e55a1f-7087-41e8-918d-7d1989c0155a。

在 P0/P1 分层收口后，L0 [`oasis7_wasm_abi`](../../../crates/oasis7_wasm_abi/src/lib.rs) 已净化为纯沙箱与规范编解码原语，[`oasis7_world_incremental_core`](../../../crates/oasis7_world_incremental_core/src/incremental_sparse_table.rs) 已沉淀 `SparseTableSchemaV1` 泛型稀疏表，[`oasis7_runtime::domains::institutions`](../../../crates/oasis7_runtime/src/domains/institutions/mod.rs) 已集中收拢存量社会制度协调器。但存量 `EconomicContract`、`Alliance`、`Organization` 与 `War` 仍绑定在闭合的 L0 [`Action`](../../../crates/oasis7_agent_api/src/world_action/action.rs) 枚举与顶层 [`WorldState`](../../../crates/oasis7_world_state/src/state.rs) 专属字典上：若缺少一份打通“命令实例寻址 → Owner-Bound 预算可读与免费门 → 层二通用托管守恒适配器 → 层三 WASM 制度状态机 → 提交后 Durable Outbox → 旧快照/回放兼容”的单一纵向样板，后续 ~18.9k 行制度代码外迁要么退化为继续堆砌核心 `Action`/`WorldState` 字段，要么在半双写与全局 `module_id` 串写中破坏单世界连续性。

本设计的目标是：

1. **承接 `SC-32` 四类互斥冻结与非抢跑治理原则**：将 `Governance=Kernel keep`、`War=Defer`、`Alliance=Compatibility keep`、`EconomicContract=Compatibility keep` 的运行时判定与新增冻结护栏落为明确设计合同；给出 `EconomicContract` 与 `Alliance` 两条 `Compatibility keep` 候选接缝的对称架构映射，并以托管/条款分离型参考样板冻结 `institution-migration-v1`（`AC-43` / `PRD-WORLD_RUNTIME-045`）的七项技术证明闭环，**不越权代替治理批准的 activation boundary 选择唯一 pilot**。
2. **确立 P0/P1 之后的三层宿主-WASM 制度分工**：层一（引擎底座）负责 `ModuleCommandEnvelope`、`CapabilityGrantV2`、`ExecutionTransaction` / `TrustedCommandStage`、`(world_id, module_id, instance_id)` 稀疏表持久化与 Durable Outbox；层二（权威核心业务与受托适配器）仅保留资源/货币守恒托管（Escrow/Hold）、主体身份与 `CapabilityBudgetAccount` 核算、治理激活生命周期及 `Compatibility keep` 历史读/回放适配器；层三（WASM 制度模块）独占版本化 `namespace:command`、制度条款状态机与有界 `EffectIntent` 提案。
3. **闭合命令实例寻址、零扣费门与提交后 Outbox 三处 `partial` 缺口，并冻结 P3 有序代码切片计划（`P3-1`～`P3-4`）**：消除 `module_id` 全局回退、补齐全生产入口 `preview/stale/deny/no_effect` 零扣费不变量与玩家四态预算读面、冻结 `(world_id, execution_receipt_id, effect_id)` 幂等账本，并将实施拆解为满足 `PR Boundary Gate`（单 PR `<= 6` Crates、环跨度 `<= 2`）的四个串行代码子切片。

**非目标（Non-Goals）：**

- 不在本文中选定或隐式启用 `Alliance` 或 `EconomicContract` 作为当前已激活的 `SC-32` 唯一 pilot；未获治理批准的 activation boundary 前，两者在运行时均保持 `Compatibility keep`。
- 不改变 `Governance=Kernel keep` 与 `War=Defer` 的分类，不重启战争玩法，也不删除或改写既有 native `EconomicContractState` / `AllianceState` 历史快照与事件回放语义。
- 不引入一次性 ECS 重写、动态 World Database、跨分片独立最终性或多条世界时间线（遵守 `AC-46`）。
- 不冻结具体玩法费率、税点、声誉奖惩数值或前端像素排版。

## 2. 上游约束与相关角色

产品层 [`SC-32`](../../product/world-rules-core-gameplay/prd.md#sc-32) 与 [`root-sc-status-and-ownership.prd.md`][r1] 拥有四类制度互斥分类、唯一试点治理激活前提、玩家可见预算可解释性及跨版本连续性承诺；[`world-runtime` PRD](../prd.md#kernelgoverned-physics-与-institution-module-边界)（`AC-42`～`AC-46`、`PRD-WORLD_RUNTIME-045`）拥有 L0–L3 四层执行边界、能力状态口径（`current`/`partial`/`target`/`proven`）与 `institution-migration-v1` 七项最低验收合同；[`WASM 开放制度扩展合同`](../wasm/wasm-open-institution-extension-contract.md)拥有 `namespace:command`、`CommandSchemaDescriptor` 与 `CapabilityGrantV2` wire 约束；P2P 与 Viewer 分别拥有共识最终性与目标 UI 呈现（[`Viewer SC-32 目标读面`](../../world-simulator/viewer/viewer-governance-targets-uiux.design.md#t-gov-03-sc32-pilot)）。

### 2.1 需求承接与分配表

| 上游 requirement / product AC / professional acceptance（path#fragment） | 具体 obligation 与适用条件 | 本设计条款（path#anchor） | 外部 owner / dependency | 明确排除或未覆盖范围 |
| --- | --- | --- | --- | --- |
| [SC32-institution][r1]；Trace refs: O7-REQ-90614e34-bbc7-42df-b355-7ce0b34ccdc3 | 既有 native `Alliance`、`War`、`Governance`、`EconomicContract` 精确落入四类互斥映射；未完成分类与治理激活前冻结新增 native 制度 `Action`/`WorldState` 顶层字段 | [四类互斥冻结与候选评估][r11] | 产品 `SC-32` 分类权威；Rust 分层与 PR 边界门禁 | 不改写既有 `Compatibility keep` 历史事件，不隐式改类 `War` 或 `Governance` |
| [SC32-pilot][r2]；Trace refs: O7-REQ-f081f96d-f95a-4538-b0b7-3edf23ff772a | 治理批准的 activation boundary 在 `Alliance`/`EconomicContract` 中择一转为唯一 `Module candidate`，另一保持 `Compatibility keep`；模块不绕过 L0 守恒与 L1 护栏 | [三层宿主-WASM 纵向样板架构][r12] | 治理激活提案与 `module_lifecycle`；通用托管守恒适配器 | 本文仅冻结纵向样板架构与双候选映射，不代替治理作出试点选择 |
| [SC32-pilot][r2]；Trace refs: O7-REQ-f081f96d-f95a-4538-b0b7-3edf23ff772a | 保留旧快照、旧回放、既有玩家结果与单世界时间线；覆盖版本/ABI 兼容、失败回滚与有序迁移拆解，不绑定 ECS/World DB/分片 | [受治理激活、旧快照兼容与 P3 拆解][r17] | `oasis7_world_state` 快照/日志编解码；`oasis7_wasm_abi` 版本兼容门 | 不承诺一次性删除旧 native `Action` 或重写 `WorldState` 为 ECS |
| [SC32-budgetread][r3]；Trace refs: O7-REQ-96cb1655-2ca3-445f-af2e-9f113e6f3e8e | `CapabilityGrantV2` owner-bound 预算对玩家/Agent/API 暴露一致的 `owner/payer`、报价单位、四态可负担性与 `unknown/degraded` 原因，并与 `Electricity`/`Data` 资源费分离 | [Owner-Bound 预算投影与可读性][r14] | `domains::capability_authz`、`oasis7_world_projection`、Viewer `SC32-budgetread` 读面 | 不冻结具体预算单价公式，不以执行预算替代玩家委托业务限额 |
| [SC32-budgetcommit][r4]；Trace refs: O7-REQ-70e55a1f-7087-41e8-918d-7d1989c0155a | 全适用入口的 `preview`、`stale`、`deny`、`no_effect` 零扣费；accepted 效果、预算扣减与 receipt 同根单次原子结算；重试/重连/恢复/回放不双扣且不发 replay credit | [全入口免费门与单根原子单次结算][r15] | `TrustedCommandStage` / `ExecutionTransaction`、`CapabilityBudgetAccount` | 外部系统物理端到端送达仍走提交后 Outbox 至少一次投递加幂等键 |
| [REQ-DWE-001][r5]；Trace refs: O7-REQ-cf672e18-ed16-42a3-9338-ab7b965ac607 | 同构件不同 `instance_id` 并行执行不串写，命令目录、授权、状态读写、事件与回执统一绑定 `(world_id, module_id, instance_id)` 及受治理版本摘要，缺证或越界原子零效果拒绝 | [双实例精确寻址与确定性准入][r13] | `oasis7_wasm_abi` 目标信封、P2P 排序输入与验证者确定性重执行 | 单机 fixture root 一致不代签多验证者 BFT 全链路组合证据 |
| [REQ-DCS-002][r6]；Trace refs: O7-REQ-3f7d612d-5a6a-4d6d-bb0e-722c44d986f4 | 提交后外部效果经 `(world_id, execution_receipt_id, effect_id)` 持久 Outbox 去重、同键异载荷 `effect_id_conflict` fail-closed、回放不重发，持久 `StatusUnknown` 遵守 G1 代际围栏核对原件 | [提交后 Durable Outbox 与代际恢复][r16] | `oasis7_cas` / G1 代际提交判定、P2P 跨节点状态同步 | 本地 Outbox 恢复与回放测试不代签跨验证人切换组合验收 |
| [SC32-pilot][r2]；Trace refs: O7-REQ-f081f96d-f95a-4538-b0b7-3edf23ff772a | 在 `P3-1..P3-4` 收口且严守单试点串行排他门（`pilot_exclusivity_violation`）与 `War=Defer` 前提下，定义风暴互助保险池、走廊通行分红宪章与星区减灾/共享精炼巨构银团三大和平共建制度样板 | [和平共建制度样板串行目录](#sc32-peacetime-institution-catalog) | 受治理激活提案、`KernelEscrowAdapter`、`SparseTableSchemaV1` 与 `DurableEffectOutboxRecordV1` | 已实现待治理激活验证（见 `#11287` / `#11262` / `#11306` / `#11110`）；绝不并发绕过唯一试点门，不新增 `WorldState` 顶层字段 |

## 3. 当前状态、目标状态与差距

遵守 `AC-42` 状态口径，以下事实均基于固定基线 `b5569221` 静态源码审读，未将局部组件或规划 fixture 表述为 `proven`：

| 能力面 | 基线状态 | 当前基线事实（`b5569221`） | `institution-migration-v1` 目标状态（`target`） | 核心差距与归属切片 |
| --- | --- | --- | --- | --- |
| 存量制度与分层底座 | `current` | P0 已清空 [`oasis7_wasm_abi`](../../../crates/oasis7_wasm_abi/src/lib.rs) 业务泄漏；P1-A 已在 [`incremental_sparse_table.rs`](../../../crates/oasis7_world_incremental_core/src/incremental_sparse_table.rs) 统一 21 张稀疏表；P1-B 已将 [`economic_contract_admission.rs`](../../../crates/oasis7_runtime/src/domains/institutions/economic_contract_admission.rs)、[`economic_contract_settlement.rs`](../../../crates/oasis7_runtime_paged_domain_steps/src/domains/institutions/economic_contract_settlement.rs)、[`gameplay_alliance_admission.rs`](../../../crates/oasis7_runtime/src/domains/institutions/gameplay_alliance_admission.rs) 等收拢至 `domains/institutions/`，静态护栏 [`check-rust-hygiene.py`](../../../scripts/check-rust-hygiene.py) 已锁死反向依赖。 | 保持 `Alliance` / `EconomicContract` 原路径 `Compatibility keep` 零语义扩张；新增制度语义一律走层三 WASM 实例 + 层二通用守恒适配器。 | 缺少面向制度模块受限托管（Escrow/Hold）的通用层二窄接口与受治理试点激活开关（归 `P3-4`）。 |
| 命令实例寻址（`AC-45`） | `partial` | 安装、升级、Tick 与快照已保留 `instance_id`；但 [`domains/capability_authz/catalog.rs`](../../../crates/oasis7_runtime/src/domains/capability_authz/catalog.rs) 的 `CapabilityCatalogEntry`、[`world/cognition_command.rs`](../../../crates/oasis7_runtime/src/world/cognition_command.rs) 的 `ModuleCommandCostQuoteV1` 及 `TrustedCommandStage` 命令态状态查找仍按 `module_id` / `module_version` 索引。 | 目录、报价、`CapabilityAudience`、命令信封、模块实例状态表、事件与回执全链路以 `(world_id, module_id, instance_id)` 为逻辑主键，同 artifact 双实例零串写。 | 命令路径尚缺 `instance_id` 一等必选绑定与双实例隔离回归（归 `P3-1`）。 |
| 预算可读性与免费门 | `partial` | `CapabilityBudgetAccount` 已按 `(subject, grant_id)` 独立核算 `remaining/reserved/spent`；[`cognition_command.rs`](../../../crates/oasis7_runtime/src/world/cognition_command.rs) 提供 `preview_governed_module_command` 与 `no_effect` 丢弃克隆免费门，但内部仍依赖整份 `self.clone()`，且直接调用 `execute_trusted_module_command` 的适配器未统一经过该门；目录/报价尚未输出四态可负担性与显式 `owner/payer`。 | `TrustedCommandStage` 原生内聚 `preview/stale/deny/no_effect` 零扣费守卫（消除整份 `World` 克隆）；投影层统一输出 `owner/payer`、四态 `affordability` 及与 `Electricity`/`Data` 分离的费用明细。 | 需收口全入口免费门并补齐 `WorldServiceProjection` / API / Agent 预算读面（归 `P3-2`）。 |
| 提交后 Durable Outbox | `partial` | [`world/cognition_feedback.rs`](../../../crates/oasis7_runtime/src/world/cognition_feedback.rs) 已有 cognition 专用 `feedback_outbox`，`ingest_receipt` 已迁入 typed prepared delta；但通用模块外部效果尚无绑定 `(world_id, execution_receipt_id, effect_id)` 与载荷摘要冲突锁定的持久 Outbox 账本。 | 同根提交原子落盘 `DurableEffectOutboxRecordV1`；确定性派生 `effect_id`，同键同载荷幂等去重、同键异载荷 `effect_id_conflict` 拒绝，崩溃恢复重投未确认项而回放零重发。 | 需建立基于 `SparseTableSchemaV1` 的通用效果 Outbox 表与冲突状态机（归 `P3-3`）。 |
| `institution-migration-v1` 证明包 | `target` | [`doc/world-runtime/prd.md`](../prd.md#kernelgoverned-physics-与-institution-module-边界) `PRD-WORLD_RUNTIME-045` 已冻结契约 ID 与七项判据，但 `tests/fixtures/world_runtime/institution-migration-v1/` 与报告生成器尚未落地。 | 受治理激活边界控制下的参考制度 WASM 模块、双实例与旧快照兼容套件及内容寻址证据包完整可复跑。 | 需在 `P3-1`～`P3-3` 底座闭合后交付端到端样板与报告（归 `P3-4`）。 |

## 4. 边界与结构

<a id="sc32-classification-freeze"></a>
### 4.1 四类制度互斥冻结与双候选纵向样板评估

所有现存与新增社会制度能力严格服从以下四类互斥矩阵，任何未完成跨角色分类的制度需求均在编译与评审边界拒绝进入核心 `Action` 或 `WorldState`：

| 制度面 | `SC-32` 权威分类 | 允许的演进边界 | 硬性禁止项 |
| --- | --- | --- | --- |
| `Governance` | `Kernel keep` | Runtime 强制维护授权链、宪制保护底线、最终性与反滥用护栏；具体普通治理议题记录沿[治理分类设计](governance-classification-and-constitutional-execution.design.md)落在受治理模块状态 | 禁止由 WASM 模块关闭或绕过 L0/L1 护栏；禁止把具体政治参数硬编码为不可治理常量 |
| `War` | `Defer` | 仅维持既有 [`war_declaration_admission.rs`](../../../crates/oasis7_runtime/src/domains/institutions/war_declaration_admission.rs) / [`war_declaration_quote.rs`](../../../crates/oasis7_runtime/src/domains/institutions/war_declaration_quote.rs) 历史回放与既有错误语义 | 禁止在本阶段选为 `SC-32` 试点，禁止新增原生宣战/结算动作或状态字段 |
| `EconomicContract` | `Compatibility keep`（唯一试点候选 A） | 既有 `Open/Accept/SettleEconomicContract` 与 `WorldState.economic_contracts` 冻结新增语义；仅当治理激活边界选中时，新版本条款作为受治理 WASM 制度实例激活 | 选中前禁止宣称已外迁；若治理选中 `Alliance`，则本项全程保持 `Compatibility keep` |
| `Alliance` | `Compatibility keep`（唯一试点候选 B） | 既有 `Form/Join/Leave/DissolveAlliance` 与 `WorldState.alliances` 冻结新增语义；仅当治理激活边界选中时，新版本章程与成员状态作为受治理 WASM 制度实例激活 | 选中前禁止宣称已外迁；若治理选中 `EconomicContract`，则本项全程保持 `Compatibility keep` |

**双候选接缝对称性与纵向参考样板选择：**

为满足父单“先完成单一合约/联盟纵向样板与设计审读”并严守“不代替治理选定唯一 pilot”的红线，下表证明两条候选接缝在层一/层二共享完全相同的宿主机制，仅层三 WASM 命名空间与层二守恒校验谓词不同：

| 架构维度 | 候选 A 参考样板：`inst.escrow_exchange`（对应 `EconomicContract` 演进方向） | 候选 B 对称映射：`inst.alliance_charter`（对应 `Alliance` 演进方向） |
| --- | --- | --- |
| 层三 WASM 独有状态（`Canonical-CBOR`） | 提议条款摘要、签署方集合、托管腿明细、到期时间与履行状态机（`Draft/Offered/Accepted/Fulfilled/Cancelled/Expired`） | 联盟章程摘要、席位角色表、申请/邀请队列与章程修订状态机（`Forming/Active/Dissolving/Dissolved`） |
| 层三命令集（`namespace:command`） | `propose_terms`、`accept_terms`、`settle_escrow`、`cancel_or_expire` | `propose_charter`、`join_member`、`leave_member`、`dissolve_charter` |
| 层二通用守恒/不变量窄接口 | `KernelEscrowAdapter`：校验参与方存活、位置/Data 方向权限，执行多腿 `ResourceStock` 原子托管锁定、释放或交割守恒 | `KernelMembershipHoldAdapter`：校验参与方存活、单主体互斥归属索引（或章程保证金托管）与活跃冲突冻结守卫 |
| 提交后 Durable Outbox 负载 | 合同成立/交割/到期外部审计回执通知（`contract_lifecycle_notice.v1`） | 联盟成立/成员变更/解散外部审计回执通知（`alliance_lifecycle_notice.v1`） |
| Legacy `Compatibility keep` 隔离 | 旧 `WorldState.economic_contracts` 仅服务激活前已存在记录的读取、到期与回放；新样板绝不双写该表 | 旧 `WorldState.alliances` 仅服务激活前已存在联盟的读取与回放；新样板绝不双写该表 |

下文及 `institution-migration-v1` 基础夹具以资源守恒约束更严苛（同时覆盖双腿托管守恒、多主体授权、预算扣减与外部通知）的 **`inst.escrow_exchange` 为主参考技术样板**；所有层一/层二接口均对制度语义完全中立，治理激活提案可在 `EconomicContract` 或 `Alliance` 中任择其一挂载，而无需二次修改引擎框架。

<a id="sc32-three-tier-vertical-exemplar"></a>
### 4.2 三层宿主-WASM 纵向样板架构

```
+-----------------------------------------------------------------------------------+
| 层三：WASM SC-32 开放制度模块（no_std + Canonical-CBOR，零系统时钟/RNG/直接写状态） |
|  - 命名空间与版本化命令：inst.escrow_exchange:{propose_terms, accept_terms, ...}   |
|  - 实例私有状态：仅读写 (world_id, module_id, instance_id) 作用域下的组件/状态字节   |
|  - 有界效果提案：仅输出带 cap_slot 的 EscrowIntent / EmitEvent / OutboxIntent      |
+-----------------------------------------+-----------------------------------------+
                                          | ModuleCommandEnvelope + EffectIntent[]
                                          v
+-----------------------------------------------------------------------------------+
| 层二：Native Rust 权威核心业务与受托守恒适配器（oasis7_runtime::domains/*）         |
|  - capability_authz：验签 CapabilityGrantV2、owner_binding、预算预留与四态报价投影  |
|  - monetary / institutions::escrow_adapter：校验 L0 资源非负与逐币种/资源总和守恒    |
|  - module_lifecycle：校验 governed activation_epoch、artifact_hash 与唯一试点门禁   |
|  - institutions::legacy_compat：维持未选制度及历史存量记录的只读查询与事件回放       |
+-----------------------------------------+-----------------------------------------+
                                          | Typed Prepared Delta (无整份 World clone)
                                          v
+-----------------------------------------------------------------------------------+
| 层一：Native Rust 引擎基础设施底座（abi / transaction / incremental_sparse_table）  |
|  - oasis7_wasm_abi：规范 CBOR 信封、CommandSchemaDescriptor 与 CapabilityGrantV2    |
|  - oasis7_runtime::transaction：TrustedCommandStage / RootInstallContext 单点提交   |
|  - oasis7_world_incremental_core：SparseTableSchemaV1 持久化实例状态与 Outbox 页树  |
+-----------------------------------------------------------------------------------+
```

各层硬性准入判据：

1. **层一零新增业务感知**：`oasis7_wasm_abi` 严禁出现具体业务/制度概念，`oasis7_runtime::transaction` 与 `oasis7_runtime::domains` 单向依赖边界由 [`scripts/check-rust-hygiene.py`](../../../scripts/check-rust-hygiene.py) 静态门禁强制拦截；`oasis7_world_incremental_core` 仅保留既有 `Compatibility keep` 存量稀疏表适配（如历史 `contract_pair_last_success_settled_at`），禁止为新制度再手写业务专属稀疏表家族（一切新制度实例状态与 Outbox 统一复用泛型 `SparseTableSchemaV1`）。
2. **层二只管守恒、身份与生命周期，不管条款分支**：层二 `KernelEscrowAdapter` 只验证“托管池与当事账户在本次转换前后的每种 `ResourceKind` / 代币总量严格守恒、无负余额、转出方具备当前有效授权”，不解析合同违约条件、分期规则或章程投票细则。
3. **层三零特权逃逸**：WASM 模块运行于确定性 Fuel 与线性内存限额内，任何未在 `ModuleManifest` 中声明 `cap_ref` 或超出 `CapabilityGrantV2.scope`（含 `instance_id`、`namespace`、`resource_selector`、`max_payload_bytes`）的 `EffectIntent` 一律在 `TrustedCommandStage` prepare 阶段整批拒绝。

## 5. 关键运行流程

<a id="sc32-instance-addressing"></a>
### 5.1 双实例精确寻址与受治理准入（承接 `AC-45` / `REQ-DWE-001`）

1. **唯一逻辑主键**：一切面向制度模块的命令寻址、能力目录、报价、状态存储、领域事件与执行回执，统一使用三元组 `InstanceKeyV1 = (world_id, module_id, instance_id)` 作为逻辑主键，并在执行点强绑定受治理激活快照 `(module_version, artifact_hash, manifest_hash, schema_version, schema_hash, activation_epoch)`。即使是业务上的单例制度，也必须分配显式稳定的 `instance_id`（如 `inst-escrow-primary-v1`），严禁回退到按 `module_id` 读写全局槽位。
2. **外层受信注入而非 Payload 自报**：`ModuleCommandTargetV1` 位于宿主受信信封与 `CapabilityAudience`（`target_kind = "module_instance"`, `target_id = Some(instance_id)`）外层；WASM 沙箱内的 `ModuleContext` 由宿主注入该精确 target，payload 内任何自报的 `caller`、`instance_id` 或 `world_id` 均不作为权限或路由依据。
3. **双实例并行隔离**：当同一 `artifact_hash` 安装为两个激活实例 `instance_a` 与 `instance_b` 时：
   - `capability_context_for_agent` 在快照头校验 `(world_id, branch_id, finality_epoch)` 一致性，解除现行 [`catalog.rs`](../../../crates/oasis7_runtime/src/domains/capability_authz/catalog.rs) 对不同 `target_id` 的单一 `first_audience` 拒绝限制，改为在每条 `CapabilityCatalogEntry` 上显式携带精确 `instance_id` 与仅匹配该实例 `CapabilityGrantV2.audience` 的 `eligible_grant_ids`；
   - 针对 `instance_a` 的授权令牌、报价单或幂等请求重放到 `instance_b` 时，在进入沙箱前以 `target_instance_mismatch` 确定性拒绝；
   - 模块状态读写落在以 `(module_id, instance_id)` 复合键索引的 `SparseTableSchemaV1` 状态页中，两实例连续交替执行在状态树、事件流与回执根上互不覆盖。
4. **受治理唯一试点门禁**：当模块声明属于 `SC-32` 制度扩展类别（`institution_pilot_class`）时，`TrustedCommandStage` 在准入前核验当前 committed height 的治理激活记录：若治理尚未批准任何 `SC-32` 试点、当前 `activation_epoch` 未生效，或请求试图同时激活第二个 `Compatibility keep` 制度类别，均在沙箱外返回 `pilot_not_activated` / `pilot_exclusivity_violation`，零状态与预算副作用。

<a id="sc32-owner-budget-projection"></a>
### 5.2 Owner-Bound 预算投影与四态可读性（承接 `SC32-budgetread`）

1. **三类账本硬隔离**：
   - **能力执行预算（`CapabilityBudgetAccount`）**：按 `(subject, grant_id)` 绑定 `owner_binding`（实际控制人/组织权威主体）与显式 `payer_subject`，记录 `remaining_units / reserved_units / spent_units`，仅计量受治理能力调用配额；
   - **模块资源运行费（`Electricity` / `Data`）**：按受治理计量表对显式签署或受托的合法资源 `resource_payer` 结算，不静默转嫁给无关 `artifact_owner`，也不混入 `CapabilityBudgetAccount`；
   - **制度业务本金托管（Escrow Principal）**：仅在特定制度命令显式声明 `EscrowHoldEffectIntentV1` 时由当事主体账户锁定或交割。
2. **四态可负担性（Affordability）统一派生**：报价与目录投影对每次候选命令确定性输出以下四态之一及 `reason_code`、`next_action`：
   - `affordable`：授权有效、`owner/payer` 身份与当前代际匹配、执行预算 `remaining_units >= quoted_units` 且适用资源费余额充足；
   - `insufficient`：授权与身份均有效，但 `CapabilityBudgetAccount` 剩余单位或资源费账户余额低于本次报价上界，明确指出缺口账本与差额；
   - `unknown`：所需治理激活快照、报价基准或跨代恢复索引在当前只读锚点不可证明（例如未完成恢复闸门），严禁降级猜测为 `affordable` 或 `0` 成本；
   - `degraded`：底层本地观测或辅助推荐上下文降级，但权威账本与激活版本仍可核验；读面必须显式提示降级范围，不允许自动代签高风险不可逆提交。
3. **跨端同源投影与编译依赖向**：保持单向编译拓扑，`oasis7_world_projection`（不反向依赖 `oasis7_runtime` 或 `oasis7_wasm_abi`）持有纯状态到 `OwnerBudgetQuoteViewV1` 的响应 DTO 与编解码；活 `World` 上的实时报价组装与目录水合由 `oasis7_runtime::domains::capability_authz` 与 `oasis7_world_service` 完成，Viewer、pure API 与 Agent 共用同一输出契约，不在客户端或 LLM Adapter 内各自重算余额或推断付款人。

<a id="sc32-zero-debit-and-single-commit"></a>
### 5.3 全入口免费门与单根原子单次结算（承接 `SC32-budgetcommit`）

1. **全入口统一零扣费门（Zero-Debit Free Gate）**：将原 `cognition_command.rs` 外层依赖整份 `World` 克隆的免费门下沉内聚至 `TrustedCommandStage` 统一根事务边界，覆盖 cognition 编排、provider loopback、World Service 及直接 trusted 命令入口：
   - **`preview`**：执行完整签名、目录、新鲜度、`instance_id`、授权链与预算充足性预检，不进入提交安装，不扣预算、资源费、nonce 或产生事件；
   - **`stale`**：报价 `valid_until_tick < current_tick`、目录快照摘要漂移、`owner_binding/generation` 变更或激活纪元切换时，在沙箱前拒绝，零扣费；
   - **`deny`**：`CapabilityGrantV2` 缺失、过期、撤销、作用域不匹配或层二守恒预检拒绝时，不消耗 `CapabilityBudgetAccount` 或当事资源本金；
   - **`no_effect`**：沙箱执行完成但未产生任何受认可的实例状态变更、受治理领域事件或有效 `EffectIntent`（或输出被判定为空操作）时，直接丢弃 `TrustedCommandStage` 局部暂存缓冲区，不扣减执行预算、不推进消费槽位、不伪造业务生效 receipt。
2. **单根提交点（Single Commit Point）**：仅当沙箱输出、schema 校验、`KernelEscrowAdapter` 守恒校验、预算扣减、模块实例稀疏表更新、canonical journal 事件、`InstitutionExecutionReceiptV1` 与 `DurableEffectOutboxRecordV1` 全部在 `TrustedCommandStage` prepare 通过后，才经单一 `RootInstallContext` 不可失败地一次性安装。prepare 期间任一环节失败（含内存预算、序列化或容量超限）均完整丢弃业务暂存，不留下半笔托管扣款、事件 ID 空洞或孤儿预算预留。
3. **幂等重试与回放零双扣 / 零套利**：每个可重试命令以语义操作键 `CommandOperationKeyV1 = (world_id, instance_id, subject_id, grant_id, operation_nonce)` 绑定 `canonical_input_hash`：
   - 同键同输入重试、断线重连查询或快照恢复后重查：直接返回已提交的原 `InstitutionExecutionReceiptV1`（`disposition = "idempotent"`），不再进入沙箱、不二次扣减预算或托管本金，也不因重放发放任何“回放返还额度（replay credit）”；
   - 同键异输入：以 `idempotency_conflict` 原子拒绝。

<a id="sc32-durable-outbox-and-recovery"></a>
### 5.4 提交后 Durable Outbox 幂等与 G1 代际恢复（承接 `AC-43` 第 7 项 / `REQ-DCS-002`）

1. **确定性 `effect_id` 派生与持久化键**：制度模块请求的任何提交后外部通知或跨边界受托回执，在根事务 prepare 阶段转换为 `DurableEffectOutboxRecordV1` 并与业务状态同代际落盘。幂等主键固定为 `(world_id, execution_receipt_id, effect_id)`，其中：
   - `effect_id = BLAKE3("o7.sc32.outbox.effect.v1" || world_id || execution_receipt_id || effect_ordinal_be64 || effect_kind || canonical_target_payload_bytes)`；
   - 记录同时绑定 `descriptor_hash`、`pre_state_root`、`post_state_root`、`intent_hash`、`dispatch_state`（`Queued | Dispatched | Acked | ConflictFrozen`）与可选 `external_ack_receipt`。
2. **去重、冲突熔断与回放隔离**：
   - **同键同载荷**：投递器或外部确认回写遇到相同 `(world_id, execution_receipt_id, effect_id)` 且 `(descriptor_hash, intent_hash, canonical_target_payload_hash)` 完全一致时，幂等合并/去重，不重复产生业务状态变更；
   - **同键异载荷（`effect_id_conflict`）**：若任何写入或回执确认试图在相同主键下绑定不同的 `descriptor_hash`、`intent_hash` 或目标载荷摘要，必须立即以 `effect_id_conflict` fail closed，保留原记录并标记冲突审计告警，严禁覆盖原记录或向外投递冲突载荷；
   - **崩溃重启 vs Canonical Replay**：节点崩溃重启后，Outbox 调度器可对仍处于 `Queued | Dispatched` 的已提交记录执行至少一次（at-least-once）重投，由下游凭稳定幂等键去重；而 **canonical journal replay 仅确定性重建 Outbox 账本状态，绝不触发沙箱执行或向外重发任何外部副作用**。
3. **`StatusUnknown` 与 G1 代际围栏**：若底层持久化在代际指针切换附近返回 `StatusUnknown`，Runtime 严格遵循[代际持久化恢复合同](../prd.md#runtime-generation-persistence-contract)（G1）立即围住旧 `World` 实例的一切后续写入，先核对最新持久代际是否已包含该 `execution_receipt_id`：已提交则按新代际恢复原 receipt 与 Outbox 记录；确认未提交才允许在恢复后的新鲜快照上重新裁决，绝不把持久化未知谎报为“未生效/零扣费”。

## 6. 接口与数据合同

下表冻结 `institution-migration-v1` 的逻辑数据契约（均为目标演进结构，在 `P3-1`～`P3-4` 代码切片合入前不宣称为当前稳定线上 wire；所有集合按全限定键字典序排列，禁止可选字段缺省放行权限）：

| 逻辑结构 | Producer → Consumer | 关键身份与必选字段 | 顺序与幂等规则 | 失败与拒绝码 |
| --- | --- | --- | --- | --- |
| `ModuleInstanceCommandTargetV1` | 受信宿主 / World Service → `TrustedCommandStage` & WASM `ModuleContext` | `world_id, module_id, module_version, instance_id, artifact_hash, manifest_hash, activation_epoch` | 每次调用绑定当前 committed height 激活表 | `target_instance_missing`、`target_instance_mismatch`、`artifact_or_epoch_mismatch`、`pilot_not_activated` |
| `OwnerBudgetQuoteViewV1` | `domains::capability_authz` + `oasis7_world_projection` → Viewer / pure API / Agent | `subject, owner_binding, budget_payer, resource_payer, grant_id, instance_id, quoted_budget_units, quoted_electricity, quoted_data, remaining_budget_units, affordability, reason_code, valid_until_tick, next_action` | 只读确定性派生；绑定 `catalog_snapshot_id` 与 `state_root` | `unknown` / `insufficient` / `degraded` 均显式编码，不抛 panic |
| `EscrowHoldEffectIntentV1` | 层三制度 WASM → 层二 `KernelEscrowAdapter` | `instance_id, escrow_slot_id, operation (Hold\|Release\|Settle), legs[{account_id, resource_kind, delta}], cap_slot` | 同一命令内按 `(escrow_slot_id, leg_index)` 稳定排序；所有腿按资源种类净额加总必须严格为 `0` | `escrow_conservation_violation`、`escrow_insufficient_balance`、`escrow_unauthorized_party` |
| `InstitutionExecutionReceiptV1` | `TrustedCommandStage` → 持久状态 / 调用方 / 审计报告 | `execution_receipt_id, operation_key, target: ModuleInstanceCommandTargetV1, input_hash, pre_state_root, post_state_root, budget_before, budget_after, resource_fees, escrow_digest, outbox_effect_ids` | 同一 `operation_key + input_hash` 全局至多生成一份；重试原样返回 | `idempotency_conflict`、`stale`、`capability_denied`、`no_effect`（拒绝态不生成生效业务回执） |
| `DurableEffectOutboxRecordV1` | `TrustedCommandStage` → 持久 Outbox 表 / 提交后投递器 | `world_id, execution_receipt_id, effect_id, effect_ordinal, effect_kind, descriptor_hash, intent_hash, canonical_payload, post_state_root, dispatch_state, external_ack_receipt?` | 主键 `(world_id, execution_receipt_id, effect_id)`；同键同摘要幂等，异摘要熔断 | `effect_id_conflict`、`outbox_capacity_exceeded` |
| `InstitutionMigrationReportV1` | `institution-migration-v1` 验证套件 → CI 产物 / 专业评审记录 | `contract_id ("institution-migration-v1"), pilot_kind, manifest_digest, input_root, execution_receipt_digests, dual_instance_isolation_digest, budget_audit_digest, outbox_recovery_digest, snapshot_replay_root, legacy_conformance_digest` | 内容寻址只读报告包；摘要由 SHA-256 / BLAKE3 确定性生成 | 任一子报告 root 或回执不等价即整包 `failed` |

## 7. 状态、事务与持久化

1. **稀疏页树统一承载（复用 P1-A `SparseTableSchemaV1`）**：
   - 模块实例状态表与提交后 `DurableEffectOutboxRecordV1` 账本均通过 [`oasis7_world_incremental_core::incremental_sparse_table`](../../../crates/oasis7_world_incremental_core/src/incremental_sparse_table.rs) 的声明式 `SparseTableSchemaV1` / `SparseKeyV1` 接入增量状态树，复合键编码采用长度前缀无歧义分隔（`module_id_len || module_id || instance_id` 及 `receipt_id_len || receipt_id || effect_id`），**严禁在 `WorldState` 顶层新增特定制度的业务结构体字段，也严禁在 `oasis7_world_incremental` 中再手写第 22 套专用稀疏页树样板**。
   - 通用托管锁仓表（`escrow_holds`）同样以 `(instance_id, escrow_slot_id)` 为稀疏键存储受托锁定的标准 `ResourceStock`，其总额纳入世界总资产守恒对账。
2. **单一根事务生命周期**：
   - `preview` 在只读借用视图完成；`execute` 在 `TrustedCommandStage` 的借用基态 + typed sparse overlay 上完成沙箱调用、托管守恒核算、预算扣减、实例状态页变更、事件分配与 Outbox 记录构造；
   - 只有 `PreparedCommit` 构建完毕后才原子推进内存 `World` 与 `CommandWal` / 代际持久化缓冲。
3. **快照、增量检查点与回放等价**：
   - `Snapshot` 与 IWS 增量页完整包含 `(module_id, instance_id)` 状态绑定、激活纪元、`CapabilityBudgetAccount`、`escrow_holds`、幂等回执索引与 Outbox 记录；
   - 从任意受支持 checkpoint 加载快照并回放后续 canonical journal suffix，所得 `state_root`、各实例状态字节、预算余额、托管余额及 `InstitutionExecutionReceiptV1` 摘要必须与连续在线执行 `100%` 字节级一致。

## 8. 部署、安全与运行约束

- **生产二进制与确定性构建门禁**：进入受治理试点的制度 WASM 工件必须由外部 Docker canonical build pipeline 产出并附带构建收据与哈希证明；生产策略（`ReleaseSecurityPolicy`）保持 `allow_runtime_source_compile = false`、`allow_builtin_manifest_fallback = false`，禁止运行期动态编译或未签名 manifest 回退。
- **零管理后门与最小披露**：不设可绕过 `CapabilityGrantV2` 或 `KernelEscrowAdapter` 直接修改托管余额/模块状态的运维接口。公开投影仅按受众权限暴露合同/章程状态、摘要与四态预算可读性，不泄露底层私钥或跨主体私密委托断言。
- **故障隔离**：单个制度实例发生 WASM trap、Fuel 耗尽、schema 失配或预算不足时，仅原子拒绝该次命令（按协议记录无业务效果的审计事件），不影响同世界其他模块实例、未选中的 `Compatibility keep` 原生路径或工业主循环推进。

## 9. 质量与容量

| 质量维度 | 边界约束与复杂度要求 | 判定口径与验证关联 | 当前状态 |
| --- | --- | --- | --- |
| 命令寻址与去重查找 | 按 `(world_id, module_id, instance_id)` 与 `CommandOperationKeyV1` 精确键值查找，单次命令准入 `O(log N)`（有序树/稀疏页），严禁全量扫描 `journal.events` | [SC32-VERIFY-001](#sc32-verify-001)、[SC32-VERIFY-003](#sc32-verify-003) | `target` |
| 单命令载荷与效果上界 | `ModuleCommandEnvelope` 遵守控制面 `<= 4 KiB` 信封预算（大条款正文走 CAS CID 引用）；单次命令 `EscrowHoldEffectIntentV1` 腿数与 Outbox 条目数受 manifest 与 runtime 硬上限双重裁剪，超限在业务写前整批拒绝 | [SC32-VERIFY-002](#sc32-verify-002)、[SC32-VERIFY-004](#sc32-verify-004) | `target` |
| 免费门内存开销 | `TrustedCommandStage` 基于借用基态暂存局部稀疏增量，消除 `execute_governed_module_command` 整份 `World` 克隆 | [SC32-VERIFY-003](#sc32-verify-003) | `target` |
| 快照/回放/双实例确定性 | 同一输入在连续执行、快照恢复、日志回放与跨进程重启下 `state_root` / `execution_receipt_id` 一致率 `100%`（`NFR-WR-1`） | [SC32-VERIFY-001](#sc32-verify-001)、[SC32-VERIFY-005](#sc32-verify-005) | `target` |

## 10. 兼容、迁移、回滚与 P3 有序切片计划

<a id="sc32-compatibility-and-p3-slices"></a>
### 10.1 零双写兼容、存量排空与安全回滚

1. **激活前零行为漂移**：在治理批准的 `SC-32` 试点 activation boundary 到达前，原生 `EconomicContract` 与 `Alliance` 保持 `100%` 现行 `Compatibility keep` 行为；`institution-migration-v1` 仅在显式注入受治理激活证书的隔离测试世界与准入验证中运行。
2. **激活后单向分流与零双写（Zero Dual-Write）**：一旦治理在 committed height `H_act` 择一激活唯一试点（例如激活新合约制度实例，同时保持 `Alliance` 为 `Compatibility keep`）：
   - `H_act` 之前已在 `WorldState.economic_contracts` 中处于 `Open/Accepted` 的历史存量记录，继续沿原 `Compatibility keep` 结算/到期适配器走完终态（`Settled/Expired`），历史快照与旧事件回放语义一字不改；`H_act` 激活 `Sc32PilotKindV1::EconomicContract` 后，Hot（`HotContractReadWithSc32`）与 Paged（`ContractRows` / `ContractSource`）共用的 `ContractRead::sc32_new_open_frozen()` 单点以 `SC32_PILOT_CUTOVER_OPEN_FROZEN` 零状态写入拒绝新原生 `OpenEconomicContract`（`#11262`）；对称地，`H_act` 激活 `Sc32PilotKindV1::Alliance` 后，Hot（`gameplay_alliance_admission.rs`）与 Paged（`paged_tick_gameplay_alliance.rs`）共用的 `Read::sc32_new_form_frozen()` 单点以 `SC32_ALLIANCE_PILOT_CUTOVER_FORM_FROZEN` 零状态写入拒绝新原生 `FormAlliance`，同时保留既有存量联盟的 `JoinAlliance`/`LeaveAlliance`/`DissolveAlliance` 排空路径（`#11325`）；
   - 新制度契约只写入受治理 WASM 实例的 `(module_id, instance_id)` 状态与通用 `escrow_holds`，**严禁同时向旧 `WorldState.economic_contracts` 与新 WASM 实例状态双写同一笔业务**，也严禁把旧单腿有损 `OpenEconomicContract` 静默翻译成新双腿托管合约；
   - 未被选中的另一制度（如 `Alliance`）、`War=Defer` 与 `Governance=Kernel keep` 保持原分类不变。
3. **受控冻结与回滚**：若已激活的试点模块发现缺陷，通过治理执行 `admission_freeze` 或回滚至兼容修订：立即阻断新契约开立，同时保留已锁定 `escrow_holds` 的受保护到期退回/结清（drain）路径与全部已提交 `InstitutionExecutionReceiptV1` / Outbox 历史可读；严禁回退到无法解析已提交稀疏表记录的旧二进制抹除历史账本。

### 10.2 P3 后续代码实施有序切片计划（遵循 `PR Boundary Gate`）

本设计合入并完成独立架构审读后，P3 后续代码实施拆解为以下 4 个可独立编译、独立测试、单 PR `<= 6` 个 Crates 且环跨度 `max_ring - min_ring <= 2`（严格对齐 `scripts/check-pr-boundaries.sh` `crate_to_ring_static()` 静态环映射与合法 `Slice-Type` 枚举）的串行 `type:code` 子任务，全部闭合前不提前外迁其余 18.9k 行社会制度存量：

| 子切片 | 建议 Slice-Type | Allowed-Crates（PR Ring 范围） | 核心交付内容与消除的架构缺口 | 退出门禁与前置依赖 |
| --- | --- | --- | --- | --- |
| **`P3-1`：命令路径实例寻址完整性** | `Adapter` | `oasis7_wasm_abi` (L1), `oasis7_runtime` (L1), `oasis7_world_state_records` (L2), `oasis7_world_state` (L2)（4 包，跨度 `L1..L2` = 1） | 为命令目标、每条 `CapabilityCatalogEntry`（解除 `catalog.rs` 跨实例单一 `first_audience` 限制）、报价单、`CapabilityAudience` 与 `TrustedCommandStage` 状态查找补齐必选 `(world_id, module_id, instance_id)` 绑定；消除 `module_id` 全局回退，交付同 artifact 双实例并行隔离回归（闭合 `AC-45` / `#3555`）。 | 独立安全/权限评审 + 双实例零串写回归；前置：本设计（`#10942`）合入 |
| **`P3-2`：全入口免费门与 Owner-Bound 预算投影** | `Adapter` | `oasis7_wasm_abi` (L1), `oasis7_runtime` (L1), `oasis7_world_projection` (L2), `oasis7_world_service` (L2), `oasis7_agent_api` (L3)（5 包，跨度 `L1..L3` = 2；禁混入 L0 `oasis7_proto`） | 将 `preview/stale/deny/no_effect` 零扣费门内聚进 `TrustedCommandStage`（移除 `cognition_command.rs` 整份 `World` clone 并覆盖直接 trusted 入口）；在 `oasis7_world_projection` 承载纯响应 DTO/编解码，在 `oasis7_runtime` / `oasis7_world_service` 组装 `OwnerBudgetQuoteViewV1` 四态可负担性与 `owner/payer` 隔离读面。 | 独立权限/经济守恒评审 + 零扣费/单次结算回归；前置：`P3-1` 合入 |
| **`P3-3`：提交后 Durable Outbox 幂等账本** | `Dark` | `oasis7_runtime` (L1), `oasis7_world_state_records` (L2), `oasis7_world_state` (L2), `oasis7_world_incremental_core` (L2), `oasis7_world_incremental` (L2)（5 包，跨度 `L1..L2` = 1） | 基于 `SparseTableSchemaV1` 建立 `(world_id, execution_receipt_id, effect_id)` 持久 Outbox 账本；实现确定性 `effect_id` 派生、同键去重、异载荷 `effect_id_conflict` fail-closed、崩溃恢复重投与 canonical replay 零重发。 | 独立持久化/恢复评审 + Outbox 冲突与回放回归；前置：`P3-1` 合入 |
| **`P3-4`：`institution-migration-v1` 纵向样板与证据包** | `Dark`（若后续治理启用生产激活切流则另拆 `<= 600` LOC `Cutover`） | `oasis7_wasm_abi` (L1), `oasis7_runtime` (L1), `oasis7_builtin_wasm_modules` (L1), `oasis7_world_state_records` (L2), `oasis7_world_state` (L2), `oasis7_world_incremental_core` (L2)（6 包，跨度 `L1..L2` = 1） | 交付层二通用 `KernelEscrowAdapter` 与 `escrow_holds` 稀疏表绑定、受治理激活唯一试点排他门、参考制度 WASM 样板模块及 `tests/fixtures/world_runtime/institution-migration-v1/` 内容寻址报告包，完整跑通七项迁移证明与旧 `Compatibility keep` 共存回归（闭合 `AC-43` / `PRD-WORLD_RUNTIME-045`）。 | 独立架构/安全/持久化联合评审 + `test_tier_full` 证据摘要回写；前置：`P3-2`、`P3-3` 合入 |

> **熔断与后续批量迁移门禁**：只有在 `P3-1`～`P3-4` 全部合入、`institution-migration-v1` 报告达标且治理批准唯一试点 activation boundary 后，才允许按同一模板（先 `Dark`/`Adapter` 落位，再以 `<= 600` LOC 独立 `Cutover` 切换受治理入口）分批冻结并排空被选中制度的旧写入路径；在那之前，严禁在 `domains/institutions/` 中启动面向 44 个存量制度文件的无锚点大搬迁。

<a id="sc32-peacetime-institution-catalog"></a>
### 10.3 P3-4 收口后的三大和平共建 WASM 制度样板串行目录（当前实现状态：已实现待治理激活验证，见 `#11287` / `#11262` / `#11306` / `#11110`，默认创世世界未预置激活）

Trace refs: O7-REQ-90614e34-bbc7-42df-b355-7ce0b34ccdc3; O7-REQ-f081f96d-f95a-4538-b0b7-3edf23ff772a。承接 [SC32-institution][r1] 与 [SC32-pilot][r2]：为填补 `War=Defer` 和平期第 14 天至第 30+ 天的多人协作终局空白，同时绝对服从 §5.1 第 4 项**单试点串行排他纪律**（任何未获治理单独激活或试图越过唯一试点排他门的并发激活一律以 `pilot_not_activated / pilot_exclusivity_violation` 零副作用拒绝），在 `P3-1..P3-4` 基础设施与首发唯一 `Compatibility keep` 试点治理边界验证收口后（不改变 `EconomicContract` / `Alliance` 双候选互斥门，也不并发激活两类存量 `Compatibility keep` 制度），后续面向玩家的和平共建扩展模块按以下串行目录逐个独立提案准入与验收（前一样板未完成受治理上线与对账前不并发准入下一模板），且全部零新增 `WorldState` 顶层字段、100% 复用 `SparseTableSchemaV1` + 层二 `KernelEscrowAdapter` + `DurableEffectOutboxRecordV1`：

| 串行序位与命名空间 | 和平期终局协作场景 | 层三 WASM 状态与命令（`<= 4 KiB` 信封） | 层二 `KernelEscrowAdapter` 守恒与防滥用红线 |
| --- | --- | --- | --- |
| **样板 ①：风暴互助保险池**（`inst.storm_insurance_pool.v1`，**已实现：`#11287`**） | 多玩家在 `CrisisInstanceV2` 空间风暴前共建区域备件/`liquid OC` 互助池，对冲逆行保供折旧风险 | 命令：`open_pool`、`contribute_reserve`、`claim_verified_storm_loss`、`close_and_refund`、`inspect_noop`；状态：单池托管槽 `storm_pool:{pool_id}` 下池纪元、受保站点、出资份额、已核验理赔与已消费损失回执集 | 经层二只读验证端口 `KernelStormReceiptVerifier`（`storm.receipt_verify.v1`）仅消费 `SpatialBeaconRegistryV1` 同窗口真实风暴战损/紧急信标权威回执（`<= total_payment_settled`，跨实例单回执谱系在 `sc32.consumed_storm_claim_receipts.v1` 全局至多理赔 1 次）；理赔总额超池时按 `floor` 同比清分 + `((-rem_i), agent_id_asc)` 稳定余数序，零赤字增发；未超池全额赔付且未用余额按出资比例零尘埃退回，兼容 `admission_frozen` 紧急排空，`restricted` 启动金结构性禁入 |
| **样板 ②：走廊通行分红宪章**（`inst.corridor_dividend_charter.v1`，**已实现：`#11262`**） | 多方合资建设/补给公共 `MicroDepot` 与跨碎块接力走廊，按实收自愿服务费自动透明分账 | 命令：`register_charter`、`pledge_corridor_stock`、`contribute_voluntary_fee`、`distribute_checkpoint_dividend`、一步合并 `retire_charter`、`inspect_noop`；状态：单宪章托管槽 `charter:{charter_id}` 下固定 `bps` 权益表（总和恒为 `10000`）与 `pledged_principal` / `fee_pool` 双子账本 | 分红仅来源于自愿选用该托管走廊/微仓服务产生并已锁入 `escrow_holds` 的实收资源（基础份额 `floor(pool * bps_i / 10000)`，整除余数最小单位按 `(remainder_desc, subject_id_asc)` 确定性逐一分配，确保 `sum(distributed_i) == pool` 零尘埃丢失守恒）；`retire_charter` 单次原子清分待分尾款 `Settle` + `100%` 原路退回本金 `Release`（兼容 `admission_frozen` 紧急排空）；**严禁封锁公共坐标自由通行或向未使用该设施的路过机体强征过路费** |
| **样板 ③：星区减灾护盾/共享精炼巨构银团**（`inst.sector_megaproject_syndicate.v1`，**已实现：`#11306`**） | 全星区玩家/组织分阶段众筹高成本公共减灾信标阵列或重型共享精炼枢纽，形成和平软赛季高潮 | 命令：`propose_megaproject`、`commit_milestone_lot`、`verify_milestone_cut`、`abort_and_release`、`inspect_noop`；状态：单项目托管槽 `megaproject:{project_id}` 下 `M1..Mk` 阶段 `Data`/`Electricity` 托管进度、承建保函、截止 Tick、只读公共设施标识与共建者铭牌表 | 每阶段能源与数据足额锁入 `escrow_holds` 后方可推进里程碑并向已交保函的受托方 `Settle`；任一阶段逾 `deadline_tick` 未达标或 `admission_frozen` 紧急排空则未消耗托管物与保函 `100%` 原路 `Release` 退回原出资方（已达标过往阶段不重复退回）；建成仅激活只读公共设施记录与共建铭牌，`required_caps` 仅限 `escrow.hold.v1` / `outbox.notice.v1`，零私人垄断否决权与零治理票权放大 |

## 11. 验证设计与可追溯性

以下验证场景定义 `P3-1`～`P3-4` 与 `P3-II`（`#11262`、`#11287`、`#11306`、`#11325`）的确定性验收矩阵（分层遵循 [`testing` PRD](../../testing/prd.md#testing-sc-1) 与 [`testing-manual.md`][r7]）：

<a id="sc32-verify-001"></a>
- **SC32-VERIFY-001 / `test_tier_required` + `test_tier_full`（四类冻结、唯一试点排他门与双实例隔离）**：验证未激活时试点命令以 `pilot_not_activated` 零副作用拒绝，试图同时激活 `EconomicContract` 与 `Alliance` 两类试点时以 `pilot_exclusivity_violation` 拒绝，`War` 与 `Governance` 分类保持不变；在同一世界安装同一 WASM 工件的两个激活实例 `inst_a` 与 `inst_b`，交叉发送命令、跨实例重放 grant/quote 并交替更新状态，核验目录、状态页、事件与 `InstitutionExecutionReceiptV1` 零串写。
<a id="sc32-verify-002"></a>
- **SC32-VERIFY-002 / `test_tier_required`（Owner-Bound 预算四态读面与三账隔离）**：固定 Agent、Module 与 System 主体及显式 `owner_binding` / `payer`，分别构造充足、执行预算不足、`Electricity`/`Data` 资源费不足、代际未知与辅助上下文降级五组输入，核验 `OwnerBudgetQuoteViewV1` 在投影/API/目录读面上输出一致的 `owner/payer` 与 `affordable/insufficient/unknown/degraded` 四态，且不混同三类账本。
<a id="sc32-verify-003"></a>
- **SC32-VERIFY-003 / `test_tier_required` + `test_tier_full`（全入口免费门、托管守恒与单次原子结算）**：从 governed 与 trusted 两条正式入口分别注入 `preview`、`stale`、`deny`、`no_effect`、多腿托管不守恒及 prepare 尾段故障点，核验预算、`ResourceStock`、托管表、journal 与回执变化严格为零；对合法双腿托管交割命令注入重复重试、同键异载荷、断线重查与日志回放，核验业务交割、预算扣减与 receipt 恰好生效一次且无 replay credit。
<a id="sc32-verify-004"></a>
- **SC32-VERIFY-004 / `test_tier_full`（Durable Outbox 幂等、`effect_id_conflict` 与 G1 恢复）**：提交含多条外部效果的制度命令，分别测试同 `(world_id, execution_receipt_id, effect_id)` 同载荷重复投递去重、同键篡改载荷触发 `effect_id_conflict` 熔断不覆盖不投递、崩溃重启后未确认记录恢复重投、canonical journal replay 零外部重发，以及 `StatusUnknown` 下 G1 围栏先核对持久原件再恢复。
<a id="sc32-verify-005"></a>
- **SC32-VERIFY-005 / `test_tier_full`（旧快照兼容与 `institution-migration-v1` 内容寻址证据包）**：在同一测试世界构造 `H_act` 前已存在的 native `Compatibility keep` 合约与联盟记录，在 `H_act` 激活参考制度 WASM 实例后并行推进旧记录结清/到期与新实例命令执行，核验快照保存/恢复、增量页读取与从创世回放得到完全相同的 `state_root` 与 `InstitutionMigrationReportV1` 摘要束。

### 11.1 验证映射表

| 上游 requirement / product AC / professional acceptance（path#fragment） | 本设计条款（path#anchor） | 独立 obligation 与适用条件 | 准确验证方法、test/manual source 或 ID、scenario/layer、candidate/environment 要求或选择规则 | evidence target | 未证明范围 |
| --- | --- | --- | --- | --- | --- |
| [SC32-institution][r1]；Trace refs: O7-REQ-90614e34-bbc7-42df-b355-7ce0b34ccdc3 | [四类互斥冻结与候选评估][r11] | 四类 native 制度保持精确互斥分类；未分类或未获治理激活不得新增核心 `Action`/`WorldState` 字段或混类激活 | [系统测试手册][r7]（联合 `scripts/check-rust-hygiene.py` 与 `scripts/tests/check-governance-hygiene.test.py`）；按本文 `SC32-VERIFY-001` 在 `test_tier_required` 校验排他激活门与静态分层护栏 | 四类分类映射表、排他拒绝回执与静态卫生检查通过记录 | 本文档不改变产品层分类归属，默认世界不预置激活任何生产试点 |
| [SC32-pilot][r2]；Trace refs: O7-REQ-f081f96d-f95a-4538-b0b7-3edf23ff772a | [三层宿主-WASM 纵向样板架构][r12] | 唯一试点通过受治理 WASM 实例与层二通用托管守恒适配器运行，不绕过 L0 守恒与 L1 治理边界，另一候选保持兼容 | [受治理扩展生命周期手册][r8]（`GEL-M01`/`GEL-M02` 授权与激活边界方法）及 [系统测试手册][r7]；按 `SC32-VERIFY-001`、`SC32-VERIFY-003` 在同候选 `test_tier_required` / `test_tier_full` 执行 | 受治理 manifest/activation 绑定、托管前后逐资源守恒对账单与未选制度兼容回归结果 | 不代替治理批准具体上线时点或选定最终商业玩法参数 |
| [SC32-pilot][r2]；Trace refs: O7-REQ-f081f96d-f95a-4538-b0b7-3edf23ff772a | [受治理激活、旧快照兼容与 P3 拆解][r17] | 旧快照、旧事件回放与既有玩家结果在激活前后保持单一世界连续性，零双写且回滚不抹除已提交账本 | [受治理扩展生命周期手册][r9]（`GEL-M05` 存量排空与最小退出方法）、[系统测试手册][r7]、[合约存量排空套件](../../../crates/oasis7_runtime/src/world/paged_tick_economic_contract_tests.rs) 与 [联盟存量排空套件](../../../crates/oasis7_runtime/src/world/paged_tick_alliance_cutover_tests.rs)：运行 `institution_migration_v1_report_tests.rs`、Hot/Paged `EconomicContract` 与 `Alliance` 对称禁开新单 + 存量排空 + 互斥保活回归 | `InstitutionMigrationReportV1` 内容寻址摘要束、Hot/Paged 合约与联盟对称禁开新单及存量排空 `state_root` 等价报告 | 默认世界仍未预置生产试点激活（由后续治理提案决定） |
| [SC32-budgetread][r3]；Trace refs: O7-REQ-96cb1655-2ca3-445f-af2e-9f113e6f3e8e | [Owner-Bound 预算投影与可读性][r14] | 投影、纯 API 与 Agent 目录一致暴露 `owner/payer`、报价单位与四态 `affordability`，并与 `Electricity`/`Data` 及托管本金分离 | [受治理扩展生命周期手册][r10]（`GEL-M06` 真实付款人与有限预算核对方法）及 [系统测试手册][r7]；按 `SC32-VERIFY-002` 在 `test_tier_required` 对多主体正负样例逐项对账 | `OwnerBudgetQuoteViewV1` 四态快照、三账分离前后余额表与跨读面一致性断言 | 不证明前端 UI 像素交互或真人理解度已验收 |
| [SC32-budgetcommit][r4]；Trace refs: O7-REQ-70e55a1f-7087-41e8-918d-7d1989c0155a | [全入口免费门与单根原子单次结算][r15] | 全正式入口 `preview/stale/deny/no_effect` 零扣费；accepted 效果、预算扣减、托管交割与 receipt 同根恰好结算一次，重试/回放零双扣零赠予 | [系统测试手册][r7]；按 `SC32-VERIFY-003` 在 `test_tier_required` + `test_tier_full` 覆盖双入口免费门、prepare 故障注入、并发重试与日志回放 | 失败路径零账本变化快照、唯一 `InstitutionExecutionReceiptV1` 与回放前后预算/资源精确对账 | 外部异构系统物理端到端执行不在单机事务边界内承诺物理 exactly-once |
| [REQ-DWE-001][r5]；Trace refs: O7-REQ-cf672e18-ed16-42a3-9338-ab7b965ac607 | [双实例精确寻址与确定性准入][r13] | 同 artifact 双实例命令、目录、状态与回执以 `(world_id, module_id, instance_id)` 完全隔离，缺证或错实例在沙箱前原子拒绝 | [系统测试手册][r7]；按 `SC32-VERIFY-001` 在 `test_tier_required` + `test_tier_full` 运行双实例交叉命令、错实例令牌负例与确定性重放 | 双实例稀疏状态树根、错实例拒绝码与重执行 `state_root` 等价证明 | 单节点确定性测试不代签 Stage S2 多验证人 BFT 联调证据 |
| [REQ-DCS-002][r6]；Trace refs: O7-REQ-3f7d612d-5a6a-4d6d-bb0e-722c44d986f4 | [提交后 Durable Outbox 与代际恢复][r16] | `(world_id, execution_receipt_id, effect_id)` 同键去重、异载荷 `effect_id_conflict` 熔断、崩溃恢复重投未确认项、回放零重发且 `StatusUnknown` 严守 G1 围栏 | [系统测试手册][r7]；按 `SC32-VERIFY-004` 在 `test_tier_full` 注入同键重投、篡改冲突、崩溃重启、日志后缀回放与 G1 `StatusUnknown` 故障窗 | Outbox 账本快照、`effect_id_conflict` 拒绝审计、重启/回放投递计数与 G1 恢复原件记录 | 本地崩溃恢复夹具不代签跨节点网络分区与验证人切换验收 |
| [SC32-pilot][r2]；Trace refs: O7-REQ-f081f96d-f95a-4538-b0b7-3edf23ff772a | [和平共建制度样板串行目录](#sc32-peacetime-institution-catalog) | 三大和平制度样板严守 `P3-1..P3-4` 前置与单试点串行排他门，托管理赔/分红/巨构退回逐币种与逐物料 100% 守恒且不封锁公共自由通行 | [受治理扩展生命周期手册][r8]（`GEL-M01/M05/M06`）、[系统测试手册][r7]、[风暴互助保险池 Wasmtime 验证套件](../../../crates/oasis7_runtime/src/world/institution_storm_insurance_v1_tests.rs)、[走廊分红宪章 Wasmtime 验证套件](../../../crates/oasis7_runtime/src/world/institution_corridor_dividend_v1_tests.rs) 与 [星区巨构银团 Wasmtime 验证套件](../../../crates/oasis7_runtime/src/world/institution_megaproject_syndicate_v1_tests.rs)：样板 ①（`inst.storm_insurance_pool.v1`）、样板 ②（`inst.corridor_dividend_charter.v1`）与样板 ③（`inst.sector_megaproject_syndicate.v1`）均已在 `test_tier_required` 实测零尘埃守恒、分阶段里程碑推进/逾期 `100%` 原路退回、`admission_frozen` 紧急排空与三段快照/回放等价 | 样板 ①/②/③ 守恒对账单、排他门与防双赔拒绝回执及快照回放 `state_root` 一致性记录 | 默认世界仍不预置激活任何生产试点（须经后续跨角色治理激活提案逐个准入） |

## 12. 决策、长期风险与未决问题

1. **采用“层二通用托管守恒适配器 + 层三 WASM 制度状态机”而非“开放 `WorldState` 任意组件写权限”**：若允许 WASM 模块直接改写 `AgentCell` 资源或顶层账本，任何第三方或新制度模块缺陷都会直接击穿 L0 资源守恒；通过窄而通用的 `KernelEscrowAdapter` 强制每笔托管锁仓与交割净额为零，既把千变万化的条款状态机彻底外迁出 `oasis7_runtime`，又把守恒证明收敛在层二极小可信基内。
2. **复用 P1-A `SparseTableSchemaV1` 承载实例状态与 Outbox 而非引入新存储引擎**：避免在 P3 期间触碰 `AC-46` 明确延后的动态 World Database 或 ECS 改造，同时复用已通过黄金字节回归的增量页树与内存预算机制。
3. **长期风险与治理前置未决项**：
   - **唯一试点最终择一属于跨角色治理激活决策**：本文已完成 `EconomicContract`（`inst.escrow_exchange`）与 `Alliance`（`inst.alliance_charter`）的架构对称设计，但线上正式激活哪一个作为首个生产试点，仍须由 `producer_system_designer` / `gameplay_designer` 在 `P3-4` 证据包齐备后通过受治理 activation proposal 拍板；
   - **高频 Tick 演化与命令式制度的协同边界**：本设计聚焦事件/命令驱动的 `SC-32` 制度状态机（到期清扫沿用有界稀疏索引触发）；逐 Tick 大规模列批损耗算式仍归 P2 `RulePlanV1` 轨道（受 `#10363` 10,000 Tick 性能门禁约束），两条 WASM 轨道不交叉混用。

[r1]: ../../product/world-rules-core-gameplay/root-sc-status-and-ownership.prd.md#root-sc32-institution
[r2]: ../../product/world-rules-core-gameplay/root-sc-status-and-ownership.prd.md#root-sc32-pilot
[r3]: ../../product/world-rules-core-gameplay/root-sc-status-and-ownership.prd.md#root-sc32-budgetread
[r4]: ../../product/world-rules-core-gameplay/root-sc-status-and-ownership.prd.md#root-sc32-budgetcommit
[r5]: ../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-001
[r6]: ../../product/world-infrastructure/distributed-consensus-and-state-availability.prd.md#req-dcs-002
[r7]: ../../../testing-manual.md
[r8]: ../../testing/manual/governed-extension-lifecycle.manual.md#gel-m01
[r9]: ../../testing/manual/governed-extension-lifecycle.manual.md#gel-m05
[r10]: ../../testing/manual/governed-extension-lifecycle.manual.md#gel-m06
[r11]: #sc32-classification-freeze
[r12]: #sc32-three-tier-vertical-exemplar
[r13]: #sc32-instance-addressing
[r14]: #sc32-owner-budget-projection
[r15]: #sc32-zero-debit-and-single-commit
[r16]: #sc32-durable-outbox-and-recovery
[r17]: #sc32-compatibility-and-p3-slices
