#![cfg_attr(not(feature = "test_tier_full"), allow(dead_code, unused_imports))]
use super::*;
use crate::incremental_semantic_key::write_semantic_key_v1;
use oasis7_formal_protocol::{
    incremental_execution::ExecutionWriteV1,
    incremental_state::StateScanBudget,
    incremental_value::{ValueIoBudget, ValueReadContext},
};
use std::collections::BTreeSet;

pub(super) fn append_records(
    issue: FixtureIssue,
    values: &mut ValuePages,
    memory: &MemoryBudget,
    state: &StatePages,
    value_io: &mut ValueIoBudget,
    key_work: &mut SemanticKeyBudget,
    writes: &mut BTreeMap<StateNamespaceV1, Vec<StateWriteV1>>,
) {
    let mut source = oasis7_world_state::WorldState::default();
    let mut rules = oasis7_world_state::WorldRulesStateV1::default();
    let include_rule_children = !matches!(
        issue,
        FixtureIssue::FalseWorldRulesParent | FixtureIssue::EmptyPresentWorldRulesParent
    );
    if include_rule_children {
        rules.organization_cases.insert(
            "organization-outer-id".into(),
            oasis7_world_state::OrganizationCaseV1 {
                id: "organization-inner-id".into(),
                organization_id: "organization/α".into(),
                founder_id: "founder/雪".into(),
                members: BTreeSet::new(),
                policy_version: 1,
                revision: 2,
                phase: oasis7_world_state::world_rules::OrganizationProtectionPhaseV1::Active,
                disposition: oasis7_world_state::world_rules::OrganizationDispositionPhaseV1::None,
                notified_at: None,
                protected_at: None,
                grants: BTreeMap::new(),
                requests: BTreeMap::new(),
                stage_receipts: Vec::new(),
            },
        );
        rules.supply_authorizations.insert(
            "supply-outer-id".into(),
            oasis7_world_state::SupplyAuthorizationV1 {
                id: "supply-inner-id".into(),
                provider_id: "provider/λ".into(),
                crisis_id: "crisis/1".into(),
                crisis_evidence: oasis7_world_state::gameplay_state::CrisisState {
                    crisis_id: "crisis/1".into(),
                    kind: "shortage".into(),
                    severity: 2,
                    status: oasis7_world_state::gameplay_state::CrisisStatus::Active,
                    opened_at: 3,
                    expires_at: 9,
                    resolver_agent_id: None,
                    strategy: None,
                    success: None,
                    impact: -4,
                    resolved_at: None,
                },
                material: "Water".into(),
                beneficiaries: BTreeSet::new(),
                policy_version: 1,
                starts_at: 3,
                expires_at: 9,
                review_proposal: "proposal/α".into(),
                remaining_escrow: 7,
                requests: BTreeMap::new(),
                revision: 4,
                active: true,
            },
        );
        source.alliances.insert(
            "alliance-outer-id".into(),
            oasis7_world_state::gameplay_state::AllianceState {
                alliance_id: "alliance-inner-id".into(),
                members: vec!["agent/α".into(), "agent/雪".into()],
                charter: "charter\0text".into(),
                formed_by_agent_id: "founder/λ".into(),
                formed_at: 5,
            },
        );
    }
    if issue != FixtureIssue::FalseWorldRulesParent {
        source.world_rules = Some(rules);
    }
    source.governance_identity_profiles.insert(
        "governance-outer-id".into(),
        oasis7_world_state::GovernanceIdentityProfileState {
            agent_id: "embedded-governance-id".into(),
            ..Default::default()
        },
    );
    source.factory_site_authorities.insert(
        "factory-outer-id".into(),
        oasis7_world_state::FactorySiteAuthorityV1 {
            site_id: "embedded-factory-id".into(),
            ..Default::default()
        },
    );
    source.main_token_epoch_issuance_records.insert(
        7,
        oasis7_world_state::MainTokenEpochIssuanceRecord {
            epoch_index: 11,
            issued_amount: 13,
            ..Default::default()
        },
    );

    let mut record_store = FixtureRecordStore { values, state };
    let mut context = MemberRecordWriteContext {
        sink: &mut record_store,
        memory,
        io: value_io,
        key_work,
        limits: MemberRecordLimitsV1 {
            semantic_bytes: 1 << 20,
            payload_bytes: 1 << 20,
            record_bytes: 2 << 20,
        },
        cancelled: || false,
    };
    let mut parent_semantic = Vec::new();
    write_semantic_key_v1(&(), &mut parent_semantic).unwrap();
    let parent_semantic_digest = *blake3::hash(&parent_semantic).as_bytes();
    let false_parent_value_root = if issue == FixtureIssue::FalseWorldRulesParentWithChildren {
        let field = crate::incremental_world_rule_parent::descriptor().unwrap();
        Some(
            write_member_record_v1(
                field,
                WorldFieldRecordKindV1::Entry,
                &(),
                MemberPayloadRefV1::Bool(false),
                &mut context,
            )
            .unwrap()
            .value_root,
        )
    } else {
        None
    };
    let mut sink = |write: ReservedValue<ExecutionWriteV1>| -> Result<(), ValueTreeError> {
        let write = &*write;
        if issue == FixtureIssue::MissingGovernanceFamilyEntries {
            let key = crate::incremental_world_field_key::WorldFieldKeyV1::from_bytes(
                &write.mutation.key,
            )
            .unwrap();
            if key.name == "governance_identity_profiles"
                && key.kind == WorldFieldRecordKindV1::Entry
            {
                return Ok(());
            }
        }
        let key =
            crate::incremental_world_field_key::WorldFieldKeyV1::from_bytes(&write.mutation.key)
                .unwrap();
        if (issue == FixtureIssue::MissingWorldRulesMetadata
            && key.name == "world_rules"
            && key.kind == WorldFieldRecordKindV1::Metadata)
            || (issue == FixtureIssue::MissingWorldRulesParent
                && key.name == "world_rules"
                && key.kind == WorldFieldRecordKindV1::Entry
                && key.semantic_key == Some(parent_semantic_digest))
            || (issue == FixtureIssue::MissingDiplomacyMetadata
                && key.name == "alliances"
                && key.kind == WorldFieldRecordKindV1::Metadata)
        {
            return Ok(());
        }
        let mut mutation = write.mutation.clone();
        if issue == FixtureIssue::FalseWorldRulesParentWithChildren
            && key.name == "world_rules"
            && key.kind == WorldFieldRecordKindV1::Entry
            && key.semantic_key == Some(parent_semantic_digest)
        {
            mutation.after = false_parent_value_root;
        }
        writes.entry(write.namespace).or_default().push(mutation);
        Ok(())
    };

    let mut governance_records = 100_000;
    let mut governance_work = crate::incremental_governance_records::GovernanceWorkBudgetV1 {
        cells_remaining: 100_000,
        max_pending_node_bytes: 16 << 20,
        scan: StateScanBudget {
            nodes_remaining: 100_000,
            read_bytes_remaining: 64 << 20,
            leaves_remaining: 10_000,
        },
    };
    crate::incremental_governance_records::prepare_governance_records_genesis_v1(
        &source,
        &mut context,
        &mut governance_records,
        &mut governance_work,
        &mut sink,
    )
    .unwrap();

    let mut factory_work = crate::incremental_factory_authority_records::FactoryAuthorityWorkV1 {
        cells_remaining: 100_000,
        max_pending_node_bytes: 16 << 20,
    };
    crate::incremental_factory_authority_records::prepare_factory_authority_genesis_v1(
        &source,
        &mut context,
        &mut factory_work,
        &mut sink,
    )
    .unwrap();

    let mut token_work = crate::incremental_main_token_policy_records::MainTokenPolicyWorkV1 {
        cells_remaining: 100_000,
        max_pending_node_bytes: 16 << 20,
    };
    crate::incremental_main_token_policy_records::prepare_main_token_policy_genesis_v1(
        &source,
        &mut context,
        &mut token_work,
        &mut sink,
    )
    .unwrap();

    let mut material_records = 100_000;
    let mut material_work = crate::incremental_material_records::MaterialWorkBudgetV1 {
        cells_remaining: 100_000,
        max_pending_node_bytes: 16 << 20,
        scan: StateScanBudget {
            nodes_remaining: 100_000,
            read_bytes_remaining: 64 << 20,
            leaves_remaining: 10_000,
        },
    };
    crate::incremental_material_records::prepare_material_records_genesis_v1(
        &source,
        &mut context,
        &mut material_records,
        &mut material_work,
        &mut sink,
    )
    .unwrap();

    let mut logistics_records = 100_000;
    let mut logistics_work = crate::incremental_logistics_records::LogisticsWorkBudgetV1 {
        cells_remaining: 100_000,
        max_pending_node_bytes: 16 << 20,
        scan: StateScanBudget {
            nodes_remaining: 100_000,
            read_bytes_remaining: 64 << 20,
            leaves_remaining: 10_000,
        },
    };
    crate::incremental_logistics_records::prepare_logistics_records_genesis_v1(
        &source,
        &mut context,
        &mut logistics_records,
        &mut logistics_work,
        &mut sink,
    )
    .unwrap();

    let mut fixed_economy_work = crate::incremental_fixed_economy_records::FixedEconomyWorkV1 {
        cells_remaining: 100_000,
        max_pending_node_bytes: 16 << 20,
    };
    crate::incremental_fixed_economy_records::prepare_fixed_economy_genesis_v1(
        &source,
        &mut context,
        &mut fixed_economy_work,
        &mut sink,
    )
    .unwrap();

    let mut agent_records = 100_000;
    let mut agent_work = crate::incremental_agent_authority_records::AgentAuthorityWorkBudgetV1 {
        cells_remaining: 100_000,
        max_pending_node_bytes: 16 << 20,
        scan: StateScanBudget {
            nodes_remaining: 100_000,
            read_bytes_remaining: 64 << 20,
            leaves_remaining: 10_000,
        },
    };
    crate::incremental_agent_authority_records::prepare_agent_authority_records_genesis_v1(
        &source,
        &mut context,
        &mut agent_records,
        &mut agent_work,
        &mut sink,
    )
    .unwrap();

    let mut reward_work = crate::incremental_reward_budget_records::RewardRecordsWorkV1 {
        cells_remaining: 100_000,
        max_pending_node_bytes: 16 << 20,
    };
    crate::incremental_reward_budget_records::prepare_reward_records_genesis_v1(
        &source,
        &mut context,
        &mut reward_work,
        &mut sink,
    )
    .unwrap();

    let mut rules_records = 100_000;
    crate::incremental_world_rule_effects::prepare_world_rule_effects_genesis_v1(
        &source,
        &mut context,
        &mut rules_records,
        &mut sink,
    )
    .unwrap();

    let mut organization_records = 100_000;
    crate::incremental_world_rule_organization::root::prepare_qualified_organization_genesis_v1(
        &source,
        &mut context,
        &mut organization_records,
        16 << 20,
        &mut sink,
    )
    .unwrap();

    let mut supply_records = 100_000;
    crate::incremental_world_rule_supply_root::prepare_supply_root_genesis_v1(
        &source,
        &mut context,
        &mut supply_records,
        16 << 20,
        &mut sink,
    )
    .unwrap();

    let mut diplomacy_cells = 100_000;
    crate::incremental_diplomacy::prepare_diplomacy_genesis_v1(
        &source,
        &mut context,
        &mut diplomacy_cells,
        16 << 20,
        &mut sink,
    )
    .unwrap();
}

