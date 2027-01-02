//! Persistent deterministic `tx_hash = blake3(canonical_signed_envelope_cbor)`
//! transaction receipt index under `<execution_world_dir>/tx-receipts-index.json` (`#11204`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use oasis7_client_api::{
    ChainTransferSubmitRequest, ChainTxReceipt, ChainTxReceiptResponse, MainTokenWireAmount,
    TransferLifecycleStatus, normalize_tx_hash_hex,
};
use serde::{Deserialize, Serialize};

use crate::oasis7_node::NodeCommittedActionBatch;

use super::transfer_submit_api::{ChainTransferRecord, advance_transfer_lifecycle_status};

pub const TX_RECEIPT_INDEX_FILE: &str = "tx-receipts-index.json";
pub const TX_RECEIPT_INDEX_VERSION: u32 = 1;
/// Bounded high-watermark (200x higher than the legacy 500-item in-memory ring)
/// preventing unbounded disk growth under adversarial flood while preserving history.
pub const MAX_PERSISTED_TX_RECEIPTS: usize = 100_000;

static TX_RECEIPT_STORE: OnceLock<Mutex<TxReceiptStore>> = OnceLock::new();

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PersistedTransferMeta {
    pub asset_id: Option<String>,
    pub memo: Option<String>,
    pub chain_id: Option<String>,
    pub network_id: Option<String>,
    pub tx_version: Option<u8>,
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
    pub fee_asset_id: Option<String>,
    pub application_payload_hash: Option<String>,
    pub client_request_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedTxReceiptEntry {
    pub receipt: ChainTxReceipt,
    #[serde(flatten, default)]
    pub meta: PersistedTransferMeta,
}

impl PersistedTxReceiptEntry {
    pub fn overlay_onto(&self, rec: &mut ChainTransferRecord) {
        rec.tx_hash = Some(self.receipt.tx_hash.clone());
        if self.receipt.block_height.is_some() {
            rec.block_height = self.receipt.block_height;
            rec.block_hash.clone_from(&self.receipt.block_hash);
            rec.tx_index = self.receipt.tx_index;
            rec.fee_charged = Some(self.receipt.fee_charged);
            rec.status = self.receipt.status;
            rec.error_code.clone_from(&self.receipt.error_code);
            rec.error.clone_from(&self.receipt.error);
        }
    }

    pub fn to_transfer_record(&self) -> Option<ChainTransferRecord> {
        let (r, m) = (&self.receipt, &self.meta);
        Some(ChainTransferRecord {
            tx_hash: Some(r.tx_hash.clone()),
            action_id: r.action_id,
            from_account_id: r.from_account_id.clone(),
            to_account_id: r.to_account_id.clone()?,
            amount: r.amount?,
            nonce: r.nonce?,
            asset_id: m.asset_id.clone(),
            memo: m.memo.clone(),
            chain_id: m.chain_id.clone(),
            network_id: m.network_id.clone(),
            tx_version: m.tx_version,
            tx_type: Some(r.tx_type.clone()),
            valid_until_unix_ms: m.valid_until_unix_ms,
            max_fee: m.max_fee,
            fee_asset_id: m.fee_asset_id.clone(),
            application_payload_hash: m.application_payload_hash.clone(),
            client_request_id: m.client_request_id.clone(),
            status: r.status,
            block_height: r.block_height,
            block_hash: r.block_hash.clone(),
            tx_index: r.tx_index,
            fee_charged: r.block_height.map(|_| r.fee_charged),
            submitted_at_unix_ms: r.submitted_at_unix_ms,
            updated_at_unix_ms: r.updated_at_unix_ms,
            error_code: r.error_code.clone(),
            error: r.error.clone(),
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
    pub dirty_unpersisted: bool,
    pub persist_blocked_reason: Option<String>,
    pub by_tx_hash: BTreeMap<String, PersistedTxReceiptEntry>,
    pub tx_hash_by_action_id: BTreeMap<u64, String>,
}

pub(crate) fn is_ephemeral_placeholder_world_dir(dir: &Path) -> bool {
    dir.as_os_str().is_empty() || dir == Path::new(".")
}

#[path = "tx_receipt_builder.rs"]
mod builder;
use builder::{
    derive_committed_receipts_for_batch, reconcile_uncommitted_entries_from_view,
    resolve_execution_world_view,
};

impl TxReceiptStore {
    fn clear_cache(&mut self) {
        self.loaded = false;
        self.dirty_unpersisted = false;
        self.persist_blocked_reason = None;
        self.by_tx_hash.clear();
        self.tx_hash_by_action_id.clear();
    }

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
        self.clear_cache();
    }

    pub(crate) fn flush_if_dirty(&mut self) -> Result<(), String> {
        if !self.dirty_unpersisted {
            return Ok(());
        }
        self.persist()?;
        self.dirty_unpersisted = false;
        Ok(())
    }

    pub(crate) fn reconcile_with_world_dir(&mut self, explicit_world_dir: Option<&Path>) -> bool {
        if !self
            .by_tx_hash
            .values()
            .any(|e| e.receipt.block_height.is_none())
        {
            return false;
        }
        let Some(view) =
            resolve_execution_world_view(explicit_world_dir.or(self.world_dir.as_deref()))
        else {
            return false;
        };
        let changed = reconcile_uncommitted_entries_from_view(&mut self.by_tx_hash, &view);
        if changed {
            self.dirty_unpersisted = true;
        }
        changed
    }

    pub fn ensure_loaded(&mut self) {
        if self.loaded {
            return;
        }
        let had_dirty_memory = self.dirty_unpersisted || !self.by_tx_hash.is_empty();
        self.persist_blocked_reason = None;
        let Some(path) = self.persistence_path.as_ref() else {
            self.loaded = true;
            return;
        };
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.loaded = true;
                if had_dirty_memory {
                    self.dirty_unpersisted = true;
                }
                return;
            }
            Err(e) => {
                self.persist_blocked_reason = Some(format!("read {} failed: {e}", path.display()));
                return;
            }
        };
        self.loaded = true;
        match serde_json::from_slice::<TxReceiptStoreSnapshot>(&bytes) {
            Ok(s) if s.version == TX_RECEIPT_INDEX_VERSION => {
                for entry in s.entries {
                    let h = entry.receipt.tx_hash.clone();
                    let should_take_disk = match self.by_tx_hash.get(&h) {
                        None => true,
                        Some(mem) => {
                            entry.receipt.block_height.is_some()
                                && mem.receipt.block_height.is_none()
                        }
                    };
                    if should_take_disk {
                        self.tx_hash_by_action_id
                            .insert(entry.receipt.action_id, h.clone());
                        self.by_tx_hash.insert(h, entry);
                    }
                }
                if had_dirty_memory {
                    self.dirty_unpersisted = true;
                }
                self.prune();
                let _ = self.reconcile_with_world_dir(None);
                if self.dirty_unpersisted {
                    let _ = self.flush_if_dirty();
                }
            }
            Ok(s) => {
                self.persist_blocked_reason = Some(format!(
                    "unsupported tx receipt index version {} at {}",
                    s.version,
                    path.display()
                ));
            }
            Err(e) => {
                self.persist_blocked_reason =
                    Some(format!("decode {} failed: {e}", path.display()));
            }
        }
    }

    pub(crate) fn persist(&self) -> Result<(), String> {
        if let Some(reason) = self.persist_blocked_reason.as_ref() {
            return Err(format!("refusing to overwrite tx receipt index: {reason}"));
        }
        let Some(path) = self.persistence_path.as_ref() else {
            return Ok(());
        };
        let snapshot = TxReceiptStoreSnapshot {
            version: TX_RECEIPT_INDEX_VERSION,
            entries: self.by_tx_hash.values().cloned().collect(),
        };
        let body = serde_json::to_vec(&snapshot)
            .map_err(|err| format!("encode tx receipt index snapshot failed: {err}"))?;
        crate::write_bytes_atomic(path.as_path(), body.as_slice())
    }

    pub fn record_transfer_accepted(
        &mut self,
        tx_hash: String,
        action_id: u64,
        req: &ChainTransferSubmitRequest,
        now_ms: i64,
    ) {
        self.ensure_loaded();
        if self
            .by_tx_hash
            .get(tx_hash.as_str())
            .is_some_and(|e| e.receipt.block_height.is_some())
        {
            return;
        }
        let tx_type = req
            .tx_type
            .as_deref()
            .unwrap_or("asset_transfer")
            .to_string();
        let entry = PersistedTxReceiptEntry {
            receipt: ChainTxReceipt {
                tx_hash: tx_hash.clone(),
                action_id,
                tx_type,
                from_account_id: req.from_account_id.clone(),
                to_account_id: Some(req.to_account_id.clone()),
                amount: Some(req.amount),
                nonce: Some(req.nonce),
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
            meta: PersistedTransferMeta {
                asset_id: req.asset_id.clone(),
                memo: req.memo.clone(),
                chain_id: req.chain_id.clone(),
                network_id: req.network_id.clone(),
                tx_version: req.tx_version,
                valid_until_unix_ms: req.valid_until_unix_ms,
                max_fee: req.max_fee,
                priority_tip: req.priority_tip,
                fee_asset_id: req.fee_asset_id.clone(),
                application_payload_hash: req.application_payload_hash.clone(),
                client_request_id: req.client_request_id.clone(),
            },
        };
        self.tx_hash_by_action_id.insert(action_id, tx_hash.clone());
        self.by_tx_hash.insert(tx_hash, entry);
        self.dirty_unpersisted = true;
        self.prune();
        let _ = self.flush_if_dirty();
    }

    pub fn ingest_batches(
        &mut self,
        batches: &[NodeCommittedActionBatch],
        explicit_world_dir: Option<&Path>,
    ) -> Result<(), String> {
        if let Some(dir) = explicit_world_dir {
            self.configure_persistence_path(dir);
        }
        self.ensure_loaded();
        let _ = self.reconcile_with_world_dir(explicit_world_dir);
        if !batches.is_empty()
            && let Some(view) =
                resolve_execution_world_view(explicit_world_dir.or(self.world_dir.as_deref()))
        {
            for batch in batches {
                for (action_id, tx_hash, mut built) in
                    derive_committed_receipts_for_batch(batch, &view)
                {
                    if let Some(prev) = self.by_tx_hash.get(tx_hash.as_str()) {
                        if prev.receipt.submitted_at_unix_ms > 0 {
                            built.receipt.submitted_at_unix_ms = prev.receipt.submitted_at_unix_ms;
                        }
                        if prev == &built {
                            continue;
                        }
                    }
                    self.tx_hash_by_action_id.insert(action_id, tx_hash.clone());
                    self.by_tx_hash.insert(tx_hash, built);
                    self.dirty_unpersisted = true;
                }
            }
        }
        if self.dirty_unpersisted {
            self.prune();
            self.flush_if_dirty()?;
        }
        Ok(())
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
        let explicit_hash = match tx_hash {
            Some(raw) => Some(normalize_tx_hash_hex(raw)?),
            None => None,
        };
        if let (Some(h), Some(id)) = (explicit_hash.as_deref(), action_id) {
            let mismatch_by_hash = self
                .by_tx_hash
                .get(h)
                .is_some_and(|e| e.receipt.action_id != id);
            let mismatch_by_id = self
                .tx_hash_by_action_id
                .get(&id)
                .is_some_and(|mapped| mapped != h);
            if mismatch_by_hash || mismatch_by_id {
                return Err(
                    "query parameters tx_hash and action_id refer to different transactions"
                        .to_string(),
                );
            }
        }
        let normalized_hash = explicit_hash
            .or_else(|| action_id.and_then(|id| self.tx_hash_by_action_id.get(&id).cloned()));
        let found = normalized_hash
            .as_deref()
            .and_then(|h| self.by_tx_hash.get(h));
        Ok(match found {
            Some(e) => ChainTxReceiptResponse::success(now_ms, e.receipt.clone()),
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
        let mut order: Vec<_> = self
            .by_tx_hash
            .values()
            .map(|e| {
                (
                    e.receipt.submitted_at_unix_ms,
                    e.receipt.action_id,
                    e.receipt.tx_hash.clone(),
                )
            })
            .collect();
        order.sort_by_key(|(ts, aid, _)| (*ts, *aid));
        for (_, aid, h) in order.into_iter().take(overflow) {
            self.by_tx_hash.remove(&h);
            self.tx_hash_by_action_id.remove(&aid);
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
    if store.reconcile_with_world_dir(Some(execution_world_dir)) || store.dirty_unpersisted {
        store.prune();
        let _ = store.flush_if_dirty();
    }
}

pub fn reconcile_persisted_execution_world(execution_world_dir: &Path) {
    if is_ephemeral_placeholder_world_dir(execution_world_dir) {
        return;
    }
    let mut store = lock_receipt_store();
    let index_exists = execution_world_dir.join(TX_RECEIPT_INDEX_FILE).is_file();
    if store.world_dir.as_deref() != Some(execution_world_dir) && !index_exists {
        return;
    }
    store.configure_persistence_path(execution_world_dir);
    store.ensure_loaded();
    if store.reconcile_with_world_dir(Some(execution_world_dir)) || store.dirty_unpersisted {
        store.prune();
        let _ = store.flush_if_dirty();
    }
}

pub fn record_transfer_accepted(
    tx_hash: String,
    action_id: u64,
    request: &ChainTransferSubmitRequest,
    now_ms: i64,
) {
    lock_receipt_store().record_transfer_accepted(tx_hash, action_id, request, now_ms);
}

pub fn ingest_committed_batches(
    batches: &[NodeCommittedActionBatch],
    execution_world_dir: Option<&Path>,
) -> Result<(), String> {
    lock_receipt_store().ingest_batches(batches, execution_world_dir)
}

#[doc(hidden)]
pub fn reset_store_for_tests() {
    let mut store = lock_receipt_store();
    store.persistence_path = None;
    store.world_dir = None;
    store.clear_cache();
}

#[doc(hidden)]
pub fn simulate_cold_restart_for_tests(execution_world_dir: &Path) {
    reset_store_for_tests();
    configure_persistence_root(execution_world_dir);
}

#[cfg(test)]
#[path = "tx_receipt_store_tests.rs"]
mod tests;
