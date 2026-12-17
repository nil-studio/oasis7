use super::*;

impl ViewerRuntimeLiveServer {
    #[expect(
        clippy::result_large_err,
        reason = "Prompt-control protocol errors preserve the stable typed error envelope"
    )]
    pub(in crate::viewer::runtime_live) fn handle_legacy_prompt_preview(
        &mut self,
        request: PromptControlApplyRequest,
    ) -> Result<PromptControlAck, PromptControlError> {
        if self.hosted_public_join_mode() {
            self.verify_hosted_prompt_control_apply_strong_auth(
                PromptControlAuthIntent::Preview,
                &request,
            )?;
        }
        let unavailable = if !self.llm_sidecar.is_llm_mode() {
            Some((
                "llm_mode_required",
                "prompt_control requires runtime live server running with --llm",
            ))
        } else if !self.llm_sidecar.supports_prompt_control() {
            Some((
                "agent_provider_prompt_control_unsupported",
                "prompt_control is not yet supported when runtime live uses ProviderBacked(Local HTTP)",
            ))
        } else {
            None
        };
        if let Some((code, message)) = unavailable {
            return Err(PromptControlError {
                code: code.to_string(),
                message: message.to_string(),
                current_version: self.current_prompt_version(&request.agent_id),
                agent_id: Some(request.agent_id),
                ..PromptControlError::default_legacy()
            });
        }

        let player_id =
            normalize_required_player_id(request.player_id.as_str(), request.agent_id.as_str())?;
        let public_key = normalize_optional_public_key(request.public_key.as_deref());
        self.verify_and_consume_prompt_preview_auth(&request)?;
        ensure_agent_player_access_runtime(
            &self.world,
            &self.llm_sidecar,
            request.agent_id.as_str(),
            player_id.as_str(),
            public_key.as_deref(),
        )?;
        let current = self.current_prompt_profile(request.agent_id.as_str())?;
        ensure_expected_prompt_version_runtime(
            request.agent_id.as_str(),
            current.version,
            request.expected_version,
        )?;

        let mut candidate = current.clone();
        apply_prompt_patch_runtime(&mut candidate, &request);
        let applied_fields = changed_prompt_fields_runtime(&current, &candidate);
        let preview_version = if applied_fields.is_empty() {
            current.version
        } else {
            current.version.saturating_add(1)
        };

        Ok(PromptControlAck {
            agent_id: request.agent_id,
            operation: PromptControlOperation::Apply,
            preview: true,
            version: preview_version,
            updated_at_tick: self.world.state().time,
            applied_fields,
            digest: prompt_profile_digest_runtime(&candidate),
            rolled_back_to_version: None,
            ..PromptControlAck::default_legacy()
        })
    }

    #[expect(
        clippy::result_large_err,
        reason = "Prompt-control protocol errors preserve the stable typed error envelope"
    )]
    fn verify_and_consume_prompt_preview_auth(
        &mut self,
        request: &PromptControlApplyRequest,
    ) -> Result<VerifiedPlayerAuth, PromptControlError> {
        let Some(auth) = request.auth.as_ref() else {
            return Err(PromptControlError {
                code: "auth_proof_required".to_string(),
                message: "prompt_control requires auth proof".to_string(),
                agent_id: Some(request.agent_id.clone()),
                current_version: self.current_prompt_version(request.agent_id.as_str()),
                ..PromptControlError::default_legacy()
            });
        };
        let verified =
            verify_prompt_control_apply_auth_proof(PromptControlAuthIntent::Preview, request, auth)
                .map_err(|message| PromptControlError {
                    code: map_auth_verify_error_code(message.as_str()).to_string(),
                    message,
                    agent_id: Some(request.agent_id.clone()),
                    current_version: self.current_prompt_version(request.agent_id.as_str()),
                    ..PromptControlError::default_legacy()
                })?;
        self.session_policy
            .validate_known_session_key(verified.player_id.as_str(), verified.public_key.as_str())
            .map_err(|message| PromptControlError {
                code: map_session_policy_error_code(message.as_str()).to_string(),
                message,
                agent_id: Some(request.agent_id.clone()),
                current_version: self.current_prompt_version(request.agent_id.as_str()),
                ..PromptControlError::default_legacy()
            })?;
        self.llm_sidecar
            .consume_player_auth_nonce(verified.player_id.as_str(), verified.nonce)
            .map_err(|message| PromptControlError {
                code: "auth_nonce_replay".to_string(),
                message,
                agent_id: Some(request.agent_id.clone()),
                current_version: self.current_prompt_version(request.agent_id.as_str()),
                ..PromptControlError::default_legacy()
            })?;
        Ok(verified)
    }
}