fn verify_family_fixture(
    fixture: &Fixture,
) -> Result<ReservedValue<UnsupportedWorldStateOwnersV1>, WorldStateOwnerError> {
    let mut value_io = ValueIoBudget {
        nodes_remaining: 100_000,
        read_bytes_remaining: 64 << 20,
        write_bytes_remaining: 64 << 20,
    };
    let mut values = ValueReadContext {
        source: &fixture.values,
        memory: &fixture.memory,
        class: MemoryClass::Ordinary,
        io: &mut value_io,
    };
    // This fixture runs the generic pass and one full root pass per present
    // family. One explicit finite allowance covers those shared traversals.
    let mut state_io = StateScanBudget {
        nodes_remaining: 1_000_000,
        read_bytes_remaining: 768 << 20,
        leaves_remaining: 100_000,
    };
    verify_world_state_owner_coverage(
        &root_set(fixture),
        &fixture.state,
        &mut values,
        &mut state_io,
        1 << 20,
        never_cancel,
    )
}

#[test]
fn absent_closed_record_families_remain_explicitly_unsupported() {
    let fixture = super::fixture(true);
    let report = verify_family_fixture(&fixture).unwrap();
    assert_eq!(report.checked_governance_fields(), 0);
    assert_eq!(report.checked_factory_authority_fields(), 0);
    assert_eq!(report.checked_main_token_policy_fields(), 0);
    assert_eq!(report.checked_material_fields(), 0);
    assert_eq!(report.checked_logistics_fields(), 0);
    assert_eq!(report.checked_fixed_economy_fields(), 0);
    assert_eq!(report.checked_agent_authority_fields(), 0);
    assert_eq!(report.checked_reward_fields(), 0);
    assert_eq!(report.checked_organization_fields(), 0);
    assert_eq!(report.checked_supply_fields(), 0);
    assert_eq!(report.checked_diplomacy_fields(), 4);
    for name in [
        "governance_identity_profiles",
        "governance_proposals",
        "governance_votes",
        "factory_site_authorities",
        "factory_construction_power_profiles",
        "main_token_config",
        "main_token_genesis_buckets",
        "main_token_epoch_issuance_records",
        "restricted_starter_claim_grants",
        "main_token_scheduled_policy_updates",
        "material_profiles",
        "direct_material_transfer_receipts",
        "logistics_routes",
        "completed_logistics_paths",
        "main_token_supply",
        "reward_asset_config",
        "protocol_power_reserve",
        "reward_signature_governance_policy",
        "agent_intent_ledger",
        "agent_location_authorities",
        "location_anchors",
        "system_order_pool_budgets",
        "reward_mint_records",
    ] {
        assert!(report.unsupported_fields().contains(&name), "{name}");
    }
    assert!(report.unsupported_fields().contains(&"world_rules"));
}

