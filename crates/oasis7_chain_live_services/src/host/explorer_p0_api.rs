use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::net::TcpStream;
use std::path::Path;

use crate::oasis7_node::NodeCommittedActionBatch;
use oasis7_client_api::MainTokenWireAmount;

use super::transfer_submit_api::{
    ChainTransferSubmitRequest, TransferLifecycleStatus, parse_http_target, parse_query_params,
    parse_transfer_lifecycle_status,
};
use explorer_p0_api_support::lock_store;

#[path = "explorer_p0_api_support.rs"]
pub(crate) mod explorer_p0_api_support;
#[path = "explorer_p0_store.rs"]
mod explorer_p0_store;

const EXPLORER_ERROR_INVALID_REQUEST: &str = "invalid_request";
const EXPLORER_ERROR_NOT_FOUND: &str = "not_found";
const EXPLORER_INDEX_FILE: &str = "explorer-index.json";
const EXPLORER_INDEX_VERSION: u32 = 1;
const EXPLORER_MAX_TRACKED_BLOCKS: usize = 2_000;
const EXPLORER_MAX_TRACKED_TXS: usize = 5_000;
const EXPLORER_DEFAULT_LIMIT: usize = 50;
const EXPLORER_MAX_LIMIT: usize = 200;
const EXPLORER_MAX_SEARCH_QUERY_LEN: usize = 128;
const EXPLORER_MAX_SEARCH_RESULTS: usize = 50;
const EXPLORER_BLOCKS_PATH: &str = "/v1/chain/explorer/blocks";
const EXPLORER_BLOCK_PATH: &str = "/v1/chain/explorer/block";
const EXPLORER_TXS_PATH: &str = "/v1/chain/explorer/txs";
const EXPLORER_TX_PATH: &str = "/v1/chain/explorer/tx";
const EXPLORER_SEARCH_PATH: &str = "/v1/chain/explorer/search";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExplorerBlockItem {
    pub height: u64,
    pub slot: u64,
    pub epoch: u64,
    pub block_hash: String,
    pub action_root: String,
    pub action_count: usize,
    pub committed_at_unix_ms: i64,
    #[serde(default)]
    pub tx_hashes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExplorerTxItem {
    pub tx_hash: String,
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
    pub submitted_at_unix_ms: i64,
    pub updated_at_unix_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub block_height: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub block_hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExplorerBlocksResponse {
    pub ok: bool,
    pub observed_at_unix_ms: i64,
    pub limit: usize,
    pub cursor: usize,
    pub total: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<usize>,
    #[serde(default)]
    pub items: Vec<ExplorerBlockItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExplorerBlockResponse {
    pub ok: bool,
    pub observed_at_unix_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub block_hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub block: Option<ExplorerBlockItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExplorerTxsResponse {
    pub ok: bool,
    pub observed_at_unix_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_filter: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status_filter: Option<TransferLifecycleStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action_filter: Option<u64>,
    pub limit: usize,
    pub cursor: usize,
    pub total: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<usize>,
    #[serde(default)]
    pub items: Vec<ExplorerTxItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExplorerTxResponse {
    pub ok: bool,
    pub observed_at_unix_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tx_hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tx: Option<ExplorerTxItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExplorerSearchHit {
    pub item_type: String,
    pub key: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExplorerSearchResponse {
    pub ok: bool,
    pub observed_at_unix_ms: i64,
    pub q: String,
    pub total: usize,
    #[serde(default)]
    pub items: Vec<ExplorerSearchHit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub fn configure_persistence_root(execution_world_dir: &Path) {
    let mut store = lock_store();
    store.configure_persistence_path(execution_world_dir);
    store.ensure_loaded();
}

pub fn record_transfer_accepted(action_id: u64, request: &ChainTransferSubmitRequest, now_ms: i64) {
    let mut store = lock_store();
    store.record_transfer_accepted(action_id, request, now_ms);
}

pub fn ingest_committed_batches(batches: &[NodeCommittedActionBatch]) {
    let mut store = lock_store();
    store.ingest_batches(batches);
}

pub fn maybe_handle_explorer_p0_request(
    stream: &mut TcpStream,
    request_bytes: &[u8],
    path: &str,
    head_only: bool,
) -> Result<bool, String> {
    match path {
        EXPLORER_BLOCKS_PATH => handle_explorer_blocks(stream, request_bytes, head_only),
        EXPLORER_BLOCK_PATH => handle_explorer_block(stream, request_bytes, head_only),
        EXPLORER_TXS_PATH => handle_explorer_txs(stream, request_bytes, head_only),
        EXPLORER_TX_PATH => handle_explorer_tx(stream, request_bytes, head_only),
        EXPLORER_SEARCH_PATH => handle_explorer_search(stream, request_bytes, head_only),
        _ => Ok(false),
    }
}

pub fn handle_explorer_blocks(
    stream: &mut TcpStream,
    request_bytes: &[u8],
    head_only: bool,
) -> Result<bool, String> {
    let target = parse_http_target(request_bytes)?;
    let params = parse_query_params(target.as_str());
    let (limit, cursor) = match parse_page_params(&params) {
        Ok(params) => params,
        Err(err) => {
            let response = ExplorerBlocksResponse {
                ok: false,
                observed_at_unix_ms: super::now_unix_ms(),
                limit: EXPLORER_DEFAULT_LIMIT,
                cursor: 0,
                total: 0,
                next_cursor: None,
                items: Vec::new(),
                error_code: Some(EXPLORER_ERROR_INVALID_REQUEST.to_string()),
                error: Some(err),
            };
            write_json(stream, 400, &response, head_only)?;
            return Ok(true);
        }
    };

    let mut store = lock_store();
    store.refresh_lifecycle_by_time(super::now_unix_ms());
    let response = store.query_blocks(limit, cursor);
    write_json(stream, 200, &response, head_only)?;
    Ok(true)
}

pub fn handle_explorer_block(
    stream: &mut TcpStream,
    request_bytes: &[u8],
    head_only: bool,
) -> Result<bool, String> {
    let target = parse_http_target(request_bytes)?;
    let params = parse_query_params(target.as_str());

    let height = params
        .get("height")
        .and_then(|raw| raw.parse::<u64>().ok())
        .filter(|height| *height > 0);
    let hash = params
        .get("hash")
        .map(String::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if height.is_none() && hash.is_none() {
        let response = ExplorerBlockResponse {
            ok: false,
            observed_at_unix_ms: super::now_unix_ms(),
            height: None,
            block_hash: None,
            block: None,
            error_code: Some(EXPLORER_ERROR_INVALID_REQUEST.to_string()),
            error: Some("query parameter height or hash is required".to_string()),
        };
        write_json(stream, 400, &response, head_only)?;
        return Ok(true);
    }

    let mut store = lock_store();
    store.refresh_lifecycle_by_time(super::now_unix_ms());
    let response = store.query_block(height, hash);
    write_json(stream, 200, &response, head_only)?;
    Ok(true)
}

pub fn handle_explorer_txs(
    stream: &mut TcpStream,
    request_bytes: &[u8],
    head_only: bool,
) -> Result<bool, String> {
    let target = parse_http_target(request_bytes)?;
    let params = parse_query_params(target.as_str());
    let (limit, cursor) = match parse_page_params(&params) {
        Ok(params) => params,
        Err(err) => {
            let response = ExplorerTxsResponse {
                ok: false,
                observed_at_unix_ms: super::now_unix_ms(),
                account_filter: None,
                status_filter: None,
                action_filter: None,
                limit: EXPLORER_DEFAULT_LIMIT,
                cursor: 0,
                total: 0,
                next_cursor: None,
                items: Vec::new(),
                error_code: Some(EXPLORER_ERROR_INVALID_REQUEST.to_string()),
                error: Some(err),
            };
            write_json(stream, 400, &response, head_only)?;
            return Ok(true);
        }
    };

    let account_filter = match super::transfer_submit_api::transfer_submit_api_support::normalize_optional_account_filter(
        params.get("account_id").map(String::as_str),
    ) {
        Ok(filter) => filter,
        Err(err) => {
            let response = ExplorerTxsResponse {
                ok: false,
                observed_at_unix_ms: super::now_unix_ms(),
                account_filter: params.get("account_id").cloned(),
                status_filter: None,
                action_filter: None,
                limit,
                cursor,
                total: 0,
                next_cursor: None,
                items: Vec::new(),
                error_code: Some(EXPLORER_ERROR_INVALID_REQUEST.to_string()),
                error: Some(err),
            };
            write_json(stream, 400, &response, head_only)?;
            return Ok(true);
        }
    };
    let action_filter = params
        .get("action_id")
        .and_then(|raw| raw.parse::<u64>().ok())
        .filter(|value| *value > 0);
    let status_filter = match params
        .get("status")
        .map(String::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(raw) => match parse_transfer_lifecycle_status(raw) {
            Some(status) => Some(status),
            None => {
                let response = ExplorerTxsResponse {
                    ok: false,
                    observed_at_unix_ms: super::now_unix_ms(),
                    account_filter,
                    status_filter: None,
                    action_filter,
                    limit,
                    cursor,
                    total: 0,
                    next_cursor: None,
                    items: Vec::new(),
                    error_code: Some(EXPLORER_ERROR_INVALID_REQUEST.to_string()),
                    error: Some(
                        "query parameter status must be one of: accepted,pending,confirmed,failed,timeout"
                            .to_string(),
                    ),
                };
                write_json(stream, 400, &response, head_only)?;
                return Ok(true);
            }
        },
        None => None,
    };

    let mut store = lock_store();
    store.refresh_lifecycle_by_time(super::now_unix_ms());
    let response = store.query_txs(
        account_filter.as_deref(),
        status_filter,
        action_filter,
        limit,
        cursor,
    );
    write_json(stream, 200, &response, head_only)?;
    Ok(true)
}

pub fn handle_explorer_tx(
    stream: &mut TcpStream,
    request_bytes: &[u8],
    head_only: bool,
) -> Result<bool, String> {
    let target = parse_http_target(request_bytes)?;
    let params = parse_query_params(target.as_str());

    let tx_hash = params
        .get("tx_hash")
        .map(String::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|raw| {
            oasis7_client_api::normalize_tx_hash_hex(raw).unwrap_or_else(|_| raw.to_string())
        });
    let action_id = match params
        .get("action_id")
        .map(String::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        None => None,
        Some(raw) => match raw.parse::<u64>().ok().filter(|&v| v > 0) {
            Some(id) => Some(id),
            None => {
                let response = ExplorerTxResponse {
                    ok: false,
                    observed_at_unix_ms: super::now_unix_ms(),
                    tx_hash,
                    action_id: None,
                    tx: None,
                    error_code: Some(EXPLORER_ERROR_INVALID_REQUEST.to_string()),
                    error: Some("query parameter action_id must be a positive integer".to_string()),
                };
                write_json(stream, 400, &response, head_only)?;
                return Ok(true);
            }
        },
    };

    if tx_hash.is_none() && action_id.is_none() {
        let response = ExplorerTxResponse {
            ok: false,
            observed_at_unix_ms: super::now_unix_ms(),
            tx_hash: None,
            action_id: None,
            tx: None,
            error_code: Some(EXPLORER_ERROR_INVALID_REQUEST.to_string()),
            error: Some("query parameter tx_hash or action_id is required".to_string()),
        };
        write_json(stream, 400, &response, head_only)?;
        return Ok(true);
    }

    let mut store = lock_store();
    store.refresh_lifecycle_by_time(super::now_unix_ms());
    let response = store.query_tx(tx_hash.as_deref(), action_id);
    let status = if response.error_code.as_deref() == Some(EXPLORER_ERROR_INVALID_REQUEST) {
        400
    } else {
        200
    };
    write_json(stream, status, &response, head_only)?;
    Ok(true)
}

pub fn handle_explorer_search(
    stream: &mut TcpStream,
    request_bytes: &[u8],
    head_only: bool,
) -> Result<bool, String> {
    let target = parse_http_target(request_bytes)?;
    let params = parse_query_params(target.as_str());

    let q = params
        .get("q")
        .map(String::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let Some(q) = q else {
        let response = ExplorerSearchResponse {
            ok: false,
            observed_at_unix_ms: super::now_unix_ms(),
            q: String::new(),
            total: 0,
            items: Vec::new(),
            error_code: Some(EXPLORER_ERROR_INVALID_REQUEST.to_string()),
            error: Some("query parameter q is required".to_string()),
        };
        write_json(stream, 400, &response, head_only)?;
        return Ok(true);
    };
    if q.len() > EXPLORER_MAX_SEARCH_QUERY_LEN {
        let response = ExplorerSearchResponse {
            ok: false,
            observed_at_unix_ms: super::now_unix_ms(),
            q: q.to_string(),
            total: 0,
            items: Vec::new(),
            error_code: Some(EXPLORER_ERROR_INVALID_REQUEST.to_string()),
            error: Some(format!(
                "query parameter q exceeds max length {}",
                EXPLORER_MAX_SEARCH_QUERY_LEN
            )),
        };
        write_json(stream, 400, &response, head_only)?;
        return Ok(true);
    }

    let search_key = if oasis7_client_api::looks_like_oc_bech32_address(q) {
        match oasis7_client_api::decode_bech32_to_canonical_account_id(q) {
            Ok(canonical) => canonical,
            Err(err) => {
                let response = ExplorerSearchResponse {
                    ok: false,
                    observed_at_unix_ms: super::now_unix_ms(),
                    q: q.to_string(),
                    total: 0,
                    items: Vec::new(),
                    error_code: Some(EXPLORER_ERROR_INVALID_REQUEST.to_string()),
                    error: Some(format!("invalid oc1 bech32 search query: {err}")),
                };
                write_json(stream, 400, &response, head_only)?;
                return Ok(true);
            }
        }
    } else {
        q.to_string()
    };

    let mut store = lock_store();
    store.refresh_lifecycle_by_time(super::now_unix_ms());
    let mut response = store.query_search(search_key.as_str());
    response.q = q.to_string();
    write_json(stream, 200, &response, head_only)?;
    Ok(true)
}

fn write_json<T: Serialize>(
    stream: &mut TcpStream,
    status_code: u16,
    payload: &T,
    head_only: bool,
) -> Result<(), String> {
    let body = serde_json::to_vec_pretty(payload)
        .map_err(|err| format!("encode explorer P0 API response failed: {err}"))?;
    super::write_json_response(stream, status_code, body.as_slice(), head_only)
        .map_err(|err| format!("write explorer P0 API response failed: {err}"))
}

fn parse_page_params(params: &BTreeMap<String, String>) -> Result<(usize, usize), String> {
    explorer_p0_api_support::parse_page_params(
        params,
        EXPLORER_DEFAULT_LIMIT,
        EXPLORER_MAX_LIMIT,
        true,
        "query parameter cursor must be an integer",
    )
}

#[doc(hidden)]
pub fn reset_store_for_tests() {
    explorer_p0_api_support::reset_store_for_tests();
}
