//! Hosted grants shared by legacy Preview and the negotiated Prompt protocol.
use super::*;
use crate::viewer::{
    HostedStrongAuthGrant, verify_hosted_prompt_control_apply_strong_auth_grant,
    verify_hosted_prompt_control_rollback_strong_auth_grant,
};

impl ViewerRuntimeLiveServer {
    #[expect(
        clippy::result_large_err,
        reason = "Prompt-control protocol errors preserve the stable typed error envelope"
    )]
    pub(super) fn verify_hosted_prompt_control_apply_strong_auth(
        &self,
        intent: PromptControlAuthIntent,
        request: &PromptControlApplyRequest,
    ) -> Result<(), PromptControlError> {
        self.verify_hosted_prompt_control_grant(
            &request.agent_id,
            request.strong_auth_grant.as_ref(),
            "prompt_control requires hosted strong auth grant on hosted_public_join",
            |grant, signer, now| {
                verify_hosted_prompt_control_apply_strong_auth_grant(
                    intent, request, grant, signer, now,
                )
            },
        )
    }

    #[expect(
        clippy::result_large_err,
        reason = "Prompt-control protocol errors preserve the stable typed error envelope"
    )]
    pub(super) fn verify_hosted_prompt_control_rollback_strong_auth(
        &self,
        request: &PromptControlRollbackRequest,
    ) -> Result<(), PromptControlError> {
        self.verify_hosted_prompt_control_grant(
            &request.agent_id,
            request.strong_auth_grant.as_ref(),
            "prompt_control rollback requires hosted strong auth grant on hosted_public_join",
            |grant, signer, now| {
                verify_hosted_prompt_control_rollback_strong_auth_grant(request, grant, signer, now)
            },
        )
    }

    #[expect(
        clippy::result_large_err,
        reason = "Prompt-control protocol errors preserve the stable typed error envelope"
    )]
    fn verify_hosted_prompt_control_grant(
        &self,
        agent_id: &str,
        grant: Option<&HostedStrongAuthGrant>,
        missing_grant_message: &str,
        verify: impl FnOnce(&HostedStrongAuthGrant, &str, u64) -> Result<(), String>,
    ) -> Result<(), PromptControlError> {
        let Some(grant) = grant else {
            return Err(self.hosted_prompt_control_strong_auth_error(
                "strong_auth_required",
                agent_id,
                missing_grant_message,
            ));
        };
        let signer_public_key =
            hosted_strong_auth_grant_public_key_from_env().map_err(|message| {
                self.hosted_prompt_control_strong_auth_error(
                    "strong_auth_required",
                    agent_id,
                    &message,
                )
            })?;
        verify(grant, &signer_public_key, hosted_strong_auth_now_unix_ms()).map_err(|message| {
            self.hosted_prompt_control_strong_auth_error(
                "strong_auth_grant_invalid",
                agent_id,
                &message,
            )
        })
    }

    fn hosted_prompt_control_strong_auth_error(
        &self,
        code: &str,
        agent_id: &str,
        message: &str,
    ) -> PromptControlError {
        PromptControlError {
            code: code.to_string(),
            message: message.to_string(),
            agent_id: Some(agent_id.to_string()),
            current_version: self.current_prompt_version(agent_id),
            ..PromptControlError::default_legacy()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::viewer::sign_hosted_prompt_control_strong_auth_grant;
    use ed25519_dalek::SigningKey;
    use oasis7_hosted_access::process_env;

    #[test]
    fn shared_hosted_prompt_grants_preserve_operation_binding() {
        let _env = process_env::lock_process_env();
        let key_env = HOSTED_STRONG_AUTH_GRANT_PUBLIC_KEY_ENV;
        let previous = std::env::var_os(key_env);
        let signer = SigningKey::from_bytes(&[87; 32]);
        let signer_public = hex::encode(signer.verifying_key().to_bytes());
        let signer_private = hex::encode(signer.to_bytes());
        let player_key = hex::encode(SigningKey::from_bytes(&[88; 32]).verifying_key().to_bytes());
        let agent = "agent-0";
        let player = "fixture-player";
        let server = ViewerRuntimeLiveServer::new(ViewerRuntimeLiveServerConfig::new(
            WorldScenario::Minimal,
        ))
        .unwrap();

        let mut apply = PromptControlApplyRequest {
            agent_id: agent.into(),
            player_id: player.into(),
            public_key: Some(player_key.clone()),
            ..Default::default()
        };
        let mut rollback = PromptControlRollbackRequest {
            agent_id: agent.into(),
            player_id: player.into(),
            public_key: Some(player_key.clone()),
            ..Default::default()
        };
        let missing = server
            .verify_hosted_prompt_control_rollback_strong_auth(&rollback)
            .unwrap_err();
        assert_eq!(missing.code, "strong_auth_required");
        assert_eq!(missing.agent_id.as_deref(), Some(agent));
        assert_eq!(
            missing.message,
            "prompt_control rollback requires hosted strong auth grant on hosted_public_join"
        );

        let now = hosted_strong_auth_now_unix_ms();
        let grant = |operation| {
            sign_hosted_prompt_control_strong_auth_grant(
                operation,
                player,
                &player_key,
                agent,
                now.saturating_sub(1_000),
                now.saturating_add(60_000),
                &signer_public,
                &signer_private,
            )
            .unwrap()
        };
        apply.strong_auth_grant = Some(grant("prompt_control_preview"));
        rollback.strong_auth_grant = Some(grant("prompt_control_rollback"));
        // SAFETY: The global test process environment lock is held through restoration.
        unsafe { process_env::set_var(key_env, &signer_public) };
        let preview = server.verify_hosted_prompt_control_apply_strong_auth(
            PromptControlAuthIntent::Preview,
            &apply,
        );
        let wrong_intent = server
            .verify_hosted_prompt_control_apply_strong_auth(PromptControlAuthIntent::Apply, &apply);
        let valid_rollback = server.verify_hosted_prompt_control_rollback_strong_auth(&rollback);
        rollback.strong_auth_grant = apply.strong_auth_grant;
        let wrong_rollback = server.verify_hosted_prompt_control_rollback_strong_auth(&rollback);
        // SAFETY: The global test process environment lock is still held.
        unsafe {
            match previous {
                Some(value) => process_env::set_var(key_env, value),
                None => process_env::remove_var(key_env),
            }
        }
        preview.unwrap();
        valid_rollback.unwrap();
        for result in [wrong_intent, wrong_rollback] {
            let error = result.unwrap_err();
            assert_eq!(error.code, "strong_auth_grant_invalid");
            assert_eq!(error.agent_id.as_deref(), Some(agent));
        }
    }
}
