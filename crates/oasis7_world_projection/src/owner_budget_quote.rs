//! Pure `WorldState`-to-`OwnerBudgetQuoteViewV1` projection and wire codecs (`SC32-budgetread`).

use oasis7_agent_api::world_action::ResourceKind;
use oasis7_world_state::WorldState;

pub use oasis7_agent_api::owner_budget_quote::{
    BudgetAffordabilityV1, CapabilitySubject, OWNER_BUDGET_QUOTE_SCHEMA_V1,
    OwnerBudgetQuoteDerivationInputV1, OwnerBudgetQuoteViewV1, derive_owner_budget_quote_v1,
};

/// Pure state-level request for projecting one `OwnerBudgetQuoteViewV1` without a live `World`.
#[derive(Clone, Debug)]
pub struct StateOwnerBudgetQuoteRequestV1 {
    pub world_id: String,
    pub branch_id: String,
    pub finality_epoch: u64,
    pub catalog_snapshot_id: String,
    pub state_root: String,
    pub subject: CapabilitySubject,
    pub owner_binding: String,
    pub budget_payer: CapabilitySubject,
    pub explicit_resource_payer: Option<String>,
    pub wasm_hash: Option<String>,
    pub grant_id: String,
    pub module_id: String,
    pub module_version: String,
    pub instance_id: Option<String>,
    pub namespace: String,
    pub command: String,
    pub quoted_budget_units: i64,
    pub remaining_budget_units: Option<i64>,
    pub quoted_electricity: i64,
    pub quoted_data: i64,
    pub valid_until_tick: u64,
    pub anchor_unknown_reason: Option<(String, String)>,
    pub degraded_detail: Option<String>,
}

/// Project one `OwnerBudgetQuoteViewV1` deterministically from a pure `WorldState` view.
pub fn project_owner_budget_quote_from_state(
    state: &WorldState,
    request: StateOwnerBudgetQuoteRequestV1,
) -> OwnerBudgetQuoteViewV1 {
    let mut unknown_reason = request.anchor_unknown_reason;

    if unknown_reason.is_none()
        && let Some(ref target_instance_id) = request.instance_id
    {
        match state.module_instances.get(target_instance_id) {
            Some(instance)
                if instance.active
                    && instance.instance_id == *target_instance_id
                    && instance.module_id == request.module_id
                    && instance.module_version == request.module_version
                    && request
                        .wasm_hash
                        .as_deref()
                        .is_none_or(|expected| instance.wasm_hash == expected) => {}
            _ => {
                unknown_reason = Some((
                    "target_instance_unproven".to_string(),
                    "refresh_catalog_and_instance_activation_view".to_string(),
                ));
            }
        }
    }

    let (resource_payer, remaining_electricity, remaining_data) =
        if let Some(explicit_payer) = request.explicit_resource_payer {
            // Never silently transfer an explicit resource_payer obligation onto an
            // unrelated artifact_owner (`DES-WR-SC32-V1` §5.2 item 1).
            if let Some(cell) = state.agents.get(&explicit_payer) {
                (
                    Some(explicit_payer),
                    Some(cell.state.resources.get(ResourceKind::Electricity)),
                    Some(cell.state.resources.get(ResourceKind::Data)),
                )
            } else {
                if unknown_reason.is_none() {
                    unknown_reason = Some((
                        "explicit_resource_payer_unproven".to_string(),
                        "verify_resource_payer_agent_identity".to_string(),
                    ));
                }
                (Some(explicit_payer), None, None)
            }
        } else if let Some(owner_id) = request
            .wasm_hash
            .as_deref()
            .and_then(|hash| state.module_artifact_owners.get(hash))
        {
            if let Some(cell) = state.agents.get(owner_id) {
                (
                    Some(owner_id.clone()),
                    Some(cell.state.resources.get(ResourceKind::Electricity)),
                    Some(cell.state.resources.get(ResourceKind::Data)),
                )
            } else {
                if unknown_reason.is_none() {
                    unknown_reason = Some((
                        "artifact_owner_payer_unproven".to_string(),
                        "verify_module_artifact_owner_agent".to_string(),
                    ));
                }
                (Some(owner_id.clone()), None, None)
            }
        } else {
            (None, None, None)
        };

    derive_owner_budget_quote_v1(OwnerBudgetQuoteDerivationInputV1 {
        world_id: request.world_id,
        branch_id: request.branch_id,
        finality_epoch: request.finality_epoch,
        logical_tick: state.time,
        catalog_snapshot_id: request.catalog_snapshot_id,
        state_root: request.state_root,
        subject: request.subject,
        owner_binding: request.owner_binding,
        budget_payer: request.budget_payer,
        resource_payer,
        grant_id: request.grant_id,
        module_id: request.module_id,
        module_version: request.module_version,
        instance_id: request.instance_id,
        namespace: request.namespace,
        command: request.command,
        quoted_budget_units: request.quoted_budget_units,
        remaining_budget_units: request.remaining_budget_units,
        quoted_electricity: request.quoted_electricity,
        remaining_electricity,
        quoted_data: request.quoted_data,
        remaining_data,
        valid_until_tick: request.valid_until_tick,
        unknown_reason,
        degraded_detail: request.degraded_detail,
    })
}

