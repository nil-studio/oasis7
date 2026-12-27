use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use crate::oasis7_node::NodeCommittedActionBatch;
use crate::oasis7_runtime::Action;
use crate::oasis7_world_service::consensus_action_payload::{
    ConsensusActionPayloadBody, decode_consensus_action_payload,
};
use serde::{Deserialize, Serialize};

use super::super::transfer_submit_api::{
    ChainTransferSubmitRequest, TransferLifecycleStatus, advance_transfer_lifecycle_status,
};
use super::explorer_p0_api_support::build_tx_hash;
use super::{
    EXPLORER_ERROR_NOT_FOUND, EXPLORER_INDEX_FILE, EXPLORER_INDEX_VERSION,
    EXPLORER_MAX_SEARCH_RESULTS, EXPLORER_MAX_TRACKED_BLOCKS, EXPLORER_MAX_TRACKED_TXS,
    ExplorerBlockItem, ExplorerBlockResponse, ExplorerBlocksResponse, ExplorerSearchHit,
    ExplorerSearchResponse, ExplorerTxItem, ExplorerTxResponse, ExplorerTxsResponse,
};

pub static EXPLORER_STORE: OnceLock<Mutex<ExplorerStore>> = OnceLock::new();

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ExplorerStoreSnapshot {
    version: u32,
    #[serde(default)]
    blocks: Vec<ExplorerBlockItem>,
    #[serde(default)]
    txs: Vec<ExplorerTxItem>,
}

#[derive(Debug, Clone, Default)]
pub struct ExplorerStore {
    pub persistence_path: Option<PathBuf>,
    pub loaded: bool,
    pub blocks_by_height: BTreeMap<u64, ExplorerBlockItem>,
    pub txs_by_hash: BTreeMap<String, ExplorerTxItem>,
    pub tx_hash_by_action_id: BTreeMap<u64, String>,
}

impl ExplorerStore {
    pub fn configure_persistence_path(&mut self, execution_world_dir: &Path) {
        let path = execution_world_dir.join(EXPLORER_INDEX_FILE);
        if let Some(existing) = self.persistence_path.as_ref() {
            if existing == &path {
                return;
            }
            return;
        }
        self.persistence_path = Some(path.clone());
        self.loaded = false;
        self.blocks_by_height.clear();
        self.txs_by_hash.clear();
        self.tx_hash_by_action_id.clear();
    }

    pub fn ensure_loaded(&mut self) {
        if self.loaded {
            return;
        }

        self.blocks_by_height.clear();
        self.txs_by_hash.clear();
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
        let Ok(snapshot) = serde_json::from_slice::<ExplorerStoreSnapshot>(bytes.as_slice()) else {
            self.loaded = true;
            return;
        };
        if snapshot.version != EXPLORER_INDEX_VERSION {
            self.loaded = true;
            return;
        }

        for block in snapshot.blocks {
            self.blocks_by_height.insert(block.height, block);
        }
        for tx in snapshot.txs {
            self.tx_hash_by_action_id
                .insert(tx.action_id, tx.tx_hash.clone());
            self.txs_by_hash.insert(tx.tx_hash.clone(), tx);
        }
        self.prune();
        self.loaded = true;
    }

    fn persist(&self) -> Result<(), String> {
        let Some(path) = self.persistence_path.as_ref() else {
            return Ok(());
        };
        let snapshot = ExplorerStoreSnapshot {
            version: EXPLORER_INDEX_VERSION,
            blocks: self
                .blocks_by_height
                .values()
                .cloned()
                .collect::<Vec<ExplorerBlockItem>>(),
            txs: self
                .txs_by_hash
                .values()
                .cloned()
                .collect::<Vec<ExplorerTxItem>>(),
        };
        let body = serde_json::to_vec(&snapshot)
            .map_err(|err| format!("encode explorer index snapshot failed: {err}"))?;
        let Some(parent) = path.parent() else {
            return Err(format!(
                "explorer index path has no parent: {}",
                path.display()
            ));
        };
        std::fs::create_dir_all(parent).map_err(|err| {
            format!(
                "create explorer index parent directory failed (path={}): {err}",
                parent.display()
            )
        })?;

        static EXPLORER_TEMP_SEQ: std::sync::atomic::AtomicU64 =
            std::sync::atomic::AtomicU64::new(0);
        let parent_dir = if parent.as_os_str().is_empty() {
            std::path::Path::new(".")
        } else {
            parent
        };
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("explorer-index.json");
        let seq = EXPLORER_TEMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp_path = parent_dir.join(format!(".{file_name}.{}.{seq}.tmp", std::process::id()));
        let mut tmp_file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(tmp_path.as_path())
            .map_err(|err| {
                format!(
                    "create explorer index temp file failed (path={}): {err}",
                    tmp_path.display()
                )
            })?;
        if let Err(err) = std::io::Write::write_all(&mut tmp_file, body.as_slice())
            .and_then(|()| tmp_file.sync_all())
        {
            drop(tmp_file);
            let _ = std::fs::remove_file(tmp_path.as_path());
            return Err(format!(
                "write explorer index temp file failed (path={}): {err}",
                tmp_path.display()
            ));
        }
        drop(tmp_file);
        if let Err(err) = std::fs::rename(tmp_path.as_path(), path.as_path()) {
            let _ = std::fs::remove_file(tmp_path.as_path());
            return Err(format!(
                "rename explorer index file failed (path={}): {err}",
                path.display()
            ));
        }
        #[cfg(unix)]
        {
            std::fs::File::open(parent_dir)
                .and_then(|dir| dir.sync_all())
                .map_err(|err| {
                    format!(
                        "sync explorer index parent directory failed (path={}): {err}",
                        parent_dir.display()
                    )
                })?;
        }
        Ok(())
    }

