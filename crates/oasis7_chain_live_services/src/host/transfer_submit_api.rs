use std::collections::{BTreeMap, VecDeque};
use std::net::TcpStream;
use std::path::Path;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, OnceLock};

use crate::oasis7_node::NodeRuntime;
use crate::oasis7_runtime::Action;
use crate::oasis7_world_service::consensus_action_payload::{
    ConsensusActionPayloadBody, MainTokenActionAuthError, MainTokenActionAuthProof,
    MainTokenActionAuthScheme, decode_consensus_action_payload,
    verify_main_token_runtime_action_auth_for_chain,
};
use serde::Serialize;

#[path = "transfer_submit_explorer_p1_api.rs"]
pub mod explorer_p1_api;
#[path = "transfer_submit_api_types.rs"]
pub mod types;

pub use self::types::{
    ChainExplorerOverviewResponse, ChainTransferAccountEntry, ChainTransferAccountsResponse,
    ChainTransferHistoryResponse, ChainTransferLatencySummaryStatus, ChainTransferMetricsStatus,
    ChainTransferRecord, ChainTransferStatusResponse, ChainTransferSubmitRequest,
    ChainTransferSubmitResponse, ChainTxReceipt, ChainTxReceiptEvent, ChainTxReceiptResponse,
    MainTokenWireAmount, TransferLifecycleCounters, TransferLifecycleStatus,
};

const TRANSFER_SUBMIT_PATH: &str = "/v1/chain/transfer/submit";
const TRANSFER_STATUS_PATH: &str = "/v1/chain/transfer/status";
const TRANSFER_RECEIPT_PATH: &str = "/v1/chain/transfer/receipt";
const TRANSFER_HISTORY_PATH: &str = "/v1/chain/transfer/history";
const TRANSFER_ACCOUNTS_PATH: &str = "/v1/chain/transfer/accounts";
const EXPLORER_OVERVIEW_PATH: &str = "/v1/chain/explorer/overview";
const EXPLORER_TRANSACTIONS_PATH: &str = "/v1/chain/explorer/transactions";
const EXPLORER_TRANSACTION_PATH: &str = "/v1/chain/explorer/transaction";
const ACCOUNT_ID_MAX_LEN: usize = 128;
const MAX_TRACKED_TRANSFER_RECORDS: usize = 500;
const DEFAULT_HISTORY_LIMIT: usize = 50;
const MAX_HISTORY_LIMIT: usize = 200;
const TRANSFER_PENDING_AFTER_MS: i64 = 800;
const TRANSFER_TIMEOUT_MS: i64 = 30_000;
const TRANSFER_ERROR_INVALID_REQUEST: &str = "invalid_request";
const TRANSFER_ERROR_INTERNAL: &str = "internal_error";
const TRANSFER_ERROR_SUBMIT_FAILED: &str = "submit_failed";
const TRANSFER_ERROR_NOT_FOUND: &str = "not_found";
const TRANSFER_ERROR_INVALID_SIGNATURE: &str = "invalid_signature";
const TRANSFER_ERROR_ACCOUNT_AUTH_MISMATCH: &str = "account_auth_mismatch";
const TRANSFER_ERROR_EXPIRED: &str = "expired";
const TRANSFER_ERROR_UNSUPPORTED_ASSET: &str = "unsupported_asset";
const TRANSFER_TX_VERSION_V2: u8 = 2;
const TRANSFER_TX_TYPE_ASSET_TRANSFER: &str = "asset_transfer";

pub static NEXT_TRANSFER_ACTION_ID: AtomicU64 = AtomicU64::new(1);
static TRANSFER_TRACKER: OnceLock<Mutex<TransferTracker>> = OnceLock::new();

#[path = "transfer_submit_api_tracker.rs"]
pub mod tracker;
pub(crate) use tracker::advance_transfer_lifecycle_status;
use tracker::*;
pub use tracker::{
    TrackedTransfer, summarize_transfer_latency_samples, try_build_chain_transfer_metrics_status,
};

