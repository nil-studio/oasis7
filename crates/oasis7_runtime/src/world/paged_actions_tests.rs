use super::*;
use crate::Snapshot;
use oasis7_agent_api::world_action::{GeoPos, GovernanceAuthorizationV1};
use oasis7_formal_protocol::{
    incremental_execution::{AuthorityBinding, ExecutionParent, TransactionLimits},
    incremental_value::{ValueIoBudget, ValueTreeError},
};
use oasis7_wasm_abi::CanonicalCborWorkV1;
use std::{
    collections::BTreeMap,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
type Nodes = BTreeMap<[u8; 32], Arc<ReservedValue<Vec<u8>>>>;
#[derive(Clone)]
pub(in crate::world) struct Pages {
    pub(in crate::world) memory: MemoryBudget,
    nodes: Arc<Mutex<Nodes>>,
    pub(super) reads: Arc<AtomicUsize>,
}
pub(in crate::world) struct Node(Arc<ReservedValue<Vec<u8>>>);
impl AsRef<[u8]> for Node {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}
impl MerkleNodeReader for Pages {
    type Node = Node;
    fn allocation_budget(&self) -> Option<&MemoryBudget> {
        Some(&self.memory)
    }
    fn allocation_class(&self) -> Option<MemoryClass> {
        Some(MemoryClass::Ordinary)
    }
    fn read_node(&self, id: &str, max: usize) -> Result<Option<Node>, String> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        let id = *blake3::Hash::from_hex(id)
            .map_err(|e| e.to_string())?
            .as_bytes();
        self.nodes
            .lock()
            .unwrap()
            .get(&id)
            .map(|n| {
                if n.len() > max {
                    Err("node bound".into())
                } else {
                    Ok(Node(Arc::clone(n)))
                }
            })
            .transpose()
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
        self.reads.fetch_add(1, Ordering::SeqCst);
        let value = self
            .nodes
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or(ValueTreeError::Invalid("missing page"))?;
        if value.len() > max || !value.uses_budget(memory) || class != MemoryClass::Ordinary {
            return Err(ValueTreeError::Invalid("page pool/class/bound"));
        }
        Ok(value)
    }
}
impl ValueNodeWriter for Pages {
    fn put_node(
        &mut self,
        id: [u8; 32],
        bytes: ReservedValue<Vec<u8>>,
    ) -> Result<(), ValueTreeError> {
        assert_eq!(id, *blake3::hash(&bytes).as_bytes());
        self.nodes.lock().unwrap().insert(id, Arc::new(bytes));
        Ok(())
    }
}
pub(in crate::world) fn pages(memory: &MemoryBudget) -> Pages {
    Pages {
        memory: memory.clone(),
        nodes: Arc::new(Mutex::new(BTreeMap::new())),
        reads: Arc::new(AtomicUsize::new(0)),
    }
}
// Share one generic ControlPageContext instantiation across the native
// FIFO fixtures. Stateful cancellation and work probes stay independent.
pub(in crate::world) fn no_stop() -> bool {
    false
}

