#![cfg_attr(not(feature = "test_tier_full"), allow(dead_code, unused_imports))]
use super::*;
use crate::incremental_projection::{FieldDestination, FieldOwner, FieldShape};
use oasis7_formal_protocol::{
    incremental_record_root::RecordRootRefV1,
    incremental_state::StateNamespaceV1 as Ns,
    incremental_state::StateRootV1,
    incremental_value::{ValueNodeReader, ValueReadContext, write_value},
};
use oasis7_proto::memory_budget::ReservedValue;
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    sync::Arc,
};

type PageMap = BTreeMap<[u8; 32], Arc<ReservedValue<Vec<u8>>>>;

struct Pages {
    nodes: ReservedValue<RefCell<PageMap>>,
    reads: Cell<usize>,
    fail: bool,
}
impl Pages {
    fn new(memory: &MemoryBudget) -> Self {
        Self {
            nodes: memory
                .reserve(16 << 10, MemoryClass::Ordinary)
                .unwrap()
                .retain(RefCell::new(BTreeMap::new())),
            reads: Cell::new(0),
            fail: false,
        }
    }
}
impl ValueNodeWriter for Pages {
    fn put_node(
        &mut self,
        id: [u8; 32],
        bytes: ReservedValue<Vec<u8>>,
    ) -> Result<(), ValueTreeError> {
        if self.fail {
            return Err(ValueTreeError::Invalid("injected page failure"));
        }
        assert!(self.nodes.borrow().len() < 64);
        self.nodes.borrow_mut().insert(id, Arc::new(bytes));
        Ok(())
    }
}
impl ValueNodeReader for Pages {
    fn read_node(
        &self,
        id: &[u8; 32],
        max: usize,
        memory: &MemoryBudget,
        class: MemoryClass,
    ) -> Result<Arc<ReservedValue<Vec<u8>>>, ValueTreeError> {
        self.reads.set(self.reads.get() + 1);
        let nodes = self.nodes.borrow();
        let bytes = nodes
            .get(id)
            .ok_or(ValueTreeError::Invalid("test missing"))?;
        if class != MemoryClass::Ordinary || !bytes.uses_budget(memory) || bytes.len() > max {
            return Err(ValueTreeError::Invalid("test source pool/class/limit"));
        }
        Ok(bytes.clone())
    }
}
fn quota() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 1000,
        read_bytes_remaining: 1 << 20,
        write_bytes_remaining: 1 << 20,
    }
}

