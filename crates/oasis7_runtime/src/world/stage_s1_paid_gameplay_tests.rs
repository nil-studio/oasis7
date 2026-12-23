use super::*;
use crate::{
    AgentLocationAuthorityV1, FactoryConstructionPowerMode, FactoryConstructionPowerProfileV1,
    FactoryProfileV1, FactorySiteAuthorityV1, LocationAnchorV1,
};
use ed25519_dalek::SigningKey;
use oasis7_agent_api::world_action::{MaterialLedgerId, ResourceKind};
use oasis7_proto::{
    orthogonal_intent::{SessionDelegationCert, world_wire_id},
    viewer::GameplayActionRequest,
};

const LOCATION: &str = "native-smelter-location";
const COMMIT_TICK: u64 = 2;

pub(in crate::world) fn funded_smelter() -> (World, IntentEnvelope) {
    funded_factory(
        ACTION_BUILD_SMELTER_MK1,
        FACTORY_SMELTER_MK1,
        SMELTER_SITE,
        false,
    )
}

#[cfg(feature = "test_tier_full")]
pub(in crate::world) fn funded_pair() -> (World, IntentEnvelope) {
    funded_factory(
        ACTION_BUILD_SMELTER_MK1,
        FACTORY_SMELTER_MK1,
        SMELTER_SITE,
        true,
    )
}

fn fund_site(world: &mut World, builder: &str, factory: &str, site: &str) {
    world
        .set_factory_site_authority(FactorySiteAuthorityV1 {
            site_id: site.into(),
            location_id: LOCATION.into(),
            owner_agent_id: builder.to_owned(),
            authorized_agent_ids: Vec::new(),
            chunk_ready: true,
            active: true,
            authority_revision: 1,
            registered_at: 0,
        })
        .unwrap();
    let spec = crate::builtin_factory_spec(factory, factory).unwrap();
    world
        .upsert_factory_profile(FactoryProfileV1 {
            factory_id: spec.factory_id.clone(),
            tier: spec.tier,
            recipe_slots: spec.recipe_slots,
            tags: spec.tags.clone(),
        })
        .unwrap();
    world
        .set_factory_construction_power_profile(FactoryConstructionPowerProfileV1 {
            factory_id: spec.factory_id,
            factory_kind: factory.into(),
            source_module_id: None,
            electricity_amount: 10,
            mode: FactoryConstructionPowerMode::StartOnlySink,
            authority_revision: 1,
            active: true,
        })
        .unwrap();
    let ledger = MaterialLedgerId::agent(builder);
    for stack in spec.build_cost {
        let prior = world.ledger_material_balance(&ledger, &stack.kind);
        world
            .set_ledger_material_balance(ledger.clone(), &stack.kind, prior + stack.amount + 1)
            .unwrap();
    }
}

