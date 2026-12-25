use oasis7_distfs_incremental::incremental_page_store::{
    IncrementalPageStore, PageCompression, PageIoBudget,
};
use oasis7_formal_protocol::{
    incremental_execution::{
        AuthorityBinding, ExecutionFence, ExecutionParent, ExecutionTransaction,
        PreparedTransition, RootSetV1, TransactionLimits, TransitionVerifier,
    },
    incremental_state::{
        MerkleNodeReader, STATE_ROOT_BYTES, StateDeltaV1, StateNamespaceV1, StatePageWriter,
        StateRootV1, StateWriteV1,
    },
    incremental_value::{
        ValueIoBudget, ValueNodeReader, ValueNodeWriter, ValueReadContext, ValueTreeError,
    },
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, ReservedValue};
use oasis7_world_incremental::{
    incremental_field_member::{
        MemberRecordLimitsV1, MemberRecordWriteContext, SemanticKeyBudget, WorldFieldKeyV1,
    },
    incremental_field_overlay::WorldFieldOverlayContextV1,
    incremental_world_rule_effects::{
        WorldRuleEffectChangeV1, WorldRuleEffectExpectedV1, change_world_rule_effect_overlay_v1,
    },
};
use std::{
    cell::Cell,
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_SUITE_DIRECTORY: AtomicU64 = AtomicU64::new(0);

pub(crate) struct SuiteDirectory(pub(crate) PathBuf);

impl SuiteDirectory {
    pub(crate) fn new(tag: &str) -> Self {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let sequence = NEXT_SUITE_DIRECTORY.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "oasis7-{tag}-{}-{nonce}-{sequence}",
            std::process::id()
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for SuiteDirectory {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

pub(crate) fn physical_io() -> PageIoBudget {
    PageIoBudget {
        reads_remaining: 100_000,
        read_bytes_remaining: 256 << 20,
        writes_remaining: 100_000,
        write_bytes_remaining: 256 << 20,
    }
}

pub(crate) fn whole_rule_io() -> PageIoBudget {
    PageIoBudget {
        reads_remaining: 300_000,
        ..physical_io()
    }
}

pub(crate) fn logical_io() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 100_000,
        read_bytes_remaining: 256 << 20,
        write_bytes_remaining: 256 << 20,
    }
}

pub(crate) struct HashOutput {
    pub(crate) hash: blake3::Hasher,
    pub(crate) bytes: u64,
}

impl HashOutput {
    pub(crate) fn new() -> Self {
        Self {
            hash: blake3::Hasher::new(),
            bytes: 0,
        }
    }
}

impl Write for HashOutput {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.hash.update(bytes);
        self.bytes += bytes.len() as u64;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub(crate) fn large_semantic_key_oracle(length: usize, id: &str) -> blake3::Hash {
    let mut key_hash = blake3::Hasher::new();
    key_hash.update(b"oasis7.iws.semantic-key.v1\0");
    key_hash.update(&[1]);
    key_hash.update(&(length as u64).to_be_bytes());
    key_hash.update(id.as_bytes());
    key_hash.finalize()
}

pub(crate) fn build_provisional_business_state_root<W: StatePageWriter>(
    store: &IncrementalPageStore,
    sink: &mut W,
    memory: &MemoryBudget,
    writes: Vec<StateWriteV1>,
) -> [u8; STATE_ROOT_BYTES] {
    let state_source = store
        .state_session(physical_io(), MemoryClass::Ordinary)
        .unwrap();
    let charge = memory.reserve(4 << 20, MemoryClass::Ordinary).unwrap();
    let delta = charge.retain(
        StateDeltaV1::build(
            StateRootV1::empty(StateNamespaceV1::Business).unwrap(),
            writes,
            &state_source,
            2 << 20,
        )
        .unwrap(),
    );
    sink.put_state_pages(&delta, memory).unwrap();
    delta.after.canonical_bytes().unwrap().try_into().unwrap()
}

pub(crate) fn exercise_reopen_across_memory_classes(
    path: &Path,
    compression: PageCompression,
    state_root_bytes: &[u8; STATE_ROOT_BYTES],
    field_key: &WorldFieldKeyV1,
    expected_value_root: &[u8; 32],
    mut check: impl FnMut(
        MemoryClass,
        &MemoryBudget,
        &IncrementalPageStore,
        &[u8; 32],
        &dyn Fn(&WorldFieldKeyV1) -> [u8; 32],
    ),
) {
    for class in [MemoryClass::Ordinary, MemoryClass::Recovery] {
        let memory = MemoryBudget::new(
            4 << 20,
            if class == MemoryClass::Recovery {
                3 << 20
            } else {
                1 << 20
            },
        )
        .unwrap();
        let _output = memory.reserve(8192, class).unwrap();
        let store = IncrementalPageStore::open(path, memory.clone(), compression, class).unwrap();
        let state_source = store.state_session(physical_io(), class).unwrap();
        let _filler = if class == MemoryClass::Recovery {
            let filler = memory
                .reserve((1 << 20) - memory.used(), MemoryClass::Ordinary)
                .unwrap();
            crate::overlay_suite_support::assert_overlay_suite_support_err(
                &memory.reserve(1, MemoryClass::Ordinary),
                "memory.reserve(1, MemoryClass::Ordinary)",
            );
            Some(filler)
        } else {
            None
        };
        let lookup_state_key = |k: &WorldFieldKeyV1| {
            let _query = memory.reserve(512 << 10, class).unwrap();
            StateRootV1::from_canonical_bytes(state_root_bytes)
                .unwrap()
                .get(k.as_bytes(), &state_source)
                .unwrap()
                .unwrap()
        };
        let value_root = lookup_state_key(field_key);
        assert_eq!(&value_root, expected_value_root);
        check(class, &memory, &store, &value_root, &lookup_state_key);
    }
}

pub(crate) struct ControlledPutWriter<'a, W> {
    pub(crate) inner: &'a mut W,
    pub(crate) armed: &'a Cell<bool>,
    pub(crate) cancelled: &'a Cell<bool>,
    pub(crate) put: &'a Cell<bool>,
    pub(crate) fail_msg: Option<&'static str>,
}

impl<W: ValueNodeWriter> ValueNodeWriter for ControlledPutWriter<'_, W> {
    fn put_node(
        &mut self,
        id: [u8; 32],
        bytes: ReservedValue<Vec<u8>>,
    ) -> Result<(), ValueTreeError> {
        if self.armed.get()
            && let Some(msg) = self.fail_msg
        {
            return Err(ValueTreeError::Invalid(msg));
        }
        self.inner.put_node(id, bytes)?;
        if self.armed.get() {
            self.put.set(true);
            self.cancelled.set(true);
        }
        Ok(())
    }
}

pub(crate) fn make_parent_with_roots(
    world_id: &str,
    roots: impl IntoIterator<Item = StateRootV1>,
) -> ExecutionParent {
    let mut root_set = RootSetV1::empty(world_id.into(), [3; 32]).unwrap();
    for root in roots {
        let namespace = root.namespace;
        *root_set
            .state
            .iter_mut()
            .find(|r| r.namespace == namespace)
            .unwrap() = root;
    }
    ExecutionParent {
        commit: [4; 32],
        roots: root_set,
        authority: AuthorityBinding {
            token: [5; 32],
            epoch: 7,
        },
    }
}

pub(crate) fn seal_verify_and_persist_transition<M: MerkleNodeReader, W: ValueNodeWriter>(
    tx: ExecutionTransaction<'_, M>,
    live: &ExecutionFence,
    parent: &ExecutionParent,
    store: &IncrementalPageStore,
    state_io: PageIoBudget,
    memory: &MemoryBudget,
    writer: &mut W,
) -> ReservedValue<PreparedTransition> {
    let guard = tx.guard();
    let sealed = tx.seal(&guard, live, 1).unwrap();
    let verifier = store
        .state_session(state_io, MemoryClass::Ordinary)
        .unwrap();
    let verified = TransitionVerifier {
        parent,
        operation: [6; 32],
        source: &verifier,
        memory,
        class: MemoryClass::Ordinary,
        max_pending_node_bytes: 4 << 20,
    }
    .verify(&sealed.record)
    .unwrap();
    assert_eq!(verified.record.after, sealed.record.after);
    for node in &verified.new_nodes {
        let charge = memory
            .reserve(node.bytes.len(), MemoryClass::Ordinary)
            .unwrap();
        writer
            .put_node(
                *blake3::hash(&node.bytes).as_bytes(),
                charge.retain(node.bytes.clone()),
            )
            .unwrap();
    }
    sealed
}

pub(crate) fn reopen_cold_store_for_classes(
    path: &Path,
    compression: PageCompression,
    reserve_output_8k: bool,
    mut check: impl FnMut(MemoryClass, &MemoryBudget, &IncrementalPageStore),
) {
    for class in [MemoryClass::Ordinary, MemoryClass::Recovery] {
        let memory = MemoryBudget::new(
            4 << 20,
            if class == MemoryClass::Recovery {
                3 << 20
            } else {
                1 << 20
            },
        )
        .unwrap();
        let store = IncrementalPageStore::open(path, memory.clone(), compression, class).unwrap();
        let _output = reserve_output_8k.then(|| memory.reserve(8192, class).unwrap());
        let _filler = (class == MemoryClass::Recovery).then(|| {
            memory
                .reserve((1 << 20) - memory.used(), MemoryClass::Ordinary)
                .unwrap()
        });
        check(class, &memory, &store);
    }
}

pub(crate) fn rule_overlay_read_context<'t, 's, 'v, M: MerkleNodeReader, R: ValueNodeReader>(
    tx: &'t mut ExecutionTransaction<'s, M>,
    values: &'v R,
    memory: &'v MemoryBudget,
    io: &'v mut ValueIoBudget,
    keys: &'v mut SemanticKeyBudget,
    cancel: impl FnMut() -> bool,
) -> WorldFieldOverlayContextV1<
    't,
    's,
    'v,
    M,
    R,
    impl FnMut() -> Option<ValueTreeError>,
    impl FnMut() -> bool,
