use super::*;
use crate::{
    AllianceState, GovernanceProposalStatus,
    agent_cell::AgentCell,
    gameplay_state::StarterOcClaimState,
    world::paged_actions::tests::{quota, work},
};
use oasis7_agent_api::world_action::{GeoPos, world_rule_proposal_description};
use oasis7_formal_protocol::incremental_execution::AuthorityBinding;
use oasis7_world_state::{
    agent_state::AgentState,
    world_rules::{
        ORGANIZATION_ACTIVITY_SOURCE_POLICY_V1, OrganizationContinuityCharterV1, PreparedWorldRule,
    },
};
use std::collections::{BTreeMap, BTreeSet};

const CAP: usize = 32 << 20;
const ACTOR: &str = "owner";
const ORG: &str = "org";

fn fence(n: u8) -> ExecutionFence {
    ExecutionFence {
        parent_commit: [n; 32],
        parent_roots: [3; 32],
        authority: AuthorityBinding {
            token: [4; 32],
            epoch: 5,
        },
    }
}

fn setup() -> World {
    let mut world = World::new();
    world.chain_resource_manifest.world_id = "organization-world".into();
    world.chain_resource_manifest.chain_id = "organization-chain".into();
    world.chain_resource_manifest.genesis_ref = Some("fixture-genesis".into());
    world.state.agents.insert(
        ACTOR.into(),
        AgentCell::new(AgentState::new(ACTOR, GeoPos::new(0, 0, 0)), 1),
    );
    world.state.starter_oc_claims.insert(
        ACTOR.into(),
        StarterOcClaimState {
            agent_id: ACTOR.into(),
            player_id: "owner-player".into(),
            claimed_at: 1,
            ..Default::default()
        },
    );
    let charter = charter();
    world.state.alliances.insert(
        ORG.into(),
        AllianceState {
            alliance_id: ORG.into(),
            members: vec![ACTOR.into()],
            charter: serde_json::to_string(&charter).unwrap(),
            formed_by_agent_id: ACTOR.into(),
            formed_at: 1,
        },
    );
    world
}

fn charter() -> OrganizationContinuityCharterV1 {
    OrganizationContinuityCharterV1 {
        schema: "organization-continuity-v1".into(),
        designated_successors: vec![],
        neutral_maintainers: vec![],
        appointment_authorities: BTreeSet::from([ACTOR.into()]),
        remedy_adjudicators: BTreeSet::from([ACTOR.into()]),
        activity_source_policy: ORGANIZATION_ACTIVITY_SOURCE_POLICY_V1.into(),
        residual_share_bps: BTreeMap::from([(ACTOR.into(), 10_000)]),
    }
}

fn event(world: &World, action_id: u64, id: &str, command: Command) -> DomainEvent {
    DomainEvent::WorldRuleCommitted {
        action_id,
        actor_id: ACTOR.into(),
        request_id: id.into(),
        command: WorldRuleCommandV1::OrganizationContinuity { command },
        governance_epoch: 0,
        world_binding: world.world_rule_binding(),
    }
}

fn enable(world: &World) -> DomainEvent {
    let charter: OrganizationContinuityCharterV1 =
        serde_json::from_str(&world.state.alliances[ORG].charter).unwrap();
    event(
        world,
        1,
        "enable",
        Command::Enable {
            organization_id: ORG.into(),
            expected_charter_hash: crate::util::sha256_hex(
                world.state.alliances[ORG].charter.as_bytes(),
            ),
            governance_proposal_key: "approval".into(),
            designated_successors: charter.designated_successors,
            neutral_maintainers: charter.neutral_maintainers,
            appointment_authorities: charter.appointment_authorities,
            remedy_adjudicators: charter.remedy_adjudicators,
            residual_share_bps: charter.residual_share_bps,
        },
    )
}

fn approved(event: &DomainEvent) -> GovernanceProposalState {
    let DomainEvent::WorldRuleCommitted { command, .. } = event else {
        unreachable!()
    };
    GovernanceProposalState {
        // The authoritative proposal is supplied at the independent outer key.
        proposal_key: "embedded-proposal".into(),
        proposer_agent_id: ACTOR.into(),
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
    }
}

fn changed(plan: OrganizationPreparation) -> PreparedOrganization {
    match plan {
        OrganizationPreparation::Changed(row) => *row,
        OrganizationPreparation::Rejected(error) => panic!("{error:?}"),
        OrganizationPreparation::Replay => panic!("changed organization"),
    }
}

