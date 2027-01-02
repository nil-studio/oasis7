use super::*;

pub use oasis7_client_api::auth_field_support::{
    normalize_public_key_field, normalize_required_field,
};

pub fn parse_http_target(request_bytes: &[u8]) -> Result<String, String> {
    let request = std::str::from_utf8(request_bytes)
        .map_err(|_| "invalid HTTP request: non UTF-8 payload".to_string())?;
    let line = request
        .lines()
        .next()
        .ok_or_else(|| "invalid HTTP request: missing request line".to_string())?;
    let target = line
        .split_whitespace()
        .nth(1)
        .ok_or_else(|| "invalid HTTP request: missing request target".to_string())?;
    Ok(target.to_string())
}

pub fn parse_query_params(target: &str) -> BTreeMap<String, String> {
    let mut params = BTreeMap::new();
    let query = match target.split_once('?') {
        Some((_, query)) => query,
        None => return params,
    };

    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (key, value) = match pair.split_once('=') {
            Some((key, value)) => (key, value),
            None => (pair, ""),
        };
        let key = percent_decode(key);
        let value = percent_decode(value);
        if key.is_empty() {
            continue;
        }
        params.insert(key, value);
    }
    params
}

pub fn parse_transfer_lifecycle_status(raw: &str) -> Option<TransferLifecycleStatus> {
    TransferLifecycleStatus::parse_str(raw)
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut cursor = 0_usize;
    let mut output = Vec::with_capacity(bytes.len());

    while cursor < bytes.len() {
        let byte = bytes[cursor];
        if byte == b'+' {
            output.push(b' ');
            cursor += 1;
            continue;
        }
        if byte == b'%' && cursor + 2 < bytes.len() {
            let high = hex_value(bytes[cursor + 1]);
            let low = hex_value(bytes[cursor + 2]);
            if let (Some(high), Some(low)) = (high, low) {
                output.push((high << 4) | low);
                cursor += 3;
                continue;
            }
        }
        output.push(byte);
        cursor += 1;
    }

    String::from_utf8(output).unwrap_or_else(|_| raw.to_string())
}

fn hex_value(raw: u8) -> Option<u8> {
    match raw {
        b'0'..=b'9' => Some(raw - b'0'),
        b'a'..=b'f' => Some(raw - b'a' + 10),
        b'A'..=b'F' => Some(raw - b'A' + 10),
        _ => None,
    }
}

pub fn normalize_signature_field(raw: &str, label: &str) -> Result<String, String> {
    normalize_required_field(raw, label)
}

pub fn normalize_account_id(raw: &str, field: &str) -> Result<String, String> {
    let account_id = raw.trim();
    if account_id.is_empty() {
        return Err(format!("transfer {field} cannot be empty"));
    }
    if oasis7_client_api::looks_like_oc_bech32_address(account_id) {
        return oasis7_client_api::decode_bech32_to_canonical_account_id(account_id)
            .map_err(|err| format!("invalid transfer {field} bech32 address: {err}"));
    }
    if account_id.len() > ACCOUNT_ID_MAX_LEN {
        return Err(format!(
            "transfer {field} exceeds max length {ACCOUNT_ID_MAX_LEN}"
        ));
    }
    if !account_id.bytes().all(is_allowed_account_id_byte) {
        return Err(format!(
            "transfer {field} must only contain ASCII letters, digits, ':', '-', '_' or '.'"
        ));
    }
    Ok(account_id.to_string())
}

pub fn normalize_optional_account_filter(raw: Option<&str>) -> Result<Option<String>, String> {
    let Some(trimmed) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    if oasis7_client_api::looks_like_oc_bech32_address(trimmed) {
        return oasis7_client_api::decode_bech32_to_canonical_account_id(trimmed)
            .map(Some)
            .map_err(|err| format!("invalid account_id bech32 address: {err}"));
    }
    Ok(Some(trimmed.to_string()))
}

pub fn is_allowed_account_id_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b':' | b'-' | b'_' | b'.')
}

pub fn next_transfer_action_id() -> Result<u64, String> {
    super::super::runtime_submission::next_submit_action_id(&NEXT_TRANSFER_ACTION_ID, "transfer")
}

pub fn build_transfer_submit_action_payload(
    request: &ChainTransferSubmitRequest,
) -> Result<Vec<u8>, String> {
    let action = build_transfer_submit_action(request);
    super::super::runtime_submission::encode_token(
        action,
        build_transfer_submit_auth_proof(request),
    )
}