#[cfg(feature = "test_tier_full")]
#[test]
fn present_record_families_are_qualified_as_root_bound_closed_units() {
    let fixture = super::fixture_with_issue(true, Some(FixtureIssue::RecordFamilies));
    let report = verify_family_fixture(&fixture).unwrap();
    assert_eq!(report.checked_governance_fields(), 3);
    assert_eq!(report.checked_factory_authority_fields(), 2);
    assert_eq!(report.checked_main_token_policy_fields(), 5);
    assert_eq!(report.checked_material_fields(), 2);
    assert_eq!(report.checked_logistics_fields(), 2);
    assert_eq!(report.checked_fixed_economy_fields(), 4);
    assert_eq!(report.checked_agent_authority_fields(), 3);
    assert_eq!(report.checked_reward_fields(), 2);
    assert_eq!(report.checked_organization_fields(), 2);
    assert_eq!(report.checked_supply_fields(), 2);
    assert_eq!(report.checked_diplomacy_fields(), 4);
    for name in [
        "governance_identity_profiles",
        "governance_proposals",
        "governance_votes",
        "factory_site_authorities",
        "factory_construction_power_profiles",
        "main_token_config",
        "main_token_genesis_buckets",
        "main_token_epoch_issuance_records",
        "restricted_starter_claim_grants",
        "main_token_scheduled_policy_updates",
        "material_profiles",
        "direct_material_transfer_receipts",
        "logistics_routes",
        "completed_logistics_paths",
        "main_token_supply",
        "reward_asset_config",
        "protocol_power_reserve",
        "reward_signature_governance_policy",
        "agent_intent_ledger",
        "agent_location_authorities",
        "location_anchors",
        "system_order_pool_budgets",
        "reward_mint_records",
        "alliances",
        "wars",
        "crises",
        "economic_contracts",
    ] {
        assert!(!report.unsupported_fields().contains(&name), "{name}");
    }
    // Other typed owners and the still-unimplemented Runtime/Cognition
    // registries remain explicit gaps; these family receipts do not activate a
    // complete WorldState.
    assert!(report.runtime_registry_missing());
    assert!(report.cognition_registry_missing());
    assert!(report.unsupported_fields().contains(&"resources"));
    assert!(report.unsupported_fields().contains(&"world_rules"));
}