fn assert_rejected(plan: OrganizationPreparation, reason: &str) {
    let OrganizationPreparation::Rejected(error) = plan else {
        panic!("organization business error")
    };
    assert!(
        matches!(&*error, WorldError::ResourceBalanceInvalid { reason: found } if found == reason),
        "expected {reason}, got {error:?}",
    );
}

fn hot(state: &mut WorldState, event: &DomainEvent, now: u64) {
    PreparedWorldRule::prepare(state, event, now)
        .unwrap()
        .install(state);
    state.route_domain_event(event);
}

#[test]
fn staged_native_rules_use_string_governance_receipts_and_mailbox_order() {
    let mut world = setup();
    let enabled = enable(&world);
    let proposal = approved(&enabled);
    let unknown = event(
        &world,
        0,
        "unknown",
        Command::FinalizeAvailabilityUnknown {
            organization_id: ORG.into(),
            through_world_tick: 9,
        },
    );
    let mut expected = world.state.clone();
    expected
        .governance_proposals
        .insert("approval".into(), proposal.clone());
    hot(&mut expected, &enabled, 4);
    hot(&mut expected, &unknown, 9);
    expected.governance_proposals.remove("approval");

    let pool = MemoryBudget::new(CAP, 0).unwrap();
    let mut quota = quota();
    let evidence = pool
        .reserve(size_of::<OrganizationEvidence<'_>>(), MemoryClass::Ordinary)
        .unwrap()
        .retain(OrganizationEvidence::Proposal {
            key: "approval",
            row: &proposal,
        });
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), CAP as u64, || false).unwrap();
    let mut candidate = OrganizationRows::new(&world, fence(1), &mut ctx).unwrap();
    assert_rejected(
        candidate.prepare(&enabled, 4, CAP, &mut ctx).unwrap(),
        "governance_proposal_missing",
    );
    assert!(!ctx.is_poisoned());
    candidate
        .contribute_evidence(&evidence, CAP, &mut ctx)
        .unwrap();
    let enable_plan = changed(candidate.prepare(&enabled, 4, CAP, &mut ctx).unwrap());
    assert_eq!(enable_plan.activity(), Some((ACTOR, 4)));
    candidate.accept(enable_plan, CAP, &mut ctx).unwrap();
    assert!(matches!(
        candidate.prepare(&enabled, 8, CAP, &mut ctx).unwrap(),
        OrganizationPreparation::Replay
    ));
    let conflicting = event(
        &world,
        1,
        "enable",
        Command::FinalizeAvailabilityUnknown {
            organization_id: ORG.into(),
            through_world_tick: 9,
        },
    );
    assert_rejected(
        candidate.prepare(&conflicting, 9, CAP, &mut ctx).unwrap(),
        "request_content_conflict",
    );
    let unknown_plan = changed(candidate.prepare(&unknown, 9, CAP, &mut ctx).unwrap());
    assert!(unknown_plan.activity().is_none());
    candidate.accept(unknown_plan, CAP, &mut ctx).unwrap();
    let sealed = candidate.seal(CAP, &mut ctx).unwrap();
    assert!(world.state.agents[ACTOR].mailbox.is_empty());
    let mut published = pool.reserve(0, MemoryClass::Ordinary).unwrap();
    sealed
        .install(&mut world, fence(1), &mut published)
        .unwrap();
    assert_eq!(world.state.agents[ACTOR].last_active, 4);
    assert_eq!(
        world.state.agents[ACTOR].mailbox.iter().collect::<Vec<_>>(),
        vec![&enabled]
    );
    assert_eq!(
        serde_json::to_vec(&world.state).unwrap(),
        serde_json::to_vec(&expected).unwrap()
    );
    assert_eq!(
        serde_cbor::to_vec(&world.state).unwrap(),
        serde_cbor::to_vec(&expected).unwrap()
    );
}

