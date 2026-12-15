//! Large-root DATA coverage, not an RSS or complete World qualification.
use super::*;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

// Only the fixture's content index stays in memory. Persist immutable page
// bytes in one temporary file instead of pinning the entire cold store in the
// tested MemoryBudget. The index/oracle/output are harness allocations, so
// this bank makes no whole-process RSS or constant-peak claim.
struct DiskStore {
    path: PathBuf,
    file: Option<File>,
    index: BTreeMap<[u8; 32], (u64, usize)>,
}
impl Drop for DiskStore {
    fn drop(&mut self) {
        drop(self.file.take());
        std::fs::remove_file(&self.path).expect("remove owned large-root fixture file");
    }
}
#[derive(Clone)]
struct DiskPages {
    memory: MemoryBudget,
    store: Arc<Mutex<DiskStore>>,
}
impl DiskPages {
    fn new(memory: &MemoryBudget) -> Self {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base_dir = std::env::var_os("RUNNER_TEMP")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let path = base_dir.join(format!(
            "oasis7-effects-large-root-{}-{nonce}.pages",
            std::process::id()
        ));
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .expect("create unique large-root fixture file");
        Self {
            memory: memory.clone(),
            store: Arc::new(Mutex::new(DiskStore {
                path,
                file: Some(file),
                index: BTreeMap::new(),
            })),
        }
    }
    fn read_paid(
        &self,
        id: &[u8; 32],
        max: usize,
        memory: &MemoryBudget,
        class: MemoryClass,
    ) -> std::result::Result<Option<ReservedValue<Vec<u8>>>, ValueTreeError> {
        if !memory.same_pool(&self.memory) || class != MemoryClass::Ordinary {
            return Err(ValueTreeError::Invalid("large fixture foreign pool/class"));
        }
        let mut store = self.store.lock().unwrap();
        let Some(&(offset, len)) = store.index.get(id) else {
            return Ok(None);
        };
        if len > max {
            return Err(ValueTreeError::Invalid("large fixture node byte limit"));
        }
        // The raw Vec and Arc/header are paid before allocating or reading.
        let fee = memory.reserve(len + std::mem::size_of::<Vec<u8>>() + 128, class)?;
        let mut bytes = vec![0u8; len];
        let file = store.file.as_mut().unwrap();
        file.seek(SeekFrom::Start(offset))
            .expect("seek large fixture page");
        file.read_exact(&mut bytes)
            .expect("read large fixture page");
        assert_eq!(*blake3::hash(&bytes).as_bytes(), *id);
        Ok(Some(fee.retain(bytes)))
    }
}
struct DiskNode(ReservedValue<Vec<u8>>);
impl AsRef<[u8]> for DiskNode {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}
impl MerkleNodeReader for DiskPages {
    type Node = DiskNode;
    fn allocation_budget(&self) -> Option<&MemoryBudget> {
        Some(&self.memory)
    }
    fn allocation_class(&self) -> Option<MemoryClass> {
        Some(MemoryClass::Ordinary)
    }
    fn read_node(&self, id: &str, max: usize) -> std::result::Result<Option<DiskNode>, String> {
        let id = *blake3::Hash::from_hex(id)
            .map_err(|e| e.to_string())?
            .as_bytes();
        self.read_paid(&id, max, &self.memory, MemoryClass::Ordinary)
            .map(|node| node.map(DiskNode))
            .map_err(|e| e.to_string())
    }
}
impl ValueNodeReader for DiskPages {
    fn read_node(
        &self,
        id: &[u8; 32],
        max: usize,
        memory: &MemoryBudget,
        class: MemoryClass,
    ) -> std::result::Result<Arc<ReservedValue<Vec<u8>>>, ValueTreeError> {
        self.read_paid(id, max, memory, class)?
            .map(Arc::new)
            .ok_or(ValueTreeError::Invalid("missing large fixture page"))
    }
}
impl ValueNodeWriter for DiskPages {
    fn put_node(
        &mut self,
        id: [u8; 32],
        value: ReservedValue<Vec<u8>>,
    ) -> std::result::Result<(), ValueTreeError> {
        if !value.uses_budget(&self.memory) || *blake3::hash(&value).as_bytes() != id {
            return Err(ValueTreeError::Invalid(
                "large fixture foreign/corrupt write",
            ));
        }
        let mut store = self.store.lock().unwrap();
        if store.index.contains_key(&id) {
            return Ok(());
        }
        let file = store.file.as_mut().unwrap();
        let offset = file
            .seek(SeekFrom::End(0))
            .expect("append large fixture page");
        file.write_all(&value).expect("persist large fixture page");
        store.index.insert(id, (offset, value.len()));
        Ok(())
    }
}
fn fill_disk<'l>(
    tx: &mut ExecutionTransaction<'_, DiskPages>,
    source: &DiskPages,
    ctx: &mut ControlPageContext<'_, fn() -> bool>,
    links: impl Iterator<Item = (&'l String, &'l CapabilityEffectReceiptLink)>,
    initialize: bool,
) -> Result<()> {
    let mut sink = source.clone();
    tx.contribute(|tx| -> Result<()> {
        let mut tree = OrderIo::new(tx, source, &mut sink, ctx, OrderKind::Links)?;
        if initialize {
            tree.save(OrderKind::Links.key(None), Some(&OrderHead::default()))?;
        }
        for (key, link) in links {
            let payload = writer::small(link, tree.sink, tree.ctx)?;
            tree.put(key, payload, false)?;
        }
        Ok(())
    })
}

