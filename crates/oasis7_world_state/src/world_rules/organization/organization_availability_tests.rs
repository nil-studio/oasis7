use super::*;
use crate::agent_state::AgentState;
use crate::world_rules::OrganizationEstateDepositV1;
use ed25519_dalek::{Signer, SigningKey};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_formal_protocol::incremental_value::ValueIoBudget;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::CanonicalCborWorkV1;

fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 1_000_000,
        bytes_remaining: 1 << 21,
        max_depth: 64,
        max_map_keys: 1024,
        max_key_bytes: 1 << 16,
    }
}

fn quota() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 0,
        read_bytes_remaining: 0,
        write_bytes_remaining: 0,
    }
}

fn event(action_id: u64, request: &str, command: Command) -> DomainEvent {
    DomainEvent::WorldRuleCommitted {
        action_id,
        actor_id: "actor".into(),
        request_id: request.into(),
        command: WorldRuleCommandV1::OrganizationContinuity { command },
        governance_epoch: 7,
        world_binding: Some("world".into()),
    }
}

fn set_up() -> WorldState {
    let mut world = WorldState::default();
    world.agents.insert(
        "actor".into(),
        AgentCell::new(AgentState::new("actor", GeoPos::new(0, 0, 0)), 1),
    );
    let mut rules = WorldRulesStateV1::default();
    let registration: OrganizationRegistrationV1 = serde_json::from_value(serde_json::json!({
        "organization_id": "org",
        "founder_id": "actor",
        "policy_version": ORGANIZATION_CONTINUITY_POLICY_VERSION_V1,
        "enabled_at_world_tick": 4,
        "last_accounted_world_tick": 4,
        "world_binding": "world",
        "charter_hash": "charter",
        "registration_receipt": "registered",
        "manifest_root": manifest_commitment_root(&[]).unwrap(),
        "manifest_asset_refs": [],
        "designated_successors": [],
        "neutral_maintainers": [],
        "appointment_authorities": [],
        "remedy_adjudicators": [],
        "residual_share_bps": {},
    }))
    .unwrap();
    rules
        .organization_continuity
        .registrations
        .insert("org".into(), registration);
    world.world_rules = Some(rules);
    world
}

fn recorded(world: &mut WorldState, from: u64, through: u64) -> DomainEvent {
    recorded_with_channels(world, from, through, (true, false, true))
}

pub(in super::super) fn recorded_with_channels(
    world: &mut WorldState,
    from: u64,
    through: u64,
    channels: (bool, bool, bool),
) -> DomainEvent {
    let (world_writes_available, notice_available, remedy_available) = channels;
    let registration = &world
        .world_rules
        .as_ref()
        .unwrap()
        .organization_continuity
        .registrations["org"];
    // Stable original JSON transcript, fixture signed by a real Ed25519 key.
    let manifest_hash = crate::util::hash_json(&(
        "oasis7.organization-continuity.availability.v1",
        "world",
        &registration.registration_receipt,
        "org",
        &registration.charter_hash,
        "world",
        from,
        through,
        world_writes_available,
        notice_available,
        remedy_available,
    ))
    .unwrap();
    let key = SigningKey::from_bytes(&[42; 32]);
    let node = "alpha";
    let public = hex::encode(key.verifying_key().to_bytes());
    world
        .node_identity_bindings
        .insert(node.into(), public.clone());
    world.governance_finality_signer_registry = Some(crate::GovernanceFinalitySignerRegistry {
        threshold: 1,
        threshold_bps: 7_000,
        signer_bindings: BTreeMap::from([(node.into(), public)]),
        validator_stakes: BTreeMap::from([(node.into(), 9)]),
        ..Default::default()
    });
    let mut certificate = GovernanceFinalityCertificate {
        proposal_id: u64::from_str_radix(&manifest_hash[..16], 16).unwrap(),
        manifest_hash,
        consensus_height: through,
        epoch_id: 17,
        validator_set_hash: crate::util::sha256_hex(node.as_bytes()),
        stake_root: crate::util::sha256_hex(b"alpha:9"),
        threshold_bps: 7_000,
        min_unique_signers: 1,
        threshold: 0,
        signatures: BTreeMap::new(),
    };
    let signature = key.sign(&GovernanceFinalityCertificate::signing_payload_v1(
        certificate.proposal_id,
        &certificate.manifest_hash,
        through,
        certificate.epoch_id,
        &certificate.validator_set_hash,
        &certificate.stake_root,
        7_000,
        1,
        node,
    ));
    certificate.signatures.insert(
        node.into(),
        format!(
            "{}{}",
            GovernanceFinalityCertificate::SIGNATURE_PREFIX_ED25519_V1,
            hex::encode(signature.to_bytes())
        ),
    );
    let mut recorded = event(
        1,
        "rec",
        Command::RecordAvailability {
            organization_id: "org".into(),
            from_world_tick: from,
            through_world_tick: through,
            world_writes_available,
            notice_available,
            remedy_available,
            certificate,
        },
    );
    if world.agents.contains_key("owner")
        && let DomainEvent::WorldRuleCommitted { actor_id, .. } = &mut recorded
    {
        *actor_id = "owner".into();
    }
    recorded
}