pub(in crate::world) fn quota() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 100_000_000,
        read_bytes_remaining: 64 << 30,
        write_bytes_remaining: 64 << 30,
    }
}
pub(in crate::world) fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 4_000_000_000,
        bytes_remaining: 64 << 30,
        max_depth: 64,
        max_map_keys: 256,
        max_key_bytes: 4096,
    }
}
pub(in crate::world) fn limits() -> TransactionLimits {
    TransactionLimits {
        max_reads: 4096,
        max_writes: 1024,
        max_facts: 64,
        max_pending_node_bytes: 16 << 20,
    }
}
pub(in crate::world) fn parent(roots: RootSetV1) -> ExecutionParent {
    ExecutionParent {
        commit: [6; 32],
        roots,
        authority: AuthorityBinding {
            token: [7; 32],
            epoch: 1,
        },
    }
}
fn action(name: &str) -> Action {
    Action::MoveAgent {
        agent_id: name.into(),
        to: GeoPos::new(1, 2, 3),
    }
}
fn governance() -> GovernanceAuthorizationV1 {
    GovernanceAuthorizationV1 {
        schema_version: 1,
        world_id: "original".into(),
        chain_id: "chain".into(),
        genesis_digest: "a".repeat(64),
        parent_position: 1,
        parent_record_id: "b".repeat(64),
        parent_state_root: "c".repeat(64),
        policy_digest: "d".repeat(64),
        controller_account_id: "owner".into(),
        nonce: 3,
        valid_from_position: 1,
        valid_through_position: 5,
        signatures: BTreeMap::from([("signer".into(), "original-signature".into())]),
    }
}
fn recipe() -> (Action, CommittedRecipeOrigin) {
    let a = Action::ScheduleRecipe {
        requester_agent_id: "agent".into(),
        factory_id: "factory".into(),
        recipe_id: "recipe".into(),
        plan: oasis7_agent_api::RecipeExecutionPlan::rejected("queued original"),
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    };
    let origin = CommittedRecipeOrigin {
        submission: oasis7_proto::gameplay_submission_origin::GameplaySubmissionOrigin {
            verified_player_id: "player".into(),
            public_key: "e".repeat(64),
            auth_nonce: 5,
            hosted_registration_nonce: None,
            requester_agent_id: "agent".into(),
            factory_id: "factory".into(),
            recipe_id: "recipe".into(),
        },
        consensus_action_id: 11,
        consensus_submitter_player_id: "player".into(),
        action_payload_hash: "a".repeat(64),
        committed_height: 2,
        action_root: "b".repeat(64),
    };
    (a, origin)
}
pub(in crate::world) fn owner_world(owner: &PagedActionWorld<Pages>) -> &World {
    &owner.state().world
}

pub(in crate::world) fn bootstrap(world: World, p: &Pages) -> PagedActionWorld<Pages> {
    bootstrap_with_roots(
        world,
        p,
        &RootSetV1::empty("owner".into(), [9; 32]).unwrap(),
    )
}

pub(in crate::world) fn bootstrap_with_roots(
    world: World,
    p: &Pages,
    roots: &RootSetV1,
) -> PagedActionWorld<Pages> {
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&p.memory, &mut q, work(), 1_000_000, no_stop).unwrap();
    PagedActionWorld::bootstrap(
        Box::new(world),
        roots,
        Arc::new(p.clone()),
        &mut p.clone(),
        &mut ctx,
    )
    .map_err(|(_, e)| e)
    .unwrap()
}
fn snapshot(owner: &PagedActionWorld<Pages>, p: &Pages) -> Snapshot {
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&p.memory, &mut q, work(), 1_000_000, no_stop).unwrap();
    (*owner.snapshot(&mut ctx, 16 << 20).unwrap()).clone()
}

