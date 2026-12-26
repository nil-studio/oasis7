use super::*;

pub(super) fn build_session_command(
    path: &Path,
    options: &CliOptions,
    parent_has_llm_timeout_ms: bool,
    repo_has_node_config_file: bool,
) -> Command {
    let mut command = Command::new(path);
    command.arg("--supervised");
    command
        .arg("--bind")
        .arg(options.live_bind.as_str())
        .arg("--web-bind")
        .arg(options.web_bind.as_str())
        .arg("--deployment-mode")
        .arg(viewer_deployment_mode_from_options(options).as_str())
        .arg("--major-world-event-visibility")
        .arg(major_world_event_visibility_as_str(
            options.major_world_event_visibility,
        ));
    if !options.provider_lineage_store.trim().is_empty() {
        command
            .arg("--provider-lineage-store")
            .arg(options.provider_lineage_store.as_str());
    }
    command.env_remove("OASIS7_HOSTED_AUTHORIZATION_ISSUER_PRIVATE_KEY");
    command.env_remove("OASIS7_HOSTED_IDENTITY_SESSION_KEY");
    command.env_remove("OASIS7_HOSTED_IDENTITY_EMAIL_KEY");
    command.env_remove("OASIS7_HOSTED_LOGIN_SMTP_PASSWORD");
    command.env_remove("OASIS7_HOSTED_PARTICIPANT_ISSUER_PRIVATE_KEY");
    command.env_remove("OASIS7_HOSTED_PARTICIPANT_FIRST_OWNER_PRIVATE_KEY");
    command.env_remove("OASIS7_HOSTED_STRONG_AUTH_PRIVATE_KEY");
    command.env_remove("OASIS7_CUSTODY_NATIVE_ADAPTER_SECRET");
    command.env_remove("OASIS7_CUSTODY_REVOCATION_ACK_SECRET");
    command.env_remove("OASIS7_CUSTODY_REVOCATION_POLL_SECRET");
    command.env_remove("OASIS7_HOSTED_ACCOUNT_TABLESTORE_STS_TOKEN");
    command.env_remove("OASIS7_LOG_DOWNLOAD_TOKEN");
    command.env_remove("OASIS7_HOSTED_ACCOUNT_TABLESTORE_AK_SECRET");
    command.env_remove(oasis7_client_api::viewer_auth::HOSTED_REGISTRATION_ISSUER_PRIVATE_KEY_ENV);
    command.env_remove(ops_log_download::LOG_DOWNLOAD_TOKEN_SHA256_ENV);
    if viewer_deployment_mode_from_options(options) == DeploymentMode::HostedPublicJoin {
        if super::hosted_identity::identity_v2_effectively_enabled_in_env().unwrap_or(true) {
            command.env(
                oasis7_client_api::viewer_auth::HOSTED_IDENTITY_V2_ENABLED_ENV,
                "1",
            );
            if let Ok(private) = std::env::var("OASIS7_HOSTED_AUTHORIZATION_ISSUER_PRIVATE_KEY")
                && let Ok(public) =
                    oasis7_client_api::viewer_auth::derive_hosted_registration_issuer_public_key(
                        &private,
                    )
            {
                command.env(
                    oasis7_client_api::viewer_auth::HOSTED_AUTHORIZATION_ISSUER_PUBLIC_KEY_ENV,
                    public,
                );
            }
            if let (Ok(service), Ok(environment)) = (
                std::env::var("OASIS7_HOSTED_IDENTITY_SERVICE_ID"),
                std::env::var("OASIS7_HOSTED_IDENTITY_ENVIRONMENT"),
            ) {
                command.env(
                    "OASIS7_HOSTED_IDENTITY_NAMESPACE",
                    format!("{}:{}:{}", service.len(), service, environment),
                );
            }
        }
        if let Ok(issuer_private_key) = std::env::var(
            oasis7_client_api::viewer_auth::HOSTED_REGISTRATION_ISSUER_PRIVATE_KEY_ENV,
        ) && let Ok(issuer_public_key) =
            oasis7_client_api::viewer_auth::derive_hosted_registration_issuer_public_key(
                issuer_private_key.as_str(),
            )
        {
            command.env(
                oasis7_client_api::viewer_auth::HOSTED_REGISTRATION_ISSUER_PUBLIC_KEY_ENV,
                issuer_public_key,
            );
        }
    }
    if options.game_api_read {
        command.arg("--game-api-read");
    }
    if options.auto_play {
        command.arg("--auto-play");
    } else {
        command.arg("--no-auto-play");
    }
    if options.with_llm {
        command.arg("--llm");
        if oasis7_client_api::viewer_protocol::runtime_agent_chat_echo_enabled_from_env() {
            command.arg("--agent-chat-echo");
        }
        apply_viewer_live_env_overrides(
            &mut command,
            options,
            parent_has_llm_timeout_ms,
            repo_has_node_config_file,
        );
    } else {
        command.arg("--no-llm");
    }
    command
}

