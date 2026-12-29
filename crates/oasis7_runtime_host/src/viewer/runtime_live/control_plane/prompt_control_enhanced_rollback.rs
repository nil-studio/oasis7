use super::*;

impl ViewerRuntimeLiveServer {
    fn prepare_hosted_local_mock_prompt_context_after_authorization(
        &mut self,
        request_id: &str,
        operation: PromptControlOperation,
        preview: bool,
    ) -> Result<(), Box<PromptControlError>> {
        if !(self.hosted_local_mock_test_lane_active && self.llm_sidecar.is_llm_mode()) {
            return Ok(());
        }
        self.llm_sidecar
            .prepare_hosted_local_mock_prompt_context(
                self.world.sidecar_mirror_mut(),
                &self.snapshot_config,
                self.config.world_id.as_str(),
            )
            .map_err(|error| {
                tracing::warn!(
                    error = %error,
                    "Hosted local-mock prompt context preparation blocked authorized prompt control"
                );
                let mut blocked = prompt_control_enhanced_error(
                    "prompt_control_runtime_context_unavailable",
                    &format!("Hosted local-mock prompt context preparation failed: {error}"),
                    Some(request_id.to_string()),
                    operation,
                    preview,
                    None,
                    None,
                    PromptControlResultStatus::Blocked,
                );
                blocked.value_visibility = Some(PromptControlValueVisibility::Hidden);
                blocked.reason_code =
                    Some("prompt_control_runtime_context_unavailable".to_string());
                blocked.next_step = Some("retry_after_runtime_resync".to_string());
                Box::new(blocked)
            })
    }

