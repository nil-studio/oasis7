//! Canonical read-only provider context derived from one authoritative World.
use oasis7_agent_api::CapabilityInvocationContext;
use oasis7_agent_api::RuntimeBindingV1;
use oasis7_runtime::World;
use oasis7_wasm_abi::{CapabilityCatalogSnapshot, CapabilityPresenter, CapabilitySubject};

pub use oasis7_world_projection::owner_budget_quote::{
    BudgetAffordabilityV1, OWNER_BUDGET_QUOTE_SCHEMA_V1, OwnerBudgetQuoteViewV1,
    decode_owner_budget_quote_cbor, decode_owner_budget_quote_json, encode_owner_budget_quote_cbor,
    encode_owner_budget_quote_json,
};

#[derive(Clone, Debug)]
pub struct ProviderCapabilityContext {
    pub catalog: CapabilityCatalogSnapshot,
    pub invocation: CapabilityInvocationContext,
    pub session_id: String,
}

pub fn provider_capability_context(
    world: &World,
    runtime_binding: &RuntimeBindingV1,
    agent_id: &str,
    sequence: u64,
) -> Result<ProviderCapabilityContext, String> {
    let presenter = find_provider_presenter(world, runtime_binding, agent_id)?;
    let response_nonce = format!(
        "runtime-live:{}:{}:{}",
        agent_id,
        world.state().time,
        sequence
    );
    let (catalog, invocation) = world
        .capability_context_for_agent(agent_id, presenter, response_nonce)
        .map_err(|error| format!("Runtime capability context unavailable: {error:?}"))?;
    finalize_provider_capability_context(runtime_binding, agent_id, catalog, invocation)
}

pub fn provider_capability_context_for_instance(
    world: &World,
    runtime_binding: &RuntimeBindingV1,
    agent_id: &str,
    instance_id: &str,
    sequence: u64,
) -> Result<ProviderCapabilityContext, String> {
    let presenter = find_provider_presenter(world, runtime_binding, agent_id)?;
    let response_nonce = format!(
        "runtime-live:{}:{}:{}:{}",
        agent_id,
        instance_id,
        world.state().time,
        sequence
    );
    let (catalog, invocation) = world
        .capability_context_for_agent_on_instance(agent_id, instance_id, presenter, response_nonce)
        .map_err(|error| format!("Runtime instance capability context unavailable: {error:?}"))?;
    finalize_provider_capability_context(runtime_binding, agent_id, catalog, invocation)
}

/// Hydrate owner-bound 4-state `OwnerBudgetQuoteViewV1` entries for an existing
/// `CapabilityCatalogSnapshot` against `world` and `runtime_binding`.
///
/// If `catalog` has drifted away from `runtime_binding` (`world_id`, `branch_id`,
/// `finality_epoch`, or `base_tick`), every returned view deterministically
/// degrades to `BudgetAffordabilityV1::Unknown` rather than guessing `Affordable`.
pub fn provider_owner_budget_quotes_for_catalog(
    world: &World,
    runtime_binding: &RuntimeBindingV1,
    catalog: &CapabilityCatalogSnapshot,
    explicit_resource_payer: Option<&str>,
    degraded_detail: Option<&str>,
) -> Result<Vec<OwnerBudgetQuoteViewV1>, String> {
    let mut quotes = world
        .derive_owner_budget_quotes_for_catalog(catalog, explicit_resource_payer, degraded_detail)
        .map_err(|error| format!("Runtime owner budget quote derivation failed: {error:?}"))?;
    let binding_matches = catalog.world_id == runtime_binding.world_id
        && catalog.branch_id == runtime_binding.branch_id
        && catalog.finality_epoch == runtime_binding.finality_epoch
        && catalog.logical_tick == runtime_binding.base_tick;
    for quote in &mut quotes {
        if !binding_matches {
            quote.affordability = BudgetAffordabilityV1::Unknown;
            quote.reason_code = "cognition_binding_mismatch".to_string();
            quote.next_action = "refresh_runtime_binding_and_catalog".to_string();
            quote.budget_shortfall_units = 0;
            quote.electricity_shortfall = 0;
            quote.data_shortfall = 0;
            quote.degraded_detail = None;
            if quote.valid_until_tick < quote.logical_tick {
                quote.valid_until_tick = 0;
            }
        }
        quote.validate()?;
    }
    Ok(quotes)
}

