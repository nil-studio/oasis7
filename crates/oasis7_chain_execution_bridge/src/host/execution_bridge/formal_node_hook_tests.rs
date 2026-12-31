use super::*;
#[path = "formal_node_hook_governance_tests.rs"]
mod governance_tests;

const WORLD_ID: &str = "formal-node-hook-fixture";

#[derive(Clone)]
struct FakeWriter {
    world: World,
    committed_cut: Option<(World, VerifiedFormalReadAnchorV1)>,
    head: CurrentHeadEvidence,
    head_error: Option<String>,
    next_head: Option<CurrentHeadEvidence>,
    pending: Option<NodeLocalExecutionContinuation>,
    prepared: usize,
    resumed: usize,
    read_spare: usize,
    resume_charge: Option<(MemoryBudget, usize, usize)>,
    successor_predecessors: Vec<String>,
    proof_record_id: Option<String>,
}

impl FormalNodeWriter for FakeWriter {
    fn committed_read_cut(&self) -> Result<(World, VerifiedFormalReadAnchorV1), String> {
        self.committed_cut
            .clone()
            .ok_or("formal writer does not expose a verified committed read cut".into())
    }
    fn world(&self) -> &World {
        &self.world
    }

    fn world_id(&self) -> &str {
        WORLD_ID
    }

    fn current_head_evidence(&self) -> Result<CurrentHeadEvidence, String> {
        if let Some(error) = &self.head_error {
            return Err(error.clone());
        }
        Ok(self.head.clone())
    }

    fn pending_continuation(&self) -> Result<Option<NodeLocalExecutionContinuation>, String> {
        let mut pending = self.pending.clone();
        if let Some(original) = &mut pending {
            original
                .context
                .committed_actions
                .reserve_exact(self.read_spare);
        }
        Ok(pending)
    }

    fn read_receipt(
        &self,
        budget: Option<&MemoryBudget>,
    ) -> Result<Option<NodeLocalExecutionContinuation>, String> {
        if let Some((pool, bytes, _)) = &self.resume_charge {
            let admitted = budget.expect("shared receipt pool");
            assert!(pool.same_pool(admitted));
            assert_eq!(admitted.used(), *bytes);
        }
        self.pending_continuation()
    }

    fn prepare(&mut self, continuation: &NodeLocalExecutionContinuation) -> Result<(), String> {
        if self
            .pending
            .as_ref()
            .is_some_and(|pending| pending != continuation)
        {
            return Err("fake writer refuses a successor".into());
        }
        self.prepared += 1;
        self.pending = Some(continuation.clone());
        Ok(())
    }

    fn prepare_successor(
        &mut self,
        continuation: &NodeLocalExecutionContinuation,
        exact_terminal_record_id: &str,
    ) -> Result<(), String> {
        let original = self
            .pending
            .as_ref()
            .ok_or("fake writer has no terminal to replace")?;
        let evidence = match &self.head {
            CurrentHeadEvidence::Execution(evidence) => evidence,
            CurrentHeadEvidence::InitialActivation(_) => {
                return Err("fake writer has no qualified terminal".into());
            }
        };
        if original.context.height >= continuation.context.height
            || evidence.formal_record_id != exact_terminal_record_id
            || matches!(result_for_continuation(original, evidence), Err(ref err) if !err.is_empty())
        {
            return Err("fake writer refuses unrelated terminal replacement".into());
        }
        self.successor_predecessors
            .push(exact_terminal_record_id.to_string());
        self.prepared += 1;
        self.pending = Some(continuation.clone());
        Ok(())
    }

    fn resume_original(&mut self) -> Result<String, String> {
        let pending = self
            .pending
            .as_ref()
            .ok_or("fake writer has no original continuation")?;
        if let Some((budget, _, expected)) = &self.resume_charge {
            assert_eq!(budget.used(), *expected);
        }
        self.resumed += 1;
        let default_record_id = match &self.next_head {
            Some(CurrentHeadEvidence::Execution(evidence)) => evidence.formal_record_id.clone(),
            _ => match &self.head {
                CurrentHeadEvidence::Execution(evidence) => evidence.formal_record_id.clone(),
                CurrentHeadEvidence::InitialActivation(_) => {
                    return Err("fake writer has no qualified execution result".into());
                }
            },
        };
        if pending.context.height == 0 {
            return Err("fake writer received invalid height".into());
        }
        if let Some(next_head) = self.next_head.take() {
            self.head = next_head;
        }
        Ok(self.proof_record_id.take().unwrap_or(default_record_id))
    }

