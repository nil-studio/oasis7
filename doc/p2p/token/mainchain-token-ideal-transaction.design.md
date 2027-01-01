# oasis7 主链理想交易合同（设计）

- 对应需求文档: `doc/p2p/token/mainchain-token-ideal-transaction.prd.md`
- 对应GitHub Issue/Project task truth: GitHub Issue / GitHub Project


Trace refs: O7-REQ-78948fd8-29dc-4e9b-8a38-321ed37b7ad6, O7-REQ-d27a209c-a703-4443-92d9-acadb9820ed2；上位关联要求：[REQ-DWE-003 签名交易幂等与重放边界](../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-003)、[REQ-WR-GR-011 链上交易与世界资格隔离](../../product/world-rules-core-gameplay/governed-regional-capabilities-and-extensions.prd.md#req-wr-gr-011)。

## Design authority

This stable design absorbs the dated 2026-06-08 ideal-transaction design. Its purpose is a single signed metadata envelope shared by runtime, node-local re-verification, explorer, launcher and transfer-auth surfaces. It does not change consensus, custody, wallet, or fee-economics mechanisms.

## Phase 1 field and validation model

| Field group | Design rule |
| --- | --- |
| Canonical account keys | `from_account_id` must match the signer's `oc:pk:<64-lowercase-hex>` key, and `to_account_id` must satisfy canonical `oc:pk:<64-lowercase-hex>`, `protocol:<id>`, or `msig.<id>` grammar across HTTP preflight (`transfer_submit_api.rs`), node consensus admission (`node_runtime_main_token_policy.rs`), and runtime monetary publication (`#11199`). |
| Chain identity | `chain_id` (`1..=64` ASCII `[A-Za-z0-9._:-]`) is mandatory on every `TransferMainToken` and verified against `NodeRuntime::effective_chain_id()` / `WorldState.main_token_expected_chain_id`; `chain_id: None` and legacy `octransferauth:v1:` payloads are retired. `network_id` remains live-runtime sourced signed metadata without launcher-local fallbacks. |
| Context | All `TransferMainToken` proofs sign `octransferauth:v2:`; `tx_version=2` and `tx_type=asset_transfer` are required whenever v2 context fields are present. |
| Expiry | `valid_until_unix_ms` is signed; non-positive values or requests expired relative to deterministic committed block timestamp (`committed_at_unix_ms > valid_until_unix_ms`) are rejected without consulting wall-clock time in runtime state-machine evaluation. |
| Asset/application | `asset_id`, `memo`, and `application_payload_hash` are signed and displayable. |
| Protocol gas fee & priority tip (`#11200`) | `max_fee` and optional `priority_tip` are signed on `TransferMainToken`, `FundMainTokenTreasury`, and `ClaimMainTokenVesting` (plus `max_fee >= activation_fee_amount` cap on `ClaimAgent`). Hardened config sets `tx_base_fee = 1_000_000` (`0.001 OC`), enforces `required_fee = tx_base_fee + priority_tip <= max_fee` and `liquid_balance >= amount + required_fee`, burns `floor(tx_base_fee * gas_base_fee_burn_bps / 10000)` (`total_supply`↓, `total_burned`↑), routes the remainder + `priority_tip` to `gas_fee_treasury`, and decrements `circulating_supply` by `required_fee`. |
| Existential deposit & pruning (`#11200`) | Hardened config sets `min_account_existential_deposit = 10_000_000` (`0.01 OC`): creating/reopening an account in `main_token_balances` requires resulting total balance `>= min_account_existential_deposit` (dust account creation rejected with `0` new keys inserted; existing funded accounts and internal `__m4_escrow_beacon_oc__:` slots unaffected). Zero-balance ordinary `oc:pk:<64-lowercase-hex>` accounts with no active restricted grant, claim bond, or unvested genesis bucket are pruned from `main_token_balances` while preserving `main_token_transfer_nonces`. |
| In-memory preflight cache (`#11200`) | `oasis7_chain_live_services::execution_persistence::preflight_snapshot_cache` maintains a commit-refreshed `Arc<PreflightWorldView>` updated on `persist_execution_world*`, serving `preflight_validate_transfer_request` and `preflight_agent_claim_action` with `0` disk snapshot deserializations on the RPC hot path. |
| Client audit | `client_request_id` is signed audit/idempotency metadata only, not consensus dedupe. |

The signing payload and node-local signature rebuild use the same implemented fields. A submission whose live chain identity is unavailable fails before signing; structural validation rejects invalid v2 context and incomplete quote metadata.

## Surface contract

- Runtime action: `Action::TransferMainToken` carries the implemented metadata.
- Node: locally rebuilds/reverifies the same `octransferauth:v2:` signed payload against `NodeRuntime::effective_chain_id()` (resolving explicit bound/BFT `chain_id` ahead of `world_id`); no legacy `v1` fallback or node-local bypass.
- Explorer/launcher: display submitted metadata for audit without requiring raw JSON reconstruction.
- Fees (`#11200`): `max_fee` and `priority_tip` enforce deterministic on-chain fee charging (`required_fee = tx_base_fee + priority_tip <= max_fee`), recording `fee_paid`, `fee_burned`, and `fee_treasury` on `DomainEvent::{MainTokenTransferred, MainTokenTreasuryFunded, MainTokenVestingClaimed}`; third-party `fee_payer`/`sponsor` and dynamic mempool priority sorting remain future non-goals.

## Phase 2+ design boundary

No field may be added merely as an optional string. `fee_payer` requires separate payer authorization and debit; `sponsor` requires authorization, allowance/limits, revocation, abuse controls and audit; `priority_fee` requires mempool and execution ordering policy; real fee debit requires affordability, settlement, treasury/burn policy and explorer events. These require a separately approved fee/auth execution model.

## Rollout and residual risk

Phase 1 implementation status is limited to the signed-metadata/API scope. It does not close UI quote-label or actual-rendering acceptance: native/wasm and Chinese/English consumers still need surface-specific evidence under [itx-surface][r1]. The residual risk is semantic, not an operational shortcut: presenting fee quote fields as charged fees, or future fields as supported sponsor/priority execution, is false. This design cannot be used as mainnet readiness, external-custody, or token-economics authority.

## 追踪范围与未验收风险

本次只追踪配对 PRD 已有的冻结专业合同，不重开经济或安全决定；完成范围按上文限定为 metadata/API，不将未验收 UI 算入闭环。源码字节重核固定 main `b32d4782b4d3dbcafa7c2cd0864fb16e8016bbc0`（与原静态审读源一致）；静态定义与已有测试断言仅是验证定位，本次未执行 Rust、UI、签名、真实交易、费用、部署或恢复测试。共享 runtime、publication、persistence、launcher 与 CI 在途变更不作为已验收证据；原文“已实现/complete”不因本次追踪新增而获得新验证。

### 2.1 需求承接与分配表

| 上游 requirement / professional acceptance（path#fragment） | 具体 obligation 与适用条件 | 本设计条款（path#anchor） | 外部 owner / dependency | 明确排除或未覆盖范围 |
| --- | --- | --- | --- | --- |
| [PRD-P2P-ITX-001][r2] | Phase 1 metadata 字段进入签名 payload，node-local 重建同形 | [Phase 1 metadata 字段进入签名 payload，node-local 重建同形][r3] | Runtime signed payload 与 Node local re-verification 主责；`consensus_action_payload.rs::main_token_transfer_from_runtime_action` / `node_runtime_core.rs::build_local_main_token_action_signing_action` | 产品层不适用；reason=本关系仅追踪既有专业内部合同，不承接玩家价值、治理资格或世界权利；scope=Phase 1 metadata 字段进入签名 payload，node-local 重建同形，不覆盖端到端产品验收 |
| [PRD-P2P-ITX-001][r2] | v2 context、expiry 与 quote metadata 的结构校验 | [v2 context、expiry 与 quote metadata 的结构校验][r4] | Chain-runtime transfer submit parsing / preflight 主责；`transfer_submit_api.rs::parse_transfer_submit_request` / `preflight_validate_transfer_request` | 产品层不适用；reason=本关系仅追踪既有专业内部合同，不承接玩家价值、治理资格或世界权利；scope=v2 context、expiry 与 quote metadata 的结构校验，不覆盖端到端产品验收 |
| [PRD-P2P-ITX-001][r2] | 提交 metadata 的 audit 展示及 quote 标识 | [提交 metadata 的 audit 展示及 quote 标识][r1] | Chain-runtime explorer metadata 投影及 launcher 展示主责；`transfer_submit_api.rs` tracker 与 `transfer_submit_api_explorer_tests.rs` JSON 契约；UI 呈现独立验收 | 产品层不适用；reason=本关系仅追踪既有专业内部合同，不承接玩家价值、治理资格或世界权利；scope=提交 metadata 的 audit 展示及 quote 标识，不覆盖端到端产品验收 |
| [PRD-P2P-ITX-002][r5] | live chain/network identity 与签名前 fail-fast | [live chain/network identity 与签名前 fail-fast][r6] | Client launcher snapshot ingestion / chain status / interactive transfer 主责；`main_tests.rs` snapshot 用例、`main_chain_status.rs` 失联失效、`transfer_window.rs::submit_transfer` guard 分别核验 | 产品层不适用；reason=本关系仅追踪既有专业内部合同，不承接玩家价值、治理资格或世界权利；scope=live chain/network identity 与签名前 fail-fast，不覆盖端到端产品验收 |
| [PRD-P2P-ITX-003][r7] | Phase 2+ 独立 fee/auth 执行设计审批边界 | [Phase 2+ 独立 fee/auth 执行设计审批边界][r8] | 配对 PRD `PRD-P2P-ITX-003` 的独立 fee/auth execution 设计主责；本文件不授权未来 payer/sponsor/priority 执行 | 产品层不适用；reason=本关系仅追踪既有专业内部合同，不承接玩家价值、治理资格或世界权利；scope=Phase 2+ 独立 fee/auth 执行设计审批边界，不覆盖端到端产品验收 |

## 冻结设计条款与验证边界

<a id="itx-signed-metadata"></a>
### Phase 1 metadata 字段进入签名 payload，node-local 重建同形

承接 [PRD-P2P-ITX-001][r2]。签名字段一致性；不将 client_request_id 提升为 consensus dedupe。验证限界：`build_transfer_submit_action_payload_carries_v2_context_fields` 断言填入的 metadata 并验证 auth；`consensus_action_payload.rs::legacy_runtime_wrapper_preserves_contextual_v2_vector` 另有固定向量，不证明每字段变异拒绝矩阵。

<a id="itx-validation"></a>
### v2 context、expiry 与 quote metadata 的结构校验

承接 [PRD-P2P-ITX-001][r2]。tx_version=2、tx_type=asset_transfer；非正/过期 expiry、max_fee=0、缺 fee_asset_id 的拒绝边界。验证限界：`preflight_transfer_rejects_expired_v2_request` 断言 expired；`parse_transfer_submit_request_rejects_non_main_token_asset_id` 断言非法 asset；其余结构边界须单独核对源码/补证。

<a id="itx-surface"></a>
### 提交 metadata 的 audit 展示及 quote 标识

承接 [PRD-P2P-ITX-001][r2]。复用原 Surface contract；max_fee/fee_asset_id 仅报价，无自动扣款或结算。验证限界：现有 explorer p0/p1 测试断言 JSON metadata；UI label/quote wording/真实渲染仍未由此验收。

<a id="itx-live-identity"></a>
### live chain/network identity 与签名前 fail-fast

承接 [PRD-P2P-ITX-002][r5]。原字段模型明确 identity 不可 launcher-local fallback；不可用即拒绝签名。验证限界：`main_tests.rs::apply_web_snapshot_marks_control_plane_snapshot_received` 仅断言 snapshot identity 入 app；`main_chain_status.rs` 内联 tests 断失联清除及 stale poll；`transfer_window.rs::submit_transfer` 缺 identity 的签名前 guard 仅静态核查，直接缺失值提交测试尚未定位，仍为 planned 待补验证，不视为通过。

<a id="itx-phase2-gate"></a>
### Phase 2+ 独立 fee/auth 执行设计审批边界

承接 [PRD-P2P-ITX-003][r7]。保留 payer authorization/debit、sponsor allowance/revocation/abuse/audit、priority policy 与真实费用结算的独立前置设计。验证限界：人工核对 Explicit non-goals and future gate；未批准、未执行未来 payer/sponsor/priority 或结算行为。

### 11.1 验证映射表

| 上游 requirement / professional acceptance | 本设计条款 | 独立义务与失败边界 | 验证 source / 方法 | 本次结果与证据边界 | 未覆盖范围 |
| --- | --- | --- | --- | --- | --- |
| [PRD-P2P-ITX-001][r2] | [Phase 1 metadata 字段进入签名 payload，node-local 重建同形][r3] | Phase 1 metadata 字段进入签名 payload，node-local 重建同形 | [静态核对定位][r9]；`build_transfer_submit_action_payload_carries_v2_context_fields` 断言填入的 metadata 并验证 auth；`consensus_action_payload.rs::legacy_runtime_wrapper_preserves_contextual_v2_vector` 另有固定向量，不证明每字段变异拒绝矩阵 | 只读静态复核；未执行行为回归或验收，结果须绑定实际候选与场景 | 不证明当前在途实现、完整恢复、mainnet readiness、外部 custody 或产品端到端闭环 |
| [PRD-P2P-ITX-001][r2] | [v2 context、expiry 与 quote metadata 的结构校验][r4] | v2 context、expiry 与 quote metadata 的结构校验 | [静态核对定位][r9]；`preflight_transfer_rejects_expired_v2_request` 断言 expired；`parse_transfer_submit_request_rejects_non_main_token_asset_id` 断言非法 asset；其余结构边界须单独核对源码/补证 | 只读静态复核；未执行行为回归或验收，结果须绑定实际候选与场景 | 不证明当前在途实现、完整恢复、mainnet readiness、外部 custody 或产品端到端闭环 |
| [PRD-P2P-ITX-001][r2] | [提交 metadata 的 audit 展示及 quote 标识][r1] | 提交 metadata 的 audit 展示及 quote 标识 | [静态核对定位](../../../crates/oasis7_chain_runtime/src/host/transfer_submit_api_explorer_tests.rs)；`explorer_p0_blocks_txs_tx_search_queries_return_expected_payloads` 与 `explorer_p1_endpoints_return_expected_payloads` 断言 JSON metadata；UI label/quote wording/真实渲染仍未由此验收 | 只读静态复核；未执行行为回归或验收，结果须绑定实际候选与场景 | 不证明当前在途实现、完整恢复、mainnet readiness、外部 custody 或产品端到端闭环 |
| [PRD-P2P-ITX-002][r5] | [live chain/network identity 与签名前 fail-fast][r6] | live chain/network identity 与签名前 fail-fast | planned；[客户端测试分层入口](../../../testing-manual.md) 与 [链端验签对照][r9]；原 egui 桌面端 `crates/oasis7_client_launcher/src/{main_tests.rs,main_chain_status.rs,transfer_window.rs}` 已随 #7419 移除，不再作为当前 `main` 实现或测试入口；当前 `main` 尚无等价客户端 UI 身份缓存与签名前缺身份 fail-fast 自动化回归（标记为未验证，要求仍保留，链端验签不代签客户端 UI/重启验收） | 未验证（原 egui 路径仅作历史追溯，须针对现行客户端入口补齐等价验证并绑定实际候选） | 不证明当前客户端 UI 身份刷新/签名前 fail-fast、完整恢复、mainnet readiness、外部 custody 或产品端到端闭环 |
| [PRD-P2P-ITX-003][r7] | [Phase 2+ 独立 fee/auth 执行设计审批边界][r8] | Phase 2+ 独立 fee/auth 执行设计审批边界 | N/A；reason=本条只冻结尚未批准的 Phase 2+ 范围，当前不存在本条承诺的 payer/sponsor/priority 执行能力可验收；scope=仅未来 fee/auth execution 审批前置边界，不豁免 Phase 1 metadata 验证；owner_role=fee/auth 执行设计主责；evidence_ref=[既有 Phase 2+ gate](mainchain-token-ideal-transaction.prd.md#explicit-non-goals-and-future-gate)；re-evaluate=单独 fee/auth 执行模型获批或提出新增执行支持时重新建立实际测试映射 | 只读静态复核；未执行行为回归或验收，结果须绑定实际候选与场景 | 不证明当前在途实现、完整恢复、mainnet readiness、外部 custody 或产品端到端闭环 |

[r1]: #itx-surface
[r2]: mainchain-token-ideal-transaction.prd.md#itx-001
[r3]: #itx-signed-metadata
[r4]: #itx-validation
[r5]: mainchain-token-ideal-transaction.prd.md#itx-002
[r6]: #itx-live-identity
[r7]: mainchain-token-ideal-transaction.prd.md#itx-003
[r8]: #itx-phase2-gate
[r9]: ../../../crates/oasis7_chain_runtime/src/host/transfer_submit_api_tests.rs
