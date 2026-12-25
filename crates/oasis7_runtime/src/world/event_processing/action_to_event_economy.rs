#[path = "product_validation_result.rs"]
pub(in crate::world) mod product_validation_result;

use super::super::super::MaterialMarketQuote;
use super::*;
use std::collections::{BTreeMap, BTreeSet};

const BOTTLENECK_TAG_KINDS: &[&str] = &["iron_ingot", "copper_wire", "control_chip", "motor_mk1"];
impl World {
    #[cfg(test)]
    #[cfg_attr(not(feature = "test_tier_full"), allow(dead_code))]
    pub(super) fn action_to_event_economy(
        &self,
        action_id: ActionId,
        action: &Action,
        recipe_resources: Option<RecipeResourceRead<'_>>,
    ) -> Result<WorldEventBody, WorldError> {
        self.action_to_event_economy_with_origin(action_id, action, recipe_resources, false)
    }

    pub(super) fn action_to_event_economy_with_origin(
        &self,
        action_id: ActionId,
        action: &Action,
        recipe_resources: Option<RecipeResourceRead<'_>>,
        from_module_resolution: bool,
    ) -> Result<WorldEventBody, WorldError> {
        if let Some(event) = self.profile_governance_event(action_id, action) {
            return Ok(WorldEventBody::Domain(event));
        }
        match action {
            Action::EmitResourceTransfer {
                from_agent_id,
                to_agent_id,
                kind,
                amount,
            } => {
                if *amount <= 0 {
                    return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::InvalidAmount { amount: *amount },
                    }));
                }
                let Some(from_cell) = self.state.agents.get(from_agent_id) else {
                    return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::AgentNotFound {
                            agent_id: from_agent_id.clone(),
                        },
                    }));
                };
                let Some(to_cell) = self.state.agents.get(to_agent_id) else {
                    return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::AgentNotFound {
                            agent_id: to_agent_id.clone(),
                        },
                    }));
                };
                if self.state.has_unbuilt_pioneer_lease(from_agent_id) {
                    return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::RuleDenied {
                            notes: vec![
                                "pioneer_lease_escrow_requires_starter_factory_built".into(),
                            ],
                        },
                    }));
                }
                let distance_cm = space_distance_cm(from_cell.state.pos, to_cell.state.pos);
                if distance_cm > 0 {
                    return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::AgentsNotCoLocated {
                            agent_id: from_agent_id.clone(),
                            other_agent_id: to_agent_id.clone(),
                        },
                    }));
                }
                if *kind == ResourceKind::Data
                    && from_agent_id != to_agent_id
                    && !self
                        .state
                        .has_data_access_permission(from_agent_id, to_agent_id)
                {
                    return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::RuleDenied {
                            notes: vec![format!(
                                "data transfer denied: missing access grant owner={} grantee={}",
                                from_agent_id, to_agent_id
                            )],
                        },
                    }));
                }
                let available = from_cell.state.resources.get(*kind);
                if available < *amount {
                    return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::InsufficientResource {
                            agent_id: from_agent_id.clone(),
                            kind: *kind,
                            requested: *amount,
                            available,
                        },
                    }));
                }
                Ok(WorldEventBody::Domain(DomainEvent::ResourceTransferred {
                    from_agent_id: from_agent_id.clone(),
                    to_agent_id: to_agent_id.clone(),
                    kind: *kind,
                    amount: *amount,
                }))
            }
            Action::CollectData {
                collector_agent_id,
                electricity_cost,
                data_amount,
            } => Ok(collect_data_command::collect_data_to_event(
                self,
                action_id,
                collect_data_command::CollectDataRequest {
                    collector_agent_id,
                    electricity_cost: *electricity_cost,
                    data_amount: *data_amount,
                },
            )),
            Action::CollectDataAuthenticated {
                collector_agent_id,
                electricity_cost,
                data_amount,
                player_id,
                public_key,
                nonce,
                signature,
            } => Ok(collect_data_command::authenticated_collect_data_to_event(
                self,
                action_id,
                collect_data_command::CollectDataAuthRequest {
                    business: collect_data_command::CollectDataRequest {
                        collector_agent_id,
                        electricity_cost: *electricity_cost,
                        data_amount: *data_amount,
                    },
                    player_id,
                    public_key,
                    nonce: *nonce,
                    signature,
                },
            )),
            Action::GrantDataAccess {
                owner_agent_id,
                grantee_agent_id,
            } => Ok(self.data_permission_to_event(
                action_id,
                owner_agent_id,
                grantee_agent_id,
                crate::world::data_permission_admission::DataPermissionOp::Grant,
            )),
            Action::RevokeDataAccess {
                owner_agent_id,
                grantee_agent_id,
            } => Ok(self.data_permission_to_event(
                action_id,
                owner_agent_id,
                grantee_agent_id,
                crate::world::data_permission_admission::DataPermissionOp::Revoke,
            )),
            Action::BuildFactory {
                builder_agent_id,
                site_id,
                spec,
            } => self.build_factory_to_event(action_id, builder_agent_id, site_id, spec, true),
            Action::BuildFactoryWithModule { .. } => {
                Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                    action_id,
                    reason: RejectReason::RuleDenied {
                        notes: vec![
                            "build_factory_with_module requires module runtime".to_string(),
                        ],
                    },
                }))
            }
            Action::MaintainFactory { .. }
            | Action::RecycleFactory { .. }
            | Action::PauseFactoryProduction { .. } => {
                let request = crate::world::factory_service_admission::Request::from_action(
                    action_id, action,
                )
                .expect("factory service action");
                Ok(WorldEventBody::Domain(
                    crate::world::factory_service_admission::service_hot(self, request)?,
                ))
            }
            Action::ScheduleRecipe { .. } => super::super::recipe_schedule_admission::schedule_hot(
                self,
                action_id,
                action,
                recipe_resources,
                from_module_resolution,
            ),
            Action::ScheduleRecipeWithModule { .. } => {
                Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                    action_id,
                    reason: RejectReason::RuleDenied {
                        notes: vec![
                            "schedule_recipe_with_module requires module runtime".to_string(),
                        ],
                    },
                }))
            }
            Action::ValidateProduct {
                requester_agent_id,
                module_id,
                stack,
                decision,
            } => Ok(self.product_validation_result_to_event(
                action_id,
                requester_agent_id,
                module_id,
                stack,
                decision,
            )),
            Action::ValidateProductWithModule { .. } => {
                Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                    action_id,
                    reason: RejectReason::RuleDenied {
                        notes: vec![
                            "validate_product_with_module requires module runtime".to_string(),
                        ],
                    },
                }))
            }
            _ => unreachable!("action_to_event_economy received unsupported action variant"),
        }
    }

    fn data_permission_to_event(
        &self,
        action_id: ActionId,
        owner_agent_id: &str,
        grantee_agent_id: &str,
        op: crate::world::data_permission_admission::DataPermissionOp,
    ) -> WorldEventBody {
        struct HotDataPermissionRead<'a>(&'a World);

        impl crate::world::data_permission_admission::DataPermissionRead for HotDataPermissionRead<'_> {
            type Error = std::convert::Infallible;

            fn actor_exists(&mut self, actor: &str) -> Result<bool, Self::Error> {
                Ok(self.0.state.agents.contains_key(actor))
            }

            fn charge_distinct_check(&mut self, _bytes: usize) -> Result<(), Self::Error> {
                Ok(())
            }
        }

        let mut read = HotDataPermissionRead(self);
        let Ok(outcome) = crate::world::data_permission_admission::decide(
            &mut read,
            crate::world::data_permission_admission::DataPermissionRequest {
                owner_agent_id,
                grantee_agent_id,
                op,
            },
        );
        let event = match outcome {
            Ok(admitted) => match admitted.op {
                crate::world::data_permission_admission::DataPermissionOp::Grant => {
                    DomainEvent::DataAccessGranted {
                        owner_agent_id: admitted.owner_agent_id.to_string(),
                        grantee_agent_id: admitted.grantee_agent_id.to_string(),
                    }
                }
                crate::world::data_permission_admission::DataPermissionOp::Revoke => {
                    DomainEvent::DataAccessRevoked {
                        owner_agent_id: admitted.owner_agent_id.to_string(),
                        grantee_agent_id: admitted.grantee_agent_id.to_string(),
                    }
                }
            },
            Err(crate::world::data_permission_admission::DataPermissionDenied::AgentNotFound(
                agent_id,
            )) => DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::AgentNotFound {
                    agent_id: agent_id.to_string(),
                },
            },
            Err(
                crate::world::data_permission_admission::DataPermissionDenied::DistinctActorsRequired(
                    note,
                ),
            ) => DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![note.to_string()],
                },
            },
        };
        WorldEventBody::Domain(event)
    }
}

#[path = "action_to_event_economy_factory.rs"]
mod action_to_event_economy_factory;
#[path = "action_to_event_economy_profiles.rs"]
mod action_to_event_economy_profiles;
#[path = "action_to_event_economy_support.rs"]
pub(crate) mod action_to_event_economy_support;

pub(crate) use action_to_event_economy_support::build_material_market_quotes;

pub(crate) fn ensure_profile_field_whitelist<T: serde::Serialize>(
    profile: &T,
    allowed_fields: &[&str],
    profile_label: &str,
) -> Result<(), String> {
    action_to_event_economy_support::ensure_profile_field_whitelist(
        profile,
        allowed_fields,
        profile_label,
    )
}

pub(crate) use action_to_event_economy_support::recipe_stage_gate_allowed;
