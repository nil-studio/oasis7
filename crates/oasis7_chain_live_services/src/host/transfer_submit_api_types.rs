pub use oasis7_client_api::chain_transfer_wire::{
    ChainTransferAccountEntry, ChainTransferAccountsResponse, ChainTransferSubmitRequest,
    ChainTransferSubmitResponse, MainTokenWireAmount, TransferLifecycleStatus,
};
pub use oasis7_client_api::tx_receipt::{
    ChainTxReceipt, ChainTxReceiptEvent, ChainTxReceiptResponse,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainTransferRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tx_hash: Option<String>,
    pub action_id: u64,
    pub from_account_id: String,
    pub to_account_id: String,
    #[serde(with = "oasis7_client_api::chain_transfer_wire::main_token_wire_amount")]
    pub amount: MainTokenWireAmount,
    pub nonce: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asset_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memo: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chain_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tx_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tx_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub valid_until_unix_ms: Option<i64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "oasis7_client_api::chain_transfer_wire::main_token_wire_amount::option"
    )]
    pub max_fee: Option<MainTokenWireAmount>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fee_asset_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub application_payload_hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_request_id: Option<String>,
    pub status: TransferLifecycleStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_height: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tx_index: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "oasis7_client_api::chain_transfer_wire::decimal_u128_wire::option"
    )]
    pub fee_charged: Option<u128>,
    pub submitted_at_unix_ms: i64,
    pub updated_at_unix_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainTransferStatusResponse {
    pub ok: bool,
    pub observed_at_unix_ms: i64,
    pub action_id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tx_hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<ChainTransferRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl ChainTransferStatusResponse {
    pub fn success(action_id: u64, status: ChainTransferRecord) -> Self {
        let tx_hash = status.tx_hash.clone();
        Self {
            ok: true,
            observed_at_unix_ms: super::super::now_unix_ms(),
            action_id,
            tx_hash,
            status: Some(status),
            error_code: None,
            error: None,
        }
    }

    pub fn error(action_id: u64, code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            ok: false,
            observed_at_unix_ms: super::super::now_unix_ms(),
            action_id,
            tx_hash: None,
            status: None,
            error_code: Some(code.into()),
            error: Some(message.into()),
        }
    }

    pub fn error_with_tx_hash(
        action_id: u64,
        tx_hash: Option<String>,
        code: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            ok: false,
            observed_at_unix_ms: super::super::now_unix_ms(),
            action_id,
            tx_hash,
            status: None,
            error_code: Some(code.into()),
            error: Some(message.into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainTransferHistoryResponse {
    pub ok: bool,
    pub observed_at_unix_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_filter: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status_filter: Option<TransferLifecycleStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action_filter: Option<u64>,
    pub limit: usize,
    pub total: usize,
    pub items: Vec<ChainTransferRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl ChainTransferHistoryResponse {
    pub fn success(
        account_filter: Option<String>,
        status_filter: Option<TransferLifecycleStatus>,
        action_filter: Option<u64>,
        limit: usize,
        total: usize,
        items: Vec<ChainTransferRecord>,
    ) -> Self {
        Self {
            ok: true,
            observed_at_unix_ms: super::super::now_unix_ms(),
            account_filter,
            status_filter,
            action_filter,
            limit,
            total,
            items,
            error_code: None,
            error: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainExplorerOverviewResponse {
    pub ok: bool,
    pub observed_at_unix_ms: i64,
    pub node_id: String,
    pub world_id: String,
    pub latest_height: u64,
    pub committed_height: u64,
    pub network_committed_height: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_block_hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_execution_block_hash: Option<String>,
    pub tracked_records: usize,
    pub transfer_total: usize,
    pub transfer_accepted: usize,
    pub transfer_pending: usize,
    pub transfer_confirmed: usize,
    pub transfer_failed: usize,
    pub transfer_timeout: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChainTransferLatencySummaryStatus {
    pub sample_count: usize,
    pub avg_latency_ms: Option<i64>,
    pub max_latency_ms: Option<i64>,
    pub p50_latency_ms: Option<i64>,
    pub p95_latency_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChainTransferMetricsStatus {
    pub tracked_records: usize,
    pub accepted_count: usize,
    pub pending_count: usize,
    pub confirmed_count: usize,
    pub failed_count: usize,
    pub timeout_count: usize,
    pub inflight_count: usize,
    pub oldest_inflight_age_ms: Option<i64>,
    pub recent_confirmation_latency: ChainTransferLatencySummaryStatus,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct TransferLifecycleCounters {
    pub total: usize,
    pub accepted: usize,
    pub pending: usize,
    pub confirmed: usize,
    pub failed: usize,
    pub timeout: usize,
}

impl ChainExplorerOverviewResponse {
    pub fn success(
        node_id: &str,
        world_id: &str,
        snapshot: &crate::oasis7_node::NodeSnapshot,
        counters: TransferLifecycleCounters,
    ) -> Self {
        Self {
            ok: true,
            observed_at_unix_ms: super::super::now_unix_ms(),
            node_id: node_id.to_string(),
            world_id: world_id.to_string(),
            latest_height: snapshot.consensus.latest_height,
            committed_height: snapshot.consensus.committed_height,
            network_committed_height: snapshot.consensus.network_committed_height,
            last_block_hash: snapshot.consensus.last_block_hash.clone(),
            last_execution_block_hash: snapshot.consensus.last_execution_block_hash.clone(),
            tracked_records: counters.total,
            transfer_total: counters.total,
            transfer_accepted: counters.accepted,
            transfer_pending: counters.pending,
            transfer_confirmed: counters.confirmed,
            transfer_failed: counters.failed,
            transfer_timeout: counters.timeout,
            error_code: None,
            error: None,
        }
    }
}
