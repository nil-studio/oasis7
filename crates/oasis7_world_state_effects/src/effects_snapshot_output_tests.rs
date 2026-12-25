use super::*;
use crate::capability_authorization::CapabilityRevocationState;
use crate::control_page_cbor::tests::{Pages, effects, parent};
use crate::effect::EffectOrigin;
use oasis7_formal_protocol::incremental_execution::TransactionLimits;
use oasis7_proto::memory_budget::MemoryBudget;
use std::{collections::VecDeque, sync::Arc};

fn quota() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 10_000_000,
        read_bytes_remaining: 1 << 40,
        write_bytes_remaining: 1 << 40,
    }
}
fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 100_000_000,
        bytes_remaining: 1 << 40,
        max_depth: 64,
        max_map_keys: 512,
        max_key_bytes: 1 << 20,
    }
}
fn metadata() -> EffectOwnerMetadata {
    EffectOwnerMetadata {
        next_id: 19,
        era: 7,
        pending_evicted: 3,
        inflight_evicted: 4,
        dispatch_blocked: 5,
        next_event_id: 11,
        next_event_era: 2,
        event_batch_count: 9,
        event_batch_hash: [3; 32],
    }
}
struct Data {
    view: SnapshotView<Pages>,
    source: Pages,
    memory: MemoryBudget,
}
impl Data {
    fn new(
        pending: &VecDeque<EffectIntent>,
        inflight: &BTreeMap<String, EffectIntent>,
        links: &BTreeMap<String, CapabilityEffectReceiptLink>,
    ) -> Self {
        let memory = MemoryBudget::new(512 << 20, 0).unwrap();
        let source = Pages::new(&memory);
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let roots = bootstrap_indexed_effects(
            &RootSetV1::empty("effect-dto".into(), [7; 32]).unwrap(),
            EffectBootstrapView {
                pending,
                inflight,
                links,
            },
            metadata(),
            &source,
            &mut source.clone(),
            &mut ctx,
        )
        .unwrap();
        let view =
            SnapshotView::new_bounded(Arc::new(roots), Arc::new(source.clone()), &mut ctx).unwrap();
        drop(ctx);
        Self {
            view,
            source,
            memory,
        }
    }
    fn corrupt(&mut self, key: Vec<u8>, value: &serde_json::Value) {
        let base = parent(self.view.roots().clone());
        let live = base.fence().unwrap();
        let mut tx = ExecutionTransaction::begin(
            base,
            [9; 32],
            &self.source,
            &self.memory,
            TransactionLimits {
                max_reads: 4096,
                max_writes: 1024,
                max_facts: 8,
                max_pending_node_bytes: 64 << 20,
            },
        )
        .unwrap();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&self.memory, &mut io, work(), 100_000, || false).unwrap();
        let mut sink = self.source.clone();
        tx.contribute(|tx| -> Result<()> {
            let mut tree = OrderIo::new(tx, &self.source, &mut sink, &mut ctx, OrderKind::Links)?;
            tree.save(key, Some(value))
        })
        .unwrap();
        let guard = tx.guard();
        let sealed = tx.seal(&guard, &live, 1).unwrap();
        for node in &sealed.new_nodes {
            self.source
                .clone()
                .put_node(
                    *blake3::hash(&node.bytes).as_bytes(),
                    self.memory
                        .reserve(node.bytes.len(), MemoryClass::Ordinary)
                        .unwrap()
                        .retain(node.bytes.clone()),
                )
                .unwrap();
        }
        let fee = self.memory.reserve(8192, MemoryClass::Ordinary).unwrap();
        self.view = SnapshotView::new_bounded(
            Arc::new(fee.retain(sealed.record.after.clone())),
            Arc::new(self.source.clone()),
            &mut ctx,
        )
        .unwrap();
    }
}
fn inputs() -> (
    VecDeque<EffectIntent>,
    BTreeMap<String, EffectIntent>,
    BTreeMap<String, CapabilityEffectReceiptLink>,
) {
    let mut pending = effects(4, 256);
    for value in &mut pending {
        value.params["nested"] = serde_json::json!({"array":[1,{"k":"v"},true,null,-0.0]});
    }
    pending[0].birth_era = None;
    pending[0].origin = EffectOrigin::Reducer {
        name: "reducer".into(),
    };
    pending[1].origin = EffectOrigin::Plan {
        name: "plan".into(),
    };
    pending[2].origin = EffectOrigin::Module {
        module_id: "module".into(),
    };
    pending[3].intent_id = pending[0].intent_id.clone(); // exact duplicate legacy identity remains FIFO DATA.
    pending[3].birth_era = None;
    let inflight = BTreeMap::from([
        ("é".repeat(140), pending[1].clone()),
        ("inflight".into(), pending[2].clone()),
    ]);
    let links = BTreeMap::from([
        (
            "x".repeat(28_672),
            CapabilityEffectReceiptLink {
                authorization_receipt_id: "r".repeat(4096),
            },
        ),
        (
            "short".into(),
            CapabilityEffectReceiptLink {
                authorization_receipt_id: "receipt".into(),
            },
        ),
    ]);
    (pending, inflight, links)
}

