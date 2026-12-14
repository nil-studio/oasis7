use super::*;
use crate::agent_state::{
    AgentBodyState, AgentState, BodyKernelView, BodyModuleSlot, BodySlotType, CargoEntityEntry,
    CargoEntityKind,
};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_agent_api::world_resource::ResourceKind::{Data, Electricity};

#[test]
fn tick_actor_stock_edits_match_native_cell_cbor() {
    let mut cell = AgentCell::new(AgentState::new("actor", GeoPos::new(0, 0, 0)), 14);
    cell.state.resources.set(Electricity, 8).unwrap();
    cell.state.resources.amounts.insert(Data, 0);

    for resource_edits in [
        TickAgentResourceEdits {
            electricity: Some(3),
            data: Some(7),
        },
        TickAgentResourceEdits {
            electricity: Some(0),
            data: None,
        },
        TickAgentResourceEdits {
            electricity: None,
            data: Some(0),
        },
    ] {
        let row = TickAgentFields {
            id: "actor",
            cell: &cell,
            pos: cell.state.pos,
            last_active: cell.last_active,
            activity: cell.activity.as_ref(),
            resources: &cell.state.resources,
            resource_edits,
            body_view: &cell.state.body_view,
            body_state: &cell.state.body_state,
            mailbox: &cell.mailbox,
            appended: (&[], &[]),
        };
        let mut expected = cell.clone();
        for (kind, amount) in [
            (Electricity, resource_edits.electricity),
            (Data, resource_edits.data),
        ] {
            if let Some(amount) = amount {
                expected.state.resources.set(kind, amount).unwrap();
            }
        }
        assert_eq!(
            serde_cbor::to_vec(&row).unwrap(),
            serde_cbor::to_vec(&expected).unwrap()
        );
    }
}

#[test]
fn tick_body_fields_match_cloned_agent_cell_json_and_cbor_oracles() {
    let mut base = WorldState::default();
    let mut cell = AgentCell::new(AgentState::new("body-owner", GeoPos::new(3, 4, 5)), 14);
    cell.state.body_view = BodyKernelView {
        mass_kg: 71,
        radius_cm: 19,
        thrust_limit: 251,
        cross_section_cm2: 367,
    };
    cell.state.body_state.frame_kind = "base-frame".into();
    cell.state.body_state.expansion_level = 1;
    cell.state.body_state.slots.push(BodyModuleSlot {
        slot_id: "base-extra-slot".into(),
        slot_type: BodySlotType::Universal,
        installed_module: Some("base.module".into()),
        locked: true,
    });
    cell.state.body_state.cargo_entries.push(CargoEntityEntry {
        entity_id: "base-cargo".into(),
        entity_kind: CargoEntityKind::Mineral,
        quantity: 2,
        size_per_unit: 7,
    });
    base.agents.insert("body-owner".into(), cell);

    let source = &base.agents["body-owner"];
    let candidate_body_view = BodyKernelView {
        mass_kg: 83,
        radius_cm: 23,
        thrust_limit: 307,
        cross_section_cm2: 419,
    };
    let mut candidate_body_state: AgentBodyState = source.state.body_state.clone();
    candidate_body_state.frame_kind = "candidate-frame".into();
    candidate_body_state.expansion_level = 4;
    candidate_body_state.slots[0].installed_module = Some("candidate.module".into());
    candidate_body_state.cargo_entries[0].quantity = 11;
    candidate_body_state.cargo_entries.push(CargoEntityEntry {
        entity_id: "candidate-cargo".into(),
        entity_kind: CargoEntityKind::ModuleItem,
        quantity: 5,
        size_per_unit: 13,
    });

    let row = TickAgentFields {
        id: "body-owner",
        cell: source,
        pos: source.state.pos,
        last_active: source.last_active,
        activity: source.activity.as_ref(),
        resources: &source.state.resources,
        resource_edits: Default::default(),
        body_view: &candidate_body_view,
        body_state: &candidate_body_state,
        mailbox: &source.mailbox,
        appended: (&[], &[]),
    };
    let mut expected_cell = (*source).clone();
    expected_cell.state.body_view = candidate_body_view.clone();
    expected_cell.state.body_state = candidate_body_state.clone();

    assert_eq!(
        serde_json::to_vec(&row).unwrap(),
        serde_json::to_vec(&expected_cell).unwrap()
    );
    assert_eq!(
        serde_cbor::to_vec(&row).unwrap(),
        serde_cbor::to_vec(&expected_cell).unwrap()
    );

    let rows = [row];
    let overlay = TickStateOverlay {
        time: base.time,
        agents: &rows,
        materials: None,
        factories: None,
    };
    let mut expected_world = base.clone();
    let expected_agent = expected_world.agents.get_mut("body-owner").unwrap();
    expected_agent.state.body_view = candidate_body_view.clone();
    expected_agent.state.body_state = candidate_body_state.clone();
    let projected_world =
        super::super::WorldStateProjection::borrowed(&base).with_tick_overlay(overlay);
    assert_eq!(
        serde_json::to_vec(&projected_world).unwrap(),
        serde_json::to_vec(&expected_world).unwrap()
    );
    assert_eq!(
        serde_cbor::to_vec(&projected_world).unwrap(),
        serde_cbor::to_vec(&expected_world).unwrap()
    );
}

