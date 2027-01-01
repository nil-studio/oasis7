//! Persistent deterministic `tx_hash = blake3(canonical_signed_envelope_cbor)`
//! transaction receipt index (`#11204`).
//!
//! Stores `(tx_hash -> block_height, block_hash, tx_index, status, fee_charged, events)`
//! atomically under `<execution_world_dir>/tx-receipts-index.json` so receipts survive
//! node restarts and scale far beyond the hot 500-entry in-memory `TransferTracker`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use oasis7_client_api::{
    ChainTransferSubmitRequest, ChainTxReceipt, ChainTxReceiptResponse, MainTokenWireAmount,
    TransferLifecycleStatus, compute_consensus_envelope_tx_hash, normalize_tx_hash_hex,
};
use serde::{Deserialize, Serialize};

use crate::oasis7_node::NodeCommittedActionBatch;
use crate::oasis7_world_service::consensus_action_payload::{
    ConsensusActionAuthEnvelope, ConsensusActionPayloadBody,
    decode_consensus_action_payload_envelope,
};

use super::transfer_submit_api::{ChainTransferRecord, advance_transfer_lifecycle_status};

pub const TX_RECEIPT_INDEX_FILE: &str = "tx-receipts-index.json";
pub const TX_RECEIPT_INDEX_VERSION: u32 = 1;
/// Bounded high-watermark (200x higher than the legacy 500-item in-memory ring)
/// preventing unbounded disk growth under adversarial flood while preserving history.
pub const MAX_PERSISTED_TX_RECEIPTS: usize = 100_000;

static TX_RECEIPT_STORE: OnceLock<Mutex<TxReceiptStore>> = OnceLock::new();

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedTxReceiptEntry {
    pub receipt: ChainTxReceipt,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chain_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tx_version: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_until_unix_ms: Option<i64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "oasis7_client_api::chain_transfer_wire::main_token_wire_amount::option"
    )]
    pub max_fee: Option<MainTokenWireAmount>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "oasis7_client_api::chain_transfer_wire::main_token_wire_amount::option"
    )]
    pub priority_tip: Option<MainTokenWireAmount>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fee_asset_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application_payload_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_request_id: Option<String>,
}

