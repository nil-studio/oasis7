//! Anti-oracle subsurface discovery projection helper for `PlayerFlywheelReadProjectionV1`.
//!
//! Ensures unrevealed slots emit only `SubsurfacePublicMaskV1` (zero hidden oracle
//! leakage) and revealed `SubsurfacePocketRevealedV1` receipts feed into
//! `OutcomeDispatchV1` (`PrimaryCausalPivotKindV1::SubsurfacePocketRevealed`).

use oasis7_world_state::subsurface_discovery::SubsurfaceDiscoveryRuleVersionV1;
use oasis7_world_state::{MaterialStack, WorldState};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Default)]
pub(super) struct SubsurfaceHostProjection {
    pub site_masks: BTreeMap<String, Value>,
    pub pocket_reveals: Vec<Value>,
    pub any_revealed: bool,
    pub any_output_buffer_held: bool,
    pub bonus_stacks: Vec<MaterialStack>,
    pub receipt_refs: Vec<String>,
}

pub(super) fn project_subsurface_host_facts(
    runtime_state: &WorldState,
    controlled_agent_id: Option<&str>,
    include_reveals: bool,
) -> SubsurfaceHostProjection {
    let mut out = SubsurfaceHostProjection::default();
    let Ok(registry) = runtime_state.subsurface_discovery_registry() else {
        return out;
    };
    if registry.rule_version == SubsurfaceDiscoveryRuleVersionV1::LegacyDisabled {
        return out;
    }
    for (site_id, slot) in &registry.slots {
        if let Ok(mask_val) = serde_json::to_value(slot.to_public_mask()) {
            out.site_masks.insert(site_id.clone(), mask_val);
        }
    }
    if !include_reveals {
        return out;
    }
    for (site_id, receipt) in &registry.reveal_receipts {
        let attributed = match &receipt.output_ledger {
            oasis7_world_state::MaterialLedgerId::World => true,
            other => controlled_agent_id
                .is_some_and(|aid| *other == oasis7_world_state::MaterialLedgerId::agent(aid)),
        };
        if !attributed {
            continue;
        }
        if let Ok(val) = serde_json::to_value(receipt) {
            out.pocket_reveals.push(val);
        }
        out.any_revealed = true;
        if !receipt.held_in_output_buffer.is_empty() {
            out.any_output_buffer_held = true;
        }
        for stack in receipt
            .delivered_to_container
            .iter()
            .chain(receipt.held_in_output_buffer.iter())
        {
            if stack.amount > 0 {
                out.bonus_stacks.push(stack.clone());
            }
        }
        out.receipt_refs
            .push(format!("subsurface_reveal:{site_id}"));
    }
    out
}