#[expect(
    clippy::too_many_arguments,
    reason = "Stable protocol and runtime seam keeps independently validated inputs explicit."
)]
pub fn maybe_handle_transfer_submit_request(
    stream: &mut TcpStream,
    request_bytes: &[u8],
    runtime: &Arc<Mutex<NodeRuntime>>,
    method: &str,
    path: &str,
    node_id: &str,
    world_id: &str,
    execution_world_dir: &Path,
) -> Result<bool, String> {
    super::explorer_p0_api::configure_persistence_root(execution_world_dir);
    crate::tx_receipt_store::configure_persistence_root(execution_world_dir);

    if method.eq_ignore_ascii_case("POST") && path == TRANSFER_SUBMIT_PATH {
        return handle_transfer_submit(stream, request_bytes, runtime, execution_world_dir);
    }

    if !(method.eq_ignore_ascii_case("GET") || method.eq_ignore_ascii_case("HEAD")) {
        return Ok(false);
    }

    if path == TRANSFER_STATUS_PATH {
        return handle_transfer_status(
            stream,
            request_bytes,
            runtime,
            execution_world_dir,
            head_only(method),
        );
    }
    if path == TRANSFER_RECEIPT_PATH {
        return handle_transfer_receipt(
            stream,
            request_bytes,
            runtime,
            execution_world_dir,
            head_only(method),
        );
    }
    if path == TRANSFER_HISTORY_PATH {
        return handle_transfer_history(
            stream,
            request_bytes,
            runtime,
            execution_world_dir,
            head_only(method),
        );
    }
    if path == TRANSFER_ACCOUNTS_PATH {
        return handle_transfer_accounts(
            stream,
            runtime,
            node_id,
            world_id,
            execution_world_dir,
            head_only(method),
        );
    }
    if path == EXPLORER_OVERVIEW_PATH {
        return handle_explorer_overview(
            stream,
            runtime,
            node_id,
            world_id,
            execution_world_dir,
            head_only(method),
        );
    }
    if path == EXPLORER_TRANSACTIONS_PATH {
        return handle_explorer_transactions(
            stream,
            request_bytes,
            runtime,
            execution_world_dir,
            head_only(method),
        );
    }
    if path == EXPLORER_TRANSACTION_PATH {
        return handle_explorer_transaction(
            stream,
            request_bytes,
            runtime,
            execution_world_dir,
            head_only(method),
        );
    }

    if explorer_p1_api::maybe_handle_explorer_p1_request(
        stream,
        request_bytes,
        runtime,
        path,
        execution_world_dir,
        head_only(method),
    )? {
        return Ok(true);
    }

    if super::explorer_p0_api::maybe_handle_explorer_p0_request(
        stream,
        request_bytes,
        path,
        head_only(method),
    )? {
        return Ok(true);
    }

    Ok(false)
}

fn head_only(method: &str) -> bool {
    method.eq_ignore_ascii_case("HEAD")
}

fn handle_transfer_submit(
    stream: &mut TcpStream,
    request_bytes: &[u8],
    runtime: &Arc<Mutex<NodeRuntime>>,
    execution_world_dir: &Path,
) -> Result<bool, String> {
    let body = match super::feedback_submit_api::extract_http_json_body(request_bytes) {
        Ok(body) => body,
        Err(err) => {
            write_transfer_submit_error(stream, 400, TRANSFER_ERROR_INVALID_REQUEST, err.as_str())?;
            return Ok(true);
        }
    };
    let submit_request = match parse_transfer_submit_request(body) {
        Ok(request) => request,
        Err(err) => {
            write_transfer_submit_error(stream, 400, TRANSFER_ERROR_INVALID_REQUEST, err.as_str())?;
            return Ok(true);
        }
    };
    let Ok(expected_chain_id) = runtime.lock().map(|g| g.effective_chain_id().to_string()) else {
        write_transfer_submit_error(
            stream,
            502,
            TRANSFER_ERROR_INTERNAL,
            "failed to lock node runtime",
        )?;
        return Ok(true);
    };
    if let Err((code, message)) =
        verify_transfer_submit_request_auth_for_chain(&submit_request, expected_chain_id.as_str())
    {
        write_transfer_submit_error(stream, 400, code.as_str(), message.as_str())?;
        return Ok(true);
    }

    if let Err((code, message)) =
        preflight_validate_transfer_request(execution_world_dir, &submit_request)
    {
        write_transfer_submit_error(stream, 400, code.as_str(), message.as_str())?;
        return Ok(true);
    }

    let payload = match build_transfer_submit_action_payload(&submit_request) {
        Ok(payload) => payload,
        Err(err) => {
            write_transfer_submit_error(stream, 502, TRANSFER_ERROR_INTERNAL, err.as_str())?;
            return Ok(true);
        }
    };
    let tx_hash = oasis7_client_api::compute_consensus_envelope_tx_hash(payload.as_slice());
    let action_id = oasis7_client_api::derive_deterministic_transfer_action_id(payload.as_slice());
    if let Err(err) = runtime
        .lock()
        .map_err(|_| "failed to lock node runtime for transfer submit".to_string())?
        .submit_consensus_action_payload(action_id, payload)
    {
        write_transfer_submit_error(
            stream,
            502,
            TRANSFER_ERROR_SUBMIT_FAILED,
            format!("transfer submit failed: {err}").as_str(),
        )?;
        return Ok(true);
    }

    let now_ms = super::now_unix_ms();
    with_transfer_tracker(|tracker| tracker.record_accepted(action_id, &submit_request, now_ms));
    super::explorer_p0_api::record_transfer_accepted(action_id, &submit_request, now_ms);
    crate::tx_receipt_store::record_transfer_accepted(
        tx_hash.clone(),
        action_id,
        &submit_request,
        now_ms,
    );

    let response = ChainTransferSubmitResponse::success_with_tx_hash(action_id, tx_hash, now_ms);
    write_transfer_json_response(stream, 200, &response, false)
        .map_err(|err| format!("failed to write transfer submit response: {err}"))?;
    Ok(true)
}