pub fn build_transfer_submit_action(request: &ChainTransferSubmitRequest) -> Action {
    oasis7_client_api::build_transfer_main_token_action_with_priority_tip(
        request.from_account_id.clone(),
        request.to_account_id.clone(),
        request.amount,
        request.nonce,
        request.priority_tip,
        oasis7_client_api::MainTokenTransferActionMeta {
            asset_id: request.asset_id.clone(),
            memo: request.memo.clone(),
            chain_id: request.chain_id.clone(),
            network_id: request.network_id.clone(),
            tx_version: request.tx_version,
            tx_type: request.tx_type.clone(),
            valid_until_unix_ms: request.valid_until_unix_ms,
            max_fee: request.max_fee,
            fee_asset_id: request.fee_asset_id.clone(),
            application_payload_hash: request.application_payload_hash.clone(),
            client_request_id: request.client_request_id.clone(),
        },
    )
}

pub fn build_transfer_submit_auth_proof(
    request: &ChainTransferSubmitRequest,
) -> MainTokenActionAuthProof {
    MainTokenActionAuthProof {
        scheme: MainTokenActionAuthScheme::Ed25519,
        account_id: request.from_account_id.clone(),
        chain_id: request.chain_id.clone(),
        controller_nonce: None,
        public_key: Some(request.public_key.clone()),
        signature: Some(request.signature.clone()),
        threshold: None,
        participant_signatures: Vec::new(),
    }
}

pub fn map_transfer_auth_error(error: MainTokenActionAuthError) -> (String, String) {
    match error {
        MainTokenActionAuthError::InvalidSignature(message) => {
            (TRANSFER_ERROR_INVALID_SIGNATURE.to_string(), message)
        }
        MainTokenActionAuthError::AccountMismatch(message) => {
            (TRANSFER_ERROR_ACCOUNT_AUTH_MISMATCH.to_string(), message)
        }
        MainTokenActionAuthError::InvalidRequest(message)
        | MainTokenActionAuthError::UnsupportedAction(message) => {
            (TRANSFER_ERROR_INVALID_REQUEST.to_string(), message)
        }
    }
}

pub fn write_transfer_submit_error(
    stream: &mut TcpStream,
    status_code: u16,
    error_code: &str,
    error: &str,
) -> Result<(), String> {
    let payload = ChainTransferSubmitResponse::error(error_code, error);
    super::super::runtime_submission::write_submit_json_response(
        stream,
        status_code,
        &payload,
        "transfer submit error response",
        false,
    )
}

pub fn lock_transfer_tracker() -> std::sync::MutexGuard<'static, TransferTracker> {
    let tracker = TRANSFER_TRACKER.get_or_init(|| Mutex::new(TransferTracker::default()));
    tracker
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn with_transfer_tracker<T>(f: impl FnOnce(&mut TransferTracker) -> T) -> T {
    let mut tracker = lock_transfer_tracker();
    f(&mut tracker)
}

fn sync_tracker_and_receipt_store(
    runtime: &Arc<Mutex<NodeRuntime>>,
    execution_world_dir: &Path,
    now_ms: i64,
) -> Result<(), String> {
    let mut tracker = lock_transfer_tracker();
    super::tracker::sync_tracker_from_runtime_with_dir(
        runtime,
        &mut tracker,
        Some(execution_world_dir),
    )?;
    tracker.refresh_lifecycle_by_time(now_ms);
    drop(tracker);
    crate::tx_receipt_store::lock_receipt_store().refresh_lifecycle_by_time(now_ms);
    Ok(())
}

pub(super) fn parse_optional_positive_action_id(
    params: &BTreeMap<String, String>,
) -> Result<Option<u64>, &'static str> {
    let Some(raw) = params
        .get("action_id")
        .map(String::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
    else {
        return Ok(None);
    };
    raw.parse::<u64>()
        .ok()
        .filter(|&v| v > 0)
        .map(Some)
        .ok_or("query parameter action_id must be a positive integer")
}

