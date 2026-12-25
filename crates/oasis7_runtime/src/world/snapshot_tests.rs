use super::*;
use crate::governance::{GovernanceIdentityPenaltyRecord, GovernanceIdentityPenaltyStatus};
use crate::{Action, Manifest, ProposalDecision};
use oasis7_agent_api::world_action::ResourceKind;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(label: &str) -> std::path::PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "oasis7-commitment-envelope-{label}-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir_all(&path).expect("create temp dir");
    path
}

#[test]
fn t_snapshot_commitment_envelope_v2_roundtrips_and_detects_sidecar_and_control_tampering() {
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: "alice".into(),
        pos: crate::tests::pos(1, 2),
    });
    world.step().expect("step");
    world
        .set_agent_resource_balance("alice", ResourceKind::Electricity, 500)
        .expect("fund alice");
    let proposal_id = world
        .propose_manifest_update(
            Manifest {
                version: 2,
                content: serde_json::json!({ "note": "commitment-v2" }),
            },
            "alice",
        )
        .expect("propose manifest");
    world.shadow_proposal(proposal_id).expect("shadow proposal");
    world
        .module_tick_schedule
        .insert("m.power.instance#1".into(), 12);

    let snapshot = world.snapshot();
    let env_from_world = world.commitment_envelope_v2().expect("world v2 envelope");
    let env_from_snapshot =
        WorldCommitmentEnvelope::v2_from_snapshot(&snapshot).expect("snapshot v2 envelope");
    assert_eq!(env_from_world, env_from_snapshot);
    world
        .verify_commitment_envelope(&env_from_world)
        .expect("verify against live world");

    // Directory save/load roundtrip with v2 commitment envelope
    let dir = temp_dir("v2-roundtrip");
    let saved_env = world
        .save_to_dir_with_commitment_envelope_v2(&dir)
        .expect("save with v2 envelope");
    assert_eq!(saved_env, env_from_world);
    let (restored, loaded_env) =
        World::load_from_dir_with_commitment_envelope(&dir).expect("load with v2 envelope");
    assert_eq!(loaded_env, Some(env_from_world.clone()));
    assert_eq!(restored.state(), world.state());
    let _ = fs::remove_dir_all(&dir);

    // Tamper checks on from_snapshot_with_commitment_envelope:
    // 1. Governance proposal tamper
    let mut tampered_proposal = snapshot.clone();
    tampered_proposal.proposals.clear();
    assert!(
        World::from_snapshot_with_commitment_envelope(
            tampered_proposal,
            world.journal().clone(),
            Some(&env_from_world),
        )
        .is_err()
    );

    // 2. Emergency brake tamper
    let mut tampered_brake = snapshot.clone();
    tampered_brake.governance_emergency_brake_until_tick = Some(99);
    assert!(
        World::from_snapshot_with_commitment_envelope(
            tampered_brake,
            world.journal().clone(),
            Some(&env_from_world),
        )
        .is_err()
    );

    // 3. Identity penalty tamper
    let mut tampered_penalty = snapshot.clone();
    tampered_penalty.governance_identity_penalties.insert(
        7,
        GovernanceIdentityPenaltyRecord {
            penalty_id: 7,
            target_agent_id: "alice".into(),
            evidence_hash: "e".into(),
            reason: "r".into(),
            slash_stake: 1,
            appeal_deadline_tick: 10,
            status: GovernanceIdentityPenaltyStatus::Applied,
            ..GovernanceIdentityPenaltyRecord::default()
        },
    );
    assert!(
        World::from_snapshot_with_commitment_envelope(
            tampered_penalty,
            world.journal().clone(),
            Some(&env_from_world),
        )
        .is_err()
    );

    // 4. J1 action allocator tamper
    let mut tampered_j1 = snapshot.clone();
    tampered_j1.next_action_id += 5;
    assert!(
        World::from_snapshot_with_commitment_envelope(
            tampered_j1,
            world.journal().clone(),
            Some(&env_from_world),
        )
        .is_err()
    );

    // 5. J2 module_tick_schedule tamper
    let mut tampered_j2 = snapshot.clone();
    tampered_j2
        .module_tick_schedule
        .insert("m.power.instance#1".into(), 999);
    assert!(
        World::from_snapshot_with_commitment_envelope(
            tampered_j2,
            world.journal().clone(),
            Some(&env_from_world),
        )
        .is_err()
    );
}