fn handle_transfer_status(
    stream: &mut TcpStream,
    request_bytes: &[u8],
    runtime: &Arc<Mutex<NodeRuntime>>,
    execution_world_dir: &Path,
    head_only: bool,
) -> Result<bool, String> {
    let target = parse_http_target(request_bytes)?;
    let params = parse_query_params(target.as_str());
    let raw_tx_hash = params
        .get("tx_hash")
        .map(String::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let normalized_tx_hash = match raw_tx_hash {
        Some(raw) => match oasis7_client_api::normalize_tx_hash_hex(raw) {
            Ok(normalized) => Some(normalized),
            Err(err) => {
                let response = ChainTransferStatusResponse::error_with_tx_hash(
                    0,
                    Some(raw.to_string()),
                    TRANSFER_ERROR_INVALID_REQUEST,
                    err,
                );
                write_transfer_json_response(stream, 400, &response, head_only)?;
                return Ok(true);
            }
        },
        None => None,
    };
    let action_id = params
        .get("action_id")
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|value| *value > 0);
    if normalized_tx_hash.is_none() && action_id.is_none() {
        let response = ChainTransferStatusResponse::error(
            0,
            TRANSFER_ERROR_INVALID_REQUEST,
            "query parameter tx_hash or positive integer action_id is required",
        );
        write_transfer_json_response(stream, 400, &response, head_only)?;
        return Ok(true);
    }

    let now_ms = super::now_unix_ms();
    let mut tracker = lock_transfer_tracker();
    sync_tracker_from_runtime_with_dir(runtime, &mut tracker, Some(execution_world_dir))?;
    tracker.refresh_lifecycle_by_time(now_ms);
    let mut receipt_store = crate::tx_receipt_store::lock_receipt_store();
    receipt_store.refresh_lifecycle_by_time(now_ms);

    let persisted_entry = normalized_tx_hash
        .as_deref()
        .and_then(|h| receipt_store.get_entry_by_tx_hash(h))
        .or_else(|| action_id.and_then(|id| receipt_store.get_entry_by_action_id(id)));
    let resolved_action_id = action_id
        .or_else(|| persisted_entry.map(|e| e.receipt.action_id))
        .unwrap_or(0);

    let record = tracker
        .get_record(resolved_action_id)
        .map(|mut rec| {
            if let Some(entry) = persisted_entry {
                rec.tx_hash = Some(entry.receipt.tx_hash.clone());
                rec.block_height = entry.receipt.block_height;
                rec.block_hash = entry.receipt.block_hash.clone();
                rec.tx_index = entry.receipt.tx_index;
                rec.fee_charged = Some(entry.receipt.fee_charged);
                if entry.receipt.block_height.is_some() {
                    rec.status = entry.receipt.status;
                    rec.error_code = entry.receipt.error_code.clone();
                    rec.error = entry.receipt.error.clone();
                }
            }
            rec
        })
        .or_else(|| {
            persisted_entry
                .and_then(crate::tx_receipt_store::PersistedTxReceiptEntry::to_transfer_record)
        });

    let response = match record {
        Some(status) => ChainTransferStatusResponse::success(status.action_id, status),
        None => ChainTransferStatusResponse::error_with_tx_hash(
            resolved_action_id,
            normalized_tx_hash,
            TRANSFER_ERROR_NOT_FOUND,
            match action_id {
                Some(id) => format!("transfer action_id not found: {id}"),
                None => "transfer tx_hash not found".to_string(),
            },
        ),
    };
    write_transfer_json_response(stream, 200, &response, head_only)?;
    Ok(true)
}

