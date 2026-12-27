use super::*;

fn block(height: u64) -> ExplorerBlockItem {
    ExplorerBlockItem {
        height,
        slot: height,
        epoch: 0,
        block_hash: format!("block-{height}"),
        action_root: format!("root-{height}"),
        action_count: 0,
        committed_at_unix_ms: height as i64,
        tx_hashes: Vec::new(),
    }
}

fn tx(
    tx_hash: &str,
    action_id: u64,
    from_account_id: &str,
    to_account_id: &str,
    status: TransferLifecycleStatus,
    submitted_at_unix_ms: i64,
) -> ExplorerTxItem {
    ExplorerTxItem {
        tx_hash: tx_hash.to_string(),
        action_id,
        from_account_id: from_account_id.to_string(),
        to_account_id: to_account_id.to_string(),
        amount: u128::from(action_id),
        nonce: action_id,
        asset_id: None,
        memo: None,
        chain_id: None,
        network_id: None,
        tx_version: None,
        tx_type: None,
        valid_until_unix_ms: None,
        max_fee: None,
        fee_asset_id: None,
        application_payload_hash: None,
        client_request_id: None,
        status,
        submitted_at_unix_ms,
        updated_at_unix_ms: submitted_at_unix_ms,
        block_height: None,
        block_hash: None,
        error_code: None,
        error: None,
    }
}

fn temp_dir(label: &str) -> PathBuf {
    let unique = format!(
        "{}-{}",
        std::process::id(),
        std::thread::current().name().unwrap_or("test")
    );
    std::env::temp_dir().join(format!("oasis7-explorer-p0-store-{label}-{unique}"))
}

#[test]
fn persists_compact_json_and_reloads_block_transfer_and_action_index() {
    let dir = temp_dir("persist-reload");
    let _ = std::fs::remove_dir_all(&dir);

    let mut persisted = ExplorerStore::default();
    persisted.configure_persistence_path(dir.as_path());
    let persisted_block = block(42);
    let persisted_tx = tx(
        "tx-persisted",
        7,
        "alice",
        "bob",
        TransferLifecycleStatus::Confirmed,
        1_234,
    );
    persisted
        .blocks_by_height
        .insert(persisted_block.height, persisted_block.clone());
    persisted
        .tx_hash_by_action_id
        .insert(persisted_tx.action_id, persisted_tx.tx_hash.clone());
    persisted
        .txs_by_hash
        .insert(persisted_tx.tx_hash.clone(), persisted_tx.clone());
    persisted.persist().expect("persist explorer store");

    let index_path = dir.join(EXPLORER_INDEX_FILE);
    let compact_json = std::fs::read(index_path).expect("read explorer index");
    let _: serde_json::Value =
        serde_json::from_slice(compact_json.as_slice()).expect("explorer index is valid JSON");

    let mut reloaded = ExplorerStore::default();
    reloaded.configure_persistence_path(dir.as_path());
    reloaded.ensure_loaded();

    assert_eq!(reloaded.blocks_by_height.get(&42), Some(&persisted_block));
    assert_eq!(
        reloaded.txs_by_hash.get("tx-persisted"),
        Some(&persisted_tx)
    );
    assert_eq!(
        reloaded.tx_hash_by_action_id.get(&7),
        Some(&"tx-persisted".to_string())
    );

    std::fs::remove_dir_all(dir).expect("clean explorer store temp dir");
}

#[test]
fn query_blocks_pages_descending_heights_without_full_sort() {
    let mut store = ExplorerStore::default();
    for height in [7, 3, 9, 4] {
        store.blocks_by_height.insert(height, block(height));
    }

    let first_page = store.query_blocks(2, 0);
    assert!(first_page.ok);
    assert_eq!(first_page.total, 4);
    assert_eq!(first_page.cursor, 0);
    assert_eq!(first_page.next_cursor, Some(2));
    assert_eq!(
        first_page
            .items
            .iter()
            .map(|item| item.height)
            .collect::<Vec<_>>(),
        vec![9, 7]
    );

    let second_page = store.query_blocks(2, 2);
    assert_eq!(second_page.cursor, 2);
    assert_eq!(second_page.next_cursor, None);
    assert_eq!(
        second_page
            .items
            .iter()
            .map(|item| item.height)
            .collect::<Vec<_>>(),
        vec![4, 3]
    );

    let empty_page = store.query_blocks(2, 99);
    assert_eq!(empty_page.cursor, 4);
    assert_eq!(empty_page.next_cursor, None);
    assert!(empty_page.items.is_empty());
}