    fn committed_execution(&self) -> Result<CommittedExecutionEvidence, String> {
        match &self.head {
            CurrentHeadEvidence::Execution(evidence) => Ok(evidence.as_ref().clone()),
            CurrentHeadEvidence::InitialActivation(_) => {
                Err("fake writer has no committed execution".into())
            }
        }
    }
}

fn snapshot_root(world: &World) -> String {
    blake3_hex(&to_cbor(world.snapshot()).expect("encode world snapshot"))
}

#[expect(
    clippy::too_many_arguments,
    reason = "the test builds one exact execution receipt from independently varied fields"
)]
fn execution_evidence(
    world: &World,
    height: u64,
    node_hash: &str,
    execution_hash: &str,
    formal_record_id: &str,
    previous_node_hash: Option<&str>,
    action_root: &str,
    schema_version: u32,
) -> CurrentHeadEvidence {
    let root = snapshot_root(world);
    let mut result = ExecutionBridgeRecord::new_v3(
        WORLD_ID.to_string(),
        height,
        Some(node_hash.to_string()),
        previous_node_hash.map(ToOwned::to_owned),
        "node-a".to_string(),
        action_root.to_string(),
        execution_hash.to_string(),
        root.clone(),
        0,
        "cas:snapshot".to_string(),
        "cas:journal".to_string(),
        None,
        None,
        1,
    );
    result.schema_version = schema_version;
    CurrentHeadEvidence::Execution(Box::new(CommittedExecutionEvidence {
        world_id: WORLD_ID.to_string(),
        canonical_after_state_root: root.clone(),
        world_snapshot_root: root,
        formal_record_id: formal_record_id.to_string(),
        result,
    }))
}

fn initial_activation_evidence(bootstrap: NodeExecutionBootstrap) -> CurrentHeadEvidence {
    CurrentHeadEvidence::InitialActivation(bootstrap)
}

fn world_at_tick(tick: u64) -> World {
    let mut world = oasis7_runtime_world_host::world::new();
    for _ in 0..tick {
        world.step().expect("advance fixture World time");
    }
    world
}

fn initial_bootstrap(world: &World) -> NodeExecutionBootstrap {
    NodeExecutionBootstrap {
        height: world.state().time,
        consensus_block_hash: "signed-initial-node-hash".to_string(),
        execution_block_hash: "signed-initial-execution-hash".to_string(),
        execution_state_root: snapshot_root(world),
    }
}

fn context(height: u64, node_hash: &str) -> NodeExecutionCommitContext {
    NodeExecutionCommitContext {
        world_id: WORLD_ID.to_string(),
        node_id: "node-a".to_string(),
        proposer_id: "node-a".to_string(),
        height,
        slot: height + 10,
        epoch: 1,
        node_block_hash: node_hash.to_string(),
        action_root: oasis7_node::compute_consensus_action_root(&[])
            .expect("compute empty action root"),
        committed_actions: Vec::new(),
        committed_at_unix_ms: 1,
    }
}

fn continuation(
    world: &World,
    predecessor_height: u64,
    predecessor_node_hash: &str,
    predecessor_execution_hash: &str,
) -> NodeLocalExecutionContinuation {
    let height = predecessor_height + 1;
    NodeLocalExecutionContinuation {
        schema_version: 1,
        context: context(height, &format!("node-h{height}")),
        predecessor_committed_height: predecessor_height,
        predecessor_node_block_hash: Some(predecessor_node_hash.to_string()),
        predecessor_execution_height: predecessor_height,
        predecessor_execution_block_hash: Some(predecessor_execution_hash.to_string()),
        predecessor_execution_state_root: Some(snapshot_root(world)),
        next_height: height,
        next_slot: height + 10,
        reserved_action_bytes: 0,
        approved_stake: 1,
        rejected_stake: 0,
        required_stake: 1,
        total_stake: 1,
    }
}

fn writer(
    world: World,
    head: CurrentHeadEvidence,
    pending: Option<NodeLocalExecutionContinuation>,
) -> FakeWriter {
    FakeWriter {
        world,
        committed_cut: None,
        head,
        head_error: None,
        next_head: None,
        pending,
        prepared: 0,
        resumed: 0,
        read_spare: 0,
        resume_charge: None,
        successor_predecessors: Vec::new(),
        proof_record_id: None,
    }
}