fn funded_factory(
    action: &str,
    factory: &str,
    site: &str,
    settled: bool,
) -> (World, IntentEnvelope) {
    let mut world = super::super::participant_tests::fixture();
    if settled {
        // Model a retained starter settlement after its original line was retired.
        world.state.industry_progress.starter_industrial_milestone =
            Some(crate::StarterIndustrialMilestoneV1 {
                settlement_summary: None,
                committed_recipe_origin: None,
                profile_id: crate::STARTER_INDUSTRIAL_PROFILE_ID.into(),
                profile_revision: crate::STARTER_INDUSTRIAL_PROFILE_REVISION,
                factory_id: crate::STARTER_SMELTER_FACTORY_ID.into(),
                recipe_id: crate::STARTER_SMELTER_RECIPE_ID.into(),
                output_ledger: MaterialLedgerId::site("site-smelter"),
                settlement_job_id: 1,
                settled_at: 0,
            });
    }
    world
        .install_private_participant_fixture_policy(super::super::participant_tests::policy())
        .unwrap();
    let (request, admission) =
        super::super::participant_tests::request("smelter-owner", "smelter-setup");
    let participant = world
        .apply_participant_registration(&request, &admission, "main", 0)
        .unwrap();
    let builder = &participant.agent_id;
    world
        .set_agent_resource_balance(builder, ResourceKind::Electricity, 42)
        .unwrap();
    world
        .set_location_anchor(LocationAnchorV1 {
            location_id: LOCATION.into(),
            active: true,
            authority_revision: 1,
            effective_at: 0,
        })
        .unwrap();
    world
        .set_agent_location_authority(AgentLocationAuthorityV1 {
            agent_id: builder.clone(),
            location_id: LOCATION.into(),
            active: true,
            authority_revision: 1,
            effective_at: 0,
        })
        .unwrap();
    fund_site(&mut world, builder, factory, site);
    if settled && factory == FACTORY_SMELTER_MK1 {
        fund_site(&mut world, builder, FACTORY_ASSEMBLER_MK1, ASSEMBLER_SITE);
    }
    let master = SigningKey::from_bytes(&[72; 32]);
    let session = SigningKey::from_bytes(&[90; 32]);
    let mut cert = SessionDelegationCert {
        world_id: world_wire_id(&participant.world_id, &participant.genesis_digest),
        actor_id: master.verifying_key().to_bytes(),
        session_pubkey: session.verifying_key().to_bytes(),
        session_epoch: 0,
        issued_at_tick: 0,
        expires_at_tick: 100,
        allowed_scope_mask: SCOPE_GAMEPLAY,
        max_quota_spend: 100,
        master_signature: [0; 64],
    };
    cert.sign(&master).unwrap();
    let registration = Box::new(world)
        .prepare_stage_s1_paid_session_registration(&cert.encode(), 1)
        .unwrap();
    assert_eq!(registration.events().len(), 1);
    let world = registration.install();
    assert_stage_s1_world_err(
        Box::new(world.as_ref().clone())
            .prepare_stage_s1_paid_session_registration(&cert.encode(), 2),
        "Box::new(world.as_ref().clone()) .prepare_stage_s1_paid_session_registra",
    );
    let mut original = IntentEnvelope {
        world_id: cert.world_id,
        actor_id: cert.actor_id,
        session_epoch: cert.session_epoch,
        client_seq: 1,
        max_tick_expiry: COMMIT_TICK,
        action: GameplayActionRequest {
            action_id: action.into(),
            target_agent_id: builder.clone(),
            actor_agent_id: None,
            player_id: participant.owner_binding,
            public_key: None,
            auth: None,
        },
        blob_refs: Default::default(),
        signature: [0; 64],
    };
    original.sign(&session).unwrap();
    (*world, original)
}

pub(in crate::world) fn verified<'a>(
    world: &World,
    original: &IntentEnvelope,
    wire: &'a [u8],
) -> VerifiedIntent<'a> {
    let view = world
        .stage_s1_session_authority(original.world_id, original.actor_id, COMMIT_TICK)
        .unwrap()
        .unwrap();
    VerifiedIntent {
        world_wire_id: original.world_id,
        actor_pubkey: original.actor_id,
        session_epoch: original.session_epoch,
        client_seq: original.client_seq,
        max_tick_expiry: original.max_tick_expiry,
        signed_bytes: wire,
        delegation: DelegationLimits {
            session_pubkey: view.session_pubkey,
            certificate_digest: view.certificate_digest,
            allowed_scope_mask: view.allowed_scope_mask,
            max_quota_spend: view.max_quota_spend,
        },
    }
}

#[test]
fn native_signed_smelter_commits_actual_debit_and_deterministic_receipt() {
    assert_native_build(funded_smelter(), FACTORY_SMELTER_MK1, SMELTER_SITE);
}

#[test]
fn native_signed_assembler_commits_only_at_its_own_site() {
    let (world, original) = funded_factory(
        ACTION_BUILD_ASSEMBLER_MK1,
        FACTORY_ASSEMBLER_MK1,
        ASSEMBLER_SITE,
        false,
    );
    // Supply and power alone cannot unlock the second factory.
    let wire = original.encode().unwrap();
    let intent = verified(&world, &original, &wire);
    assert!(
        world
            .state
            .starter_industrial_feasibility()
            .disabled_reason()
            .is_some()
    );
    assert_stage_s1_world_err(
        Box::new(world.clone()).prepare_stage_s1_paid_gameplay(
            &intent,
            &original.action.player_id,
            factory_action(&original).unwrap(),
            COMMIT_TICK,
        ),
        "Box::new(world.clone()) .prepare_stage_s1_paid_gameplay( &intent, &origi",
    );
    let (world, original) = funded_factory(
        ACTION_BUILD_ASSEMBLER_MK1,
        FACTORY_ASSEMBLER_MK1,
        ASSEMBLER_SITE,
        true,
    );
    assert!(
        world
            .state
            .starter_industrial_feasibility()
            .disabled_reason()
            .is_none()
    );
    assert_native_build((world, original), FACTORY_ASSEMBLER_MK1, ASSEMBLER_SITE);
}