#[test]
fn tick_recipe_paths_and_market_quotes_match_retained_and_replaced_rows() {
    use crate::events::MaterialMarketQuote;
    let mut base = WorldState::default();
    let quote = |kind: &str, amount| MaterialMarketQuote {
        kind: kind.into(),
        requested_amount: amount,
        local_available_amount: 5,
        world_available_amount: 7,
        local_deficit_amount: 0,
        transit_loss_bps: 30,
        governance_tax_bps: 11,
        effective_cost_index_ppm: 1_000_000,
    };
    for id in ["a", "m", "z"] {
        base.completed_logistics_paths.insert(
            id.into(),
            LogisticsPathAuthorityV1 {
                path_id: id.into(),
                route_ids: vec!["route".into()],
                from_ledger: MaterialLedgerId::site("source"),
                to_ledger: MaterialLedgerId::site("input"),
                kind: "ore".into(),
                settled_amount: 9,
                remaining_recipe_amount: 7,
            },
        );
        base.industry_progress
            .latest_market_quotes
            .insert(id.into(), quote(id, 1));
    }
    let mut expected = base.clone();
    expected
        .completed_logistics_paths
        .get_mut("m")
        .unwrap()
        .remaining_recipe_amount = 0;
    let inserted = quote("b", 2);
    let replaced = quote("m", 3);
    let quotes = [("b", &inserted), ("m", &replaced)];
    for (key, value) in quotes {
        expected
            .industry_progress
            .latest_market_quotes
            .insert(key.into(), value.clone());
    }
    let recipe_fields = TickRecipeFields {
        remaining: &[("m", &0)],
        quotes: &quotes,
    };
    let projected = WorldStateProjection::borrowed(&base).with_tick_recipe_fields(recipe_fields);
    assert_eq!(
        serde_cbor::to_vec(&projected).unwrap(),
        serde_cbor::to_vec(&expected).unwrap()
    );
    assert_eq!(
        serde_json::to_vec(&projected).unwrap(),
        serde_json::to_vec(&expected).unwrap()
    );
    // Policy progression and recipe quotes share the industry_progress field.
    let mut policy = base.gameplay_policy.clone();
    policy.data_tax_bps = 450;
    policy.updated_at = 17;
    let stage = (crate::IndustryStage::ScaleOut, 17);
    expected.gameplay_policy = policy.clone();
    expected.industry_progress.stage = stage.0;
    expected.industry_progress.stage_updated_at = stage.1;
    let combined = projected.with_tick_gameplay_policy(&policy, Some(stage));
    assert_eq!(
        serde_cbor::to_vec(&combined).unwrap(),
        serde_cbor::to_vec(&expected).unwrap()
    );
    assert_eq!(
        serde_json::to_vec(&combined).unwrap(),
        serde_json::to_vec(&expected).unwrap()
    );
    let started = std::collections::BTreeMap::new();
    let settled = std::collections::BTreeSet::new();
    let conflict = combined.with_tick_factory_builds(TickFactoryBuildFields {
        started: &started,
        settled: &settled,
        receipts: &[],
        recycled: &[],
        stage: Some((crate::IndustryStage::Governance, 18)),
    });
    let error = serde_cbor::to_vec(&conflict).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("conflicting Tick gameplay policy projections")
    );

    for fields in [
        TickRecipeFields {
            remaining: &[("absent", &1)],
            quotes: &[],
        },
        TickRecipeFields {
            remaining: &[("m", &2), ("m", &1)],
            quotes: &[],
        },
        TickRecipeFields {
            remaining: &[],
            quotes: &[("m", &replaced), ("b", &inserted)],
        },
    ] {
        let invalid = WorldStateProjection::borrowed(&base).with_tick_recipe_fields(fields);
        assert!(serde_cbor::to_vec(&invalid).is_err());
    }
}

#[test]
fn tick_crises_conflict_only_with_another_crisis_projection() {
    use crate::world::governance_meta_publication::PreparedGovernanceMetaEvent;
    use crate::{DomainEvent, WorldStateProjection};
    let mut base = WorldState::default();
    base.agents.insert(
        "actor".into(),
        AgentCell::new(AgentState::new("actor", GeoPos::new(0, 0, 0)), 0),
    );
    let spawn = DomainEvent::CrisisSpawned {
        crisis_id: "storm".into(),
        kind: "solar_storm".into(),
        severity: 2,
        expires_at: 9,
    };
    let open = DomainEvent::GovernanceProposalOpened {
        proposer_agent_id: "actor".into(),
        proposal_key: "vote".into(),
        title: "T".into(),
        description: "D".into(),
        options: vec!["yes".into(), "no".into()],
        voting_window_ticks: 3,
        closes_at: 4,
        quorum_weight: 1,
        pass_threshold_bps: 5001,
    };
    let mut expected = base.clone();
    expected
        .apply_domain_event_governance_meta(&spawn, 1)
        .unwrap();
    expected
        .apply_domain_event_governance_meta(&open, 1)
        .unwrap();
    expected.route_domain_event(&open);
    let edits = [("storm", Some(&expected.crises["storm"]))];
    let crisis = PreparedGovernanceMetaEvent::prepare(&base, &spawn, 1).unwrap();
    let proposal = PreparedGovernanceMetaEvent::prepare(&base, &open, 1).unwrap();
    let projected = WorldStateProjection::borrowed(&base)
        .with_tick_crises(&edits)
        .with_governance_meta_overlay(&proposal);
    assert_eq!(
        serde_json::to_vec(&projected).unwrap(),
        serde_json::to_vec(&expected).unwrap()
    );
    let duplicate = WorldStateProjection::borrowed(&base)
        .with_tick_crises(&edits)
        .with_governance_meta_overlay(&crisis);
    assert!(serde_json::to_vec(&duplicate).is_err());
}