#[cfg(feature = "test_tier_full")]
#[test]
fn a_partial_marked_record_family_fails_closed() {
    let fixture =
        super::fixture_with_issue(true, Some(FixtureIssue::MissingGovernanceFamilyEntries));
    assert!(matches!(
        verify_family_fixture(&fixture),
        Err(WorldStateOwnerError::Value(ValueTreeError::Invalid(_)))
    ));
}

#[cfg(feature = "test_tier_full")]
#[test]
fn false_world_rules_parent_qualifies_empty_nested_maps() {
    let fixture = super::fixture_with_issue(true, Some(FixtureIssue::FalseWorldRulesParent));
    let report = verify_family_fixture(&fixture).unwrap();
    assert_eq!(report.checked_organization_fields(), 2);
    assert_eq!(report.checked_supply_fields(), 2);
    assert_eq!(report.checked_diplomacy_fields(), 4);
    assert!(report.unsupported_fields().contains(&"world_rules"));
    assert!(report.runtime_registry_missing());
    assert!(report.cognition_registry_missing());
}

#[cfg(feature = "test_tier_full")]
#[test]
fn true_world_rules_parent_qualifies_empty_nested_maps() {
    let fixture = super::fixture_with_issue(true, Some(FixtureIssue::EmptyPresentWorldRulesParent));
    let report = verify_family_fixture(&fixture).unwrap();
    assert_eq!(report.checked_organization_fields(), 2);
    assert_eq!(report.checked_supply_fields(), 2);
    assert!(report.unsupported_fields().contains(&"world_rules"));
}

#[cfg(feature = "test_tier_full")]
#[test]
fn false_world_rules_parent_rejects_nested_records() {
    let fixture =
        super::fixture_with_issue(true, Some(FixtureIssue::FalseWorldRulesParentWithChildren));
    assert!(matches!(
        verify_family_fixture(&fixture),
        Err(WorldStateOwnerError::Value(ValueTreeError::Invalid(_)))
    ));
}

#[cfg(feature = "test_tier_full")]
#[test]
fn partial_world_rule_and_diplomacy_families_fail_closed() {
    for issue in [
        FixtureIssue::MissingWorldRulesMetadata,
        FixtureIssue::MissingWorldRulesParent,
        FixtureIssue::MissingDiplomacyMetadata,
    ] {
        let fixture = super::fixture_with_issue(true, Some(issue));
        assert!(matches!(
            verify_family_fixture(&fixture),
            Err(WorldStateOwnerError::Value(ValueTreeError::Invalid(_)))
        ));
    }
}
