use super::*;
use crate::{
    incremental_field_presence::*,
    incremental_record_tree::{self as tree, RecordTreeLabelsV1, RecordTreeWritePolicyV1},
    incremental_semantic_key::{SemanticKeyBudget, SemanticKeyV1, hash_semantic_key_v1},
};
use oasis7_formal_protocol::{
    incremental_state::StateNamespaceV1,
    incremental_value::{ValueIoBudget, ValueReadContext},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
#[path = "../tests/support/crisis_current_pages.rs"]
mod pages;
use pages::{Pages, Writer, io};
const SCHEMA: [u8; 32] = [31; 32];
const HEAP: usize = 64 << 10;
fn profile() -> ColumnReadProfileV1 {
    ColumnReadProfileV1 {
        field: FieldDescriptor {
            owner: FieldOwner::Runtime,
            name: "pending_actions.columns",
            shape: FieldShape::Map,
            destination: FieldDestination::State(StateNamespaceV1::Scheduler),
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
    let mut root = StateRootV1::empty(StateNamespaceV1::Scheduler).unwrap();
    for group in [None, Some("kept")] {
        if !metadata {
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
#[allow(clippy::too_many_arguments)]
fn read(
    pages: &Pages,
    memory: &MemoryBudget,
    root: &StateRootV1,
    selected: ColumnReadProfileV1,
    heap: usize,
    scan: &mut StateScanBudget,
    stopped: bool,
    quota: &mut ValueIoBudget,
) -> Result<ChargedColumnsV1, ValueTreeError> {
    read_columns_v1(
        selected,
        root,
        &mut WorldFieldReadContextV1 {
            root,
            state: pages,
            values: ValueReadContext {
                source: pages,
                memory,
                class: MemoryClass::Ordinary,
                io: quota,
            },
            key_work: &mut SemanticKeyBudget {
                bytes_remaining: 1 << 20,
            },
            semantic_bytes: 4096,
            record_bytes: 8192,
            take_state_error: || None,
            cancelled: || stopped,
        },
        scan,
        heap,
    )
}
#[test]
fn physical_columns_preserve_values_groups_and_paid_ownership() {
    let memory = MemoryBudget::new(128 << 20, 8 << 20).unwrap();
    let pages = Pages::with_limit(&memory, 32768);
    let root = fixture(&pages, &memory, true, false, StateNamespaceV1::Scheduler);
    let before = memory.used();
    let data = read(
        &pages,
        &memory,
        &root,
        profile(),
        HEAP,
        &mut scan(),
        false,
        &mut io(),
    )
    .unwrap();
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
        ColumnCellV1::Root(StateRootV1::empty(StateNamespaceV1::Scheduler).unwrap())
    );
    drop(data);
    assert_eq!(memory.used(), before);
}
#[test]
fn physical_columns_reject_wrong_binding_and_missing_metadata_without_retention() {
    let memory = MemoryBudget::new(128 << 20, 8 << 20).unwrap();
    let pages = Pages::with_limit(&memory, 32768);
    let root = fixture(&pages, &memory, true, false, StateNamespaceV1::Scheduler);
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
        assert!(
            read(
                &pages,
                &memory,
                &root,
                selected,
                HEAP,
                &mut scan(),
                false,
                &mut io()
            )
            .is_err()
        );
        assert_eq!(memory.used(), before);
    }
    for (metadata, owner, ns) in [
        (false, false, StateNamespaceV1::Scheduler),
        (true, true, StateNamespaceV1::Scheduler),
        (true, false, StateNamespaceV1::Authorization),
    ] {
        let root = fixture(&pages, &memory, metadata, owner, ns);
        let before = memory.used();
        assert!(
            read(
                &pages,
                &memory,
                &root,
                profile(),
                HEAP,
                &mut scan(),
                false,
                &mut io()
            )
            .is_err()
        );
        assert_eq!(memory.used(), before);
    }
}
#[test]
fn physical_columns_reject_limits_cancel_foreign_pool_and_missing_page() {
    let memory = MemoryBudget::new(128 << 20, 8 << 20).unwrap();
    let foreign = MemoryBudget::new(128 << 20, 8 << 20).unwrap();
    let pages = Pages::with_limit(&memory, 32768);
    let root = fixture(&pages, &memory, true, false, StateNamespaceV1::Scheduler);
    let before = memory.used();
    assert!(matches!(
        read(
            &pages,
            &memory,
            &root,
            profile(),
            0,
            &mut scan(),
            false,
            &mut io()
        ),
        Err(ValueTreeError::ResourceLimited(_))
    ));
    let mut exhausted = scan();
    exhausted.nodes_remaining = 0;
    assert!(matches!(
        read(
            &pages,
            &memory,
            &root,
            profile(),
            HEAP,
            &mut exhausted,
            false,
            &mut io()
        ),
        Err(ValueTreeError::ResourceLimited(_))
    ));
    assert!(matches!(
        read(
            &pages,
            &memory,
            &root,
            profile(),
            HEAP,
            &mut scan(),
            true,
            &mut io()
        ),
        Err(ValueTreeError::Cancelled)
    ));
    assert!(
        read(
            &pages,
            &foreign,
            &root,
            profile(),
            HEAP,
            &mut scan(),
            false,
            &mut io()
        )
        .is_err()
    );
    assert_eq!(foreign.used(), 0);
    assert_eq!(memory.used(), before);
    let mut quota = io();
    quota.nodes_remaining = 0;
    assert!(
        read(
            &pages,
            &memory,
            &root,
            profile(),
            HEAP,
            &mut scan(),
            false,
            &mut quota
        )
        .is_err()
    );
    assert_eq!(memory.used(), before);
    pages.remove(blake3::Hash::from_hex(&root.node_root).unwrap().as_bytes());
    let after_remove = memory.used();
    assert!(
        read(
            &pages,
            &memory,
            &root,
            profile(),
            HEAP,
            &mut scan(),
            false,
            &mut io()
        )
        .is_err()
    );
    assert_eq!(memory.used(), after_remove);
}