#[test]
fn bootstrap_uses_node_result_hashes_instead_of_formal_record_id() {
    let world = oasis7_runtime_world_host::world::new();
    let head = execution_evidence(
        &world,
        5,
        "node-h5",
        "execution-h5",
        "formal-canonical-record-9001",
        Some("node-h4"),
        &context(5, "node-h5").action_root,
        EXECUTION_BRIDGE_RECORD_SCHEMA_V3,
    );
    let hook = FormalNodeHook::new(writer(world, head, None)).expect("valid execution head");
    let bootstrap = hook.bootstrap().expect("bootstrap from result artifact");
    assert_eq!(bootstrap.height, 5);
    assert_eq!(bootstrap.consensus_block_hash, "node-h5");
    assert_eq!(bootstrap.execution_block_hash, "execution-h5");
    assert_ne!(
        bootstrap.execution_block_hash,
        "formal-canonical-record-9001"
    );
}

#[test]
fn initial_activation_uses_typed_bootstrap_and_rejects_missing_or_tampered_evidence() {
    let world = world_at_tick(1);
    let bootstrap = initial_bootstrap(&world);
    let hook = FormalNodeHook::new(writer(
        world.clone(),
        initial_activation_evidence(bootstrap.clone()),
        None,
    ))
    .expect("typed bootstrap returned by verified writer closure");
    assert_eq!(hook.bootstrap().unwrap(), bootstrap);

    let mut missing = writer(
        world.clone(),
        initial_activation_evidence(bootstrap.clone()),
        None,
    );
    missing.head_error = Some("signed InitialInput bootstrap closure unavailable".into());
    assert!(
        FormalNodeHook::new(missing)
            .expect_err_msg("missing head evidence must fail")
            .contains("signed InitialInput bootstrap closure unavailable")
    );

    let mut wrong_height = initial_bootstrap(&world);
    wrong_height.height += 1;
    assert!(
        !FormalNodeHook::new(writer(
            world.clone(),
            initial_activation_evidence(wrong_height),
            None,
        ))
        .expect_err_msg("wrong initial height must fail")
        .is_empty()
    );

    let mut wrong_root = initial_bootstrap(&world);
    wrong_root.execution_state_root = "not-the-world-root".to_string();
    assert!(
        !FormalNodeHook::new(writer(
            world.clone(),
            initial_activation_evidence(wrong_root),
            None,
        ))
        .expect_err_msg("wrong initial execution_state_root must fail")
        .is_empty()
    );
}

#[test]
fn pending_zero_predecessor_requires_verified_genesis_read_cut() {
    let world = oasis7_runtime_world_host::world::new();
    let zero_height = continuation(&world, 0, "node-genesis", "execution-genesis");
    let error = match FormalNodeHook::new(writer(
        world.clone(),
        initial_activation_evidence(initial_bootstrap(&world)),
        Some(zero_height),
    )) {
        Err(error) => error,
        Ok(_) => panic!("raw InitialActivation bootstrap cannot authorize predecessor zero"),
    };
    assert!(error.contains("does not expose a verified committed read cut"));
}

#[test]
fn terminal_pending_bootstraps_from_original_predecessor_not_published_result() {
    let world = oasis7_runtime_world_host::world::new();
    let action_root = context(8, "node-h8").action_root;
    let current_head = execution_evidence(
        &world,
        8,
        "node-h8",
        "execution-h8",
        "formal-record-8",
        Some("node-h7"),
        &action_root,
        EXECUTION_BRIDGE_RECORD_SCHEMA_V3,
    );
    let pending = continuation(&world, 7, "node-h7", "execution-h7");
    let hook = FormalNodeHook::new(writer(world, current_head, Some(pending)))
        .expect("restore from exact original predecessor");
    let bootstrap = hook.bootstrap().expect("pending predecessor boundary");
    assert_eq!(bootstrap.height, 7);
    assert_eq!(bootstrap.consensus_block_hash, "node-h7");
    assert_eq!(bootstrap.execution_block_hash, "execution-h7");
}

