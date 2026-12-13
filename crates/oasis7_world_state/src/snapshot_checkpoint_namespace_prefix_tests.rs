use super::*;
use oasis7_cas::{CheckpointExport, CheckpointReadBudget, LocalCasStore, PinnedCheckpoint};
use oasis7_formal_protocol::{
    incremental_state::{StateDeltaV1, StateWriteV1},
    incremental_value::write_value,
};
use oasis7_wasm_abi::CanonicalCborWorkV1;
use std::{
    cell::Cell,
    collections::BTreeMap,
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

struct Directory(PathBuf);

impl Directory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "o7-direct-closure-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

struct Pages {
    memory: MemoryBudget,
    records: BTreeMap<[u8; 32], Arc<ReservedValue<Vec<u8>>>>,
}

struct Page(Arc<ReservedValue<Vec<u8>>>);

impl AsRef<[u8]> for Page {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl MerkleNodeReader for Pages {
    type Node = Page;

    fn allocation_budget(&self) -> Option<&MemoryBudget> {
        Some(&self.memory)
    }

    fn allocation_class(&self) -> Option<MemoryClass> {
        Some(MemoryClass::Ordinary)
    }

    fn read_node(&self, id: &str, maximum: usize) -> Result<Option<Self::Node>, String> {
        let id = blake3::Hash::from_hex(id).map_err(|error| error.to_string())?;
        let record = self.records.get(id.as_bytes());
        if record.is_some_and(|page| page.len() > maximum) {
            return Err("test state page maximum".into());
        }
        Ok(record.cloned().map(Page))
    }
}

impl ValueNodeReader for Pages {
    fn read_node(
        &self,
        id: &[u8; 32],
        maximum: usize,
        memory: &MemoryBudget,
        class: MemoryClass,
    ) -> Result<Arc<ReservedValue<Vec<u8>>>, ValueTreeError> {
        self.records
            .get(id)
            .filter(|page| {
                page.len() <= maximum && page.uses_budget(memory) && class == MemoryClass::Ordinary
            })
            .cloned()
            .ok_or(ValueTreeError::Invalid("test value page"))
    }
}

impl ValueNodeWriter for Pages {
    fn put_node(
        &mut self,
        id: [u8; 32],
        bytes: ReservedValue<Vec<u8>>,
    ) -> Result<(), ValueTreeError> {
        assert!(bytes.uses_budget(&self.memory));
        assert_eq!(id, *blake3::hash(&bytes).as_bytes());
        self.records.insert(id, Arc::new(bytes));
        Ok(())
    }
}

fn work() -> CheckpointNamespacePrefixWork {
    CheckpointNamespacePrefixWork {
        root_visits_remaining: 100_000,
        root_bytes_remaining: 1 << 20,
        state: StateScanBudget {
            nodes_remaining: 1024,
            leaves_remaining: 8,
            read_bytes_remaining: 1 << 20,
        },
        values: ValueIoBudget {
            nodes_remaining: 8,
            read_bytes_remaining: 1 << 20,
            write_bytes_remaining: 0,
        },
        max_logical_value_bytes: 1 << 20,
        output_bytes_remaining: 1 << 20,
    }
}

fn control<'a>(
    memory: &'a MemoryBudget,
    io: &'a mut ValueIoBudget,
) -> ControlPageContext<'a, impl FnMut() -> bool> {
    ControlPageContext::new(
        memory,
        io,
        CanonicalCborWorkV1 {
            visits_remaining: 1_000_000,
            bytes_remaining: 1 << 30,
            max_depth: 64,
            max_map_keys: 64,
            max_key_bytes: 4096,
        },
        1000,
        || false,
    )
    .unwrap()
}

