use super::*;
use crate::agent_state::AgentState;
use crate::gameplay_state::StarterOcClaimState;
use crate::world_rules::{OrganizationEstateDepositV1, request_key};
use crate::{AgentCell, EconomicContractState, GovernanceProposalState, GovernanceProposalStatus};
use oasis7_agent_api::world_action::{GeoPos, ResourceKind, world_rule_proposal_description};
use oasis7_formal_protocol::incremental_value::ValueIoBudget;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::CanonicalCborWorkV1;

const LIMIT: usize = 1 << 24;

pub(in super::super) fn io() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 0,
        read_bytes_remaining: 0,
        write_bytes_remaining: 0,
    }
}

pub(in super::super) fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 1 << 23,
        bytes_remaining: 1 << 24,
        max_depth: 64,
        max_map_keys: 1 << 16,
        max_key_bytes: 1 << 16,
    }
}

pub(in super::super) fn fixture() -> WorldState {
    let mut state = WorldState::default();
    for (id, player) in [
        ("owner", "founder-player"),
        ("member", "member-player"),
        ("external", "external-player"),
    ] {
        state.agents.insert(
            id.into(),
            AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), 1),
        );
        state.starter_oc_claims.insert(
            id.into(),
            StarterOcClaimState {
                agent_id: id.into(),
                player_id: player.into(),
                claimed_at: 1,
                ..Default::default()
            },
        );
    }
    let charter = OrganizationContinuityCharterV1 {
        schema: "organization-continuity-v1".into(),
        designated_successors: vec!["member".into()],
        neutral_maintainers: vec!["external".into()],
        appointment_authorities: BTreeSet::from(["owner".into()]),
        remedy_adjudicators: BTreeSet::from(["external".into()]),
        activity_source_policy: ORGANIZATION_ACTIVITY_SOURCE_POLICY_V1.into(),
        residual_share_bps: BTreeMap::from([("owner".into(), 5000), ("member".into(), 5000)]),
    };
    state.alliances.insert(
        "org".into(),
        crate::AllianceState {
            alliance_id: "org".into(),
            members: vec!["owner".into(), "member".into()],
            charter: serde_json::to_string(&charter).unwrap(),
            formed_by_agent_id: "owner".into(),
            formed_at: 1,
        },
    );
    for id in ["contract-a", "contract-b"] {
        state.economic_contracts.insert(
            id.into(),
            EconomicContractState {
                contract_id: id.into(),
                creator_agent_id: "owner".into(),
                counterparty_agent_id: "external".into(),
                fulfillment_kind: crate::EconomicContractFulfillmentKind::AtomicExchange,
                settlement_kind: ResourceKind::Electricity,
                settlement_amount: 10,
                reputation_stake: 0,
                expires_at: 100,
                description: "canonical \"terms\"".into(),
                status: crate::EconomicContractStatus::Accepted,
                accepted_at: Some(1),
                settled_at: None,
                settlement_success: None,
                transfer_amount: 0,
                tax_amount: 0,
                settlement_notes: None,
            },
        );
    }
    state
}

pub(in super::super) fn attach_estate(state: &mut WorldState) {
    // Persisted keys need not match the embedded asset id sort order.
    let mut rules = WorldRulesStateV1::default();
    for (key, id) in [("first", "z-asset"), ("second", "a-asset")] {
        rules.organization_estate.insert(
            key.into(),
            OrganizationEstateDepositV1 {
                id: id.into(),
                organization_id: "org".into(),
                contributor_id: "member".into(),
                material: "ore".into(),
                amount: 7,
                held_in_trust: true,
                disposed: false,
                effect_receipt: (id == "z-asset").then(|| "estate-effect".into()),
            },
        );
        rules.requests.insert(
            id.into(),
            WorldRuleReceiptV1 {
                request_id: "deposit".into(),
                actor_id: "member".into(),
                command: WorldRuleCommandV1::DepositOrganizationEstate {
                    organization_id: "org".into(),
                    material: "ore".into(),
                    amount: 7,
                    held_in_trust: true,
                },
                committed_at: 1,
                result_id: id.into(),
            },
        );
    }
    state.world_rules = Some(rules);
}

