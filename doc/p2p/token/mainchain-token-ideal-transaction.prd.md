# oasis7 主链理想交易合同

- 对应设计文档: `doc/p2p/token/mainchain-token-ideal-transaction.design.md`
- 对应GitHub Issue/Project task truth: GitHub Issue / GitHub Project

## 1. Executive Summary

- **Authority:** 本三件套是主链 Token signed transaction metadata envelope 的稳定专业权威；它吸收已删除的 dated ideal-transaction source triad，并承接其 `PRD-P2P-ITX-001/002/003` 追溯身份。
- **Current contract:** `TransferMainToken` 已完成 signed metadata / API 合同及 `#11200` 真实协议手续费扣除（`required_fee = tx_base_fee + priority_tip <= max_fee`，其中 `max_fee` 为已签名费用上限、`required_fee` 为实际结算扣费；`tx_base_fee` 按 `gas_base_fee_burn_bps` 销毁、余数与 `priority_tip` 入 `gas_fee_treasury`）、新账户最小存活存款（`min_account_existential_deposit = 10_000_000` 原子单位 = `0.01 OC`）与零余额普通账户稀疏裁剪、以及进程内 `Arc<PreflightWorldView>` 零磁盘反序列化 RPC 预检快照缓存，不代表所有客户端 UI 展示义务均已验收。独立第三方 `fee_payer`、`sponsor`、动态基础费调节与 mempool 竞价排序仍不属于当前实现，不能据此作外部钱包/keystore 或完整公网经济宣称。
- **Success criteria:** runtime、node-local re-verification、submit、explorer、launcher 与 transfer auth helper 对同一字段集合和签名 payload 一致；客户端只从 live runtime chain status 获取 chain/network identity。

## 2. User Experience & Functionality

| Field | Current status | Contract |
| --- | --- | --- |
| `from_account_id` / `to_account_id` | implemented | Canonical account key guard (`#11199`)：`from_account_id` 必须为与签名公钥一致的 `oc:pk:<64-lowercase-hex>`；`to_account_id` 必须为规范 `oc:pk:<64-lowercase-hex>`、`protocol:<id>` 或 `msig.<id>`，裸 `agent_id`、`player:*`、`treasury:*`、`mtctrl:*` 及非小写十六进制 `oc:pk:*` 在 RPC、共识准入与 runtime 状态机全链路拒绝。 |
| `chain_id` / `network_id` | implemented | Signed metadata；`chain_id`（`1..=64` ASCII `[A-Za-z0-9._:-]`）在全部 `TransferMainToken` 中为必填（缺省 `None` 或旧 `octransferauth:v1:` 签名在客户端、共识准入与 runtime 执行全链路拒绝）且必须匹配运行态权威 `effective_chain_id`；客户端只从 live runtime chain status 获取 chain/network identity，缺失即 launcher submit fail-fast，不得 fallback。 |
| `tx_version` / `tx_type` | implemented | 全量采用 `octransferauth:v2:` 规范签名信封（`octransferauth:v1:` 已退役）；携带 v2 context 字段时强制 `2` / `asset_transfer`。 |
| `valid_until_unix_ms` | implemented | 携带时非正或相对已提交区块确定性时间戳（`committed_tick_unix_ms` / `committed_at_unix_ms > valid_until_unix_ms`）已过期即 reject；状态机执行不读取本地物理墙钟。 |
| `asset_id` / `memo` / `application_payload_hash` | implemented | 均为 signed/displayed metadata；主链 Token 当前 asset 为 `main_token`。 |
| `max_fee` / `priority_tip` / `fee_asset_id` | implemented (`#11200`) | 真实链上协议手续费上限与小费字段（均纳入 `octransferauth:v2:` 签名绑定）：`max_fee` 为发送方签名的手续费上限（signed fee cap），硬化配置下 `tx_base_fee = 1_000_000`（`0.001 OC`），强制实际结算手续费 `required_fee = tx_base_fee + priority_tip <= max_fee` 且发送方 `liquid_balance >= amount + required_fee`（否则原子拒绝）；`F_burn = floor(tx_base_fee * gas_base_fee_burn_bps / 10000)` 直接销毁（`total_supply -= F_burn`, `total_burned += F_burn`），`F_treasury = required_fee - F_burn` 贷记 `gas_fee_treasury`，`circulating_supply -= required_fee`。 |
| `min_account_existential_deposit` | implemented (`#11200`) | 硬化默认 `10_000_000`（`0.01 OC`）：向不存在（或已裁剪）的接收方创建新账户要求交易后总余额 `>= min_account_existential_deposit`（粉尘建户请求在 RPC 预检与状态机双层拒绝且零新键落树，已存活账户小额入账不受影响）；普通 `oc:pk:<64-lowercase-hex>` 账户总余额归零且无活跃受限授权/认领押金/未解锁创世桶时自动从 `main_token_balances` 裁剪，同时保留 `main_token_transfer_nonces`。 |
| `client_request_id` | implemented metadata-only | signed audit/idempotency metadata，不承诺 consensus-level dedupe。 |

