//! Native service preflight shared by the Viewer and Launcher bridge.
use oasis7_game_client::read_projection::WorldReadProjectionV1;
use oasis7_game_client::remote_world_service::{
    RemoteWorldServiceReader, WorldServiceAgentSignerConfig, WorldServiceClientConfig,
};

pub type GameReader = RemoteWorldServiceReader<WorldReadProjectionV1>;

pub struct Service {
    pub config: WorldServiceClientConfig,
    pub agent_signer: Option<WorldServiceAgentSignerConfig>,
    pub game_reader: Option<GameReader>,
}

#[derive(Default)]
pub struct ServiceOptions {
    pub launcher_bridge: bool,
    pub allow_debug_scenario: bool,
    pub generated_world: bool,
    pub seeded_debug: bool,
    pub game_api_read: bool,
}

impl ServiceOptions {
    pub fn load(&self) -> Result<Option<Service>, String> {
        let service = WorldServiceClientConfig::from_env()?;
        if self.launcher_bridge {
            validate_endpoint(service.as_ref().map(|config| config.endpoint.as_str()))?;
        }
        self.configure(service, WorldServiceAgentSignerConfig::from_env()?)
    }

    pub(super) fn configure(
        &self,
        service: Option<WorldServiceClientConfig>,
        agent_signer: Option<WorldServiceAgentSignerConfig>,
    ) -> Result<Option<Service>, String> {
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
            if !self.allow_debug_scenario {
                return Err("formal Viewer requires authenticated world service configuration; isolated offline diagnostics require --allow-debug-scenario".into());
            }
            if self.game_api_read {
                return Err(
                    "--game-api-read requires authenticated World Service configuration".into(),
                );
            }
            return Ok(None);
        };
        if self.generated_world {
            return Err(
                "world service cannot be combined with a local generated world directory".into(),
            );
        }
        // Validate even without Game API reads. Keep the reader only for that opt-in
        // listener. The live host builds its own verifier from the same settings.
        let reader = GameReader::new(service.clone())
            .map_err(|error| format!("invalid world service configuration: {error}"))?;
        if self.seeded_debug {
            return Err("seeded debug scenarios require isolated offline mode".into());
        }
        Ok(Some(Service {
            config: service,
            agent_signer,
            game_reader: self.game_api_read.then_some(reader),
        }))
    }
}

pub(super) fn parse_socket_addr(raw: &str, label: &str) -> Result<std::net::SocketAddr, String> {
    raw.parse::<std::net::SocketAddr>()
        .map_err(|_| format!("{label} must be in <host:port> format"))
}

pub(super) fn loopback(value: &str, label: &str) -> Result<(), String> {
    let address = parse_socket_addr(value, label)?;
    if !address.ip().is_loopback() || address.port() == 0 {
        return Err(format!("{label} requires a loopback IP and a nonzero port"));
    }
    Ok(())
}

fn validate_endpoint(endpoint: Option<&str>) -> Result<(), String> {
    let endpoint =
        endpoint.ok_or("viewer bridge requires authenticated World Service configuration")?;
    let address = endpoint
        .strip_prefix("http://")
        .or_else(|| endpoint.strip_prefix("https://"))
        .ok_or("viewer bridge requires a local HTTP or HTTPS origin")?;
    loopback(address, "World Service origin")
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::time::Duration;

    pub(crate) fn service() -> WorldServiceClientConfig {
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
    fn launcher_viewer_requires_exact_loopback_origin() {
        assert!(validate_endpoint(Some("http://127.0.0.1:8012")).is_ok());
        assert!(validate_endpoint(Some("https://[::1]:8012")).is_ok());
        for endpoint in [
            None,
            Some("http://127.0.0.1:0"),
            Some("http://127.0.0.1:8012/a"),
            Some("http://127.0.0.1:8012@192.0.2.1"),
            Some("http://192.0.2.1:8012"),
            Some("http://localhost:8012"),
        ] {
            assert!(
                validate_endpoint(endpoint).is_err(),
                "accepted {endpoint:?}"
            );
        }
    }

    #[test]
    fn optional_game_reader_uses_exact_viewer_settings_and_preserves_bridge_restrictions() {
        use oasis7_game_client::viewer_web_bridge::{ViewerWebBridge, ViewerWebBridgeConfig};
        let build = |config| {
            ServiceOptions {
                game_api_read: true,
                ..Default::default()
            }
            .configure(Some(config), None)
            .unwrap()
            .unwrap()
        };
        let service_start = build(service());
        let reader = service_start
            .game_reader
            .expect("explicitly enabled Game API");
        assert_eq!(reader.config(), &service_start.config);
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
        let public_reader = build(public).game_reader;
        assert!(
            bridge("127.0.0.1:5011")
                .with_game_read_api(public_reader.unwrap())
                .is_err()
        );
    }

    #[test]
    fn game_reader_requires_service_and_invalid_credentials_fail_before_host_start() {
        let mut options = ServiceOptions {
            allow_debug_scenario: true,
            game_api_read: true,
            ..Default::default()
        };
        assert!(
            matches!(options.configure(None, None), Err(error) if error == "--game-api-read requires authenticated World Service configuration")
        );
        for enabled in [false, true] {
            options.game_api_read = enabled;
            let mut invalid = service();
            invalid.read_private_key_hex = "invalid".into();
            assert!(
                matches!(options.configure(Some(invalid), None), Err(error) if error.starts_with("invalid world service configuration:"))
            );
            let bad_signer = WorldServiceAgentSignerConfig {
                private_key_hex: "invalid".into(),
                delegation_generation: 1,
            };
            assert!(
                options
                    .configure(Some(service()), Some(bad_signer))
                    .is_err()
            );
            assert!(
                options
                    .configure(
                        Some(service()),
                        Some(WorldServiceAgentSignerConfig {
                            private_key_hex: hex::encode([8; 32]),
                            delegation_generation: 0,
                        })
                    )
                    .is_err()
            );
        }
    }

    #[test]
    fn formal_missing_invalid_or_local_world_configuration_fails_closed() {
        let formal = ServiceOptions::default();
        assert!(formal.configure(None, None).is_err());
        let mut invalid = service();
        invalid.trusted_service_public_key = "not-a-key".into();
        assert!(formal.configure(Some(invalid), None).is_err());
        let mut offline = ServiceOptions {
            allow_debug_scenario: true,
            ..Default::default()
        };
        assert!(offline.configure(None, None).unwrap().is_none());
        let signer = WorldServiceAgentSignerConfig {
            private_key_hex: hex::encode([8; 32]),
            delegation_generation: 1,
        };
        assert!(offline.configure(None, Some(signer)).is_err());
        offline.generated_world = true;
        assert!(offline.configure(None, None).unwrap().is_none());
        assert!(offline.configure(Some(service()), None).is_err());
        offline.generated_world = false;
        offline.seeded_debug = true;
        assert!(offline.configure(None, None).unwrap().is_none());
        assert!(offline.configure(Some(service()), None).is_err());
    }
}
