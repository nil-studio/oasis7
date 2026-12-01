use crate::stage_s1::snapshot_source::RetainedPageSource;
use oasis7_distfs::incremental_page_store::*;
use oasis7_formal_protocol::{
    incremental_execution::RootSetV1, incremental_state::*, incremental_value::ValueIoBudget,
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
use oasis7_world_state::snapshot_view::SnapshotView;
use std::sync::{Arc, atomic::AtomicBool};
fn io() -> PageIoBudget {
    PageIoBudget {
        reads_remaining: 10000,
        read_bytes_remaining: 64 << 20,
        writes_remaining: 10000,
        write_bytes_remaining: 64 << 20,
    }
}
struct Empty;
impl MerkleNodeReader for Empty {
    type Node = Vec<u8>;
    fn read_node(&self, _: &str, _: usize) -> Result<Option<Vec<u8>>, String> {
        Ok(None)
    }
}
#[test]
fn snapshot_retains_real_pages_after_live_owner_drop_and_blocks_retirement() {
    let path = std::env::temp_dir().join(format!("o7-pinned-snapshot-{}", std::process::id()));
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    let store = Arc::new(
        IncrementalPageStore::create(&path, memory.clone(), PageCompression::Raw).unwrap(),
    );
    let mut roots = RootSetV1::empty("snapshot-pages".into(), [0; 32]).unwrap();
    let delta = StateDeltaV1::build(
        roots.state[0].clone(),
        vec![StateWriteV1 {
            key: b"point".to_vec(),
            before: None,
            after: Some([7; 32]),
        }],
        &Empty,
        2 << 20,
    )
    .unwrap();
    for page in &delta.new_nodes {
        let charge = memory
            .reserve(page.bytes.len(), MemoryClass::Ordinary)
            .unwrap()
            .retain(page.bytes.clone());
        store
            .put_page(
                *blake3::hash(&page.bytes).as_bytes(),
                &charge,
                &mut io(),
                &AtomicBool::new(false),
            )
            .unwrap();
    }
    roots.state[0] = delta.after;
    let source = Arc::new(RetainedPageSource::new(store.clone(), io()).unwrap());
    let view = SnapshotView::new(Arc::new(roots), source).unwrap();
    drop(store);
    assert_eq!(
        view.roots().state[0].get(b"point", view.source()).unwrap(),
        Some([7; 32])
    );
    let mut work = PageReclaimWork {
        max_entries: 10000,
        entries_remaining: 10000,
        references_remaining: 10000,
        object_logical: ValueIoBudget {
            nodes_remaining: 10000,
            read_bytes_remaining: 64 << 20,
            write_bytes_remaining: 64 << 20,
        },
        max_object_bytes: 64 << 20,
    };
    assert!(matches!(
        reclaim_orphan_page_frames(
            &path,
            &memory,
            &mut work,
            &mut io(),
            &AtomicBool::new(false)
        ),
        Err(PageReclaimFailure::NotStarted(
            PageStoreError::ResourceLimited("physical retirement lease busy")
        ))
    ));
    assert_eq!(
        view.roots().state[0].get(b"point", view.source()).unwrap(),
        Some([7; 32])
    );
    drop(view);
    reclaim_orphan_page_frames(
        &path,
        &memory,
        &mut work,
        &mut io(),
        &AtomicBool::new(false),
    )
    .unwrap();
    std::fs::remove_dir_all(path).unwrap();
}