#[test]
fn legacy_v1_snapshot_compatibility_and_unknown_version_rejection() {
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: "legacy-agent".into(),
        pos: crate::tests::pos(0, 0),
    });
    world.step().expect("step");

    let dir = temp_dir("legacy-v1");
    world.save_to_dir(&dir).expect("save without v2 envelope");
    let (restored, loaded_env) =
        World::load_from_dir_with_commitment_envelope(&dir).expect("legacy load succeeds");
    assert!(loaded_env.is_none());
    assert_eq!(restored.state(), world.state());

    // Writing an unknown schema_version into world-commitment-envelope.json must fail closed.
    let mut bad_env = world.commitment_envelope_v2().expect("v2 envelope");
    bad_env.schema_version = 9;
    fs::write(
        dir.join(WORLD_COMMITMENT_ENVELOPE_FILE),
        serde_json::to_vec(&bad_env).expect("serialize bad env"),
    )
    .expect("write bad env");
    assert!(World::load_from_dir_with_commitment_envelope(&dir).is_err());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn rejected_action_suffix_recovers_next_id_without_reissuing_the_denied_id() {
    let mut control = World::new();
    let checkpoint_c = control.snapshot();
    let envelope_c = control.commitment_envelope_v2().expect("C envelope");
    let rejected_id = control.submit_action(Action::MoveAgent {
        agent_id: "absent-agent".into(),
        to: crate::tests::pos(1, 0),
    });
    control.step().expect("rejected action tick");
    assert!(
        control.journal().events.iter().any(|event| matches!(
            &event.body,
            crate::WorldEventBody::Domain(crate::DomainEvent::ActionRejected { action_id, .. })
                if *action_id == rejected_id
        )),
        "the denial must be a genuine journal disposition"
    );
    let next_action_id = control.snapshot().next_action_id;
    // Denied actions retain a real cause as well as a rejection payload.
    // A forged disagreement must fail rather than advance the allocator
    // using whichever identity appeared first.
    let mut tampered = control.journal().clone();
    let rejection = tampered
        .events
        .iter_mut()
        .find(|event| {
            matches!(
                &event.body,
                crate::WorldEventBody::Domain(crate::DomainEvent::ActionRejected { .. })
            )
        })
        .expect("original rejected-action event");
    rejection.caused_by = Some(crate::CausedBy::Action(rejected_id.saturating_add(1)));
    assert!(
        World::from_snapshot_with_commitment_envelope(
            checkpoint_c.clone(),
            tampered,
            Some(&envelope_c),
        )
        .is_err(),
        "replay must reject cause/payload identity mismatch"
    );

    let mut recovered = World::from_snapshot_with_commitment_envelope(
        checkpoint_c,
        control.journal().clone(),
        Some(&envelope_c),
    )
    .expect("replay original rejection");
    assert_eq!(recovered.snapshot().next_action_id, next_action_id);
    let after_replay_id = recovered.submit_action(Action::RegisterAgent {
        agent_id: "new-agent".into(),
        pos: crate::tests::pos(0, 0),
    });
    assert_eq!(after_replay_id, next_action_id);
    assert_ne!(after_replay_id, rejected_id);
}