fn registered_entries(tx: &ExecutionTransaction<'_, DiskPages>) -> usize {
    let mut left = 4096;
    tx.visit_pending_writes::<ControlPageError>(
        StateNamespaceV1::Effects,
        &mut left,
        || Ok(()),
        |_, _, _| Ok(()),
    )
    .unwrap();
    4096 - left
}

#[test]
fn default_8192_links_with_small_delta_match_old_bytes_without_hash_read_registration() {
    let link_count: usize = if cfg!(feature = "test_tier_full") {
        8192
    } else {
        256
    };
    let memory = MemoryBudget::new(512 << 20, 0).unwrap();
    let pages = DiskPages::new(&memory);
    let mut links = BTreeMap::new();
    for i in 0..link_count {
        links.insert(
            format!("{}-{i:05}", if i % 2 == 0 { "é" } else { "z" }),
            CapabilityEffectReceiptLink {
                authorization_receipt_id: format!("receipt-{i:05}-{}", "r".repeat(64)),
            },
        );
    }
    // Each inserted link writes 3 state keys (node + key/payload ValueRoot anchors)
    // plus OrderHead and <= 34 AVL spine updates (~611 writes total), staying well
    // below EXECUTION_MAX_WRITES (1024) while cutting 8192-link setup seals 6x (256 -> 43).
    const SETUP_BATCH: usize = 192;
    let mut roots = RootSetV1::empty("large-authorization-root".into(), [7; 32]).unwrap();
    {
        let setup_links: Vec<_> = links.iter().collect();
        for start in (0..link_count).step_by(SETUP_BATCH) {
            let end = (start + SETUP_BATCH).min(link_count);
            {
                let base = parent(roots);
                let live = base.fence().unwrap();
                let mut tx = ExecutionTransaction::begin(base, [9; 32], &pages, &memory, limits())
                    .expect("bounded setup transaction");
                let mut io = quota();
                let cancel: fn() -> bool = || false;
                let mut ctx =
                    ControlPageContext::new(&memory, &mut io, work(), 600_000, cancel).unwrap();
                fill_disk(
                    &mut tx,
                    &pages,
                    &mut ctx,
                    setup_links[start..end].iter().copied(),
                    start == 0,
                )
                .unwrap_or_else(|e| panic!("setup insert {start}: {e:?}"));
                let guard = tx.guard();
                let sealed = tx.seal(&guard, &live, 1).unwrap();
                for node in &sealed.new_nodes {
                    pages
                        .clone()
                        .put_node(
                            *blake3::hash(&node.bytes).as_bytes(),
                            memory
                                .reserve(node.bytes.len(), MemoryClass::Ordinary)
                                .unwrap()
                                .retain(node.bytes.clone()),
                        )
                        .unwrap();
                }
                roots = sealed.record.after.clone();
            }
            if end == link_count || end / 1024 > start / 1024 {
                eprintln!("large-root setup links={end} charged={}", memory.used());
            }
        }
    }
    let base = parent(roots);
    let live = base.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(base, [9; 32], &pages, &memory, limits()).unwrap();
    let mut io = quota();
    let cancel: fn() -> bool = || false;
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, cancel).unwrap();
    let removed = links.keys().next().unwrap().clone();
    let updated = links.keys().nth(link_count / 2).unwrap().clone();
    links.remove(&removed);
    links.insert(
        updated.clone(),
        CapabilityEffectReceiptLink {
            authorization_receipt_id: "updated-in-current-prefix".into(),
        },
    );
    let inserted = "new-current-prefix".to_string();
    links.insert(
        inserted.clone(),
        CapabilityEffectReceiptLink {
            authorization_receipt_id: "inserted-in-current-prefix".into(),
        },
    );
    let mut sink = pages.clone();
    tx.contribute(|tx| -> Result<()> {
        let mut tree = OrderIo::new(tx, &pages, &mut sink, &mut ctx, OrderKind::Links)?;
        assert!(tree.delete(&removed)?);
        for key in [&updated, &inserted] {
            let payload = writer::small(&links[key], tree.sink, tree.ctx)?;
            tree.put(key, payload, false)?;
        }
        Ok(())
    })
    .unwrap();
    let hot = Hot::populated(links);
    assert_eq!(hot.links.len(), link_count);
    let expected = hot.oracle();
    let expected_hash =
        crate::commitment_envelope::compute_authorization_root_hex(&hot.view()).unwrap();
    let entries = registered_entries(&tx);
    assert!(entries < link_count / 2);
    let baseline = memory.used();
    let mut prefix = FrozenEffectsPrefix::new(&tx, &pages, &mut ctx, &live).unwrap();
    let mut actual = Vec::new();
    stream_cold_authorization_root(
        &mut prefix.order(OrderKind::Links),
        &hot.view(),
        1 << 20,
        &mut actual,
    )
    .unwrap();
    prefix.finish(&live).unwrap();
    assert_eq!(registered_entries(&tx), entries);
    assert_eq!(
        memory.used(),
        baseline,
        "root workspace and decoded link fees released"
    );
    assert_eq!(actual, expected);
    assert_eq!(hex::encode(Sha256::digest(&actual)), expected_hash);
    drop(ctx);
    drop(tx);
    drop(sink);
    drop(pages);
    assert_eq!(memory.used(), 0);
}
