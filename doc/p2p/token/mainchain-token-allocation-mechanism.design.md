# oasis7 主链 Token 分配与发行机制（已实现）设计

- 对应需求文档: `doc/p2p/token/mainchain-token-allocation-mechanism.prd.md`
- 对应GitHub Issue/Project task truth: GitHub Issue / GitHub Project


Trace refs: O7-REQ-585609e7-ee93-4315-b9c7-fe58857164b4, O7-REQ-1bd30efb-22b7-403e-94f6-fe0a2efde4a2；上位关联要求：[REQ-WR-ECONOMIC-GENESIS-ALLOCATION 创世与桶分配核算](../../product/world-rules-core-gameplay/node-economy-contract-reception.prd.md#req-wr-economic-genesis-allocation)、[REQ-WR-ECONOMIC-POINTS-ALLOCATION 确定性发行分配](../../product/world-rules-core-gameplay/node-economy-contract-reception.prd.md#req-wr-economic-points-allocation)。

## 1. 设计定位
定义 oasis7 主链 Token 分配与发行机制主设计，统一总量、分配对象、发行节奏与治理约束。

## 2. 设计结构
- 发行模型层：定义 token 总量、发行节奏与基础约束。
- 分配策略层：明确节点、治理、生态等对象的分配规则，以及 node-to-main-token 内部地址绑定。
- 执行落账层：把分配结果映射到主链状态与发放流程；二期 treasury 分发只允许 staking/ecosystem/security 三个 bucket。
- 治理审计层：策略更新和 treasury 分发必须绑定 Approved/Applied proposal；以 `distribution_id` 记录幂等审计。

## 3. 关键接口 / 入口
- token 发行模型（全链路 `u128` 账本与 `decimals = 9` / `1 OC = 10^9` 原子量纲，JSON/API 线协议经 `oasis7_agent_api::decimal_u128_wire` 输出规范十进制字符串以消除 JS `Number.MAX_SAFE_INTEGER` 截断）
- 分配对象与比例
- `World::node_main_token_account` / `World::bind_node_main_token_account` 及全链规范资产账户主键模型（`crates/oasis7_world_state_records/src/main_token_account.rs::validate_canonical_main_token_account_id`：普通用户账户统一为 `oc:pk:<64-char-lowercase-pubkey-hex>`，受控协议与多签账户限定为 `protocol:<id>` / `msig.<id>`，禁止裸 `agent_id`、`player:*`、`treasury:*` 或 `mtctrl:*` 落入 `main_token_balances`）
- `Action::InitializeMainTokenGenesis`、`Action::DistributeMainTokenTreasury`（`MainTokenActionAuthProof` 强制签名绑定 `(chain_id, controller_nonce > 0)` 并按账户级 `mtctrl:<controller_account_id>` 维护共享单调防重放水位；创世支持托管账户 `vested_balance` 与规范 `treasury:<bucket_id>` 零锁仓直通金库桶）及 `Action::ClaimMainTokenVesting`（`MainTokenActionAuthProof` 强制绑定 `chain_id`、`controller_nonce: None`，沿用动作自带受益人 `nonce`）
- `Action::FundMainTokenTreasury` 与 `DomainEvent::MainTokenTreasuryFunded`（`octreasuryfundauth:v1:` 强制绑定 `chain_id` 与 `main_token_transfer_nonces` 防重放）
- `World::apply_endogenous_main_token_epoch_issuance` 与 `World::apply_endogenous_main_token_fee_settlement`（外部 `Action::ApplyMainTokenEpochIssuance` / `Action::SettleMainTokenFee` 在共识准入与 runtime `evaluate_monetary` 双层封口，仅允许协议内生触发）
- `Action::UpdateMainTokenPolicy`（共识准入 `governance_required` 与 runtime `action_authorization_gate` 双层校验 `GovernanceAuthorizationV1` 证明）
- `main_token_treasury_distribution_records` 分配审计记录

## 4. 约束与边界
- 总量与分配比例必须可追溯、可审计。
- 分配执行不得绕过治理与密码学鉴权约束：策略更新要求 `GovernanceAuthorizationV1` 证明及已批准或已应用 proposal；控制器多签货币动作强制绑定 `(chain_id, controller_nonce > 0)`；纪元增发与费用结算仅可经协议内生钩子执行。
- distribution 会改变 recipient liquid balance 与 circulating supply，但不改变 total supply；反向 `FundMainTokenTreasury` 扣减出资方 `liquid_balance` 与 `circulating_supply` 并贷记受控运行时金库桶，且与 `TransferMainToken`、`ClaimMainTokenVesting` 统一执行 `#11200` 真实手续费结算（`tx_base_fee` 按 `gas_base_fee_burn_bps` 销毁扣减 `total_supply`、余数及 `priority_tip` 入 `gas_fee_treasury`）、新账户最小存活存款（`min_account_existential_deposit = 10_000_000`）校验与零余额普通 `oc:pk:<hex>` 账户稀疏裁剪（保留 `main_token_transfer_nonces`）。
- 全链资产账户主键统一收口为 `oc:pk:<64-lowercase-hex>`（用户）与 `protocol:<id>` / `msig.<id>`（系统/多签），零 `agent_id` 余额孤岛与零双读兜底；`ClaimAgent` / `ReleaseAgentClaim` 强制绑定 `owner_account_id` 及 Ed25519 所有者签名（`ocagentclaimauth:v1:` / `ocagentclaimreleaseauth:v1:`，`mtctrl:<owner_account_id>` 独立单调防重放水位），不扩展为外部钱包/跨链协议，也不改变经济参数。

## 5. 设计演进计划
- 先冻结主链 token 主模型。
- 再细化受治理的地址绑定和 treasury 分发执行路径。
- 保持历史二期实施过程在 Git history 与 GitHub task evidence 可追溯。

## 追踪范围与未验收风险

本次只追踪配对 PRD 已有的冻结专业合同，不重开经济或安全决定，不改变原有状态描述。源码审读固定 main `5b743ca0c3269eb39dffbdb5ffc4329b87984a69`；静态定义与已有测试断言仅是验证定位，本次未执行 Rust、UI、签名、真实交易、费用、部署或恢复测试。共享 runtime、publication、persistence、launcher 与 CI 在途变更不作为已验收证据；原文“已实现/complete”不因本次追踪新增而获得新验证。

### 2.1 需求承接与分配表

| 上游 requirement / professional acceptance（path#fragment） | 具体 obligation 与适用条件 | 本设计条款（path#anchor） | 外部 owner / dependency | 明确排除或未覆盖范围 |
| --- | --- | --- | --- | --- |
| [主配置与边界][r1] | 原配置边界与 issuance_split 总和 10000 bps | [原配置边界与 issuance_split 总和 10000 bps][r2] | Runtime Token 配置校验主责；`runtime/main_token.rs::validate_main_token_config_bounds` | 产品层不适用；reason=本关系仅追踪既有专业内部合同，不承接玩家价值、治理资格或世界权利；scope=原配置边界与 issuance_split 总和 10000 bps，不覆盖端到端产品验收 |
| [治理更新延迟][r3] | 策略更新按既有两 epoch delay 生效 | [策略更新按既有两 epoch delay 生效][r4] | Runtime Token policy 调度主责；`runtime/world/event_processing/main_token.rs::evaluate_update_main_token_policy_action` 与 `MAIN_TOKEN_POLICY_UPDATE_DELAY_EPOCHS` | 产品层不适用；reason=本关系仅追踪既有专业内部合同，不承接玩家价值、治理资格或世界权利；scope=策略更新按既有两 epoch delay 生效，不覆盖端到端产品验收 |
| [策略批准条件][r5] | UpdateMainTokenPolicy 仅接受 Approved/Applied proposal | [UpdateMainTokenPolicy 仅接受 Approved/Applied proposal][r6] | Runtime Token policy / governance proposal 状态主责；`runtime/world/event_processing/main_token.rs::evaluate_update_main_token_policy_action` | 产品层不适用；reason=本关系仅追踪既有专业内部合同，不承接玩家价值、治理资格或世界权利；scope=UpdateMainTokenPolicy 仅接受 Approved/Applied proposal，不覆盖端到端产品验收 |
| [三 bucket 分发][r7] | treasury 分发限 staking_reward_pool/ecosystem_pool/security_reserve | [treasury 分发限 staking_reward_pool/ecosystem_pool/security_reserve][r8] | Runtime treasury action / monetary publication 主责；`runtime/world/event_processing/action_to_event_core_main_token.rs::evaluate_distribute_main_token_treasury_action` | 产品层不适用；reason=本关系仅追踪既有专业内部合同，不承接玩家价值、治理资格或世界权利；scope=treasury 分发限 staking_reward_pool/ecosystem_pool/security_reserve，不覆盖端到端产品验收 |
| [distribution_id 审计幂等][r7] | distribution_id 幂等及审计记录/事件 | [distribution_id 幂等及审计记录/事件][r9] | Runtime treasury action / distribution record 主责；同一 `evaluate_distribute_main_token_treasury_action` 拒绝已用 ID，落账恢复由 publication 主责另验 | 产品层不适用；reason=本关系仅追踪既有专业内部合同，不承接玩家价值、治理资格或世界权利；scope=distribution_id 幂等及审计记录/事件，不覆盖端到端产品验收 |
| [节点内部账户绑定][r10] | NodePoints 桥接优先 node_main_token_account_bindings | [NodePoints 桥接优先 node_main_token_account_bindings][r11] | Runtime NodePoints settlement / Token account binding 主责；`runtime/world/event_processing/main_token.rs::resolve_main_token_bridge_account_id_for_node` | 产品层不适用；reason=本关系仅追踪既有专业内部合同，不承接玩家价值、治理资格或世界权利；scope=NodePoints 桥接优先 node_main_token_account_bindings，不覆盖端到端产品验收 |
| [二期快照默认兼容][r12] | 缺少二期字段时 serde(default) | [缺少二期字段时 serde(default)][r13] | Runtime state schema / snapshot 主责；`runtime/state.rs` 二期字段默认与 `runtime/tests/main_token_core_tests.rs` 的 Token snapshot 验证 | 产品层不适用；reason=本关系仅追踪既有专业内部合同，不承接玩家价值、治理资格或世界权利；scope=缺少二期字段时 serde(default)，不覆盖端到端产品验收 |

## 冻结设计条款与验证边界

<a id="tam-config-design"></a>
### 原配置边界与 issuance_split 总和 10000 bps

承接 [主配置与边界][r1]。保留 burn 上限、rate 次序、epochs_per_year>0、max_supply 与 initial_supply 边界；不选取新参数。验证限界：`main_token_policy_update_rejects_out_of_bounds_configuration` 断言 split sum must be 10000 且 scheduled queue 为空；其余配置边界仅静态核对定义，未逐项补证。

<a id="tam-delay-design"></a>
### 策略更新按既有两 epoch delay 生效

承接 [治理更新延迟][r3]。目标 epoch 有效配置计算不变；不签收共享 publication/recovery 的当前候选。验证限界：`main_token_policy_update_is_delayed_and_audited_before_it_affects_issuance` 断 effective_epoch > base，并比较生效前后 rate；恰为2须以常量/调度实现静态核对，测试名不替代断言。

<a id="tam-approval-design"></a>
### UpdateMainTokenPolicy 仅接受 Approved/Applied proposal

承接 [策略批准条件][r5]。保留 proposal 存在、参数边界与批准状态，不增加签名主体或治理权限。验证限界：`main_token_policy_update_requires_approved_or_applied_governance_proposal` 断 missing/unapproved/Approved 分支；Applied 正例不由测试名推出，须独立补证。

<a id="tam-buckets-design"></a>
### treasury 分发限 staking_reward_pool/ecosystem_pool/security_reserve

承接 [三 bucket 分发][r7]。保留既有治理批准、余额与供应变动语义；不扩展 node_service_reward_pool 或其他 bucket。验证限界：`main_token_treasury_distribution_applies_closed_loop_and_records_audit` 与 `main_token_treasury_distribution_rejects_unsupported_bucket_and_duplicate_distribution_id` 的对应断言；total_supply 不变依原合同及静态更新路径，不能称已有测试单独断言。

<a id="tam-idempotency-design"></a>
### distribution_id 幂等及审计记录/事件

承接 [distribution_id 审计幂等][r7]。既有拒绝重复记录；不据此签收所有拒绝路径、崩溃恢复或跨入口原子性。验证限界：`main_token_treasury_distribution_rejects_unsupported_bucket_and_duplicate_distribution_id` 断拒绝文本；不推出完整拒绝前后所有状态不变或重启恢复矩阵。

<a id="tam-binding-design"></a>
### NodePoints 桥接优先 node_main_token_account_bindings

承接 [节点内部账户绑定][r10]。内部字符串绑定查询/写入；不升级为外部钱包、custody、跨链或公开领取协议。验证限界：`reward_asset_settlement_action_applies_signed_records_via_step` 断 node_main_token_account != node_id、映射账户 liquid=5、circulating=5 及 bridge record/event 账户一致；显式 override 优先级只核对 resolver 源码，未定位直接测试。

<a id="tam-defaults-design"></a>
### 缺少二期字段时 serde(default)

承接 [二期快照默认兼容][r12]。保留旧快照默认兼容合同，不推定完整 journal/checkpoint/publication 恢复正确。验证限界：`main_token_snapshot_roundtrip_persists_state` 仅检查选定现有状态的 roundtrip；`state.rs` 二期字段 serde(default) 是静态定义；缺少二期字段的 decode/默认值直接断言尚未定位，需该快照验证主责补证，不能以现有 roundtrip 或 era-fields 兼容测试代替。

### 11.1 验证映射表

> 表首默认（`§11.1 col[4]` 本次结果与证据边界；`col[5]` 未覆盖范围）：同表首 `TK-RES` = `只读静态复核；未执行行为回归或验收，结果须绑定实际候选与场景`；同表首 `TK-GAP` = `不证明当前在途实现、完整恢复、mainnet readiness、外部 custody 或产品端到端闭环`。

| 上游 requirement / professional acceptance | 本设计条款 | 独立义务与失败边界 | 验证 source / 方法 | 本次结果与证据边界 | 未覆盖范围 |
| --- | --- | --- | --- | --- | --- |
| [主配置与边界][r1] | [原配置边界与 issuance_split 总和 10000 bps][r2] | 原配置边界与 issuance_split 总和 10000 bps | [静态核对定位][r14]；`main_token_policy_update_rejects_out_of_bounds_configuration` 断言 split sum must be 10000 且 scheduled queue 为空；其余配置边界仅静态核对定义，未逐项补证 | 同表首 `TK-RES` | 同表首 `TK-GAP` |
| [治理更新延迟][r3] | [策略更新按既有两 epoch delay 生效][r4] | 策略更新按既有两 epoch delay 生效 | [静态核对定位][r14]；`main_token_policy_update_is_delayed_and_audited_before_it_affects_issuance` 断 effective_epoch > base，并比较生效前后 rate；恰为2须以常量/调度实现静态核对，测试名不替代断言 | 同表首 `TK-RES` | 同表首 `TK-GAP` |
| [策略批准条件][r5] | [UpdateMainTokenPolicy 仅接受 Approved/Applied proposal][r6] | UpdateMainTokenPolicy 仅接受 Approved/Applied proposal | [静态核对定位][r14]；`main_token_policy_update_requires_approved_or_applied_governance_proposal` 断 missing/unapproved/Approved 分支；Applied 正例不由测试名推出，须独立补证 | 同表首 `TK-RES` | 同表首 `TK-GAP` |
| [三 bucket 分发][r7] | [treasury 分发限 staking_reward_pool/ecosystem_pool/security_reserve][r8] | treasury 分发限 staking_reward_pool/ecosystem_pool/security_reserve | [静态核对定位][r14]；`main_token_treasury_distribution_applies_closed_loop_and_records_audit` 与 `main_token_treasury_distribution_rejects_unsupported_bucket_and_duplicate_distribution_id` 的对应断言；total_supply 不变依原合同及静态更新路径，不能称已有测试单独断言 | 同表首 `TK-RES` | 同表首 `TK-GAP` |
| [distribution_id 审计幂等][r7] | [distribution_id 幂等及审计记录/事件][r9] | distribution_id 幂等及审计记录/事件 | [静态核对定位][r14]；`main_token_treasury_distribution_rejects_unsupported_bucket_and_duplicate_distribution_id` 断拒绝文本；不推出完整拒绝前后所有状态不变或重启恢复矩阵 | 同表首 `TK-RES` | 同表首 `TK-GAP` |
| [节点内部账户绑定][r10] | [NodePoints 桥接优先 node_main_token_account_bindings][r11] | NodePoints 桥接优先 node_main_token_account_bindings | [静态核对定位](../../../crates/oasis7_runtime/src/tests/reward_asset_settlement_action.rs)；`reward_asset_settlement_action_applies_signed_records_via_step` 断 node_main_token_account != node_id、映射账户 liquid=5、circulating=5 及 bridge record/event 账户一致；显式 override 优先级只核对 resolver 源码，未定位直接测试 | 同表首 `TK-RES` | 同表首 `TK-GAP` |
| [二期快照默认兼容][r12] | [缺少二期字段时 serde(default)][r13] | 缺少二期字段时 serde(default) | [静态核对定位](../../../crates/oasis7_runtime/src/tests/main_token_core_tests.rs)；`main_token_snapshot_roundtrip_persists_state` 仅检查选定现有状态的 roundtrip；`state.rs` 二期字段 serde(default) 是静态定义；缺少二期字段的 decode/默认值直接断言尚未定位，需该快照验证主责补证，不能以现有 roundtrip 或 era-fields 兼容测试代替 | 同表首 `TK-RES` | 同表首 `TK-GAP` |

[r1]: mainchain-token-allocation-mechanism.prd.md#tam-config
[r2]: #tam-config-design
[r3]: mainchain-token-allocation-mechanism.prd.md#tam-policy-delay
[r4]: #tam-delay-design
[r5]: mainchain-token-allocation-mechanism.prd.md#tam-policy-approval
[r6]: #tam-approval-design
[r7]: mainchain-token-allocation-mechanism.prd.md#tam-distribution
[r8]: #tam-buckets-design
[r9]: #tam-idempotency-design
[r10]: mainchain-token-allocation-mechanism.prd.md#tam-internal-binding
[r11]: #tam-binding-design
[r12]: mainchain-token-allocation-mechanism.prd.md#tam-snapshot-defaults
[r13]: #tam-defaults-design
[r14]: ../../../crates/oasis7_runtime/src/tests/main_token_governance_tests.rs