#[test]
fn retained_checkpoint_namespace_prefix_records_actual_root_and_direct_pages() {
    use crate::stage_s1::archived_checkpoint_namespace::{
        ArchivedNamespaceCheckpoint, restore_archived_checkpoint_namespace,
    };
    use oasis7_cas::{CheckpointExport, LocalCasStore, PinnedCheckpoint};
    use oasis7_formal_protocol::incremental_state::StateScanBudget;
    use oasis7_world_state::snapshot_view::{
        CheckpointNamespacePrefix, CheckpointNamespacePrefixWork,
    };
    use std::{
        fs,
        io::{Read, Seek, SeekFrom, Write},
    };

    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    let pages = pages(&memory);
    let mut world = World::new();
    world.submit_action(Action::MoveAgent {
        agent_id: "checkpoint-actor".into(),
        to: GeoPos::new(1, 2, 3),
    });
    let owner = bootstrap(world, &pages);
    let mut read_quota = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut read_quota, work(), 1000, no_stop).unwrap();
    let before_capture = pages.reads.load(Ordering::SeqCst);
    let retained = owner.capture_stage_s1_checkpoint_view(&mut ctx).unwrap();
    assert!(std::ptr::eq(retained.roots(), owner.roots()));
    assert_eq!(pages.reads.load(Ordering::SeqCst), before_capture);
    drop(owner);

    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let path = std::env::temp_dir().join(format!(
        "o7-root-image-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut output = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    let allowance = || CheckpointNamespacePrefixWork {
        root_visits_remaining: 100_000,
        root_bytes_remaining: 16 << 20,
        state: StateScanBudget {
            nodes_remaining: 8192,
            read_bytes_remaining: 16 << 20,
            leaves_remaining: 128,
        },
        values: quota(),
        max_logical_value_bytes: 1 << 20,
        output_bytes_remaining: 16 << 20,
    };
    let image = retained
        .export_checkpoint_namespace_prefix(&mut output, &memory, &mut allowance(), || false)
        .unwrap();
    let mut bytes = Vec::new();
    output.read_to_end(&mut bytes).unwrap();
    assert_eq!(image.byte_len, bytes.len() as u64);
    assert_eq!(image.blake3, blake3::hash(&bytes));
    assert_eq!(&bytes[..8], b"O7NP\x01\0\0\0");
    let length = u32::from_be_bytes(bytes[8..12].try_into().unwrap()) as usize;
    let canonical = &bytes[12..12 + length];
    assert_eq!(
        RootSetV1::from_canonical_bytes(canonical).unwrap(),
        *retained.roots()
    );
    assert_eq!(image.root_set_digest, blake3::hash(canonical));

    let mut remaining = &bytes[12 + length..];
    let mut state_count = 0;
    let mut value_id = None;
    let mut included = std::collections::BTreeSet::new();
    let nodes = pages.nodes.lock().unwrap();
    while remaining[0] != 0 {
        let id: [u8; 32] = remaining[1..33].try_into().unwrap();
        let length = u32::from_be_bytes(remaining[33..37].try_into().unwrap()) as usize;
        let raw = &remaining[37..37 + length];
        assert_eq!(blake3::hash(raw).as_bytes(), &id);
        assert_eq!(nodes[&id].as_slice(), raw);
        included.insert(id);
        match remaining[0] {
            1 => state_count += 1,
            2 => value_id = Some(id),
            tag => panic!("unexpected checkpoint image record tag {tag}"),
        }
        remaining = &remaining[37 + length..];
    }
    drop(nodes);
    assert_eq!(remaining, &[0]);
    assert!(state_count > 0);
    let value_id = value_id.expect("native value objects in checkpoint output");

    let cas_path = path.with_extension("cas");
    let restored_path = path.with_extension("restored");
    let store = LocalCasStore::new(cas_path.clone());
    let epoch = retained.roots().height;
    let world_id = &retained.roots().world_id;
    let cid = store
        .stage_checkpoint_file(
            "archive",
            "namespace",
            &mut output,
            CheckpointExport {
                world_id,
                epoch,
                byte_len: image.byte_len,
                blake3: image.blake3,
                max_chunks: 4,
            },
            &memory,
        )
        .unwrap();
    store.prune_orphan_blobs().unwrap();
    let store = LocalCasStore::new(cas_path.clone());
    let selected = || ArchivedNamespaceCheckpoint {
        pin_scope: "archive",
        pin_shard: "namespace",
        checkpoint: PinnedCheckpoint {
            world_id,
            epoch,
            manifest_cid: blake3::Hash::from_hex(&cid).unwrap(),
            max_bytes: image.byte_len,
            max_chunks: 4,
        },
        image: &image,
    };
    let mut restored_file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&restored_path)
        .unwrap();
    let mut restored = self::pages(&memory);
    let mut physical_bytes = 0;
    assert_paged_actions_err(
        &restore_archived_checkpoint_namespace(
            &store,
            selected(),
            &mut restored_file,
            &mut restored,
            &mut physical_bytes,
            &mut ctx,
        ),
        "restore_archived_checkpoint_namespace( &store, selected(), &mut resto...",
    );
    assert_eq!(restored_file.metadata().unwrap().len(), 0);
    assert!(restored.nodes.lock().unwrap().is_empty());
    physical_bytes = 16 << 20;
    let roots = restore_archived_checkpoint_namespace(
        &store,
        selected(),
        &mut restored_file,
        &mut restored,
        &mut physical_bytes,
        &mut ctx,
    )
    .unwrap();
    assert_eq!(&*roots, retained.roots());
    let restored_nodes = restored.nodes.lock().unwrap();
    assert_eq!(
        restored_nodes.keys().copied().collect::<Vec<_>>(),
        included.into_iter().collect::<Vec<_>>()
    );
    let source_nodes = pages.nodes.lock().unwrap();
    for (id, page) in &*restored_nodes {
        assert_eq!(page.as_slice(), source_nodes[id].as_slice());
        assert!(page.uses_budget(&memory));
    }
    drop(source_nodes);
    drop(restored_nodes);

    restored_file.set_len(0).unwrap();
    let wrong_roots = CheckpointNamespacePrefix {
        byte_len: image.byte_len,
        root_set_digest: blake3::hash(b"other canonical RootSet"),
        blake3: image.blake3,
    };
    let mut wrong = selected();
    wrong.image = &wrong_roots;
    let mut denied_roots = self::pages(&memory);
    let error = restore_archived_checkpoint_namespace(
        &store,
        wrong,
        &mut restored_file,
        &mut denied_roots,
        &mut physical_bytes,
        &mut ctx,
    )
    .unwrap_err();
    assert!(matches!(
        error,
        oasis7_proto::world_error::WorldError::Io(message)
            if message == "checkpoint namespace root digest"
    ));
    assert_eq!(restored_file.metadata().unwrap().len(), 0);
    assert!(denied_roots.nodes.lock().unwrap().is_empty());

    let wrong_image = CheckpointNamespacePrefix {
        byte_len: image.byte_len,
        root_set_digest: image.root_set_digest,
        blake3: blake3::hash(b"other complete prefix"),
    };
    let mut provisional = self::pages(&memory);
    let error = wrong_image
        .restore_pages(&mut output, &mut provisional, &memory, &mut |_, _| Ok(()))
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "checkpoint namespace image digest or trailing bytes"
    );
    assert!(!provisional.nodes.lock().unwrap().is_empty());
    drop(provisional);

    let mut denied = self::pages(&memory);
    let error = image
        .restore_pages(&mut output, &mut denied, &memory, &mut |_, _| {
            Err(std::io::Error::other("checkpoint Work exhausted"))
        })
        .unwrap_err();
    assert_eq!(error.to_string(), "checkpoint Work exhausted");
    assert!(denied.nodes.lock().unwrap().is_empty());

    let first_page = 12 + length + 37;
    output.seek(SeekFrom::Start(first_page as u64)).unwrap();
    output.write_all(&[bytes[first_page] ^ 1]).unwrap();
    let error = image
        .restore_pages(&mut output, &mut denied, &memory, &mut |_, _| Ok(()))
        .unwrap_err();
    assert_eq!(error.to_string(), "checkpoint namespace page digest");
    assert!(denied.nodes.lock().unwrap().is_empty());

    output.set_len(0).unwrap();
    let mut short = allowance();
    short.output_bytes_remaining = image.byte_len - 1;
    assert_paged_actions_err(
        &retained.export_checkpoint_namespace_prefix(&mut output, &memory, &mut short, || false),
        "retained.export_checkpoint_namespace_prefix(&mut output, &memory, &mu...",
    );
    assert_eq!(output.metadata().unwrap().len(), 0);
    assert_eq!(output.stream_position().unwrap(), 0);

    let removed = pages.nodes.lock().unwrap().remove(&value_id).unwrap();
    assert_paged_actions_err(
        &retained.export_checkpoint_namespace_prefix(
            &mut output,
            &memory,
            &mut allowance(),
            || false,
        ),
        "retained.export_checkpoint_namespace_prefix(&mut output, &memory, &mu...",
    );
    assert_eq!(output.metadata().unwrap().len(), 0);
    pages.nodes.lock().unwrap().insert(value_id, removed);
    drop(output);
    drop(restored_file);
    fs::remove_file(path).unwrap();
    fs::remove_file(restored_path).unwrap();
    fs::remove_dir_all(cas_path).unwrap();
}
fn apply(
    owner: &mut PagedActionWorld<Pages>,
    p: &Pages,
    requests: Vec<PagedActionRequest>,
) -> (ReservedValue<Vec<PagedActionOutcome>>, usize) {
    let base = parent(owner.roots().clone());
    let tick = base.roots.simulation_tick;
    let fence = base.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(base, [8; 32], p, &p.memory, limits()).unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&p.memory, &mut q, work(), 1_000_000, no_stop).unwrap();
    let prepared = owner
        .prepare(&mut tx, &mut p.clone(), &mut ctx, requests, 1 << 20)
        .unwrap();
    let guard = tx.guard();
    let sealed = tx.seal_with_binding(&guard, &fence, tick).unwrap();
    for n in &sealed.transition().new_nodes {
        p.clone()
            .put_node(
                *blake3::hash(&n.bytes).as_bytes(),
                p.memory
                    .reserve(n.bytes.len(), MemoryClass::Ordinary)
                    .unwrap()
                    .retain(n.bytes.clone()),
            )
            .unwrap();
    }
    let writes = sealed.transition().record.writes.len();
    (
        prepared
            .qualify(sealed.binding(), &sealed.transition().record.after)
            .unwrap()
            .install(),
        writes,
    )
}
#[test]
fn actual_public_owner_preserves_hot_snapshot_commitment_governance_recipe_and_rolling_eviction() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = pages(&memory);
    let mut hot = World::new();
    hot.runtime_memory_limits.max_pending_actions = 4;
    hot.next_action_id = u64::MAX;
    hot.next_action_id_era = 7;
    hot.submit_action(action("original"));
    let before = hot.snapshot();
    let original_envelope = hot.commitment_envelope_v2().unwrap();
    let mut cold = bootstrap(hot.clone(), &p);
    assert!(cold.state().world.pending_actions.is_empty());
    assert_eq!(snapshot(&cold, &p), before);
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, no_stop).unwrap();
    assert_eq!(
        cold.commitment_envelope_v2(&mut ctx, 16 << 20).unwrap(),
        original_envelope
    );
    drop(ctx);
    let (a, o) = recipe();
    let g = governance();
    let ids = [
        hot.submit_governance_action(action("governed"), g.clone()),
        hot.submit_recipe_action_with_origin(a.clone(), o.clone())
            .unwrap(),
        hot.submit_action(action("last")),
        hot.submit_action(action("evict")),
    ];
    let (out, _) = apply(
        &mut cold,
        &p,
        vec![
            PagedActionRequest::Governance(action("governed"), g),
            PagedActionRequest::Recipe(a, o),
            PagedActionRequest::Submit(action("last")),
            PagedActionRequest::Submit(action("evict")),
        ],
    );
    for (v, id) in out.iter().zip(ids) {
        assert!(matches!(v,PagedActionOutcome::Submitted(actual)if *actual==id));
    }
    drop(out);
    assert_eq!(snapshot(&cold, &p), hot.snapshot());
    let (out, _) = apply(&mut cold, &p, vec![PagedActionRequest::ConsumeFront]);
    assert!(
        matches!(&out[0],PagedActionOutcome::Consumed(a)if ***a.as_ref().unwrap()==hot.pop_control_action_hot().unwrap())
    );
    drop(out);
    assert_eq!(snapshot(&cold, &p), hot.snapshot());
    drop(cold);
    drop(p);
    assert_eq!(memory.used(), 0);
}
#[test]
fn same_transaction_prefix_removes_all_non_contiguous_ids_preserving_unaffected_page_hashes() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = pages(&memory);
    let mut hot = World::new();
    hot.runtime_memory_limits.max_pending_actions = 1000;
    for n in 0..129 {
        hot.pending_actions.push_back(ActionEnvelope {
            id: if n % 64 == 0 { 7 } else { 100 + n },
            action: action(&format!("n{n}")),
            governance_authorization: None,
            committed_recipe_origin: None,
        });
    }
    hot.next_action_id = 7;
    let mut cold = bootstrap(hot.clone(), &p);
    let old = cold.roots().clone();
    let (out, writes) = apply(
        &mut cold,
        &p,
        vec![
            PagedActionRequest::Submit(action("new seven")),
            PagedActionRequest::RemoveId(7),
        ],
    );
    assert!(matches!(out[1], PagedActionOutcome::Removed(4)));
    assert!(writes <= 20);
    drop(out);
    hot.submit_action(action("new seven"));
    hot.pending_actions.retain(|a| a.id != 7);
    assert_eq!(snapshot(&cold, &p), hot.snapshot());
    let page_leaf = |roots: &RootSetV1, page: u64| {
        let mut k = b"oasis7.control-queue.v2\0".to_vec();
        k.extend([1, 1]);
        k.extend(page.to_be_bytes());
        roots
            .state_root(oasis7_formal_protocol::incremental_state::StateNamespaceV1::Scheduler)
            .get(&k, &p)
            .unwrap()
    };
    // Page 1 has neither a removed record nor a changed neighbor.
    assert!(page_leaf(&old, 1).is_some());
    assert_eq!(page_leaf(&old, 1), page_leaf(cold.roots(), 1));
    // Removing empty tail page 4 must update page 3's next link.
    assert!(page_leaf(&old, 3).is_some());
    assert!(page_leaf(cold.roots(), 3).is_some());
    assert_ne!(page_leaf(&old, 3), page_leaf(cold.roots(), 3));
    assert!(page_leaf(&old, 4).is_some());
    assert_eq!(page_leaf(cold.roots(), 4), None);
}
#[test]
fn invalid_recipe_prepare_is_atomic_and_exact_seal_witness_rejects_another_transaction() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let p = pages(&memory);
    let mut cold = bootstrap(World::new(), &p);
    let before = snapshot(&cold, &p);
    let roots = cold.roots().clone();
    let base = parent(roots.clone());
    let fence = base.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(base, [8; 32], &p, &memory, limits()).unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 10000, no_stop).unwrap();
    let (_, o) = recipe();
    assert_paged_actions_err(
        &cold.prepare(
            &mut tx,
            &mut p.clone(),
            &mut ctx,
            vec![
                PagedActionRequest::Submit(action("prefix")),
                PagedActionRequest::Recipe(action("mismatch"), o),
            ],
            1 << 20,
        ),
        "cold.prepare( &mut tx, &mut p.clone(), &mut ctx, vec![ PagedActionReq...",
    );
    let g = tx.guard();
    assert_paged_actions_err(&tx.seal(&g, &fence, 0), "tx.seal(&g, &fence, 0)");
    drop(ctx);
    assert_eq!(snapshot(&cold, &p), before);
    let mut tx =
        ExecutionTransaction::begin(parent(roots.clone()), [8; 32], &p, &memory, limits()).unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 10000, no_stop).unwrap();
    let prepared = cold
        .prepare(
            &mut tx,
            &mut p.clone(),
            &mut ctx,
            vec![PagedActionRequest::Submit(action("not installed"))],
            1 << 20,
        )
        .unwrap();
    let other = ExecutionTransaction::begin(parent(roots), [8; 32], &p, &memory, limits()).unwrap();
    let g = other.guard();
    let sealed = other.seal_with_binding(&g, &fence, 0).unwrap();
    assert_paged_actions_err(
        &prepared.qualify(sealed.binding(), &sealed.transition().record.after),
        "prepared .qualify(sealed.binding(), &sealed.transition().record.after)",
    );
    assert_eq!(snapshot(&cold, &p), before);
}
#[test]
fn bootstrap_failure_returns_original_world_and_foreign_context_never_reads_source() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let p = pages(&memory);
    let mut hot = World::new();
    hot.submit_action(action("keep"));
    let before = hot.snapshot();
    let roots = RootSetV1::empty("owner".into(), [9; 32]).unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 10000, || true).unwrap();
    let (hot, _) = PagedActionWorld::bootstrap(
        Box::new(hot),
        &roots,
        Arc::new(p.clone()),
        &mut p.clone(),
        &mut ctx,
    )
    .err()
    .unwrap();
    assert_eq!(hot.snapshot(), before);
    drop(ctx);
    let mut cold = bootstrap(*hot, &p);
    let foreign = MemoryBudget::new(128 << 20, 0).unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&foreign, &mut q, work(), 10000, no_stop).unwrap();
    let n = p.reads.load(Ordering::SeqCst);
    let mut tx =
        ExecutionTransaction::begin(parent(cold.roots().clone()), [8; 32], &p, &memory, limits())
            .unwrap();
    assert_paged_actions_err(
        &cold.prepare(
            &mut tx,
            &mut p.clone(),
            &mut ctx,
            vec![PagedActionRequest::Submit(action("reject"))],
            1 << 20,
        ),
        "cold.prepare( &mut tx, &mut p.clone(), &mut ctx, vec![PagedActionRequ...",
    );
    assert_eq!(p.reads.load(Ordering::SeqCst), n);
}