fn write_history_invalid_request(
    stream: &mut TcpStream,
    account_filter: Option<String>,
    err: String,
    head_only: bool,
) -> Result<(), String> {
    let response = ChainTransferHistoryResponse {
        ok: false,
        observed_at_unix_ms: super::now_unix_ms(),
        account_filter,
        status_filter: None,
        action_filter: None,
        limit: 0,
        total: 0,
        items: Vec::new(),
        error_code: Some(TRANSFER_ERROR_INVALID_REQUEST.to_string()),
        error: Some(err),
    };
    write_transfer_json_response(stream, 400, &response, head_only)
}

fn handle_transfer_history(
    stream: &mut TcpStream,
    request_bytes: &[u8],
    runtime: &Arc<Mutex<NodeRuntime>>,
    execution_world_dir: &Path,
    head_only: bool,
) -> Result<bool, String> {
    let target = parse_http_target(request_bytes)?;
    let params = parse_query_params(target.as_str());

    let account_filter =
        match normalize_optional_account_filter(params.get("account_id").map(String::as_str)) {
            Ok(filter) => filter,
            Err(err) => {
                write_history_invalid_request(
                    stream,
                    params.get("account_id").cloned(),
                    err,
                    head_only,
                )?;
                return Ok(true);
            }
        };
    let action_filter = params
        .get("action_id")
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|value| *value > 0);
    let limit = params
        .get("limit")
        .and_then(|value| value.parse::<usize>().ok())
        .map(|value| value.clamp(1, MAX_HISTORY_LIMIT))
        .unwrap_or(DEFAULT_HISTORY_LIMIT);

    let mut tracker = lock_transfer_tracker();
    sync_tracker_from_runtime_with_dir(runtime, &mut tracker, Some(execution_world_dir))?;
    tracker.refresh_lifecycle_by_time(super::now_unix_ms());

    let (total, items) =
        tracker.query_history(account_filter.as_deref(), None, action_filter, limit);
    let response = ChainTransferHistoryResponse::success(
        account_filter,
        None,
        action_filter,
        limit,
        total,
        items,
    );
    write_transfer_json_response(stream, 200, &response, head_only)?;
    Ok(true)
}

fn handle_transfer_accounts(
    stream: &mut TcpStream,
    runtime: &Arc<Mutex<NodeRuntime>>,
    node_id: &str,
    world_id: &str,
    execution_world_dir: &Path,
    head_only: bool,
) -> Result<bool, String> {
    let mut tracker = lock_transfer_tracker();
    sync_tracker_from_runtime_with_dir(runtime, &mut tracker, Some(execution_world_dir))?;
    tracker.refresh_lifecycle_by_time(super::now_unix_ms());

    let response = build_transfer_accounts_response(node_id, world_id, execution_world_dir);
    write_transfer_json_response(stream, 200, &response, head_only)?;
    Ok(true)
}

fn handle_explorer_overview(
    stream: &mut TcpStream,
    runtime: &Arc<Mutex<NodeRuntime>>,
    node_id: &str,
    world_id: &str,
    execution_world_dir: &Path,
    head_only: bool,
) -> Result<bool, String> {
    let mut tracker = lock_transfer_tracker();
    sync_tracker_from_runtime_with_dir(runtime, &mut tracker, Some(execution_world_dir))?;
    tracker.refresh_lifecycle_by_time(super::now_unix_ms());

    let snapshot = runtime
        .lock()
        .map_err(|_| "failed to lock node runtime for explorer overview".to_string())?
        .snapshot();
    let counters = tracker.lifecycle_counters();
    let response = ChainExplorerOverviewResponse::success(node_id, world_id, &snapshot, counters);
    write_transfer_json_response(stream, 200, &response, head_only)?;
    Ok(true)
}