#[test]
fn nonempty_c_to_t_event_suffix_recovery_matches_uninterrupted_branch_on_subsequent_inputs() {
    let mut control = World::new();
    for (id, x) in [("alice", 0), ("bob", 1)] {
        control.submit_action(Action::RegisterAgent {
            agent_id: id.into(),
            pos: crate::tests::pos(x, 0),
        });
        control.step().expect("register step");
        control
            .set_agent_resource_balance(id, ResourceKind::Electricity, 1_000)
            .expect("fund electricity");
        control
            .set_agent_resource_balance(id, ResourceKind::Data, 500)
            .expect("fund data");
    }
    let proposal_id = control
        .propose_manifest_update(
            Manifest {
                version: 2,
                content: serde_json::json!({ "epoch": 1 }),
            },
            "alice",
        )
        .expect("propose at C");
    control.shadow_proposal(proposal_id).expect("shadow at C");

    // Capture checkpoint C and its v2 commitment envelope.
    let checkpoint_c = control.snapshot();
    let envelope_c = control.commitment_envelope_v2().expect("envelope at C");
    let c_journal_len = checkpoint_c.journal_len;

    // Advance uninterrupted control branch from C to T (non-empty journal suffix C < T).
    control
        .approve_proposal(proposal_id, "bob", ProposalDecision::Approve)
        .expect("approve proposal in C..T");
    control
        .apply_proposal(proposal_id)
        .expect("apply proposal in C..T");
    control.submit_action(Action::MoveAgent {
        agent_id: "alice".into(),
        to: crate::tests::pos(1, 0),
    });
    control.step().expect("move step in C..T");
    control.submit_action(Action::TransferResource {
        from_agent_id: "alice".into(),
        to_agent_id: "bob".into(),
        kind: ResourceKind::Electricity,
        amount: 120,
    });
    control.step().expect("transfer step in C..T");

    let journal_at_t = control.journal().clone();
    assert!(
        journal_at_t.len() > c_journal_len,
        "suffix C..T must be non-empty"
    );

    // Recover from checkpoint C + v2 envelope + non-empty suffix C..T.
    let mut recovered = World::from_snapshot_with_commitment_envelope(
        checkpoint_c,
        journal_at_t,
        Some(&envelope_c),
    )
    .expect("recover C -> T with v2 envelope");

    // The authenticated C..T journal must reconcile the next-action allocator
    // itself. Do not borrow the uninterrupted branch's cursor as a test fix.
    assert_eq!(recovered.state(), control.state());
    assert_eq!(recovered.journal(), control.journal());
    assert_eq!(recovered.next_event_id, control.next_event_id);
    assert_eq!(recovered.next_event_id_era, control.next_event_id_era);
    assert_eq!(recovered.next_action_id_era, control.next_action_id_era);
    assert_eq!(recovered.pending_actions, control.pending_actions);
    assert_eq!(recovered.module_tick_schedule, control.module_tick_schedule);
    assert_eq!(recovered.proposals, control.proposals);
    assert_eq!(
        recovered.next_action_id, control.next_action_id,
        "replay must recover J1 action allocator without a borrowed T cursor",
    );
    assert_eq!(
        recovered
            .commitment_envelope_v2()
            .expect("recovered v2 at T"),
        control.commitment_envelope_v2().expect("control v2 at T")
    );

    // Apply identical subsequent inputs after T to both uninterrupted and recovered worlds.
    for world in [&mut control, &mut recovered] {
        world.submit_action(Action::MoveAgent {
            agent_id: "bob".into(),
            to: crate::tests::pos(2, 0),
        });
        world.step().expect("post-T move step");
        world.submit_action(Action::TransferResource {
            from_agent_id: "bob".into(),
            to_agent_id: "alice".into(),
            kind: ResourceKind::Data,
            amount: 45,
        });
        world.step().expect("post-T transfer step");
    }

    assert_eq!(recovered.next_action_id, control.next_action_id);
    assert_eq!(recovered.next_action_id_era, control.next_action_id_era);
    assert_eq!(recovered.pending_actions, control.pending_actions);
    assert_eq!(recovered.module_tick_schedule, control.module_tick_schedule);
    assert_eq!(recovered.state(), control.state());
    assert_eq!(recovered.journal(), control.journal());
    assert_eq!(
        recovered
            .commitment_envelope_v2()
            .expect("recovered post-T v2"),
        control.commitment_envelope_v2().expect("control post-T v2")
    );
}

