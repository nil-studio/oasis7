use super::*;
use crate::viewer::protocol::PlayerAuthProof;

#[path = "prompt_control_enhanced_rollback.rs"]
mod prompt_control_enhanced_rollback;

struct EnhancedPromptAuthEnvelope<'a> {
    operation: PromptControlOperation,
    preview: bool,
    request_id: Option<&'a str>,
    agent_id: &'a str,
    player_id: &'a str,
    public_key: Option<&'a str>,
    auth: Option<&'a PlayerAuthProof>,
    session_epoch: Option<u64>,
    binding_epoch: Option<u64>,
    expected_authority_epoch: Option<&'a str>,
    expected_version: Option<u64>,
    updated_by: Option<&'a str>,
}

struct AuthorizedEnhancedPromptContext {
    request_id: String,
    agent_id: String,
    player_id: String,
    public_key: Option<String>,
    verified: VerifiedPlayerAuth,
    expected_authority_epoch: String,
    current_binding_epoch: u64,
    expected_version: u64,
    session_epoch: Option<u64>,
    binding_epoch: Option<u64>,
}

struct EnhancedPromptCommitInput {
    operation: PromptControlOperation,
    preview: bool,
    update_operation: PromptUpdateOperation,
    rolled_back_to_version: Option<u64>,
    recheck_player_access: bool,
    apply_mutation: bool,
    current_version: u64,
    candidate: AgentPromptProfile,
    applied_fields: Vec<String>,
    digest: String,
    operation_digest: String,
    ack: PromptControlAck,
}

