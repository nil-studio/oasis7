use std::sync::Mutex;

use sha2::{Digest, Sha256};

use super::explorer_p0_store::{EXPLORER_STORE, ExplorerStore};

pub fn build_tx_hash(
    action_id: u64,
    from_account_id: &str,
    to_account_id: &str,
    amount: oasis7_client_api::MainTokenWireAmount,
    nonce: u64,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(action_id.to_be_bytes());
    hasher.update(from_account_id.as_bytes());
    hasher.update([0]);
    hasher.update(to_account_id.as_bytes());
    hasher.update([0]);
    hasher.update(amount.to_be_bytes());
    hasher.update(nonce.to_be_bytes());
    format!("0x{}", hex::encode(hasher.finalize()))
}

pub fn lock_store() -> std::sync::MutexGuard<'static, ExplorerStore> {
    EXPLORER_STORE
        .get_or_init(|| Mutex::new(ExplorerStore::default()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn reset_store_for_tests() {
    let mut store = lock_store();
    store.persistence_path = None;
    store.loaded = false;
    store.blocks_by_height.clear();
    store.txs_by_hash.clear();
    store.tx_hash_by_action_id.clear();
    drop(store);
    crate::tx_receipt_store::reset_store_for_tests();
}

pub(crate) fn parse_page_params(
    params: &std::collections::BTreeMap<String, String>,
    default_limit: usize,
    max_limit: usize,
    strict_limit: bool,
    cursor_err: &str,
) -> Result<(usize, usize), String> {
    let limit = match params.get("limit") {
        Some(raw) => match raw.parse::<usize>() {
            Ok(val) => val.clamp(1, max_limit),
            Err(_) if strict_limit => {
                return Err("query parameter limit must be an integer".to_string());
            }
            Err(_) => default_limit,
        },
        None => default_limit,
    };
    let cursor = match params.get("cursor") {
        Some(raw) => raw.parse::<usize>().map_err(|_| cursor_err.to_string())?,
        None => 0,
    };
    Ok((limit, cursor))
}

pub(crate) fn paginate_iter<T, I: ExactSizeIterator<Item = T>>(
    iter: I,
    limit: usize,
    cursor: usize,
) -> (usize, usize, Option<usize>, Vec<T>) {
    let total = iter.len();
    let bounded_cursor = cursor.min(total);
    let items: Vec<T> = iter.skip(bounded_cursor).take(limit).collect();
    let next_cursor =
        (bounded_cursor + items.len() < total).then_some(bounded_cursor + items.len());
    (bounded_cursor, total, next_cursor, items)
}