#[test]
fn wrong_pool_stale_writer_prefix_and_stale_install_never_publish() {
    let mut world = setup();
    let enabled = enable(&world);
    world
        .state
        .governance_proposals
        .insert("approval".into(), approved(&enabled));
    let base = serde_cbor::to_vec(&world.state).unwrap();
    let pool = MemoryBudget::new(CAP, 0).unwrap();
    let foreign = MemoryBudget::new(CAP, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&pool, &mut io, work(), CAP as u64, || false).unwrap();
    let mut first = OrganizationRows::new(&world, fence(1), &mut ctx).unwrap();
    let original = changed(first.prepare(&enabled, 4, CAP, &mut ctx).unwrap());
    let second_plan = changed(first.prepare(&enabled, 4, CAP, &mut ctx).unwrap());
    let stale_prefix = changed(first.prepare(&enabled, 4, CAP, &mut ctx).unwrap());
    let mut another = OrganizationRows::new(&world, fence(1), &mut ctx).unwrap();
    let mut wrong_io = quota();
    let mut wrong =
        ControlPageContext::new(&foreign, &mut wrong_io, work(), CAP as u64, || false).unwrap();
    assert!(matches!(
        another.accept(original, CAP, &mut wrong),
        Err(PagedActionError::Invalid(_))
    ));
    assert!(another.entries.is_empty());
    first.accept(second_plan, CAP, &mut ctx).unwrap();
    let mut stale_io = quota();
    let mut stale =
        ControlPageContext::new(&pool, &mut stale_io, work(), CAP as u64, || false).unwrap();
    assert!(matches!(
        first.accept(stale_prefix, CAP, &mut stale),
        Err(PagedActionError::Invalid(_))
    ));
    assert_eq!(first.entries.len(), 1);
    let sealed = first.seal(CAP, &mut ctx).unwrap();
    drop(another);
    let mut published = pool.reserve(0, MemoryClass::Ordinary).unwrap();
    assert!(matches!(
        sealed.install(&mut world, fence(2), &mut published),
        Err(PagedActionError::Execution(ExecutionError::ParentConflict))
    ));
    assert_eq!(published.bytes(), 0);
    assert_eq!(serde_cbor::to_vec(&world.state).unwrap(), base);
}

#[test]
fn short_and_canceled_organization_publication_leave_the_candidate_and_world_intact() {
    let mut world = setup();
    let enabled = enable(&world);
    world
        .state
        .governance_proposals
        .insert("approval".into(), approved(&enabled));
    let before = serde_cbor::to_vec(&world.state).unwrap();
    let run = |remaining: Option<usize>, cancel_at: Option<usize>| {
        let pool = MemoryBudget::new(CAP, 0).unwrap();
        let capturing = std::cell::Cell::new(false);
        let checks = std::cell::Cell::new(0);
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&pool, &mut io, work(), CAP as u64, || {
            if capturing.get() {
                checks.set(checks.get() + 1);
                return cancel_at == Some(checks.get());
            }
            false
        })
        .unwrap();
        let mut candidate = OrganizationRows::new(&world, fence(1), &mut ctx).unwrap();
        let plan = changed(candidate.prepare(&enabled, 4, CAP, &mut ctx).unwrap());
        let temporary = plan._storage.bytes();
        let filler = remaining.map(|free| {
            pool.reserve(CAP - pool.used() - free, MemoryClass::Ordinary)
                .unwrap()
        });
        let before = pool.used();
        capturing.set(true);
        let accepted = candidate.accept(plan, CAP, &mut ctx).is_ok();
        let peak = if accepted {
            // The plan holder overlaps every installation allocation until
            // the accepted entry takes ownership of the graph.
            pool.used() + temporary - before
        } else {
            assert!(ctx.is_poisoned());
            0
        };
        assert_eq!(candidate.entries.len(), usize::from(accepted));
        drop(filler);
        drop(candidate);
        drop(ctx);
        assert_eq!(pool.used(), 0);
        (accepted, peak, checks.get())
    };
    let (ok, peak, final_check) = run(None, None);
    assert!(ok && peak > 1 && final_check > 1);
    assert_eq!(run(Some(peak), None), (true, peak, final_check));
    assert!(!run(Some(peak - 1), None).0);
    assert_eq!(run(None, Some(final_check)), (false, 0, final_check));
    assert_eq!(serde_cbor::to_vec(&world.state).unwrap(), before);
}

