use super::super::{EXPLORER_ERROR_INVALID_REQUEST, explorer_p0_api_support::paginate_iter};
use super::*;

impl ExplorerStore {
    pub fn query_blocks(&self, limit: usize, cursor: usize) -> ExplorerBlocksResponse {
        let (bounded_cursor, total, next_cursor, items) = paginate_iter(
            self.blocks_by_height
                .iter()
                .rev()
                .map(|(_, block)| block.clone()),
            limit,
            cursor,
        );
        ExplorerBlocksResponse {
            ok: true,
            observed_at_unix_ms: crate::now_unix_ms(),
            limit,
            cursor: bounded_cursor,
            total,
            next_cursor,
            items,
            error_code: None,
            error: None,
        }
    }

    pub fn query_block(&self, height: Option<u64>, hash: Option<&str>) -> ExplorerBlockResponse {
        let block = if let Some(height) = height {
            self.blocks_by_height.get(&height).cloned()
        } else if let Some(hash) = hash {
            self.blocks_by_height
                .values()
                .find(|item| item.block_hash == hash)
                .cloned()
        } else {
            None
        };
        match block {
            Some(block) => ExplorerBlockResponse {
                ok: true,
                observed_at_unix_ms: crate::now_unix_ms(),
                height,
                block_hash: hash.map(ToOwned::to_owned),
                block: Some(block),
                error_code: None,
                error: None,
            },
            None => ExplorerBlockResponse {
                ok: false,
                observed_at_unix_ms: crate::now_unix_ms(),
                height,
                block_hash: hash.map(ToOwned::to_owned),
                block: None,
                error_code: Some(EXPLORER_ERROR_NOT_FOUND.to_string()),
                error: Some("block not found".to_string()),
            },
        }
    }

    pub fn query_txs(
        &self,
        account_filter: Option<&str>,
        status_filter: Option<TransferLifecycleStatus>,
        action_filter: Option<u64>,
        limit: usize,
        cursor: usize,
    ) -> ExplorerTxsResponse {
        let mut txs = self
            .txs_by_hash
            .values()
            .filter(|item| {
                if let Some(action_filter) = action_filter {
                    return item.action_id == action_filter;
                }
                if let Some(account_filter) = account_filter
                    && item.from_account_id != account_filter
                    && item.to_account_id != account_filter
                {
                    return false;
                }
                if let Some(status_filter) = status_filter
                    && item.status != status_filter
                {
                    return false;
                }
                true
            })
            .collect::<Vec<&ExplorerTxItem>>();
        txs.sort_by(|left, right| {
            right
                .submitted_at_unix_ms
                .cmp(&left.submitted_at_unix_ms)
                .then_with(|| right.tx_hash.cmp(&left.tx_hash))
        });

        let (bounded_cursor, total, next_cursor, items) =
            paginate_iter(txs.into_iter().cloned(), limit, cursor);
        ExplorerTxsResponse {
            ok: true,
            observed_at_unix_ms: crate::now_unix_ms(),
            account_filter: account_filter.map(ToOwned::to_owned),
            status_filter,
            action_filter,
            limit,
            cursor: bounded_cursor,
            total,
            next_cursor,
            items,
            error_code: None,
            error: None,
        }
    }

    pub fn query_tx(&self, tx_hash: Option<&str>, action_id: Option<u64>) -> ExplorerTxResponse {
        if let (Some(h), Some(id)) = (tx_hash, action_id) {
            let mismatch_by_hash = self.txs_by_hash.get(h).is_some_and(|tx| tx.action_id != id);
            let mismatch_by_id = self
                .tx_hash_by_action_id
                .get(&id)
                .is_some_and(|mapped| mapped != h);
            if mismatch_by_hash || mismatch_by_id {
                return ExplorerTxResponse {
                    ok: false,
                    observed_at_unix_ms: crate::now_unix_ms(),
                    tx_hash: Some(h.to_string()),
                    action_id: Some(id),
                    tx: None,
                    error_code: Some(EXPLORER_ERROR_INVALID_REQUEST.to_string()),
                    error: Some(
                        "query parameters tx_hash and action_id refer to different transactions"
                            .to_string(),
                    ),
                };
            }
        }
        let resolved_tx_hash = tx_hash.map(ToOwned::to_owned).or_else(|| {
            action_id.and_then(|action_id| self.tx_hash_by_action_id.get(&action_id).cloned())
        });

        let tx = resolved_tx_hash
            .as_ref()
            .and_then(|tx_hash| self.txs_by_hash.get(tx_hash.as_str()).cloned());
        match tx {
            Some(tx) => ExplorerTxResponse {
                ok: true,
                observed_at_unix_ms: crate::now_unix_ms(),
                tx_hash: resolved_tx_hash,
                action_id,
                tx: Some(tx),
                error_code: None,
                error: None,
            },
            None => ExplorerTxResponse {
                ok: false,
                observed_at_unix_ms: crate::now_unix_ms(),
                tx_hash: resolved_tx_hash,
                action_id,
                tx: None,
                error_code: Some(EXPLORER_ERROR_NOT_FOUND.to_string()),
                error: Some("tx not found".to_string()),
            },
        }
    }