    pub fn record_transfer_accepted(
        &mut self,
        action_id: u64,
        request: &ChainTransferSubmitRequest,
        now_ms: i64,
    ) {
        self.ensure_loaded();
        let tx_hash = self
            .tx_hash_by_action_id
            .get(&action_id)
            .cloned()
            .unwrap_or_else(|| {
                build_tx_hash(
                    action_id,
                    request.from_account_id.as_str(),
                    request.to_account_id.as_str(),
                    request.amount,
                    request.nonce,
                )
            });
        self.tx_hash_by_action_id.insert(action_id, tx_hash.clone());
        let mut item = self
            .txs_by_hash
            .remove(tx_hash.as_str())
            .unwrap_or_else(|| ExplorerTxItem {
                tx_hash: tx_hash.clone(),
                action_id,
                from_account_id: request.from_account_id.clone(),
                to_account_id: request.to_account_id.clone(),
                amount: request.amount,
                nonce: request.nonce,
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
                status: TransferLifecycleStatus::Accepted,
                submitted_at_unix_ms: now_ms,
                updated_at_unix_ms: now_ms,
                block_height: None,
                block_hash: None,
                error_code: None,
                error: None,
            });
        item.status = TransferLifecycleStatus::Accepted;
        item.asset_id = request.asset_id.clone();
        item.memo = request.memo.clone();
        item.chain_id = request.chain_id.clone();
        item.network_id = request.network_id.clone();
        item.tx_version = request.tx_version;
        item.tx_type = request.tx_type.clone();
        item.valid_until_unix_ms = request.valid_until_unix_ms;
        item.max_fee = request.max_fee;
        item.fee_asset_id = request.fee_asset_id.clone();
        item.application_payload_hash = request.application_payload_hash.clone();
        item.client_request_id = request.client_request_id.clone();
        item.updated_at_unix_ms = now_ms;
        if item.submitted_at_unix_ms <= 0 {
            item.submitted_at_unix_ms = now_ms;
        }
        self.txs_by_hash.insert(tx_hash, item);
        self.prune();
        let _ = self.persist();
    }

