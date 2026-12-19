use super::CliOptions;
use oasis7_game_client::read_projection::WorldReadProjectionV1;
use oasis7_game_client::remote_world_service::{
    RemoteWorldServiceReader, WorldServiceAgentSignerConfig, WorldServiceClientConfig,
};
use oasis7_legacy_viewer_host::viewer::ViewerRuntimeLiveServerConfig;

pub(super) type GameReader = RemoteWorldServiceReader<WorldReadProjectionV1>;

pub(super) fn configure(
    mut config: ViewerRuntimeLiveServerConfig,
    options: &CliOptions,
    service: Option<WorldServiceClientConfig>,
    agent_signer: Option<WorldServiceAgentSignerConfig>,
) -> Result<(ViewerRuntimeLiveServerConfig, Option<GameReader>), String> {
    if let Some(signer) = &agent_signer {
        if signer.delegation_generation == 0 {
            return Err("Agent delegation generation must be nonzero".into());
        }
        oasis7_client_api::world_service::sign_read_request(
            "agent-configuration",
            (),
            &signer.private_key_hex,
        )?;
    }
    let Some(service) = service else {
        if agent_signer.is_some() {
            return Err("Agent signer requires a world service connection".into());
        }
        if !options.allow_debug_scenario {
            return Err("formal Viewer requires authenticated world service configuration; isolated offline diagnostics require --allow-debug-scenario".into());
        }
        if options.game_api_read {
            return Err(
                "--game-api-read requires authenticated World Service configuration".into(),
            );
        }
        return Ok((config, None));
    };
    if config.generated_world_dir.is_some() {
        return Err(
            "world service cannot be combined with a local generated world directory".into(),
        );
    }
    // Validate even without Game API reads. Keep the reader only for that opt-in
    // listener. The live host builds its own verifier from the same settings.
    let reader = GameReader::new(service.clone())
        .map_err(|error| format!("invalid world service configuration: {error}"))?;
    // The expected service identity is the only Agent world identity in this lane.
    // Actual remote identity still must authenticate against it on every read.
    config.world_id = service.expected_world.world_id.clone();
    config.world_service = Some(service);
    config.world_service_agent_signer = agent_signer;
    Ok((config, options.game_api_read.then_some(reader)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_simulator::WorldScenario;
    use std::time::Duration;

    fn offline() -> CliOptions {
        CliOptions {
            allow_debug_scenario: true,
            ..CliOptions::default()
        }
    }

    fn service() -> WorldServiceClientConfig {
        let key = ed25519_dalek::SigningKey::from_bytes(&[9; 32]);
        WorldServiceClientConfig {
            formal_read_trust: None,
            endpoint: "http://127.0.0.1:5999".into(),
            trusted_service_public_key: hex::encode(key.verifying_key().to_bytes()),
            expected_world: oasis7_client_api::world_service::WorldIdentity {
                world_id: "canonical-world".into(),
                genesis_digest: "genesis".into(),
            },
            scope_id: "agent:agent-a".into(),
            read_private_key_hex: hex::encode([7; 32]),
            timeout: Duration::from_secs(1),
            max_response_bytes: 4096,
        }
    }

    #[test]
    fn service_identity_and_separate_agent_signer_are_assembled_without_node_configuration() {
        let signer = WorldServiceAgentSignerConfig {
            private_key_hex: hex::encode([8; 32]),
            delegation_generation: 2,
        };
        let (config, reader) = configure(
            ViewerRuntimeLiveServerConfig::formal_release_default(),
            &CliOptions::default(),
            Some(service()),
            Some(signer),
        )
        .unwrap();
        assert!(reader.is_none());
        assert_eq!(config.world_id, "canonical-world");
        assert!(config.generated_world_dir.is_none());
        assert_ne!(
            config.world_service.as_ref().unwrap().read_private_key_hex,
            config
                .world_service_agent_signer
                .as_ref()
                .unwrap()
                .private_key_hex
        );
        assert_eq!(
            config
                .world_service_agent_signer
                .unwrap()
                .delegation_generation,
            2
        );
    }

    #[test]
    fn optional_game_reader_uses_exact_viewer_settings_and_preserves_bridge_restrictions() {
        use oasis7_game_client::viewer_web_bridge::{ViewerWebBridge, ViewerWebBridgeConfig};
        let options = CliOptions {
            game_api_read: true,
            ..CliOptions::default()
        };
        let build = |service| {
            configure(
                ViewerRuntimeLiveServerConfig::formal_release_default(),
                &options,
                Some(service),
                None,
            )
        };
        let (config, reader) = build(service()).unwrap();
        let reader = reader.expect("explicitly enabled Game API");
        assert_eq!(Some(reader.config()), config.world_service.as_ref());
        assert_eq!(
            reader.read_authority().unwrap(),
            service().read_authority().unwrap()
        );
        let bridge =
            |bind: &str| ViewerWebBridge::new(ViewerWebBridgeConfig::new(bind, "127.0.0.1:5023"));
        assert!(
            bridge("0.0.0.0:5011")
                .with_game_read_api(reader.clone())
                .is_err()
        );
        assert!(bridge("127.0.0.1:5011").with_game_read_api(reader).is_ok());
        let mut public = service();
        public.scope_id = "public".into();
        let (_, public_reader) = build(public).unwrap();
        assert!(
            bridge("127.0.0.1:5011")
                .with_game_read_api(public_reader.unwrap())
                .is_err()
        );
    }

    #[test]
    fn game_reader_requires_service_and_invalid_credentials_fail_before_host_start() {
        let mut options = offline();
        options.game_api_read = true;
        let base = ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal);
        assert!(
            matches!(configure(base.clone(), &options, None, None), Err(error) if error == "--game-api-read requires authenticated World Service configuration")
        );
        for enabled in [false, true] {
            options.game_api_read = enabled;
            let mut invalid = service();
            invalid.read_private_key_hex = "invalid".into();
            assert!(
                matches!(configure(base.clone(), &options, Some(invalid), None), Err(error) if error.starts_with("invalid world service configuration:"))
            );
            let bad_signer = WorldServiceAgentSignerConfig {
                private_key_hex: "invalid".into(),
                delegation_generation: 1,
            };
            assert!(configure(base.clone(), &options, Some(service()), Some(bad_signer)).is_err());
        }
    }

    #[test]
    fn service_rejects_bootstrap_authority_before_reading_the_path() {
        let (config, _) = configure(
            ViewerRuntimeLiveServerConfig::formal_release_default(),
            &CliOptions::default(),
            Some(service()),
            None,
        )
        .expect("configured service Viewer");
        let config = super::super::load_provider_bootstrap_authorities(config, &[])
            .expect("a service Viewer without local authority may start");
        let path = super::super::tests::unique_test_dir("service-bootstrap-rejected")
            .join("missing-provider-authority.json");
        assert!(!path.exists());

        let error =
            super::super::load_provider_bootstrap_authorities(config, std::slice::from_ref(&path))
                .expect_err("service configuration must refuse local bootstrap");
        assert_eq!(
            error,
            "--provider-bootstrap-authority requires isolated offline Viewer mode"
        );
        assert!(!path.exists());
    }

    #[test]
    fn isolated_offline_viewer_still_loads_provider_bootstrap_authority() {
        let mut world = oasis7_runtime::World::new();
        world
            .bind_cognition_runtime("offline-world", "main", 0, None, "pending", 0)
            .unwrap();
        world.submit_action(oasis7_runtime::Action::RegisterAgent {
            agent_id: "agent-a".into(),
            pos: oasis7_simulator::GeoPos::new(0, 0, 0),
        });
        world.step().unwrap();
        world
            .install_test_provider_capability_fixture_without_cognition_balance("agent-a")
            .unwrap();
        let authority = world
            .test_provider_backed_bootstrap_authority("agent-a", "offline-provision", "fixture", 1)
            .unwrap();
        let dir = super::super::tests::unique_test_dir("offline-bootstrap-authority");
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("provider-authority.json");
        std::fs::write(&path, serde_json::to_vec(&authority).unwrap()).unwrap();

        let (config, _) = configure(
            ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal),
            &offline(),
            None,
            None,
        )
        .expect("configured offline Viewer");
        let config = super::super::load_provider_bootstrap_authorities(config, &[path])
            .expect("offline bootstrap authority must still be read and decoded");
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(config.provider_backed_bootstrap_authorities, [authority]);
    }

    #[test]
    fn formal_missing_invalid_or_local_world_configuration_fails_closed() {
        assert!(
            configure(
                ViewerRuntimeLiveServerConfig::formal_release_default(),
                &CliOptions::default(),
                None,
                None
            )
            .is_err()
        );
        let mut invalid = service();
        invalid.trusted_service_public_key = "not-a-key".into();
        assert!(
            configure(
                ViewerRuntimeLiveServerConfig::formal_release_default(),
                &CliOptions::default(),
                Some(invalid),
                None
            )
            .is_err()
        );
        let mut local = ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal);
        local.generated_world_dir = Some("local-world".into());
        assert!(configure(local, &offline(), Some(service()), None).is_err());
        assert!(
            configure(
                ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal),
                &offline(),
                None,
                None
            )
            .is_ok()
        );
        assert!(
            configure(
                ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal),
                &offline(),
                None,
                Some(WorldServiceAgentSignerConfig {
                    private_key_hex: hex::encode([8; 32]),
                    delegation_generation: 1
                })
            )
            .is_err()
        );
    }
}
