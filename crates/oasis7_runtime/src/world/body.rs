use super::super::{
    ActionId, BodyOverlay, CausedBy, DomainEvent, RejectReason, WorldError, WorldEventBody,
    WorldEventId, WorldTime,
};
use super::World;
use crate::agent_state::{BodyKernelView, BodySlotType, CargoEntityEntry};

mod body_validation;
pub(super) use body_validation::{
    BodyKernelValidationFailure, validate_body_kernel_view, validate_body_kernel_view_with_work,
};

/// Typed reducer delta for a validated body attribute update.
///
/// The delta is derived entirely from the current canonical view and the
/// candidate update.  Derivation does not touch canonical state; installation
/// is kept at the append seam so future transition-buffer work can stage the
/// same fields without changing the public operation contract.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct PreparedBodyAttributesUpdate {
    pub(super) agent_id: String,
    pub(super) body_view: BodyKernelView,
    pub(super) last_active: WorldTime,
}

impl PreparedBodyAttributesUpdate {
    pub(super) fn new(agent_id: String, body_view: BodyKernelView, last_active: WorldTime) -> Self {
        Self {
            agent_id,
            body_view,
            last_active,
        }
    }

    pub(super) fn install(self, world: &mut World) -> Result<(), WorldError> {
        let cell = world.state.agents.get_mut(&self.agent_id).ok_or_else(|| {
            WorldError::AgentNotFound {
                agent_id: self.agent_id.clone(),
            }
        })?;
        let fields = oasis7_world_state::state::core_policy_transition::prepare_body_scalar_fields(
            Some(&cell.state.body_view),
            oasis7_world_state::state::core_policy_transition::BodyScalarChange::Replace(
                &self.body_view,
            ),
            self.last_active,
        )
        .expect("agent cell exists before body scalar preparation");
        oasis7_world_state::state::core_policy_transition::apply_body_scalar_fields(
            &mut cell.state.body_view,
            &mut cell.last_active,
            fields,
        );
        Ok(())
    }

    pub(super) fn install_infallible(self, world: &mut World) {
        let cell = world
            .state
            .agents
            .get_mut(&self.agent_id)
            .expect("prepared body target was validated before publication");
        let fields = oasis7_world_state::state::core_policy_transition::prepare_body_scalar_fields(
            Some(&cell.state.body_view),
            oasis7_world_state::state::core_policy_transition::BodyScalarChange::Replace(
                &self.body_view,
            ),
            self.last_active,
        )
        .expect("agent cell exists before body scalar preparation");
        oasis7_world_state::state::core_policy_transition::apply_body_scalar_fields(
            &mut cell.state.body_view,
            &mut cell.last_active,
            fields,
        );
    }

    pub(super) fn body_overlay(&self) -> BodyOverlay {
        BodyOverlay::new(
            self.agent_id.clone(),
            self.body_view.clone(),
            self.last_active,
        )
    }

    pub(super) fn matches_event(&self, event: &DomainEvent) -> bool {
        matches!(
            event,
            DomainEvent::BodyAttributesUpdated {
                agent_id,
                view,
                ..
            } if agent_id == &self.agent_id && view == &self.body_view
        )
    }
}

const BODY_SLOT_CAPACITY_MAX: u16 = 128;

impl World {
    // ---------------------------------------------------------------------
    // Body module helpers
    // ---------------------------------------------------------------------