pub(in super::super) fn custody_fixture() -> (World, DomainEvent, DomainEvent) {
    use oasis7_agent_api::world_action::{MaterialLedgerId, OrganizationEstateOperationV1};
    use oasis7_world_state::world_rules::{
        OrganizationEstateDepositV1, OrganizationManifestAssetV1,
    };
    let mut world = setup();
    let enabled = enable(&world);
    world
        .state
        .governance_proposals
        .insert("approval".into(), approved(&enabled));
    hot(&mut world.state, &enabled, 4);
    let case_key = "outer-case";
    let asset_key = "outer-asset";
    let ledger = MaterialLedgerId::agent(ACTOR);
    let rules = world.state.world_rules.as_mut().unwrap();
    let continuity = &mut rules.organization_continuity;
    let registration = &continuity.registrations[ORG];
    continuity.cases.insert(
        case_key.into(),
        serde_json::from_value(serde_json::json!({
            "case_id": "embedded-case",
            "organization_id": ORG,
            "registration_receipt": registration.registration_receipt,
            "policy_version": registration.policy_version,
            "origin": "voluntary_dissolution",
            "revision": 1,
            "phase": "disposition",
            "disposition_stage": "custody_return",
            "manifest_root": registration.manifest_root,
            "manifest_asset_refs": [asset_key],
            "recipients": [ACTOR],
            "opened_at_world_tick": 4,
            "opened_at_clock": 0,
            "protection_ends_at_clock": 0,
            "candidates": {},
            "remedies": {},
            "quarantined_scope_refs": [],
            "handoff_scope_refs": [],
            "stage_receipts": ["initial"],
        }))
        .unwrap(),
    );
    continuity.assets.insert(
        asset_key.into(),
        OrganizationManifestAssetV1 {
            asset_ref: "embedded-asset".into(),
            source_receipt: "retained-receipt".into(),
            organization_id: ORG.into(),
            contributor_id: ACTOR.into(),
            material: "ore".into(),
            amount: 7,
            held_in_trust: true,
            version: 5,
            disposed: false,
            effect_receipt: None,
        },
    );
    rules.organization_estate.insert(
        asset_key.into(),
        OrganizationEstateDepositV1 {
            id: "embedded-deposit".into(),
            organization_id: ORG.into(),
            contributor_id: ACTOR.into(),
            material: "ore".into(),
            amount: 7,
            held_in_trust: true,
            disposed: false,
            effect_receipt: None,
        },
    );
    world
        .state
        .material_ledgers
        .insert(ledger.clone(), BTreeMap::from([("ore".into(), 12)]));
    let settle = event(
        &world,
        2,
        "settle",
        Command::SettleEstateAsset {
            case_id: case_key.into(),
            expected_revision: 1,
            asset_ref: asset_key.into(),
            expected_asset_version: 5,
            operation: OrganizationEstateOperationV1::ReturnCustody,
            amount: 7,
            allocations: BTreeMap::from([(ACTOR.into(), 7)]),
            effect_ref: oasis7_world_state::world_rules::request_key(ACTOR, "settle"),
            governance_proposal_key: "settle-approval".into(),
        },
    );
    let advance = event(
        &world,
        3,
        "advance",
        Command::AdvanceDisposition {
            case_id: case_key.into(),
            expected_revision: 2,
            governance_proposal_key: "advance-approval".into(),
        },
    );
    world
        .state
        .governance_proposals
        .insert("settle-approval".into(), approved(&settle));
    world
        .state
        .governance_proposals
        .insert("advance-approval".into(), approved(&advance));
    (world, settle, advance)
}