pub(super) fn apply_viewer_live_env_overrides(
    command: &mut Command,
    options: &CliOptions,
    parent_has_llm_timeout_ms: bool,
    repo_has_node_config_file: bool,
) {
    for env_name in [
        VIEWER_AGENT_DECISION_SOURCE_ENV,
        VIEWER_AGENT_PROVIDER_BACKEND_ENV,
        VIEWER_AGENT_PROVIDER_CONTRACT_ENV,
        VIEWER_AGENT_PROVIDER_TRANSPORT_ENV,
        VIEWER_AGENT_PROVIDER_URL_ENV,
        VIEWER_AGENT_PROVIDER_AUTH_TOKEN_ENV,
        VIEWER_AGENT_PROVIDER_CONNECT_TIMEOUT_MS_ENV,
        VIEWER_AGENT_PROVIDER_DECISION_TIMEOUT_MS_ENV,
        VIEWER_AGENT_PROVIDER_PROFILE_ENV,
        VIEWER_AGENT_EXECUTION_LANE_ENV,
        VIEWER_AGENT_PROVIDER_MODE_ENV,
    ] {
        command.env_remove(env_name);
    }

    if uses_provider_http_transport(options) {
        command.env(
            VIEWER_AGENT_DECISION_SOURCE_ENV,
            PROVIDER_BACKED_DECISION_SOURCE,
        );
        command.env(
            VIEWER_AGENT_PROVIDER_BACKEND_ENV,
            options.agent_provider_backend.as_str(),
        );
        command.env(
            VIEWER_AGENT_PROVIDER_CONTRACT_ENV,
            WORLDSIM_PROVIDER_CONTRACT,
        );
        command.env(
            VIEWER_AGENT_PROVIDER_TRANSPORT_ENV,
            options.agent_provider_transport.as_str(),
        );
        command.env(
            VIEWER_AGENT_PROVIDER_URL_ENV,
            options.agent_provider_url.as_str(),
        );
        if !options.agent_provider_auth_token.trim().is_empty() {
            command.env(
                VIEWER_AGENT_PROVIDER_AUTH_TOKEN_ENV,
                options.agent_provider_auth_token.as_str(),
            );
        }
        command.env(
            VIEWER_AGENT_PROVIDER_CONNECT_TIMEOUT_MS_ENV,
            options.agent_provider_connect_timeout_ms.to_string(),
        );
        command.env(
            VIEWER_AGENT_PROVIDER_DECISION_TIMEOUT_MS_ENV,
            options.agent_provider_connect_timeout_ms.to_string(),
        );
        command.env(
            VIEWER_AGENT_PROVIDER_PROFILE_ENV,
            options.agent_provider_profile.as_str(),
        );
        command.env(
            VIEWER_AGENT_EXECUTION_LANE_ENV,
            options.agent_execution_lane.as_str(),
        );
        return;
    }

    if !parent_has_llm_timeout_ms && !repo_has_node_config_file {
        command.env(
            LLM_TIMEOUT_MS_ENV,
            DEFAULT_INTERACTIVE_LLM_TIMEOUT_MS.to_string(),
        );
    }
}

#[cfg(test)]
mod service_assembly_tests {
    use super::*;

    #[test]
    fn service_viewer_omits_legacy_node_arguments() {
        let options = CliOptions::default();
        let command = build_session_command(Path::new("viewer"), &options, false, false);
        let args: Vec<_> = command.get_args().collect();
        for flag in [
            "--generated-world-dir",
            "--chain-status-bind",
            "--chain-execution-world-dir",
            "--node-config",
        ] {
            assert!(!args.iter().any(|arg| *arg == flag));
        }
        for key in [
            "OASIS7_WORLD_SERVICE_ENDPOINT",
            "OASIS7_WORLD_SERVICE_PUBLIC_KEY",
            "OASIS7_WORLD_SERVICE_WORLD_ID",
            "OASIS7_WORLD_SERVICE_GENESIS_DIGEST",
            "OASIS7_WORLD_SERVICE_SCOPE",
            "OASIS7_WORLD_SERVICE_TIMEOUT_MS",
            "OASIS7_WORLD_SERVICE_READ_PRIVATE_KEY",
            "OASIS7_WORLD_SERVICE_AGENT_PRIVATE_KEY",
            "OASIS7_WORLD_SERVICE_AGENT_DELEGATION_GENERATION",
        ] {
            assert!(
                !command
                    .get_envs()
                    .any(|(name, value)| name == key && value.is_none()),
                "service identity must remain inherited: {key}"
            );
        }
    }

    #[test]
    fn session_command_requires_supervision_without_node_arguments() {
        let options = CliOptions {
            generated_world_dir: "offline-generated-world".into(),
            ..CliOptions::default()
        };
        let command = build_session_command(Path::new("viewer"), &options, false, false);
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(
            args.first().copied(),
            Some(std::ffi::OsStr::new("--supervised"))
        );
        assert!(!args.iter().any(|arg| *arg == "--generated-world-dir"));
        for key in [
            "OASIS7_HOSTED_PARTICIPANT_ISSUER_PRIVATE_KEY",
            "OASIS7_HOSTED_PARTICIPANT_FIRST_OWNER_PRIVATE_KEY",
            "OASIS7_CUSTODY_NATIVE_ADAPTER_SECRET",
            "OASIS7_CUSTODY_REVOCATION_ACK_SECRET",
            "OASIS7_CUSTODY_REVOCATION_POLL_SECRET",
            "OASIS7_HOSTED_ACCOUNT_TABLESTORE_STS_TOKEN",
            "OASIS7_LOG_DOWNLOAD_TOKEN",
            "OASIS7_HOSTED_ACCOUNT_TABLESTORE_AK_SECRET",
        ] {
            assert!(command.get_envs().any(|(k, v)| k == key && v.is_none()));
        }
        assert!(!args.iter().any(|arg| *arg == "--chain-status-bind"));
    }
}