fn handle_explorer_transactions(
    stream: &mut TcpStream,
    request_bytes: &[u8],
    runtime: &Arc<Mutex<NodeRuntime>>,
    execution_world_dir: &Path,
    head_only: bool,
) -> Result<bool, String> {
    let target = parse_http_target(request_bytes)?;
    let params = parse_query_params(target.as_str());

    let account_filter =
        match normalize_optional_account_filter(params.get("account_id").map(String::as_str)) {
            Ok(filter) => filter,
            Err(err) => {
                write_history_invalid_request(
                    stream,
                    params.get("account_id").cloned(),
                    err,
                    head_only,
                )?;
                return Ok(true);
            }
        };
    let action_filter = params
        .get("action_id")
        .and_then(|value| value.parse::<u64>().ok())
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
                let response = ChainTransferHistoryResponse {
                    ok: false,
                    observed_at_unix_ms: super::now_unix_ms(),
                    account_filter: account_filter.clone(),
                    status_filter: None,
                    action_filter,
                    limit: 0,
                    total: 0,
                    items: Vec::new(),
                    error_code: Some(TRANSFER_ERROR_INVALID_REQUEST.to_string()),
                    error: Some(format!(
                        "query parameter status must be one of: accepted,pending,confirmed,failed,timeout; got `{raw}`"
                    )),
                };
                write_transfer_json_response(stream, 400, &response, head_only)?;
                return Ok(true);
            }
        },
        None => None,
    };
    let limit = params
        .get("limit")
        .and_then(|value| value.parse::<usize>().ok())
        .map(|value| value.clamp(1, MAX_HISTORY_LIMIT))
        .unwrap_or(DEFAULT_HISTORY_LIMIT);

    let mut tracker = lock_transfer_tracker();
    sync_tracker_from_runtime_with_dir(runtime, &mut tracker, Some(execution_world_dir))?;
    tracker.refresh_lifecycle_by_time(super::now_unix_ms());
    let (total, items) = tracker.query_history(
        account_filter.as_deref(),
        status_filter,
        action_filter,
        limit,
    );
    let response = ChainTransferHistoryResponse::success(
        account_filter,
        status_filter,
        action_filter,
        limit,
        total,
        items,
    );
    write_transfer_json_response(stream, 200, &response, head_only)?;
    Ok(true)
}

fn handle_explorer_transaction(
    stream: &mut TcpStream,
    request_bytes: &[u8],
    runtime: &Arc<Mutex<NodeRuntime>>,
    execution_world_dir: &Path,
    head_only: bool,
) -> Result<bool, String> {
    handle_transfer_status(
        stream,
        request_bytes,
        runtime,
        execution_world_dir,
        head_only,
    )
}

fn write_transfer_json_response<T: Serialize>(
    stream: &mut TcpStream,
    status_code: u16,
    payload: &T,
    head_only: bool,
) -> Result<(), String> {
    let body = serde_json::to_vec_pretty(payload)
        .map_err(|err| format!("failed to encode transfer API response: {err}"))?;
    super::write_json_response(stream, status_code, body.as_slice(), head_only)
        .map_err(|err| format!("failed to write transfer API response: {err}"))
}