#[test]
fn explicit_effect_dto_preserves_hot_fifo_maps_metadata_and_paid_children() {
    let (pending, inflight, links) = inputs();
    let data = Data::new(&pending, &inflight, &links);
    let mut io = quota();
    let mut ctx =
        ControlPageContext::new(&data.memory, &mut io, work(), 1_000_000, || false).unwrap();
    let baseline = data.memory.used();
    let out = data
        .view
        .indexed_effect_snapshot(&mut ctx, 64 << 20)
        .unwrap();
    assert!(out.pending().iter().eq(pending.iter()));
    assert_eq!(out.inflight(), &inflight);
    assert_eq!(out.links(), &links);
    assert_eq!(out.metadata(), metadata());
    assert_eq!(
        oasis7_wasm_abi::encode_canonical_cbor(&out.pending()).unwrap(),
        oasis7_wasm_abi::encode_canonical_cbor(&pending).unwrap()
    );
    assert_eq!(
        oasis7_wasm_abi::encode_canonical_cbor(out.inflight()).unwrap(),
        oasis7_wasm_abi::encode_canonical_cbor(&inflight).unwrap()
    );
    assert_eq!(
        oasis7_wasm_abi::encode_canonical_cbor(out.links()).unwrap(),
        oasis7_wasm_abi::encode_canonical_cbor(&links).unwrap()
    );
    let paid = out.fee.bytes();
    assert_eq!(data.memory.used(), baseline + paid);
    drop(ctx);
    let before_drop = data.memory.used();
    drop(out);
    assert_eq!(data.memory.used(), before_drop - paid);
    let memory = data.memory.clone();
    drop(data);
    assert_eq!(memory.used(), 0);
}

#[test]
fn public_root_data_uses_same_seven_fields_and_excludes_outcome_correlation() {
    for populated in [false, true] {
        let (pending, inflight, links) = if populated {
            inputs()
        } else {
            (VecDeque::new(), BTreeMap::new(), BTreeMap::new())
        };
        let data = Data::new(&pending, &inflight, &links);
        let grants = BTreeMap::new();
        let contexts = BTreeMap::new();
        let budgets = BTreeMap::new();
        let nonces = BTreeMap::new();
        let receipts = BTreeMap::new();
        let mut revocation = CapabilityRevocationState::default();
        revocation.world_service_results.insert(
            "outcome".into(),
            serde_json::json!({"payload":"x".repeat(8192)}),
        );
        let view = AuthorizationRootCommitmentView {
            grants: &grants,
            revocation: &revocation,
            invocation_contexts: &contexts,
            budget_accounts: &budgets,
            nonce_records: &nonces,
            receipts: &receipts,
            effect_receipt_links: &links,
        };
        let expected = crate::commitment_envelope::compute_authorization_root_hex(&view).unwrap();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&data.memory, &mut io, work(), 1_000_000, || false).unwrap();
        let baseline = data.memory.used();
        let actual = data
            .view
            .effect_authorization_root_data(&view, &mut ctx, 1 << 20)
            .unwrap();
        assert_eq!(hex::encode(actual), expected);
        assert_eq!(data.memory.used(), baseline);
        let empty = BTreeMap::new();
        assert_eq!(
            data.view
                .effect_authorization_root_data(
                    &AuthorizationRootCommitmentView {
                        effect_receipt_links: &empty,
                        ..view
                    },
                    &mut ctx,
                    1 << 20
                )
                .unwrap(),
            actual
        );
    }
}

