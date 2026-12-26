//! Governance, module marketplace/release, main-token, and finality projection tail fields.
use super::*;
use serde::ser::{SerializeMap, SerializeStruct};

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

pub(super) struct TailProjectionInputs<'a> {
    pub(super) state: &'a WorldState,
    pub(super) world_rule_overlay: Option<&'a crate::world_rules::PreparedWorldRule>,
    pub(super) command_overlay: Option<&'a CommandStateOverlay<'a>>,
    pub(super) module_visual_entities_overlay: Option<&'a BTreeMap<String, ModuleVisualEntity>>,
    pub(super) module_instance_overlay:
        Option<&'a module_instance_transition::PreparedModuleInstance>,
    pub(super) module_release_overlay: Option<&'a module_release_transition::PreparedModuleRelease>,
    pub(super) module_marketplace_overlay:
        Option<&'a module_marketplace_transition::PreparedModuleMarketplace>,
    pub(super) governance_identity_profile_overlay: Option<&'a GovernanceIdentityProfileOverlay>,
    pub(super) governance_registry_overlay:
        Option<&'a crate::world::governance_registry_publication::PreparedGovernanceRegistryEvent>,
    pub(super) economy_data_overlay:
        Option<&'a crate::world::economy_data_publication::PreparedEconomyDataEvent>,
    pub(super) tick_contract_fields: Option<&'a TickContractFields<'a>>,
    pub(super) tick_data_fields: Option<TickDataFields<'a>>,
    pub(super) economic_contract_overlay:
        Option<&'a crate::world::economic_contract_publication::PreparedEconomicContractEvent>,
    pub(super) alliance_war_overlay:
        Option<&'a crate::world::alliance_war_publication::PreparedAllianceWarEvent>,
    pub(super) governance_meta_overlay:
        Option<&'a crate::world::governance_meta_publication::PreparedGovernanceMetaEvent>,
    pub(super) core_policy_overlay: Option<&'a super::super::core_policy_transition::PreparedCorePolicyEvent>,
    pub(super) power_redemption_overlay:
        Option<&'a crate::world::power_redemption_publication::PreparedPowerRedemptionEvent>,
    pub(super) node_points_settlement_overlay:
        Option<&'a crate::world::node_points_settlement_publication::PreparedNodePointsSettlement>,
    pub(super) main_token_monetary_overlay:
        Option<&'a crate::world::main_token_monetary_publication::PreparedMainTokenMonetaryEvent>,
    pub(super) main_token_governance_monetary_overlay: Option<
        &'a crate::world::main_token_governance_monetary_publication::PreparedMainTokenGovernanceMonetaryEvent,
    >,
    pub(super) main_token_restricted_claim_overlay: Option<
        &'a crate::world::main_token_restricted_claim_publication::PreparedMainTokenRestrictedClaimEvent,
    >,
    pub(super) starter_oc_claim_overlay:
        Option<&'a crate::world::starter_oc_claim_publication::PreparedStarterOcClaimed>,
    pub(super) agent_claim_light_lifecycle_overlay: Option<
        &'a crate::world::agent_claim_light_lifecycle_publication::PreparedAgentClaimLightLifecycle,
    >,
    pub(super) agent_claim_economic_overlay:
        Option<&'a crate::world::agent_claim_economic_publication::PreparedAgentClaimEconomic>,
    pub(super) agent_claim_terminal_overlay:
        Option<&'a crate::world::agent_claim_terminal_publication::PreparedAgentClaimTerminal>,
    pub(super) tick_module_fields: Option<&'a TickModuleStateFields<'a>>,
    pub(super) tick_meta_progress: Option<&'a [(&'a str, &'a MetaProgressState)]>,
    pub(super) tick_wars: Option<&'a TickWarFields<'a>>,
    pub(super) tick_alliances: Option<&'a TickAllianceRows<'a>>,
    pub(super) tick_claim_fields: Option<&'a TickClaimFields<'a>>,
    pub(super) tick_claim_tokens: Option<&'a TickClaimTokenFields<'a>>,
    pub(super) tick_votes: Option<&'a [TickVoteRow<'a>]>,
    pub(super) tick_crises: Option<&'a [CrisisEdit<'a>]>,
    pub(super) tick_gameplay_proposals: Option<TickGameplayProposals<'a>>,
    pub(super) tick_gameplay_policy: Option<TickGameplayPolicy<'a>>,
}