All implemented fields (including the signed `max_fee` cap and optional `priority_tip`) are included in `TransferMainToken` signing payload and in node-local signature rebuild/reverification. HTTP preflight (`transfer_submit_api.rs` and `agent_claim_api.rs`) reads from the commit-refreshed in-memory `Arc<PreflightWorldView>` cache (`0` per-request disk snapshot deserializations on the hot path). Explorer p0/p1 and launcher surface the submitted metadata (signed `max_fee` cap and `priority_tip`), while `DomainEvent::{MainTokenTransferred, MainTokenTreasuryFunded, MainTokenVestingClaimed}` record the exact settled `fee_paid`, `fee_burned`, and `fee_treasury` amounts.

This remains a display obligation: JSON metadata and runtime settlement tests do not verify native/wasm UI labels (including distinguishing the signed `max_fee` cap from actual settled `fee_paid`), Chinese/English fee wording, or actual rendering; those surfaces require their own evidence and are not included in the completed scope.

### Canonical request shape

```json
{
  "from_account_id": "oc:pk:<public_key_hex>",
  "to_account_id": "oc:pk:<recipient_public_key_hex>",
  "amount": "20000000",
  "nonce": 7,
  "public_key": "<public_key_hex>",
  "signature": "<signature_hex>",
  "chain_id": "oasis7-public-testnet",
  "network_id": "public_testnet",
  "tx_version": 2,
  "tx_type": "asset_transfer",
  "valid_until_unix_ms": 1790000000000,
  "asset_id": "main_token",
  "memo": "optional note",
  "application_payload_hash": "blake3:<hex>",
  "max_fee": "1500000",
  "priority_tip": "250000",
  "fee_asset_id": "main_token",
  "client_request_id": "client-generated-id"
}
```

`amount`、`max_fee` 与可选 `priority_tip` 以主链 `OC` 最小原子单位（`u128`，`decimals = 9`，`1 OC = 10^9`）计价；JSON 线协议统一序列化为规范十进制字符串（如 `"42000000000"`），反序列化同时接受规范十进制字符串与非负整数字面量。

## 3. AI System Requirements (If Applicable)

不适用。本专题不引入 AI 模型能力；它只定义链上 Token transfer 的签名交易合同、发送方协议手续费边界与可审计展示边界。

## 4. Technical Specifications

### Explicit non-goals and future gate

`fee_payer`, `sponsor`, dynamic EIP-1559 congestion base-fee adjustment, mempool priority-tip ordering, multi-party sponsor allowance/revocation, and consensus-level `client_request_id` dedupe are **not** current features (fixed protocol-configured `tx_base_fee` + optional signed `priority_tip` ledger deduction bounded by `max_fee` and burn/`gas_fee_treasury` settlement landed in `#11200`). A separate sponsor/fee-market authority must define third-party payer authorization, sponsor allowance/revocation, dynamic base-fee feedback, and mempool ordering semantics before any of those extensions may be implemented or claimed.