#[test]
fn output_limits_and_cancellation_do_not_detach_children() {
    let (pending, inflight, links) = inputs();
    let data = Data::new(&pending, &inflight, &links);
    for maximum in [0, 512, 8192] {
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&data.memory, &mut io, work(), 1_000_000, || false).unwrap();
        let baseline = data.memory.used();
        let error = data
            .view
            .indexed_effect_snapshot(&mut ctx, maximum)
            .err()
            .expect("finite output cap must reject");
        assert!(ctx.is_poisoned());
        assert_eq!(data.memory.used(), baseline);
        drop(error);
    }
    for panic in [false, true] {
        let calls = std::cell::Cell::new(0);
        let hit = std::cell::Cell::new(false);
        let mut io = quota();
        let cancel = || {
            calls.set(calls.get() + 1);
            if calls.get() == 400 {
                hit.set(true);
                assert!(!panic, "output cancel panic");
                return true;
            }
            false
        };
        let mut ctx =
            ControlPageContext::new(&data.memory, &mut io, work(), 1_000_000, cancel).unwrap();
        let baseline = data.memory.used();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            data.view.indexed_effect_snapshot(&mut ctx, 64 << 20)
        }));
        assert!(hit.get());
        if panic {
            assert_effects_output_err(&result, "result");
        } else {
            assert_effects_output_err(&result.unwrap(), "result.unwrap()");
        }
        assert!(ctx.is_poisoned());
        assert_eq!(data.memory.used(), baseline);
    }
}

#[test]
fn malformed_owned_metadata_error_is_static_and_can_outlive_context() {
    for root_api in [false, true] {
        let mut data = Data::new(&VecDeque::new(), &BTreeMap::new(), &BTreeMap::new());
        data.corrupt(
            if root_api {
                OrderKind::Links.key(None)
            } else {
                owner_bootstrap::SCHEMA.to_vec()
            },
            &serde_json::json!({"version":"x".repeat(300)}),
        );
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&data.memory, &mut io, work(), 100_000, || false).unwrap();
        let error = if root_api {
            let revocation = CapabilityRevocationState::default();
            let m = BTreeMap::new();
            let c = BTreeMap::new();
            let b = BTreeMap::new();
            let n = BTreeMap::new();
            let r = BTreeMap::new();
            let l = BTreeMap::new();
            data.view
                .effect_authorization_root_data(
                    &AuthorizationRootCommitmentView {
                        grants: &m,
                        revocation: &revocation,
                        invocation_contexts: &c,
                        budget_accounts: &b,
                        nonce_records: &n,
                        receipts: &r,
                        effect_receipt_links: &l,
                    },
                    &mut ctx,
                    1 << 20,
                )
                .unwrap_err()
        } else {
            data.view
                .indexed_effect_snapshot(&mut ctx, 1 << 20)
                .err()
                .unwrap()
        };
        assert!(matches!(
            error,
            ControlPageError::Invalid("Effects snapshot metadata codec")
        ));
        assert!(ctx.is_poisoned());
        drop(ctx);
        let baseline = data.memory.used();
        drop(error);
        assert_eq!(data.memory.used(), baseline);
    }
}