fn finalize(action_id: u64, through: u64) -> DomainEvent {
    event(
        action_id,
        "final",
        Command::FinalizeAvailabilityUnknown {
            organization_id: "org".into(),
            through_world_tick: through,
        },
    )
}

pub(in super::super) fn install_fixture(
    delta: OrganizationAvailabilityDelta,
    target: &mut WorldState,
) {
    let rules = target.world_rules.as_mut().unwrap();
    apply_availability_change(
        &mut rules.organization_continuity,
        &delta.organization_id,
        delta.change,
    );
    if let Some((key, receipt)) = delta.receipt {
        rules.requests.insert(key, receipt);
    }
    if let Some((id, tick)) = delta.activity {
        target.agents.get_mut(&id).unwrap().last_active = tick;
    }
}

fn assert_hot_bytes(world: &WorldState, event: &DomainEvent, now: u64) -> WorldState {
    let mut expected = world.clone();
    PreparedWorldRule::prepare(world, event, now)
        .unwrap()
        .install(&mut expected);
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let result = ctx
        .prepare_organization_availability(
            OrganizationAvailabilityRead::from_world(world),
            event,
            now,
            1 << 20,
        )
        .unwrap()
        .unwrap();
    let bytes = result.reserved_owned_bytes();
    drop(ctx);
    assert_eq!(memory.used(), bytes);
    let mut fee = memory.reserve(0, MemoryClass::Ordinary).unwrap();
    let mut actual = world.clone();
    install_fixture(result.transfer_into(&mut fee).unwrap(), &mut actual);
    assert_eq!(
        serde_json::to_vec(&actual).unwrap(),
        serde_json::to_vec(&expected).unwrap()
    );
    assert_eq!(
        serde_cbor::to_vec(&actual).unwrap(),
        serde_cbor::to_vec(&expected).unwrap()
    );
    drop(actual);
    drop(fee);
    assert_eq!(memory.used(), 0);
    expected
}

