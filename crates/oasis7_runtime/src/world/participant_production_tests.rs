#[path = "participant_production_commit_tests.rs"]
mod commit_tests;

use super::*;
use oasis7_world_state::service_admission::participant_control::transaction::history_digest;

fn command(intent: &ControlIntentV1, agent: &str) -> ProductionIntentV1 {
    ProductionIntentV1 {
        control: ControlIntentV1 {
            operation_id: "start-1".into(),
            expected_generation: 1,
            change: ControlChangeV1::Consume {
                grant_id: "authorize".into(),
                device: device(B),
                task_id: "smelt".into(),
                batches: 2,
            },
            ..intent.clone()
        },
        agent_id: agent.into(),
        factory_id: "foundry".into(),
        recipe_id: "iron".into(),
        task_fence_digest: [31; 32],
        quote_digest: [32; 32],
    }
}

fn sign(command: &ProductionIntentV1, seed: u8) -> ProductionProofV1 {
    sign_read_request(DEVICE_PRODUCTION, command.clone(), &hex::encode([seed; 32])).unwrap()
}

fn unreachable_start() -> Result<([u8; 32], [u8; 32], u32), String> {
    panic!("invalid authorization or retry reached recipe evaluation")
}

#[test]
fn a_device_signature_is_not_a_task_or_an_independent_quota_debit() {
    let (world, intent, agent) = handed_over();
    let before = world.snapshot();
    let journal = world.journal().clone();
    let cmd = command(&intent, &agent);
    let proof = sign(&cmd, B);
    // A valid device and grant, but this registration has no active task.
    assert_eq!(
        world
            .preview_participant_production(&proof)
            .err()
            .as_deref(),
        Some("participant production task unavailable")
    );
    let mut trial = ControlSimulation::new(&world, &intent.account_key).unwrap();
    assert_participant_production_err(
        &trial.apply(&signed(DEVICE_PRODUCTION, &cmd.control, B)),
        "trial .apply(&signed(DEVICE_PRODUCTION, &cmd.control, B))",
    );
    for seed in [OWNER, ISSUER, C] {
        assert_participant_production_err(
            &trial.project_fixture_start(&sign(&cmd, seed), unreachable_start),
            "trial .project_fixture_start(&sign(&cmd, seed), unreachable_start)",
        );
    }
    let wrong_domain =
        sign_read_request(DEVICE_ACCEPT, cmd.clone(), &hex::encode([B; 32])).unwrap();
    assert_participant_production_err(
        &trial.project_fixture_start(&wrong_domain, unreachable_start),
        "trial .project_fixture_start(&wrong_domain, unreachable_start)",
    );
    let mut edited = proof.clone();
    edited.request.factory_id.push('x');
    assert_participant_production_err(
        &trial.project_fixture_start(&edited, unreachable_start),
        "trial .project_fixture_start(&edited, unreachable_start)",
    );
    let mut edited = proof.clone();
    edited.request.recipe_id.push('x');
    assert_participant_production_err(
        &trial.project_fixture_start(&edited, unreachable_start),
        "trial .project_fixture_start(&edited, unreachable_start)",
    );
    let mut edited = proof.clone();
    edited.request.task_fence_digest[0] ^= 1;
    assert_participant_production_err(
        &trial.project_fixture_start(&edited, unreachable_start),
        "trial .project_fixture_start(&edited, unreachable_start)",
    );
    let mut edited = proof;
    edited.request.quote_digest[0] ^= 1;
    assert_participant_production_err(
        &trial.project_fixture_start(&edited, unreachable_start),
        "trial .project_fixture_start(&edited, unreachable_start)",
    );
    let mut oversized = cmd;
    oversized.factory_id = "X".repeat(5000);
    assert_participant_production_err(
        &trial.project_fixture_start(&sign(&oversized, B), unreachable_start),
        "trial .project_fixture_start(&sign(&oversized, B), unreachable_start)",
    );
    assert_eq!(world.snapshot(), before);
    assert_eq!(world.journal(), &journal);
}

