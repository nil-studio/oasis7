use super::*;
use serde::ser::SerializeMap;

struct MetaProgressProjection<'a> {
    retained: &'a BTreeMap<String, MetaProgressState>,
    rows: &'a [(&'a str, &'a MetaProgressState)],
}

impl Serialize for MetaProgressProjection<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let new_count = self
            .rows
            .iter()
            .filter(|(key, _)| !self.retained.contains_key(*key))
            .count();
        let mut output = serializer.serialize_map(Some(self.retained.len() + new_count))?;
        tick_material_replay::visit_sorted(
            self.retained.iter().map(|(key, row)| (key.as_str(), row)),
            self.rows.iter().copied(),
            |key, retained, latest| {
                output.serialize_entry(key, latest.or(retained).expect("MetaProgress row"))
            },
        )?;
        output.end()
    }
}

#[expect(clippy::too_many_arguments)]
pub(super) fn serialize_world_state<S>(
    state: &WorldState,
    world_rule_overlay: Option<&crate::world_rules::PreparedWorldRule>,
    body_overlay: Option<&BodyOverlay>,
    command_overlay: Option<&CommandStateOverlay<'_>>,
    command_agent_resources: Option<&BTreeMap<String, CommandAgentResourceUpdate>>,
    module_visual_entities_overlay: Option<&BTreeMap<String, ModuleVisualEntity>>,
    module_instance_overlay: Option<&module_instance_transition::PreparedModuleInstance>,
    module_release_overlay: Option<&module_release_transition::PreparedModuleRelease>,
    module_marketplace_overlay: Option<&module_marketplace_transition::PreparedModuleMarketplace>,
    governance_identity_profile_overlay: Option<&GovernanceIdentityProfileOverlay>,
    governance_registry_overlay: Option<
        &crate::world::governance_registry_publication::PreparedGovernanceRegistryEvent,
    >,
    agent_intent_overlay: Option<&crate::world::agent_intent_publication::PreparedAgentIntent>,
    economy_data_overlay: Option<&crate::world::economy_data_publication::PreparedEconomyDataEvent>,
    tick_contract_fields: Option<&TickContractFields<'_>>,
    tick_data_fields: Option<TickDataFields<'_>>,
    economic_contract_overlay: Option<
        &crate::world::economic_contract_publication::PreparedEconomicContractEvent,
    >,
    alliance_war_overlay: Option<&crate::world::alliance_war_publication::PreparedAllianceWarEvent>,
    governance_meta_overlay: Option<
        &crate::world::governance_meta_publication::PreparedGovernanceMetaEvent,
    >,
    core_policy_overlay: Option<&super::core_policy_transition::PreparedCorePolicyEvent>,
    industry_overlay: Option<&super::industry_transition::PreparedIndustryEvent>,
    power_redemption_overlay: Option<
        &crate::world::power_redemption_publication::PreparedPowerRedemptionEvent,
    >,
    node_points_settlement_overlay: Option<
        &crate::world::node_points_settlement_publication::PreparedNodePointsSettlement,
    >,
    main_token_monetary_overlay: Option<
        &crate::world::main_token_monetary_publication::PreparedMainTokenMonetaryEvent,
    >,
    main_token_governance_monetary_overlay: Option<
        &crate::world::main_token_governance_monetary_publication::PreparedMainTokenGovernanceMonetaryEvent,
    >,
    main_token_restricted_claim_overlay: Option<
        &crate::world::main_token_restricted_claim_publication::PreparedMainTokenRestrictedClaimEvent,
    >,
    starter_oc_claim_overlay: Option<
        &crate::world::starter_oc_claim_publication::PreparedStarterOcClaimed,
    >,
    agent_claim_light_lifecycle_overlay: Option<
        &crate::world::agent_claim_light_lifecycle_publication::PreparedAgentClaimLightLifecycle,
    >,
    agent_claim_economic_overlay: Option<
        &crate::world::agent_claim_economic_publication::PreparedAgentClaimEconomic,
    >,
    agent_claim_terminal_overlay: Option<
        &crate::world::agent_claim_terminal_publication::PreparedAgentClaimTerminal,
    >,
    product_validation_delivery_cursor: Option<&ProductValidationDeliveryCursor>,
    industry_history_overlay: Option<
        &super::industry_history_transition::PreparedIndustryHistoryEvent,
    >,
    tick_overlay: Option<&TickStateOverlay<'_>>,
    tick_module_fields: Option<&TickModuleStateFields<'_>>,
    tick_material_replay: Option<&TickMaterialReplayFields<'_>>,
    tick_factory_builds: Option<&TickFactoryBuildFields<'_>>,
    tick_recipes: Option<TickRecipes<'_>>,
    tick_product_validation: Option<&LastProductValidationState>,
    tick_meta_progress: Option<&[(&str, &MetaProgressState)]>,
    tick_wars: Option<&TickWarFields<'_>>,
    tick_alliances: Option<&TickAllianceRows<'_>>,
    tick_claim_fields: Option<&TickClaimFields<'_>>,
    tick_claim_tokens: Option<&TickClaimTokenFields<'_>>,
    tick_rule_debits: Option<&TickRuleDebits<'_>>,
    tick_organization_membership: Option<&TickOrganizationMembership<'_>>,
    tick_votes: Option<&[TickVoteRow<'_>]>,
    tick_crises: Option<&[CrisisEdit<'_>]>,
    tick_gameplay_proposals: Option<TickGameplayProposals<'_>>,
    tick_gameplay_policy: Option<TickGameplayPolicy<'_>>,
    serializer: S,
) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    let tick_pending_recipe_jobs = tick_recipes.and_then(|rows| rows.pending);
    let tick_recipe_fields = tick_recipes.and_then(|rows| rows.fields);
    let tick_collect_data_nonces = tick_data_fields.and_then(|fields| fields.nonces);
    let tick_data_permissions = tick_data_fields.and_then(|fields| fields.permissions);
    if tick_factory_builds.is_some_and(|builds| {
        industry_overlay.is_some()
            || (builds.settled.is_empty()
                && (!builds.receipts.is_empty() || builds.stage.is_some()))
            || (builds.stage.is_some() && core_policy_overlay.is_some())
            || ((!builds.settled.is_empty() || !builds.recycled.is_empty())
                && tick_overlay.is_none_or(|overlay| overlay.factories.is_none()))
    }) {
        return Err(serde::ser::Error::custom(
            "conflicting factory build projections",
        ));
    }
    let WorldState {
        world_rules: _,
        time: _,
        agents: _,
        agent_intent_ledger: _,
        resources: _,
        materials: _,
        material_ledgers: _,
        material_profiles: _,
        logistics_routes: _,
        completed_logistics_route_ids: _,
        completed_logistics_paths: _,
        settled_logistics_transit_ids: _,
        logistics_settlement_receipts: _,
        factory_production_failure_dispositions: _,
        direct_material_transfer_receipts: _,
        product_validation_receipts: _,
        product_profiles: _,
        latest_product_validation: _,
        recipe_profiles: _,
        factory_profiles: _,
        agent_location_authorities: _,
        location_anchors: _,
        factory_site_authorities: _,
        factory_construction_power_profiles: _,
        factories: _,
        retired_factory_ids: _,
        settled_factory_build_ids: _,
        factory_construction_receipts: _,
        product_validation_attempts: _,
        product_validation_delivery_cursor: _,
        pending_factory_builds: _,
        pending_recipe_jobs: _,
        settled_recipe_job_ids: _,
        next_industry_settlement_order: _,
        industry_settlement_orders: _,
        recipe_completion_receipts: _,
        factory_recycle_receipts: _,
        pending_material_transits: _,
        industry_progress: _,
        alliances: _,
        gameplay_policy: _,
        data_access_permissions: _,
        economic_contracts: _,
        agent_claims: _,
        starter_oc_claims: _,
        authenticated_collect_data_last_nonces: _,
        agent_claim_last_processed_epoch: _,
        contract_pair_last_success_settled_at: _,
        reputation_reward_window_started_at: _,
        reputation_reward_window_accumulated: _,
        reputation_scores: _,
        wars: _,
        governance_votes: _,
        governance_proposals: _,
        governance_identity_profiles: _,
        crises: _,
        meta_progress: _,
        module_states: _,
        module_artifact_owners: _,
        module_artifact_listings: _,
        module_artifact_bids: _,
        module_instances: _,
        module_release_requests: _,
        module_release_manifest_mappings: _,
        next_module_release_request_id: _,
        module_release_role_bindings: _,
        installed_module_targets: _,
        next_module_instance_id: _,
        next_module_market_order_id: _,
        next_module_market_sale_id: _,
        main_token_config: _,
        main_token_supply: _,
        main_token_balances: _,
        restricted_starter_claim_grants: _,
        main_token_genesis_buckets: _,
        main_token_epoch_issuance_records: _,
        main_token_treasury_balances: _,
        main_token_claim_nonces: _,
        main_token_transfer_nonces: _,
        main_token_scheduled_policy_updates: _,
        main_token_node_points_bridge_records: _,
        main_token_treasury_distribution_records: _,
        restricted_starter_claim_liveops_pool_top_up_records: _,
        reward_asset_config: _,
        node_asset_balances: _,
        protocol_power_reserve: _,
        reward_mint_records: _,
        node_redeem_nonces: _,
        system_order_pool_budgets: _,
        node_identity_bindings: _,
        node_main_token_account_bindings: _,
        governance_finality_signer_registry: _,
        governance_validator_admissions: _,
        governance_finality_key_rotations: _,
        governance_bootstrap_finality_key_rotations: _,
        governance_main_token_controller_registry: _,
        reward_signature_governance_policy: _,
        ..
    } = state;

    let authorization_nonces = governance_registry_overlay
        .map_or(&state.governance_authorization_nonces, |o| {
            &o.authorization_nonces
        });
    let rotations = governance_registry_overlay
        .map_or(&state.governance_finality_key_rotations, |overlay| {
            &overlay.rotations
        });
    let bootstrap_rotations = governance_registry_overlay
        .map_or(&state.governance_bootstrap_finality_key_rotations, |o| {
            &o.bootstrap_rotations
        });
    let field_count = base_field_count(95, state, module_instance_overlay)
        + usize::from(!bootstrap_rotations.is_empty())
        + usize::from(!rotations.is_empty())
        + usize::from(!authorization_nonces.is_empty())
        + usize::from(
            tick_claim_fields.map_or(
                !state.agent_claim_acquisition_sequences.is_empty()
                    || agent_claim_economic_overlay
                        .is_some_and(|overlay| overlay.has_acquisition_sequence_update()),
                |claims| claims.has_acquisition_sequences(state),
            ),
        )
        + usize::from(
            state.world_rules.is_some()
                || tick_rule_debits.is_some()
                || world_rule_overlay.is_some()
                || industry_overlay
                    .and_then(|o| o.world_rules_projection())
                    .is_some(),
        )
        - usize::from(
            state.agent_intent_ledger.is_empty()
                && agent_intent_overlay.is_none_or(|overlay| overlay.ledger_updates.is_empty()),
        )
        - usize::from(
            state.latest_product_validation.is_none()
                && tick_product_validation.is_none()
                && governance_meta_overlay.is_none_or(|v| {
                    !matches!(
                    v,
                    crate::world::governance_meta_publication::PreparedGovernanceMetaEvent::Product(
                        _
                    )
                )
                }),
        )
        - usize::from(
            starter_oc_claim_overlay.is_none()
                && tick_claim_tokens.map_or(state.starter_oc_claims.is_empty(), |tokens| {
                    !tokens.has_starter_claims(state)
                }),
        )
        - usize::from(
            state.authenticated_collect_data_last_nonces.is_empty()
                && tick_collect_data_nonces.is_none_or(|rows| rows.is_empty())
                && economy_data_overlay.is_none_or(|overlay| !overlay.has_projected_nonces(state)),
        )
        - usize::from(
            state.product_validation_receipts.is_empty() && industry_history_overlay.is_none(),
        )
        - usize::from(
            state.factory_construction_receipts.is_empty()
                && industry_overlay.is_none_or(|v| !v.has_construction_receipt())
                && tick_factory_builds.is_none_or(|fields| fields.receipts.is_empty()),
        )
        - usize::from(
            state.product_validation_attempts.is_empty() && industry_history_overlay.is_none(),
        )
        - usize::from(
            state.recipe_completion_receipts.is_empty()
                && industry_overlay.is_none_or(|v| !v.has_completion_receipt()),
        )
        - usize::from(
            state.factory_recycle_receipts.is_empty()
                && tick_factory_builds.is_none_or(|fields| fields.recycled.is_empty())
                && industry_overlay.is_none_or(|v| !v.has_recycle_receipt()),
        )
        - usize::from(
            module_visual_entities_overlay
                .unwrap_or(&state.module_visual_entities)
                .is_empty(),
        );
    // Legacy base_field_count already accounts for the base freeze field.
    // A complete native selection may introduce its first freeze or remove
    // the last one, so replace that exact presence bit without changing any
    // unrelated optional-field rule.
    let field_count = if let Some(modules) = tick_module_fields {
        field_count - usize::from(!state.module_admission_freezes.is_empty())
            + usize::from(modules.has_freezes())
    } else {
        field_count
    };
    let mut output = serializer.serialize_struct("WorldState", field_count)?;
    serialize_prefix(&mut output, state, tick_overlay.map(|overlay| overlay.time))?;
    let tick_settlements =
        tick_contract_fields.map_or(&[][..], |rows| rows.organization_settlements);
    if let Some(overlay) = world_rule_overlay {
        output.serialize_field("world_rules", &overlay.rules)?;
    } else if tick_rule_debits.is_some()
        || tick_organization_membership.is_some()
        || !tick_settlements.is_empty()
    {
        let empty;
        let rules = match state.world_rules.as_ref() {
            Some(rules) => rules,
            // Like OrganizationEffect::write, the first admitted industrial
            // or supply receipt can create rules on a legacy parent. Never
            // synthesize an organization for membership or settlement alone.
            None if tick_rule_debits.is_some_and(|d| {
                !d.enabled.is_empty()
                    || (!d.receipts.is_empty()
                        && (!d.recovery.roots.is_empty()
                            || !d.recovery.lots.is_empty()
                            || !d.recovery.substitutes.is_empty()
                            || !d.recovery.minimum.is_empty()
                            || d.recovery.emergency.is_some()))
            }) =>
            {
                empty = Default::default();
                &empty
            }
            None => return Err(serde::ser::Error::custom("missing Tick organization rules")),
        };
        output.serialize_field(
            "world_rules",
            &super::tick_organization_membership::project_tick_rules(
                rules,
                tick_rule_debits,
                tick_organization_membership,
                tick_settlements,
            ),
        )?;
    } else if let Some(continuity) =
        economic_contract_overlay.and_then(|overlay| overlay.organization_continuity_projection())
        && let Some(rules) = industry_overlay
            .and_then(|overlay| overlay.world_rules_projection())
            .or_else(|| alliance_war_overlay.and_then(|overlay| overlay.world_rules_projection()))
            .or(state.world_rules.as_ref())
    {
        output.serialize_field(
            "world_rules",
            &crate::world_rules::WorldRulesContinuityProjection {
                base: rules,
                organization_continuity: continuity,
            },
        )?;
    } else if let Some(rules) = industry_overlay
        .and_then(|o| o.world_rules_projection())
        .or_else(|| alliance_war_overlay.and_then(|o| o.world_rules_projection()))
        .or(state.world_rules.as_ref())
    {
        output.serialize_field("world_rules", rules)?;
    }
    if let Some(overlay) = tick_overlay {
        overlay.serialize_agents(&mut output)?;
    } else if let Some(overlay) = world_rule_overlay {
        overlay.serialize_agents(state, &mut output)?;
    } else if let Some(overlay) = agent_claim_terminal_overlay {
        overlay.serialize_agents(state, &mut output)?;
    } else if let Some(overlay) = agent_claim_economic_overlay {
        overlay.serialize_agents(state, &mut output)?;
    } else if let Some(overlay) = agent_claim_light_lifecycle_overlay {
        overlay.serialize_agents(state, &mut output)?;
    } else if let Some(overlay) = starter_oc_claim_overlay {
        overlay.serialize_agents(state, &mut output)?;
    } else if let Some(overlay) = main_token_restricted_claim_overlay {
        overlay.serialize_agents(state, &mut output)?;
    } else if let Some(overlay) = main_token_monetary_overlay {
        overlay.serialize_agents(state, &mut output)?;
    } else if let Some(overlay) = power_redemption_overlay {
        overlay.serialize_agents(state, &mut output)?;
    } else if let Some(overlay) = economy_data_overlay {
        overlay.serialize_agents(state, &mut output)?;
    } else if let Some(overlay) = core_policy_overlay {
        overlay.serialize_agents(state, &mut output)?;
    } else if let Some(overlay) = industry_overlay {
        overlay.serialize_agents(state, &mut output)?;
    } else if let Some(overlay) = industry_history_overlay {
        overlay.serialize_agents(state, &mut output)?;
    } else if let Some(overlay) = governance_meta_overlay {
        overlay.serialize_agents(state, &mut output)?;
    } else if let Some(overlay) = alliance_war_overlay {
        overlay.serialize_agents(state, &mut output)?;
    } else if let Some(overlay) = economic_contract_overlay {
        overlay.serialize_agents(state, &mut output)?;
    } else if let Some(updates) = command_agent_resources {
        output.serialize_field(
            "agents",
            &super::command_projection::CommandAgentResourceMapProjection {
                agents: &state.agents,
                updates,
            },
        )?;
    } else if let Some(command_overlay) = command_overlay {
        output.serialize_field(
            "agents",
            &CommandAgentMapProjection {
                agents: &state.agents,
                updates: command_overlay.agents,
            },
        )?;
    } else {
        output.serialize_field(
            "agents",
            &AgentMapProjection {
                agents: &state.agents,
                body_overlay,
            },
        )?;
    }
    if let Some(overlay) = agent_intent_overlay
        && (!state.agent_intent_ledger.is_empty() || !overlay.ledger_updates.is_empty())
    {
        output.serialize_field(
            "agent_intent_ledger",
            &ReleaseMapProjection {
                base: &state.agent_intent_ledger,
                updates: &overlay.ledger_updates,
            },
        )?;
    } else if !state.agent_intent_ledger.is_empty() {
        output.serialize_field("agent_intent_ledger", &state.agent_intent_ledger)?;
    }
    if let Some(command_overlay) = command_overlay {
        output.serialize_field(
            "resources",
            &CommandResourceMapProjection {
                resources: &state.resources,
                updates: command_overlay.resources,
            },
        )?;
    } else if let Some(overlay) = economic_contract_overlay {
        overlay.serialize_resources(state, &mut output)?;
    } else {
        output.serialize_field("resources", &state.resources)?;
    }
    if let Some(overlay) = tick_material_replay {
        overlay.serialize_materials(state, &mut output)?;
    } else if let Some(overlay) = tick_overlay {
        overlay.serialize_materials(state, &mut output)?;
    } else if let Some(overlay) = world_rule_overlay {
        overlay.serialize_materials(state, &mut output)?;
    } else if let Some(overlay) = core_policy_overlay {
        overlay.serialize_materials(state, &mut output)?;
    } else if let Some(overlay) = industry_overlay {
        overlay.serialize_materials(state, &mut output)?;
    } else if let Some(overlay) = agent_claim_terminal_overlay {
        overlay.serialize_materials(state, &mut output)?;
    } else if let Some(overlay) = agent_claim_economic_overlay {
        overlay.serialize_materials(state, &mut output)?;
    } else if let Some(overlay) = agent_claim_light_lifecycle_overlay {
        overlay.serialize_materials(state, &mut output)?;
    } else if let Some(overlay) = starter_oc_claim_overlay {
        overlay.serialize_materials(state, &mut output)?;
    } else if let Some(overlay) = main_token_restricted_claim_overlay {
        overlay.serialize_materials(state, &mut output)?;
    } else if let Some(overlay) = main_token_governance_monetary_overlay {
        overlay.serialize_materials(state, &mut output)?;
    } else if let Some(overlay) = main_token_monetary_overlay {
        overlay.serialize_materials(state, &mut output)?;
    } else if let Some(overlay) = node_points_settlement_overlay {
        overlay.serialize_materials(state, &mut output)?;
    } else if let Some(overlay) = power_redemption_overlay {
        overlay.serialize_materials(state, &mut output)?;
    } else if let Some(overlay) = economy_data_overlay {
        overlay.serialize_material_fields(state, &mut output)?;
    } else if let Some(overlay) = module_instance_overlay {
        overlay.serialize_material_fields(state, &mut output)?;
    } else if let Some(overlay) = module_release_overlay {
        overlay.serialize_material_fields(state, &mut output)?;
    } else if let Some(overlay) = module_marketplace_overlay {
        overlay.serialize_material_fields(state, &mut output)?;
    } else if let Some(overlay) = alliance_war_overlay {
        overlay.serialize_materials(state, &mut output)?;
    } else if let Some(overlay) = economic_contract_overlay {
        overlay.serialize_materials(state, &mut output)?;
    } else {
        output.serialize_field("materials", &state.materials)?;
        output.serialize_field("material_ledgers", &state.material_ledgers)?;
    }
    if let Some(overlay) = core_policy_overlay {
        overlay.serialize_profile(state, &mut output)?;
    } else if let Some(replay) = tick_material_replay.filter(|r| !r.industry.materials.is_empty()) {
        output.serialize_field(
            "material_profiles",
            &tick_material_replay::PatchedRows {
                base: &state.material_profiles,
                changes: &replay.industry.materials,
            },
        )?;
    } else {
        output.serialize_field("material_profiles", &state.material_profiles)?;
    }
    if let Some(overlay) = tick_material_replay {
        overlay.serialize_logistics(state, tick_recipe_fields.as_ref(), &mut output)?;
    } else if let Some(overlay) = industry_overlay {
        overlay.serialize_logistics(state, &mut output)?;
    } else {
        output.serialize_field("logistics_routes", &state.logistics_routes)?;
        output.serialize_field(
            "completed_logistics_route_ids",
            &state.completed_logistics_route_ids,
        )?;
        tick_recipe::serialize_paths(tick_recipe_fields.as_ref(), state, None, &mut output)?;
        output.serialize_field(
            "settled_logistics_transit_ids",
            &state.settled_logistics_transit_ids,
        )?;
        output.serialize_field(
            "logistics_settlement_receipts",
            &state.logistics_settlement_receipts,
        )?;
        output.serialize_field(
            "direct_material_transfer_receipts",
            &state.direct_material_transfer_receipts,
        )?;
    }
    if let Some(overlay) = industry_overlay {
        overlay.serialize_failure_dispositions(state, &mut output)?;
    } else {
        output.serialize_field(
            "factory_production_failure_dispositions",
            &state.factory_production_failure_dispositions,
        )?;
    }
    if let Some(overlay) = industry_history_overlay {
        overlay.serialize_receipts(state, &mut output)?;
    } else if !state.product_validation_receipts.is_empty() {
        output.serialize_field(
            "product_validation_receipts",
            &state.product_validation_receipts,
        )?;
    }
    if let Some(overlay) = module_release_overlay {
        output.serialize_field(
            "product_profiles",
            &ReleaseMapProjection {
                base: &state.product_profiles,
                updates: &overlay.products,
            },
        )?;
    } else if let Some(replay) = tick_material_replay.filter(|r| !r.industry.products.is_empty()) {
        output.serialize_field(
            "product_profiles",
            &tick_material_replay::PatchedRows {
                base: &state.product_profiles,
                changes: &replay.industry.products,
            },
        )?;
    } else {
        output.serialize_field("product_profiles", &state.product_profiles)?;
    }
    if let Some(product) = tick_product_validation {
        output.serialize_field("latest_product_validation", &Some(product))?;
    } else if let Some(overlay) = governance_meta_overlay {
        overlay.serialize_product(state, &mut output)?;
    } else if let Some(overlay) = industry_history_overlay {
        overlay.serialize_latest(state, &mut output)?;
    } else if state.latest_product_validation.is_some() {
        output.serialize_field(
            "latest_product_validation",
            &state.latest_product_validation,
        )?;
    }
    if let Some(overlay) = module_release_overlay {
        output.serialize_field(
            "recipe_profiles",
            &ReleaseMapProjection {
                base: &state.recipe_profiles,
                updates: &overlay.recipes,
            },
        )?;
        output.serialize_field(
            "factory_profiles",
            &ReleaseMapProjection {
                base: &state.factory_profiles,
                updates: &overlay.factories,
            },
        )?;
    } else {
        if let Some(replay) = tick_material_replay.filter(|r| !r.industry.recipes.is_empty()) {
            output.serialize_field(
                "recipe_profiles",
                &tick_material_replay::PatchedRows {
                    base: &state.recipe_profiles,
                    changes: &replay.industry.recipes,
                },
            )?;
        } else {
            output.serialize_field("recipe_profiles", &state.recipe_profiles)?;
        }
        if let Some(replay) = tick_material_replay.filter(|r| !r.industry.factories.is_empty()) {
            output.serialize_field(
                "factory_profiles",
                &tick_material_replay::PatchedRows {
                    base: &state.factory_profiles,
                    changes: &replay.industry.factories,
                },
            )?;
        } else {
            output.serialize_field("factory_profiles", &state.factory_profiles)?;
        }
    }
    if let Some(overlay) = industry_history_overlay {
        overlay.serialize_authorities(state, &mut output)?;
    } else if let Some(rows) = tick_rule_debits.filter(|d| !d.recovery.claims.is_empty()) {
        rows.recovery.serialize_starter_sites(state, &mut output)?;
    } else {
        output.serialize_field(
            "agent_location_authorities",
            &crate::world::economy_data_publication::SparseMapProjection {
                base: &state.agent_location_authorities,
                updates: &world_rule_overlay
                    .map(|o| o.locations.clone())
                    .unwrap_or_default(),
                deletion: None,
            },
        )?;
        output.serialize_field("location_anchors", &state.location_anchors)?;
        output.serialize_field(
            "factory_site_authorities",
            &crate::world::economy_data_publication::SparseMapProjection {
                base: &state.factory_site_authorities,
                updates: &world_rule_overlay
                    .map(|overlay| overlay.sites.clone())
                    .unwrap_or_default(),
                deletion: None,
            },
        )?;
        output.serialize_field(
            "factory_construction_power_profiles",
            &state.factory_construction_power_profiles,
        )?;
    }
    if let Some(overlay) = industry_overlay {
        overlay.serialize_factory_fields(state, &mut output)?;
    } else {
        if let Some(overlay) = tick_overlay.filter(|overlay| overlay.factories.is_some()) {
            overlay.serialize_factories(&mut output)?;
        } else {
            output.serialize_field("factories", &state.factories)?;
        }
        if let Some(builds) = tick_factory_builds {
            builds.serialize_retired(state, &mut output)?;
            builds.serialize_jobs(state, &mut output)?;
        } else {
            output.serialize_field("retired_factory_ids", &state.retired_factory_ids)?;
            output.serialize_field(
                "settled_factory_build_ids",
                &state.settled_factory_build_ids,
            )?;
            output.serialize_field("pending_factory_builds", &state.pending_factory_builds)?;
        }
        if let Some(jobs) = tick_pending_recipe_jobs {
            output.serialize_field(
                "pending_recipe_jobs",
                &tick_material_replay::PatchedRows {
                    base: &state.pending_recipe_jobs,
                    changes: jobs,
                },
            )?;
        } else {
            output.serialize_field("pending_recipe_jobs", &state.pending_recipe_jobs)?;
        }
        output.serialize_field("settled_recipe_job_ids", &state.settled_recipe_job_ids)?;
    }
    if let Some(overlay) = industry_overlay {
        overlay.serialize_construction_receipts(state, &mut output)?;
    } else if let Some(builds) = tick_factory_builds {
        builds.serialize_receipts(state, &mut output)?;
    } else if !state.factory_construction_receipts.is_empty() {
        output.serialize_field(
            "factory_construction_receipts",
            &state.factory_construction_receipts,
        )?;
    }
    if let Some(overlay) = industry_history_overlay {
        overlay.serialize_attempts(state, &mut output)?;
    } else if !state.product_validation_attempts.is_empty() {
        output.serialize_field(
            "product_validation_attempts",
            &state.product_validation_attempts,
        )?;
    }
    output.serialize_field(
        "product_validation_delivery_cursor",
        &product_validation_delivery_cursor.unwrap_or(&state.product_validation_delivery_cursor),
    )?;
    if let Some(overlay) = industry_overlay {
        overlay.serialize_settlement_history(state, &mut output)?;
    } else {
        output.serialize_field(
            "next_industry_settlement_order",
            &state.next_industry_settlement_order,
        )?;
        output.serialize_field(
            "industry_settlement_orders",
            &state.industry_settlement_orders,
        )?;
    }
    if let Some(overlay) = industry_overlay {
        overlay.serialize_terminal_receipts(state, &mut output)?;
    } else {
        if !state.recipe_completion_receipts.is_empty() {
            output.serialize_field(
                "recipe_completion_receipts",
                &state.recipe_completion_receipts,
            )?;
        }
        if let Some(builds) = tick_factory_builds.filter(|fields| !fields.recycled.is_empty()) {
            builds.serialize_recycled(state, &mut output)?;
        } else if !state.factory_recycle_receipts.is_empty() {
            output.serialize_field("factory_recycle_receipts", &state.factory_recycle_receipts)?;
        }
    }
    if let Some(overlay) = industry_overlay {
        overlay.serialize_pending_and_progress(state, &mut output)?;
    } else {
        if let Some(overlay) = tick_material_replay {
            overlay.serialize_pending(state, &mut output)?;
        } else {
            output.serialize_field(
                "pending_material_transits",
                &state.pending_material_transits,
            )?;
        }
        let stage = tick_factory_builds
            .and_then(|builds| builds.stage)
            .or_else(|| tick_gameplay_policy.and_then(|fields| fields.stage));
        let completions = tick_material_replay.map_or(0, |r| r.industry.settlements.len() as u64);
        if stage.is_some() || tick_recipe_fields.is_some() || completions != 0 {
            tick_factory_builds::serialize_progress(
                &state.industry_progress,
                completions,
                stage,
                tick_recipe_fields.as_ref(),
                &mut output,
            )?;
        } else {
            output.serialize_field(
                "industry_progress",
                core_policy_overlay.map_or(&state.industry_progress, |overlay| {
                    overlay.projected_progress(state)
                }),
            )?;
        }
    }
    if let Some(overlay) = world_rule_overlay {
        overlay.serialize_alliances(state, &mut output)?;
    } else if let Some(overlay) = alliance_war_overlay {
        overlay.serialize_alliances(state, &mut output)?;
    } else if let Some(rows) = tick_alliances {
        rows.serialize(state, &mut output)?;
    } else {
        output.serialize_field("alliances", &state.alliances)?;
    }
    output.serialize_field(
        "gameplay_policy",
        tick_gameplay_policy
            .map(|fields| fields.policy)
            .unwrap_or_else(|| {
                core_policy_overlay.map_or(&state.gameplay_policy, |overlay| {
                    overlay.projected_policy(state)
                })
            }),
    )?;
    if let Some(edits) = tick_data_permissions {
        if !edits.windows(2).all(|pair| pair[0].0 < pair[1].0) {
            return Err(serde::ser::Error::custom(
                "invalid Tick Data permission order",
            ));
        }
        output.serialize_field(
            "data_access_permissions",
            &claims::Rows::new(&state.data_access_permissions, edits),
        )?;
    } else if let Some(overlay) = economy_data_overlay {
        overlay.serialize_permissions(state, &mut output)?;
    } else {
        output.serialize_field("data_access_permissions", &state.data_access_permissions)?;
    }
    if let Some(fields) = tick_contract_fields {
        fields.serialize_contracts(state, &mut output)?;
    } else if let Some(overlay) = economic_contract_overlay {
        overlay.serialize_contracts(state, &mut output)?;
    } else {
        output.serialize_field("economic_contracts", &state.economic_contracts)?;
    }
    claims::serialize_claim_projection(
        state,
        &mut output,
        agent_claim_terminal_overlay,
        agent_claim_economic_overlay,
        agent_claim_light_lifecycle_overlay,
        tick_claim_fields,
    )?;
    if let Some(tokens) = tick_claim_tokens {
        tokens.serialize_starter_claims(state, &mut output)?;
    } else if let Some(overlay) = starter_oc_claim_overlay {
        overlay.serialize_claims(state, &mut output)?;
    } else if !state.starter_oc_claims.is_empty() {
        output.serialize_field("starter_oc_claims", &state.starter_oc_claims)?;
    }
    if let Some(edits) = tick_collect_data_nonces.filter(|rows| !rows.is_empty()) {
        if !edits.windows(2).all(|pair| pair[0].0 < pair[1].0)
            || edits
                .iter()
                .any(|(_, row)| row.is_none_or(|row| row.is_empty()))
        {
            return Err(serde::ser::Error::custom(
                "invalid Tick collection nonce rows",
            ));
        }
        output.serialize_field(
            "authenticated_collect_data_last_nonces",
            &claims::Rows::new(&state.authenticated_collect_data_last_nonces, edits),
        )?;
    } else if let Some(overlay) = economy_data_overlay
        && overlay.has_projected_nonces(state)
    {
        overlay.serialize_nonces(state, &mut output)?;
    } else if !state.authenticated_collect_data_last_nonces.is_empty() {
        output.serialize_field(
            "authenticated_collect_data_last_nonces",
            &state.authenticated_collect_data_last_nonces,
        )?;
    }
    if let Some(claims) = tick_claim_fields {
        output.serialize_field("agent_claim_last_processed_epoch", &claims.last_epoch)?;
    } else if let Some(overlay) = agent_claim_terminal_overlay {
        overlay.serialize_last_epoch(&mut output)?;
    } else if let Some(overlay) = agent_claim_economic_overlay {
        overlay.serialize_last_epoch(&mut output)?;
    } else {
        output.serialize_field(
            "agent_claim_last_processed_epoch",
            &state.agent_claim_last_processed_epoch,
        )?;
    }
    if let Some(fields) = tick_contract_fields {
        fields.serialize_reputation(state, tick_wars, &mut output)?;
    } else if let Some(overlay) = economic_contract_overlay {
        overlay.serialize_reputation(state, &mut output)?;
    } else {
        output.serialize_field(
            "contract_pair_last_success_settled_at",
            &state.contract_pair_last_success_settled_at,
        )?;
        output.serialize_field(
            "reputation_reward_window_started_at",
            &state.reputation_reward_window_started_at,
        )?;
        output.serialize_field(
            "reputation_reward_window_accumulated",
            &state.reputation_reward_window_accumulated,
        )?;
        if let Some(fields) = tick_wars {
            fields.serialize_reputation(state, &mut output)?;
        } else if let Some(overlay) = alliance_war_overlay {
            overlay.serialize_reputation(state, &mut output)?;
        } else {
            output.serialize_field("reputation_scores", &state.reputation_scores)?;
        }
    }
    if let Some(fields) = tick_wars {
        fields.serialize_wars(state, &mut output)?;
    } else if let Some(overlay) = alliance_war_overlay {
        overlay.serialize_wars(state, &mut output)?;
    } else {
        output.serialize_field("wars", &state.wars)?;
    }
    if tick_votes.is_some() || tick_gameplay_proposals.is_some() {
        if let Some(votes) = tick_votes {
            output.serialize_field(
                "governance_votes",
                &super::tick_governance_votes::TickVoteProjection(&state.governance_votes, votes),
            )?;
        } else {
            output.serialize_field("governance_votes", &state.governance_votes)?;
        }
        if let Some(proposals) = tick_gameplay_proposals {
            proposals.serialize_proposals(state, &mut output)?;
        } else {
            output.serialize_field("governance_proposals", &state.governance_proposals)?;
        }
    } else if let Some(overlay) = governance_meta_overlay {
        overlay.serialize_governance(state, &mut output)?;
    } else {
        output.serialize_field("governance_votes", &state.governance_votes)?;
        output.serialize_field("governance_proposals", &state.governance_proposals)?;
    }
    if let Some(overlay) = governance_identity_profile_overlay {
        if !overlay.allow_insert
            && !state
                .governance_identity_profiles
                .contains_key(overlay.target_agent_id.as_str())
        {
            return Err(serde::ser::Error::custom(format!(
                "governance identity profile overlay target not found: {}",
                overlay.target_agent_id
            )));
        }
        output.serialize_field(
            "governance_identity_profiles",
            &GovernanceIdentityProfileMapProjection {
                profiles: &state.governance_identity_profiles,
                overlay,
            },
        )?;
    } else {
        output.serialize_field(
            "governance_identity_profiles",
            &state.governance_identity_profiles,
        )?;
    }
    if let Some(rows) = tick_crises {
        if !rows.windows(2).all(|pair| pair[0].0 < pair[1].0) {
            return Err(serde::ser::Error::custom("invalid Tick crisis order"));
        }
        output.serialize_field("crises", &claims::Rows::new(&state.crises, rows))?;
    } else if let Some(overlay) = governance_meta_overlay {
        overlay.serialize_crises(state, &mut output)?;
    } else {
        output.serialize_field("crises", &state.crises)?;
    }
    if let Some(rows) = tick_meta_progress {
        output.serialize_field(
            "meta_progress",
            &MetaProgressProjection {
                retained: &state.meta_progress,
                rows,
            },
        )?;
    } else if let Some(overlay) = governance_meta_overlay {
        overlay.serialize_meta(state, &mut output)?;
    } else {
        output.serialize_field("meta_progress", &state.meta_progress)?;
    }
    if let Some(command_overlay) = command_overlay {
        output.serialize_field(
            "module_states",
            &CommandModuleStateMapProjection {
                module_states: &state.module_states,
                updates: command_overlay.module_states,
            },
        )?;
    } else {
        output.serialize_field("module_states", &state.module_states)?;
    }
    let module_visual_entities =
        module_visual_entities_overlay.unwrap_or(&state.module_visual_entities);
    if !module_visual_entities.is_empty() {
        output.serialize_field("module_visual_entities", module_visual_entities)?;
    }
    if let Some(overlay) = module_marketplace_overlay {
        overlay.serialize_market_fields(state, &mut output)?;
    } else {
        if let Some(modules) = tick_module_fields {
            modules.serialize_owners(&mut output)?;
        } else {
            output.serialize_field("module_artifact_owners", &state.module_artifact_owners)?;
        }
        if let Some(market) = tick_module_fields.and_then(|m| m.market) {
            market.serialize_books(state, &mut output)?;
        } else {
            output.serialize_field("module_artifact_listings", &state.module_artifact_listings)?;
            output.serialize_field("module_artifact_bids", &state.module_artifact_bids)?;
        }
    }
    if let Some(modules) = tick_module_fields {
        modules.serialize_instances(&mut output)?;
    } else {
        serialize_module_instance_projection(state, module_instance_overlay, &mut output)?;
    }
    let module_release_overlay = tick_module_fields
        .and_then(|m| m.review)
        .map(|r| r.rows())
        .or(module_release_overlay);
    if let Some(overlay) = module_release_overlay {
        output.serialize_field(
            "module_release_requests",
            &ReleaseMapProjection {
                base: &state.module_release_requests,
                updates: &overlay.requests,
            },
        )?;
        output.serialize_field(
            "module_release_manifest_mappings",
            &ReleaseMapProjection {
                base: &state.module_release_manifest_mappings,
                updates: &overlay.mappings,
            },
        )?;
    } else {
        output.serialize_field("module_release_requests", &state.module_release_requests)?;
        output.serialize_field(
            "module_release_manifest_mappings",
            &state.module_release_manifest_mappings,
        )?;
    }
    output.serialize_field(
        "next_module_release_request_id",
        &module_release_overlay
            .and_then(|overlay| overlay.next_request_id)
            .unwrap_or(state.next_module_release_request_id),
    )?;
    if let Some(overlay) = module_release_overlay {
        output.serialize_field(
            "module_release_role_bindings",
            &module_release_transition::ReleaseOptionalMapProjection {
                base: &state.module_release_role_bindings,
                updates: &overlay.role_bindings,
            },
        )?;
    } else {
        output.serialize_field(
            "module_release_role_bindings",
            &state.module_release_role_bindings,
        )?;
    }
    if let Some(modules) = tick_module_fields {
        modules.serialize_targets(&mut output)?;
    } else if let Some(overlay) = module_instance_overlay {
        overlay.serialize_target_fields(state, &mut output)?;
    } else {
        output.serialize_field("installed_module_targets", &state.installed_module_targets)?;
        output.serialize_field("next_module_instance_id", &state.next_module_instance_id)?;
    }
    if let Some(overlay) = module_marketplace_overlay {
        overlay.serialize_counter_fields(&mut output)?;
    } else {
        output.serialize_field(
            "next_module_market_order_id",
            &tick_module_fields
                .and_then(|m| m.market)
                .and_then(|m| m.order)
                .unwrap_or(state.next_module_market_order_id),
        )?;
        output.serialize_field(
            "next_module_market_sale_id",
            &tick_module_fields
                .and_then(|m| m.market)
                .and_then(|m| m.sale)
                .unwrap_or(state.next_module_market_sale_id),
        )?;
    }
    output.serialize_field("main_token_config", &state.main_token_config)?;
    if let Some(tokens) = tick_claim_tokens {
        tokens.serialize_balances(state, &mut output)?;
    } else if let Some(overlay) = world_rule_overlay.filter(|o| o.claim.is_none()) {
        output.serialize_field("main_token_supply", &state.main_token_supply)?;
        output.serialize_field(
            "main_token_balances",
            &crate::world::economy_data_publication::SparseMapProjection {
                base: &state.main_token_balances,
                updates: &overlay.token_accounts,
                deletion: None,
            },
        )?;
    } else if let Some(overlay) = agent_claim_terminal_overlay {
        overlay.serialize_token(state, &mut output)?;
    } else if let Some(overlay) = agent_claim_economic_overlay {
        overlay.serialize_token(state, &mut output)?;
    } else if let Some(overlay) = starter_oc_claim_overlay {
        overlay.serialize_supply_balances(state, &mut output)?;
    } else if let Some(overlay) = main_token_restricted_claim_overlay {
        overlay.serialize_supply_balances(state, &mut output)?;
    } else if let Some(overlay) = main_token_governance_monetary_overlay {
        overlay.serialize_supply_balances(state, &mut output)?;
    } else if let Some(overlay) = main_token_monetary_overlay {
        overlay.serialize_supply_balances(state, &mut output)?;
    } else if let Some(overlay) = node_points_settlement_overlay {
        overlay.serialize_main_token_accounts(state, &mut output)?;
    } else {
        output.serialize_field("main_token_supply", &state.main_token_supply)?;
        output.serialize_field("main_token_balances", &state.main_token_balances)?;
    }
    let rewards = tick_claim_tokens.and_then(|r| r.rewards);
    let restricted = tick_claim_tokens.and_then(|t| t.restricted);
    if let Some(overlay) = main_token_restricted_claim_overlay {
        overlay.serialize_grants(state, &mut output)?;
    } else if let Some(rows) = restricted {
        output.serialize_field(
            "restricted_starter_claim_grants",
            &tick_material_replay::PatchedRows {
                base: &state.restricted_starter_claim_grants,
                changes: &rows.grants,
            },
        )?;
    } else {
        output.serialize_field(
            "restricted_starter_claim_grants",
            &state.restricted_starter_claim_grants,
        )?;
    }
    if let Some(overlay) = main_token_monetary_overlay {
        overlay.serialize_buckets(state, &mut output)?;
        overlay.serialize_issuance(state, &mut output)?;
    } else {
        TickClaimTokenFields::serialize_vesting_and_issuance(
            tick_claim_tokens,
            state,
            &mut output,
        )?;
    }
    if let Some(tokens) = tick_claim_tokens {
        tokens.serialize_treasury(state, &mut output)?;
    } else if let Some(overlay) = agent_claim_terminal_overlay {
        overlay.serialize_treasury(state, &mut output)?;
    } else if let Some(overlay) = agent_claim_economic_overlay {
        overlay.serialize_treasury(state, &mut output)?;
    } else if let Some(overlay) = starter_oc_claim_overlay {
        overlay.serialize_treasury(state, &mut output)?;
    } else if let Some(overlay) = main_token_restricted_claim_overlay {
        overlay.serialize_treasury(state, &mut output)?;
    } else if let Some(overlay) = main_token_governance_monetary_overlay {
        overlay.serialize_treasury(state, &mut output)?;
    } else if let Some(overlay) = main_token_monetary_overlay {
        overlay.serialize_treasury(state, &mut output)?;
    } else if let Some(overlay) = node_points_settlement_overlay {
        overlay.serialize_treasury(state, &mut output)?;
    } else {
        output.serialize_field(
            "main_token_treasury_balances",
            &state.main_token_treasury_balances,
        )?;
    }
    if let Some(overlay) = main_token_monetary_overlay {
        overlay.serialize_claim_nonces(state, &mut output)?;
        overlay.serialize_transfer_nonces(state, &mut output)?;
    } else {
        TickClaimTokenFields::serialize_nonces(tick_claim_tokens, state, &mut output)?;
    }
    if let Some(overlay) = main_token_governance_monetary_overlay {
        overlay.serialize_scheduled(state, &mut output)?;
    } else {
        TickClaimTokenFields::serialize_policies(tick_claim_tokens, state, &mut output)?;
    }
    if let Some(overlay) = node_points_settlement_overlay {
        overlay.serialize_bridge(state, &mut output)?;
    } else if let Some(r) = rewards {
        output.serialize_field(
            "main_token_node_points_bridge_records",
            &tick_material_replay::PatchedRows {
                base: &state.main_token_node_points_bridge_records,
                changes: &r.bridges,
            },
        )?;
    } else {
        output.serialize_field(
            "main_token_node_points_bridge_records",
            &state.main_token_node_points_bridge_records,
        )?;
    }
    if let Some(overlay) = main_token_governance_monetary_overlay {
        overlay.serialize_distributions(state, &mut output)?;
    } else {
        TickClaimTokenFields::serialize_distributions(tick_claim_tokens, state, &mut output)?;
    }
    if let Some(overlay) = main_token_restricted_claim_overlay {
        overlay.serialize_topups(state, &mut output)?;
    } else if let Some(rows) = restricted {
        output.serialize_field(
            "restricted_starter_claim_liveops_pool_top_up_records",
            &tick_material_replay::PatchedRows {
                base: &state.restricted_starter_claim_liveops_pool_top_up_records,
                changes: &rows.topups,
            },
        )?;
    } else {
        output.serialize_field(
            "restricted_starter_claim_liveops_pool_top_up_records",
            &state.restricted_starter_claim_liveops_pool_top_up_records,
        )?;
    }
    tick_rewards::serialize(
        &mut output,
        state,
        rewards,
        node_points_settlement_overlay,
        power_redemption_overlay,
    )?;
    governance::serialize_fields(&mut output, state, restricted, governance_registry_overlay)?;
    output.end()
}