fn assert_native_build((world, original): (World, IntentEnvelope), factory: &str, site: &str) {
    let action = factory_action(&original).unwrap();
    let wire = original.encode().unwrap();
    let intent = verified(&world, &original, &wire);
    let player = &original.action.player_id;
    let builder = &original.action.target_agent_id;
    let mut substituted = action.clone();
    let Action::BuildFactory { site_id, spec, .. } = &mut substituted else {
        panic!("expected a native build")
    };
    assert_eq!(site_id.as_str(), site);
    assert_eq!(spec.factory_id, factory);
    *site_id = if site == SMELTER_SITE {
        ASSEMBLER_SITE
    } else {
        SMELTER_SITE
    }
    .to_owned();
    assert_stage_s1_world_err(
        Box::new(world.clone()).prepare_stage_s1_paid_gameplay(
            &intent,
            player,
            substituted,
            COMMIT_TICK,
        ),
        "Box::new(world.clone()) .prepare_stage_s1_paid_gameplay(&intent, player,",
    );
    let checkpoint = world.snapshot();
    let original_journal = world.journal().clone();
    let prepared = Box::new(world)
        .prepare_stage_s1_paid_gameplay(&intent, player, action.clone(), COMMIT_TICK)
        .unwrap();
    assert_eq!(prepared.receipt().outcome_code, 0);
    assert_eq!(
        prepared.receipt().original_intent_digest,
        *blake3::hash(&wire).as_bytes()
    );
    let jobs = &prepared.world().state().pending_factory_builds;
    assert_eq!(jobs.len(), 1);
    let job = jobs.values().next().unwrap();
    let ledger = MaterialLedgerId::agent(builder.as_str());
    let mut removed = 10;
    for stack in &job.spec.build_cost {
        assert_eq!(
            prepared
                .world()
                .ledger_material_balance(&ledger, &stack.kind),
            1
        );
        removed += u64::try_from(stack.amount).unwrap();
    }
    assert_eq!(
        prepared
            .world()
            .agent_resource_balance(builder, ResourceKind::Electricity)
            .unwrap(),
        32
    );
    assert_eq!(prepared.spend(), removed);
    assert_eq!(
        prepared
            .world()
            .stage_s1_session_authority(original.world_id, original.actor_id, COMMIT_TICK)
            .unwrap()
            .unwrap()
            .cumulative_quota_spend,
        removed
    );
    let rerun = Box::new(World::from_snapshot(checkpoint, original_journal).unwrap())
        .prepare_stage_s1_paid_gameplay(&intent, player, action, COMMIT_TICK)
        .unwrap();
    assert_eq!(rerun.events(), prepared.events());
    assert_eq!(rerun.receipt(), prepared.receipt());
    assert_eq!(
        rerun.world().commitment_envelope_v2().unwrap(),
        prepared.world().commitment_envelope_v2().unwrap(),
    );
}

#[test]
fn native_signed_smelter_rejects_substitute_player_and_forged_session() {
    let (world, mut original) = funded_smelter();
    let action = factory_action(&original).unwrap();
    let wire = original.encode().unwrap();
    let intent = verified(&world, &original, &wire);
    assert_stage_s1_world_err(
        Box::new(world.clone()).prepare_stage_s1_paid_gameplay(
            &intent,
            "another-player",
            action.clone(),
            COMMIT_TICK,
        ),
        "Box::new(world.clone()) .prepare_stage_s1_paid_gameplay(&intent, \"anothe",
    );
    let attached_legacy_world = world.clone();
    *attached_legacy_world.persistence_dir.borrow_mut() = Some("legacy-journal".into());
    assert_stage_s1_world_err(
        Box::new(attached_legacy_world).prepare_stage_s1_paid_gameplay(
            &intent,
            &original.action.player_id,
            action.clone(),
            COMMIT_TICK,
        ),
        "Box::new(attached_legacy_world) .prepare_stage_s1_paid_gameplay( &intent",
    );
    original.signature[0] ^= 1;
    let wire = original.encode().unwrap();
    let intent = verified(&world, &original, &wire);
    assert_stage_s1_world_err(
        Box::new(world).prepare_stage_s1_paid_gameplay(
            &intent,
            &original.action.player_id,
            action,
            COMMIT_TICK,
        ),
        "Box::new(world) .prepare_stage_s1_paid_gameplay( &intent, &original.acti",
    );
}