pub(super) fn serialize_governance_and_tokens<T: SerializeStruct>(
    inputs: &TailProjectionInputs<'_>,
    output: &mut T,
) -> Result<(), T::Error> {
    let TailProjectionInputs {
        state,
        world_rule_overlay,
        command_overlay,
        module_visual_entities_overlay,
        module_instance_overlay,
        module_release_overlay,
        module_marketplace_overlay,
        governance_identity_profile_overlay,
        governance_registry_overlay,
        economy_data_overlay,
        tick_contract_fields,
        tick_data_fields,
        economic_contract_overlay,
        alliance_war_overlay,
        governance_meta_overlay,
        core_policy_overlay,
        power_redemption_overlay,
        node_points_settlement_overlay,
        main_token_monetary_overlay,
        main_token_governance_monetary_overlay,
        main_token_restricted_claim_overlay,
        starter_oc_claim_overlay,
        agent_claim_light_lifecycle_overlay,
        agent_claim_economic_overlay,
        agent_claim_terminal_overlay,
        tick_module_fields,
        tick_meta_progress,
        tick_wars,
        tick_alliances,
        tick_claim_fields,
        tick_claim_tokens,
        tick_votes,
        tick_crises,
        tick_gameplay_proposals,
        tick_gameplay_policy,
    } = *inputs;
    let tick_collect_data_nonces = tick_data_fields.and_then(|fields| fields.nonces);
    let tick_data_permissions = tick_data_fields.and_then(|fields| fields.permissions);
    if let Some(overlay) = world_rule_overlay {
        overlay.serialize_alliances(state, output)?;
    } else if let Some(overlay) = alliance_war_overlay {
        overlay.serialize_alliances(state, output)?;
    } else if let Some(rows) = tick_alliances {
        rows.serialize(state, output)?;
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
        overlay.serialize_permissions(state, output)?;
    } else {
        output.serialize_field("data_access_permissions", &state.data_access_permissions)?;
    }
    if let Some(fields) = tick_contract_fields {
        fields.serialize_contracts(state, output)?;
    } else if let Some(overlay) = economic_contract_overlay {
        overlay.serialize_contracts(state, output)?;
    } else {
        output.serialize_field("economic_contracts", &state.economic_contracts)?;
    }
    claims::serialize_claim_projection(
        state,
        output,
        agent_claim_terminal_overlay,
        agent_claim_economic_overlay,
        agent_claim_light_lifecycle_overlay,
        tick_claim_fields,
    )?;
    if let Some(tokens) = tick_claim_tokens {
        tokens.serialize_starter_claims(state, output)?;
    } else if let Some(overlay) = starter_oc_claim_overlay {
        overlay.serialize_claims(state, output)?;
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
        overlay.serialize_nonces(state, output)?;
    } else if !state.authenticated_collect_data_last_nonces.is_empty() {
        output.serialize_field(
            "authenticated_collect_data_last_nonces",
            &state.authenticated_collect_data_last_nonces,
        )?;
    }
    if let Some(claims) = tick_claim_fields {
        output.serialize_field("agent_claim_last_processed_epoch", &claims.last_epoch)?;
    } else if let Some(overlay) = agent_claim_terminal_overlay {
        overlay.serialize_last_epoch(output)?;
    } else if let Some(overlay) = agent_claim_economic_overlay {
        overlay.serialize_last_epoch(output)?;
    } else {
        output.serialize_field(
            "agent_claim_last_processed_epoch",
            &state.agent_claim_last_processed_epoch,
        )?;
    }
    if let Some(fields) = tick_contract_fields {
        fields.serialize_reputation(state, tick_wars, output)?;
    } else if let Some(overlay) = economic_contract_overlay {
        overlay.serialize_reputation(state, output)?;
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
            fields.serialize_reputation(state, output)?;
        } else if let Some(overlay) = alliance_war_overlay {
            overlay.serialize_reputation(state, output)?;
        } else {
            output.serialize_field("reputation_scores", &state.reputation_scores)?;
        }
    }
    if let Some(fields) = tick_wars {
        fields.serialize_wars(state, output)?;
    } else if let Some(overlay) = alliance_war_overlay {
        overlay.serialize_wars(state, output)?;
    } else {
        output.serialize_field("wars", &state.wars)?;
    }
    if tick_votes.is_some() || tick_gameplay_proposals.is_some() {
        if let Some(votes) = tick_votes {
            output.serialize_field(
                "governance_votes",
                &super::super::tick_governance_votes::TickVoteProjection(
                    &state.governance_votes,
                    votes,
                ),
            )?;
        } else {
            output.serialize_field("governance_votes", &state.governance_votes)?;
        }
        if let Some(proposals) = tick_gameplay_proposals {
            proposals.serialize_proposals(state, output)?;
        } else {
            output.serialize_field("governance_proposals", &state.governance_proposals)?;
        }
    } else if let Some(overlay) = governance_meta_overlay {
        overlay.serialize_governance(state, output)?;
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
        overlay.serialize_crises(state, output)?;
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
        overlay.serialize_meta(state, output)?;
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
        overlay.serialize_market_fields(state, output)?;
    } else {
        if let Some(modules) = tick_module_fields {
            modules.serialize_owners(output)?;
        } else {
            output.serialize_field("module_artifact_owners", &state.module_artifact_owners)?;
        }
        if let Some(market) = tick_module_fields.and_then(|m| m.market) {
            market.serialize_books(state, output)?;
        } else {
            output.serialize_field("module_artifact_listings", &state.module_artifact_listings)?;
            output.serialize_field("module_artifact_bids", &state.module_artifact_bids)?;
        }
    }
    if let Some(modules) = tick_module_fields {
        modules.serialize_instances(output)?;
    } else {
        serialize_module_instance_projection(state, module_instance_overlay, output)?;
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
        modules.serialize_targets(output)?;
    } else if let Some(overlay) = module_instance_overlay {
        overlay.serialize_target_fields(state, output)?;
    } else {
        output.serialize_field("installed_module_targets", &state.installed_module_targets)?;
        output.serialize_field("next_module_instance_id", &state.next_module_instance_id)?;
    }
    if let Some(overlay) = module_marketplace_overlay {
        overlay.serialize_counter_fields(output)?;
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
    output.serialize_field(
        "main_token_config",
        &DecimalMainTokenConfigView::from(&state.main_token_config),
    )?;
    if let Some(tokens) = tick_claim_tokens {
        tokens.serialize_balances(state, output)?;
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
        overlay.serialize_token(state, output)?;
    } else if let Some(overlay) = agent_claim_economic_overlay {
        overlay.serialize_token(state, output)?;
    } else if let Some(overlay) = starter_oc_claim_overlay {
        overlay.serialize_supply_balances(state, output)?;
    } else if let Some(overlay) = main_token_restricted_claim_overlay {
        overlay.serialize_supply_balances(state, output)?;
    } else if let Some(overlay) = main_token_governance_monetary_overlay {
        overlay.serialize_supply_balances(state, output)?;
    } else if let Some(overlay) = main_token_monetary_overlay {
        overlay.serialize_supply_balances(state, output)?;
    } else if let Some(overlay) = node_points_settlement_overlay {
        overlay.serialize_main_token_accounts(state, output)?;
    } else {
        output.serialize_field("main_token_supply", &state.main_token_supply)?;
        output.serialize_field("main_token_balances", &state.main_token_balances)?;
    }
    let rewards = tick_claim_tokens.and_then(|r| r.rewards);
    let restricted = tick_claim_tokens.and_then(|t| t.restricted);
    if let Some(overlay) = main_token_restricted_claim_overlay {
        overlay.serialize_grants(state, output)?;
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
        overlay.serialize_buckets(state, output)?;
        overlay.serialize_issuance(state, output)?;
    } else {
        TickClaimTokenFields::serialize_vesting_and_issuance(tick_claim_tokens, state, output)?;
    }
    if let Some(tokens) = tick_claim_tokens {
        tokens.serialize_treasury(state, output)?;
    } else if let Some(overlay) = agent_claim_terminal_overlay {
        overlay.serialize_treasury(state, output)?;
    } else if let Some(overlay) = agent_claim_economic_overlay {
        overlay.serialize_treasury(state, output)?;
    } else if let Some(overlay) = starter_oc_claim_overlay {
        overlay.serialize_treasury(state, output)?;
    } else if let Some(overlay) = main_token_restricted_claim_overlay {
        overlay.serialize_treasury(state, output)?;
    } else if let Some(overlay) = main_token_governance_monetary_overlay {
        overlay.serialize_treasury(state, output)?;
    } else if let Some(overlay) = main_token_monetary_overlay {
        overlay.serialize_treasury(state, output)?;
    } else if let Some(overlay) = node_points_settlement_overlay {
        overlay.serialize_treasury(state, output)?;
    } else {
        output.serialize_field(
            "main_token_treasury_balances",
            &crate::world::economy_data_publication::DecimalU128MapView(
                &state.main_token_treasury_balances,
            ),
        )?;
    }
    if let Some(overlay) = main_token_monetary_overlay {
        overlay.serialize_claim_nonces(state, output)?;
        overlay.serialize_transfer_nonces(state, output)?;
    } else {
        TickClaimTokenFields::serialize_nonces(tick_claim_tokens, state, output)?;
    }
    if let Some(overlay) = main_token_governance_monetary_overlay {
        overlay.serialize_scheduled(state, output)?;
    } else {
        TickClaimTokenFields::serialize_policies(tick_claim_tokens, state, output)?;
    }
    if let Some(overlay) = node_points_settlement_overlay {
        overlay.serialize_bridge(state, output)?;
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
        overlay.serialize_distributions(state, output)?;
    } else {
        TickClaimTokenFields::serialize_distributions(tick_claim_tokens, state, output)?;
    }
    if let Some(overlay) = main_token_restricted_claim_overlay {
        overlay.serialize_topups(state, output)?;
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
        output,
        state,
        rewards,
        node_points_settlement_overlay,
        power_redemption_overlay,
    )?;
    governance::serialize_fields(output, state, restricted, governance_registry_overlay)?;
    Ok(())
}

