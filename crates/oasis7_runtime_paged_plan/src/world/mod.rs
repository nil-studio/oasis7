pub use crate::*;
pub use oasis7_runtime_kernel::world::{
    action_to_event_policy_contract_rejection, body_validation, capability_authorization_selectors,
    claim_due_decision, cognition_economy, cognition_persistence_reports, factory_depreciation,
    gameplay_crisis_admission, gameplay_policy_admission, incremental_module_fee,
    module_runtime_labels, movement_plan, paged_tick_rule_plan_bench_guests,
    product_stack_admission, starter_claim_admission, threat_heatmap, war_settlement,
};
pub use oasis7_world_state::world::{
    agent_claim_economic_publication, agent_claim_light_lifecycle_publication,
    agent_claim_terminal_publication, alliance_war_publication, economic_contract_publication,
    economy_data_publication, governance_meta_publication,
    main_token_governance_monetary_publication, main_token_monetary_publication,
    main_token_restricted_claim_publication, node_points_settlement_publication,
    power_redemption_publication, starter_oc_claim_publication,
};

pub mod incremental_body {
    pub use oasis7_world_incremental::incremental_agent_mutation::DiscardValueNodesV1 as Discard;
    pub use oasis7_world_incremental::incremental_agent_mutation::{
        BodyMutationContext, BodyMutationError, write_body_value, write_field_bytes,
    };
}

pub mod incremental_module_instance_genesis {
    use super::incremental_body::{BodyMutationContext, BodyMutationError};
    use oasis7_formal_protocol::incremental_value::{
        ValueNodeWriter, ValueStreamWriter, ValueTreeError,
    };
    use oasis7_world_incremental::incremental_module_instance_fields::{
        ModuleInstanceFieldV1, ModuleInstanceScalarRefV1,
    };

    pub fn write_module_instance_scalar<W: ValueNodeWriter, C: FnMut() -> bool>(
        field: ModuleInstanceFieldV1,
        value: ModuleInstanceScalarRefV1<'_>,
        context: &mut BodyMutationContext<'_, W, C>,
        max_bytes: u64,
    ) -> Result<[u8; 32], BodyMutationError> {
        let length = value
            .encoded_len(field)
            .map_err(BodyMutationError::Invalid)?;
        if length > max_bytes {
            return Err(ValueTreeError::ResourceLimited("module instance scalar bytes").into());
        }
        let mut writer = ValueStreamWriter::new(
            context.sink,
            context.memory,
            context.io,
            length,
            &mut context.cancelled,
        )?;
        if value.write_to(field, &mut writer).is_err() {
            return Err(writer
                .finish()
                .err()
                .unwrap_or(ValueTreeError::Invalid("module instance scalar write"))
                .into());
        }
        Ok(writer.finish()?.digest()?)
    }
}

pub mod incremental_module_state {
    /// Finite content limits shared by module-state genesis and recovery.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct ModuleStateContentBudgetV1 {
        pub states_remaining: u64,
        pub logical_bytes_remaining: u64,
        pub max_state_bytes: u64,
    }
}

pub mod capability_authorization_module_event_domain;
pub mod incremental_action_original;
pub mod incremental_action_physical;
pub mod incremental_body_event;
pub mod incremental_module_instance_change;
pub mod incremental_module_instance_family;
pub mod incremental_module_instance_genesis_state;
pub mod incremental_module_instance_receiver;
pub mod incremental_module_instance_recovery;
pub mod incremental_module_invocation;
pub mod incremental_module_read;
pub mod incremental_module_state_family;
pub mod incremental_module_state_recovery;
pub mod incremental_scheduler_index;
pub mod incremental_scheduler_recovery;
pub mod paged_safe_alternative_position;
pub mod paged_tick_rule_plan_bench_host;
pub mod rule_plan_activation_history;