#[test]
fn rejected_action_rollover_c_to_t_recovery_accepts_next_submission() {
    let mut uninterrupted = World::new();
    uninterrupted.next_action_id = u64::MAX;
    uninterrupted.next_action_id_era = 11;
    let checkpoint_c = uninterrupted.snapshot();
    let envelope_c = uninterrupted
        .commitment_envelope_v2()
        .expect("checkpoint C commitment");

    // The last ID of the old era must be physically rejected in the
    // nonempty authenticated C..T journal, not inferred from event count.
    let rejected = uninterrupted.submit_action(Action::MoveAgent {
        agent_id: "absent-agent".into(),
        to: crate::tests::pos(1, 0),
    });
    assert_eq!(rejected, u64::MAX);
    uninterrupted.step().expect("rejected rollover tick");
    assert!(uninterrupted.journal().events.iter().any(|event| matches!(
        &event.body,
        crate::WorldEventBody::Domain(crate::DomainEvent::ActionRejected { action_id, .. })
            if *action_id == rejected
    )));
    assert_eq!(uninterrupted.next_action_id, 1);
    assert_eq!(uninterrupted.next_action_id_era, 12);

    let mut recovered = World::from_snapshot_with_commitment_envelope(
        checkpoint_c,
        uninterrupted.journal().clone(),
        Some(&envelope_c),
    )
    .expect("recover last old-era rejection from original C..T journal");
    assert_eq!(recovered.next_action_id, 1);
    assert_eq!(recovered.next_action_id_era, 12);
    assert_eq!(recovered.pending_actions, uninterrupted.pending_actions);

    // An unchanged subsequent business input must allocate ID 1 in the
    // new era on BOTH branches, with identical outcome and commitment.
    for world in [&mut uninterrupted, &mut recovered] {
        assert_eq!(
            world.submit_action(Action::RegisterAgent {
                agent_id: "new-agent".into(),
                pos: crate::tests::pos(0, 0),
            }),
            1
        );
        world.step().expect("first new-era nonempty action");
    }
    assert_eq!(recovered.next_action_id, uninterrupted.next_action_id);
    assert_eq!(
        recovered.next_action_id_era,
        uninterrupted.next_action_id_era
    );
    assert_eq!(recovered.state(), uninterrupted.state());
    assert_eq!(recovered.journal(), uninterrupted.journal());
    assert_eq!(
        recovered
            .commitment_envelope_v2()
            .expect("recovered new-era commitment"),
        uninterrupted
            .commitment_envelope_v2()
            .expect("uninterrupted new-era commitment")
    );
}