fn export(directory: &Directory, memory: &MemoryBudget) -> (CheckpointNamespacePrefix, Vec<u8>) {
    let mut pages = Pages {
        memory: memory.clone(),
        records: BTreeMap::new(),
    };
    let mut data = b"shared nonempty direct value".as_slice();
    let len = data.len() as u64;
    let value = write_value(
        &mut data,
        len,
        &mut pages,
        memory,
        &mut ValueIoBudget {
            nodes_remaining: 2,
            read_bytes_remaining: 4096,
            write_bytes_remaining: 4096,
        },
        || false,
    )
    .unwrap()
    .digest()
    .unwrap();
    let mut roots = RootSetV1::empty("direct-closure".into(), [7; 32]).unwrap();
    let delta = StateDeltaV1::build(
        roots.state[0].clone(),
        [b"left".as_slice(), b"right".as_slice()]
            .into_iter()
            .map(|key| StateWriteV1 {
                key: key.to_vec(),
                before: None,
                after: Some(value),
            })
            .collect(),
        &pages,
        1 << 20,
    )
    .unwrap();
    roots.state[0] = delta.after;
    for node in delta.new_nodes {
        pages
            .put_node(
                *blake3::Hash::from_hex(node.digest).unwrap().as_bytes(),
                memory
                    .reserve(node.bytes.capacity(), MemoryClass::Ordinary)
                    .unwrap()
                    .retain(node.bytes),
            )
            .unwrap();
    }
    let roots = Arc::new(
        memory
            .reserve(8192, MemoryClass::Ordinary)
            .unwrap()
            .retain(roots),
    );
    let mut io = work().values;
    let mut ctx = control(memory, &mut io);
    let view = SnapshotView::new_bounded(roots, Arc::new(pages), &mut ctx).unwrap();
    let path = directory.0.join("official-export");
    let mut output = File::create_new(&path).unwrap();
    let image = view
        .export_checkpoint_namespace_prefix(&mut output, memory, &mut work(), || false)
        .unwrap();
    (image, fs::read(path).unwrap())
}

fn retained(
    directory: &Directory,
    bytes: &[u8],
    roots: blake3::Hash,
    memory: &MemoryBudget,
) -> (CheckpointNamespacePrefix, File) {
    let image = CheckpointNamespacePrefix {
        byte_len: bytes.len() as u64,
        blake3: blake3::hash(bytes),
        root_set_digest: roots,
    };
    let store = LocalCasStore::new(directory.0.join("cas"));
    let mut staged = File::create_new(directory.0.join("staged")).unwrap();
    staged.write_all(bytes).unwrap();
    let cid = store
        .stage_checkpoint_file(
            "archive",
            "snapshot",
            &mut staged,
            CheckpointExport {
                world_id: "direct-closure",
                epoch: 0,
                byte_len: image.byte_len,
                blake3: image.blake3,
                max_chunks: 1,
            },
            memory,
        )
        .unwrap();
    let mut restored = File::create_new(directory.0.join("restored")).unwrap();
    let mut remaining = 1 << 20;
    let mut io = work().values;
    let mut ctx = control(memory, &mut io);
    let result = LocalCasStore::new(store.root())
        .restore_paid_checkpoint_file(
            "archive",
            "snapshot",
            PinnedCheckpoint {
                world_id: "direct-closure",
                epoch: 0,
                manifest_cid: blake3::Hash::from_hex(cid).unwrap(),
                max_bytes: image.byte_len,
                max_chunks: 1,
            },
            &mut restored,
            memory,
            CheckpointReadBudget {
                physical_bytes: &mut remaining,
                charge_work: &mut |visits, bytes| {
                    ctx.charge_work(visits, bytes).map_err(io::Error::other)
                },
            },
        )
        .unwrap();
    assert_eq!(
        (result.byte_len, result.blake3),
        (image.byte_len, image.blake3)
    );
    assert!(remaining < 1 << 20);
    (image, restored)
}

fn verify(
    image: &CheckpointNamespacePrefix,
    restored: &mut File,
    memory: &MemoryBudget,
    limits: &mut CheckpointNamespacePrefixWork,
    cancelled: impl FnMut() -> bool,
) -> io::Result<()> {
    let mut io = work().values;
    let mut ctx = control(memory, &mut io);
    let result = image.verify_direct_closure(restored, limits, &mut ctx, cancelled);
    assert_eq!(ctx.is_poisoned(), result.is_err());
    let next = ctx.charge_work(1, 0);
    assert_eq!(next.is_ok(), result.is_ok());
    if let Err(error) = next {
        assert!(matches!(error, ControlPageError::Poisoned));
    }
    result
}