pub fn provider_owner_budget_quotes(
    world: &World,
    runtime_binding: &RuntimeBindingV1,
    agent_id: &str,
    sequence: u64,
    explicit_resource_payer: Option<&str>,
    degraded_detail: Option<&str>,
) -> Result<(ProviderCapabilityContext, Vec<OwnerBudgetQuoteViewV1>), String> {
    let context = provider_capability_context(world, runtime_binding, agent_id, sequence)?;
    let quotes = provider_owner_budget_quotes_for_catalog(
        world,
        runtime_binding,
        &context.catalog,
        explicit_resource_payer,
        degraded_detail,
    )?;
    Ok((context, quotes))
}

pub fn provider_owner_budget_quotes_for_instance(
    world: &World,
    runtime_binding: &RuntimeBindingV1,
    agent_id: &str,
    instance_id: &str,
    sequence: u64,
    explicit_resource_payer: Option<&str>,
    degraded_detail: Option<&str>,
) -> Result<(ProviderCapabilityContext, Vec<OwnerBudgetQuoteViewV1>), String> {
    let context = provider_capability_context_for_instance(
        world,
        runtime_binding,
        agent_id,
        instance_id,
        sequence,
    )?;
    let quotes = provider_owner_budget_quotes_for_catalog(
        world,
        runtime_binding,
        &context.catalog,
        explicit_resource_payer,
        degraded_detail,
    )?;
    Ok((context, quotes))
}

fn find_provider_presenter(
    world: &World,
    runtime_binding: &RuntimeBindingV1,
    agent_id: &str,
) -> Result<CapabilityPresenter, String> {
    // The persisted invocation identifies the governed presenter/session.  A
    // fresh catalog/context pair is then projected by Runtime for this turn;
    // Viewer never reconstructs grants, policy roots, or catalog entries.
    let invocation = world
        .capability_invocation_contexts()
        .values()
        .find(|context| {
            matches!(
                &context.subject,
                CapabilitySubject::Agent { agent_id: subject_id, .. } if subject_id == agent_id
            ) && context.presenter.presenter_kind == "provider"
                && context.audience.world_id == runtime_binding.world_id
                && context.audience.branch_id == runtime_binding.branch_id
                && context.audience.finality_epoch == runtime_binding.finality_epoch
        })
        .cloned()
        .ok_or_else(|| {
            format!(
                "Runtime capability invocation context is unavailable for provider agent {agent_id}"
            )
        })?;
    Ok(invocation.presenter)
}