### Integration and verification

Primary implementation surfaces are `crates/oasis7_world_state_records/src/events.rs`, `crates/oasis7_world_state_records/src/main_token.rs`, `crates/oasis7_world_state_records/src/main_token_fee.rs`, `crates/oasis7_world_state_publications/src/world/main_token_monetary_publication.rs`, `crates/oasis7_world_state_publications/src/world/main_token_monetary_fee_settlement.rs`, `crates/oasis7_chain_live_services/src/execution_persistence/preflight_snapshot_cache.rs`, `crates/oasis7_node_types/src/consensus_action_payload.rs`, `crates/oasis7_world_service/src/consensus_action_payload.rs`, `crates/oasis7_node/src/node_runtime_core.rs` (`NodeRuntime::effective_chain_id()` 优先解析显式绑定 / BFT scope `chain_id` 以覆盖正式链 `world_id != chain_id` 拓扑), chain-runtime transfer/explorer APIs, and `oasis7_launcher_backend` (`oasis7_game_launcher`; `oasis7_web_launcher` 已随 `#10571` 退役). （旧 egui `oasis7_client_launcher` 包及其 `transfer_auth` native/wasm 命令已随 #7419 移除，不再作为当前 `main` 验证入口。）

Required targeted evidence (backend/chain scope; chain-side signature verification does not substitute for current client UI, public-network, or restart acceptance):

```bash
env -u RUSTC_WRAPPER cargo check -p oasis7_chain_entry --bin oasis7_chain_runtime -p oasis7_launcher_backend --bin oasis7_game_launcher
env -u RUSTC_WRAPPER CARGO_INCREMENTAL=0 cargo test -p oasis7_chain_runtime --lib --features test_tier_full transfer_submit_api -- --nocapture
```

## 5. Risks & Roadmap

Current implementation status covers the signed transaction envelope, `#11200` sender-paid protocol fee deduction (`required_fee = tx_base_fee + priority_tip <= max_fee`) with EIP-1559 burn/`gas_fee_treasury` settlement, recipient existential-deposit enforcement, and commit-refreshed zero-disk-I/O RPC preflight caching. Client UI fee-cap vs. settled-fee labels and actual rendering remain unaccepted; see the [surface verification boundary](mainchain-token-ideal-transaction.design.md#itx-surface). The principal risk is semantic overclaim: the signed `max_fee` cap must remain clearly distinguished from the actual settled fee (`fee_paid = tx_base_fee + priority_tip`), and unimplemented Phase 2+ extensions (third-party `fee_payer`/`sponsor`, dynamic congestion base-fee adjustment, and mempool priority-tip ordering) must never be presented as active execution support. Phase 2+ remains separately scoped as described above.

## 6. Validation & Decision Record

| ID | Decision |
| --- | --- |
| <a id="itx-001"></a>`PRD-P2P-ITX-001` | Sign every implemented transaction metadata and fee-cap/tip field and use the same shape in node re-verification. |
| <a id="itx-002"></a>`PRD-P2P-ITX-002` | Use live chain status without launcher-local identity fallback. |
| <a id="itx-003"></a>`PRD-P2P-ITX-003` | Keep third-party `fee_payer` / `sponsor` semantics, dynamic congestion base-fee adjustment, and mempool priority-ordering policy as separately designed Phase 2+ work beyond `#11200` sender-paid protocol fee settlement. |

专业设计追踪导航：[PRD-P2P-ITX-001 字段](mainchain-token-ideal-transaction.design.md#itx-signed-metadata)、[结构校验](mainchain-token-ideal-transaction.design.md#itx-validation)、[展示边界](mainchain-token-ideal-transaction.design.md#itx-surface)、[PRD-P2P-ITX-002 live identity](mainchain-token-ideal-transaction.design.md#itx-live-identity)、[PRD-P2P-ITX-003 Phase 2+ 边界](mainchain-token-ideal-transaction.design.md#itx-phase2-gate)。仅定位上表既有决策，不更新客户端 UI 验收状态。