#[test]
fn staged_raw_custody_credit_deposits_and_case_revisions_match_hot() {
    use oasis7_agent_api::world_action::MaterialLedgerId;

    let (mut world, settle, advance) = custody_fixture();
    let asset_key = "outer-asset";
    let ledger = MaterialLedgerId::agent(ACTOR);
    let staged_credit_base = BTreeMap::from([("ore".into(), -7)]);
    let mut expected = world.state.clone();
    expected
        .material_ledgers
        .get_mut(&ledger)
        .unwrap()
        .extend(staged_credit_base.clone());
    hot(&mut expected, &settle, 5);
    hot(&mut expected, &advance, 5);

    let pool = MemoryBudget::new(CAP, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&pool, &mut io, work(), CAP as u64, || false).unwrap();
    let raw = pool
        .reserve(size_of::<OrganizationEvidence<'_>>(), MemoryClass::Ordinary)
        .unwrap()
        .retain(OrganizationEvidence::Activity(
            OrganizationActivityStage::Material {
                ledger: &ledger,
                balances: &staged_credit_base,
            },
        ));
    let mut candidate = OrganizationRows::new(&world, fence(1), &mut ctx).unwrap();
    candidate.contribute_evidence(&raw, CAP, &mut ctx).unwrap();
    for event in [&settle, &advance] {
        let plan = changed(candidate.prepare(event, 5, CAP, &mut ctx).unwrap());
        candidate.accept(plan, CAP, &mut ctx).unwrap();
    }
    let sealed = candidate.seal(CAP, &mut ctx).unwrap();
    let mut published = pool.reserve(0, MemoryClass::Ordinary).unwrap();
    sealed
        .install(&mut world, fence(1), &mut published)
        .unwrap();
    assert_eq!(world.state.material_ledgers[&ledger].get("ore"), Some(&0));
    let rules = world.state.world_rules.as_ref().unwrap();
    assert!(rules.organization_estate[asset_key].disposed);
    assert_eq!(rules.organization_estate[asset_key].id, "embedded-deposit");
    assert_eq!(
        serde_cbor::to_vec(&world.state).unwrap(),
        serde_cbor::to_vec(&expected).unwrap()
    );
}

#[test]
fn accepted_actor_registration_lends_live_authority_and_mailbox_destination() {
    use super::super::agents::AgentRows;
    let mut world = setup();
    let enabled = enable(&world);
    world
        .state
        .governance_proposals
        .insert("approval".into(), approved(&enabled));
    world.state.agents.remove(ACTOR).unwrap();

    let pool = MemoryBudget::new(CAP, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&pool, &mut io, work(), CAP as u64, || false).unwrap();
    let mut actors = AgentRows::new(&world);
    actors
        .contribute_registration(ACTOR, GeoPos::new(0, 0, 0), 1, CAP, &mut ctx)
        .unwrap();
    let earlier = DomainEvent::ActionAccepted {
        action_id: 9,
        action_kind: "earlier-action".into(),
        actor_id: ACTOR.into(),
        eta_ticks: 0,
        notes: Vec::new(),
    };
    assert!(
        actors
            .append_mailbox_data(ACTOR, &earlier, CAP, &mut ctx)
            .unwrap()
    );
    let mut organization = OrganizationRows::new(&world, fence(1), &mut ctx).unwrap();
    assert_rejected(
        organization.prepare(&enabled, 4, CAP, &mut ctx).unwrap(),
        "actor_not_found",
    );
    let prepared = changed(
        organization
            .prepare_with_actor_rows(&enabled, 4, Some(&actors), CAP, &mut ctx)
            .unwrap(),
    );
    organization.accept(prepared, CAP, &mut ctx).unwrap();
    assert!(!world.state.agents.contains_key(ACTOR));

    let mut registered = None;
    actors
        .visit_organization_actors(&mut ctx, |key, row| {
            assert_eq!(key, ACTOR);
            registered = Some(row.clone());
            Ok(())
        })
        .unwrap();
    drop(actors);
    let sealed = organization.seal(CAP, &mut ctx).unwrap();
    world.state.agents.insert(ACTOR.into(), registered.unwrap());
    world.state.route_domain_event(&earlier);
    let mut expected = world.state.clone();
    hot(&mut expected, &enabled, 4);
    let mut published = pool.reserve(0, MemoryClass::Ordinary).unwrap();
    sealed
        .install(&mut world, fence(1), &mut published)
        .unwrap();
    assert_eq!(
        world.state.agents[ACTOR].mailbox.iter().collect::<Vec<_>>(),
        vec![&earlier, &enabled]
    );
    assert_eq!(
        serde_cbor::to_vec(&world.state).unwrap(),
        serde_cbor::to_vec(&expected).unwrap()
    );
}

#[test]
fn missing_accepted_actor_generation_rejects_before_any_commit() {
    use super::super::agents::AgentRows;
    let mut world = setup();
    let enabled = enable(&world);
    world
        .state
        .governance_proposals
        .insert("approval".into(), approved(&enabled));
    world.state.agents.remove(ACTOR).unwrap();
    let old = serde_cbor::to_vec(&world.state).unwrap();

    let pool = MemoryBudget::new(CAP, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&pool, &mut io, work(), CAP as u64, || false).unwrap();
    let mut actors = AgentRows::new(&world);
    actors
        .contribute_registration(ACTOR, GeoPos::new(0, 0, 0), 1, CAP, &mut ctx)
        .unwrap();
    let mut organization = OrganizationRows::new(&world, fence(1), &mut ctx).unwrap();
    let prepared = changed(
        organization
            .prepare_with_actor_rows(&enabled, 4, Some(&actors), CAP, &mut ctx)
            .unwrap(),
    );
    organization.accept(prepared, CAP, &mut ctx).unwrap();
    drop(actors);
    let sealed = organization.seal(CAP, &mut ctx).unwrap();
    let mut published = pool.reserve(0, MemoryClass::Ordinary).unwrap();
    assert!(matches!(
        sealed.install(&mut world, fence(1), &mut published),
        Err(PagedActionError::Execution(ExecutionError::ParentConflict))
    ));
    assert_eq!(published.bytes(), 0);
    assert_eq!(serde_cbor::to_vec(&world.state).unwrap(), old);
}

#[test]
fn transient_rule_receipt_uses_accepted_position_and_pool() {
    let mut world = setup();
    let enabled = enable(&world);
    world
        .state
        .governance_proposals
        .insert("approval".into(), approved(&enabled));
    let pool = MemoryBudget::new(CAP, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&pool, &mut io, work(), CAP as u64, || false).unwrap();
    let mut organization = OrganizationRows::new(&world, fence(1), &mut ctx).unwrap();
    let before = organization.input_position();
    let prepared = changed(organization.prepare(&enabled, 4, CAP, &mut ctx).unwrap());
    organization.accept(prepared, CAP, &mut ctx).unwrap();
    let after = organization.input_position();

    let key = oasis7_world_state::world_rules::request_key(ACTOR, "enable");
    let receipt = WorldRuleReceiptV1 {
        request_id: "enable".into(),
        actor_id: ACTOR.into(),
        command: WorldRuleCommandV1::OrganizationContinuity {
            command: Command::FinalizeAvailabilityUnknown {
                organization_id: ORG.into(),
                through_world_tick: 9,
            },
        },
        committed_at: 4,
        result_id: ORG.into(),
    };
    let activity = OrganizationActivityStage::RuleReceipt {
        key: &key,
        row: &receipt,
    };
    let earlier = OrganizationInputLoan::activity(before, activity, &mut ctx).unwrap();
    let later = OrganizationInputLoan::activity(after, activity, &mut ctx).unwrap();
    assert!(matches!(
        organization
            .prepare_with_sources(&enabled, 4, None, &[earlier], CAP, &mut ctx)
            .unwrap(),
        OrganizationPreparation::Replay
    ));
    assert_rejected(
        organization
            .prepare_with_sources(&enabled, 4, None, &[later], CAP, &mut ctx)
            .unwrap(),
        "request_content_conflict",
    );
    let foreign = MemoryBudget::new(CAP, 0).unwrap();
    let mut foreign_io = quota();
    let mut foreign_ctx =
        ControlPageContext::new(&foreign, &mut foreign_io, work(), CAP as u64, || false).unwrap();
    let wrong = OrganizationInputLoan::activity(after, activity, &mut foreign_ctx).unwrap();
    assert!(matches!(
        organization.prepare_with_sources(&enabled, 4, None, &[wrong], CAP, &mut ctx),
        Err(PagedActionError::Invalid(_))
    ));
    assert_eq!(organization.input_position(), after);
    assert!(world.state.agents[ACTOR].mailbox.is_empty());
}

#[test]
fn alliance_preflight_uses_registered_history_and_preserves_business_refusals() {
    use super::super::build_factory::tests::with_frame;
    use crate::{Action, WorldEventBody};
    use oasis7_world_state::world_rules::OrganizationMembershipChange;
    let mut source = setup();
    let enabled = enable(&source);
    source
        .state
        .governance_proposals
        .insert("approval".into(), approved(&enabled));
    hot(&mut source.state, &enabled, 4);
    source.state.time = 4;
    for id in ["b", "c", "unbound"] {
        source.state.agents.insert(
            id.into(),
            AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), 1),
        );
        if id != "unbound" {
            source.state.starter_oc_claims.insert(
                id.into(),
                StarterOcClaimState {
                    agent_id: id.into(),
                    player_id: format!("player-{id}"),
                    claimed_at: 1,
                    ..Default::default()
                },
            );
        }
    }
    let join = |id: &str| Action::JoinAlliance {
        operator_agent_id: ACTOR.into(),
        alliance_id: ORG.into(),
        member_agent_id: id.into(),
    };
    for action in [
        join("b"),
        join("c"),
        join("c"),
        Action::LeaveAlliance {
            operator_agent_id: ACTOR.into(),
            alliance_id: ORG.into(),
            member_agent_id: "b".into(),
        },
        join("unbound"),
    ] {
        source.submit_action(action);
    }
    let mut native = source.clone();
    with_frame(
        source,
        || false,
        |frame, _| {
            native.state.time = frame.clock.time();
            let mut history = Vec::new();
            for index in 0..5 {
                let front = frame.next_governance_front(CAP, CAP).unwrap().unwrap();
                let expected = native.action_to_event(&front.original).unwrap();
                let prior = history.iter().collect::<Vec<_>>();
                let prepared = frame
                    .prepare_checked_alliance_membership(&front.original, &prior, CAP)
                    .unwrap()
                    .unwrap();
                if index == 4 {
                    let Err(error) = prepared else {
                        panic!("missing player binding must fail at preflight")
                    };
                    assert_eq!(
                        &*error,
                        &native.preflight_domain_event(&expected).unwrap_err()
                    );
                    continue;
                }
                let checked = prepared.unwrap();
                assert_eq!(
                    WorldEventBody::Domain(checked.original.value().clone()),
                    expected
                );
                if index == 2 {
                    assert!(matches!(
                        checked.original.value(),
                        DomainEvent::ActionRejected { .. }
                    ));
                    assert!(checked.organization.is_none());
                    continue;
                }
                let delta = checked.organization.unwrap();
                match &delta.change().change {
                    OrganizationMembershipChange::Join {
                        joined, event_ref, ..
                    } => {
                        assert!(index < 2);
                        assert_eq!(*joined, 5);
                        assert_eq!(
                            event_ref,
                            &crate::util::hash_json(checked.original.value()).unwrap()
                        );
                    }
                    OrganizationMembershipChange::Leave { left } => {
                        assert_eq!((index, *left), (3, 5));
                    }
                    _ => panic!("missing accepted membership interval"),
                }
                native
                    .state
                    .apply_domain_event(checked.original.value(), 5)
                    .unwrap();
                let rows = &mut frame.alliances;
                frame
                    .control
                    .with_io(|tx, _, _, ctx| {
                        tx.contribute(|_| {
                            ctx.contribute(|ctx| {
                                rows.prepare_membership(checked.original.value(), CAP, ctx)
                            })
                        })
                    })
                    .unwrap()
                    .apply();
                history.push(delta);
            }
            assert_eq!(history.len(), 3);
        },
    );
}

