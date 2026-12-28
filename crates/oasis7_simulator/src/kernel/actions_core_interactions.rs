use super::*;

impl WorldKernel {
    pub(super) fn apply_speak_to_nearby(
        &mut self,
        agent_id: String,
        message: String,
        target_agent_id: Option<String>,
    ) -> WorldEventKind {
        let message = message.trim().to_string();
        if message.is_empty() {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::RuleDenied {
                    notes: vec!["speak_to_nearby requires non-empty message".to_string()],
                },
            };
        }
        let location_id = {
            let Some(agent) = self.model.agents.get(&agent_id) else {
                return WorldEventKind::ActionRejected {
                    reason: RejectReason::AgentNotFound { agent_id },
                };
            };
            if agent.power.is_shutdown() {
                return WorldEventKind::ActionRejected {
                    reason: RejectReason::AgentShutdown {
                        agent_id: agent.id.clone(),
                    },
                };
            }
            agent.location_id.clone()
        };
        if let Some(target_agent_id) = target_agent_id.as_ref() {
            let Some(target_agent) = self.model.agents.get(target_agent_id) else {
                return WorldEventKind::ActionRejected {
                    reason: RejectReason::AgentNotFound {
                        agent_id: target_agent_id.clone(),
                    },
                };
            };
            if target_agent.location_id != location_id {
                return WorldEventKind::ActionRejected {
                    reason: RejectReason::RuleDenied {
                        notes: vec![format!(
                            "target agent {} is not co-located with speaker {}",
                            target_agent_id, agent_id
                        )],
                    },
                };
            }
        }
        WorldEventKind::AgentSpoke {
            agent_id,
            location_id,
            message,
            target_agent_id,
        }
    }

    fn validate_active_agent_and_target(
        &self,
        action_label: &str,
        agent_id: &str,
        target_kind: &str,
        target_id: &str,
    ) -> Result<(), RejectReason> {
        let Some(agent) = self.model.agents.get(agent_id) else {
            return Err(RejectReason::AgentNotFound {
                agent_id: agent_id.to_string(),
            });
        };
        if agent.power.is_shutdown() {
            return Err(RejectReason::AgentShutdown {
                agent_id: agent.id.clone(),
            });
        }
        let target_exists = match target_kind {
            "agent" => self.model.agents.contains_key(target_id),
            "location" => self.model.locations.contains_key(target_id),
            "factory" => self.model.factories.contains_key(target_id),
            "power_plant" => self.model.power_plants.contains_key(target_id),
            "module_visual_entity" => self.model.module_visual_entities.contains_key(target_id),
            _ => {
                return Err(RejectReason::RuleDenied {
                    notes: vec![format!(
                        "{action_label} does not support target_kind={target_kind}"
                    )],
                });
            }
        };
        if !target_exists {
            return Err(RejectReason::RuleDenied {
                notes: vec![format!(
                    "{action_label} target not found: kind={target_kind} id={target_id}"
                )],
            });
        }
        Ok(())
    }

    pub(super) fn apply_inspect_target(
        &mut self,
        agent_id: String,
        target_kind: String,
        target_id: String,
    ) -> WorldEventKind {
        let target_kind = target_kind.trim().to_string();
        let target_id = target_id.trim().to_string();
        if target_kind.is_empty() || target_id.is_empty() {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::RuleDenied {
                    notes: vec![
                        "inspect_target requires non-empty target_kind and target_id".to_string(),
                    ],
                },
            };
        }
        if let Err(reason) = self.validate_active_agent_and_target(
            "inspect_target",
            &agent_id,
            &target_kind,
            &target_id,
        ) {
            return WorldEventKind::ActionRejected { reason };
        }
        WorldEventKind::TargetInspected {
            agent_id,
            target_kind,
            target_id,
        }
    }

    pub(super) fn apply_simple_interact(
        &mut self,
        agent_id: String,
        target_kind: String,
        target_id: String,
        interaction: String,
    ) -> WorldEventKind {
        let target_kind = target_kind.trim().to_string();
        let target_id = target_id.trim().to_string();
        let interaction = interaction.trim().to_string();
        if target_kind.is_empty() || target_id.is_empty() || interaction.is_empty() {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::RuleDenied {
                    notes: vec![
                        "simple_interact requires non-empty target_kind, target_id, and interaction"
                            .to_string(),
                    ],
                },
            };
        }
        if let Err(reason) = self.validate_active_agent_and_target(
            "simple_interact",
            &agent_id,
            &target_kind,
            &target_id,
        ) {
            return WorldEventKind::ActionRejected { reason };
        }
        WorldEventKind::SimpleInteractionPerformed {
            agent_id,
            target_kind,
            target_id,
            interaction,
        }
    }
}