#[test]
fn production_projection_pairs_only_exact_starts_and_ignores_duplicate_delivery() {
    let (world, intent, agent) = handed_over();
    let before = world.snapshot();
    let mut trial = ControlSimulation::new(&world, &intent.account_key).unwrap();
    let cmd = command(&intent, &agent);
    let proof = sign(&cmd, B);
    let task = cmd.task_fence_digest;
    let quote = cmd.quote_digest;
    // Isolated decision fixture. Mismatched price, task or partial start
    // must leave the full three-batch allowance available.
    for result in [
        Err("insufficient materials".into()),
        Ok(([0; 32], quote, 2)),
        Ok((task, [0; 32], 2)),
        Ok((task, quote, 1)),
        Ok((task, quote, 3)),
    ] {
        assert_participant_production_err(
            &trial.project_fixture_start(&proof, || result),
            "trial.project_fixture_start(&proof, || result)",
        );
        assert_eq!(
            trial.projected_production_spend(&agent, 1, &public(B), "authorize", "smelt", 3),
            Ok(3)
        );
    }
    let accepted = ControlOutcomeV1 {
        cumulative_batches: 2,
        ..expected(1)
    };
    assert_eq!(
        trial.project_fixture_start(&proof, || Ok((task, quote, 2))),
        Ok((Preview::Proposed(accepted), true))
    );
    assert_eq!(
        trial.project_fixture_start(&proof, unreachable_start),
        Ok((Preview::Replayed(accepted), false))
    );
    let mut changed = cmd.clone();
    changed.recipe_id.push('x');
    assert_eq!(
        trial
            .project_fixture_start(&sign(&changed, B), unreachable_start)
            .unwrap_err(),
        "participant control operation conflict"
    );
    let mut changed = cmd;
    changed.control.operation_id.push('x');
    assert_eq!(
        trial
            .project_fixture_start(&sign(&changed, B), unreachable_start)
            .unwrap_err(),
        "participant control quota exceeded"
    );
    assert_eq!(
        trial.projected_production_spend(&agent, 1, &public(B), "authorize", "smelt", 1),
        Ok(3)
    );
    let row = trial.into_candidate().unwrap();
    let encoded = serde_cbor::to_vec(&row).unwrap();
    let decoded: ParticipantControlV1 = serde_cbor::from_slice(&encoded).unwrap();
    assert_eq!(decoded, row);
    assert_eq!(history_digest(Some(&decoded)), history_digest(Some(&row)));
    assert_eq!(world.snapshot(), before);
}

#[test]
fn another_handover_retains_production_usage_and_revocation_never_reopens_writes() {
    let (world, intent, agent) = handed_over();
    let mut trial = ControlSimulation::new(&world, &intent.account_key).unwrap();
    let mut cmd = command(&intent, &agent);
    let original = sign(&cmd, B);
    let matching = || Ok((cmd.task_fence_digest, cmd.quote_digest, 2));
    let accepted = ControlOutcomeV1 {
        cumulative_batches: 2,
        ..expected(1)
    };
    assert_eq!(
        trial.project_fixture_start(&original, matching),
        Ok((Preview::Proposed(accepted), true))
    );
    let switch = approved(&takeover(&intent, C, "C", 1), C);
    assert_eq!(
        trial.apply(&switch),
        Ok(Preview::Proposed(ControlOutcomeV1 {
            cumulative_batches: 2,
            ..expected(2)
        }))
    );
    cmd.control.operation_id = "start-2".into();
    assert_participant_production_err(
        &trial.project_fixture_start(&sign(&cmd, B), unreachable_start),
        "trial .project_fixture_start(&sign(&cmd, B), unreachable_start)",
    );
    cmd.control.expected_generation = 2;
    assert_participant_production_err(
        &trial.project_fixture_start(&sign(&cmd, B), unreachable_start),
        "trial .project_fixture_start(&sign(&cmd, B), unreachable_start)",
    );
    let ControlChangeV1::Consume { device: target, .. } = &mut cmd.control.change else {
        unreachable!()
    };
    *target = device(C);
    assert_eq!(
        trial
            .project_fixture_start(&sign(&cmd, C), unreachable_start)
            .unwrap_err(),
        "participant control quota exceeded"
    );
    let ControlChangeV1::Consume { batches, .. } = &mut cmd.control.change else {
        unreachable!()
    };
    *batches = 1;
    assert_eq!(
        trial.project_fixture_start(&sign(&cmd, C), || Ok((
            cmd.task_fence_digest,
            cmd.quote_digest,
            1
        ))),
        Ok((
            Preview::Proposed(ControlOutcomeV1 {
                cumulative_batches: 3,
                ..expected(2)
            }),
            true
        ))
    );
    trial.apply(&revoke(&intent, 2)).unwrap();
    cmd.control.operation_id = "start-3".into();
    cmd.control.expected_generation = 3;
    assert_participant_production_err(
        &trial.project_fixture_start(&sign(&cmd, C), unreachable_start),
        "trial .project_fixture_start(&sign(&cmd, C), unreachable_start)",
    );
    // A historical match never creates a second start or a new authority.
    assert_eq!(
        trial.project_fixture_start(&original, unreachable_start),
        Ok((Preview::Replayed(accepted), false))
    );
}

