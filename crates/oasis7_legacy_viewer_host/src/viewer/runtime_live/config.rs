use std::io;
use std::path::PathBuf;
use std::time::Duration;

use super::{RuntimeWorldError, ViewerLiveDecisionMode, WorldScenario};
use crate::runtime::{MajorWorldEventVisibilityPermission, ProviderBackedBootstrapAuthorityV1};

pub(crate) const DEFAULT_PROMPT_RESULT_CACHE_CAPACITY: usize = 256;
pub(crate) const DEFAULT_PROMPT_RESULT_RECEIPT_MAX_BYTES: usize = 65_536;

#[derive(Debug, Clone)]
pub struct ViewerRuntimeLiveServerConfig {
    /// Finite protocol output limits; oversized responses close that connection.
    pub response_frame_max_bytes: usize,
    pub response_turn_max_bytes: usize,
    pub response_turn_max_frames: usize,
    pub response_write_timeout: Duration,
    pub bind_addr: String,
    pub scenario: Option<WorldScenario>,
    pub world_id: String,
    pub decision_mode: ViewerLiveDecisionMode,
    pub play_step_interval: Duration,
    pub chain_poll_interval: Duration,
    pub auto_play_on_connect: bool,
    pub hosted_public_join_mode: bool,
    /// Logical world endpoint and pinned service trust. Node paths are never
    /// part of this application connection.
    pub world_service: Option<crate::world_service::client::WorldServiceClientConfig>,
    pub world_service_agent_signer:
        Option<crate::world_service::client::WorldServiceAgentSignerConfig>,
    pub agent_chat_echo_enabled: bool,
    /// Explicit operator/session audience decision for Major World Events.
    /// Defaults to Unknown; authentication, control, and Director access do
    /// not implicitly grant event visibility.
    pub major_world_event_visibility: MajorWorldEventVisibilityPermission,
    pub generated_world_dir: Option<PathBuf>,
    /// Optional durable provider lineage path. Generated worlds continue to
    /// default beside their sidecar; formal/synthetic worlds must opt into a
    /// stable operator-owned path explicitly.
    pub provider_lineage_store: Option<PathBuf>,
    /// Runtime-only idempotency ledger capacity. A zero value is invalid.
    pub prompt_result_cache_capacity: usize,
    /// Maximum serialized result receipt size. A zero value is invalid.
    pub prompt_result_receipt_max_bytes: usize,
    /// Explicit, pre-verified ProviderBacked authority bundles. Runtime
    /// derives and validates the payer/economy binding from these records.
    pub provider_backed_bootstrap_authorities: Vec<ProviderBackedBootstrapAuthorityV1>,
    #[cfg(test)]
    pub(crate) test_cognition_runtime_binding: Option<(String, u64, Option<String>, String, u64)>,
}

// #9730. Cargo tracks option_env! in the artifact fingerprint. A Cargo feature
// would also be selected by --all-features in the general-purpose build.
const fn hosted_build(value: Option<&str>) -> bool {
    match value {
        Some(mode) => matches!(mode.as_bytes(), b"hosted"),
        None => false,
    }
}

impl ViewerRuntimeLiveServerConfig {
    /// The hosted ECS binary only accepts authenticated service connections.
    pub const HOSTED_ONLY: bool = !cfg!(any(test, feature = "test_tier_required"))
        && hosted_build(option_env!("OASIS7_ECS_VIEWER_MODE"));

    fn validate_hosted_mode(&self) -> Result<(), String> {
        if self.world_service.is_none() {
            return Err("hosted Viewer requires authenticated world service".into());
        }
        if self.generated_world_dir.is_some() {
            return Err("hosted Viewer cannot use a local world directory".into());
        }
        Ok(())
    }

    // Only use after validate_connection_mode. The fixed branch lets the linker
    // discard local execution without changing the general-purpose Viewer.
    pub(super) fn uses_world_service(&self) -> bool {
        Self::HOSTED_ONLY || self.world_service.is_some()
    }

    pub(super) fn validate_connection_mode(&self) -> Result<(), String> {
        if self.world_service.is_some() && !self.provider_backed_bootstrap_authorities.is_empty() {
            return Err("World Service mode cannot use local Provider bootstrap authority".into());
        }
        if Self::HOSTED_ONLY {
            return self.validate_hosted_mode();
        }
        if self.world_service.is_some() && self.generated_world_dir.is_some() {
            return Err("World Service mode cannot use a generated world directory".into());
        }
        Ok(())
    }

    pub(super) fn validate_response_limits(&self) -> Result<(), String> {
        if self.response_frame_max_bytes == 0
            || self.response_turn_max_bytes < self.response_frame_max_bytes
            || self.response_turn_max_frames == 0
            || self.response_turn_max_bytes > isize::MAX as usize
            || self.response_write_timeout.is_zero()
            || self.response_write_timeout > Duration::from_secs(30)
        {
            return Err("invalid Viewer response limits: nonzero frame/turn/count, turn >= frame, and write timeout <= 30 seconds required".into());
        }
        Ok(())
    }
    /// Fresh service Agent work needs application-owned durable identity.
    /// Read-only construction and reconciliation of issued work do not call this guard.
    pub(super) fn ensure_service_agent_lineage_store(&self) -> Result<(), String> {
        if self.world_service.is_none()
            || !matches!(self.decision_mode, ViewerLiveDecisionMode::Llm)
        {
            return Ok(());
        }
        if self.provider_lineage_store.as_ref().is_some_and(|path| {
            !path.as_os_str().is_empty()
                && path.to_str().is_none_or(|value| !value.trim().is_empty())
        }) {
            return Ok(());
        }
        Err("fresh service Agent admission requires an explicit App-private provider lineage store (--provider-lineage-store); no generated/node directory fallback is allowed".into())
    }