    pub fn query_search(&self, q: &str) -> ExplorerSearchResponse {
        let query = q.trim();
        let query_lower = query.to_ascii_lowercase();
        let mut dedup = BTreeSet::<String>::new();
        let mut items = Vec::<ExplorerSearchHit>::new();

        if let Ok(height) = query.parse::<u64>()
            && let Some(block) = self.blocks_by_height.get(&height)
        {
            let dedup_key = format!("block:{}", block.height);
            if dedup.insert(dedup_key) {
                items.push(ExplorerSearchHit {
                    item_type: "block".to_string(),
                    key: block.height.to_string(),
                    summary: format!("height={} hash={}", block.height, block.block_hash),
                });
            }
        }

        if let Ok(action_id) = query.parse::<u64>()
            && let Some(tx_hash) = self.tx_hash_by_action_id.get(&action_id)
            && let Some(tx) = self.txs_by_hash.get(tx_hash.as_str())
        {
            let dedup_key = format!("tx:{}", tx.tx_hash);
            if dedup.insert(dedup_key) {
                items.push(ExplorerSearchHit {
                    item_type: "tx".to_string(),
                    key: tx.tx_hash.clone(),
                    summary: format!(
                        "action_id={} status={:?} {}->{}",
                        tx.action_id, tx.status, tx.from_account_id, tx.to_account_id
                    ),
                });
            }
        }

        for block in self.blocks_by_height.values() {
            if block.block_hash.eq_ignore_ascii_case(query)
                || block
                    .block_hash
                    .to_ascii_lowercase()
                    .contains(query_lower.as_str())
            {
                let dedup_key = format!("block:{}", block.height);
                if dedup.insert(dedup_key) {
                    items.push(ExplorerSearchHit {
                        item_type: "block".to_string(),
                        key: block.block_hash.clone(),
                        summary: format!("height={} txs={}", block.height, block.tx_hashes.len()),
                    });
                }
            }
        }

        for tx in self.txs_by_hash.values() {
            let tx_hash_lc = tx.tx_hash.to_ascii_lowercase();
            let from_lc = tx.from_account_id.to_ascii_lowercase();
            let to_lc = tx.to_account_id.to_ascii_lowercase();
            let matches = tx_hash_lc.contains(query_lower.as_str())
                || from_lc.contains(query_lower.as_str())
                || to_lc.contains(query_lower.as_str());
            if !matches {
                continue;
            }
            let dedup_key = format!("tx:{}", tx.tx_hash);
            if dedup.insert(dedup_key) {
                items.push(ExplorerSearchHit {
                    item_type: "tx".to_string(),
                    key: tx.tx_hash.clone(),
                    summary: format!(
                        "action_id={} status={:?} {}->{}",
                        tx.action_id, tx.status, tx.from_account_id, tx.to_account_id
                    ),
                });
            }
            if items.len() >= EXPLORER_MAX_SEARCH_RESULTS {
                break;
            }
        }

        items.truncate(EXPLORER_MAX_SEARCH_RESULTS);
        ExplorerSearchResponse {
            ok: true,
            observed_at_unix_ms: crate::now_unix_ms(),
            q: query.to_string(),
            total: items.len(),
            items,
            error_code: None,
            error: None,
        }
    }
}