> {
    WorldFieldOverlayContextV1 {
        transaction: tx,
        values: ValueReadContext {
            source: values,
            memory,
            class: MemoryClass::Ordinary,
            io,
        },
        key_work: keys,
        semantic_bytes: 1024,
        record_bytes: 8192,
        take_state_error: || None,
        cancelled: cancel,
    }
}

pub(crate) fn seed_rule_effect_prefix<M: MerkleNodeReader, W: ValueNodeWriter>(
    tx: &mut ExecutionTransaction<'_, M>,
    values: &impl ValueNodeReader,
    writer: &mut W,
    memory: &MemoryBudget,
    limits: MemberRecordLimitsV1,
    live: &ExecutionFence,
) {
    let mut io = logical_io();
    let mut keys = SemanticKeyBudget {
        bytes_remaining: 32768,
    };
    let mut read = rule_overlay_read_context(tx, values, memory, &mut io, &mut keys, || false);
    let mut prefix = MemberRecordWriteContext {
        sink: writer,
        memory,
        io: &mut logical_io(),
        key_work: &mut SemanticKeyBudget {
            bytes_remaining: 32768,
        },
        limits,
        cancelled: || false,
    };
    let guard = read.transaction.guard();
    change_world_rule_effect_overlay_v1(
        WorldRuleEffectChangeV1 {
            key: "p",
            expected: WorldRuleEffectExpectedV1::Value("original"),
            after: Some("prefix"),
            max_current_payload_bytes: 128,
        },
        &mut read,
        &mut prefix,
        &guard,
        live,
    )
    .unwrap();
}