#[test]
fn selected_registered_membership_preserves_the_hot_interval_and_controller_binding() {
    use super::super::{build_factory::tests::with_frame, rule_frame::TickRulePrefix};
    use crate::world::capability_authorization_command_stage::RawCommandWorker;
    use crate::{Action, CausedBy, WorldEventBody};
    use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
    use std::{path::Path, sync::atomic::AtomicBool};

    let mut world = setup();
    for (id, player) in [("member", "member-player"), ("external", "external-player")] {
        world.state.agents.insert(
            id.into(),
            AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), 1),
        );
        world.state.starter_oc_claims.insert(
            id.into(),
            StarterOcClaimState {
                agent_id: id.into(),
                player_id: player.into(),
                claimed_at: 1,
                ..Default::default()
            },
        );
    }
    let mut initial = charter();
    initial.residual_share_bps = BTreeMap::from([(ACTOR.into(), 5_000), ("member".into(), 5_000)]);
    let alliance = world.state.alliances.get_mut(ORG).unwrap();
    alliance.members.push("member".into());
    alliance.charter = serde_json::to_string(&initial).unwrap();
    let enabled = enable(&world);
    world
        .state
        .governance_proposals
        .insert("approval".into(), approved(&enabled));
    hot(&mut world.state, &enabled, 4);
    world.state.time = 4;
    world.submit_action(Action::JoinAlliance {
        operator_agent_id: ACTOR.into(),
        alliance_id: ORG.into(),
        member_agent_id: "external".into(),
    });
    world.submit_action(Action::LeaveAlliance {
        operator_agent_id: ACTOR.into(),
        alliance_id: ORG.into(),
        member_agent_id: "external".into(),
    });
    let treasury = world.state.resources.clone();
    let mut expected = world.clone();
    with_frame(
        world,
        || false,
        |frame, _| {
            let now = frame.clock.time();
            expected.state.time = now;
            let cancelled = AtomicBool::new(false);
            let mut worker = RawCommandWorker {
                executable: WorkerExecutableV1::FixturePath(Path::new("no-membership-rule-module")),
                limits: WorkerLimitsV1 {
                    address_space_bytes: CAP as u64,
                    max_request_bytes: CAP as u64,
                    max_output_bytes: CAP as u64,
                    wall_time_ms: 1000,
                },
                cancelled: &cancelled,
                maximum_owned: CAP,
            };
            let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
            let mut joined_reference = None;
            for step in 0..2 {
                let front = frame.next_governance_front(CAP, CAP).unwrap().unwrap();
                let event = expected.action_to_event(&front.original).unwrap();
                let WorldEventBody::Domain(body) = &event else {
                    panic!("original membership body")
                };
                if step == 0 {
                    assert!(matches!(body, DomainEvent::AllianceJoined { .. }));
                    joined_reference = Some(crate::util::hash_json(body).unwrap());
                } else {
                    assert!(matches!(body, DomainEvent::AllianceLeft { .. }));
                }
                expected.preflight_domain_event(&event).unwrap();
                expected
                    .append_action_accepted_event(&front.original)
                    .unwrap();
                let id = expected
                    .append_event(event, Some(CausedBy::Action(front.original.id)))
                    .unwrap();
                let settled = frame
                    .run_and_settle_front_rule(
                        &front,
                        TickRulePrefix {
                            treasury: &treasury,
                            read_reducer_state: &no_reducer,
                        },
                        &mut worker,
                        &[],
                        CAP,
                    )
                    .unwrap_or_else(|_| panic!("admit original membership"));
                let result = frame
                    .dispatch_settled_action(&front, &mut Some(settled), CAP)
                    .unwrap()
                    .unwrap();
                assert_eq!(result.result().id, id);
                let rules = &expected
                    .state
                    .world_rules
                    .as_ref()
                    .unwrap()
                    .organization_continuity;
                assert_eq!(
                    rules.membership_history[ORG]["external"],
                    [(
                        now,
                        (step == 1).then_some(now),
                        joined_reference.clone().unwrap()
                    ),]
                );
                assert_eq!(
                    rules.registrations[ORG]
                        .membership_controller_bindings
                        .contains_key("external"),
                    step == 0
                );
                let stage = frame.commands.stage.as_ref().unwrap();
                assert_eq!(stage.private_event_count(), expected.journal.events.len());
                for (i, row) in expected.journal.events.iter().enumerate() {
                    assert_eq!(
                        stage
                            .clone_private_tick_event(frame.control, i, CAP)
                            .unwrap()
                            .value(),
                        row
                    );
                }
                assert_eq!(
                    &*frame.prefix_state_root(CAP).unwrap(),
                    &expected.current_state_root_hash().unwrap()
                );
            }

            let projected = frame
                .contribute(|ctx| frame.alliance_history.project(&frame.base.state, CAP, ctx))
                .unwrap()
                .unwrap();
            let foreign = MemoryBudget::new(CAP, 0).unwrap();
            let mut foreign_quota = quota();
            let mut foreign_ctx =
                ControlPageContext::new(&foreign, &mut foreign_quota, work(), CAP as u64, || false)
                    .unwrap();
            assert_paged_tick_organization_err(
                &projected.lend_members(CAP, &mut foreign_ctx),
                "projected.lend_members(CAP, &mut foreign_ctx)",
            );
            let different_base = frame.base.state.clone();
            assert_paged_tick_organization_err(
                &frame.contribute(|ctx| projected.pay_serialization(&different_base, ctx)),
                "frame .contribute(|ctx| projected.pay_serialization(&different_base, ...",
            );
        },
    );
}

