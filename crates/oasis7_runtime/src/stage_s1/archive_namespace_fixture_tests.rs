use super::*;

pub(super) fn retain_namespace<C: FnMut() -> bool>(
    store: &LocalCasStore,
    directory: &Path,
    roots: &RootSetV1,
    memory: &MemoryBudget,
    ctx: &mut ControlPageContext<'_, C>,
    pages: impl MerkleNodeReader + ValueNodeReader + Send + Sync,
) -> (blake3::Hash, CheckpointNamespacePrefix) {
    retain_namespace_in_shard(
        store,
        directory,
        "namespace-latest",
        roots,
        memory,
        ctx,
        pages,
    )
}

pub(super) fn retain_namespace_in_shard<C: FnMut() -> bool>(
    store: &LocalCasStore,
    directory: &Path,
    shard: &str,
    roots: &RootSetV1,
    memory: &MemoryBudget,
    ctx: &mut ControlPageContext<'_, C>,
    pages: impl MerkleNodeReader + ValueNodeReader + Send + Sync,
) -> (blake3::Hash, CheckpointNamespacePrefix) {
    let capture = memory
        .reserve(8192, MemoryClass::Ordinary)
        .unwrap()
        .retain(roots.clone());
    let view = SnapshotView::new_bounded(Arc::new(capture), Arc::new(pages), ctx).unwrap();
    let mut image_file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(directory.join("latest-namespace"))
        .unwrap();
    let image = view
        .export_checkpoint_namespace_prefix(
            &mut image_file,
            memory,
            &mut CheckpointNamespacePrefixWork {
                root_visits_remaining: 100_000,
                root_bytes_remaining: 1 << 20,
                state: StateScanBudget {
                    nodes_remaining: 1024,
                    read_bytes_remaining: 1 << 20,
                    leaves_remaining: 16,
                },
                values: ValueIoBudget {
                    nodes_remaining: 1024,
                    read_bytes_remaining: 1 << 20,
                    write_bytes_remaining: 0,
                },
                max_logical_value_bytes: 1 << 20,
                output_bytes_remaining: 1 << 20,
            },
            || false,
        )
        .unwrap();
    let cid = store
        .stage_checkpoint_file(
            "archive",
            shard,
            &mut image_file,
            CheckpointExport {
                world_id: &roots.world_id,
                epoch: roots.height,
                byte_len: image.byte_len,
                blake3: image.blake3,
                max_chunks: 1,
            },
            memory,
        )
        .unwrap();
    (blake3::Hash::from_hex(cid).unwrap(), image)
}