pub(super) fn handle_transfer_receipt(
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
        .filter(|v| !v.is_empty());
    let now_ms = super::super::now_unix_ms();
    let action_id = match parse_optional_positive_action_id(&params) {
        Ok(id) => id,
        Err(msg) => {
            let resp = ChainTxReceiptResponse::error(
                now_ms,
                raw_tx_hash.map(ToOwned::to_owned),
                TRANSFER_ERROR_INVALID_REQUEST,
                msg,
            );
            super::write_transfer_json_response(stream, 400, &resp, head_only)?;
            return Ok(true);
        }
    };
    if raw_tx_hash.is_none() && action_id.is_none() {
        let resp = ChainTxReceiptResponse::error(
            now_ms,
            None,
            TRANSFER_ERROR_INVALID_REQUEST,
            "query parameter tx_hash or action_id is required",
        );
        super::write_transfer_json_response(stream, 400, &resp, head_only)?;
        return Ok(true);
    }

    sync_tracker_and_receipt_store(runtime, execution_world_dir, now_ms)?;
    let receipt_store = crate::tx_receipt_store::lock_receipt_store();
    match receipt_store.query_receipt(raw_tx_hash, action_id, now_ms) {
        Ok(resp) => super::write_transfer_json_response(stream, 200, &resp, head_only)?,
        Err(err) => {
            let resp = ChainTxReceiptResponse::error(
                now_ms,
                raw_tx_hash.map(ToOwned::to_owned),
                TRANSFER_ERROR_INVALID_REQUEST,
                err,
            );
            super::write_transfer_json_response(stream, 400, &resp, head_only)?;
        }
    }
    Ok(true)
}

pub(super) fn resolve_transfer_status_response(
    runtime: &Arc<Mutex<NodeRuntime>>,
    execution_world_dir: &Path,
    normalized_tx_hash: Option<String>,
    action_id: Option<u64>,
) -> Result<(u16, ChainTransferStatusResponse), String> {
    sync_tracker_and_receipt_store(runtime, execution_world_dir, super::super::now_unix_ms())?;
    let tracker = lock_transfer_tracker();
    let receipt_store = crate::tx_receipt_store::lock_receipt_store();

    if let (Some(h), Some(id)) = (normalized_tx_hash.as_deref(), action_id) {
        let by_hash = receipt_store.get_entry_by_tx_hash(h);
        let by_id = receipt_store.get_entry_by_action_id(id);
        let tracker_hash = tracker.tx_hash_by_action_id.get(&id);
        let tracker_rec = tracker.get_record(id);
        let mismatch = by_hash.is_some_and(|e| e.receipt.action_id != id)
            || by_id.is_some_and(|e| e.receipt.tx_hash != h)
            || tracker_hash.is_some_and(|th| th != h)
            || (by_hash.is_none()
                && tracker_rec
                    .as_ref()
                    .is_some_and(|r| r.tx_hash.as_deref() != Some(h)));
        if mismatch {
            return Ok((
                400,
                ChainTransferStatusResponse::error_with_tx_hash(
                    id,
                    Some(h.to_string()),
                    TRANSFER_ERROR_INVALID_REQUEST,
                    "query parameters tx_hash and action_id refer to different transactions",
                ),
            ));
        }
    }

    let persisted = match normalized_tx_hash.as_deref() {
        Some(h) => receipt_store.get_entry_by_tx_hash(h),
        None => action_id.and_then(|id| receipt_store.get_entry_by_action_id(id)),
    };
    let resolved_id = persisted
        .map(|e| e.receipt.action_id)
        .or(action_id)
        .unwrap_or(0);

    let tracker_match = tracker.get_record(resolved_id).filter(|rec| {
        normalized_tx_hash.as_deref().is_none_or(|h| {
            rec.tx_hash.as_deref() == Some(h)
                || persisted.is_some_and(|e| {
                    e.receipt.tx_hash == h
                        && rec.from_account_id == e.receipt.from_account_id
                        && Some(rec.nonce) == e.receipt.nonce
                })
        })
    });

    let record = tracker_match
        .map(|mut rec| {
            if let Some(e) = persisted {
                e.overlay_onto(&mut rec);
            }
            rec
        })
        .or_else(|| persisted.and_then(|e| e.to_transfer_record()));

    Ok((
        200,
        match record {
            Some(status) => ChainTransferStatusResponse::success(status.action_id, status),
            None => ChainTransferStatusResponse::error_with_tx_hash(
                resolved_id,
                normalized_tx_hash,
                TRANSFER_ERROR_NOT_FOUND,
                match action_id {
                    Some(id) => format!("transfer action_id not found: {id}"),
                    None => "transfer tx_hash not found".to_string(),
                },
            ),
        },
    ))
}