#[test]
fn record_materializes_sparse_paid_fields_and_original_receipt() {
    let mut world = set_up();
    // The outer keys deliberately sort opposite to their embedded asset ids.
    for (map_key, deposit_id) in [("a-outer", "z-asset"), ("z-outer", "a-asset")] {
        let rules = world.world_rules.as_mut().unwrap();
        rules.organization_estate.insert(
            map_key.into(),
            OrganizationEstateDepositV1 {
                id: deposit_id.into(),
                organization_id: "org".into(),
                contributor_id: "actor".into(),
                material: "ore".into(),
                amount: 7,
                held_in_trust: true,
                disposed: false,
                effect_receipt: None,
            },
        );
        rules.requests.insert(
            deposit_id.into(),
            WorldRuleReceiptV1 {
                request_id: "deposit".into(),
                actor_id: "actor".into(),
                command: WorldRuleCommandV1::DepositOrganizationEstate {
                    organization_id: "org".into(),
                    material: "ore".into(),
                    amount: 7,
                    held_in_trust: true,
                },
                committed_at: 4,
                result_id: deposit_id.into(),
            },
        );
    }
    let rules = world.world_rules.as_ref().unwrap();
    let legacy = manifest_for_organization(&world, rules, "org").unwrap();
    assert_eq!(legacy[0].asset_ref, "a-asset");
    world
        .world_rules
        .as_mut()
        .unwrap()
        .organization_continuity
        .registrations
        .get_mut("org")
        .unwrap()
        .manifest_root = manifest_commitment_root(&legacy).unwrap();
    let event = recorded(&mut world, 5, 6);
    let state = assert_hot_bytes(&world, &event, 6);
    let rules = state.world_rules.as_ref().unwrap();
    assert_eq!(rules.organization_continuity.availability["org"].len(), 1);
    assert_eq!(
        rules.organization_continuity.availability["org"][0].evidence_status,
        OrganizationAvailabilityEvidenceStatusV1::Certified
    );
    assert_eq!(
        rules.organization_continuity.registrations["org"]
            .availability_paused_reason
            .as_deref(),
        Some("service_unavailable")
    );
    assert_eq!(
        rules.requests[&request_key("actor", "rec")].result_id,
        "org"
    );
    assert_eq!(state.agents["actor"].last_active, 6);
}

#[test]
fn system_availability_appends_then_extends_without_receipt_or_activity() {
    let mut base = set_up();
    base.gameplay_policy.blocked_agents.push("actor".into());
    let first = assert_hot_bytes(&base, &finalize(0, 6), 6);
    let second = assert_hot_bytes(&first, &finalize(0, 7), 7);
    let rules = second.world_rules.as_ref().unwrap();
    let intervals = &rules.organization_continuity.availability["org"];
    assert_eq!(intervals.len(), 1);
    assert_eq!(
        (
            intervals[0].from_world_tick,
            intervals[0].through_world_tick
        ),
        (5, 7)
    );
    assert!(rules.requests.is_empty());
    assert_eq!(second.agents["actor"].last_active, 1);
}

#[test]
fn paid_replay_uses_latest_receipt_before_scope_and_preserves_conflict_priority() {
    let mut base = set_up();
    let record = recorded(&mut base, 5, 5);
    let latest = assert_hot_bytes(&base, &record, 5);
    base.gameplay_policy.blocked_agents.push("actor".into());
    let read = OrganizationAvailabilityRead::from_rules(&base, latest.world_rules.as_ref());
    let pool = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&pool, &mut io, work(), 100_000, || false).unwrap();
    assert!(
        ctx.prepare_organization_availability(read, &record, 10, 0)
            .unwrap()
            .is_none()
    );
    let mut conflict = record.clone();
    let DomainEvent::WorldRuleCommitted {
        command:
            WorldRuleCommandV1::OrganizationContinuity {
                command:
                    Command::RecordAvailability {
                        notice_available, ..
                    },
            },
        ..
    } = &mut conflict
    else {
        unreachable!()
    };
    *notice_available = true;
    let error = ctx
        .prepare_organization_availability(read, &conflict, 10, 1 << 20)
        .unwrap_err();
    assert!(
        matches!(error, OrganizationAvailabilityError::Rejected(error)
        if matches!(&*error, WorldError::ResourceBalanceInvalid { reason } if reason == "request_content_conflict"))
    );
    assert!(!ctx.is_poisoned());
}