impl ViewerRuntimeLiveServer {
    #[expect(
        clippy::result_large_err,
        reason = "Prompt-control protocol errors preserve the stable typed error envelope"
    )]
    pub(in crate::viewer::runtime_live) fn handle_prompt_control_for_protocol(
        &mut self,
        command: PromptControlCommand,
        negotiated: &crate::viewer::protocol::NegotiatedViewerProtocol,
    ) -> Result<PromptControlAck, PromptControlError> {
        let capability_selected =
            crate::viewer::protocol::viewer_protocol_supports_prompt_control_result(negotiated);
        if !capability_selected {
            if let PromptControlCommand::Preview { request } = command
                && !has_enhanced_prompt_identity_apply(&request)
            {
                return self.handle_legacy_prompt_preview(request);
            }
            return Err(PromptControlError {
                code: "prompt_control_capability_required".to_string(),
                message:
                    "prompt_control_result_v1 must be negotiated for writes and enhanced requests"
                        .to_string(),
                ..PromptControlError::default_legacy()
            });
        }
        let missing_field = match &command {
            PromptControlCommand::Preview { request } | PromptControlCommand::Apply { request } => {
                Self::missing_enhanced_identity_field(
                    request.request_id.as_deref(),
                    request.session_epoch,
                    request.binding_epoch,
                    request.expected_authority_epoch.as_deref(),
                    request.expected_version,
                )
            }
            PromptControlCommand::Rollback { request } => Self::missing_enhanced_identity_field(
                request.request_id.as_deref(),
                request.session_epoch,
                request.binding_epoch,
                request.expected_authority_epoch.as_deref(),
                request.expected_version,
            ),
        };
        if let Some(field) = missing_field {
            let (request_id, operation, preview) = match &command {
                PromptControlCommand::Preview { request } => (
                    request.request_id.clone(),
                    PromptControlOperation::Apply,
                    true,
                ),
                PromptControlCommand::Apply { request } => (
                    request.request_id.clone(),
                    PromptControlOperation::Apply,
                    false,
                ),
                PromptControlCommand::Rollback { request } => (
                    request.request_id.clone(),
                    PromptControlOperation::Rollback,
                    false,
                ),
            };
            return Err(Self::prompt_control_field_required_error(
                request_id, operation, preview, field,
            ));
        }
        match command {
            PromptControlCommand::Preview { request } => {
                self.handle_enhanced_prompt_apply(request, true)
            }
            PromptControlCommand::Apply { request } => {
                self.handle_enhanced_prompt_apply(request, false)
            }
            PromptControlCommand::Rollback { request } => {
                self.handle_enhanced_prompt_rollback(request)
            }
        }
    }

    fn missing_enhanced_identity_field(
        request_id: Option<&str>,
        session_epoch: Option<u64>,
        binding_epoch: Option<u64>,
        expected_authority_epoch: Option<&str>,
        expected_version: Option<u64>,
    ) -> Option<&'static str> {
        if request_id.is_none_or(|value| value.trim().is_empty()) {
            return Some("request_id");
        }
        if session_epoch.is_none() {
            return Some("session_epoch");
        }
        if binding_epoch.is_none() {
            return Some("binding_epoch");
        }
        if expected_authority_epoch.is_none_or(|value| value.trim().is_empty()) {
            return Some("expected_authority_epoch");
        }
        if expected_version.is_none() {
            return Some("expected_version");
        }
        None
    }

    fn prompt_control_field_required_error(
        request_id: Option<String>,
        operation: PromptControlOperation,
        preview: bool,
        field: &str,
    ) -> PromptControlError {
        prompt_control_enhanced_error(
            "prompt_control_field_required",
            &format!("prompt_control {field} is required when the result capability is selected"),
            request_id,
            operation,
            preview,
            None,
            None,
            PromptControlResultStatus::Rejected,
        )
    }

    #[expect(
        clippy::result_large_err,
        reason = "Prompt-control protocol errors preserve the stable typed error envelope"
    )]
    fn authorize_enhanced_prompt_envelope<F>(
        &self,
        env: EnhancedPromptAuthEnvelope<'_>,
        verify_proof: F,
    ) -> Result<AuthorizedEnhancedPromptContext, PromptControlError>
    where
        F: FnOnce(&PlayerAuthProof) -> Result<VerifiedPlayerAuth, String>,
    {
        let operation = env.operation;
        let preview = env.preview;
        let op_label = match operation {
            PromptControlOperation::Apply => "prompt_control",
            PromptControlOperation::Rollback => "prompt_control rollback",
        };
        let request_id = match env.request_id.map(str::trim) {
            Some(value) if !value.is_empty() && value.len() <= 128 => value.to_string(),
            Some(value) if value.len() > 128 => {
                return Err(prompt_control_enhanced_error(
                    "prompt_control_request_id_invalid",
                    "prompt_control request_id exceeds 128 UTF-8 bytes",
                    None,
                    operation,
                    preview,
                    None,
                    None,
                    PromptControlResultStatus::Rejected,
                ));
            }
            _ => {
                return Err(prompt_control_enhanced_error(
                    "prompt_control_request_id_required",
                    "prompt_control request_id is required",
                    None,
                    operation,
                    preview,
                    None,
                    None,
                    PromptControlResultStatus::Rejected,
                ));
            }
        };
        let agent_id = env.agent_id.trim().to_string();
        let player_id = normalize_required_player_id(env.player_id, agent_id.as_str())?;
        if !self.llm_sidecar.is_llm_mode() {
            return Err(prompt_control_enhanced_error(
                "llm_mode_required",
                &format!("{op_label} requires runtime live server running with --llm"),
                Some(request_id),
                operation,
                preview,
                Some(agent_id),
                Some(player_id),
                PromptControlResultStatus::Blocked,
            ));
        }
        if !self.llm_sidecar.supports_prompt_control_result() {
            return Err(prompt_control_enhanced_error(
                "agent_provider_prompt_control_unsupported",
                "prompt_control is not supported when runtime live uses ProviderBacked(Local HTTP)",
                Some(request_id),
                operation,
                preview,
                Some(agent_id),
                Some(player_id),
                PromptControlResultStatus::Rejected,
            ));
        }
        let Some(auth) = env.auth else {
            return Err(prompt_control_enhanced_error(
                "auth_required",
                &format!("{op_label} requires auth proof"),
                Some(request_id),
                operation,
                preview,
                None,
                None,
                PromptControlResultStatus::Blocked,
            ));
        };
        let verified = verify_proof(auth).map_err(|_| {
            prompt_control_enhanced_error(
                "auth_invalid",
                "prompt_control authentication failed",
                Some(request_id.clone()),
                operation,
                preview,
                None,
                None,
                PromptControlResultStatus::Blocked,
            )
        })?;
        let expected_authority_epoch = env
            .expected_authority_epoch
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                prompt_control_enhanced_error(
                    "expected_authority_epoch_required",
                    "prompt_control expected_authority_epoch is required",
                    Some(request_id.clone()),
                    operation,
                    preview,
                    None,
                    None,
                    PromptControlResultStatus::Rejected,
                )
            })?
            .to_string();
        // A fresh authority has no live binding/session state to evaluate. In
        // that restart-only case preserve the redacted result_unknown fence;
        // when a binding or revoke record exists, continue so control_lost can
        // take precedence over the stale authority epoch.
        if expected_authority_epoch != self.prompt_control_authority.authority_epoch
            && self
                .llm_sidecar
                .bound_agent_for_player(player_id.as_str())
                .is_none()
            && !self
                .session_revoke_metadata
                .contains_key(&session_revoke_metadata_key(
                    player_id.as_str(),
                    verified.public_key.as_str(),
                ))
            && self
                .llm_sidecar
                .agent_player_bindings
                .get(agent_id.as_str())
                .is_none_or(|bound_player| bound_player == player_id.as_str())
        {
            return Err(prompt_control_result_unknown_error(&request_id));
        }
        let current_session_epoch = self
            .session_policy
            .validate_known_session_key(verified.player_id.as_str(), verified.public_key.as_str())
            .map_err(|_| {
                prompt_control_control_lost_error(
                    &request_id,
                    operation,
                    preview,
                    Some(agent_id.clone()),
                )
            })?;
        if env.session_epoch != Some(current_session_epoch) {
            return Err(prompt_control_control_lost_error(
                &request_id,
                operation,
                preview,
                Some(agent_id.clone()),
            ));
        }
        let current_binding_epoch = self
            .prompt_control_authority
            .binding_epoch(agent_id.as_str());
        if env.binding_epoch != Some(current_binding_epoch) {
            return Err(prompt_control_control_lost_error(
                &request_id,
                operation,
                preview,
                Some(agent_id.clone()),
            ));
        }
        let public_key = normalize_optional_public_key(env.public_key);
        ensure_agent_player_access_runtime(
            &self.world,
            &self.llm_sidecar,
            agent_id.as_str(),
            player_id.as_str(),
            public_key.as_deref(),
        )
        .map_err(|error| {
            prompt_control_access_error(
                error,
                &request_id,
                operation,
                preview,
                agent_id.as_str(),
                player_id.as_str(),
            )
        })?;
        // Session and binding loss are player-visible control loss. They must
        // win over an authority fence so stale requests cannot be relabeled as
        // result_unknown when the player no longer controls the Agent.
        if expected_authority_epoch != self.prompt_control_authority.authority_epoch {
            return Err(prompt_control_result_unknown_error(&request_id));
        }
        let expected_version = env.expected_version.ok_or_else(|| {
            prompt_control_enhanced_error(
                "expected_version_required",
                "prompt_control expected_version is required",
                Some(request_id.clone()),
                operation,
                preview,
                Some(agent_id.clone()),
                Some(player_id.clone()),
                PromptControlResultStatus::Rejected,
            )
        })?;
        if !preview {
            let updated_by = env.updated_by.map(str::trim).unwrap_or("");
            if updated_by.is_empty() || updated_by != player_id {
                return Err(prompt_control_enhanced_error(
                    "updated_by_required",
                    "mutating prompt_control requests require updated_by matching player_id",
                    Some(request_id),
                    operation,
                    preview,
                    Some(agent_id),
                    Some(player_id),
                    PromptControlResultStatus::Rejected,
                ));
            }
        } else {
            ensure_updated_by_matches_player_runtime(
                env.updated_by,
                player_id.as_str(),
                agent_id.as_str(),
            )
            .map_err(|message| {
                prompt_control_enhanced_error(
                    "updated_by_invalid",
                    message.message.as_str(),
                    Some(request_id.clone()),
                    operation,
                    preview,
                    Some(agent_id.clone()),
                    Some(player_id.clone()),
                    PromptControlResultStatus::Rejected,
                )
            })?;
        }
        Ok(AuthorizedEnhancedPromptContext {
            request_id,
            agent_id,
            player_id,
            public_key,
            verified,
            expected_authority_epoch,
            current_binding_epoch,
            expected_version,
            session_epoch: env.session_epoch,
            binding_epoch: env.binding_epoch,
        })
    }

    #[expect(
        clippy::result_large_err,
        reason = "Prompt-control protocol errors preserve the stable typed error envelope"
    )]
    fn handle_enhanced_prompt_apply(
        &mut self,
        request: PromptControlApplyRequest,
        preview: bool,
    ) -> Result<PromptControlAck, PromptControlError> {
        let operation = PromptControlOperation::Apply;
        let auth_intent = if preview {
            PromptControlAuthIntent::Preview
        } else {
            PromptControlAuthIntent::Apply
        };
        let ctx = self.authorize_enhanced_prompt_envelope(
            EnhancedPromptAuthEnvelope {
                operation,
                preview,
                request_id: request.request_id.as_deref(),
                agent_id: request.agent_id.as_str(),
                player_id: request.player_id.as_str(),
                public_key: request.public_key.as_deref(),
                auth: request.auth.as_ref(),
                session_epoch: request.session_epoch,
                binding_epoch: request.binding_epoch,
                expected_authority_epoch: request.expected_authority_epoch.as_deref(),
                expected_version: request.expected_version,
                updated_by: request.updated_by.as_deref(),
            },
            |auth| verify_prompt_control_apply_auth_proof(auth_intent, &request, auth),
        )?;
        let identity = normalize_prompt_control_operation_identity(
            "apply",
            preview,
            ctx.agent_id.as_str(),
            ctx.player_id.as_str(),
            request.session_epoch,
            request.binding_epoch,
            Some(ctx.expected_authority_epoch.as_str()),
            request.expected_version,
            &request.system_prompt_override,
            &request.short_term_goal_override,
            &request.long_term_goal_override,
            None,
            request.updated_by.as_deref(),
        )
        .map_err(|message| {
            prompt_control_enhanced_error(
                "prompt_control_identity_invalid",
                message.as_str(),
                Some(ctx.request_id.clone()),
                operation,
                preview,
                Some(ctx.agent_id.clone()),
                Some(ctx.player_id.clone()),
                PromptControlResultStatus::Rejected,
            )
        })?;
        let operation_digest = prompt_control_operation_digest(&identity);
        if let Some(replayed) = self.lookup_enhanced_prompt_ledger_or_reserve(
            &ctx,
            operation,
            preview,
            operation_digest.as_str(),
        )? {
            return Ok(replayed);
        }
        if self.hosted_public_join_mode() {
            self.verify_hosted_prompt_control_apply_strong_auth(auth_intent, &request)
                .map_err(|error| {
                    prompt_control_enhanced_error(
                        if error.code == "strong_auth_required" {
                            "auth_required"
                        } else {
                            "auth_invalid"
                        },
                        "prompt control authentication failed",
                        Some(ctx.request_id.clone()),
                        operation,
                        preview,
                        None,
                        None,
                        PromptControlResultStatus::Blocked,
                    )
                })?;
        }
        let current = self.load_expected_prompt_profile_or_record_stale(
            &ctx,
            operation,
            preview,
            operation_digest.as_str(),
        )?;
        let mut candidate = current.clone();
        apply_prompt_patch_runtime(&mut candidate, &request);
        let applied_fields = changed_prompt_fields_runtime(&current, &candidate);
        let changed = !applied_fields.is_empty();
        let version = if changed {
            current.version.saturating_add(1)
        } else {
            current.version
        };
        if changed {
            candidate.version = version;
            candidate.updated_at_tick = self.world.state().time;
            candidate.updated_by = ctx.player_id.clone();
        }
        let digest = prompt_profile_digest_runtime(&candidate);
        let ack = PromptControlAck {
            request_id: Some(ctx.request_id.clone()),
            authority_epoch: Some(self.prompt_control_authority.authority_epoch.clone()),
            agent_id: ctx.agent_id.clone(),
            operation,
            preview,
            status: Some(if changed && !preview {
                PromptControlResultStatus::Applied
            } else {
                PromptControlResultStatus::Accepted
            }),
            player_id: Some(ctx.player_id.clone()),
            session_epoch: request.session_epoch,
            binding_epoch: request.binding_epoch,
            expected_version: Some(ctx.expected_version),
            version,
            updated_at_tick: candidate.updated_at_tick,
            applied_fields: applied_fields.clone(),
            digest: digest.clone(),
            value_visibility: Some(PromptControlValueVisibility::LatestAllowed),
            applied_scope: Some(if changed && !preview {
                PromptControlApplicationScope::RuntimeInstance
            } else {
                PromptControlApplicationScope::None
            }),
            persistence_scope: Some(PromptControlApplicationScope::None),
            sync_scope: Some(PromptControlApplicationScope::None),
            reason_code: Some(
                if preview && changed {
                    "preview_only"
                } else if changed {
                    "applied"
                } else {
                    "no_change"
                }
                .to_string(),
            ),
            next_step: Some(
                if preview && changed {
                    "confirm_apply"
                } else if changed {
                    "continue_runtime"
                } else {
                    "no_action_required"
                }
                .to_string(),
            ),
            operation_digest: Some(operation_digest.clone()),
            idempotent_replay: false,
            mutation_count: Some(u64::from(changed && !preview)),
            rolled_back_to_version: None,
        };
        self.commit_enhanced_prompt_receipt(
            &ctx,
            EnhancedPromptCommitInput {
                operation,
                preview,
                update_operation: PromptUpdateOperation::Apply,
                rolled_back_to_version: None,
                recheck_player_access: true,
                apply_mutation: !preview && changed,
                current_version: current.version,
                candidate,
                applied_fields,
                digest,
                operation_digest,
                ack,
            },
        )
    }
}