#[test]
fn expired_signed_gameplay_preserves_world_and_binds_the_exact_original() {
    use oasis7_proto::orthogonal_intent::{BlobKind, BlobRef};
    let (world, mut original) = funded_smelter();
    original
        .blob_refs
        .push(BlobRef {
            cid: [7; 32],
            byte_len: 20,
            kind: BlobKind::Blueprint,
        })
        .unwrap();
    original.sign(&SigningKey::from_bytes(&[90; 32])).unwrap();
    let wire = original.encode().unwrap();
    let mut intent = verified(&world, &original, &wire);
    // This exact signed request is fresh at the boundary. Unlike expiry,
    // the asset-free entry must refuse it without a matching lease.
    assert!(matches!(
        Box::new(world.clone()).prepare_stage_s1_paid_gameplay(
            &intent, &original.action.player_id, factory_action(&original).unwrap(), COMMIT_TICK,
        ),
        Err(WorldError::DistributedValidationFailed { reason })
            if reason == "factory input lease differs from signed references"
    ));
    let prepare = |intent: &VerifiedIntent<'_>, tick| {
        Box::new(world.clone()).prepare_stage_s1_expired_gameplay(intent, tick)
    };
    assert_stage_s1_world_err(
        prepare(&intent, COMMIT_TICK),
        "prepare(&intent, COMMIT_TICK)",
    );
    assert_stage_s1_world_err(prepare(&intent, 101), "prepare(&intent, 101)");
    let tick = COMMIT_TICK + 1;
    let prepared = prepare(&intent, tick).unwrap();
    assert!(prepared.events().is_empty());
    assert_eq!(prepared.spend(), 0);
    assert_eq!(
        prepared.world().commitment_envelope_v2().unwrap(),
        world.commitment_envelope_v2().unwrap()
    );
    let receipt = prepared.receipt();
    assert_eq!(receipt.outcome_code, 1);
    assert_eq!(
        receipt.original_intent_digest,
        *blake3::hash(&wire).as_bytes()
    );
    assert_eq!(receipt, prepare(&intent, tick).unwrap().receipt());
    assert_ne!(
        receipt.receipt_hash,
        prepare(&intent, tick + 1).unwrap().receipt().receipt_hash
    );
    intent.client_seq += 1;
    assert_stage_s1_world_err(prepare(&intent, tick), "prepare(&intent, tick)");
    original.signature[0] ^= 1;
    let forged = original.encode().unwrap();
    assert_stage_s1_world_err(
        prepare(&verified(&world, &original, &forged), tick),
        "prepare(&verified(&world, &original, &forged), tick)",
    );
}

#[test]
fn native_revocation_removes_the_session_even_after_expiry_and_cannot_append_twice() {
    let (world, original) = funded_smelter();
    let wire = original.encode().unwrap();
    let intent = verified(&world, &original, &wire);
    let mut request = SessionRevocation {
        world_id: original.world_id,
        actor_id: original.actor_id,
        revoked_epoch: 0,
        revocation_nonce: 1,
        signature: [0; 64],
    };
    request.sign(&SigningKey::from_bytes(&[72; 32])).unwrap();
    let bytes = request.encode();
    let mut forged = bytes;
    forged[127] ^= 1;
    assert_stage_s1_world_err(
        Box::new(world.clone()).prepare_stage_s1_paid_session_revocation(&forged, 2),
        "Box::new(world.clone()) .prepare_stage_s1_paid_session_revocation(&forge",
    );
    for tick in [2, 101] {
        let pending = Box::new(world.clone())
            .prepare_stage_s1_paid_session_revocation(&bytes, tick)
            .unwrap();
        let [event] = pending.events() else {
            panic!("one native revocation")
        };
        assert!(
            matches!(&event.body,WorldEventBody::CapabilityAuthorization(
            CapabilityAuthorizationEvent::SessionDelegationRevoked{revocation_bytes,host_tick}
        ) if revocation_bytes.as_slice() == bytes && *host_tick == tick)
        );
        let after = pending.install();
        let view = after
            .stage_s1_session_authority(original.world_id, original.actor_id, tick)
            .unwrap()
            .unwrap();
        assert!(!view.active);
        assert_eq!(view.active_session_epoch, 1);
        assert_eq!(view.next_registration_epoch, Some(1));
        assert_eq!(view.next_revocation_nonce, Some(2));
        assert_stage_s1_world_err(
            after.validate_stage_s1_prepared_delegation(&intent, tick, SCOPE_GAMEPLAY, 0),
            "after .validate_stage_s1_prepared_delegation(&intent, tick, SCOPE_GAMEPL",
        );
        assert_stage_s1_world_err(
            after.prepare_stage_s1_paid_session_revocation(&bytes, tick + 1),
            "after .prepare_stage_s1_paid_session_revocation(&bytes, tick + 1)",
        );
    }
}

fn assert_stage_s1_world_err<T>(result: Result<T, crate::WorldError>, context: &str) {
    let Err(err) = result else {
        panic!("expected Stage S1 WorldError ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty WorldError"
    );
}