#[cfg(unix)]
#[test]
fn original_pending_is_retired_only_for_real_successful_frozen_actions() {
    use crate::formal_live_original_pending_producer::{
        OriginalPendingOwnerV1, OriginalPendingProducerV1,
    };
    use oasis7_distfs::controlled_authority::LocalRequestIdentity;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::{Arc, Mutex};

    let root = std::env::temp_dir().join(format!(
        "o7-frozen-hook-{}-{}",
        std::process::id(),
        blake3::hash(format!("{:?}", std::thread::current().id()).as_bytes()).to_hex()
    ));
    std::fs::create_dir(&root).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let owner = OriginalPendingOwnerV1 {
        authority_id: "frozen-test-authority".into(),
        operation_id: "original-operation".into(),
        request_digest: "original-request".into(),
        config_digest: "original-config".into(),
        incarnation: "owner-incarnation".into(),
    };
    let tracker = Arc::new(Mutex::new(
        OriginalPendingProducerV1::open(&root, owner).unwrap(),
    ));
    let identity = |id: &str| LocalRequestIdentity {
        verified_subject: "verified-owner".into(),
        operation_domain: "signed-world-submit".into(),
        nonce_scope: "signed-original-nonce".into(),
        request_id: id.into(),
    };
    {
        let mut pending = tracker.lock().unwrap();
        pending
            .note_enqueued_with_action(identity("a"), vec![5, 7], vec![12, 13])
            .unwrap();
        pending
            .note_enqueued_with_action(identity("b"), vec![9, 11], vec![14, 15])
            .unwrap();
    }

    let world = oasis7_runtime_world_host::world::new();
    let predecessor_root = context(5, "node-h5").action_root;
    let head = execution_evidence(
        &world,
        5,
        "node-h5",
        "execution-h5",
        "formal-record-5",
        Some("node-h4"),
        &predecessor_root,
        EXECUTION_BRIDGE_RECORD_SCHEMA_V3,
    );
    let mut hook = FormalNodeHook::new(writer(world.clone(), head, None))
        .unwrap()
        .with_original_pending_producer(Arc::clone(&tracker));
    let mut c = continuation(&world, 5, "node-h5", "execution-h5");
    let admitted =
        oasis7_node::NodeConsensusAction::from_payload(8, "verified-owner", vec![12, 13]).unwrap();
    c.context.committed_actions.push(admitted);
    c.context.action_root =
        oasis7_node::compute_consensus_action_root(&c.context.committed_actions).unwrap();
    c.reserved_action_bytes = 2;
    hook.prepare_local_continuation(&c)
        .expect("actual writer prepared and froze original continuation");
    assert_eq!(hook.writer.prepared, 1);
    assert_eq!(hook.writer.resumed, 0);
    // Only the exact Node payload retires from the original handoff. This
    // deliberately is a fake-writer unit, NOT independent P/R fault evidence.
    let pin = tracker.lock().unwrap().begin_freeze(&root).unwrap();
    assert_eq!(pin.count, 1);
    assert!(
        !hook
            .prepare_local_continuation(&c)
            .expect_err_msg("frozen arm must block prepare_local_continuation")
            .is_empty()
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn prepare_is_durable_before_execution_and_successor_cannot_replace_pending() {
    let world = oasis7_runtime_world_host::world::new();
    let action_root = context(5, "node-h5").action_root;
    let head = execution_evidence(
        &world,
        5,
        "node-h5",
        "execution-h5",
        "formal-record-5",
        Some("node-h4"),
        &action_root,
        EXECUTION_BRIDGE_RECORD_SCHEMA_V3,
    );
    let mut hook = FormalNodeHook::new(writer(world.clone(), head, None)).expect("valid head");
    let original = continuation(&world, 5, "node-h5", "execution-h5");
    hook.prepare_local_continuation(&original)
        .expect("persist original Frozen request");
    assert_eq!(hook.writer.prepared, 1);
    assert_eq!(hook.writer.resumed, 0, "prepare must not execute the World");
    assert_eq!(
        hook.pending_local_continuation().unwrap(),
        Some(original.clone())
    );

    let successor = continuation(&world, 5, "node-h5", "execution-h5");
    let mut successor = successor;
    successor.context.node_block_hash = "node-successor".to_string();
    assert!(
        hook.prepare_local_continuation(&successor)
            .expect_err_msg("conflicting successor must fail")
            .contains("formal original continuation has priority")
    );
    assert_eq!(hook.pending_local_continuation().unwrap(), Some(original));
    assert_eq!(hook.writer.prepared, 1);
    assert_eq!(hook.writer.resumed, 0);
}

#[test]
fn completion_keeps_terminal_until_exact_successor_replaces_it() {
    let world = oasis7_runtime_world_host::world::new();
    let action_root = context(5, "node-h5").action_root;
    let predecessor = execution_evidence(
        &world,
        5,
        "node-h5",
        "execution-h5",
        "formal-record-5",
        Some("node-h4"),
        &action_root,
        EXECUTION_BRIDGE_RECORD_SCHEMA_V3,
    );
    let committed = execution_evidence(
        &world,
        6,
        "node-h6",
        "execution-h6-actual",
        "formal-record-6",
        Some("node-h5"),
        &context(6, "node-h6").action_root,
        EXECUTION_BRIDGE_RECORD_SCHEMA_V3,
    );
    let mut fake = writer(world.clone(), predecessor, None);
    fake.next_head = Some(committed);
    let mut hook = FormalNodeHook::new(fake).expect("valid predecessor");
    let original = continuation(&world, 5, "node-h5", "execution-h5");
    hook.prepare_local_continuation(&original).unwrap();

    assert_eq!(
        hook.on_commit(original.context.clone()),
        Err("formal Node execution requires the exact prepared local continuation".into())
    );
    assert_eq!(
        hook.on_commit_with_expected(original.context.clone(), Some("peer-hash"), None),
        Err("formal Node execution rejects network-supplied expected continuation".into())
    );
    assert_eq!(
        hook.on_commit_with_expected(original.context.clone(), None, Some("peer-root")),
        Err("formal Node execution rejects network-supplied expected continuation".into())
    );
    assert_eq!(hook.writer.resumed, 0);

    let outcome = hook
        .on_commit_outcome_with_expected(original.context.clone(), None, None)
        .expect("resume exact decision to dual-qualified result");
    let NodeExecutionCommitOutcome::Applied(result) = outcome else {
        panic!("a qualified original result must be Applied");
    };
    assert_eq!(result.execution_height, 6);
    assert_eq!(result.execution_block_hash, "execution-h6-actual");
    assert_eq!(hook.writer.resumed, 1);

    let mut successor_context = original.context.clone();
    successor_context.height += 1;
    assert_eq!(
        hook.complete_local_continuation(&successor_context),
        Err("formal completion context differs from original pending Node decision".into())
    );
    assert!(hook.writer.successor_predecessors.is_empty());
    hook.complete_local_continuation(&original.context)
        .expect("mark only exact terminal context consumed in memory");
    assert_eq!(
        hook.writer.pending.as_ref(),
        Some(&original),
        "completion must keep the durable terminal for restart replay"
    );
    assert!(hook.pending_local_continuation().unwrap().is_none());
    let mut restarted = FormalNodeHook::new(hook.writer.clone())
        .expect("a restart must initialize from the persisted terminal receipt");
    assert_eq!(
        restarted.pending_local_continuation().unwrap(),
        Some(original.clone())
    );
    assert_eq!(restarted.bootstrap().unwrap().height, 5);

    let next = continuation(&world, 6, "node-h6", "execution-h6-actual");
    hook.prepare_local_continuation(&next)
        .expect("atomically replace consumed terminal with the exact successor");
    assert_eq!(hook.writer.successor_predecessors, ["formal-record-6"]);
    assert_eq!(hook.pending_local_continuation().unwrap(), Some(next));
}

#[test]
fn proof_head_record_mismatch_never_returns_applied_or_clears_pending() {
    let world = oasis7_runtime_world_host::world::new();
    let action_root = context(5, "node-h5").action_root;
    let predecessor = execution_evidence(
        &world,
        5,
        "node-h5",
        "execution-h5",
        "formal-record-5",
        Some("node-h4"),
        &action_root,
        EXECUTION_BRIDGE_RECORD_SCHEMA_V3,
    );
    let committed = execution_evidence(
        &world,
        6,
        "node-h6",
        "execution-h6",
        "formal-record-6",
        Some("node-h5"),
        &context(6, "node-h6").action_root,
        EXECUTION_BRIDGE_RECORD_SCHEMA_V3,
    );
    let mut fake = writer(world.clone(), predecessor, None);
    fake.next_head = Some(committed);
    fake.proof_record_id = Some("different-formal-record".to_string());
    let mut hook = FormalNodeHook::new(fake).expect("valid predecessor");
    let original = continuation(&world, 5, "node-h5", "execution-h5");
    hook.prepare_local_continuation(&original).unwrap();

    let error = hook
        .on_commit_outcome_with_expected(original.context.clone(), None, None)
        .expect_err("proof must identify the exact qualified publication");
    assert!(error.contains("proof and qualified publication head differ"));
    assert_eq!(hook.writer.resumed, 1);
    assert_eq!(hook.pending_local_continuation().unwrap(), Some(original));
    assert!(hook.writer.successor_predecessors.is_empty());
}

#[test]
fn execution_bootstrap_rejects_non_v3_or_world_root_mismatch() {
    let world = oasis7_runtime_world_host::world::new();
    let action_root = context(5, "node-h5").action_root;
    let old_schema = execution_evidence(
        &world,
        5,
        "node-h5",
        "execution-h5",
        "formal-record-5",
        Some("node-h4"),
        &action_root,
        super::super::EXECUTION_BRIDGE_RECORD_SCHEMA_V2,
    );
    assert!(
        !FormalNodeHook::new(writer(world.clone(), old_schema, None))
            .expect_err_msg("old bridge record schema must fail")
            .is_empty()
    );

    let mut wrong_root = execution_evidence(
        &world,
        5,
        "node-h5",
        "execution-h5",
        "formal-record-5",
        Some("node-h4"),
        &action_root,
        EXECUTION_BRIDGE_RECORD_SCHEMA_V3,
    );
    if let CurrentHeadEvidence::Execution(evidence) = &mut wrong_root {
        evidence.result.execution_state_root = "another-world-root".into();
    }
    assert!(
        !FormalNodeHook::new(writer(world, wrong_root, None))
            .expect_err_msg("wrong execution_state_root must fail")
            .is_empty()
    );
}

#[test]
fn terminal_action_retention_charges_spare_capacity() {
    let mut actions = Vec::with_capacity(5);
    let mut action =
        oasis7_node::NodeConsensusAction::from_payload(1, "owner", vec![3; 17]).unwrap();
    action.payload_cbor.reserve(256);
    action.payload_hash.reserve(128);
    action.submitter_player_id.reserve(32);
    let expected = actions.capacity() * std::mem::size_of::<oasis7_node::NodeConsensusAction>()
        + action.payload_cbor.capacity()
        + action.payload_hash.capacity()
        + action.submitter_player_id.capacity();
    actions.push(action);
    assert_eq!(terminal_action_bytes(&actions, true), Some(expected));
}

#[test]
fn terminal_action_retention_retries_and_refunds_only_on_replacement_or_drop() {
    let world = oasis7_runtime_world_host::world::new();
    let mut original = continuation(&world, 5, "node-h5", "execution-h5");
    original
        .context
        .committed_actions
        .push(oasis7_node::NodeConsensusAction::from_payload(8, "owner", vec![12, 13]).unwrap());
    original.context.action_root =
        oasis7_node::compute_consensus_action_root(&original.context.committed_actions).unwrap();
    original.reserved_action_bytes = 2;
    let predecessor = execution_evidence(
        &world,
        5,
        "node-h5",
        "execution-h5",
        "formal-record-5",
        Some("node-h4"),
        &context(5, "node-h5").action_root,
        EXECUTION_BRIDGE_RECORD_SCHEMA_V3,
    );
    let mut fake = writer(world.clone(), predecessor, None);
    fake.next_head = Some(execution_evidence(
        &world,
        6,
        "node-h6",
        "execution-h6-actual",
        "formal-record-6",
        Some("node-h5"),
        &original.context.action_root,
        EXECUTION_BRIDGE_RECORD_SCHEMA_V3,
    ));
    // FakeWriter returns an owned clone on each read.
    let minimum = receipt_context_bytes(&original.context, false).unwrap();
    let bytes = receipt_owned_bytes(&original.clone()).unwrap();
    assert!(bytes > minimum);
    let budget = MemoryBudget::new(bytes, 0).unwrap();
    for replace in [false, true] {
        let mut hook =
            FormalNodeHook::new_with_terminal_budget(fake.clone(), Some(budget.clone())).unwrap();
        hook.prepare_local_continuation(&original).unwrap();
        let other = budget.reserve(1, MemoryClass::Ordinary).unwrap();
        let err = hook
            .on_commit_outcome_with_expected(original.context.clone(), None, None)
            .unwrap_err();
        assert!(err.contains("retention budget exhausted"));
        assert_eq!(budget.used(), 1);
        drop(other);

        let mut changed = original.context.clone();
        changed.committed_actions[0].payload_cbor[0] ^= 1;
        let err = hook
            .on_commit_outcome_with_expected(changed, None, None)
            .unwrap_err();
        assert!(err.contains("differs from requested commit"));
        assert_eq!(budget.used(), 0);

        // Context fits exactly but the predecessor strings do not.
        let pressure = budget
            .reserve(bytes - minimum, MemoryClass::Ordinary)
            .unwrap();
        let err = hook
            .on_commit_outcome_with_expected(original.context.clone(), None, None)
            .unwrap_err();
        assert!(err.contains("retention budget exhausted"));
        assert_eq!(budget.used(), bytes - minimum);
        assert_eq!(hook.writer.resumed, 0);
        drop(pressure);

        hook.writer.read_spare = 2;
        let err = hook
            .on_commit_outcome_with_expected(original.context.clone(), None, None)
            .unwrap_err();
        assert!(err.contains("retention budget exhausted"));
        assert_eq!(budget.used(), 0);
        assert_eq!(hook.writer.resumed, 0);
        assert_eq!(hook.writer.pending.as_ref(), Some(&original));
        hook.writer.read_spare = 0;
        hook.writer.resume_charge = Some((budget.clone(), minimum, bytes));
        hook.on_commit_outcome_with_expected(original.context.clone(), None, None)
            .unwrap();
        assert_eq!(
            budget.used(),
            0,
            "resume receipt must not overlap completion"
        );
        hook.writer.resume_charge = None;
        let other = budget.reserve(1, MemoryClass::Ordinary).unwrap();
        let err = hook
            .complete_local_continuation(&original.context)
            .unwrap_err();
        assert!(err.contains("retention budget exhausted"));
        assert!(hook.consumed_terminal.is_none());
        assert_eq!(hook.writer.pending.as_ref(), Some(&original));
        assert_eq!(budget.used(), 1);
        drop(other);
        hook.complete_local_continuation(&original.context).unwrap();
        hook.complete_local_continuation(&original.context).unwrap();
        assert_eq!(budget.used(), bytes);
        assert_eq!(hook.writer.resumed, 1);
        assert!(
            hook.prepare_local_continuation(&original)
                .expect_err_msg("already-consumed continuation must fail")
                .contains("already-consumed request")
        );
        assert_eq!(budget.used(), bytes);
        if replace {
            let next = continuation(&world, 6, "node-h6", "execution-h6-actual");
            hook.prepare_local_continuation(&next).unwrap();
            assert_eq!(budget.used(), 0);
            assert_eq!(hook.writer.pending.as_ref(), Some(&next));
        }
        drop(hook);
        assert_eq!(budget.used(), 0);
    }
}

#[test]
fn receipt_accounts_for_empty_batches_and_spare_string_capacity() {
    let world = oasis7_runtime_world_host::world::new();
    let mut receipt = continuation(&world, 5, "node-h5", "execution-h5");
    let ctx = &mut receipt.context;
    assert!(ctx.committed_actions.is_empty());
    ctx.world_id.reserve(64);
    let fields = [
        &ctx.world_id,
        &ctx.node_id,
        &ctx.proposer_id,
        &ctx.node_block_hash,
        &ctx.action_root,
    ];
    let minimum = fields.iter().map(|s| s.len()).sum::<usize>();
    let owned = fields.iter().map(|s| s.capacity()).sum::<usize>()
        + ctx.committed_actions.capacity()
            * std::mem::size_of::<oasis7_node::NodeConsensusAction>();
    assert_eq!(receipt_context_bytes(ctx, false), Some(minimum));
    receipt.predecessor_node_block_hash = None;
    receipt.predecessor_execution_block_hash = None;
    receipt.predecessor_execution_state_root = None;
    assert_eq!(receipt_owned_bytes(&receipt), Some(owned));
    let root = String::with_capacity(80);
    let expected = owned + root.capacity();
    receipt.predecessor_execution_state_root = Some(root);
    assert_eq!(receipt_owned_bytes(&receipt), Some(expected));
}

trait ExpectErrNoDebug<E> {
    fn expect_err_msg(self, msg: &str) -> E;
}

impl<T, E> ExpectErrNoDebug<E> for Result<T, E> {
    fn expect_err_msg(self, msg: &str) -> E {
        match self {
            Err(err) => err,
            Ok(_) => panic!("{msg}"),
        }
    }
}
