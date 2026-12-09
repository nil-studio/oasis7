use super::*;

impl World {
    pub(super) fn action_to_event_gameplay_alliances(
        &self,
        action_id: ActionId,
        action: &Action,
    ) -> Result<WorldEventBody, WorldError> {
        match action {
            Action::FormAlliance { .. } => Ok(crate::world::gameplay_alliance_admission::hot_form(
                self, action_id, action,
            )),
            Action::JoinAlliance {
                operator_agent_id,
                alliance_id,
                member_agent_id,
            } => {
                if !self.state.agents.contains_key(operator_agent_id) {
                    return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::AgentNotFound {
                            agent_id: operator_agent_id.clone(),
                        },
                    }));
                }
                if !self.state.agents.contains_key(member_agent_id) {
                    return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::AgentNotFound {
                            agent_id: member_agent_id.clone(),
                        },
                    }));
                }
                let alliance_id = alliance_id.trim();
                if alliance_id.is_empty() {
                    return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::RuleDenied {
                            notes: vec!["alliance_id cannot be empty".to_string()],
                        },
                    }));
                }
                let Some(alliance) = self.state.alliances.get(alliance_id) else {
                    return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::RuleDenied {
                            notes: vec![format!("alliance not found: {alliance_id}")],
                        },
                    }));
                };
                if !alliance
                    .members
                    .iter()
                    .any(|member| member == operator_agent_id)
                {
                    return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::RuleDenied {
                            notes: vec![format!(
                                "operator {} is not a member of alliance {}",
                                operator_agent_id, alliance_id
                            )],
                        },
                    }));
                }
                if alliance
                    .members
                    .iter()
                    .any(|member| member == member_agent_id)
                {
                    return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::RuleDenied {
                            notes: vec![format!(
                                "member {} already in alliance {}",
                                member_agent_id, alliance_id
                            )],
                        },
                    }));
                }
                if let Some(current_alliance_id) = self.agent_alliance_id(member_agent_id) {
                    return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::RuleDenied {
                            notes: vec![format!(
                                "member {} already belongs to alliance {}",
                                member_agent_id, current_alliance_id
                            )],
                        },
                    }));
                }
                if self.alliance_has_active_war(alliance_id) {
                    return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::RuleDenied {
                            notes: vec![format!(
                                "alliance {} has active war and cannot change members",
                                alliance_id
                            )],
                        },
                    }));
                }
                if alliance.members.len().saturating_add(1) > WAR_MAX_ALLIANCE_MEMBERS {
                    return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::RuleDenied {
                            notes: vec![format!(
                                "alliance members exceed max {WAR_MAX_ALLIANCE_MEMBERS}"
                            )],
                        },
                    }));
                }
                Ok(WorldEventBody::Domain(DomainEvent::AllianceJoined {
                    operator_agent_id: operator_agent_id.clone(),
                    alliance_id: alliance_id.to_string(),
                    member_agent_id: member_agent_id.clone(),
                }))
            }
            Action::LeaveAlliance {
                operator_agent_id,
                alliance_id,
                member_agent_id,
            } => {
                if !self.state.agents.contains_key(operator_agent_id) {
                    return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::AgentNotFound {
                            agent_id: operator_agent_id.clone(),
                        },
                    }));
                }
                if !self.state.agents.contains_key(member_agent_id) {
                    return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::AgentNotFound {
                            agent_id: member_agent_id.clone(),
                        },
                    }));
                }
                let alliance_id = alliance_id.trim();
                if alliance_id.is_empty() {
                    return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::RuleDenied {
                            notes: vec!["alliance_id cannot be empty".to_string()],
                        },
                    }));
                }
                let Some(alliance) = self.state.alliances.get(alliance_id) else {
                    return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::RuleDenied {
                            notes: vec![format!("alliance not found: {alliance_id}")],
                        },
                    }));
                };
                if !alliance
                    .members
                    .iter()
                    .any(|member| member == operator_agent_id)
                {
                    return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::RuleDenied {
                            notes: vec![format!(
                                "operator {} is not a member of alliance {}",
                                operator_agent_id, alliance_id
                            )],
                        },
                    }));
                }
                if !alliance
                    .members
                    .iter()
                    .any(|member| member == member_agent_id)
                {
                    return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::RuleDenied {
                            notes: vec![format!(
                                "member {} is not in alliance {}",
                                member_agent_id, alliance_id
                            )],
                        },
                    }));
                }
                if self.alliance_has_active_war(alliance_id) {
                    return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::RuleDenied {
                            notes: vec![format!(
                                "alliance {} has active war and cannot change members",
                                alliance_id
                            )],
                        },
                    }));
                }
                if alliance.members.len() <= WAR_MIN_ALLIANCE_MEMBERS {
                    return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::RuleDenied {
                            notes: vec![format!(
                                "alliance must keep at least {WAR_MIN_ALLIANCE_MEMBERS} members; use dissolve_alliance instead"
                            )],
                        },
                    }));
                }
                Ok(WorldEventBody::Domain(DomainEvent::AllianceLeft {
                    operator_agent_id: operator_agent_id.clone(),
                    alliance_id: alliance_id.to_string(),
                    member_agent_id: member_agent_id.clone(),
                }))
            }
            Action::DissolveAlliance {
                operator_agent_id,
                alliance_id,
                reason,
            } => {
                if !self.state.agents.contains_key(operator_agent_id) {
                    return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::AgentNotFound {
                            agent_id: operator_agent_id.clone(),
                        },
                    }));
                }
                let alliance_id = alliance_id.trim();
                if alliance_id.is_empty() {
                    return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::RuleDenied {
                            notes: vec!["alliance_id cannot be empty".to_string()],
                        },
                    }));
                }
                let Some(alliance) = self.state.alliances.get(alliance_id) else {
                    return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::RuleDenied {
                            notes: vec![format!("alliance not found: {alliance_id}")],
                        },
                    }));
                };
                if !alliance
                    .members
                    .iter()
                    .any(|member| member == operator_agent_id)
                {
                    return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::RuleDenied {
                            notes: vec![format!(
                                "operator {} is not a member of alliance {}",
                                operator_agent_id, alliance_id
                            )],
                        },
                    }));
                }
                if self.alliance_has_active_war(alliance_id) {
                    return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::RuleDenied {
                            notes: vec![format!(
                                "alliance {} has active war and cannot dissolve",
                                alliance_id
                            )],
                        },
                    }));
                }
                let reason = reason.trim();
                if reason.is_empty() {
                    return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::RuleDenied {
                            notes: vec!["dissolve reason cannot be empty".to_string()],
                        },
                    }));
                }
                Ok(WorldEventBody::Domain(DomainEvent::AllianceDissolved {
                    operator_agent_id: operator_agent_id.clone(),
                    alliance_id: alliance_id.to_string(),
                    reason: reason.to_string(),
                    former_members: alliance.members.clone(),
                }))
            }
            _ => unreachable!("unsupported variant reached its specialized dispatcher"),
        }
    }
}