fn build_transfer_accounts_response(
    node_id: &str,
    world_id: &str,
    execution_world_dir: &Path,
) -> ChainTransferAccountsResponse {
    let world = match super::execution_bridge::load_execution_world(execution_world_dir) {
        Ok(world) => world,
        Err(err) => {
            return ChainTransferAccountsResponse::error(
                super::now_unix_ms(),
                node_id,
                world_id,
                TRANSFER_ERROR_INTERNAL,
                err,
            );
        }
    };

    let mut accounts = world
        .main_token_account_balances()
        .into_iter()
        .map(|balance| {
            let last_nonce = world.main_token_last_transfer_nonce(balance.account_id.as_str());
            let next_nonce_hint = last_nonce.unwrap_or(0).saturating_add(1);
            let display_address = oasis7_client_api::encode_canonical_account_id_to_bech32(
                balance.account_id.as_str(),
            )
            .ok();
            ChainTransferAccountEntry {
                account_id: balance.account_id,
                display_address,
                liquid_balance: into_u128(balance.liquid_balance),
                vested_balance: into_u128(balance.vested_balance),
                restricted_starter_claim_balance: into_u128(
                    balance.restricted_starter_claim_balance,
                ),
                last_transfer_nonce: last_nonce,
                next_nonce_hint,
            }
        })
        .collect::<Vec<_>>();

    if let Some(node_account) = world.node_main_token_account(node_id) {
        let exists = accounts
            .iter()
            .any(|account| account.account_id == node_account);
        if !exists {
            let balance = world
                .main_token_account_balance(node_account)
                .cloned()
                .unwrap_or_default();
            let last_nonce = world.main_token_last_transfer_nonce(node_account);
            let display_address =
                oasis7_client_api::encode_canonical_account_id_to_bech32(node_account).ok();
            accounts.push(ChainTransferAccountEntry {
                account_id: node_account.to_string(),
                display_address,
                liquid_balance: into_u128(balance.liquid_balance),
                vested_balance: into_u128(balance.vested_balance),
                restricted_starter_claim_balance: into_u128(
                    balance.restricted_starter_claim_balance,
                ),
                last_transfer_nonce: last_nonce,
                next_nonce_hint: last_nonce.unwrap_or(0).saturating_add(1),
            });
        }
    }

    accounts.sort_by(|left, right| left.account_id.cmp(&right.account_id));
    ChainTransferAccountsResponse::success(super::now_unix_ms(), node_id, world_id, accounts)
}

pub fn preflight_validate_transfer_request(
    execution_world_dir: &Path,
    request: &ChainTransferSubmitRequest,
) -> Result<(), (String, String)> {
    if let Some(valid_until_unix_ms) = request.valid_until_unix_ms {
        let now_ms = super::now_unix_ms();
        if valid_until_unix_ms < now_ms {
            return Err((
                TRANSFER_ERROR_EXPIRED.to_string(),
                format!(
                    "transfer request expired: valid_until_unix_ms={valid_until_unix_ms} now_unix_ms={now_ms}"
                ),
            ));
        }
    }

    if let Some(asset_id) = request.asset_id.as_deref()
        && asset_id != "main_token"
    {
        return Err((
            TRANSFER_ERROR_UNSUPPORTED_ASSET.to_string(),
            format!("transfer asset_id is not supported: {asset_id}"),
        ));
    }

    let view = match super::execution_bridge::load_cached_execution_world_for_preflight(
        execution_world_dir,
    ) {
        Ok(view) => view,
        Err(err) => {
            return Err((
                TRANSFER_ERROR_INTERNAL.to_string(),
                format!("load execution world failed: {err}"),
            ));
        }
    };
    let state = view.state();

    let amount = into_u128(request.amount);
    if let Some(from_account) = state
        .main_token_balances
        .get(request.from_account_id.as_str())
        && into_u128(from_account.liquid_balance) < amount
    {
        return Err((
            "insufficient_balance".to_string(),
            format!(
                "insufficient balance: account={} transferable_balance={} restricted_starter_claim_balance={} amount={}",
                request.from_account_id,
                from_account.liquid_balance,
                from_account.restricted_starter_claim_balance,
                request.amount
            ),
        ));
    }

    let last_nonce = state
        .main_token_transfer_nonces
        .get(request.from_account_id.as_str())
        .copied()
        .unwrap_or(0);
    if last_nonce > 0 && request.nonce <= last_nonce {
        return Err((
            "nonce_replay".to_string(),
            format!(
                "nonce replay detected: account={} nonce={} last_nonce={}",
                request.from_account_id, request.nonce, last_nonce
            ),
        ));
    }

    let policy_epoch = view.policy_epoch();
    let effective_config = oasis7_world_state::state::apply_domain_event_main_token::helpers::resolve_main_token_effective_config_for_epoch(
        state,
        policy_epoch,
    );
    let fee_quote = oasis7_world_state::quote_main_token_tx_fee(
        effective_config.effective_tx_base_fee(),
        request.priority_tip.map(into_u128),
        request.max_fee.map(into_u128),
        effective_config.burn_policy.gas_base_fee_burn_bps,
    )
    .map_err(|err| ("fee_below_required".to_string(), err))?;

    if let Some(from_account) = state
        .main_token_balances
        .get(request.from_account_id.as_str())
    {
        let total_debit = amount.checked_add(fee_quote.required_fee).ok_or_else(|| {
            (
                TRANSFER_ERROR_INVALID_REQUEST.to_string(),
                format!(
                    "transfer debit overflow: amount={amount} fee_paid={}",
                    fee_quote.required_fee
                ),
            )
        })?;
        if into_u128(from_account.liquid_balance) < total_debit {
            return Err((
                "insufficient_balance".to_string(),
                format!(
                    "insufficient balance for amount plus fee: account={} transferable_balance={} restricted_starter_claim_balance={} amount={} required_fee={}",
                    request.from_account_id,
                    from_account.liquid_balance,
                    from_account.restricted_starter_claim_balance,
                    request.amount,
                    fee_quote.required_fee
                ),
            ));
        }
    }

    let target_before = state
        .main_token_balances
        .get(request.to_account_id.as_str());
    let target_total_after = target_before
        .and_then(oasis7_world_state::main_token_account_total_balance)
        .unwrap_or(0)
        .checked_add(amount)
        .ok_or_else(|| {
            (
                TRANSFER_ERROR_INVALID_REQUEST.to_string(),
                format!(
                    "transfer recipient balance overflow: to_account_id={}",
                    request.to_account_id
                ),
            )
        })?;
    oasis7_world_state::validate_main_token_recipient_existential_deposit(
        request.to_account_id.as_str(),
        target_before,
        target_total_after,
        effective_config.effective_min_account_existential_deposit(),
    )
    .map_err(|err| ("below_existential_deposit".to_string(), err))?;

    Ok(())
}