    pub fn record_body_attributes_update(
        &mut self,
        agent_id: impl Into<String>,
        view: BodyKernelView,
        reason: impl Into<String>,
        caused_by: Option<CausedBy>,
    ) -> Result<WorldEventId, WorldError> {
        let agent_id = agent_id.into();
        let current_view = self
            .state
            .agents
            .get(&agent_id)
            .ok_or_else(|| WorldError::AgentNotFound {
                agent_id: agent_id.clone(),
            })?
            .state
            .body_view
            .clone();
        if let Err(reason) = validate_body_kernel_view(&current_view, &view) {
            return self.record_body_attributes_reject(agent_id, reason, caused_by);
        }
        let reason = reason.into();
        let body = WorldEventBody::Domain(DomainEvent::BodyAttributesUpdated {
            agent_id: agent_id.clone(),
            view: view.clone(),
            reason,
        });
        let prepared = PreparedBodyAttributesUpdate::new(agent_id, view, self.state.time);

        // This test seam is deliberately after typed delta preparation and
        // before the append flow installs any canonical reducer state.
        if self.take_fail_next_append_after_reducer_for_test() {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: "injected append_event failure after reducer delta preparation".to_string(),
            });
        }

        self.append_event_with_prepared_body(body, caused_by, prepared)
    }

    pub fn record_body_attributes_reject(
        &mut self,
        agent_id: impl Into<String>,
        reason: impl Into<String>,
        caused_by: Option<CausedBy>,
    ) -> Result<WorldEventId, WorldError> {
        let agent_id = agent_id.into();
        let reason = reason.into();
        self.append_body_attributes_rejected(
            WorldEventBody::Domain(DomainEvent::BodyAttributesRejected {
                agent_id: agent_id.clone(),
                reason,
            }),
            caused_by,
            agent_id,
        )
    }

    pub fn add_agent_cargo_entity(
        &mut self,
        agent_id: impl Into<String>,
        entry: CargoEntityEntry,
    ) -> Result<(), WorldError> {
        if entry.entity_id.trim().is_empty() {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: "cargo entry requires non-empty entity_id".to_string(),
            });
        }
        if entry.quantity <= 0 {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: format!("cargo entry quantity must be > 0, got {}", entry.quantity),
            });
        }
        if entry.size_per_unit <= 0 {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: format!(
                    "cargo entry size_per_unit must be > 0, got {}",
                    entry.size_per_unit
                ),
            });
        }

        let agent_id = agent_id.into();
        let cell =
            self.state
                .agents
                .get_mut(&agent_id)
                .ok_or_else(|| WorldError::AgentNotFound {
                    agent_id: agent_id.clone(),
                })?;

        if let Some(existing) = cell
            .state
            .body_state
            .cargo_entries
            .iter_mut()
            .find(|existing| existing.entity_id == entry.entity_id)
        {
            if existing.entity_kind != entry.entity_kind
                || existing.size_per_unit != entry.size_per_unit
            {
                return Err(WorldError::ResourceBalanceInvalid {
                    reason: format!(
                        "cargo entry {} kind/size mismatch for merge",
                        entry.entity_id
                    ),
                });
            }
            existing.quantity = existing.quantity.saturating_add(entry.quantity);
        } else {
            cell.state.body_state.cargo_entries.push(entry);
        }
        Ok(())
    }
}

pub(super) fn evaluate_expand_body_interface(
    world: &World,
    action_id: ActionId,
    agent_id: &str,
    interface_module_item_id: &str,
) -> WorldEventBody {
    let Some(cell) = world.state.agents.get(agent_id) else {
        return WorldEventBody::Domain(DomainEvent::ActionRejected {
            action_id,
            reason: RejectReason::AgentNotFound {
                agent_id: agent_id.to_string(),
            },
        });
    };

    let item_id = interface_module_item_id.trim();
    if item_id.is_empty() {
        return WorldEventBody::Domain(DomainEvent::BodyInterfaceExpandRejected {
            agent_id: agent_id.to_string(),
            consumed_item_id: interface_module_item_id.to_string(),
            reason: "interface module item id is empty".to_string(),
        });
    }

    if cell.state.body_state.slot_capacity >= BODY_SLOT_CAPACITY_MAX {
        return WorldEventBody::Domain(DomainEvent::BodyInterfaceExpandRejected {
            agent_id: agent_id.to_string(),
            consumed_item_id: item_id.to_string(),
            reason: format!("body slot capacity reached max {}", BODY_SLOT_CAPACITY_MAX),
        });
    }

    if !cell.state.body_state.has_interface_module_item(item_id) {
        return WorldEventBody::Domain(DomainEvent::BodyInterfaceExpandRejected {
            agent_id: agent_id.to_string(),
            consumed_item_id: item_id.to_string(),
            reason: "interface module item unavailable or depleted".to_string(),
        });
    }

    WorldEventBody::Domain(DomainEvent::BodyInterfaceExpanded {
        agent_id: agent_id.to_string(),
        slot_capacity: cell.state.body_state.slot_capacity.saturating_add(1),
        expansion_level: cell.state.body_state.expansion_level.saturating_add(1),
        consumed_item_id: item_id.to_string(),
        new_slot_id: cell.state.body_state.next_slot_id(),
        slot_type: BodySlotType::Universal,
    })
}
