//! Shared inventory genesis test fixture exported via `test-support`.

use oasis7_agent_api::world_action::ResourceKind;
use oasis7_formal_protocol::incremental_state::{
    MerkleNodeReader, STATE_ROOT_BYTES, StateDeltaV1, StateNamespaceV1, StatePageWriter,
    StateRootV1, StateWriteV1,
};
use oasis7_formal_protocol::incremental_value::ValueIoBudget;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, ReservedValue};
use oasis7_world_incremental::{incremental_field_member::*, incremental_inventory_genesis::*};
use oasis7_world_state::{WorldState, types::MaterialLedgerId};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

pub struct Directory(pub std::path::PathBuf);

impl Directory {
    pub fn new() -> Self {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let sequence = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
        let base = std::env::var_os("RUNNER_TEMP")
            .map(std::path::PathBuf::from)
            .and_then(|p| p.canonicalize().ok())
            .filter(|p| p.is_absolute() && p.is_dir())
            .unwrap_or_else(std::env::temp_dir);
        let path = base.join(format!(
            "oasis7-inventory-genesis-{}-{nonce}-{sequence}",
            std::process::id()
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Default for Directory {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

pub fn logical() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 100_000,
        read_bytes_remaining: 256 << 20,
        write_bytes_remaining: 256 << 20,
    }
}

type WriteBatch = Vec<ReservedValue<StateWriteV1>>;

pub struct Writes {
    pub rows: ReservedValue<RefCell<WriteBatch>>,
    pub fail_after: usize,
    pub cancel: Option<Rc<Cell<bool>>>,
}

impl Writes {
    pub fn new(memory: &MemoryBudget) -> Self {
        Self {
            rows: memory
                .reserve(64 << 10, MemoryClass::Ordinary)
                .unwrap()
                .retain(RefCell::new(Vec::with_capacity(64))),
            fail_after: usize::MAX,
            cancel: None,
        }
    }
}

impl InventoryWriteSink for Writes {
    fn put_write(
        &mut self,
        write: ReservedValue<StateWriteV1>,
    ) -> Result<(), oasis7_formal_protocol::incremental_value::ValueTreeError> {
        let mut rows = self.rows.borrow_mut();
        assert!(rows.len() < 64);
        if rows.len() == self.fail_after {
            return Err(std::io::Error::other("injected sink failure").into());
        }
        rows.push(write);
        if let Some(flag) = &self.cancel {
            flag.set(true);
        }
        Ok(())
    }
}

pub fn source() -> WorldState {
    WorldState {
        time: 777,
        resources: BTreeMap::from([
            (ResourceKind::Electricity, i64::MIN),
            (ResourceKind::Data, 9),
        ]),
        materials: BTreeMap::from([(String::new(), 0), ("x:y".into(), i64::MAX)]),
        material_ledgers: BTreeMap::from([
            (MaterialLedgerId::World, BTreeMap::new()),
            (
                MaterialLedgerId::Agent("a".into()),
                BTreeMap::from([("x:y".into(), -3)]),
            ),
            (
                MaterialLedgerId::Factory("a".into()),
                BTreeMap::from([(String::new(), 42)]),
            ),
        ]),
        ..WorldState::default()
    }
}

pub fn build_from_sessions<W, R>(
    source: &WorldState,
    values: &mut W,
    state_source: &R,
    memory: &MemoryBudget,
) -> (InventoryGenesisSummaryV1, [u8; STATE_ROOT_BYTES])
where
    W: StatePageWriter,
    R: MerkleNodeReader,
{
    let mut writes = Writes::new(memory);
    let summary = prepare_inventory_genesis_v1(
        source,
        &mut InventoryGenesisContext {
            values,
            writes: &mut writes,
            memory,
            io: &mut logical(),
            key_work: &mut SemanticKeyBudget {
                bytes_remaining: 256 << 20,
            },
            semantic_bytes: 128 << 20,
            record_bytes: 128 << 20,
            records_remaining: 64,
            cancelled: || false,
        },
    )
    .unwrap();
    let workspace = memory.reserve(4 << 20, MemoryClass::Ordinary).unwrap();
    let rows = writes.rows.borrow();
    let mut changes: Vec<_> = rows
        .iter()
        .map(|write| {
            assert_eq!(write.before, None);
            StateWriteV1 {
                key: write.key.clone(),
                before: None,
                after: write.after,
            }
        })
        .collect();
    changes.sort_by(|a, b| a.key.cmp(&b.key));
    let delta = workspace.retain(
        StateDeltaV1::build(
            StateRootV1::empty(StateNamespaceV1::Business).unwrap(),
            changes,
            state_source,
            2 << 20,
        )
        .unwrap(),
    );
    assert_eq!(delta.after.leaf_count, rows.len() as u64);
    values.put_state_pages(&delta, memory).unwrap();
    (
        summary,
        delta.after.canonical_bytes().unwrap().try_into().unwrap(),
    )
}

pub fn text_token(text: &str) -> Vec<u8> {
    let mut bytes = vec![1];
    bytes.extend_from_slice(&(text.len() as u64).to_be_bytes());
    bytes.extend_from_slice(text.as_bytes());
    bytes
}

pub fn ledger_token(kind: u8, id: Option<&str>) -> Vec<u8> {
    let mut bytes = vec![4, kind];
    if let Some(id) = id {
        bytes.extend(text_token(id));
    }
    bytes
}

pub fn pair_token(a: &[u8], b: &[u8]) -> Vec<u8> {
    let mut bytes = vec![5];
    bytes.extend_from_slice(a);
    bytes.extend_from_slice(b);
    bytes
}

pub fn key(
    name: &'static str,
    shape: FieldShape,
    kind: WorldFieldRecordKindV1,
    token: Option<&[u8]>,
) -> (WorldFieldKeyV1, Vec<u8>) {
    let mut semantic = Vec::new();
    let digest = token.map(|token| {
        semantic.extend_from_slice(b"oasis7.iws.semantic-key.v1\0");
        semantic.extend_from_slice(token);
        *blake3::hash(&semantic).as_bytes()
    });
    (
        WorldFieldKeyV1::new(
            FieldDescriptor {
                owner: FieldOwner::WorldState,
                name,
                destination: FieldDestination::State(StateNamespaceV1::Business),
                shape,
            },
            kind,
            digest,
        )
        .unwrap(),
        semantic,
    )
}