pub(in super::super) fn event(action_id: u64, request: &str, command: Command) -> DomainEvent {
    DomainEvent::WorldRuleCommitted {
        action_id,
        actor_id: "owner".into(),
        request_id: request.into(),
        governance_epoch: 0,
        command: WorldRuleCommandV1::OrganizationContinuity { command },
        world_binding: Some("world".into()),
    }
}

pub(in super::super) fn approve(state: &mut WorldState, event: &DomainEvent) {
    let DomainEvent::WorldRuleCommitted { command, .. } = event else {
        unreachable!()
    };
    let proposal = command.governance_proposal().unwrap();
    state.governance_proposals.insert(
        proposal.into(),
        GovernanceProposalState {
            proposal_key: proposal.into(),
            proposer_agent_id: "owner".into(),
            title: "Approval".into(),
            description: world_rule_proposal_description(command).unwrap(),
            options: vec!["approve".into()],
            voting_window_ticks: 1,
            quorum_weight: 1,
            pass_threshold_bps: 5001,
            opened_at: 0,
            closes_at: 1,
            status: GovernanceProposalStatus::Passed,
            finalized_at: Some(1),
            winning_option: Some("approve".into()),
            winning_weight: 1,
            total_weight_at_finalize: 1,
            snapshot_at_tick: 0,
            vote_weight_snapshot: BTreeMap::new(),
        },
    );
}

pub(in super::super) fn enable(state: &WorldState) -> DomainEvent {
    let raw = &state.alliances["org"].charter;
    let charter = parse_charter(raw).unwrap();
    event(
        1,
        "enable",
        Command::Enable {
            organization_id: "org".into(),
            expected_charter_hash: crate::util::sha256_hex(raw.as_bytes()),
            governance_proposal_key: "enable-approval".into(),
            designated_successors: charter.designated_successors,
            neutral_maintainers: charter.neutral_maintainers,
            appointment_authorities: charter.appointment_authorities,
            remedy_adjudicators: charter.remedy_adjudicators,
            residual_share_bps: charter.residual_share_bps,
        },
    )
}

pub(in super::super) fn register(state: &WorldState, id: &str) -> DomainEvent {
    event(
        2,
        id,
        Command::RegisterActivityContract {
            organization_id: "org".into(),
            contract_id: id.into(),
            expected_terms_hash: economic_contract_terms_hash(&state.economic_contracts[id])
                .unwrap(),
            governance_proposal_key: format!("approval-{id}"),
        },
    )
}

fn unknown(tick: u64) -> DomainEvent {
    event(
        0,
        "unknown",
        Command::FinalizeAvailabilityUnknown {
            organization_id: "org".into(),
            through_world_tick: tick,
        },
    )
}

pub(in super::super) fn hot_install(state: &mut WorldState, event: &DomainEvent, tick: u64) {
    PreparedWorldRule::prepare(state, event, tick)
        .unwrap()
        .install(state);
}

pub(in super::super) fn install(state: &mut WorldState, delta: OrganizationRegistrationDelta) {
    let rules = state.world_rules.get_or_insert_with(Default::default);
    delta
        .change
        .install(&mut rules.organization_continuity, &delta.organization_id);
    rules.requests.insert(delta.receipt.0, delta.receipt.1);
    if let Some((key, result)) = delta.governance_effect {
        rules.governance_effects.insert(key, result);
    }
    if let Some((actor, now)) = delta.activity {
        state.agents.get_mut(&actor).unwrap().last_active = now;
    }
}

