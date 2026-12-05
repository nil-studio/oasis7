//! Public SnapshotView admission banks; no decoder progress hooks.
use super::*;
use oasis7_agent_api::world_action::*;
use std::{cell::Cell, collections::BTreeSet, io::Write, mem::size_of};

const LIMIT: usize = 64 << 20;
fn envelope(action: Action) -> ActionEnvelope {
    ActionEnvelope {
        id: 1,
        action,
        governance_authorization: None,
        committed_recipe_origin: None,
    }
}
fn built(records: VecDeque<ActionEnvelope>, memory: &MemoryBudget) -> SnapshotView<Source> {
    let source = Source {
        memory: memory.clone(),
        nodes: Default::default(),
        reads: Default::default(),
    };
    let parent = ExecutionParent {
        roots: RootSetV1::empty("budget-banks".into(), [9; 32]).unwrap(),
        commit: [4; 32],
        authority: AuthorityBinding {
            token: [5; 32],
            epoch: 7,
        },
    };
    let live = parent.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent,
        [6; 32],
        &source,
        memory,
        TransactionLimits {
            max_reads: 128,
            max_writes: 64,
            max_facts: 8,
            max_pending_node_bytes: 16 << 20,
        },
    )
    .unwrap();
    let mut sink = source.clone();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(memory, &mut quota, work(), 100_000, || false).unwrap();
    capture_pending_actions(&mut tx, &source, &mut sink, &mut ctx, &records).unwrap();
    let guard = tx.guard();
    let sealed = tx.seal(&guard, &live, 1).unwrap();
    for node in &sealed.new_nodes {
        let value = memory
            .reserve(node.bytes.len(), MemoryClass::Ordinary)
            .unwrap()
            .retain(node.bytes.clone());
        sink.put_node(
            *blake3::Hash::from_hex(&node.digest).unwrap().as_bytes(),
            value,
        )
        .unwrap();
    }
    SnapshotView::new(Arc::new(sealed.record.after.clone()), Arc::new(source)).unwrap()
}
fn observation() -> ActionEnvelope {
    envelope(Action::EmitObservation {
        observation: Observation {
            time: 3,
            agent_id: "a".into(),
            pos: GeoPos::new(1, 2, 3),
            visibility_range_cm: 5,
            visible_agents: (0..200)
                .map(|n| ObservedAgent {
                    agent_id: "x".repeat(512),
                    pos: GeoPos::new(n, 0, 0),
                    distance_cm: n,
                })
                .collect(),
        },
    })
}
struct Count(usize);
impl Write for Count {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 = self.0.checked_add(bytes.len()).unwrap();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
pub(super) fn cancellation_after_a_real_owned_string_drops_the_partial_typed_value() {
    if std::env::var_os("OASIS7_EXPECT_UNSUPPORTED_JSON_LAYOUT").is_some() {
        return;
    }
    let memory = MemoryBudget::new(LIMIT, 0).unwrap();
    let view = built(VecDeque::from([observation()]), &memory);
    let mut quota = io();
    let mut reader = ControlPageContext::new(&memory, &mut quota, work(), 100, || false).unwrap();
    let page = view
        .read_control_page(ControlFamilyV1::PendingActions, 0, &mut reader)
        .unwrap();
    let mut raw = Count(0);
    view.stream_control_record(&page, 0, &mut reader, &mut raw)
        .unwrap();
    drop(reader);
    let idle: Vec<_> = view
        .source()
        .nodes
        .lock()
        .unwrap()
        .iter()
        .map(|(id, value)| (*id, Arc::strong_count(value)))
        .collect();
    let threshold = Cell::new(usize::MAX);
    let hit = Cell::new(false);
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 100, || {
        let nodes = view.source().nodes.lock().unwrap();
        let idle_now = idle
            .iter()
            .all(|(id, count)| Arc::strong_count(&nodes[id]) == *count);
        let used = memory.used();
        if idle_now && threshold.get().checked_add(512) == Some(used) {
            // String::read has no cancellation callback between pay, reserve,
            // push_str and return. The next GeoPos check observes a constructed
            // String while the containing ObservedAgent/Vec is still partial.
            assert_eq!(used, threshold.get() + 512);
            hit.set(true);
            true
        } else {
            false
        }
    })
    .unwrap();
    let baseline = memory.used();
    // read_range checks cancellation before borrowing its first node. Arc idle
    // alone cannot exclude that workspace; match the exact smaller typed total.
    assert!(
        size_of::<ActionEnvelope>() + 1 + 200 * size_of::<ObservedAgent>() + 512
            < oasis7_formal_protocol::incremental_value::VALUE_READ_WORKSPACE_BYTES
    );
    // Also exclude a hypothetical workspace-only idle callback before the raw
    // buffer reservation, independently of the raw+workspace phase above.
    assert_ne!(
        raw.0 + size_of::<ActionEnvelope>() + 1 + 200 * size_of::<ObservedAgent>() + 512,
        oasis7_formal_protocol::incremental_value::VALUE_READ_WORKSPACE_BYTES,
    );
    threshold
        .set(baseline + raw.0 + size_of::<ActionEnvelope>() + 1 + 200 * size_of::<ObservedAgent>());
    let result = view.read_action_original(&page, 0, 1 << 20, &mut ctx);
    assert!(matches!(
        result,
        Err(ControlPageError::Value(ValueTreeError::Cancelled))
    ));
    assert!(hit.get(), "must reach the first constructed typed child");
    assert!(ctx.is_poisoned());
    assert_eq!(memory.used(), baseline);
    drop(ctx);
    drop(page);
    drop(view);
    assert_eq!(memory.used(), 0);
}
pub(super) fn complete_public_operation_has_an_exact_n_and_n_minus_one_admission_boundary() {
    if std::env::var_os("OASIS7_EXPECT_UNSUPPORTED_JSON_LAYOUT").is_some() {
        return;
    }
    let memory = MemoryBudget::new(LIMIT, 0).unwrap();
    let wanted = observation();
    let view = built(VecDeque::from([wanted.clone()]), &memory);
    let mut quota = io();
    let mut reader = ControlPageContext::new(&memory, &mut quota, work(), 100, || false).unwrap();
    let page = view
        .read_control_page(ControlFamilyV1::PendingActions, 0, &mut reader)
        .unwrap();
    drop(reader);
    let baseline = memory.used();
    let attempt = |room: usize| {
        let mut quota = io();
        let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 100, || false).unwrap();
        let before = memory.used();
        let blocker = memory
            .reserve(LIMIT - before - room, MemoryClass::Ordinary)
            .unwrap();
        let blocked = memory.used();
        let result = view.read_action_original(&page, 0, 1 << 20, &mut ctx);
        let ok = match result {
            Ok(value) => {
                assert_eq!(&*value, &wanted);
                drop(value);
                true
            }
            Err(error) => {
                assert!(
                    matches!(
                        error,
                        ControlPageError::Value(ValueTreeError::Memory(_))
                            | ControlPageError::Execution(
                                oasis7_formal_protocol::incremental_execution::ExecutionError::Memory(_)
                            )
                            | ControlPageError::Canonical(
                                oasis7_wasm_abi::CanonicalCborStreamError::ResourceLimited(
                                    "control canonical memory"
                                )
                            )
                    ),
                    "{error:?}"
                );
                assert!(ctx.is_poisoned());
                false
            }
        };
        assert_eq!(
            memory.used(),
            blocked,
            "all output/partial/raw charges released with blocker live"
        );
        drop(blocker);
        assert_eq!(memory.used(), before);
        drop(ctx);
        assert_eq!(memory.used(), baseline);
        ok
    };
    let mut low = 0;
    let mut high = 8 << 20;
    assert!(!attempt(low));
    assert!(attempt(high));
    while high - low > 1 {
        let middle = low + (high - low) / 2;
        if attempt(middle) {
            high = middle;
        } else {
            low = middle;
        }
    }
    // This is the complete operation's admission boundary, not a proof that
    // every individual allocator request has independently been exercised.
    assert_eq!(low + 1, high);
    assert!(attempt(high));
    assert!(!attempt(high - 1));
    drop(page);
    drop(view);
    assert_eq!(memory.used(), 0);
}
pub(super) fn nonempty_string_set_splits_and_derived_enum_order_survive_the_public_reader() {
    if std::env::var_os("OASIS7_EXPECT_UNSUPPORTED_JSON_LAYOUT").is_some() {
        return;
    }
    let string_set: BTreeSet<_> = (0..100)
        .map(|n| format!("{}-{n:03}", "shared-prefix".repeat(40)))
        .collect();
    assert_eq!(string_set.len(), 100); // More than a single 11-key BTree node.
    let evidence = EmergencyEvidenceV1 {
        region_id: "region".into(),
        region_budget_lineage: "budget".into(),
        source_ref: "source".into(),
        observations: vec![EmergencyObservationV1 {
            window_start: 1,
            world_root: "root".into(),
            obligation_ids: string_set,
            normal_coverage: BTreeMap::new(),
        }],
    };
    let scopes = [
        OrganizationEstateRightV1::Preserve,
        OrganizationEstateRightV1::ReturnTrust,
        OrganizationEstateRightV1::DistributeResidual,
        OrganizationEstateRightV1::FinalizeCase,
        OrganizationEstateRightV1::AdvanceCase,
    ]
    .into_iter()
    .map(|right| OrganizationEstateScopeV1 {
        object_id: "same-object".into(),
        right,
    })
    .collect();
    let commands = [
        WorldRuleCommandV1::EmergencySupply {
            command: EmergencySupplyCommandV1::PublishEvidence {
                proposal_key: "proposal".into(),
                evidence,
            },
        },
        // This exercises the derived enum-key ordering, not another split claim.
        WorldRuleCommandV1::GrantOrganizationScope {
            case_id: "case".into(),
            expected_revision: 1,
            proposal_key: "proposal".into(),
            delegate_id: "delegate".into(),
            scopes,
            expires_at: 10,
            replace_grant_id: None,
        },
    ];
    let records: VecDeque<_> = commands
        .into_iter()
        .map(|command| {
            envelope(Action::WorldRule {
                actor_id: "actor".into(),
                request_id: "request".into(),
                command,
            })
        })
        .collect();
    let memory = MemoryBudget::new(LIMIT, 0).unwrap();
    let view = built(records.clone(), &memory);
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 100, || false).unwrap();
    let page = view
        .read_control_page(ControlFamilyV1::PendingActions, 0, &mut ctx)
        .unwrap();
    for (slot, wanted) in records.iter().enumerate() {
        let before = memory.used();
        let value = view
            .read_action_original(&page, slot, 1 << 20, &mut ctx)
            .unwrap();
        assert_eq!(&*value, wanted);
        assert_eq!(
            oasis7_wasm_abi::encode_canonical_cbor(&*value).unwrap(),
            oasis7_wasm_abi::encode_canonical_cbor(wanted).unwrap()
        );
        drop(value);
        assert_eq!(memory.used(), before);
    }
    drop(page);
    drop(ctx);
    drop(view);
    assert_eq!(memory.used(), 0);
}
