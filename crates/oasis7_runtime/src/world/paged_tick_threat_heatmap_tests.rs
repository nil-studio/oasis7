use super::{super::claims::with_owned_frame, *};
use crate::{
    AgentClaimState, CrisisStatus, DomainEvent, GovernanceExecutionPolicy, MainTokenAccountBalance,
    MainTokenSupplyState,
    agent_cell::AgentCell,
    world::{
        World,
        paged_actions::tests::{quota, work},
    },
};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_state::agent_state::AgentState;
use std::mem::size_of;

const MAX: usize = 1 << 20;
const OWNER: &str = "owner";
const TARGET: &str = "claim-target";

fn war(left: &str, right: &str, intensity: u32, active: bool) -> WarState {
    serde_json::from_value(serde_json::json!({
        "war_id": "embedded-war-id",
        "initiator_agent_id": "operator",
        "aggressor_alliance_id": left,
        "defender_alliance_id": right,
        "objective": "historic-world-fixture",
        "intensity": intensity,
        "active": active,
        "declared_at": 0
    }))
    .unwrap()
}

fn crisis(kind: &str, severity: u32, status: CrisisStatus) -> CrisisState {
    CrisisState {
        crisis_id: "embedded-crisis-id".into(),
        kind: kind.into(),
        severity,
        status,
        opened_at: 0,
        expires_at: 10,
        resolver_agent_id: None,
        strategy: None,
        success: None,
        impact: 0,
        resolved_at: None,
    }
}

fn qualify<'a>(
    memory: &MemoryBudget,
    sources: ThreatStages<'a>,
) -> ReservedValue<ThreatStages<'a>> {
    memory
        .reserve(size_of::<ThreatStages<'_>>(), MemoryClass::Ordinary)
        .unwrap()
        .retain(sources)
}

#[test]
fn latest_raw_threat_rows_and_aliased_scores_equal_the_native_rebuild() {
    let mut hot = World::new();
    hot.state
        .wars
        .insert("retained-outer".into(), war("same", "same", 0, true));
    hot.state
        .wars
        .insert("ended-outer".into(), war("stale", "retained", 10, true));
    hot.state.crises.insert(
        "removed-outer".into(),
        crisis("old", 20, CrisisStatus::Active),
    );
    hot.state.crises.insert(
        "changed-outer".into(),
        crisis("stale", 3, CrisisStatus::Active),
    );
    let raw = hot.state.clone();
    let ended = war("stale", "retained", 10, false);
    let superseded = war("old", "discarded", 5, true);
    let newest = war("same", "new", 3, true);
    let resolved = crisis("stale", 3, CrisisStatus::Resolved);
    let active = crisis("fire", 0, CrisisStatus::Active);
    let wars = [
        ("ended-outer", Some(&ended)),
        ("new-outer", Some(&superseded)),
        ("new-outer", Some(&newest)),
    ];
    let crises = [
        ("removed-outer", None),
        ("changed-outer", Some(&resolved)),
        ("added-outer", Some(&active)),
    ];
    hot.state.wars.insert("ended-outer".into(), ended.clone());
    hot.state.wars.insert("new-outer".into(), newest.clone());
    hot.state.crises.remove("removed-outer");
    hot.state
        .crises
        .insert("changed-outer".into(), resolved.clone());
    hot.state
        .crises
        .insert("added-outer".into(), active.clone());
    let memory = MemoryBudget::new(MAX, 0).unwrap();
    let source = qualify(
        &memory,
        ThreatStages {
            wars: &wars,
            crises: &crises,
        },
    );
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let prepared = prepare_heatmap(&raw, Some(&source), MAX, &mut ctx).unwrap();
    assert_eq!(prepared.rows, hot.prepare_threat_heatmap());
    assert_eq!(prepared.rows["alliance:same"], 50);
    assert_eq!(prepared.rows["alliance:new"], 30);
    assert_eq!(prepared.rows["global:war"], 40);
    assert_eq!(prepared.rows["crisis:fire"], 12);
    assert_eq!(prepared.rows["global:crisis"], 12);
    assert!(!prepared.rows.contains_key("alliance:stale"));
    assert!(!prepared.rows.contains_key("crisis:old"));
    assert!(!prepared.rows.contains_key("crisis:stale"));
}