fn install_availability(state: &mut WorldState, delta: OrganizationAvailabilityDelta) {
    let rules = state.world_rules.get_or_insert_with(Default::default);
    apply_availability_change(
        &mut rules.organization_continuity,
        &delta.organization_id,
        delta.change,
    );
    assert!(delta.receipt.is_none() && delta.activity.is_none());
}

#[test]
fn staged_enable_availability_and_activity_sources_match_original_installed_bytes() {
    let mut state = fixture();
    attach_estate(&mut state);
    let enable = enable(&state);
    let first = register(&state, "contract-a");
    let second = register(&state, "contract-b");
    for e in [&enable, &first, &second] {
        approve(&mut state, e);
    }
    let expected_root = manifest_commitment_root(
        &manifest_for_organization(&state, state.world_rules.as_ref().unwrap(), "org").unwrap(),
    )
    .unwrap();
    let mut expected = state.clone();
    hot_install(&mut expected, &enable, 4);
    hot_install(&mut expected, &unknown(5), 5);
    hot_install(&mut expected, &first, 6);
    hot_install(&mut expected, &second, 7);
    let expected_rules = expected.world_rules.as_ref().unwrap();
    assert_eq!(
        expected_rules.organization_continuity.registrations["org"].manifest_root,
        expected_root
    );
    assert_eq!(
        expected_rules.organization_continuity.consumed_effects["estate-effect"],
        "z-asset"
    );
    assert_eq!(
        expected_rules.organization_continuity.registrations["org"]
            .activity_observation_started_at_world_tick,
        Some(6)
    );
    assert_eq!(
        expected_rules.requests[&request_key("owner", "contract-b")].result_id,
        "contract-b"
    );

    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || false).unwrap();
    let read = OrganizationAvailabilityRead::from_world(&state);
    let enable = ctx
        .prepare_organization_registration(read, &enable, 4, LIMIT)
        .unwrap()
        .unwrap();
    let previous = [enable.change()];
    let availability = ctx
        .prepare_organization_availability(
            read.with_staged_registrations(&previous),
            &unknown(5),
            5,
            LIMIT,
        )
        .unwrap()
        .unwrap();
    let availabilities = [availability.change()];
    let read = read.with_staged(&availabilities);
    let first = ctx
        .prepare_organization_registration(
            read.with_staged_registrations(&previous),
            &first,
            6,
            LIMIT,
        )
        .unwrap()
        .unwrap();
    let previous = [enable.change(), first.change()];
    let second = ctx
        .prepare_organization_registration(
            read.with_staged_registrations(&previous),
            &second,
            7,
            LIMIT,
        )
        .unwrap()
        .unwrap();
    assert!(matches!(
        second.change().change,
        OrganizationRegistrationChange::RegisterActivityContract {
            start_observation: None,
            ..
        }
    ));

    let mut candidate = state.clone();
    let mut fee = pool.reserve(0, MemoryClass::Ordinary).unwrap();
    install(&mut candidate, enable.transfer_into(&mut fee).unwrap());
    install_availability(
        &mut candidate,
        availability.transfer_into(&mut fee).unwrap(),
    );
    install(&mut candidate, first.transfer_into(&mut fee).unwrap());
    install(&mut candidate, second.transfer_into(&mut fee).unwrap());
    assert_eq!(
        serde_json::to_vec(&candidate).unwrap(),
        serde_json::to_vec(&expected).unwrap()
    );
    assert_eq!(
        serde_cbor::to_vec(&candidate).unwrap(),
        serde_cbor::to_vec(&expected).unwrap()
    );
    drop(candidate);
    drop(fee);
    drop(ctx);
    assert_eq!(pool.used(), 0);
    assert!(
        state
            .world_rules
            .as_ref()
            .unwrap()
            .organization_continuity
            .registrations
            .is_empty()
    );
}