pub fn parse_transfer_submit_request(body: &[u8]) -> Result<ChainTransferSubmitRequest, String> {
    let mut request: ChainTransferSubmitRequest = serde_json::from_slice(body)
        .map_err(|err| format!("invalid transfer submit payload: {err}"))?;

    request.from_account_id =
        normalize_account_id(request.from_account_id.as_str(), "from_account_id")?;
    oasis7_world_state::main_token::validate_canonical_main_token_account_id(
        request.from_account_id.as_str(),
    )
    .map_err(|err| format!("invalid transfer from_account_id: {err}"))?;
    request.to_account_id = normalize_account_id(request.to_account_id.as_str(), "to_account_id")?;
    oasis7_world_state::main_token::validate_canonical_main_token_account_id(
        request.to_account_id.as_str(),
    )
    .map_err(|err| format!("invalid transfer to_account_id: {err}"))?;
    request.public_key =
        normalize_public_key_field(request.public_key.as_str(), "transfer public_key")?;
    request.signature =
        normalize_signature_field(request.signature.as_str(), "transfer signature")?;
    request.chain_id = request
        .chain_id
        .as_deref()
        .map(|raw| normalize_protocol_string(raw, "chain_id"))
        .transpose()?;
    request.network_id = request
        .network_id
        .as_deref()
        .map(|raw| normalize_protocol_string(raw, "network_id"))
        .transpose()?;
    request.asset_id = request
        .asset_id
        .as_deref()
        .map(|raw| normalize_protocol_string(raw, "asset_id"))
        .transpose()?;
    request.fee_asset_id = request
        .fee_asset_id
        .as_deref()
        .map(|raw| normalize_protocol_string(raw, "fee_asset_id"))
        .transpose()?;
    request.application_payload_hash = request
        .application_payload_hash
        .as_deref()
        .map(|raw| normalize_protocol_string(raw, "application_payload_hash"))
        .transpose()?;
    request.client_request_id = request
        .client_request_id
        .as_deref()
        .map(|raw| normalize_protocol_string(raw, "client_request_id"))
        .transpose()?;
    request.tx_type = request
        .tx_type
        .as_deref()
        .map(|raw| normalize_protocol_string(raw, "tx_type"))
        .transpose()?;
    request.memo = request
        .memo
        .as_deref()
        .map(normalize_transfer_memo)
        .transpose()?;

    if request
        .asset_id
        .as_deref()
        .is_some_and(|value| value != "main_token")
    {
        return Err("transfer asset_id must be `main_token` when present".to_string());
    }

    if request.from_account_id == request.to_account_id {
        return Err("transfer from_account_id and to_account_id cannot be the same".to_string());
    }
    if request.amount == 0 {
        return Err("transfer amount must be > 0".to_string());
    }
    if request.nonce == 0 {
        return Err("transfer nonce must be > 0".to_string());
    }
    let uses_v2_context = request.chain_id.is_some()
        || request.network_id.is_some()
        || request.tx_version.is_some()
        || request.tx_type.is_some()
        || request.valid_until_unix_ms.is_some()
        || request.max_fee.is_some()
        || request.priority_tip.is_some()
        || request.fee_asset_id.is_some()
        || request.application_payload_hash.is_some()
        || request.client_request_id.is_some()
        || request
            .asset_id
            .as_deref()
            .is_some_and(|value| value != "main_token")
        || request.memo.is_some();
    if uses_v2_context {
        if request.tx_version != Some(TRANSFER_TX_VERSION_V2) {
            return Err(format!(
                "transfer tx_version must be {TRANSFER_TX_VERSION_V2} when v2 context fields are present"
            ));
        }
        if request.tx_type.as_deref() != Some(TRANSFER_TX_TYPE_ASSET_TRANSFER) {
            return Err(format!(
                "transfer tx_type must be {TRANSFER_TX_TYPE_ASSET_TRANSFER} when v2 context fields are present"
            ));
        }
        if request.valid_until_unix_ms.is_some_and(|value| value <= 0) {
            return Err("transfer valid_until_unix_ms must be > 0".to_string());
        }
        if request.max_fee.is_some_and(|value| value == 0) {
            return Err("transfer max_fee must be > 0".to_string());
        }
        if request.priority_tip.is_some() && request.max_fee.is_none() {
            return Err("transfer max_fee is required when priority_tip is present".to_string());
        }
        if request.max_fee.is_some() && request.fee_asset_id.is_none() {
            return Err("transfer fee_asset_id is required when max_fee is present".to_string());
        }
    }
    Ok(request)
}