#[test]
fn header_probe_authenticates_identity_without_scanning_the_long_payload() {
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let mut pages = Pages::new(&memory);
    let payload = memory
        .reserve(200_000, MemoryClass::Ordinary)
        .unwrap()
        .retain(vec![b'x'; 200_000]);
    let mut io = ValueIoBudget {
        nodes_remaining: 1000,
        read_bytes_remaining: 4 << 20,
        write_bytes_remaining: 4 << 20,
    };
    let record = write_member_record_v1(
        descriptor(WorldFieldRecordKindV1::Entry),
        WorldFieldRecordKindV1::Entry,
        "é",
        MemberPayloadRefV1::Text(std::str::from_utf8(&payload).unwrap()),
        &mut MemberRecordWriteContext {
            sink: &mut pages,
            memory: &memory,
            io: &mut io,
            key_work: &mut SemanticKeyBudget {
                bytes_remaining: 4096,
            },
            limits: MemberRecordLimitsV1 {
                semantic_bytes: 1024,
                payload_bytes: 1 << 20,
                record_bytes: 2 << 20,
            },
            cancelled: || false,
        },
    )
    .unwrap();
    let mut io = ValueIoBudget {
        nodes_remaining: 1000,
        read_bytes_remaining: 4 << 20,
        write_bytes_remaining: 4 << 20,
    };
    let mut context = ValueReadContext {
        source: &pages,
        memory: &memory,
        class: MemoryClass::Ordinary,
        io: &mut io,
    };
    pages.reads.set(0);
    let info = read_member_record_header_v1(
        &record.value_root,
        &record.field_key,
        &mut context,
        MemberRecordLimitsV1 {
            semantic_bytes: 1024,
            payload_bytes: 1 << 20,
            record_bytes: 2 << 20,
        },
        || false,
    )
    .unwrap();
    let header_reads = pages.reads.get();
    assert_eq!(info.codec, MemberPayloadCodecV1::Text);
    assert_eq!(info.payload_bytes, 200_000);
    pages.reads.set(0);
    read_member_record_v1(
        &record.value_root,
        &record.field_key,
        &mut context,
        MemberRecordLimitsV1 {
            semantic_bytes: 1024,
            payload_bytes: 1 << 20,
            record_bytes: 2 << 20,
        },
        &mut std::io::sink(),
        &mut std::io::sink(),
        || false,
    )
    .unwrap();
    assert!(
        pages.reads.get() > header_reads,
        "full payload must require additional pages"
    );
    let wrong = WorldFieldKeyV1::new(
        descriptor(WorldFieldRecordKindV1::Entry),
        WorldFieldRecordKindV1::Entry,
        Some([9; 32]),
    )
    .unwrap();
    assert!(matches!(
        read_member_record_header_v1(
            &record.value_root,
            &wrong,
            &mut context,
            MemberRecordLimitsV1 {
                semantic_bytes: 1024,
                payload_bytes: 1 << 20,
                record_bytes: 2 << 20
            },
            || false
        ),
        Err(ValueTreeError::Invalid(_))
    ));
}
fn limits() -> MemberRecordLimitsV1 {
    MemberRecordLimitsV1 {
        semantic_bytes: 1024,
        payload_bytes: 1024,
        record_bytes: 4096,
    }
}
fn descriptor(kind: WorldFieldRecordKindV1) -> FieldDescriptor {
    FieldDescriptor {
        owner: FieldOwner::WorldState,
        name: "flags",
        destination: FieldDestination::State(Ns::Business),
        shape: if kind == WorldFieldRecordKindV1::Bytes {
            FieldShape::ByteMap
        } else {
            FieldShape::Map
        },
    }
}
fn write(
    pages: &mut Pages,
    memory: &MemoryBudget,
    payload: MemberPayloadRefV1<'_>,
    kind: WorldFieldRecordKindV1,
) -> MemberRecordV1 {
    write_member_record_v1(
        descriptor(kind),
        kind,
        "é",
        payload,
        &mut MemberRecordWriteContext {
            sink: pages,
            memory,
            io: &mut quota(),
            key_work: &mut SemanticKeyBudget {
                bytes_remaining: 4096,
            },
            limits: limits(),
            cancelled: || false,
        },
    )
    .unwrap()
}
fn raw(pages: &Pages, memory: &MemoryBudget, root: &[u8; 32]) -> Vec<u8> {
    let mut io = quota();
    let mut context = ValueReadContext {
        source: pages,
        memory,
        class: MemoryClass::Ordinary,
        io: &mut io,
    };
    let root = context.load_root(root).unwrap();
    let mut out = Vec::new();
    context
        .read_range(&root, 0, root.0.logical_len, &mut out, || false)
        .unwrap();
    out
}
fn store(pages: &mut Pages, memory: &MemoryBudget, mut bytes: &[u8]) -> [u8; 32] {
    let length = bytes.len() as u64;
    write_value(&mut bytes, length, pages, memory, &mut quota(), || false)
        .unwrap()
        .digest()
        .unwrap()
}
fn read(
    record: &MemberRecordV1,
    pages: &Pages,
    memory: &MemoryBudget,
    limits: MemberRecordLimitsV1,
    key: &mut impl Write,
    payload: &mut impl Write,
    cancel: impl FnMut() -> bool,
) -> Result<MemberRecordInfoV1, ValueTreeError> {
    read_member_record_v1(
        &record.value_root,
        &record.field_key,
        &mut ValueReadContext {
            source: pages,
            memory,
            class: MemoryClass::Ordinary,
            io: &mut quota(),
        },
        limits,
        key,
        payload,
        cancel,
    )
}
#[cfg(feature = "test_tier_full")]
#[test]
fn exact_frame_contains_original_key_and_all_closed_payload_profiles() {
    let memory = MemoryBudget::new(2 << 20, 4096).unwrap();
    let _output = memory.reserve(8192, MemoryClass::Ordinary).unwrap();
    let ledger = MaterialLedgerId::Factory("甲".into());
    let key = [
        b"oasis7.iws.semantic-key.v1\0".as_slice(),
        &[1],
        &2_u64.to_be_bytes(),
        "é".as_bytes(),
    ]
    .concat();
    let record_root = RecordRootRefV1::new(
        [7; 32],
        *blake3::hash(&key).as_bytes(),
        StateRootV1::empty(Ns::Business).unwrap(),
    )
    .unwrap();
    let record_root_bytes = record_root.canonical_bytes().unwrap().to_vec();
    let cases = [
        (MemberPayloadRefV1::Unit, 1, Vec::new()),
        (
            MemberPayloadRefV1::U64(u64::MAX),
            2,
            u64::MAX.to_be_bytes().to_vec(),
        ),
        (
            MemberPayloadRefV1::I64(i64::MIN),
            3,
            i64::MIN.to_be_bytes().to_vec(),
        ),
        (MemberPayloadRefV1::Bool(true), 4, vec![1]),
        (MemberPayloadRefV1::Text("甲"), 5, "甲".as_bytes().to_vec()),
        (
            MemberPayloadRefV1::Ledger(&ledger),
            6,
            [
                b"oasis7.iws.ledger-value.v1\0".as_slice(),
                &[3],
                &3_u64.to_be_bytes(),
                "甲".as_bytes(),
            ]
            .concat(),
        ),
        (MemberPayloadRefV1::Bytes(&[0, 255]), 7, vec![0, 255]),
        (
            MemberPayloadRefV1::IdentityU64Triple {
                identity: "甲\0",
                amounts: [0, u64::MAX, 17],
            },
            9,
            [
                &4u64.to_be_bytes()[..],
                "甲\0".as_bytes(),
                &0u64.to_be_bytes(),
                &u64::MAX.to_be_bytes(),
                &17u64.to_be_bytes(),
            ]
            .concat(),
        ),
        (
            MemberPayloadRefV1::RecordRoot(&record_root),
            10,
            record_root_bytes,
        ),
        (
            MemberPayloadRefV1::FixedU64x7([0, 1, 2, u64::MAX, 4, 5, 6]),
            11,
            [0, 1, 2, u64::MAX, 4, 5, 6]
                .into_iter()
                .flat_map(u64::to_be_bytes)
                .collect(),
        ),
    ];
    for (payload, codec, payload_bytes) in cases {
        let mut pages = Pages::new(&memory);
        let kind = if codec == 7 {
            WorldFieldRecordKindV1::Bytes
        } else {
            WorldFieldRecordKindV1::Entry
        };
        let record = write(&mut pages, &memory, payload, kind);
        let shape = if codec == 7 { 7 } else { 2 };
        let field = [
            b"oasis7.iws.world-field-key.v1\0".as_slice(),
            &[1, 0, 1, shape, kind as u8, 0, 5],
            b"flags",
            blake3::hash(&key).as_bytes(),
        ]
        .concat();
        let expected = [
            b"oasis7.iws.field-member.v1\0".as_slice(),
            &(field.len() as u16).to_be_bytes(),
            &[codec],
            &(key.len() as u64).to_be_bytes(),
            &(payload_bytes.len() as u64).to_be_bytes(),
            &field,
            &key,
            &payload_bytes,
        ]
        .concat();
        assert_eq!(raw(&pages, &memory, &record.value_root), expected);
        let mut key_out = Vec::new();
        let mut payload_out = Vec::new();
        assert_eq!(
            read(
                &record,
                &pages,
                &memory,
                limits(),
                &mut key_out,
                &mut payload_out,
                || false
            )
            .unwrap(),
            record.info
        );
        assert_eq!(key_out, key);
        assert_eq!(payload_out, payload_bytes);
    }
}