fn failed(
    result: Result<Option<OwnedOrganizationRegistrationDelta>, OrganizationAvailabilityError>,
) -> String {
    let OrganizationAvailabilityError::Rejected(error) = result.unwrap_err() else {
        panic!("expected original business rejection");
    };
    match &*error {
        WorldError::ResourceBalanceInvalid { reason } => reason.clone(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn staged_receipt_and_governance_precede_business_guards() {
    let mut base = fixture();
    let enable = enable(&base);
    approve(&mut base, &enable);
    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || false).unwrap();
    let read = OrganizationAvailabilityRead::from_world(&base);
    let delta = ctx
        .prepare_organization_registration(read, &enable, 4, LIMIT)
        .unwrap()
        .unwrap();
    let prev = [delta.change()];
    let read = read.with_staged_registrations(&prev);
    assert!(
        ctx.prepare_organization_registration(read, &enable, 5, 0)
            .unwrap()
            .is_none()
    );

    let mut changed = enable.clone();
    let DomainEvent::WorldRuleCommitted {
        command:
            WorldRuleCommandV1::OrganizationContinuity {
                command:
                    Command::Enable {
                        expected_charter_hash,
                        ..
                    },
            },
        ..
    } = &mut changed
    else {
        unreachable!()
    };
    *expected_charter_hash = "wrong".into();
    assert_eq!(
        failed(ctx.prepare_organization_registration(read, &changed, 5, LIMIT)),
        "request_content_conflict"
    );
    let DomainEvent::WorldRuleCommitted { request_id, .. } = &mut changed else {
        unreachable!()
    };
    *request_id = "other".into();
    assert_eq!(
        failed(ctx.prepare_organization_registration(read, &changed, 5, LIMIT)),
        "governance_proposal_already_consumed"
    );
    assert_eq!(
        failed(ctx.prepare_organization_registration(
            OrganizationAvailabilityRead::from_world(&base),
            &changed,
            5,
            LIMIT,
        )),
        "organization_charter_binding_mismatch"
    );
    assert!(!ctx.is_poisoned());
}

#[test]
fn original_governance_binding_and_externality_fail_before_activity_insert() {
    let mut base = fixture();
    let enable = enable(&base);
    approve(&mut base, &enable);
    hot_install(&mut base, &enable, 4);
    let source = register(&base, "contract-a");
    approve(&mut base, &source);
    let proposal = base
        .governance_proposals
        .get_mut("approval-contract-a")
        .unwrap();
    proposal.description.push('!');
    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || false).unwrap();
    for member in [false, true] {
        if member {
            base.alliances
                .get_mut("org")
                .unwrap()
                .members
                .push("external".into());
        }
        let reason = if member {
            "organization_activity_counterparty_not_external"
        } else {
            "bound_governance_approval_required"
        };
        assert_eq!(
            failed(ctx.prepare_organization_registration(
                OrganizationAvailabilityRead::from_world(&base),
                &source,
                5,
                LIMIT
            )),
            reason
        );
        assert!(matches!(
            PreparedWorldRule::prepare(&base, &source, 5).unwrap_err(),
            WorldError::ResourceBalanceInvalid { reason: original } if original == reason
        ));
    }
}

#[test]
fn authoritative_proposal_is_read_from_latest_borrowed_rows() {
    let mut base = fixture();
    let enable = enable(&base);
    approve(&mut base, &enable);
    let passed = base.governance_proposals.remove("enable-approval").unwrap();
    let mut open = passed.clone();
    open.status = GovernanceProposalStatus::Open;
    let rows = [("enable-approval", &open), ("enable-approval", &passed)];
    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || false).unwrap();
    let read = OrganizationAvailabilityRead::from_world(&base);
    assert_eq!(
        failed(ctx.prepare_organization_registration(read, &enable, 4, LIMIT)),
        "governance_proposal_missing"
    );
    assert_eq!(
        failed(ctx.prepare_organization_registration(
            read.with_staged_governance(&rows[..1]),
            &enable,
            4,
            LIMIT,
        )),
        "bound_governance_approval_required"
    );
    assert!(
        ctx.prepare_organization_registration(
            read.with_staged_governance(&rows),
            &enable,
            4,
            LIMIT,
        )
        .unwrap()
        .is_some()
    );
    assert!(base.governance_proposals.is_empty());
}