#[test]
fn fresh_signatures_cannot_change_the_pinned_scope_or_extend_proof_validity() {
    let (mut world, intent, agent) = handed_over();
    let mut trial = ControlSimulation::new(&world, &intent.account_key).unwrap();
    let cmd = command(&intent, &agent);
    for edit in [
        |c: &mut ProductionIntentV1| c.control.expected_generation = 2,
        |c: &mut ProductionIntentV1| c.control.reorg_epoch += 1,
        |c: &mut ProductionIntentV1| c.control.branch_id.push('x'),
        |c: &mut ProductionIntentV1| c.control.binding_digest.push('x'),
        |c: &mut ProductionIntentV1| c.control.policy_digest.push('x'),
        |c: &mut ProductionIntentV1| c.control.account_key.push('x'),
        |c: &mut ProductionIntentV1| c.agent_id.push('x'),
        |c: &mut ProductionIntentV1| c.control.valid_from_tick = 1,
        |c: &mut ProductionIntentV1| c.control.valid_until_tick = 257,
        |c: &mut ProductionIntentV1| {
            if let ControlChangeV1::Consume { task_id, .. } = &mut c.control.change {
                task_id.push('x');
            }
        },
    ] {
        let mut changed = cmd.clone();
        edit(&mut changed);
        assert_participant_production_err(
            &trial.project_fixture_start(&sign(&changed, B), unreachable_start),
            "trial .project_fixture_start(&sign(&changed, B), unreachable_start)",
        );
    }
    world.state.time = 6;
    let mut trial = ControlSimulation::new(&world, &intent.account_key).unwrap();
    assert_eq!(
        trial
            .project_fixture_start(&sign(&cmd, B), unreachable_start)
            .unwrap_err(),
        "participant control proof outside validity"
    );
}

#[test]
fn read_only_quote_requires_fresh_confirmation_even_on_the_same_parent() {
    let (world, intent, agent) = handed_over();
    let mut trial = ControlSimulation::new(&world, &intent.account_key).unwrap();
    let mut cmd = command(&intent, &agent);
    let task = cmd.task_fence_digest;
    let quote = cmd.quote_digest;
    cmd.quote_digest = [0; 32];
    let read =
        sign_read_request(DEVICE_PRODUCTION_QUOTE, cmd.clone(), &hex::encode([B; 32])).unwrap();
    assert_eq!(trial.fixture_quote(&read, task, quote), Ok(quote));
    assert_eq!(trial.fixture_quote(&read, task, quote), Ok(quote));
    assert_participant_production_err(
        &trial.project_fixture_start(&read, unreachable_start),
        "trial .project_fixture_start(&read, unreachable_start)",
    );
    assert_participant_production_err(
        &trial.project_fixture_start(&sign(&cmd, B), unreachable_start),
        "trial .project_fixture_start(&sign(&cmd, B), unreachable_start)",
    );
    assert_eq!(
        trial.projected_production_spend(&agent, 1, &public(B), "authorize", "smelt", 3),
        Ok(3)
    );
    cmd.quote_digest = quote;
    let mut edited = read.clone();
    edited.request = cmd.clone();
    assert_participant_production_err(
        &trial.project_fixture_start(&edited, unreachable_start),
        "trial .project_fixture_start(&edited, unreachable_start)",
    );
    let confirm = sign(&cmd, B);
    assert_participant_production_err(
        &trial.fixture_quote(&confirm, task, quote),
        "trial.fixture_quote(&confirm, task, quote)",
    );
    assert_eq!(
        trial.project_fixture_start(&confirm, || Ok((task, quote, 2))),
        Ok((
            Preview::Proposed(ControlOutcomeV1 {
                cumulative_batches: 2,
                ..expected(1)
            }),
            true
        ))
    );
    assert_participant_production_err(
        &trial.fixture_quote(&read, task, quote),
        "trial.fixture_quote(&read, task, quote)",
    );
}

fn assert_participant_production_err<T, E: std::fmt::Debug>(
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