    pub fn ingest_batches(&mut self, batches: &[NodeCommittedActionBatch]) {
        self.ensure_loaded();
        if batches.is_empty() {
            return;
        }

        for batch in batches {
            let mut block_item = self
                .blocks_by_height
                .get(&batch.height)
                .cloned()
                .unwrap_or_else(|| ExplorerBlockItem {
                    height: batch.height,
                    slot: batch.slot,
                    epoch: batch.epoch,
                    block_hash: batch.block_hash.clone(),
                    action_root: batch.action_root.clone(),
                    action_count: batch.actions.len(),
                    committed_at_unix_ms: batch.committed_at_unix_ms,
                    tx_hashes: Vec::new(),
                });
            block_item.slot = batch.slot;
            block_item.epoch = batch.epoch;
            block_item.block_hash = batch.block_hash.clone();
            block_item.action_root = batch.action_root.clone();
            block_item.action_count = batch.actions.len();
            block_item.committed_at_unix_ms = batch.committed_at_unix_ms;

            let mut known_hashes = block_item
                .tx_hashes
                .iter()
                .cloned()
                .collect::<BTreeSet<String>>();
            for action in &batch.actions {
                let decoded = match decode_consensus_action_payload(action.payload_cbor.as_slice())
                {
                    Ok(decoded) => decoded,
                    Err(_) => continue,
                };
                let ConsensusActionPayloadBody::RuntimeAction {
                    action: runtime_action,
                } = decoded
                else {
                    continue;
                };
                let Action::TransferMainToken {
                    from_account_id,
                    to_account_id,
                    amount,
                    nonce,
                    asset_id,
                    memo,
                    chain_id,
                    network_id,
                    tx_version,
                    tx_type,
                    valid_until_unix_ms,
                    max_fee,
                    fee_asset_id,
                    application_payload_hash,
                    client_request_id,
                    ..
                } = runtime_action
                else {
                    continue;
                };

                let tx_hash = self
                    .tx_hash_by_action_id
                    .get(&action.action_id)
                    .cloned()
                    .unwrap_or_else(|| {
                        build_tx_hash(
                            action.action_id,
                            from_account_id.as_str(),
                            to_account_id.as_str(),
                            amount,
                            nonce,
                        )
                    });
                self.tx_hash_by_action_id
                    .insert(action.action_id, tx_hash.clone());
                if known_hashes.insert(tx_hash.clone()) {
                    block_item.tx_hashes.push(tx_hash.clone());
                }

                let mut tx_item = self
                    .txs_by_hash
                    .remove(tx_hash.as_str())
                    .unwrap_or_else(|| ExplorerTxItem {
                        tx_hash: tx_hash.clone(),
                        action_id: action.action_id,
                        from_account_id: from_account_id.clone(),
                        to_account_id: to_account_id.clone(),
                        amount,
                        nonce,
                        asset_id: asset_id.clone(),
                        memo: memo.clone(),
                        chain_id: chain_id.clone(),
                        network_id: network_id.clone(),
                        tx_version,
                        tx_type: tx_type.clone(),
                        valid_until_unix_ms,
                        max_fee,
                        fee_asset_id: fee_asset_id.clone(),
                        application_payload_hash: application_payload_hash.clone(),
                        client_request_id: client_request_id.clone(),
                        status: TransferLifecycleStatus::Confirmed,
                        submitted_at_unix_ms: batch.committed_at_unix_ms,
                        updated_at_unix_ms: batch.committed_at_unix_ms,
                        block_height: Some(batch.height),
                        block_hash: Some(batch.block_hash.clone()),
                        error_code: None,
                        error: None,
                    });
                tx_item.from_account_id = from_account_id;
                tx_item.to_account_id = to_account_id;
                tx_item.amount = amount;
                tx_item.nonce = nonce;
                tx_item.asset_id = asset_id;
                tx_item.memo = memo;
                tx_item.chain_id = chain_id;
                tx_item.network_id = network_id;
                tx_item.tx_version = tx_version;
                tx_item.tx_type = tx_type;
                tx_item.valid_until_unix_ms = valid_until_unix_ms;
                tx_item.max_fee = max_fee;
                tx_item.fee_asset_id = fee_asset_id;
                tx_item.application_payload_hash = application_payload_hash;
                tx_item.client_request_id = client_request_id;
                tx_item.status = TransferLifecycleStatus::Confirmed;
                tx_item.updated_at_unix_ms = batch.committed_at_unix_ms;
                if tx_item.submitted_at_unix_ms <= 0 {
                    tx_item.submitted_at_unix_ms = batch.committed_at_unix_ms;
                }
                tx_item.block_height = Some(batch.height);
                tx_item.block_hash = Some(batch.block_hash.clone());
                tx_item.error_code = None;
                tx_item.error = None;
                self.txs_by_hash.insert(tx_hash, tx_item);
            }

            self.blocks_by_height.insert(batch.height, block_item);
        }

        self.prune();
        let _ = self.persist();
    }

    pub fn refresh_lifecycle_by_time(&mut self, now_ms: i64) {
        self.ensure_loaded();
        for tx in self.txs_by_hash.values_mut() {
            advance_transfer_lifecycle_status(
                &mut tx.status,
                tx.submitted_at_unix_ms,
                &mut tx.updated_at_unix_ms,
                now_ms,
            );
        }
    }

    fn prune(&mut self) {
        if self.blocks_by_height.len() > EXPLORER_MAX_TRACKED_BLOCKS {
            let overflow = self.blocks_by_height.len() - EXPLORER_MAX_TRACKED_BLOCKS;
            let remove_heights = self
                .blocks_by_height
                .keys()
                .copied()
                .take(overflow)
                .collect::<Vec<u64>>();
            for height in remove_heights {
                self.blocks_by_height.remove(&height);
            }
        }

        if self.txs_by_hash.len() > EXPLORER_MAX_TRACKED_TXS {
            let overflow = self.txs_by_hash.len() - EXPLORER_MAX_TRACKED_TXS;
            let mut order = self
                .txs_by_hash
                .values()
                .map(|item| {
                    (
                        item.submitted_at_unix_ms,
                        item.action_id,
                        item.tx_hash.as_str(),
                    )
                })
                .collect::<Vec<(i64, u64, &str)>>();
            order.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));
            let remove_txs = order
                .into_iter()
                .take(overflow)
                .map(|(_, action_id, tx_hash)| (action_id, tx_hash.to_string()))
                .collect::<Vec<(u64, String)>>();
            for (action_id, tx_hash) in remove_txs {
                self.txs_by_hash.remove(tx_hash.as_str());
                self.tx_hash_by_action_id.remove(&action_id);
            }
        }
    }
}

#[path = "explorer_p0_store/queries.rs"]
mod queries;

#[cfg(test)]
#[path = "explorer_p0_store/tests.rs"]
mod tests;