    pub(crate) fn validate_prompt_result_limits(&self) -> Result<(), String> {
        if self.prompt_result_cache_capacity == 0 {
            return Err("prompt result cache capacity must be greater than zero".to_string());
        }
        if self.prompt_result_receipt_max_bytes == 0 {
            return Err("prompt result receipt max bytes must be greater than zero".to_string());
        }
        Ok(())
    }
}

#[derive(Debug)]
pub enum ViewerRuntimeLiveServerError {
    Io(io::Error),
    Serde(String),
    Init(String),
    WorldWriterLock(String),
    Runtime(RuntimeWorldError),
}

impl From<io::Error> for ViewerRuntimeLiveServerError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<RuntimeWorldError> for ViewerRuntimeLiveServerError {
    fn from(err: RuntimeWorldError) -> Self {
        Self::Runtime(err)
    }
}

#[cfg(test)]
mod response_limit_tests {
    use super::*;

    fn fixture_world_service() -> crate::world_service::client::WorldServiceClientConfig {
        crate::world_service::client::WorldServiceClientConfig {
            formal_read_trust: None,
            endpoint: "http://127.0.0.1:1".into(),
            trusted_service_public_key: hex::encode([9; 32]),
            expected_world: oasis7_client_api::world_service::WorldIdentity {
                world_id: "world".into(),
                genesis_digest: "genesis".into(),
            },
            scope_id: "public".into(),
            read_private_key_hex: hex::encode([7; 32]),
            timeout: Duration::from_millis(500),
            max_response_bytes: 4096,
        }
    }

    #[test]
    fn hosted_connection_requires_a_service_and_rejects_local_worlds() {
        let mut config = ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal);
        config.world_service = None;
        assert!(config.validate_hosted_mode().is_err());
        config.world_service = Some(fixture_world_service());
        assert!(config.validate_hosted_mode().is_ok());
        config.generated_world_dir = Some("generated".into());
        assert!(config.validate_hosted_mode().is_err());
        assert!(matches!(
            super::super::ViewerRuntimeLiveServer::new(config),
            Err(ViewerRuntimeLiveServerError::Init(message))
                if message == "World Service mode cannot use a generated world directory"
        ));
    }

    #[test]
    fn runtime_viewer_constructor_rejects_service_with_local_bootstrap_authority() {
        let mut world = crate::runtime::World::new();
        world
            .bind_cognition_runtime("world", "main", 0, None, "pending", 0)
            .unwrap();
        world.submit_action(crate::runtime::Action::RegisterAgent {
            agent_id: "agent-a".into(),
            pos: crate::GeoPos::new(0, 0, 0),
        });
        world.step().unwrap();
        world
            .install_test_provider_capability_fixture_without_cognition_balance("agent-a")
            .unwrap();
        let authority = world
            .test_provider_backed_bootstrap_authority("agent-a", "offline-provision", "fixture", 1)
            .unwrap();

        let mut config = ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal)
            .with_provider_backed_bootstrap_authority(authority);
        assert!(config.validate_connection_mode().is_ok());
        config.world_service = Some(fixture_world_service());
        config.world_service_agent_signer = Some(
            crate::world_service::client::WorldServiceAgentSignerConfig {
                private_key_hex: hex::encode([8; 32]),
                delegation_generation: 1,
            },
        );

        assert!(matches!(
            super::super::ViewerRuntimeLiveServer::new(config),
            Err(ViewerRuntimeLiveServerError::Init(message))
                if message == "World Service mode cannot use local Provider bootstrap authority"
        ));
    }

    #[test]
    fn only_the_explicit_hosted_build_value_enables_specialization() {
        assert!(hosted_build(Some("hosted")));
        for value in [None, Some(""), Some("0"), Some("true"), Some("hosted ")] {
            assert!(!hosted_build(value));
        }
    }

    #[test]
    fn output_limits_reject_unbounded_or_inconsistent_configuration() {
        let valid = ViewerRuntimeLiveServerConfig::formal_release_default();
        assert!(valid.validate_response_limits().is_ok());
        let mut invalid = valid.clone();
        invalid.response_frame_max_bytes = 0;
        assert!(invalid.validate_response_limits().is_err());
        invalid = valid.clone();
        invalid.response_turn_max_bytes = invalid.response_frame_max_bytes - 1;
        assert!(invalid.validate_response_limits().is_err());
        invalid = valid.clone();
        invalid.response_turn_max_frames = 0;
        assert!(invalid.validate_response_limits().is_err());
        invalid = valid.clone();
        invalid.response_write_timeout = Duration::ZERO;
        assert!(invalid.validate_response_limits().is_err());
        invalid = valid;
        invalid.response_write_timeout = Duration::from_secs(31);
        assert!(invalid.validate_response_limits().is_err());
    }
}