#[derive(serde::Serialize)]
struct DecimalMainTokenConfigView<'a> {
    symbol: &'a str,
    decimals: u8,
    initial_supply: oasis7_agent_api::decimal_u128_wire::DecimalU128Wire,
    #[serde(with = "oasis7_agent_api::decimal_u128_wire::option")]
    max_supply: Option<u128>,
    inflation_policy: &'a oasis7_agent_api::world_action::MainTokenInflationPolicy,
    issuance_split: &'a oasis7_agent_api::world_action::MainTokenIssuanceSplitPolicy,
    burn_policy: &'a oasis7_agent_api::world_action::MainTokenBurnPolicy,
}

impl<'a> From<&'a oasis7_agent_api::world_action::MainTokenConfig>
    for DecimalMainTokenConfigView<'a>
{
    fn from(config: &'a oasis7_agent_api::world_action::MainTokenConfig) -> Self {
        Self {
            symbol: &config.symbol,
            decimals: config.decimals,
            initial_supply: oasis7_agent_api::decimal_u128_wire::DecimalU128Wire(u128::from(
                config.initial_supply,
            )),
            max_supply: config.max_supply.map(u128::from),
            inflation_policy: &config.inflation_policy,
            issuance_split: &config.issuance_split,
            burn_policy: &config.burn_policy,
        }
    }
}
