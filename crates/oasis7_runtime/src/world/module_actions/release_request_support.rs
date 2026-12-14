use super::*;

impl World {
    pub(super) fn handle_module_release_shadow_action(
        &mut self,
        action_id: ActionId,
        operator_agent_id: &str,
        request_id: u64,
    ) -> Result<bool, WorldError> {
        if !self.state.agents.contains_key(operator_agent_id) {
            self.append_event(
                WorldEventBody::Domain(DomainEvent::ActionRejected {
                    action_id,
                    reason: RejectReason::AgentNotFound {
                        agent_id: operator_agent_id.to_string(),
                    },
                }),
                Some(CausedBy::Action(action_id)),
            )?;
            return Ok(true);
        }
        let Some(request) = self.state.module_release_requests.get(&request_id).cloned() else {
            self.append_event(
                WorldEventBody::Domain(DomainEvent::ActionRejected {
                    action_id,
                    reason: RejectReason::RuleDenied {
                        notes: vec![format!(
                            "module release shadow rejected: request not found ({request_id})"
                        )],
                    },
                }),
                Some(CausedBy::Action(action_id)),
            )?;
            return Ok(true);
        };
        if !matches!(request.status, ModuleReleaseRequestStatus::Requested) {
            self.append_event(
                WorldEventBody::Domain(DomainEvent::ActionRejected {
                    action_id,
                    reason: RejectReason::RuleDenied {
                        notes: vec![format!(
                            "module release shadow rejected: invalid status {:?} for request {}",
                            request.status, request_id
                        )],
                    },
                }),
                Some(CausedBy::Action(action_id)),
            )?;
            return Ok(true);
        }
        if self.reject_frozen_module_admission(action_id, &request.manifest)? {
            return Ok(true);
        }
        if let Err(reason) = self.validate_module_release_profile_changes(&request.profile_changes)
        {
            self.append_event(
                WorldEventBody::Domain(DomainEvent::ActionRejected {
                    action_id,
                    reason: RejectReason::RuleDenied {
                        notes: vec![format!("module release shadow rejected: {reason}")],
                    },
                }),
                Some(CausedBy::Action(action_id)),
            )?;
            return Ok(true);
        }
        let shadow_manifest_hash = match self.evaluate_module_release_shadow_hash(
            &request.manifest,
            request.activate,
            &request.profile_changes,
        ) {
            Ok(hash) => hash,
            Err(reason) => {
                self.append_event(
                    WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::RuleDenied {
                            notes: vec![reason],
                        },
                    }),
                    Some(CausedBy::Action(action_id)),
                )?;
                return Ok(true);
            }
        };
        self.append_event(
            WorldEventBody::Domain(DomainEvent::ModuleReleaseShadowed {
                request_id,
                operator_agent_id: operator_agent_id.to_string(),
                manifest_hash: shadow_manifest_hash,
            }),
            Some(CausedBy::Action(action_id)),
        )?;
        Ok(true)
    }
}