#[test]
fn staged_receipt_and_last_intervals_are_read_without_installation() {
    let mut base = set_up();
    let record = recorded(&mut base, 5, 5);
    let pool = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&pool, &mut io, work(), 100_000, || false).unwrap();
    let read = OrganizationAvailabilityRead::from_world(&base);
    let record_delta = ctx
        .prepare_organization_availability(read, &record, 5, 1 << 20)
        .unwrap()
        .unwrap();
    let staged = [record_delta.change()];
    let read = read.with_staged(&staged);
    assert!(
        ctx.prepare_organization_availability(read, &record, 5, 0)
            .unwrap()
            .is_none()
    );
    let unknown = ctx
        .prepare_organization_availability(read, &finalize(0, 6), 6, 1 << 20)
        .unwrap()
        .unwrap();
    assert!(matches!(
        &unknown.change().change.interval,
        OrganizationAvailabilityIntervalChange::Append(row) if row.from_world_tick == 6
    ));
    let staged = [record_delta.change(), unknown.change()];
    let extension = ctx
        .prepare_organization_availability(read.with_staged(&staged), &finalize(0, 7), 7, 1 << 20)
        .unwrap()
        .unwrap();
    let staged = [record_delta.change(), unknown.change(), extension.change()];
    let latest = ctx
        .prepare_organization_availability(read.with_staged(&staged), &finalize(0, 8), 8, 1 << 20)
        .unwrap()
        .unwrap();
    assert!(matches!(
        latest.change().change.interval,
        OrganizationAvailabilityIntervalChange::ExtendLast {
            through_world_tick: 8
        }
    ));
    let unchanged = base.world_rules.as_ref().unwrap();
    assert!(unchanged.requests.is_empty());
    assert!(unchanged.organization_continuity.availability.is_empty());
}

#[test]
fn destination_budget_exact_short_and_cancellation_are_atomic() {
    let state = set_up();
    let event = finalize(0, 6);
    let input = OrganizationAvailabilityRead::from_world(&state);
    let world_bytes = serde_cbor::to_vec(&state).unwrap();
    let mut exact = 0;
    for mode in 0..4 {
        let pool = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&pool, &mut io, work(), 100_000, || mode == 3).unwrap();
        let baseline = pool.used();
        let maximum = match mode {
            0 => 1 << 20,
            2 => exact - 1,
            _ => exact,
        };
        let result = ctx.prepare_organization_availability(input, &event, 6, maximum);
        if mode < 2 {
            let result = result.unwrap().unwrap();
            if mode == 0 {
                exact = result.reserved_owned_bytes();
            }
            assert_eq!(result.reserved_owned_bytes(), exact);
        } else {
            assert!(matches!(
                result,
                Err(OrganizationAvailabilityError::Control(_))
            ));
            assert!(ctx.is_poisoned());
        }
        assert_eq!(pool.used(), baseline);
        assert_eq!(serde_cbor::to_vec(&state).unwrap(), world_bytes);
        drop(ctx);
        assert_eq!(pool.used(), 0);
    }
}

#[test]
fn original_availability_guard_order_rejects_before_certificate_or_phase() {
    let mut world = set_up();
    let record = recorded(&mut world, 9, 7);
    match PreparedWorldRule::prepare(&world, &record, 7).unwrap_err() {
        WorldError::ResourceBalanceInvalid { reason } => {
            assert_eq!(reason, "availability_interval_not_contiguous_or_bounded")
        }
        other => panic!("{other:?}"),
    }
    world.gameplay_policy.blocked_agents.push("actor".into());
    for (blocked, expected) in [
        (true, "actor_blocked"),
        (false, "runtime_observation_is_system_only"),
    ] {
        if !blocked {
            world.gameplay_policy.blocked_agents.clear();
        }
        let event = finalize(1, 6);
        let actual = PreparedWorldRule::prepare(&world, &event, 6).unwrap_err();
        assert!(
            matches!(actual, WorldError::ResourceBalanceInvalid { reason } if reason == expected)
        );
    }
}