#[test]
fn second_inflight_source_failure_and_unwind_destroy_already_owned_first_body() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    struct FaultSource {
        pages: Pages,
        target: [u8; 32],
        armed: Arc<AtomicBool>,
        used: Arc<AtomicUsize>,
        panic: bool,
        _fee: MemoryReservation,
    }
    impl MerkleNodeReader for FaultSource {
        type Node = <Pages as MerkleNodeReader>::Node;
        fn allocation_budget(&self) -> Option<&MemoryBudget> {
            Some(&self.pages.memory)
        }
        fn allocation_class(&self) -> Option<MemoryClass> {
            Some(MemoryClass::Ordinary)
        }
        fn read_node(
            &self,
            id: &str,
            max: usize,
        ) -> std::result::Result<Option<Self::Node>, String> {
            MerkleNodeReader::read_node(&self.pages, id, max)
        }
    }
    impl ValueNodeReader for FaultSource {
        fn read_node(
            &self,
            id: &[u8; 32],
            max: usize,
            memory: &MemoryBudget,
            class: MemoryClass,
        ) -> std::result::Result<Arc<ReservedValue<Vec<u8>>>, ValueTreeError> {
            if *id == self.target && self.armed.load(Ordering::SeqCst) {
                self.used.store(memory.used(), Ordering::SeqCst);
                assert!(!self.panic, "partial DTO source panic");
                return Err(ValueTreeError::Invalid("partial DTO source failure"));
            }
            ValueNodeReader::read_node(&self.pages, id, max, memory, class)
        }
    }
    for panic in [false, true] {
        let mut values = effects(2, 1 << 20).into_iter();
        let inflight = BTreeMap::from([
            ("a".into(), values.next().unwrap()),
            ("b".into(), values.next().unwrap()),
        ]);
        let data = Data::new(&VecDeque::new(), &inflight, &BTreeMap::new());
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&data.memory, &mut io, work(), 1_000_000, || false).unwrap();
        let mut selected = SnapshotOrder::new(data.view.roots(), &data.source, &mut ctx).unwrap();
        let mut target = None;
        let mut index = 0;
        selected
            .order(OrderKind::Inflight)
            .inorder(|_, node| {
                if index == 1 {
                    target = Some(node.payload);
                }
                index += 1;
                Ok(())
            })
            .unwrap();
        selected.finish().unwrap();
        assert_eq!(index, 2);
        let armed = Arc::new(AtomicBool::new(false));
        let used = Arc::new(AtomicUsize::new(0));
        let fee = data.memory.reserve(1024, MemoryClass::Ordinary).unwrap();
        let source = Arc::new(FaultSource {
            pages: data.source.clone(),
            target: target.unwrap(),
            armed: armed.clone(),
            used: used.clone(),
            panic,
            _fee: fee,
        });
        let fee = data.memory.reserve(8192, MemoryClass::Ordinary).unwrap();
        let roots = Arc::new(fee.retain(data.view.roots().clone()));
        let view = SnapshotView::new_bounded(roots, source, &mut ctx).unwrap();
        let baseline = data.memory.used();
        armed.store(true, Ordering::SeqCst);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            view.indexed_effect_snapshot(&mut ctx, 64 << 20)
        }));
        if panic {
            assert_effects_output_err(&result, "result");
        } else {
            assert_effects_output_err(&result.unwrap(), "result.unwrap()");
        }
        // This CID is the second payload's ValueRoot, not its State anchor.
        // Only the second visitor reads it; the first visitor has inserted its
        // complete typed body. No raw buffer for the second body exists yet.
        // The audited fixed prefix/cache/State metadata is below 256KiB beyond
        // the explicit PHASE and map admission; 1MiB excess proves owned data.
        let fixed = PHASE_BYTES
            + size_of::<IndexedEffectSnapshot>()
            + action_reader::tree_charge::<String, EffectIntent>(2).unwrap()
            + 256 * 1024;
        assert!(used.load(Ordering::SeqCst) > baseline + fixed);
        assert!(ctx.is_poisoned());
        assert_eq!(data.memory.used(), baseline);
    }
}