impl PersistedTxReceiptEntry {
    pub fn to_transfer_record(&self) -> Option<ChainTransferRecord> {
        let to_account_id = self.receipt.to_account_id.clone()?;
        let amount = self.receipt.amount?;
        let nonce = self.receipt.nonce?;
        Some(ChainTransferRecord {
            tx_hash: Some(self.receipt.tx_hash.clone()),
            action_id: self.receipt.action_id,
            from_account_id: self.receipt.from_account_id.clone(),
            to_account_id,
            amount,
            nonce,
            asset_id: self.asset_id.clone(),
            memo: self.memo.clone(),
            chain_id: self.chain_id.clone(),
            network_id: self.network_id.clone(),
            tx_version: self.tx_version,
            tx_type: Some(self.receipt.tx_type.clone()),
            valid_until_unix_ms: self.valid_until_unix_ms,
            max_fee: self.max_fee,
            fee_asset_id: self.fee_asset_id.clone(),
            application_payload_hash: self.application_payload_hash.clone(),
            client_request_id: self.client_request_id.clone(),
            status: self.receipt.status,
            block_height: self.receipt.block_height,
            block_hash: self.receipt.block_hash.clone(),
            tx_index: self.receipt.tx_index,
            fee_charged: Some(self.receipt.fee_charged),
            submitted_at_unix_ms: self.receipt.submitted_at_unix_ms,
            updated_at_unix_ms: self.receipt.updated_at_unix_ms,
            error_code: self.receipt.error_code.clone(),
            error: self.receipt.error.clone(),
        })
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct TxReceiptStoreSnapshot {
    version: u32,
    #[serde(default)]
    entries: Vec<PersistedTxReceiptEntry>,
}

#[derive(Debug, Clone, Default)]
pub struct TxReceiptStore {
    pub persistence_path: Option<PathBuf>,
    pub world_dir: Option<PathBuf>,
    pub loaded: bool,
    pub by_tx_hash: BTreeMap<String, PersistedTxReceiptEntry>,
    pub tx_hash_by_action_id: BTreeMap<u64, String>,
}

pub(crate) fn is_ephemeral_placeholder_world_dir(dir: &Path) -> bool {
    dir.as_os_str().is_empty() || dir == Path::new(".")
}

#[path = "tx_receipt_builder.rs"]
mod builder;
use builder::{build_committed_receipt_entry, resolve_active_fee_policy};

impl TxReceiptStore {
    pub fn configure_persistence_path(&mut self, execution_world_dir: &Path) {
        if is_ephemeral_placeholder_world_dir(execution_world_dir) {
            return;
        }
        let path = execution_world_dir.join(TX_RECEIPT_INDEX_FILE);
        if self.persistence_path.as_ref() == Some(&path) {
            return;
        }
        self.persistence_path = Some(path);
        self.world_dir = Some(execution_world_dir.to_path_buf());
        self.loaded = false;
        self.by_tx_hash.clear();
        self.tx_hash_by_action_id.clear();
    }

    pub fn ensure_loaded(&mut self) {
        if self.loaded {
            return;
        }
        self.by_tx_hash.clear();
        self.tx_hash_by_action_id.clear();

        let Some(path) = self.persistence_path.as_ref() else {
            self.loaded = true;
            return;
        };
        if !path.exists() {
            self.loaded = true;
            return;
        }
        let Ok(bytes) = std::fs::read(path) else {
            self.loaded = true;
            return;
        };
        let Ok(snapshot) = serde_json::from_slice::<TxReceiptStoreSnapshot>(bytes.as_slice())
        else {
            self.loaded = true;
            return;
        };
        if snapshot.version != TX_RECEIPT_INDEX_VERSION {
            self.loaded = true;
            return;
        }

        for entry in snapshot.entries {
            let tx_hash = entry.receipt.tx_hash.clone();
            self.tx_hash_by_action_id
                .insert(entry.receipt.action_id, tx_hash.clone());
            self.by_tx_hash.insert(tx_hash, entry);
        }
        self.prune();
        self.loaded = true;
    }

    pub(crate) fn persist(&self) -> Result<(), String> {
        let Some(path) = self.persistence_path.as_ref() else {
            return Ok(());
        };
        let snapshot = TxReceiptStoreSnapshot {
            version: TX_RECEIPT_INDEX_VERSION,
            entries: self.by_tx_hash.values().cloned().collect(),
        };
        let body = serde_json::to_vec(&snapshot)
            .map_err(|err| format!("encode tx receipt index snapshot failed: {err}"))?;
        let Some(parent) = path.parent() else {
            return Err(format!(
                "tx receipt index path has no parent: {}",
                path.display()
            ));
        };
        std::fs::create_dir_all(parent).map_err(|err| {
            format!(
                "create tx receipt index parent directory failed (path={}): {err}",
                parent.display()
            )
        })?;

        static RECEIPT_TEMP_SEQ: std::sync::atomic::AtomicU64 =
            std::sync::atomic::AtomicU64::new(0);
        let parent_dir = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(TX_RECEIPT_INDEX_FILE);
        let seq = RECEIPT_TEMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp_path = parent_dir.join(format!(".{file_name}.{}.{seq}.tmp", std::process::id()));
        let mut tmp_file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(tmp_path.as_path())
            .map_err(|err| {
                format!(
                    "create tx receipt index temp file failed (path={}): {err}",
                    tmp_path.display()
                )
            })?;
        if let Err(err) = std::io::Write::write_all(&mut tmp_file, body.as_slice())
            .and_then(|()| tmp_file.sync_all())
        {
            drop(tmp_file);
            let _ = std::fs::remove_file(tmp_path.as_path());
            return Err(format!(
                "write tx receipt index temp file failed (path={}): {err}",
                tmp_path.display()
            ));
        }
        drop(tmp_file);
        if let Err(err) = std::fs::rename(tmp_path.as_path(), path.as_path()) {
            let _ = std::fs::remove_file(tmp_path.as_path());
            return Err(format!(
                "rename tx receipt index file failed (path={}): {err}",
                path.display()
            ));
        }
        #[cfg(unix)]
        {
            std::fs::File::open(parent_dir)
                .and_then(|dir| dir.sync_all())
                .map_err(|err| {
                    format!(
                        "sync tx receipt index parent directory failed (path={}): {err}",
                        parent_dir.display()
                    )
                })?;
        }
        Ok(())
    }

    pub fn record_transfer_accepted(
        &mut self,
        tx_hash: String,
        action_id: u64,
        request: &ChainTransferSubmitRequest,
        now_ms: i64,
    ) {
        self.ensure_loaded();
        if self
            .by_tx_hash
            .get(tx_hash.as_str())
            .is_some_and(|existing| existing.receipt.status == TransferLifecycleStatus::Confirmed)
        {
            return;
        }
        let tx_type = request
            .tx_type
            .clone()
            .unwrap_or_else(|| "asset_transfer".to_string());
        let entry = PersistedTxReceiptEntry {
            receipt: ChainTxReceipt {
                tx_hash: tx_hash.clone(),
                action_id,
                tx_type,
                from_account_id: request.from_account_id.clone(),
                to_account_id: Some(request.to_account_id.clone()),
                amount: Some(request.amount),
                nonce: Some(request.nonce),
                status: TransferLifecycleStatus::Accepted,
                block_height: None,
                block_hash: None,
                tx_index: None,
                fee_charged: 0,
                events: Vec::new(),
                submitted_at_unix_ms: now_ms,
                updated_at_unix_ms: now_ms,
                error_code: None,
                error: None,
            },
            asset_id: request.asset_id.clone(),
            memo: request.memo.clone(),
            chain_id: request.chain_id.clone(),
            network_id: request.network_id.clone(),
            tx_version: request.tx_version,
            valid_until_unix_ms: request.valid_until_unix_ms,
            max_fee: request.max_fee,
            priority_tip: request.priority_tip,
            fee_asset_id: request.fee_asset_id.clone(),
            application_payload_hash: request.application_payload_hash.clone(),
            client_request_id: request.client_request_id.clone(),
        };
        self.tx_hash_by_action_id.insert(action_id, tx_hash.clone());
        self.by_tx_hash.insert(tx_hash, entry);
        self.prune();
        let _ = self.persist();
    }

    pub fn ingest_batches(
        &mut self,
        batches: &[NodeCommittedActionBatch],
        explicit_world_dir: Option<&Path>,
    ) {
        if let Some(dir) = explicit_world_dir {
            self.configure_persistence_path(dir);
        }
        self.ensure_loaded();
        if batches.is_empty() {
            return;
        }
        let world_dir = explicit_world_dir.or(self.world_dir.as_deref());
        let fee_policy = resolve_active_fee_policy(world_dir);
        let mut dirty = false;

        for batch in batches {
            for (idx, committed) in batch.actions.iter().enumerate() {
                let Ok(envelope) =
                    decode_consensus_action_payload_envelope(committed.payload_cbor.as_slice())
                else {
                    continue;
                };
                let ConsensusActionPayloadBody::RuntimeAction { action } = envelope.body else {
                    continue;
                };
                let tx_hash = compute_consensus_envelope_tx_hash(committed.payload_cbor.as_slice());
                let tx_index = u32::try_from(idx).unwrap_or(u32::MAX);
                let auth_account = match envelope.auth.as_ref() {
                    Some(ConsensusActionAuthEnvelope::MainTokenAction(proof)) => {
                        Some(proof.account_id.as_str())
                    }
                    _ => None,
                };

                let Some(mut built) = build_committed_receipt_entry(
                    tx_hash.clone(),
                    committed.action_id,
                    &action,
                    auth_account,
                    batch.height,
                    batch.block_hash.as_str(),
                    tx_index,
                    batch.committed_at_unix_ms,
                    fee_policy,
                ) else {
                    continue;
                };

                if let Some(previous) = self.by_tx_hash.get(tx_hash.as_str())
                    && previous.receipt.submitted_at_unix_ms > 0
                {
                    built.receipt.submitted_at_unix_ms = previous.receipt.submitted_at_unix_ms;
                }
                self.tx_hash_by_action_id
                    .insert(committed.action_id, tx_hash.clone());
                self.by_tx_hash.insert(tx_hash, built);
                dirty = true;
            }
        }

        if dirty {
            self.prune();
            let _ = self.persist();
        }
    }

    pub fn refresh_lifecycle_by_time(&mut self, now_ms: i64) {
        self.ensure_loaded();
        for entry in self.by_tx_hash.values_mut() {
            advance_transfer_lifecycle_status(
                &mut entry.receipt.status,
                entry.receipt.submitted_at_unix_ms,
                &mut entry.receipt.updated_at_unix_ms,
                now_ms,
            );
        }
    }

    pub fn get_entry_by_tx_hash(&self, tx_hash: &str) -> Option<&PersistedTxReceiptEntry> {
        let normalized = normalize_tx_hash_hex(tx_hash).ok()?;
        self.by_tx_hash.get(normalized.as_str())
    }

    pub fn get_entry_by_action_id(&self, action_id: u64) -> Option<&PersistedTxReceiptEntry> {
        let tx_hash = self.tx_hash_by_action_id.get(&action_id)?;
        self.by_tx_hash.get(tx_hash.as_str())
    }

    pub fn query_receipt(
        &self,
        tx_hash: Option<&str>,
        action_id: Option<u64>,
        now_ms: i64,
    ) -> Result<ChainTxReceiptResponse, String> {
        let normalized_hash = match tx_hash {
            Some(raw) => Some(normalize_tx_hash_hex(raw)?),
            None => action_id.and_then(|id| self.tx_hash_by_action_id.get(&id).cloned()),
        };
        let entry = normalized_hash
            .as_deref()
            .and_then(|h| self.by_tx_hash.get(h));
        Ok(match entry {
            Some(found) => ChainTxReceiptResponse::success(now_ms, found.receipt.clone()),
            None => ChainTxReceiptResponse::error(
                now_ms,
                normalized_hash,
                "not_found",
                "transaction receipt not found",
            ),
        })
    }

    pub fn prune(&mut self) {
        if self.by_tx_hash.len() <= MAX_PERSISTED_TX_RECEIPTS {
            return;
        }
        let overflow = self.by_tx_hash.len() - MAX_PERSISTED_TX_RECEIPTS;
        let mut order = self
            .by_tx_hash
            .values()
            .map(|entry| {
                (
                    entry.receipt.submitted_at_unix_ms,
                    entry.receipt.action_id,
                    entry.receipt.tx_hash.clone(),
                )
            })
            .collect::<Vec<_>>();
        order.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        for (_, action_id, tx_hash) in order.into_iter().take(overflow) {
            self.by_tx_hash.remove(tx_hash.as_str());
            self.tx_hash_by_action_id.remove(&action_id);
        }
    }
}

pub fn lock_receipt_store() -> std::sync::MutexGuard<'static, TxReceiptStore> {
    TX_RECEIPT_STORE
        .get_or_init(|| Mutex::new(TxReceiptStore::default()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn configure_persistence_root(execution_world_dir: &Path) {
    let mut store = lock_receipt_store();
    store.configure_persistence_path(execution_world_dir);
    store.ensure_loaded();
}

pub fn record_transfer_accepted(
    tx_hash: String,
    action_id: u64,
    request: &ChainTransferSubmitRequest,
    now_ms: i64,
) {
    let mut store = lock_receipt_store();
    store.record_transfer_accepted(tx_hash, action_id, request, now_ms);
}

pub fn ingest_committed_batches(
    batches: &[NodeCommittedActionBatch],
    execution_world_dir: Option<&Path>,
) {
    let mut store = lock_receipt_store();
    store.ingest_batches(batches, execution_world_dir);
}

#[doc(hidden)]
pub fn reset_store_for_tests() {
    let mut store = lock_receipt_store();
    store.persistence_path = None;
    store.world_dir = None;
    store.loaded = false;
    store.by_tx_hash.clear();
    store.tx_hash_by_action_id.clear();
}

#[doc(hidden)]
pub fn simulate_cold_restart_for_tests(execution_world_dir: &Path) {
    let mut store = lock_receipt_store();
    store.persistence_path = None;
    store.world_dir = None;
    store.loaded = false;
    store.by_tx_hash.clear();
    store.tx_hash_by_action_id.clear();
    store.configure_persistence_path(execution_world_dir);
    store.ensure_loaded();
}

#[cfg(test)]
#[path = "tx_receipt_store_tests.rs"]
mod tests;