fn finalize_provider_capability_context(
    runtime_binding: &RuntimeBindingV1,
    agent_id: &str,
    catalog: CapabilityCatalogSnapshot,
    invocation: CapabilityInvocationContext,
) -> Result<ProviderCapabilityContext, String> {
    if catalog.world_id != runtime_binding.world_id
        || catalog.branch_id != runtime_binding.branch_id
        || catalog.finality_epoch != runtime_binding.finality_epoch
        || catalog.logical_tick != runtime_binding.base_tick
    {
        return Err(
            "Runtime capability context is not bound to the current cognition binding".to_string(),
        );
    }
    let session_id = invocation
        .presenter
        .session_id
        .as_deref()
        .filter(|session_id| !session_id.trim().is_empty())
        .ok_or_else(|| {
            format!(
                "Runtime provider presenter session identity is unavailable for agent {agent_id}"
            )
        })?
        .to_string();
    Ok(ProviderCapabilityContext {
        catalog,
        invocation,
        session_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_agent_api::Digest32;
    use oasis7_agent_api::world_action::{GeoPos, ResourceKind};
    use oasis7_world_projection::owner_budget_quote::{
        StateOwnerBudgetQuoteRequestV1, project_owner_budget_quote_from_state,
    };
    use oasis7_world_state::WorldState;
    use oasis7_world_state::agent_cell::AgentCell;
    use oasis7_world_state::agent_state::AgentState;

    #[test]
    fn world_service_budget_quote_matches_projection_wire_and_flags_binding_drift_unknown() {
        let mut state = WorldState {
            time: 5,
            ..Default::default()
        };
        let mut payer = AgentCell::new(AgentState::new("agent-7", GeoPos::new(0, 0, 0)), 0);
        payer
            .state
            .resources
            .set(ResourceKind::Electricity, 100)
            .unwrap();
        payer.state.resources.set(ResourceKind::Data, 100).unwrap();
        state.agents.insert("agent-7".to_string(), payer);

        let subject = CapabilitySubject::Agent {
            agent_id: "agent-7".to_string(),
            owner_binding: "owner-7".to_string(),
            generation: 1,
        };
        let projected = project_owner_budget_quote_from_state(
            &state,
            StateOwnerBudgetQuoteRequestV1 {
                world_id: "world-alpha".to_string(),
                branch_id: "main".to_string(),
                finality_epoch: 1,
                catalog_snapshot_id: "a".repeat(64),
                state_root: "b".repeat(64),
                subject: subject.clone(),
                owner_binding: "owner-7".to_string(),
                budget_payer: subject.clone(),
                explicit_resource_payer: Some("agent-7".to_string()),
                wasm_hash: None,
                grant_id: "grant-1".to_string(),
                module_id: "inst.escrow_exchange".to_string(),
                module_version: "1.0.0".to_string(),
                instance_id: None,
                namespace: "escrow".to_string(),
                command: "open_offer".to_string(),
                quoted_budget_units: 8,
                remaining_budget_units: Some(32),
                quoted_electricity: 10,
                quoted_data: 6,
                valid_until_tick: 25,
                anchor_unknown_reason: None,
                degraded_detail: None,
            },
        );
        assert_eq!(projected.affordability, BudgetAffordabilityV1::Affordable);
        let wire_json = encode_owner_budget_quote_json(&projected).expect("encode json");
        assert_eq!(
            decode_owner_budget_quote_json(&wire_json).unwrap(),
            projected
        );

        let binding = RuntimeBindingV1 {
            world_id: "world-alpha".to_string(),
            branch_id: "main".to_string(),
            finality_epoch: 1,
            finality_block_hash: None,
            finality_status: "finalized".to_string(),
            base_tick: 99,
            base_world_hash: Digest32::from(format!("blake3:{}", "1".repeat(64))),
            reorg_epoch: 0,
            runtime_manifest_hash: Digest32::from(format!("blake3:{}", "2".repeat(64))),
        };
        let catalog = CapabilityCatalogSnapshot {
            snapshot_id: "c".repeat(64),
            world_id: "world-alpha".to_string(),
            world_head: 0,
            branch_id: "main".to_string(),
            finality_epoch: 1,
            logical_tick: 0,
            module_registry_hash: "d".repeat(64),
            policy_hash: "e".repeat(64),
            revocation_epoch: 0,
            subject,
            presenter: CapabilityPresenter {
                presenter_kind: "provider".to_string(),
                presenter_id: "provider-1".to_string(),
                session_id: Some("session-1".to_string()),
                attestation_ref: None,
            },
            audience: oasis7_wasm_abi::CapabilityAudience {
                world_id: "world-alpha".to_string(),
                branch_id: "main".to_string(),
                finality_epoch: 1,
                target_kind: "module_instance".to_string(),
                target_id: Some("inst-a".to_string()),
            },
            entries: vec![oasis7_wasm_abi::CapabilityCatalogEntry {
                module_id: "inst.escrow_exchange".to_string(),
                module_version: "1.0.0".to_string(),
                namespace: "escrow".to_string(),
                command: "open_offer".to_string(),
                schema_version: 1,
                schema_hash: "f".repeat(64),
                max_payload_bytes: 256,
                eligible_grant_ids: vec!["grant-missing".to_string()],
            }],
            valid_until_tick: 25,
        };
        let quotes = provider_owner_budget_quotes_for_catalog(
            &World::new(),
            &binding,
            &catalog,
            Some("agent-7"),
            None,
        )
        .expect("drifted binding degrades to unknown");
        assert_eq!(quotes.len(), 1);
        assert_eq!(quotes[0].affordability, BudgetAffordabilityV1::Unknown);
        assert_eq!(quotes[0].reason_code, "cognition_binding_mismatch");
    }
}