#[test]
fn state_workspace_phase_preserves_existing_and_retires_new_on_all_exits() {
    use std::sync::atomic::Ordering;
    for root_api in [false, true] {
        for existing in [false, true] {
            for mode in 0..3 {
                let mut data = Data::new(&VecDeque::new(), &BTreeMap::new(), &BTreeMap::new());
                if mode == 1 {
                    data.corrupt(
                        if root_api {
                            OrderKind::Links.key(None)
                        } else {
                            owner_bootstrap::SCHEMA.to_vec()
                        },
                        &serde_json::json!({"version":"x".repeat(300)}),
                    );
                }
                let armed = std::cell::Cell::new(false);
                let hit = std::cell::Cell::new(false);
                let first_read = std::cell::Cell::new(usize::MAX);
                let cancel = || {
                    if mode == 2
                        && armed.get()
                        && data.source.reads.load(Ordering::SeqCst) > first_read.get()
                    {
                        hit.set(true);
                        panic!("State workspace phase unwind after real source read");
                    }
                    false
                };
                let mut io = quota();
                let mut ctx =
                    ControlPageContext::new(&data.memory, &mut io, work(), 100_000, cancel)
                        .unwrap();
                ctx.qualify_owned_control_allocations().unwrap();
                if existing {
                    let before = data.memory.used();
                    reader::lookup(
                        data.view.roots().state_root(StateNamespaceV1::Effects),
                        &data.source,
                        &key(ControlFamilyV1::PendingEffects, None),
                        &mut ctx,
                    )
                    .unwrap()
                    .unwrap();
                    assert_eq!(
                        data.memory.used(),
                        before + 64 * 1024,
                        "warm through the actual State reader"
                    );
                }
                let baseline = data.memory.used();
                first_read.set(data.source.reads.load(Ordering::SeqCst));
                armed.set(true);
                let result =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<()> {
                        if root_api {
                            let revocation = CapabilityRevocationState::default();
                            let g = BTreeMap::new();
                            let c = BTreeMap::new();
                            let b = BTreeMap::new();
                            let n = BTreeMap::new();
                            let r = BTreeMap::new();
                            let l = BTreeMap::new();
                            data.view.effect_authorization_root_data(
                                &AuthorizationRootCommitmentView {
                                    grants: &g,
                                    revocation: &revocation,
                                    invocation_contexts: &c,
                                    budget_accounts: &b,
                                    nonce_records: &n,
                                    receipts: &r,
                                    effect_receipt_links: &l,
                                },
                                &mut ctx,
                                1 << 20,
                            )?;
                        } else {
                            let out = data.view.indexed_effect_snapshot(&mut ctx, 1 << 20)?;
                            assert_eq!(data.memory.used(), baseline + out.fee.bytes());
                            drop(out);
                        }
                        Ok(())
                    }));
                match mode {
                    0 => {
                        result.unwrap().unwrap();
                        assert!(!ctx.is_poisoned());
                    }
                    1 => {
                        assert!(matches!(
                            result.unwrap(),
                            Err(ControlPageError::Invalid("Effects snapshot metadata codec"))
                        ));
                        assert!(ctx.is_poisoned());
                    }
                    _ => {
                        assert!(hit.get());
                        assert_effects_output_err(&result, "result");
                        assert!(ctx.is_poisoned());
                    }
                }
                assert_eq!(
                    data.memory.used(),
                    baseline,
                    "api={root_api}, existing={existing}, mode={mode}"
                );
                drop(ctx);
                let memory = data.memory.clone();
                drop(data);
                assert_eq!(memory.used(), 0);
            }
        }
    }
}

fn assert_effects_output_err<T, E: std::fmt::Debug>(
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