#[test]
fn exact_owned_heatmap_capacity_and_same_pool_sources_are_required() {
    let mut raw = WorldState::default();
    raw.wars.insert("raw".into(), war("one", "one", 2, true));
    let memory = MemoryBudget::new(MAX, 0).unwrap();
    let foreign_pool = MemoryBudget::new(MAX, 0).unwrap();
    let foreign = qualify(&foreign_pool, ThreatStages::default());
    let empty = qualify(&memory, ThreatStages::default());
    let before_context = memory.used();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let before = memory.used();
    assert!(matches!(
        prepare_heatmap(&raw, Some(&foreign), MAX, &mut ctx),
        Err(PagedActionError::Invalid(CAPACITY))
    ));
    assert_eq!(memory.used(), before);
    let exact = requested_btree_bytes::<String, i64>(2).unwrap()
        + "alliance:one".len()
        + "global:war".len();
    assert!(matches!(
        prepare_heatmap(&raw, Some(&empty), exact - 1, &mut ctx),
        Err(PagedActionError::Invalid(CAPACITY))
    ));
    assert_eq!(memory.used(), before);
    let prepared = prepare_heatmap(&raw, Some(&empty), exact, &mut ctx).unwrap();
    assert_eq!(memory.used(), before + exact);
    assert_eq!(prepared.rows["alliance:one"], 40);
    assert_eq!(prepared.rows["global:war"], 20);
    drop(prepared);
    assert_eq!(memory.used(), before);
    drop(ctx);
    assert_eq!(memory.used(), before_context);
}

fn claim_fixture() -> World {
    let mut world = World::new();
    world
        .set_governance_execution_policy(GovernanceExecutionPolicy {
            epoch_length_ticks: 1,
            ..Default::default()
        })
        .unwrap();
    for actor in [OWNER, TARGET] {
        world.state.agents.insert(
            actor.into(),
            AgentCell::new(AgentState::new(actor, GeoPos::new(0, 0, 0)), 0),
        );
    }
    let claim: AgentClaimState = serde_json::from_value(serde_json::json!({
        "target_agent_id": TARGET,
        "claim_owner_id": OWNER,
        "slot_index": 1,
        "upkeep_per_epoch": 10,
        "upkeep_paid_through_epoch": 0,
        "idle_warning_epochs": 30,
        "forced_idle_reclaim_epochs": 70
    }))
    .unwrap();
    world.state.agent_claims.insert(TARGET.into(), claim);
    world.state.main_token_balances.insert(
        OWNER.into(),
        MainTokenAccountBalance {
            account_id: OWNER.into(),
            liquid_balance: 30,
            ..Default::default()
        },
    );
    world.state.main_token_supply = MainTokenSupplyState {
        total_supply: 90,
        circulating_supply: 30,
        total_issued: 90,
        ..Default::default()
    };
    world.threat_heatmap.insert("global:crisis".into(), 12);
    world
}

#[test]
fn actual_claim_event_and_marker_precede_the_accepted_empty_threat_replacement() {
    with_owned_frame(claim_fixture(), false, |frame| {
        let mut phase = 0;
        let frame = frame
            .contribute_claims_and_threat(&[], None, MAX, |stage, _| {
                match (phase, stage) {
                    (0, ClaimThreatStage::Claim(ClaimRosterStage::Due(events))) => {
                        assert!(matches!(
                            events.first.value(),
                            DomainEvent::AgentClaimUpkeepSettled { .. }
                        ));
                        assert!(events.followup.is_none());
                    }
                    (
                        1,
                        ClaimThreatStage::Claim(ClaimRosterStage::Epoch {
                            previous: 0,
                            current: 1,
                        }),
                    ) => {}
                    (2, ClaimThreatStage::Heatmap(risks)) => assert!(risks.is_empty()),
                    _ => panic!("native Claims must finish before the derived heatmap"),
                }
                phase += 1;
                Ok(true)
            })
            .unwrap();
        assert_eq!(phase, 3);
        frame
            .contribute(|ctx| {
                assert!(frame.accepted_threat(ctx)?.unwrap().is_empty());
                assert_eq!(frame.claims.last_epoch(ctx)?, 1);
                assert_eq!(
                    frame
                        .starter_claims
                        .account(OWNER, ctx)?
                        .unwrap()
                        .liquid_balance,
                    20
                );
                Ok(())
            })
            .unwrap();
    });
}

#[test]
fn refusing_heatmap_after_actual_claims_discards_the_private_frame() {
    with_owned_frame(claim_fixture(), true, |frame| {
        let mut phase = 0;
        let result = frame.contribute_claims_and_threat(&[], None, MAX, |stage, _| {
            phase += 1;
            Ok(!matches!(stage, ClaimThreatStage::Heatmap(_)))
        });
        assert_eq!(phase, 3);
        assert!(matches!(result, Err(PagedActionError::Invalid(REFUSED))));
    });
}