pub(crate) fn default_field_overlay_tx_limits() -> TransactionLimits {
    TransactionLimits {
        max_reads: 24,
        max_writes: 8,
        max_facts: 4,
        max_pending_node_bytes: 4 << 20,
    }
}

macro_rules! run_field_overlay_poison_case {
    (
        store: $store:expr,
        values: $values:expr,
        writer: $writer:expr,
        memory: $memory:expr,
        case_parent: $case_parent:expr,
        limits: $limits:expr,
        payload_bytes: $payload_bytes:expr,
        foreign_op: $foreign_op:expr,
        case: $case:expr,
        |$case_live:ident, $alien:ident, $foreign:ident, $read:ident, $write:ident, $cancelled:ident, $armed:ident, $put:ident, $read_checks:ident, $write_checks:ident, $cancel_at:ident| $body:block
    ) => {{
        let state = $store
            .state_session(
                crate::overlay_suite_support::physical_io(),
                oasis7_proto::memory_budget::MemoryClass::Ordinary,
            )
            .unwrap();
        let $case_live = $case_parent.fence().unwrap();
        let $alien = oasis7_proto::memory_budget::MemoryBudget::new(32 << 20, 1 << 20).unwrap();
        let $foreign = ($foreign_op).map(|op| {
            oasis7_formal_protocol::incremental_execution::ExecutionTransaction::begin(
                $case_parent.clone(),
                op,
                &state,
                &$memory,
                $limits,
            )
            .unwrap()
            .guard()
        });
        let mut tx = oasis7_formal_protocol::incremental_execution::ExecutionTransaction::begin(
            $case_parent,
            [7; 32],
            &state,
            &$memory,
            $limits,
        )
        .unwrap();
        let $cancelled = std::cell::Cell::new(false);
        let $armed = std::cell::Cell::new(false);
        let $put = std::cell::Cell::new(false);
        let $read_checks = std::cell::Cell::new(0usize);
        let $write_checks = std::cell::Cell::new(0usize);
        let $cancel_at = std::cell::Cell::new(None::<usize>);
        let mut cancel_writer = crate::overlay_suite_support::ControlledPutWriter {
            inner: &mut $writer,
            armed: &$armed,
            cancelled: &$cancelled,
            put: &$put,
            fail_msg: None,
        };
        {
            let mut $read =
                oasis7_world_incremental::incremental_field_overlay::WorldFieldOverlayContextV1 {
                    transaction: &mut tx,
                    values: oasis7_formal_protocol::incremental_value::ValueReadContext {
                        source: &$values,
                        memory: &$memory,
                        class: oasis7_proto::memory_budget::MemoryClass::Ordinary,
                        io: &mut crate::overlay_suite_support::logical_io(),
                    },
                    key_work:
                        &mut oasis7_world_incremental::incremental_field_member::SemanticKeyBudget {
                            bytes_remaining: 8192,
                        },
                    semantic_bytes: 1024,
                    record_bytes: 8192,
                    take_state_error: || {
                        state.take_read_error().map(|_| {
                            oasis7_formal_protocol::incremental_value::ValueTreeError::Invalid(
                                "state page failure",
                            )
                        })
                    },
                    cancelled: || {
                        $read_checks.set($read_checks.get() + 1);
                        $cancelled.get()
                    },
                };
            let mut $write =
                oasis7_world_incremental::incremental_field_member::MemberRecordWriteContext {
                    sink: &mut cancel_writer,
                    memory: &$memory,
                    io: &mut crate::overlay_suite_support::logical_io(),
                    key_work:
                        &mut oasis7_world_incremental::incremental_field_member::SemanticKeyBudget {
                            bytes_remaining: 8192,
                        },
                    limits:
                        oasis7_world_incremental::incremental_field_member::MemberRecordLimitsV1 {
                            semantic_bytes: 1024,
                            payload_bytes: $payload_bytes,
                            record_bytes: 8192,
                        },
                    cancelled: || {
                        if let Some(at) = $cancel_at.get() {
                            $write_checks.set($write_checks.get() + 1);
                            $write_checks.get() >= at
                        } else {
                            false
                        }
                    },
                };
            $body
        }
        let guard = tx.guard();
        crate::overlay_suite_support::assert_overlay_suite_support_err(
            &tx.seal(&guard, &$case_live, 1),
            format!("case {} retained a sealable prefix", $case),
        );
    }};
}