#[test]
fn registration_budget_short_midstream_cancel_and_wrong_pool_are_atomic() {
    let mut base = fixture();
    let event = enable(&base);
    approve(&mut base, &event);
    let original = serde_cbor::to_vec(&base).unwrap();
    let read = OrganizationAvailabilityRead::from_world(&base);
    let mut exact = LIMIT;
    for mode in 0..4 {
        let pool = MemoryBudget::new(LIMIT, 0).unwrap();
        let mut quota = io();
        let mut visits = 0;
        let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || {
            visits += 1;
            mode == 3 && visits >= 15
        })
        .unwrap();
        let result = ctx.prepare_organization_registration(
            read,
            &event,
            4,
            if mode == 2 { exact - 1 } else { exact },
        );
        if mode < 2 {
            let delta = result.unwrap().unwrap();
            if mode == 0 {
                exact = delta.reserved_owned_bytes();
            }
            assert_eq!(delta.reserved_owned_bytes(), exact);
            let foreign = MemoryBudget::new(LIMIT, 0).unwrap();
            let mut reservation = foreign.reserve(0, MemoryClass::Ordinary).unwrap();
            assert_organization_registration_err(
                &delta.transfer_into(&mut reservation),
                "delta.transfer_into(&mut reservation)",
            );
            assert_eq!(foreign.used(), 0);
        } else {
            assert!(matches!(
                result,
                Err(OrganizationAvailabilityError::Control(_))
            ));
            assert!(ctx.is_poisoned());
        }
        drop(ctx);
        assert_eq!(pool.used(), 0);
        assert_eq!(serde_cbor::to_vec(&base).unwrap(), original);
    }
}