pub fn encode_owner_budget_quote_json(quote: &OwnerBudgetQuoteViewV1) -> Result<Vec<u8>, String> {
    quote.validate()?;
    serde_json::to_vec(quote).map_err(|err| format!("encode owner budget quote json: {err}"))
}

pub fn decode_owner_budget_quote_json(bytes: &[u8]) -> Result<OwnerBudgetQuoteViewV1, String> {
    let quote: OwnerBudgetQuoteViewV1 = serde_json::from_slice(bytes)
        .map_err(|err| format!("decode owner budget quote json: {err}"))?;
    quote.validate()?;
    Ok(quote)
}

pub fn encode_owner_budget_quote_cbor(quote: &OwnerBudgetQuoteViewV1) -> Result<Vec<u8>, String> {
    quote.validate()?;
    serde_cbor::to_vec(quote).map_err(|err| format!("encode owner budget quote cbor: {err}"))
}

pub fn decode_owner_budget_quote_cbor(bytes: &[u8]) -> Result<OwnerBudgetQuoteViewV1, String> {
    let quote: OwnerBudgetQuoteViewV1 = serde_cbor::from_slice(bytes)
        .map_err(|err| format!("decode owner budget quote cbor: {err}"))?;
    quote.validate()?;
    Ok(quote)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_agent_api::world_action::GeoPos;
    use oasis7_world_state::agent_cell::AgentCell;
    use oasis7_world_state::agent_state::AgentState;
    use oasis7_world_state::state::ModuleInstanceState;

    fn seed_state() -> WorldState {
        let make_agent = |id: &str, elec: i64, data: i64| {
            let mut cell = AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), 0);
            cell.state
                .resources
                .set(ResourceKind::Electricity, elec)
                .unwrap();
            cell.state.resources.set(ResourceKind::Data, data).unwrap();
            cell
        };
        let mut state = WorldState {
            time: 12,
            ..Default::default()
        };
        state
            .agents
            .insert("payer-1".to_string(), make_agent("payer-1", 30, 20));
        state.agents.insert(
            "unrelated-artifact-owner".to_string(),
            make_agent("unrelated-artifact-owner", 9_999, 9_999),
        );
        state
            .module_artifact_owners
            .insert("c".repeat(64), "unrelated-artifact-owner".to_string());
        state.module_instances.insert(
            "inst-a".to_string(),
            ModuleInstanceState {
                instance_id: "inst-a".to_string(),
                module_id: "inst.escrow_exchange".to_string(),
                module_version: "1.0.0".to_string(),
                wasm_hash: "c".repeat(64),
                owner_agent_id: "payer-1".to_string(),
                install_target: Default::default(),
                active: true,
                installed_at: 1,
            },
        );
        state
    }

    fn base_request() -> StateOwnerBudgetQuoteRequestV1 {
        let subject = CapabilitySubject::Agent {
            agent_id: "payer-1".to_string(),
            owner_binding: "owner-1".to_string(),
            generation: 1,
        };
        StateOwnerBudgetQuoteRequestV1 {
            world_id: "world-1".to_string(),
            branch_id: "main".to_string(),
            finality_epoch: 3,
            catalog_snapshot_id: "a".repeat(64),
            state_root: "b".repeat(64),
            subject: subject.clone(),
            owner_binding: "owner-1".to_string(),
            budget_payer: subject,
            explicit_resource_payer: Some("payer-1".to_string()),
            wasm_hash: Some("c".repeat(64)),
            grant_id: "grant-escrow-1".to_string(),
            module_id: "inst.escrow_exchange".to_string(),
            module_version: "1.0.0".to_string(),
            instance_id: Some("inst-a".to_string()),
            namespace: "escrow".to_string(),
            command: "lock_principal".to_string(),
            quoted_budget_units: 10,
            remaining_budget_units: Some(40),
            quoted_electricity: 12,
            quoted_data: 8,
            valid_until_tick: 30,
            anchor_unknown_reason: None,
            degraded_detail: None,
        }
    }

    #[test]
    fn state_projection_separates_three_ledgers_and_prevents_silent_payer_shift() {
        let mut state = seed_state();

        let set_elec = |s: &mut WorldState, v: i64| {
            s.agents
                .get_mut("payer-1")
                .unwrap()
                .state
                .resources
                .set(ResourceKind::Electricity, v)
                .unwrap();
        };
        let affordable = project_owner_budget_quote_from_state(&state, base_request());
        assert_eq!(affordable.affordability, BudgetAffordabilityV1::Affordable);
        assert_eq!(affordable.resource_payer.as_deref(), Some("payer-1"));
        assert_eq!(
            (
                affordable.remaining_budget_units,
                affordable.remaining_electricity,
                affordable.remaining_data
            ),
            (Some(40), Some(30), Some(20))
        );

        let json_bytes = encode_owner_budget_quote_json(&affordable).unwrap();
        assert_eq!(
            decode_owner_budget_quote_json(&json_bytes).unwrap(),
            affordable
        );
        let cbor_bytes = encode_owner_budget_quote_cbor(&affordable).unwrap();
        assert_eq!(
            decode_owner_budget_quote_cbor(&cbor_bytes).unwrap(),
            affordable
        );

        set_elec(&mut state, 5);
        let short = project_owner_budget_quote_from_state(&state, base_request());
        assert_eq!(short.affordability, BudgetAffordabilityV1::Insufficient);
        assert_eq!(short.reason_code, "resource_electricity_insufficient");
        assert_eq!(
            (short.electricity_shortfall, short.budget_shortfall_units),
            (7, 0)
        );

        let mut missing_payer_req = base_request();
        missing_payer_req.explicit_resource_payer = Some("missing-payer".to_string());
        let unknown = project_owner_budget_quote_from_state(&state, missing_payer_req);
        assert_eq!(unknown.affordability, BudgetAffordabilityV1::Unknown);
        assert_eq!(unknown.reason_code, "explicit_resource_payer_unproven");

        set_elec(&mut state, 30);
        let mut degraded_req = base_request();
        degraded_req.degraded_detail = Some("local_recommendation_feed_lagging".to_string());
        let degraded = project_owner_budget_quote_from_state(&state, degraded_req);
        assert_eq!(degraded.affordability, BudgetAffordabilityV1::Degraded);
        assert_eq!(
            degraded.degraded_detail.as_deref(),
            Some("local_recommendation_feed_lagging")
        );

        state.agents.remove("unrelated-artifact-owner");
        let mut fallback_owner_req = base_request();
        fallback_owner_req.explicit_resource_payer = None;
        let unproven_owner = project_owner_budget_quote_from_state(&state, fallback_owner_req);
        assert_eq!(unproven_owner.affordability, BudgetAffordabilityV1::Unknown);
        assert_eq!(unproven_owner.reason_code, "artifact_owner_payer_unproven");
    }
}