#[test]
fn query_txs_pages_sorted_refs_and_clones_only_page() {
    let mut store = ExplorerStore::default();
    for item in [
        tx(
            "tx-a",
            1,
            "alice",
            "bob",
            TransferLifecycleStatus::Accepted,
            100,
        ),
        tx(
            "tx-c",
            3,
            "alice",
            "carol",
            TransferLifecycleStatus::Confirmed,
            120,
        ),
        tx(
            "tx-b",
            2,
            "dora",
            "alice",
            TransferLifecycleStatus::Confirmed,
            120,
        ),
        tx(
            "tx-d",
            4,
            "erin",
            "frank",
            TransferLifecycleStatus::Failed,
            90,
        ),
    ] {
        store
            .tx_hash_by_action_id
            .insert(item.action_id, item.tx_hash.clone());
        store.txs_by_hash.insert(item.tx_hash.clone(), item);
    }

    let first_page = store.query_txs(
        Some("alice"),
        Some(TransferLifecycleStatus::Confirmed),
        None,
        1,
        0,
    );
    assert!(first_page.ok);
    assert_eq!(first_page.total, 2);
    assert_eq!(first_page.cursor, 0);
    assert_eq!(first_page.next_cursor, Some(1));
    assert_eq!(
        first_page
            .items
            .iter()
            .map(|item| item.tx_hash.as_str())
            .collect::<Vec<_>>(),
        vec!["tx-c"]
    );

    let second_page = store.query_txs(
        Some("alice"),
        Some(TransferLifecycleStatus::Confirmed),
        None,
        1,
        1,
    );
    assert_eq!(second_page.cursor, 1);
    assert_eq!(second_page.next_cursor, None);
    assert_eq!(
        second_page
            .items
            .iter()
            .map(|item| item.tx_hash.as_str())
            .collect::<Vec<_>>(),
        vec!["tx-b"]
    );

    let empty_page = store.query_txs(
        Some("alice"),
        Some(TransferLifecycleStatus::Confirmed),
        None,
        1,
        99,
    );
    assert_eq!(empty_page.cursor, 2);
    assert_eq!(empty_page.next_cursor, None);
    assert!(empty_page.items.is_empty());
}

#[test]
fn prune_removes_oldest_txs_without_cloning_all_hashes() {
    let mut store = ExplorerStore::default();
    for index in 0..(EXPLORER_MAX_TRACKED_TXS + 2) {
        let item = tx(
            format!("tx-{index:04}").as_str(),
            index as u64,
            "alice",
            "bob",
            TransferLifecycleStatus::Accepted,
            index as i64,
        );
        store
            .tx_hash_by_action_id
            .insert(item.action_id, item.tx_hash.clone());
        store.txs_by_hash.insert(item.tx_hash.clone(), item);
    }

    store.prune();

    assert_eq!(store.txs_by_hash.len(), EXPLORER_MAX_TRACKED_TXS);
    assert!(!store.txs_by_hash.contains_key("tx-0000"));
    assert!(!store.txs_by_hash.contains_key("tx-0001"));
    assert!(!store.tx_hash_by_action_id.contains_key(&0));
    assert!(!store.tx_hash_by_action_id.contains_key(&1));
    assert!(store.txs_by_hash.contains_key("tx-0002"));
    assert!(
        store
            .txs_by_hash
            .contains_key(format!("tx-{:04}", EXPLORER_MAX_TRACKED_TXS + 1).as_str())
    );
}

#[test]
fn persist_cleans_up_temp_file_on_rename_failure_and_writes_atomically() {
    let root = std::env::temp_dir().join(format!(
        "oasis7-explorer-persist-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    let dir_collision = root.join("explorer-index.json");
    std::fs::create_dir_all(&dir_collision).expect("create colliding target dir");

    let colliding_store = ExplorerStore {
        persistence_path: Some(dir_collision.clone()),
        loaded: true,
        ..ExplorerStore::default()
    };
    let err = colliding_store
        .persist()
        .expect_err("persisting onto an existing directory must fail");
    assert!(
        err.contains("rename explorer index file failed"),
        "unexpected error: {err}"
    );
    let leaked = std::fs::read_dir(&root)
        .expect("read root")
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".tmp"))
        .collect::<Vec<_>>();
    assert!(leaked.is_empty(), "persist leaked temp files: {leaked:?}");

    let valid_path = root.join("explorer-valid.json");
    let valid_store = ExplorerStore {
        persistence_path: Some(valid_path.clone()),
        loaded: true,
        ..ExplorerStore::default()
    };
    valid_store
        .persist()
        .expect("persist to valid file path must succeed");
    let reloaded: ExplorerStoreSnapshot =
        serde_json::from_slice(&std::fs::read(&valid_path).expect("read persisted snapshot"))
            .expect("persisted snapshot must parse");
    assert_eq!(reloaded.version, EXPLORER_INDEX_VERSION);
    let _ = std::fs::remove_dir_all(&root);
}