pub(in super::super) fn enable_fixture(form: bool) -> (World, DomainEvent) {
    let mut world = setup();
    if form {
        // Authorize the charter for the exact roster formed by the preceding action.
        let mut charter = charter();
        charter.residual_share_bps =
            BTreeMap::from([(ACTOR.into(), 5000), ("member".into(), 5000)]);
        world.state.alliances.get_mut(ORG).unwrap().charter =
            serde_json::to_string(&charter).unwrap();
    }
    let enabled = enable(&world);
    world
        .state
        .governance_proposals
        .insert("approval".into(), approved(&enabled));
    world.state.time = 3;
    (world, enabled)
}

#[test]
fn system_observations_skip_request_views_and_install_but_settlement_keeps_its_receipt() {
    use oasis7_agent_api::world_action::EmergencySupplyCommandV1 as Emergency;
    let pool = MemoryBudget::new(CAP, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&pool, &mut io, work(), CAP as u64, || false).unwrap();
    let mut world = setup();
    for (id, command, retained) in [
        (
            "observe",
            WorldRuleCommandV1::EmergencySupply {
                command: Emergency::Observe {
                    region_id: "region".into(),
                },
            },
            false,
        ),
        (
            "close",
            WorldRuleCommandV1::EmergencySupply {
                command: Emergency::Close {
                    authorization_id: "auth".into(),
                },
            },
            false,
        ),
        (
            "settle",
            WorldRuleCommandV1::SettleSupply { job_id: 7 },
            true,
        ),
    ] {
        let key = oasis7_world_state::world_rules::request_key(ACTOR, id);
        let receipt = WorldRuleReceiptV1 {
            request_id: id.into(),
            actor_id: ACTOR.into(),
            command,
            committed_at: 900,
            result_id: id.into(),
        };
        let effect = OrganizationEffect::Recovery(Box::new(SupplyRecovery {
            receipt: (key.clone(), receipt.clone()),
            activity: None,
            order: None,
            stop: None,
            start: None,
            starter: None,
            emergency: None,
            execution: None,
            work: None,
            substitute: None,
            electricity: None,
            governance_effect: None,
            minimum: None,
            conversion: None,
            credit: None,
            auth: None,
            batches: Vec::new(),
            lines: Default::default(),
            shipment: None,
        }));
        assert_eq!(
            effect.receipt(),
            retained.then_some((key.as_str(), &receipt))
        );
        let strings = effect.install_strings(CAP, &mut ctx).unwrap();
        effect.write(&mut world.state, strings, false);
        assert_eq!(
            world.state.world_rules.as_ref().unwrap().requests.get(&key),
            retained.then_some(&receipt)
        );
    }
}

fn assert_paged_tick_organization_err<T, E: std::fmt::Debug>(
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
