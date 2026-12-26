//! The activation holds no task results. Establish them through the ordinary
//! execution driver before switching once to the isolated participant writer.
use super::*;
use oasis7_agent_api::game::GameTaskFenceV1;
use oasis7_runtime::{
    MaterialLedgerId,
    service_admission::{game_task, participant_handover::production::task_fence_digest},
};
use oasis7_world_state::service_admission::participant_control::proof::{
    DEVICE_PRODUCTION, DEVICE_PRODUCTION_QUOTE, ProductionIntentV1, ProductionProofV1,
};

struct Run {
    root: PathBuf,
    origin: VerifiedFormalReadAnchorV1,
    primary: Endpoint,
    replica: Endpoint,
    pins: Vec<(NodeLocalExecutionContinuation, String)>,
}

impl Run {
    #[inline(never)]
    fn open(
        &self,
        terminal: &VerifiedFormalReadAnchorV1,
        ordinary_through: u64,
    ) -> Result<Box<Writer>, String> {
        let pins: Vec<_> = self
            .pins
            .iter()
            .map(|(original, digest)| PinnedControl {
                original,
                proof_digest: digest.as_str(),
            })
            .collect();
        Writer::open_participant(
            self.root.clone(),
            fixtures::key(4),
            ReleaseSecurityPolicy::default(),
            History {
                origin: &self.origin,
                terminal,
                ordinary_through,
                pins: &pins,
            },
            self.primary.clone(),
            self.replica.clone(),
        )
        .map(Box::new)
    }

    fn next(
        &self,
        writer: &Writer,
        actions: Vec<NodeConsensusAction>,
    ) -> NodeLocalExecutionContinuation {
        let Some((last, _)) = self.pins.last() else {
            return original_frames(writer.anchor(), actions);
        };
        let record = writer.committed_execution_record().unwrap();
        next_frames(
            writer.anchor(),
            last,
            &NodeExecutionBootstrap {
                height: record.height,
                consensus_block_hash: last.context.node_block_hash.clone(),
                execution_block_hash: record.execution_block_hash,
                execution_state_root: writer.anchor().head().record().after_state_root.clone(),
            },
            actions,
        )
    }

    fn step(&mut self, writer: &mut Writer, actions: Vec<NodeConsensusAction>) {
        let input = self.next(writer, actions);
        let proof = writer.commit(&input).unwrap_or_else(|err| {
            panic!("commit at height {} failed: {err}", input.context.height)
        });
        let id = writer.anchor().head().head().record_id;
        self.pins.push((input, proof_digest(&proof).unwrap()));
        writer.acknowledge(&id).unwrap();
    }
}

fn production(world: &World, grant: &ControlIntentV1, agent: &str) -> ProductionProofV1 {
    let task = game_task::current_control(world, agent).unwrap().unwrap();
    let fence = GameTaskFenceV1::from_control(&task);
    let mut intent = ProductionIntentV1 {
        control: ControlIntentV1 {
            operation_id: "manual-smelt".into(),
            expected_generation: 1,
            change: ControlChangeV1::Consume {
                grant_id: grant.operation_id.clone(),
                device: device_fingerprint(&fixtures::key(73).verifying_key().to_bytes()),
                task_id: fence.task_id.clone(),
                batches: 1,
            },
            ..grant.clone()
        },
        agent_id: agent.into(),
        factory_id: "foundry".into(),
        recipe_id: "recipe.smelter.iron_ingot".into(),
        task_fence_digest: task_fence_digest(&fence).unwrap(),
        quote_digest: [0; 32],
    };
    let quote =
        sign_read_request(DEVICE_PRODUCTION_QUOTE, intent.clone(), &fixtures::h(73)).unwrap();
    intent.quote_digest = world.quote_participant_production(&quote).unwrap().1;
    sign_read_request(DEVICE_PRODUCTION, intent, &fixtures::h(73)).unwrap()
}

fn start_action(writer: &Writer, proof: &ProductionProofV1) -> NodeConsensusAction {
    let (id, bytes) =
        participant_control::encode_production(writer.anchor().head(), proof).unwrap();
    NodeConsensusAction::from_payload(id, "service-relay", bytes).unwrap()
}

#[test]
fn qualified_task_prefix_then_restart_at_debit_and_query_original_after_delivery() {
    // This end-to-end case nests the ordinary execution driver, the
    // participant writer and full-world verification. Use the same stack
    // budget as the formal service tests, without changing production threads.
    std::thread::Builder::new()
        .name("participant-production-restart".into())
        .stack_size(32 * 1024 * 1024)
        .spawn(check_production_restart)
        .unwrap()
        .join()
        .unwrap();
}