#[test]
fn consumed_original_and_box_charge_outlive_world_until_output_is_dropped() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let p = pages(&memory);
    let original = action(&"held original".repeat(4096));
    let mut hot = World::new();
    hot.submit_action(original.clone());
    let mut cold = bootstrap(hot, &p);
    let (out, _) = apply(&mut cold, &p, vec![PagedActionRequest::ConsumeFront]);
    drop(cold);
    drop(p);
    let PagedActionOutcome::Consumed(Some(value)) = &out[0] else {
        panic!("expected consumed original");
    };
    assert_eq!(value.action, original);
    assert_eq!(memory.used(), out.reserved_bytes() + value.reserved_bytes());
    assert!(out.reserved_bytes() >= std::mem::size_of_val(&**value));
    drop(out);
    assert_eq!(memory.used(), 0);
}

fn effect_original(id: &str) -> crate::EffectIntent {
    crate::EffectIntent {
        birth_era: Some(3),
        intent_id: id.into(),
        kind: "fixture".into(),
        params: serde_json::json!({"original": [1,2,3]}),
        cap_ref: "cap".into(),
        origin: crate::EffectOrigin::System,
    }
}
#[test]
fn effects_bootstrap_keeps_the_same_world_and_failure_returns_all_hot_originals() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = pages(&memory);
    let mut world = World::new();
    world.pending_effects.push_back(effect_original("pending"));
    world
        .inflight_effects
        .insert("inflight".into(), effect_original("inflight"));
    world.capability_effect_receipt_links.insert(
        "inflight".into(),
        oasis7_world_state::capability_authorization::CapabilityEffectReceiptLink {
            authorization_receipt_id: "receipt".into(),
        },
    );
    world.refresh_capability_authorization_root().unwrap();
    let owner = bootstrap(world, &p);
    let original = owner.state().world.snapshot();
    let address = std::ptr::from_ref(&*owner.state().world);
    let roots = Arc::clone(&owner.state().roots);
    let mut q = quota();
    let mut short = work();
    short.visits_remaining = 0;
    let mut ctx = ControlPageContext::new(&memory, &mut q, short, 1_000_000, no_stop).unwrap();
    let (owner, _) = owner
        .bootstrap_effects(&mut p.clone(), &mut ctx)
        .err()
        .unwrap();
    assert!(ctx.is_poisoned());
    assert_eq!(owner.state().world.snapshot(), original);
    assert_eq!(std::ptr::from_ref(&*owner.state().world), address);
    assert!(Arc::ptr_eq(&owner.state().roots, &roots));
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, no_stop).unwrap();
    let owner = owner
        .bootstrap_effects(&mut p.clone(), &mut ctx)
        .map_err(|(_, e)| e)
        .unwrap();
    assert_eq!(std::ptr::from_ref(&*owner.state().world), address);
    assert!(owner.state().world.pending_effects.is_empty());
    assert!(owner.state().world.inflight_effects.is_empty());
    assert!(
        owner
            .state()
            .world
            .capability_effect_receipt_links
            .is_empty()
    );
    assert_eq!(
        owner
            .state()
            .roots
            .state_root(oasis7_formal_protocol::incremental_state::StateNamespaceV1::Scheduler),
        roots.state_root(oasis7_formal_protocol::incremental_state::StateNamespaceV1::Scheduler)
    );
    assert!(owner.state().effects.is_some());
}
#[test]
fn effects_profile_rejects_a_real_attached_zero_archive_reader_before_io_or_fees() {
    use oasis7_formal_protocol::controlled_authority::formal::business_index::{
        BusinessIndexNodeReader, BusinessIndexRootV1,
    };
    struct Spy(Arc<AtomicUsize>);
    impl BusinessIndexNodeReader for Spy {
        fn read_node(&self, _: &str) -> Result<Option<Vec<u8>>, String> {
            self.0.fetch_add(1, Ordering::SeqCst);
            panic!("unsupported archive read")
        }
        fn prefetch_path(&self, _: &BusinessIndexRootV1, _: &str) -> Result<(), String> {
            self.0.fetch_add(1, Ordering::SeqCst);
            panic!("unsupported archive prefetch")
        }
    }
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = pages(&memory);
    let mut world = World::new();
    world.initialize_empty_formal_history().unwrap();
    let bytes = serde_cbor::to_vec(&world.snapshot()).unwrap();
    let parent = crate::world::formal_parent_test_support::verified_parent_for_snapshot(&bytes);
    let reads = Arc::new(AtomicUsize::new(0));
    world
        .attach_verified_formal_history(parent, Arc::new(Spy(Arc::clone(&reads))))
        .unwrap();
    world.pending_effects.push_back(effect_original("retained"));
    let owner = bootstrap(world, &p);
    assert_eq!(owner.state().world.formal_archived_tick_consensus_count, 0);
    let original = owner.state().world.snapshot();
    let roots = Arc::clone(&owner.state().roots);
    let address = std::ptr::from_ref(&*owner.state().world);
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, no_stop).unwrap();
    let baseline = memory.used();
    let source_reads = p.reads.load(Ordering::SeqCst);
    let (owner, error) = owner
        .bootstrap_effects(&mut p.clone(), &mut ctx)
        .err()
        .unwrap();
    assert!(matches!(error, PagedActionError::Unsupported(_)));
    assert_eq!(memory.used(), baseline);
    assert_eq!(p.reads.load(Ordering::SeqCst), source_reads);
    assert_eq!(reads.load(Ordering::SeqCst), 0);
    assert_eq!(owner.state().world.snapshot(), original);
    assert_eq!(std::ptr::from_ref(&*owner.state().world), address);
    assert!(Arc::ptr_eq(&owner.state().roots, &roots));
    assert!(owner.state().world.formal_history_reader.is_some());
}