fn normalize_protocol_string(raw: &str, label: &str) -> Result<String, String> {
    let value = raw.trim();
    if value.is_empty() {
        return Err(format!("{label} cannot be empty"));
    }
    if value.len() > ACCOUNT_ID_MAX_LEN {
        return Err(format!("{label} exceeds max length {ACCOUNT_ID_MAX_LEN}"));
    }
    if !value
        .bytes()
        .all(transfer_submit_api_support::is_allowed_account_id_byte)
    {
        return Err(format!("{label} contains unsupported characters"));
    }
    Ok(value.to_string())
}

fn normalize_transfer_memo(raw: &str) -> Result<String, String> {
    let value = raw.trim();
    if value.is_empty() {
        return Err("memo cannot be empty".to_string());
    }
    if value.len() > ACCOUNT_ID_MAX_LEN {
        return Err(format!("memo exceeds max length {ACCOUNT_ID_MAX_LEN}"));
    }
    Ok(value.to_string())
}

pub fn verify_transfer_submit_request_auth_for_chain(
    request: &ChainTransferSubmitRequest,
    expected_chain_id: &str,
) -> Result<(), (String, String)> {
    let action = build_transfer_submit_action(request);
    let proof = build_transfer_submit_auth_proof(request);
    verify_main_token_runtime_action_auth_for_chain(&action, &proof, expected_chain_id)
        .map(|_| ())
        .map_err(map_transfer_auth_error)
}

pub fn verify_transfer_submit_request_auth(
    request: &ChainTransferSubmitRequest,
) -> Result<(), (String, String)> {
    let expected_chain_id = request.chain_id.as_deref().ok_or_else(|| {
        (
            TRANSFER_ERROR_INVALID_REQUEST.to_string(),
            "main token signing chain_id is required".to_string(),
        )
    })?;
    verify_transfer_submit_request_auth_for_chain(request, expected_chain_id)
}

#[path = "transfer_submit_api_support.rs"]
pub mod transfer_submit_api_support;

use transfer_submit_api_support::*;
pub use transfer_submit_api_support::{
    build_transfer_submit_action, build_transfer_submit_action_payload, parse_http_target,
    parse_query_params, parse_transfer_lifecycle_status, with_transfer_tracker,
};

fn into_u128<T: Into<u128>>(value: T) -> u128 {
    value.into()
}