    #[expect(
        clippy::result_large_err,
        reason = "Prompt-control protocol errors preserve the stable typed error envelope"
    )]
    pub(super) fn lookup_enhanced_prompt_ledger_or_reserve(
        &self,
        ctx: &AuthorizedEnhancedPromptContext,
        operation: PromptControlOperation,
        preview: bool,
        operation_digest: &str,
    ) -> Result<Option<PromptControlAck>, PromptControlError> {
        match self.prompt_control_authority.result_ledger.lookup(
            self.prompt_control_authority.authority_epoch.as_str(),
            ctx.player_id.as_str(),
            ctx.request_id.as_str(),
            operation_digest,
        ) {
            PromptControlLedgerLookup::Replay(PromptControlLedgerReceipt::Ack(mut ack)) => {
                ack.idempotent_replay = true;
                return Ok(Some(ack));
            }
            PromptControlLedgerLookup::Replay(PromptControlLedgerReceipt::Error(mut error)) => {
                error.idempotent_replay = true;
                return Err(error);
            }
            PromptControlLedgerLookup::Conflict => {
                return Err(prompt_control_enhanced_error(
                    "request_id_conflict",
                    "request_id was already used for a different prompt operation",
                    Some(ctx.request_id.clone()),
                    operation,
                    preview,
                    None,
                    None,
                    PromptControlResultStatus::Rejected,
                ));
            }
            PromptControlLedgerLookup::Missing => {}
        }
        if self.prompt_control_authority.result_ledger.is_full() {
            return Err(prompt_control_result_cache_full_error(
                Some(ctx.request_id.clone()),
                operation,
                preview,
            ));
        }
        Ok(None)
    }

    #[expect(
        clippy::result_large_err,
        reason = "Prompt-control protocol errors preserve the stable typed error envelope"
    )]
    pub(super) fn load_expected_prompt_profile_or_record_stale(
        &mut self,
        ctx: &AuthorizedEnhancedPromptContext,
        operation: PromptControlOperation,
        preview: bool,
        operation_digest: &str,
    ) -> Result<AgentPromptProfile, PromptControlError> {
        self.prepare_hosted_local_mock_prompt_context_after_authorization(
            ctx.request_id.as_str(),
            operation,
            preview,
        )
        .map_err(|error| *error)?;
        let current = self
            .current_prompt_profile(ctx.agent_id.as_str())
            .map_err(|_| {
                prompt_control_enhanced_error(
                    "agent_not_found",
                    "prompt control target Agent was not found",
                    Some(ctx.request_id.clone()),
                    operation,
                    preview,
                    Some(ctx.agent_id.clone()),
                    Some(ctx.player_id.clone()),
                    PromptControlResultStatus::Rejected,
                )
            })?;
        if current.version != ctx.expected_version {
            let mut stale = prompt_control_enhanced_error(
                "version_conflict",
                "prompt control expected_version does not match current version",
                Some(ctx.request_id.clone()),
                operation,
                preview,
                Some(ctx.agent_id.clone()),
                Some(ctx.player_id.clone()),
                PromptControlResultStatus::Stale,
            );
            stale.authority_epoch = Some(self.prompt_control_authority.authority_epoch.clone());
            stale.session_epoch = ctx.session_epoch;
            stale.binding_epoch = ctx.binding_epoch;
            stale.expected_version = Some(ctx.expected_version);
            stale.current_version = Some(current.version);
            stale.version = Some(current.version);
            stale.value_visibility = Some(PromptControlValueVisibility::LatestAllowed);
            stale.next_step = Some("refresh_prompt_version".to_string());
            stale.operation_digest = Some(operation_digest.to_string());
            self.prompt_control_authority
                .result_ledger
                .validate_error(&stale)
                .map_err(|error| prompt_control_ledger_error(error, &ctx.request_id))?;
            self.llm_sidecar
                .consume_player_auth_nonce(ctx.verified.player_id.as_str(), ctx.verified.nonce)
                .map_err(|_message| {
                    prompt_control_enhanced_error(
                        "auth_invalid",
                        "prompt control authentication failed",
                        Some(ctx.request_id.clone()),
                        operation,
                        preview,
                        None,
                        None,
                        PromptControlResultStatus::Blocked,
                    )
                })?;
            self.prompt_control_authority
                .result_ledger
                .insert_error(
                    self.prompt_control_authority.authority_epoch.as_str(),
                    ctx.player_id.as_str(),
                    ctx.request_id.as_str(),
                    operation_digest.to_string(),
                    stale.clone(),
                )
                .map_err(|error| prompt_control_ledger_error(error, &ctx.request_id))?;
            return Err(stale);
        }
        Ok(current)
    }

    #[expect(
        clippy::result_large_err,
        reason = "Prompt-control protocol errors preserve the stable typed error envelope"
    )]
    pub(super) fn commit_enhanced_prompt_receipt(
        &mut self,
        ctx: &AuthorizedEnhancedPromptContext,
        mut input: EnhancedPromptCommitInput,
    ) -> Result<PromptControlAck, PromptControlError> {
        self.prompt_control_authority
            .result_ledger
            .validate_receipt(&input.ack)
            .map_err(|error| prompt_control_ledger_error(error, &ctx.request_id))?;
        self.llm_sidecar
            .consume_player_auth_nonce(ctx.verified.player_id.as_str(), ctx.verified.nonce)
            .map_err(|_message| {
                prompt_control_enhanced_error(
                    "auth_invalid",
                    "prompt control authentication failed",
                    Some(ctx.request_id.clone()),
                    input.operation,
                    input.preview,
                    None,
                    None,
                    PromptControlResultStatus::Blocked,
                )
            })?;
        if self.prompt_control_authority.authority_epoch != ctx.expected_authority_epoch
            || self
                .prompt_control_authority
                .binding_epoch(ctx.agent_id.as_str())
                != ctx.current_binding_epoch
        {
            return Err(prompt_control_result_unknown_error(&ctx.request_id));
        }
        if input.recheck_player_access {
            ensure_agent_player_access_runtime(
                self.world.read_world(),
                &self.llm_sidecar,
                ctx.agent_id.as_str(),
                ctx.player_id.as_str(),
                ctx.public_key.as_deref(),
            )
            .map_err(|_| prompt_control_result_unknown_error(&ctx.request_id))?;
        }
        if input.apply_mutation {
            if let Err(message) = self
                .llm_sidecar
                .apply_prompt_profile_to_driver(&input.candidate)
            {
                let enqueue_error = PromptControlError {
                    code: "prompt_override_enqueue_failed".to_string(),
                    message,
                    request_id: Some(ctx.request_id.clone()),
                    authority_epoch: Some(self.prompt_control_authority.authority_epoch.clone()),
                    operation: Some(input.operation),
                    preview: Some(input.preview),
                    status: Some(PromptControlResultStatus::Blocked),
                    value_visibility: Some(PromptControlValueVisibility::Hidden),
                    agent_id: Some(ctx.agent_id.clone()),
                    player_id: Some(ctx.player_id.clone()),
                    expected_version: Some(ctx.expected_version),
                    current_version: Some(input.current_version),
                    reason_code: Some("prompt_override_enqueue_failed".to_string()),
                    ..PromptControlError::default_legacy()
                };
                let recorded = self.record_enhanced_prompt_control_error(
                    ctx.verified.player_id.as_str(),
                    ctx.verified.nonce,
                    ctx.player_id.as_str(),
                    ctx.request_id.as_str(),
                    input.operation_digest.clone(),
                    enqueue_error,
                    true,
                )?;
                return Err(recorded);
            }
            self.llm_sidecar
                .upsert_prompt_profile(input.candidate.clone());
            self.bind_agent_player_access(
                ctx.agent_id.as_str(),
                ctx.player_id.as_str(),
                ctx.public_key.as_deref(),
            )?;
            self.enqueue_virtual_event(WorldEventKind::AgentPromptUpdated {
                profile: input.candidate,
                operation: input.update_operation,
                applied_fields: input.applied_fields,
                digest: input.digest,
                rolled_back_to_version: input.rolled_back_to_version,
            });
            self.llm_sidecar.request_decision();
        }
        self.prompt_control_authority
            .result_ledger
            .insert(
                self.prompt_control_authority.authority_epoch.as_str(),
                ctx.player_id.as_str(),
                ctx.request_id.as_str(),
                input.operation_digest,
                input.ack.clone(),
            )
            .map_err(|error| prompt_control_ledger_error(error, &ctx.request_id))?;
        self.record_local_prompt_write_feedback(&ctx.verified, &input.ack);
        input.ack.idempotent_replay = false;
        Ok(input.ack)
    }

    #[expect(
        clippy::result_large_err,
        reason = "Prompt-control protocol errors preserve the stable typed error envelope"
    )]
    pub(super) fn handle_enhanced_prompt_rollback(
        &mut self,
        request: PromptControlRollbackRequest,
    ) -> Result<PromptControlAck, PromptControlError> {
        let operation = PromptControlOperation::Rollback;
        let ctx = self.authorize_enhanced_prompt_envelope(
            EnhancedPromptAuthEnvelope {
                operation,
                preview: false,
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
            |auth| verify_prompt_control_rollback_auth_proof(&request, auth),
        )?;
        let identity = normalize_prompt_control_operation_identity(
            "rollback",
            false,
            ctx.agent_id.as_str(),
            ctx.player_id.as_str(),
            request.session_epoch,
            request.binding_epoch,
            Some(ctx.expected_authority_epoch.as_str()),
            request.expected_version,
            &None,
            &None,
            &None,
            Some(request.to_version),
            request.updated_by.as_deref(),
        )
        .map_err(|message| {
            prompt_control_enhanced_error(
                "prompt_control_identity_invalid",
                message.as_str(),
                Some(ctx.request_id.clone()),
                operation,
                false,
                Some(ctx.agent_id.clone()),
                Some(ctx.player_id.clone()),
                PromptControlResultStatus::Rejected,
            )
        })?;
        let operation_digest = prompt_control_operation_digest(&identity);
        if let Some(replayed) = self.lookup_enhanced_prompt_ledger_or_reserve(
            &ctx,
            operation,
            false,
            operation_digest.as_str(),
        )? {
            return Ok(replayed);
        }
        if self.hosted_public_join_mode() {
            self.verify_hosted_prompt_control_rollback_strong_auth(&request)
                .map_err(|error| {
                    prompt_control_enhanced_error(
                        if error.code == "strong_auth_required" {
                            "auth_required"
                        } else {
                            "auth_invalid"
                        },
                        "prompt_control authentication failed",
                        Some(ctx.request_id.clone()),
                        operation,
                        false,
                        None,
                        None,
                        PromptControlResultStatus::Blocked,
                    )
                })?;
        }
        let current = self.load_expected_prompt_profile_or_record_stale(
            &ctx,
            operation,
            false,
            operation_digest.as_str(),
        )?;
        let target = if request.to_version == 0 {
            AgentPromptProfile::for_agent(ctx.agent_id.clone())
        } else {
            let Some(target) =
                self.lookup_prompt_profile_version(ctx.agent_id.as_str(), request.to_version)
            else {
                let target_error = prompt_control_enhanced_error(
                    "target_version_not_found",
                    "prompt control rollback target version was not found",
                    Some(ctx.request_id.clone()),
                    operation,
                    false,
                    Some(ctx.agent_id.clone()),
                    Some(ctx.player_id.clone()),
                    PromptControlResultStatus::Rejected,
                );
                let recorded = self.record_enhanced_prompt_control_error(
                    ctx.verified.player_id.as_str(),
                    ctx.verified.nonce,
                    ctx.player_id.as_str(),
                    ctx.request_id.as_str(),
                    operation_digest.clone(),
                    target_error,
                    false,
                )?;
                return Err(recorded);
            };
            target
        };
        let mut candidate = current.clone();
        candidate.system_prompt_override = target.system_prompt_override;
        candidate.short_term_goal_override = target.short_term_goal_override;
        candidate.long_term_goal_override = target.long_term_goal_override;
        let applied_fields = changed_prompt_fields_runtime(&current, &candidate);
        if applied_fields.is_empty() {
            let noop_error = prompt_control_enhanced_error(
                "rollback_noop",
                "prompt control rollback would not change the current profile",
                Some(ctx.request_id.clone()),
                operation,
                false,
                Some(ctx.agent_id.clone()),
                Some(ctx.player_id.clone()),
                PromptControlResultStatus::Rejected,
            );
            let recorded = self.record_enhanced_prompt_control_error(
                ctx.verified.player_id.as_str(),
                ctx.verified.nonce,
                ctx.player_id.as_str(),
                ctx.request_id.as_str(),
                operation_digest.clone(),
                noop_error,
                false,
            )?;
            return Err(recorded);
        }
        candidate.version = current.version.saturating_add(1);
        candidate.updated_at_tick = self.world.state().time;
        candidate.updated_by = ctx.player_id.clone();
        let digest = prompt_profile_digest_runtime(&candidate);
        let ack = PromptControlAck {
            request_id: Some(ctx.request_id.clone()),
            authority_epoch: Some(self.prompt_control_authority.authority_epoch.clone()),
            agent_id: ctx.agent_id.clone(),
            operation,
            preview: false,
            status: Some(PromptControlResultStatus::Applied),
            player_id: Some(ctx.player_id.clone()),
            session_epoch: request.session_epoch,
            binding_epoch: request.binding_epoch,
            expected_version: Some(ctx.expected_version),
            version: candidate.version,
            updated_at_tick: candidate.updated_at_tick,
            applied_fields: applied_fields.clone(),
            digest: digest.clone(),
            value_visibility: Some(PromptControlValueVisibility::LatestAllowed),
            applied_scope: Some(PromptControlApplicationScope::RuntimeInstance),
            persistence_scope: Some(PromptControlApplicationScope::None),
            sync_scope: Some(PromptControlApplicationScope::None),
            reason_code: Some("rolled_back".to_string()),
            next_step: Some("continue_runtime".to_string()),
            operation_digest: Some(operation_digest.clone()),
            idempotent_replay: false,
            mutation_count: Some(1),
            rolled_back_to_version: Some(request.to_version),
        };
        self.commit_enhanced_prompt_receipt(
            &ctx,
            EnhancedPromptCommitInput {
                operation,
                preview: false,
                update_operation: PromptUpdateOperation::Rollback,
                rolled_back_to_version: Some(request.to_version),
                recheck_player_access: false,
                apply_mutation: true,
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