pub(super) fn source_page_charge(p: &Pages) -> usize {
    p.nodes
        .lock()
        .unwrap()
        .values()
        .map(|value| value.reserved_bytes())
        .sum()
}

#[test]
fn owner_state_fee_outlives_the_world_source_and_box_storage() {
    struct Probe {
        pages: Pages,
        expected: Arc<AtomicUsize>,
        observed: Arc<AtomicUsize>,
    }
    impl MerkleNodeReader for Probe {
        type Node = Node;
        fn allocation_budget(&self) -> Option<&MemoryBudget> {
            Some(&self.pages.memory)
        }
        fn allocation_class(&self) -> Option<MemoryClass> {
            Some(MemoryClass::Ordinary)
        }
        fn read_node(&self, id: &str, maximum: usize) -> Result<Option<Node>, String> {
            MerkleNodeReader::read_node(&self.pages, id, maximum)
        }
    }
    impl ValueNodeReader for Probe {
        fn read_node(
            &self,
            id: &[u8; 32],
            maximum: usize,
            memory: &MemoryBudget,
            class: MemoryClass,
        ) -> Result<Arc<ReservedValue<Vec<u8>>>, ValueTreeError> {
            ValueNodeReader::read_node(&self.pages, id, maximum, memory, class)
        }
    }
    impl Drop for Probe {
        fn drop(&mut self) {
            // This runs inside State's field destruction, before State's Box
            // storage is freed. Its complete charge must still be held.
            assert_eq!(
                self.pages.memory.used() - source_page_charge(&self.pages),
                self.expected.load(Ordering::SeqCst)
            );
            self.observed.fetch_add(1, Ordering::SeqCst);
        }
    }
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = pages(&memory);
    let expected = Arc::new(AtomicUsize::new(
        std::mem::size_of::<PagedActionWorld<Probe>>()
            + std::mem::size_of::<PagedOwnerState<Probe>>(),
    ));
    let observed = Arc::new(AtomicUsize::new(0));
    let source = Arc::new(Probe {
        pages: p.clone(),
        expected,
        observed: observed.clone(),
    });
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, no_stop).unwrap();
    let owner = PagedActionWorld::bootstrap(
        Box::default(),
        &RootSetV1::empty("owner-drop-probe".into(), [9; 32]).unwrap(),
        source.clone(),
        &mut p.clone(),
        &mut ctx,
    )
    .map_err(|(_, error)| error)
    .unwrap();
    drop(source);
    drop(ctx);
    assert_eq!(observed.load(Ordering::SeqCst), 0);
    drop(owner);
    assert_eq!(observed.load(Ordering::SeqCst), 1);
    assert_eq!(memory.used(), source_page_charge(&p));
    drop(p);
    assert_eq!(memory.used(), 0);
}

fn assert_paged_actions_err<T, E: std::fmt::Debug>(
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