#[inline(never)]
fn establish_task() -> (
    Run,
    Box<World>,
    VerifiedFormalReadAnchorV1,
    [ControlProofV1; 2],
    String,
    GameTaskFenceV1,
) {
    let (mut world, _, proofs) = registered();
    let key = &proofs[0].signer.request.account_key;
    let agent = world.capability_revocation_state().participants.bindings[key]
        .agent_id
        .clone();
    fixtures::participant_production::factory(&mut world, &agent);
    let commands = fixtures::participant_production::task_commands(&world, key);
    let (world, _, initial, _) =
        fixtures::actual_world_initial_fixture_from_world_with_projection_root(
            world,
            fixtures::h(50),
            |_| fixtures::h(83),
        );
    let (root, hook, origin, proofs) = open_world(world, initial, proofs);
    drop(hook);
    let mut run = Run {
        root,
        primary: endpoint(&origin, EndpointRole::Primary, false),
        replica: endpoint(&origin, EndpointRole::Replica, false),
        origin,
        pins: Vec::new(),
    };
    let policy = ReleaseSecurityPolicy::default();
    let (before, _) = restart::read_genesis(&run.root, &policy, &run.origin).unwrap();
    let mut ordinary = Writer::open(
        run.root.clone(),
        fixtures::key(4),
        policy,
        before.clone(),
        run.origin.clone(),
        run.primary.clone(),
        run.replica.clone(),
    )
    .unwrap();
    for request in commands {
        let digest =
            oasis7_world_service::correlation::key_digest(&request.correlation.key).unwrap();
        let id = u64::from_be_bytes(
            blake3::hash(digest.as_bytes()).as_bytes()[..8]
                .try_into()
                .unwrap(),
        )
        .max(1);
        let bytes = oasis7_world_service::correlation::encode_consensus_intent(&request).unwrap();
        run.step(
            &mut ordinary,
            vec![NodeConsensusAction::from_payload(id, "service-relay", bytes).unwrap()],
        );
    }
    let base = ordinary.anchor().clone();
    let expected = GameTaskFenceV1::from_control(
        &game_task::current_control(ordinary.world(), &agent)
            .unwrap()
            .unwrap(),
    );
    drop(ordinary);
    (run, Box::new(before), base, proofs, agent, expected)
}

fn check_production_restart() {
    let (mut run, before, base, mut proofs, agent, expected) = establish_task();
    let through = base.head().record().position;
    assert_formal_writer_control_err(
        &run.open(&base, through - 1),
        "ordinary result misclassified as controls",
    );
    let mut writer = run.open(&base, through).unwrap();
    let task = game_task::current_control(writer.world(), &agent)
        .unwrap()
        .unwrap();
    assert_eq!(GameTaskFenceV1::from_control(&task), expected);
    let mut grant = proofs[0].signer.request.clone();
    let ControlChangeV1::Grant(scope) = &mut grant.change else {
        unreachable!()
    };
    scope.task_id = task.task_id;
    proofs[0] = signed(grant.clone(), OWNER_GRANT, 72);
    run.step(&mut writer, actions_for(&base, &proofs));
    let authorized = writer.anchor().clone();
    let proof = production(writer.world(), &grant, &agent);
    let action = start_action(&writer, &proof);
    run.step(&mut writer, vec![action]);
    let started = writer.anchor().clone();
    let debit = writer.participant_production_receipt(&proof).unwrap();
    assert_eq!(debit.commit, started.head().head());
    assert_eq!(debit.debit.cumulative_batches, 1);
    assert!(debit.completion.is_none());
    let original = writer
        .participant_control_receipt(&before, &run.origin, &proofs[0])
        .unwrap();
    assert_eq!(original.commit, authorized.head().head());
    drop(writer);

    assert_formal_writer_control_err(
        &run.open(&started, through + 1),
        "control result misclassified as ordinary",
    );
    let mut writer = run.open(&started, through).unwrap();
    assert_eq!(
        writer
            .participant_production_receipt(&proof)
            .unwrap()
            .position,
        debit.position
    );
    let id = debit.position.action_id;
    let due = writer.world().state().pending_recipe_jobs[&id].ready_at;
    let start_tick = writer.world().state().time;
    assert!(due > start_tick);
    for tick in start_tick..due {
        run.step(&mut writer, Vec::new());
        assert_eq!(writer.world().state().time, tick + 1);
    }
    let completed = writer.anchor().clone();
    assert_eq!(
        completed.head().record().position,
        started.head().record().position + (due - start_tick)
    );
    drop(writer);
    let mut writer = run.open(&completed, through).unwrap();
    let final_receipt = writer.participant_production_receipt(&proof).unwrap();
    assert_eq!(final_receipt.position, debit.position);
    assert_eq!(final_receipt.debit, debit.debit);
    assert_eq!(final_receipt.completion.unwrap().0, completed.head().head());
    assert_eq!(
        writer
            .participant_control_receipt(&before, &run.origin, &proofs[0])
            .unwrap()
            .position,
        original.position
    );
    let duplicate = run.next(&writer, vec![start_action(&writer, &proof)]);
    assert_formal_writer_control_err(&writer.prepare(&duplicate), "debit repeated");
    let mut forged = proof.clone();
    forged.signature_hex = fixtures::h(98);
    assert_formal_writer_control_err(
        &writer.participant_production_receipt(&forged),
        "forged production original",
    );
    assert_eq!(
        writer.world().state().material_ledgers[&MaterialLedgerId::site("output")]["iron_ingot"],
        3
    );
    assert_eq!(
        writer.world().state().material_ledgers[&MaterialLedgerId::site("input")]["iron_ore"],
        96
    );
    drop(writer);
    std::fs::remove_dir_all(&run.root).unwrap();
}