#[cfg(feature = "test_tier_full")]
macro_rules! assert_absent_rules_noop_and_create_rejection {
    (
        store: $store:expr,
        values: $values:expr,
        writer: $writer:expr,
        memory: $memory:expr,
        absent_parent: $absent_parent:expr,
        txn_limits: $txn_limits:expr,
        member_limits: $member_limits:expr,
        expected_noop_reads: $expected_reads:expr,
        |$create:ident, $read:ident, $write:ident, $guard:ident, $absent_live:ident| $change_expr:expr
    ) => {{
        let $absent_live = $absent_parent.fence().unwrap();
        for $create in [false, true] {
            let state = $store
                .state_session(
                    crate::overlay_suite_support::physical_io(),
                    oasis7_proto::memory_budget::MemoryClass::Ordinary,
                )
                .unwrap();
            let mut tx =
                oasis7_formal_protocol::incremental_execution::ExecutionTransaction::begin(
                    $absent_parent.clone(),
                    [9; 32],
                    &state,
                    &$memory,
                    $txn_limits,
                )
                .unwrap();
            if $create {
                tx.write(
                    oasis7_formal_protocol::incremental_state::StateNamespaceV1::Business,
                    b"successful-prefix",
                    Some([9; 32]),
                )
                .unwrap();
            }
            let mut io = crate::overlay_suite_support::logical_io();
            let mut keys = oasis7_world_incremental::incremental_field_member::SemanticKeyBudget {
                bytes_remaining: 32768,
            };
            let mut $read = crate::overlay_suite_support::rule_overlay_read_context(
                &mut tx,
                &$values,
                &$memory,
                &mut io,
                &mut keys,
                || false,
            );
            let mut $write =
                oasis7_world_incremental::incremental_field_member::MemberRecordWriteContext {
                    sink: &mut $writer,
                    memory: &$memory,
                    io: &mut crate::overlay_suite_support::logical_io(),
                    key_work:
                        &mut oasis7_world_incremental::incremental_field_member::SemanticKeyBudget {
                            bytes_remaining: 32768,
                        },
                    limits: $member_limits,
                    cancelled: || false,
                };
            let $guard = $read.transaction.guard();
            let result = $change_expr;
            if $create {
                crate::overlay_suite_support::assert_overlay_suite_support_err(&result, "result");
            } else {
                assert!(!result.unwrap());
            }
            drop($read);
            let guard = tx.guard();
            if $create {
                crate::overlay_suite_support::assert_overlay_suite_support_err(
                    &tx.seal(&guard, &$absent_live, 1),
                    "tx.seal(&guard, &$absent_live, 1)",
                );
            } else {
                let sealed = tx.seal(&guard, &$absent_live, 1).unwrap();
                assert_eq!(sealed.record.reads.len(), $expected_reads);
                assert!(sealed.record.writes.is_empty());
            }
        }
    }};
}

#[cfg(feature = "test_tier_full")]
pub(crate) use assert_absent_rules_noop_and_create_rejection;
pub(crate) use run_field_overlay_poison_case;

pub(crate) fn assert_overlay_suite_support_err<T, E: std::fmt::Debug>(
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