#[cfg(feature = "test_tier_full")]
#[test]
fn framing_limits_wrong_fields_and_key_hash_fail_before_payload_output() {
    let memory = MemoryBudget::new(2 << 20, 4096).unwrap();
    let _output = memory.reserve(8192, MemoryClass::Ordinary).unwrap();
    for mode in 0..8 {
        let mut pages = Pages::new(&memory);
        let mut record = write(
            &mut pages,
            &memory,
            MemberPayloadRefV1::U64(17),
            WorldFieldRecordKindV1::Entry,
        );
        let mut bytes = raw(&pages, &memory, &record.value_root);
        let p = FIELD_MEMBER_DOMAIN.len();
        match mode {
            0 => bytes[0] ^= 1,
            1 => bytes[p + 2] = 0,
            2 => bytes[p..p + 2].copy_from_slice(&u16::MAX.to_be_bytes()),
            3 => bytes[p + 3..p + 11].copy_from_slice(&u64::MAX.to_be_bytes()),
            4 => {
                let n = bytes.len();
                bytes[n - 9] ^= 1;
            } // original key tail
            5 => bytes.push(0),
            6 => {
                record.field_key = WorldFieldKeyV1::new(
                    FieldDescriptor {
                        name: "flogs",
                        ..descriptor(WorldFieldRecordKindV1::Entry)
                    },
                    WorldFieldRecordKindV1::Entry,
                    WorldFieldKeyV1::from_bytes(record.field_key.as_bytes())
                        .unwrap()
                        .semantic_key,
                )
                .unwrap()
            }
            7 => {}
            _ => unreachable!(),
        }
        record.value_root = store(&mut pages, &memory, &bytes);
        let mut key = Vec::new();
        let mut payload = Vec::new();
        let mut bounds = limits();
        if mode == 7 {
            bounds.semantic_bytes = 1;
        }
        assert_field_member_err(
            &read(
                &record,
                &pages,
                &memory,
                bounds,
                &mut key,
                &mut payload,
                || false,
            ),
            "read( &record, &pages, &memory, bounds, &mut key, &mut payload, || fa...",
        );
        assert!(payload.is_empty());
    }
}
#[cfg(feature = "test_tier_full")]
#[test]
fn source_limits_cancel_io_and_sink_failures_never_return_a_root() {
    let memory = MemoryBudget::new(2 << 20, 4096).unwrap();
    for mode in 0..8 {
        let mut pages = Pages::new(&memory);
        pages.fail = mode == 7;
        let mut io = quota();
        if mode == 4 {
            io.nodes_remaining = 0;
        }
        let mut bounds = limits();
        match mode {
            0 => bounds.semantic_bytes = 1,
            1 => bounds.payload_bytes = 1,
            2 => bounds.record_bytes = 1,
            _ => {}
        }
        let mut key_work = SemanticKeyBudget {
            bytes_remaining: if mode == 3 { 0 } else { 4096 },
        };
        let kind = if mode == 6 {
            WorldFieldRecordKindV1::Group
        } else {
            WorldFieldRecordKindV1::Entry
        };
        assert_field_member_err(
            &write_member_record_v1(
                descriptor(kind),
                kind,
                "é",
                MemberPayloadRefV1::Text("abc"),
                &mut MemberRecordWriteContext {
                    sink: &mut pages,
                    memory: &memory,
                    io: &mut io,
                    key_work: &mut key_work,
                    limits: bounds,
                    cancelled: || mode == 5,
                },
            ),
            "write_member_record_v1( descriptor(kind), kind, \"é\", MemberPayloadR...",
        );
    }
}
#[cfg(feature = "test_tier_full")]
#[test]
fn provisional_outputs_and_final_cancellation_do_not_return_completion() {
    let memory = MemoryBudget::new(2 << 20, 4096).unwrap();
    let mut pages = Pages::new(&memory);
    let record = write(
        &mut pages,
        &memory,
        MemberPayloadRefV1::Text("abc"),
        WorldFieldRecordKindV1::Entry,
    );
    struct Stop;
    impl Write for Stop {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::other("stop"))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    assert_field_member_err(
        &read(
            &record,
            &pages,
            &memory,
            limits(),
            &mut Stop,
            &mut Vec::new(),
            || false,
        ),
        "read( &record, &pages, &memory, limits(), &mut Stop, &mut Vec::new(),...",
    );
    assert_field_member_err(
        &read(
            &record,
            &pages,
            &memory,
            limits(),
            &mut Vec::new(),
            &mut Stop,
            || false,
        ),
        "read( &record, &pages, &memory, limits(), &mut Vec::new(), &mut Stop,...",
    );
    let cancelled = Cell::new(false);
    struct Cancel<'a>(&'a Cell<bool>);
    impl Write for Cancel<'_> {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.0.set(true);
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    assert!(matches!(
        read(
            &record,
            &pages,
            &memory,
            limits(),
            &mut Vec::new(),
            &mut Cancel(&cancelled),
            || cancelled.get()
        ),
        Err(ValueTreeError::Cancelled)
    ));
    let before = pages.reads.get();
    let _filler = memory
        .reserve((2 << 20) - 4096 - memory.used(), MemoryClass::Ordinary)
        .unwrap();
    assert!(matches!(
        read(
            &record,
            &pages,
            &memory,
            limits(),
            &mut Vec::new(),
            &mut Vec::new(),
            || true
        ),
        Err(ValueTreeError::Cancelled)
    ));
    assert_eq!(before, pages.reads.get());
}

#[path = "incremental_field_member_cancellation_and_genesis_tests.rs"]
mod cancellation_and_genesis_tests;

#[path = "incremental_delivery_cursor_tests.rs"]
mod delivery_cursor;

#[path = "incremental_field_member_fixed_tests.rs"]
mod fixed_profiles;

fn assert_field_member_err<T, E: std::fmt::Debug>(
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