pub(in crate::world) struct ReviewRead<'a> {
    pub agent: &'a dyn Fn(&str) -> bool,
    pub artifact: &'a dyn Fn(&str) -> bool,
    pub owner: &'a dyn Fn(&str) -> Option<&'a str>,
    pub admission: &'a dyn Fn(&oasis7_wasm_abi::ModuleManifest) -> Result<(), WorldError>,
    pub trusted: &'a dyn Fn(&str) -> bool,
    pub bound: &'a dyn Fn(&str, &str) -> bool,
    pub request:
        &'a dyn Fn(u64) -> Option<&'a oasis7_world_state::state::ModuleReleaseRequestState>,
    pub next_id: u64,
}
impl ReviewRead<'_> {
    pub(in crate::world) fn decide(
        &self,
        action_id: ActionId,
        action: &Action,
    ) -> Option<DomainEvent> {
        Some(match action {
            Action::ModuleReleaseSubmit {
                requester_agent_id,
                manifest,
                activate,
                install_target,
                required_roles,
                profile_changes,
            } => self.handle_module_release_submit_action(
                action_id,
                requester_agent_id.as_str(),
                manifest,
                *activate,
                install_target,
                required_roles.as_slice(),
                profile_changes,
            ),
            Action::ModuleReleaseSubmitAttestation {
                operator_agent_id,
                request_id,
                signer_node_id,
                platform,
                build_manifest_hash,
                source_hash,
                wasm_hash,
                proof_cid,
                builder_image_digest,
                container_platform,
                canonicalizer_version,
            } => self.handle_module_release_submit_attestation_action(
                action_id,
                operator_agent_id.as_str(),
                *request_id,
                signer_node_id.as_str(),
                platform.as_str(),
                build_manifest_hash.as_str(),
                source_hash.as_str(),
                wasm_hash.as_str(),
                proof_cid.as_str(),
                builder_image_digest.as_str(),
                container_platform.as_str(),
                canonicalizer_version.as_str(),
            ),
            Action::ModuleReleaseApproveRole {
                approver_agent_id,
                request_id,
                role,
            } => self.handle_module_release_approve_role_action(
                action_id,
                approver_agent_id.as_str(),
                *request_id,
                role.as_str(),
            ),
            Action::ModuleReleaseBindRoles {
                operator_agent_id,
                target_agent_id,
                roles,
            } => self.handle_module_release_bind_roles_action(
                action_id,
                operator_agent_id.as_str(),
                target_agent_id.as_str(),
                roles.as_slice(),
            ),
            Action::ModuleReleaseReject {
                rejector_agent_id,
                request_id,
                reason,
            } => self.handle_module_release_reject_action(
                action_id,
                rejector_agent_id.as_str(),
                *request_id,
                reason.as_str(),
            ),
            _ => return None,
        })
    }
    #[expect(
        clippy::too_many_arguments,
        reason = "Release submission fields are the stable module governance transaction input set."
    )]
    pub(super) fn handle_module_release_submit_action(
        &self,
        action_id: ActionId,
        requester_agent_id: &str,
        manifest: &oasis7_wasm_abi::ModuleManifest,
        activate: bool,
        install_target: &ModuleInstallTarget,
        required_roles: &[String],
        profile_changes: &ModuleProfileChanges,
    ) -> DomainEvent {
        if !(self.agent)(requester_agent_id) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::AgentNotFound {
                    agent_id: requester_agent_id.to_string(),
                },
            };
        }
        if manifest.module_id.trim().is_empty() {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["module release submit rejected: module_id is empty".to_string()],
                },
            };
        }
        if manifest.version.trim().is_empty() {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["module release submit rejected: version is empty".to_string()],
                },
            };
        }
        if !(self.artifact)(&manifest.wasm_hash) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "module release submit rejected: module artifact missing {}",
                        manifest.wasm_hash
                    )],
                },
            };
        }
        if let Some(owner_agent_id) = (self.owner)(&manifest.wasm_hash)
            && owner_agent_id != requester_agent_id
        {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "module release submit rejected: requester {} does not own {} (owner {})",
                        requester_agent_id, manifest.wasm_hash, owner_agent_id
                    )],
                },
            };
        }
        if let Err(error) = (self.admission)(manifest) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!("{error:?}")],
                },
            };
        }

        let request_id = self.next_id.max(1);
        let normalized_roles = World::normalize_module_release_required_roles(required_roles);
        DomainEvent::ModuleReleaseRequested {
            request_id,
            requester_agent_id: requester_agent_id.to_string(),
            manifest: manifest.clone(),
            activate,
            install_target: install_target.clone(),
            required_roles: normalized_roles,
            profile_changes: profile_changes.clone(),
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Attestation submission fields mirror the persisted build-proof schema."
    )]
    pub(super) fn handle_module_release_submit_attestation_action(
        &self,
        action_id: ActionId,
        operator_agent_id: &str,
        request_id: u64,
        signer_node_id: &str,
        platform: &str,
        build_manifest_hash: &str,
        source_hash: &str,
        wasm_hash: &str,
        proof_cid: &str,
        builder_image_digest: &str,
        container_platform: &str,
        canonicalizer_version: &str,
    ) -> DomainEvent {
        if !(self.agent)(operator_agent_id) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::AgentNotFound {
                    agent_id: operator_agent_id.to_string(),
                },
            };
        }
        let Some(request) = (self.request)(request_id) else {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "module release attestation rejected: request not found ({request_id})"
                    )],
                },
            };
        };
        if matches!(
            request.status,
            ModuleReleaseRequestStatus::Rejected | ModuleReleaseRequestStatus::Applied
        ) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "module release attestation rejected: invalid status {:?} for request {}",
                        request.status, request_id
                    )],
                },
            };
        }
        let normalized_signer_node_id = signer_node_id.trim().to_string();
        if normalized_signer_node_id.is_empty() {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![
                        "module release attestation rejected: signer_node_id is empty".to_string(),
                    ],
                },
            };
        }
        if !(self.trusted)(normalized_signer_node_id.as_str()) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "module release attestation rejected: signer_node_id is untrusted ({})",
                        normalized_signer_node_id
                    )],
                },
            };
        }
        let Some(normalized_platform) =
            World::normalize_module_release_attestation_platform(platform)
        else {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![
                        "module release attestation rejected: platform is empty".to_string(),
                    ],
                },
            };
        };
        let normalized_build_manifest_hash = match World::normalize_module_release_attestation_hash(
            build_manifest_hash,
            "build_manifest_hash",
        ) {
            Ok(hash) => hash,
            Err(note) => {
                return DomainEvent::ActionRejected {
                    action_id,
                    reason: RejectReason::RuleDenied { notes: vec![note] },
                };
            }
        };
        let normalized_source_hash =
            match World::normalize_module_release_attestation_hash(source_hash, "source_hash") {
                Ok(hash) => hash,
                Err(note) => {
                    return DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::RuleDenied { notes: vec![note] },
                    };
                }
            };
        let normalized_wasm_hash =
            match World::normalize_module_release_attestation_hash(wasm_hash, "wasm_hash") {
                Ok(hash) => hash,
                Err(note) => {
                    return DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::RuleDenied { notes: vec![note] },
                    };
                }
            };
        if request.manifest.wasm_hash != normalized_wasm_hash {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "module release attestation rejected: wasm hash mismatch expected {} found {}",
                        request.manifest.wasm_hash, normalized_wasm_hash
                    )],
                },
            };
        }
        let Some(normalized_proof_cid) =
            World::normalize_module_release_attestation_proof_cid(proof_cid)
        else {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![
                        "module release attestation rejected: proof_cid is empty or too long"
                            .to_string(),
                    ],
                },
            };
        };
        let normalized_builder_image_digest =
            match World::normalize_module_release_attestation_builder_image_digest(
                builder_image_digest,
            ) {
                Ok(digest) => digest,
                Err(note) => {
                    return DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::RuleDenied { notes: vec![note] },
                    };
                }
            };
        let normalized_container_platform = match World::normalize_module_release_attestation_label(
            container_platform,
            "container_platform",
        ) {
            Ok(value) => value,
            Err(note) => {
                return DomainEvent::ActionRejected {
                    action_id,
                    reason: RejectReason::RuleDenied { notes: vec![note] },
                };
            }
        };
        let normalized_canonicalizer_version =
            match World::normalize_module_release_attestation_label(
                canonicalizer_version,
                "canonicalizer_version",
            ) {
                Ok(value) => value,
                Err(note) => {
                    return DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::RuleDenied { notes: vec![note] },
                    };
                }
            };
        let attestation_key = World::module_release_attestation_key(
            normalized_signer_node_id.as_str(),
            normalized_platform.as_str(),
        );
        if let Some(existing) = request.attestations.get(attestation_key.as_str()) {
            let same_payload = existing.build_manifest_hash == normalized_build_manifest_hash
                && existing.source_hash == normalized_source_hash
                && existing.wasm_hash == normalized_wasm_hash
                && existing.proof_cid == normalized_proof_cid
                && existing.builder_image_digest == normalized_builder_image_digest
                && existing.container_platform == normalized_container_platform
                && existing.canonicalizer_version == normalized_canonicalizer_version;
            if !same_payload {
                return DomainEvent::ActionRejected {
                    action_id,
                    reason: RejectReason::RuleDenied {
                        notes: vec![format!(
                            "module release attestation rejected: conflicting attestation already exists for signer={} platform={}",
                            normalized_signer_node_id, normalized_platform
                        )],
                    },
                };
            }
        } else if request.attestations.len() >= MODULE_RELEASE_ATTESTATION_LIMIT {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "module release attestation rejected: attestation limit exceeded for request {}",
                        request_id
                    )],
                },
            };
        }
        DomainEvent::ModuleReleaseAttested {
            request_id,
            operator_agent_id: operator_agent_id.to_string(),
            signer_node_id: normalized_signer_node_id,
            platform: normalized_platform,
            build_manifest_hash: normalized_build_manifest_hash,
            source_hash: normalized_source_hash,
            wasm_hash: normalized_wasm_hash,
            proof_cid: normalized_proof_cid,
            builder_image_digest: normalized_builder_image_digest,
            container_platform: normalized_container_platform,
            canonicalizer_version: normalized_canonicalizer_version,
        }
    }

    pub(super) fn handle_module_release_approve_role_action(
        &self,
        action_id: ActionId,
        approver_agent_id: &str,
        request_id: u64,
        role: &str,
    ) -> DomainEvent {
        if !(self.agent)(approver_agent_id) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::AgentNotFound {
                    agent_id: approver_agent_id.to_string(),
                },
            };
        }
        let Some(request) = (self.request)(request_id) else {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "module release approve_role rejected: request not found ({request_id})"
                    )],
                },
            };
        };
        if !matches!(
            request.status,
            ModuleReleaseRequestStatus::Shadowed
                | ModuleReleaseRequestStatus::PartiallyApproved
                | ModuleReleaseRequestStatus::Approved
        ) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "module release approve_role rejected: invalid status {:?} for request {}",
                        request.status, request_id
                    )],
                },
            };
        }
        let Some(normalized_role) = World::normalize_module_release_role(role) else {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["module release approve_role rejected: role is empty".to_string()],
                },
            };
        };
        if !(self.bound)(approver_agent_id, &normalized_role) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "module release approve_role rejected: approver role binding missing for {} role {}",
                        approver_agent_id, normalized_role
                    )],
                },
            };
        }
        if !request
            .required_roles
            .iter()
            .any(|required| required == &normalized_role)
        {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "module release approve_role rejected: role not required ({normalized_role})"
                    )],
                },
            };
        }
        if let Some(existing_approver) = request.role_approvals.get(&normalized_role)
            && existing_approver != approver_agent_id
        {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "module release approve_role rejected: role {} already approved by {}",
                        normalized_role, existing_approver
                    )],
                },
            };
        }
        DomainEvent::ModuleReleaseRoleApproved {
            request_id,
            approver_agent_id: approver_agent_id.to_string(),
            role: normalized_role,
        }
    }

    pub(super) fn handle_module_release_bind_roles_action(
        &self,
        action_id: ActionId,
        operator_agent_id: &str,
        target_agent_id: &str,
        roles: &[String],
    ) -> DomainEvent {
        if !(self.agent)(operator_agent_id) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::AgentNotFound {
                    agent_id: operator_agent_id.to_string(),
                },
            };
        }
        if !(self.agent)(target_agent_id) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::AgentNotFound {
                    agent_id: target_agent_id.to_string(),
                },
            };
        }
        let normalized_roles = World::normalize_module_release_role_set(roles);
        DomainEvent::ModuleReleaseRolesBound {
            operator_agent_id: operator_agent_id.to_string(),
            target_agent_id: target_agent_id.to_string(),
            roles: normalized_roles,
        }
    }

    pub(super) fn handle_module_release_reject_action(
        &self,
        action_id: ActionId,
        rejector_agent_id: &str,
        request_id: u64,
        reason: &str,
    ) -> DomainEvent {
        if !(self.agent)(rejector_agent_id) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::AgentNotFound {
                    agent_id: rejector_agent_id.to_string(),
                },
            };
        }
        let Some(request) = (self.request)(request_id) else {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "module release reject rejected: request not found ({request_id})"
                    )],
                },
            };
        };
        if matches!(
            request.status,
            ModuleReleaseRequestStatus::Rejected | ModuleReleaseRequestStatus::Applied
        ) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "module release reject rejected: invalid status {:?} for request {}",
                        request.status, request_id
                    )],
                },
            };
        }
        if reason.trim().is_empty() {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["module release reject rejected: reason is empty".to_string()],
                },
            };
        }
        DomainEvent::ModuleReleaseRejected {
            request_id,
            rejector_agent_id: rejector_agent_id.to_string(),
            reason: reason.trim().to_string(),
        }
    }
}