#[test]
fn nonempty_c_to_t_j2_module_wake_clear_recovery_matches_uninterrupted_branch() {
    use oasis7_wasm_abi::{
        ModuleCallFailure, ModuleCallRequest, ModuleOutput, ModuleSandbox,
        ModuleTickLifecycleDirective,
    };
    use std::collections::BTreeMap;

    type TickScriptEntry = (Option<Vec<u8>>, ModuleTickLifecycleDirective);

    struct ScriptedTickSandbox {
        // (module_id, world_time) -> (new_state, directive)
        script: BTreeMap<(String, u64), TickScriptEntry>,
        calls: Vec<(String, String)>,
    }

    impl ModuleSandbox for ScriptedTickSandbox {
        fn call(&mut self, request: &ModuleCallRequest) -> Result<ModuleOutput, ModuleCallFailure> {
            self.calls
                .push((request.module_id.clone(), request.trace_id.clone()));
            let time = serde_cbor::from_slice::<oasis7_wasm_abi::ModuleCallInput>(&request.input)
                .map(|input| input.ctx.time)
                .unwrap_or(0);
            let (new_state, directive) = self
                .script
                .get(&(request.module_id.clone(), time))
                .cloned()
                .unwrap_or((None, ModuleTickLifecycleDirective::Suspend));
            Ok(ModuleOutput {
                new_state,
                effects: Vec::new(),
                emits: Vec::new(),
                tick_lifecycle: Some(directive),
                output_bytes: 0,
            })
        }
    }

    let mut control = World::new();
    control.set_policy(crate::PolicySet::allow_all());
    for (id, x) in [("alice", 0), ("bob", 1)] {
        control.submit_action(Action::RegisterAgent {
            agent_id: id.into(),
            pos: crate::tests::pos(x, 0),
        });
        control.step().expect("register agent");
        control
            .set_agent_resource_balance(id, ResourceKind::Electricity, 1_000)
            .expect("fund electricity");
        control
            .set_agent_resource_balance(id, ResourceKind::Data, 500)
            .expect("fund data");
    }

    let wasm_bytes = b"j2-wake-clear-recovery-module";
    let wasm_hash = crate::util::sha256_hex(wasm_bytes);
    control
        .register_module_artifact(wasm_hash.clone(), wasm_bytes)
        .expect("register artifact");

    let make_manifest = |module_id: &str, kind: crate::ModuleKind| crate::ModuleManifest {
        module_id: module_id.to_string(),
        name: module_id.to_string(),
        version: "0.1.0".to_string(),
        kind: kind.clone(),
        role: crate::ModuleRole::Domain,
        wasm_hash: wasm_hash.clone(),
        interface_version: "wasm-1".to_string(),
        abi_contract: crate::ModuleAbiContract::default(),
        exports: vec![kind.entrypoint().to_string()],
        subscriptions: vec![crate::ModuleSubscription {
            event_kinds: Vec::new(),
            action_kinds: Vec::new(),
            stage: Some(crate::ModuleSubscriptionStage::Tick),
            filters: None,
        }],
        required_caps: Vec::new(),
        artifact_identity: Some(crate::tests::signed_test_artifact_identity(
            wasm_hash.as_str(),
        )),
        limits: crate::ModuleLimits::unbounded(),
    };

    let wake_manifest = make_manifest("m.tick.wake", crate::ModuleKind::Pure);
    let clear_manifest = make_manifest("m.tick.clear", crate::ModuleKind::Reducer);
    let changes = crate::ModuleChangeSet {
        register: vec![wake_manifest.clone(), clear_manifest.clone()],
        activate: vec![
            crate::ModuleActivation {
                module_id: wake_manifest.module_id.clone(),
                version: wake_manifest.version.clone(),
            },
            crate::ModuleActivation {
                module_id: clear_manifest.module_id.clone(),
                version: clear_manifest.version.clone(),
            },
        ],
        ..crate::ModuleChangeSet::default()
    };
    let mut content = serde_json::Map::new();
    content.insert(
        "module_changes".to_string(),
        serde_json::to_value(&changes).expect("encode module changes"),
    );
    let proposal_id = control
        .propose_manifest_update(
            Manifest {
                version: 2,
                content: serde_json::Value::Object(content),
            },
            "alice",
        )
        .expect("propose tick modules");
    control.shadow_proposal(proposal_id).expect("shadow");
    control
        .approve_proposal(proposal_id, "bob", ProposalDecision::Approve)
        .expect("approve");
    control.apply_proposal(proposal_id).expect("apply");

    let mut script = BTreeMap::new();
    // At C (t=2): m.tick.wake -> wake at t=3, m.tick.clear -> wake at t=5.
    script.insert(
        ("m.tick.wake".to_string(), 2),
        (
            None,
            ModuleTickLifecycleDirective::WakeAfterTicks { ticks: 1 },
        ),
    );
    script.insert(
        ("m.tick.clear".to_string(), 2),
        (
            Some(b"clear-init".to_vec()),
            ModuleTickLifecycleDirective::WakeAfterTicks { ticks: 3 },
        ),
    );
    // In C..T:
    // t=3: only m.tick.wake is due -> wakes at t=5.
    script.insert(
        ("m.tick.wake".to_string(), 3),
        (
            None,
            ModuleTickLifecycleDirective::WakeAfterTicks { ticks: 2 },
        ),
    );
    // t=5: both m.tick.wake (wakes at t=7) and m.tick.clear (suspends/clears).
    script.insert(
        ("m.tick.wake".to_string(), 5),
        (
            None,
            ModuleTickLifecycleDirective::WakeAfterTicks { ticks: 2 },
        ),
    );
    script.insert(
        ("m.tick.clear".to_string(), 5),
        (
            Some(b"clear-done".to_vec()),
            ModuleTickLifecycleDirective::Suspend,
        ),
    );
    // Post-T:
    // t=7: only m.tick.wake is due -> suspends/clears.
    script.insert(
        ("m.tick.wake".to_string(), 7),
        (None, ModuleTickLifecycleDirective::Suspend),
    );

    let mut control_sandbox = ScriptedTickSandbox {
        script: script.clone(),
        calls: Vec::new(),
    };
    assert_eq!(
        control
            .route_tick_to_modules(&mut control_sandbox)
            .expect("initial schedule at t=2"),
        2
    );
    assert_eq!(control.module_tick_schedule.get("m.tick.wake"), Some(&3));
    assert_eq!(control.module_tick_schedule.get("m.tick.clear"), Some(&5));

    // Capture checkpoint C and v2 envelope.
    let checkpoint_c = control.snapshot();
    let envelope_c = control.commitment_envelope_v2().expect("envelope at C");
    let c_journal_len = checkpoint_c.journal_len;

    // Advance C -> T across ticks 3, 4, 5 (t=3 only wake due; t=4 none; t=5 wake+clear).
    for _ in 0..3 {
        control
            .step_with_modules(&mut control_sandbox)
            .expect("step C..T");
    }
    assert_eq!(control.state().time, 5);
    assert_eq!(control.module_tick_schedule.get("m.tick.wake"), Some(&7));
    assert!(!control.module_tick_schedule.contains_key("m.tick.clear"));

    let journal_at_t = control.journal().clone();
    assert!(journal_at_t.len() > c_journal_len);

    // Recover from C + v2 envelope + non-empty C..T journal.
    let mut recovered = World::from_snapshot_with_commitment_envelope(
        checkpoint_c.clone(),
        journal_at_t.clone(),
        Some(&envelope_c),
    )
    .expect("recover C -> T with J2 wake/clear");

    assert_eq!(recovered.module_tick_schedule, control.module_tick_schedule);
    assert_eq!(recovered.state(), control.state());
    assert_eq!(recovered.journal(), control.journal());
    assert_eq!(
        recovered
            .commitment_envelope_v2()
            .expect("recovered v2 at T"),
        control.commitment_envelope_v2().expect("control v2 at T")
    );

    // Tampering with a replayed ModuleTickScheduleUpdated event must diverge at T.
    let mut tampered_journal = journal_at_t;
    let schedule_event = tampered_journal
        .events
        .iter_mut()
        .rev()
        .find(|event| {
            matches!(
                &event.body,
                crate::WorldEventBody::Domain(
                    crate::DomainEvent::ModuleTickScheduleUpdated { instance_id, .. }
                ) if instance_id == "m.tick.wake"
            )
        })
        .expect("ModuleTickScheduleUpdated event in C..T");
    schedule_event.body =
        crate::WorldEventBody::Domain(crate::DomainEvent::ModuleTickScheduleUpdated {
            instance_id: "m.tick.wake".to_string(),
            next_tick: Some(99),
        });
    let tampered_recovered = World::from_snapshot_with_commitment_envelope(
        checkpoint_c,
        tampered_journal,
        Some(&envelope_c),
    )
    .expect("replay tampered schedule event");
    assert_ne!(
        tampered_recovered
            .commitment_envelope_v2()
            .expect("tampered v2"),
        control.commitment_envelope_v2().expect("control v2")
    );

    // Execute identical subsequent inputs after T on both branches (ticks 6, 7, 8).
    control_sandbox.calls.clear();
    let mut recovered_sandbox = ScriptedTickSandbox {
        script,
        calls: Vec::new(),
    };
    for _ in 0..3 {
        control
            .step_with_modules(&mut control_sandbox)
            .expect("control post-T step");
        recovered
            .step_with_modules(&mut recovered_sandbox)
            .expect("recovered post-T step");
    }

    assert_eq!(recovered_sandbox.calls, control_sandbox.calls);
    assert_eq!(control_sandbox.calls.len(), 1);
    assert_eq!(control_sandbox.calls[0].0, "m.tick.wake");
    assert!(recovered.module_tick_schedule.is_empty());
    assert_eq!(recovered.module_tick_schedule, control.module_tick_schedule);
    assert_eq!(recovered.state(), control.state());
    assert_eq!(recovered.journal(), control.journal());
    assert_eq!(
        recovered
            .commitment_envelope_v2()
            .expect("recovered post-T v2"),
        control.commitment_envelope_v2().expect("control post-T v2")
    );
}
