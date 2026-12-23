use super::*;
use crate::{
    incremental_field_presence::*,
    incremental_record_tree::{self as tree, RecordTreeLabelsV1, RecordTreeWritePolicyV1},
    incremental_semantic_key::{SemanticKeyBudget, SemanticKeyV1, hash_semantic_key_v1},
    incremental_test_pages as pages,
};
use oasis7_formal_protocol::{
    incremental_state::StateNamespaceV1,
    incremental_value::{ValueIoBudget, ValueReadContext},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
use pages::{Pages, Writer, io};
const QUEUE_NS: StateNamespaceV1 = StateNamespaceV1::Scheduler;
const SCHEMA: [u8; 32] = [31; 32];
const HEAP: usize = 64 << 10;
fn profile() -> ColumnReadProfileV1 {
    // Group markers require a nested shape. This synthetic profile tests raw
    // columns, not the registered shape or qualification of pending actions.
    ColumnReadProfileV1 {
        field: FieldDescriptor {
            owner: FieldOwner::Runtime,
            name: "typed_columns_fixture",
            shape: FieldShape::NestedMap,
            destination: FieldDestination::State(QUEUE_NS),
        },
        schema: SCHEMA,
        groups: &["kept"],
        reference_schema: None,
    }
}
fn policy() -> RecordTreeWritePolicyV1 {
    RecordTreeWritePolicyV1 {
        max_pending_node_bytes: 1 << 20,
        labels: RecordTreeLabelsV1 {
            read: "column test read",
            pending: "column test pending",
            tree: "column test tree",
            digest: "column test digest",
            read_allowance: "column test read allowance",
            admission: "column test admission",
            bound: "column test bound",
            producer_pool: "column test pool",
            page: "column test page",
            write_allowance: "column test write allowance",
        },
    }
}
fn append<K: SemanticKeyV1 + ?Sized>(
    root: StateRootV1,
    key: &K,
    payload: MemberPayloadRefV1<'_>,
    context: &mut MemberRecordWriteContext<'_, Writer<'_>, impl FnMut() -> bool>,
) -> StateRootV1 {
    let row = write_member_record_v1(
        profile().field,
        WorldFieldRecordKindV1::Entry,
        key,
        payload,
        context,
    )
    .unwrap();
    tree::append(root, &row.field_key, row.value_root, context, policy()).unwrap()
}
fn fixture(
    pages: &Pages,
    memory: &MemoryBudget,
    metadata: bool,
    with_group: bool,
    bad_owner: bool,
    child_ns: StateNamespaceV1,
) -> StateRootV1 {
    let mut quota = io();
    let mut keys = SemanticKeyBudget {
        bytes_remaining: 1 << 20,
    };
    let mut writer = Writer(pages);
    let mut context = MemberRecordWriteContext {
        sink: &mut writer,
        memory,
        io: &mut quota,
        key_work: &mut keys,
        limits: MemberRecordLimitsV1 {
            semantic_bytes: 4096,
            payload_bytes: 8192,
            record_bytes: 8192,
        },
        cancelled: || false,
    };
    let mut root = StateRootV1::empty(QUEUE_NS).unwrap();
    for group in [None, Some("kept")] {
        if !metadata || group.is_some() && !with_group {
            continue;
        }
        let mut presence = PresenceRecordWriteContext {
            sink: &mut *context.sink,
            memory,
            io: &mut *context.io,
            key_work: &mut *context.key_work,
            limits: PresenceRecordLimitsV1 {
                semantic_bytes: 4096,
                record_bytes: 8192,
            },
            cancelled: &mut context.cancelled,
        };
        let row = match group {
            None => write_field_metadata_v1(profile().field, &mut presence),
            Some(name) => write_field_group_v1(profile().field, name, &mut presence),
        }
        .unwrap();
        root = tree::append(root, &row.field_key, row.value_root, &mut context, policy()).unwrap();
    }
    root = append(
        root,
        "text",
        MemberPayloadRefV1::Text("real pages"),
        &mut context,
    );
    root = append(root, "signed", MemberPayloadRefV1::I64(-7), &mut context);
    root = append(root, "flag", MemberPayloadRefV1::Bool(true), &mut context);
    root = append(root, &17u64, MemberPayloadRefV1::U64(81), &mut context);
    root = append(
        root,
        &("nested", 2u64),
        MemberPayloadRefV1::Unit,
        &mut context,
    );
    let owner = hash_semantic_key_v1(
        "child",
        memory,
        MemoryClass::Ordinary,
        context.key_work,
        &mut context.cancelled,
    )
    .unwrap();
    let child = RecordRootRefV1::new(
        SCHEMA,
        if bad_owner { [99; 32] } else { owner.digest },
        StateRootV1::empty(child_ns).unwrap(),
    )
    .unwrap();
    append(
        root,
        "child",
        MemberPayloadRefV1::RecordRoot(&child),
        &mut context,
    )
}
fn scan() -> StateScanBudget {
    StateScanBudget {
        nodes_remaining: 100000,
        read_bytes_remaining: 8 << 20,
        leaves_remaining: 100000,
    }
}
struct Reader<'a> {
    pages: &'a Pages,
    memory: &'a MemoryBudget,
    root: &'a StateRootV1,
    heap: usize,
    scan: StateScanBudget,
    quota: ValueIoBudget,
    keys: SemanticKeyBudget,
    stopped: bool,
}
impl<'a> Reader<'a> {
    fn new(pages: &'a Pages, memory: &'a MemoryBudget, root: &'a StateRootV1) -> Self {
        Self {
            pages,
            memory,
            root,
            heap: HEAP,
            scan: scan(),
            quota: io(),
            keys: SemanticKeyBudget {
                bytes_remaining: 1 << 20,
            },
            stopped: false,
        }
    }
    fn read(&mut self, selected: ColumnReadProfileV1) -> Result<ChargedColumnsV1, ValueTreeError> {
        read_columns_v1(
            selected,
            self.root,
            &mut WorldFieldReadContextV1 {
                root: self.root,
                state: self.pages,
                values: ValueReadContext {
                    source: self.pages,
                    memory: self.memory,
                    class: MemoryClass::Ordinary,
                    io: &mut self.quota,
                },
                key_work: &mut self.keys,
                semantic_bytes: 4096,
                record_bytes: 8192,
                take_state_error: || None,
                cancelled: || self.stopped,
            },
            &mut self.scan,
            self.heap,
        )
    }
}
#[test]
fn physical_columns_preserve_values_groups_and_paid_ownership() {
    let memory = MemoryBudget::new(128 << 20, 8 << 20).unwrap();
    let pages = Pages::with_limit(&memory, 32768);
    let root = fixture(&pages, &memory, true, true, false, QUEUE_NS);
    let before = memory.used();
    let data = Reader::new(&pages, &memory, &root).read(profile()).unwrap();
    assert!(data.uses_budget(&memory));
    assert_eq!(data.reserved_bytes(), HEAP);
    assert_eq!(memory.used(), before + HEAP);
    let cells = data.cells();
    assert_eq!(cells.len(), 7);
    assert_eq!(cells[&ColumnKeyV1::text("kept.group")], ColumnCellV1::Unit);
    assert_eq!(
        cells[&ColumnKeyV1::text("text")],
        ColumnCellV1::Text("real pages".into())
    );
    assert_eq!(cells[&ColumnKeyV1::text("signed")], ColumnCellV1::I64(-7));
    assert_eq!(cells[&ColumnKeyV1::text("flag")], ColumnCellV1::Bool(true));
    assert_eq!(cells[&ColumnKeyV1::Ordinal(17)], ColumnCellV1::U64(81));
    assert_eq!(
        cells[&ColumnKeyV1::pair(ColumnKeyV1::text("nested"), ColumnKeyV1::Ordinal(2))],
        ColumnCellV1::Unit
    );
    assert_eq!(
        cells[&ColumnKeyV1::text("child")],
        ColumnCellV1::Root(StateRootV1::empty(QUEUE_NS).unwrap())
    );
    drop(data);
    assert_eq!(memory.used(), before);
}
#[test]
fn physical_columns_reject_wrong_binding_and_missing_metadata_without_retention() {
    let memory = MemoryBudget::new(128 << 20, 8 << 20).unwrap();
    let pages = Pages::with_limit(&memory, 32768);
    let root = fixture(&pages, &memory, true, true, false, QUEUE_NS);
    let mut wrong_schema = profile();
    wrong_schema.schema = [32; 32];
    let mut wrong_field = profile();
    wrong_field.field.name = "other.columns";
    let mut wrong_groups = profile();
    wrong_groups.groups = &[];
    let mut wrong_ns = profile();
    wrong_ns.field.destination = FieldDestination::State(StateNamespaceV1::Authorization);
    for selected in [wrong_schema, wrong_field, wrong_groups, wrong_ns] {
        let before = memory.used();
        assert_record_columns_read_err(
            &Reader::new(&pages, &memory, &root).read(selected),
            "Reader::new(&pages, &memory, &root).read(selected)",
        );
        assert_eq!(memory.used(), before);
    }
    for (metadata, owner, ns) in [
        (false, false, QUEUE_NS),
        (true, true, QUEUE_NS),
        (true, false, StateNamespaceV1::Authorization),
    ] {
        let root = fixture(&pages, &memory, metadata, true, owner, ns);
        let before = memory.used();
        assert_record_columns_read_err(
            &Reader::new(&pages, &memory, &root).read(profile()),
            "Reader::new(&pages, &memory, &root).read(profile())",
        );
        assert_eq!(memory.used(), before);
    }
}
#[test]
fn physical_columns_reject_limits_cancel_foreign_pool_and_missing_page() {
    let memory = MemoryBudget::new(128 << 20, 8 << 20).unwrap();
    let foreign = MemoryBudget::new(128 << 20, 8 << 20).unwrap();
    let pages = Pages::with_limit(&memory, 32768);
    let root = fixture(&pages, &memory, true, true, false, QUEUE_NS);
    let before = memory.used();
    let mut reader = Reader::new(&pages, &memory, &root);
    reader.heap = 0;
    assert!(matches!(
        reader.read(profile()),
        Err(ValueTreeError::ResourceLimited(_))
    ));
    reader.heap = HEAP;
    reader.scan.nodes_remaining = 0;
    assert!(matches!(
        reader.read(profile()),
        Err(ValueTreeError::ResourceLimited(_))
    ));
    reader.scan = scan();
    reader.stopped = true;
    assert!(matches!(
        reader.read(profile()),
        Err(ValueTreeError::Cancelled)
    ));
    assert_record_columns_read_err(
        &Reader::new(&pages, &foreign, &root).read(profile()),
        "Reader::new(&pages, &foreign, &root) .read(profile())",
    );
    assert_eq!(foreign.used(), 0);
    assert_eq!(memory.used(), before);
    reader.stopped = false;
    reader.quota.nodes_remaining = 0;
    assert_record_columns_read_err(&reader.read(profile()), "reader.read(profile())");
    assert_eq!(memory.used(), before);
    reader.quota = io();
    pages.remove(blake3::Hash::from_hex(&root.node_root).unwrap().as_bytes());
    let after_remove = memory.used();
    assert_record_columns_read_err(&reader.read(profile()), "reader.read(profile())");
    assert_eq!(memory.used(), after_remove);
}
#[test]
fn physical_columns_charge_entry_key_work_without_groups_and_across_repeated_reads() {
    let memory = MemoryBudget::new(128 << 20, 8 << 20).unwrap();
    let pages = Pages::with_limit(&memory, 32768);
    let root = fixture(&pages, &memory, true, false, false, QUEUE_NS);
    let before = memory.used();
    let mut reader = Reader::new(&pages, &memory, &root);
    reader.keys.bytes_remaining = 0;
    assert!(matches!(
        reader.read(profile()),
        Err(ValueTreeError::ResourceLimited(_))
    ));
    assert_eq!(memory.used(), before);
    reader.keys.bytes_remaining = 100_000;
    let mut exhausted = false;
    for _ in 0..32 {
        let remaining = reader.keys.bytes_remaining;
        match reader.read(profile()) {
            Ok(data) => {
                assert_eq!(data.cells().len(), 6);
                assert!(reader.keys.bytes_remaining < remaining);
                drop(data);
            }
            Err(ValueTreeError::ResourceLimited(_)) => {
                exhausted = true;
                break;
            }
            Err(error) => panic!("unexpected column read failure: {error}"),
        }
        assert_eq!(memory.used(), before);
    }
    assert!(
        exhausted,
        "finite shared key allowance must eventually exhaust"
    );
    assert_eq!(memory.used(), before);
}

fn assert_record_columns_read_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