#[test]
fn direct_closure_verifies_retained_export_repeated_records_allowance_and_late_cancel() {
    let directory = Directory::new();
    let memory = MemoryBudget::new(32 << 20, 0).unwrap();
    let (exported, bytes) = export(&directory, &memory);
    let (image, mut restored) = retained(&directory, &bytes, exported.root_set_digest, &memory);
    assert_eq!(image, exported);
    let small_pool = MemoryBudget::new(65 << 10, 0).unwrap();
    let error = verify(&image, &mut restored, &small_pool, &mut work(), || false).unwrap_err();
    let Some(ExecutionError::Memory(limit)) =
        error.get_ref().and_then(|error| error.downcast_ref())
    else {
        panic!("expected State table admission refusal: {error}")
    };
    assert_eq!(limit.requested, 64 << 10);
    assert!(limit.used > 1024); // codec completed; its retained roots are still paid
    let first_record = 12 + u32::from_be_bytes(bytes[8..12].try_into().unwrap()) as u64;
    assert_eq!(restored.stream_position().unwrap(), first_record);
    assert_eq!(small_pool.used(), 0);
    let mut exact = work();
    exact.values.nodes_remaining = 4; // one descriptor and data page, demanded twice
    let polls = Cell::new(0);
    verify(&image, &mut restored, &memory, &mut exact, || {
        polls.set(polls.get() + 1);
        false
    })
    .unwrap();
    assert_eq!(exact.values.nodes_remaining, 0);
    assert_eq!(exact.output_bytes_remaining, work().output_bytes_remaining);
    assert_eq!(memory.used(), 0);

    let mut short = work();
    short.values.nodes_remaining = 3;
    let error = verify(&image, &mut restored, &memory, &mut short, || false).unwrap_err();
    assert!(error.to_string().contains("node/IO allowance"));
    assert_eq!(memory.used(), 0);

    let final_poll = polls.replace(0);
    let error = verify(&image, &mut restored, &memory, &mut work(), || {
        polls.set(polls.get() + 1);
        polls.get() == final_poll
    })
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    assert_eq!(restored.stream_position().unwrap(), image.byte_len);
    assert_eq!(memory.used(), 0);
    assert_eq!(fs::read(directory.0.join("restored")).unwrap(), bytes);
}

#[test]
fn direct_closure_rejects_a_reachable_page_omitted_from_a_valid_retained_image() {
    let directory = Directory::new();
    let memory = MemoryBudget::new(32 << 20, 0).unwrap();
    let (exported, bytes) = export(&directory, &memory);
    let first = 12 + u32::from_be_bytes(bytes[8..12].try_into().unwrap()) as usize;
    let record_end =
        |at| at + 37 + u32::from_be_bytes(bytes[at + 33..at + 37].try_into().unwrap()) as usize;
    let mut last = first;
    while bytes[record_end(last)] != END_OF_PAGES {
        last = record_end(last);
    }
    assert_eq!((bytes[first], bytes[last]), (STATE_PAGE, VALUE_PAGE));
    for (at, reason) in [
        (first, "unexpected checkpoint namespace page ID"),
        (last, "missing or wrong-type checkpoint namespace record"),
    ] {
        let id: [u8; 32] = bytes[at + 1..at + 33].try_into().unwrap();
        let mut image = bytes.clone();
        image.drain(at..record_end(at));
        let directory = Directory::new();
        let (omitted, mut restored) =
            retained(&directory, &image, exported.root_set_digest, &memory);
        assert_ne!(omitted.blake3, exported.blake3);
        let mut stage = Pages {
            memory: memory.clone(),
            records: BTreeMap::new(),
        };
        // Structural staging accepts both independently hashed images.
        omitted
            .restore_pages(&mut restored, &mut stage, &memory, &mut |_, _| Ok(()))
            .unwrap();
        assert_eq!(stage.records.contains_key(&id), at == last);
        let staged_bytes = memory.used();
        let error = verify(&omitted, &mut restored, &memory, &mut work(), || false).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(error.to_string(), reason);
        assert_eq!(memory.used(), staged_bytes);
    }
}