#[test]
fn tick_membership_serializes_the_same_native_world_rules() {
    use crate::state::{
        TickContractFields, TickMembershipBinding, TickMembershipInterval, TickMembershipMember,
        TickOrganizationMembership, TickOrganizationMembershipRow, TickOrganizationSettlement,
        WorldStateProjection,
    };

    let mut base = fixture();
    attach_estate(&mut base);
    let approve_enablement = enable(&base);
    approve(&mut base, &approve_enablement);
    let overlay = PreparedWorldRule::prepare(&base, &approve_enablement, 4).unwrap();
    hot_install(&mut base, &approve_enablement, 4);
    let base_rules = base.world_rules.as_ref().unwrap();
    let mut expected = base_rules.clone();
    let continuity = &mut expected.organization_continuity;
    continuity
        .record_membership_from_event(&base, "org", "external", 5, "ref-join", true)
        .unwrap();
    continuity
        .record_membership_from_event(&base, "org", "member", 6, "ref-leave", false)
        .unwrap();
    continuity
        .record_membership_from_event(&base, "org", "unknown", 7, "ref-empty", false)
        .unwrap();
    let continuity = &expected.organization_continuity;
    let histories = &continuity.membership_history["org"];
    let (then, until, reference) = &histories["member"][0];
    let intervals = [TickMembershipInterval(*then, *until, reference.as_str())];
    let external_intervals = [TickMembershipInterval(5, None, "ref-join")];
    let members = [
        TickMembershipMember {
            member_id: "external",
            intervals: &external_intervals,
            binding: TickMembershipBinding::Replace(
                &continuity.registrations["org"].membership_controller_bindings["external"],
            ),
        },
        TickMembershipMember {
            member_id: "member",
            intervals: &intervals,
            binding: TickMembershipBinding::Remove,
        },
        TickMembershipMember {
            member_id: "unknown",
            intervals: &[],
            binding: TickMembershipBinding::Retain,
        },
    ];
    let changes = [TickOrganizationMembershipRow {
        organization_id: "org",
        members: &members,
    }];
    let projection = TickOrganizationMembership::new(&changes);
    assert_eq!(
        serde_cbor::to_vec(&projection.project(base_rules)).unwrap(),
        serde_cbor::to_vec(&expected).unwrap(),
    );

    let mut expected_world = base.clone();
    expected_world.world_rules = Some(expected.clone());
    assert_eq!(
        serde_cbor::to_vec(
            &WorldStateProjection::borrowed(&base).with_tick_organization_membership(&projection),
        )
        .unwrap(),
        serde_cbor::to_vec(&expected_world).unwrap(),
    );
    let source_ref = "original-contract-settlement";
    assert!(
        expected_world
            .world_rules
            .as_mut()
            .unwrap()
            .organization_continuity
            .record_activity_from_event(
                "org",
                source_ref,
                8,
                crate::world_rules::OrganizationActivityKindV1::ExternalAtomicExchangeSettlement,
            )
            .unwrap()
    );
    let continuity = &expected_world
        .world_rules
        .as_ref()
        .unwrap()
        .organization_continuity;
    let settlement = [TickOrganizationSettlement {
        organization_id: "org",
        receipt: Some((source_ref, &continuity.activity_receipts["org"][source_ref])),
        paused_reason: None,
    }];
    let contracts = TickContractFields {
        contracts: &[],
        pair_times: &[],
        window_started: &[],
        window_accumulated: &[],
        scores: &[],
        organization_settlements: &settlement,
    };
    let combined = WorldStateProjection::borrowed(&base)
        .with_tick_organization_membership(&projection)
        .with_tick_contract_fields(contracts);
    assert_eq!(
        serde_cbor::to_vec(&combined).unwrap(),
        serde_cbor::to_vec(&expected_world).unwrap(),
    );

    assert_eq!(
        serde_json::to_vec(&combined).unwrap(),
        serde_json::to_vec(&expected_world).unwrap()
    );
    let conflicting = WorldStateProjection::borrowed(&base)
        .with_world_rule_overlay(&overlay)
        .with_tick_organization_membership(&projection);
    assert!(
        serde_cbor::to_vec(&conflicting)
            .unwrap_err()
            .to_string()
            .contains("conflicting tick organization membership")
    );
    let mut absent = base.clone();
    absent.world_rules = None;
    assert_organization_registration_err(
        &serde_cbor::to_vec(
            &WorldStateProjection::borrowed(&absent).with_tick_organization_membership(&projection),
        ),
        "serde_cbor::to_vec( &WorldStateProjection::borrowed(&absent).with_tic...",
    );
    let empty = TickOrganizationMembership::new(&[]);
    assert_eq!(
        serde_cbor::to_vec(
            &WorldStateProjection::borrowed(&absent).with_tick_organization_membership(&empty)
        )
        .unwrap(),
        serde_cbor::to_vec(&absent).unwrap()
    );

    let invalid = [TickOrganizationMembershipRow {
        organization_id: "absent",
        members: &members,
    }];
    let projection = TickOrganizationMembership::new(&invalid);
    assert_organization_registration_err(
        &serde_cbor::to_vec(&projection.project(base_rules)),
        "serde_cbor::to_vec(&projection.project(base_rules))",
    );

    let duplicate = [
        TickMembershipMember {
            member_id: "member",
            intervals: &intervals,
            binding: TickMembershipBinding::Remove,
        },
        TickMembershipMember {
            member_id: "member",
            intervals: &[],
            binding: TickMembershipBinding::Retain,
        },
    ];
    let invalid = [TickOrganizationMembershipRow {
        organization_id: "org",
        members: &duplicate,
    }];
    let projection = TickOrganizationMembership::new(&invalid);
    assert_organization_registration_err(
        &serde_cbor::to_vec(&projection.project(base_rules)),
        "serde_cbor::to_vec(&projection.project(base_rules))",
    );
}

fn assert_organization_registration_err<T, E: std::fmt::Debug>(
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
