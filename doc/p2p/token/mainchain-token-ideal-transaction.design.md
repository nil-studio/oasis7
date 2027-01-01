# oasis7 主链理想交易合同（设计）

- 对应需求文档: `doc/p2p/token/mainchain-token-ideal-transaction.prd.md`
- 对应GitHub Issue/Project task truth: GitHub Issue / GitHub Project


Trace refs: O7-REQ-78948fd8-29dc-4e9b-8a38-321ed37b7ad6, O7-REQ-d27a209c-a703-4443-92d9-acadb9820ed2；上位关联要求：[REQ-DWE-003 签名交易幂等与重放边界](../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-003)、[REQ-WR-GR-011 链上交易与世界资格隔离](../../product/world-rules-core-gameplay/governed-regional-capabilities-and-extensions.prd.md#req-wr-gr-011)。

## Design authority

This stable design absorbs the dated 2026-06-08 ideal-transaction design and `#11200` protocol fee, existential-deposit, and zero-disk-I/O preflight hardening. Its purpose is a single signed transaction envelope and deterministic sender-paid fee-cap/settlement boundary shared by runtime, node-local re-verification, explorer, launcher and transfer-auth surfaces. It does not change consensus protocols, external custody/wallet boundaries, third-party sponsor/fee-payer semantics, or dynamic mempool fee-market ordering.

## Phase 1 field and validation model

| Field group | Design rule |
| --- | --- |
| Canonical account keys | `from_account_id` must match the signer's `oc:pk:<64-lowercase-hex>` key, and `to_account_id` must satisfy canonical `oc:pk:<64-lowercase-hex>`, `protocol:<id>`, or `msig.<id>` grammar across HTTP preflight (`transfer_submit_api.rs`), node consensus admission (`node_runtime_main_token_policy.rs`), and runtime monetary publication (`#11199`). |
| Chain identity | `chain_id` (`1..=64` ASCII `[A-Za-z0-9._:-]`) is mandatory on every `TransferMainToken` and verified against `NodeRuntime::effective_chain_id()` / `WorldState.main_token_expected_chain_id`; `chain_id: None` and legacy `octransferauth:v1:` payloads are retired. `network_id` remains live-runtime sourced signed metadata without launcher-local fallbacks. |
| Context | All `TransferMainToken` proofs sign `octransferauth:v2:`; `tx_version=2` and `tx_type=asset_transfer` are required whenever v2 context fields are present. |
| Expiry | `valid_until_unix_ms` is signed; non-positive values or requests expired relative to deterministic committed block timestamp (`committed_at_unix_ms > valid_until_unix_ms`) are rejected without consulting wall-clock time in runtime state-machine evaluation. |
| Asset/application | `asset_id`, `memo`, and `application_payload_hash` are signed and displayable. |
| Protocol gas fee & priority tip (`#11200`) | `max_fee` (signed fee cap) and optional `priority_tip` are signed on `TransferMainToken`, `FundMainTokenTreasury`, and `ClaimMainTokenVesting` (plus `max_fee >= activation_fee_amount` cap on `ClaimAgent`). Hardened config sets `tx_base_fee = 1_000_000` (`0.001 OC`), enforces `required_fee = tx_base_fee + priority_tip <= max_fee` and `liquid_balance >= amount + required_fee`, burns `floor(tx_base_fee * gas_base_fee_burn_bps / 10000)` (`total_supply`↓, `total_burned`↑), routes the remainder + `priority_tip` to `gas_fee_treasury`, and decrements `circulating_supply` by `required_fee`. |
| Existential deposit & pruning (`#11200`) | Hardened config sets `min_account_existential_deposit = 10_000_000` (`0.01 OC`): creating/reopening an account in `main_token_balances` requires resulting total balance `>= min_account_existential_deposit` (dust account creation rejected with `0` new keys inserted; existing funded accounts and internal `__m4_escrow_beacon_oc__:` slots unaffected). Zero-balance ordinary `oc:pk:<64-lowercase-hex>` accounts with no active restricted grant, claim bond, or unvested genesis bucket are pruned from `main_token_balances` while preserving `main_token_transfer_nonces`. |
| In-memory preflight cache (`#11200`) | `oasis7_chain_live_services::execution_persistence::preflight_snapshot_cache` maintains a commit-refreshed `Arc<PreflightWorldView>` updated on `persist_execution_world*`, serving `preflight_validate_transfer_request` and `preflight_agent_claim_action` with `0` disk snapshot deserializations on the RPC hot path. |
| Client audit | `client_request_id` is signed audit/idempotency metadata only, not consensus dedupe. |

The signing payload and node-local signature rebuild use the same implemented fields. A submission whose live chain identity is unavailable fails before signing; structural validation rejects invalid v2 context and insufficient or malformed fee-cap metadata.

## Surface contract

- Runtime action: `Action::TransferMainToken` carries the implemented metadata and signed fee cap/tip fields.
- Node: locally rebuilds/reverifies the same `octransferauth:v2:` signed payload against `NodeRuntime::effective_chain_id()` (resolving explicit bound/BFT `chain_id` ahead of `world_id`); no legacy `v1` fallback or node-local bypass.
- Explorer/launcher: display submitted metadata (including the signed `max_fee` cap and optional `priority_tip`) for audit without requiring raw JSON reconstruction, keeping the signed fee cap distinct from the actual settled fee.
- Fees (`#11200`): `max_fee` and `priority_tip` enforce deterministic sender-paid on-chain fee charging (`required_fee = tx_base_fee + priority_tip <= max_fee`), recording exact settled `fee_paid`, `fee_burned`, and `fee_treasury` on `DomainEvent::{MainTokenTransferred, MainTokenTreasuryFunded, MainTokenVestingClaimed}`; third-party `fee_payer`/`sponsor`, dynamic congestion base-fee adjustment, and mempool priority sorting remain future non-goals.

## Phase 2+ design boundary

No field may be added merely as an optional string. While sender-paid fixed protocol `tx_base_fee` + optional signed `priority_tip` deduction (`required_fee <= max_fee`), burn/`gas_fee_treasury` settlement, and `DomainEvent` fee fields (`fee_paid`, `fee_burned`, `fee_treasury`) are active (`#11200`), `fee_payer` still requires separate third-party payer authorization and debit; `sponsor` requires authorization, allowance/limits, revocation, abuse controls and audit; dynamic EIP-1559 congestion base-fee feedback and mempool `priority_tip` execution-ordering competition require mempool and ordering policy. Those extensions require a separately approved sponsor/fee-market execution model.

## Rollout and residual risk

Current implementation status covers the signed transaction envelope, `#11200` sender-paid protocol fee settlement (`required_fee = tx_base_fee + priority_tip <= max_fee`), existential-deposit guard, and commit-refreshed in-memory preflight cache, while keeping the signed `max_fee` cap distinct from the actual settled fee (`fee_paid`, `fee_burned`, `fee_treasury`). It does not close UI fee-label or actual-rendering acceptance: native/wasm and Chinese/English consumers still need surface-specific evidence under [itx-surface][r1]. The residual risk is semantic, not an operational shortcut: presenting the signed `max_fee` cap itself as the exact settled fee without distinguishing `fee_paid = tx_base_fee + priority_tip`, or presenting future fields as supported third-party `fee_payer`/`sponsor` or dynamic mempool priority-ordering execution, is false. This design cannot be used as mainnet readiness, external-custody, or full fee-market authority.

## 追踪范围与未验收风险

本次追踪配对 PRD 的冻结专业合同及 `#11200` 链上协议手续费、最小存活存款与内存快照预检更新，不重开第三方代付/动态费率市场或外部 custody 决定；完成范围限定为链端状态机、共识验签与 HTTP API/事件契约，不将未验收客户端 UI 算入闭环。历史基线源码字节审读曾固定 main `b32d4782b4d3dbcafa7c2cd0864fb16e8016bbc0`，`#11200` 增量变更对应当前分支代码与定向单测入口；文档回写本身不替代完整公网部署、跨客户端 UI 呈现或重启恢复验收。

### 2.1 需求承接与分配表

| 上游 requirement / professional acceptance（path#fragment） | 具体 obligation 与适用条件 | 本设计条款（path#anchor） | 外部 owner / dependency | 明确排除或未覆盖范围 |
| --- | --- | --- | --- | --- |
| [PRD-P2P-ITX-001][r2] | Phase 1 metadata 字段进入签名 payload，node-local 重建同形 | [Phase 1 metadata 字段进入签名 payload，node-local 重建同形][r3] | Runtime signed payload 与 Node local re-verification 主责；`consensus_action_payload.rs::main_token_transfer_from_runtime_action` / `node_runtime_core.rs::build_local_main_token_action_signing_action` | 产品层不适用；reason=本关系仅追踪既有专业内部合同，不承接玩家价值、治理资格或世界权利；scope=Phase 1 metadata 字段进入签名 payload，node-local 重建同形，不覆盖端到端产品验收 |
| [PRD-P2P-ITX-001][r2] | v2 context、expiry 与费用上限 metadata 的结构校验 | [v2 context、expiry 与费用上限 metadata 的结构校验][r4] | Chain-runtime transfer submit parsing / preflight 与 runtime 状态机主责；`transfer_submit_api.rs::{parse_transfer_submit_request,preflight_validate_transfer_request}` / `main_token_fee.rs` | 产品层不适用；reason=本关系仅追踪既有专业内部合同，不承接玩家价值、治理资格或世界权利；scope=v2 context、expiry 与费用上限 metadata 的结构校验，不覆盖端到端产品验收 |
| [PRD-P2P-ITX-001][r2] | 提交 metadata 的 audit 展示及签名上限/实际扣费区分 | [提交 metadata 的 audit 展示及签名上限/实际扣费区分][r1] | Chain-runtime explorer metadata 投影、领域事件结算字段及 launcher 展示主责；`transfer_submit_api.rs` tracker、`transfer_submit_api_explorer_tests.rs` 与 `DomainEvent` `fee_paid/fee_burned/fee_treasury`；UI 呈现独立验收 | 产品层不适用；reason=本关系仅追踪既有专业内部合同，不承接玩家价值、治理资格或世界权利；scope=提交 metadata 的 audit 展示及签名上限/实际扣费区分，不覆盖端到端产品验收 |
| [PRD-P2P-ITX-002][r5] | live chain/network identity 与签名前 fail-fast | [live chain/network identity 与签名前 fail-fast][r6] | Client launcher snapshot ingestion / chain status / interactive transfer 主责；`main_tests.rs` snapshot 用例、`main_chain_status.rs` 失联失效、`transfer_window.rs::submit_transfer` guard 分别核验 | 产品层不适用；reason=本关系仅追踪既有专业内部合同，不承接玩家价值、治理资格或世界权利；scope=live chain/network identity 与签名前 fail-fast，不覆盖端到端产品验收 |
| [PRD-P2P-ITX-003][r7] | Phase 2+ 独立第三方代付与动态费率市场设计审批边界 | [Phase 2+ 独立第三方代付与动态费率市场设计审批边界][r8] | 配对 PRD `PRD-P2P-ITX-003` 的独立 sponsor/fee-market execution 设计主责；本文件不授权未来第三方 payer/sponsor 或 mempool 动态竞价排序执行 | 产品层不适用；reason=本关系仅追踪既有专业内部合同，不承接玩家价值、治理资格或世界权利；scope=Phase 2+ 独立第三方代付与动态费率市场设计审批边界，不覆盖端到端产品验收 |

## 冻结设计条款与验证边界

<a id="itx-signed-metadata"></a>
### Phase 1 metadata 字段进入签名 payload，node-local 重建同形

承接 [PRD-P2P-ITX-001][r2]。签名字段一致性（含 `max_fee` 与可选 `priority_tip`）；不将 client_request_id 提升为 consensus dedupe。验证限界：`build_transfer_submit_action_payload_carries_v2_context_fields` 断言填入的 metadata 并验证 auth；`consensus_action_payload.rs::legacy_runtime_wrapper_preserves_contextual_v2_vector` 另有固定向量，不证明每字段变异拒绝矩阵。

<a id="itx-validation"></a>
### v2 context、expiry 与费用上限 metadata 的结构校验

承接 [PRD-P2P-ITX-001][r2]。tx_version=2、tx_type=asset_transfer；非正/过期 expiry、`max_fee < tx_base_fee + priority_tip`（硬化配置下 `max_fee=0` 不足覆盖 `tx_base_fee = 1_000_000` 即拒绝）、缺 `fee_asset_id` 及新建接收方低于 `min_account_existential_deposit` 的拒绝边界。验证限界：`preflight_transfer_rejects_expired_v2_request` 断言 expired；`parse_transfer_submit_request_rejects_non_main_token_asset_id` 断言非法 asset；`hardened_cutover_enforces_real_fees_existential_deposit_pruning_and_snapshot_replay_parity` 断言硬化费率、最小存活存款与稀疏裁剪边界；其余结构边界须单独核对源码/补证。

<a id="itx-surface"></a>
### 提交 metadata 的 audit 展示及签名上限/实际扣费区分

承接 [PRD-P2P-ITX-001][r2]。复用 Surface contract：提交请求中的 `max_fee`、`priority_tip`、`fee_asset_id` 作为已签名费用上限（signed fee cap）与小费输入记录，必须与链上实际结算扣费（`DomainEvent` 记录的 `fee_paid = tx_base_fee + priority_tip`、`fee_burned`、`fee_treasury`）明确区分，不得将签名上限 `max_fee` 直接等同展示为实际扣收金额。验证限界：现有 explorer p0/p1 测试断言提交侧 JSON metadata，`crates/oasis7_runtime/src/tests/main_token.rs` 断言链上实际扣费、销毁与金库入账事件字段；UI 侧上限 vs 实扣标签、中英文文案与真实渲染仍未由此验收。

<a id="itx-live-identity"></a>
### live chain/network identity 与签名前 fail-fast

承接 [PRD-P2P-ITX-002][r5]。原字段模型明确 identity 不可 launcher-local fallback；不可用即拒绝签名。验证限界：`main_tests.rs::apply_web_snapshot_marks_control_plane_snapshot_received` 仅断言 snapshot identity 入 app；`main_chain_status.rs` 内联 tests 断失联清除及 stale poll；`transfer_window.rs::submit_transfer` 缺 identity 的签名前 guard 仅静态核查，直接缺失值提交测试尚未定位，仍为 planned 待补验证，不视为通过。

<a id="itx-phase2-gate"></a>
### Phase 2+ 独立第三方代付与动态费率市场设计审批边界

承接 [PRD-P2P-ITX-003][r7]。在 `#11200` 已落地发送方自付固定 `tx_base_fee + priority_tip <= max_fee` 账本扣费与销毁/`gas_fee_treasury` 结算的基础上，保留第三方 `fee_payer` authorization/debit、`sponsor` allowance/revocation/abuse/audit、动态拥堵基础费调节与 mempool `priority_tip` 竞价排序策略的独立前置设计。验证限界：人工核对 Explicit non-goals and future gate；未批准、未执行第三方 payer/sponsor 或动态费率市场/mempool 优先排序行为。

### 11.1 验证映射表

| 上游 requirement / professional acceptance | 本设计条款 | 独立义务与失败边界 | 验证 source / 方法 | 本次结果与证据边界 | 未覆盖范围 |
| --- | --- | --- | --- | --- | --- |
| [PRD-P2P-ITX-001][r2] | [Phase 1 metadata 字段进入签名 payload，node-local 重建同形][r3] | Phase 1 metadata 字段进入签名 payload，node-local 重建同形 | [静态核对定位][r9]；`build_transfer_submit_action_payload_carries_v2_context_fields` 断言填入的 metadata 并验证 auth；`consensus_action_payload.rs::legacy_runtime_wrapper_preserves_contextual_v2_vector` 另有固定向量，不证明每字段变异拒绝矩阵 | 只读静态复核；未执行行为回归或验收，结果须绑定实际候选与场景 | 不证明当前在途实现、完整恢复、mainnet readiness、外部 custody 或产品端到端闭环 |
| [PRD-P2P-ITX-001][r2] | [v2 context、expiry 与费用上限 metadata 的结构校验][r4] | v2 context、expiry 与费用上限 metadata 的结构校验 | [静态核对定位][r9]；`preflight_transfer_rejects_expired_v2_request` 断言 expired；`parse_transfer_submit_request_rejects_non_main_token_asset_id` 断言非法 asset；`crates/oasis7_runtime/src/tests/main_token.rs` 断言硬化费率与最小存活存款拒绝边界 | 定向单测与静态复核；结果绑定链端 API/状态机范围 | 不证明客户端 UI 展示、完整恢复、mainnet readiness、外部 custody 或产品端到端闭环 |
| [PRD-P2P-ITX-001][r2] | [提交 metadata 的 audit 展示及签名上限/实际扣费区分][r1] | 提交 metadata 的 audit 展示及签名上限/实际扣费区分 | [静态核对定位](../../../crates/oasis7_chain_http_host/src/host/transfer_submit_api_explorer_tests.rs)；`explorer_p0_blocks_txs_tx_search_queries_return_expected_payloads` 与 `explorer_p1_endpoints_return_expected_payloads` 断言提交侧 JSON metadata，`crates/oasis7_runtime/src/tests/main_token.rs` 断言 `DomainEvent` 实扣 `fee_paid/fee_burned/fee_treasury`；UI 侧上限 vs 实扣标签与真实渲染仍未由此验收 | 定向单测与静态复核；未覆盖客户端 UI 真实渲染验收 | 不证明客户端 UI 标签渲染、完整恢复、mainnet readiness、外部 custody 或产品端到端闭环 |
| [PRD-P2P-ITX-002][r5] | [live chain/network identity 与签名前 fail-fast][r6] | live chain/network identity 与签名前 fail-fast | planned；[客户端测试分层入口](../../../testing-manual.md) 与 [链端验签对照][r9]；原 egui 桌面端 `crates/oasis7_client_launcher/src/{main_tests.rs,main_chain_status.rs,transfer_window.rs}` 已随 #7419 移除，不再作为当前 `main` 实现或测试入口；当前 `main` 尚无等价客户端 UI 身份缓存与签名前缺身份 fail-fast 自动化回归（标记为未验证，要求仍保留，链端验签不代签客户端 UI/重启验收） | 未验证（原 egui 路径仅作历史追溯，须针对现行客户端入口补齐等价验证并绑定实际候选） | 不证明当前客户端 UI 身份刷新/签名前 fail-fast、完整恢复、mainnet readiness、外部 custody 或产品端到端闭环 |
| [PRD-P2P-ITX-003][r7] | [Phase 2+ 独立第三方代付与动态费率市场设计审批边界][r8] | Phase 2+ 独立第三方代付与动态费率市场设计审批边界 | N/A；reason=本条只冻结尚未批准的 Phase 2+ 扩展范围（第三方 payer/sponsor 代付与动态费率市场/mempool 竞价排序），当前不存在本条承诺的第三方代付或竞价排序执行能力可验收；scope=仅未来第三方 fee_payer/sponsor 与动态费率市场审批前置边界，不豁免已落地字段与发送方自付协议手续费（#11200）验证；owner_role=fee/auth 执行设计主责；evidence_ref=[既有 Phase 2+ gate](mainchain-token-ideal-transaction.prd.md#explicit-non-goals-and-future-gate)；re-evaluate=单独第三方代付或动态费率市场执行模型获批或提出新增执行支持时重新建立实际测试映射 | 只读静态复核；未执行行为回归或验收，结果须绑定实际候选与场景 | 不证明当前在途实现、完整恢复、mainnet readiness、外部 custody 或产品端到端闭环 |

[r1]: #itx-surface
[r2]: mainchain-token-ideal-transaction.prd.md#itx-001
[r3]: #itx-signed-metadata
[r4]: #itx-validation
[r5]: mainchain-token-ideal-transaction.prd.md#itx-002
[r6]: #itx-live-identity
[r7]: mainchain-token-ideal-transaction.prd.md#itx-003
[r8]: #itx-phase2-gate
[r9]: ../../../crates/oasis7_chain_http_host/src/host/transfer_submit_api_tests.rs
