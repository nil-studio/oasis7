// Stub items mirror hosted-custody API surface for --no-default-features --all-targets (#7609).
#![allow(dead_code)]

use serde::Serialize;

pub const DEFAULT_DEPLOYMENT_MODE: &str = "trusted_local_only";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeploymentMode {
    TrustedLocalOnly,
    HostedPublicJoin,
}

impl DeploymentMode {
    pub fn parse(raw: &str, label: &str) -> Result<Self, String> {
        match raw.trim() {
            "trusted_local_only" => Ok(Self::TrustedLocalOnly),
            "hosted_public_join" => Err(format!(
                "{label}=hosted_public_join requires hosted-custody"
            )),
            _ => Err(format!(
                "{label} must be trusted_local_only|hosted_public_join"
            )),
        }
    }

    pub fn parse_user_facing(raw: &str, label: &str) -> Result<Self, String> {
        Self::parse(raw, label)
    }

    pub fn as_str(self) -> &'static str {
        if self == Self::TrustedLocalOnly {
            "trusted_local_only"
        } else {
            "hosted_public_join"
        }
    }

    pub fn browser_signer_bootstrap_mode(self) -> &'static str {
        if self == Self::TrustedLocalOnly {
            "trusted_local_bootstrap_allowed"
        } else {
            "disabled_for_public_player_plane"
        }
    }

    pub fn allows_local_chain_runtime(self) -> bool {
        self == Self::TrustedLocalOnly
    }

    pub fn local_chain_runtime_mode(self) -> &'static str {
        if self == Self::TrustedLocalOnly {
            "launcher_managed_local_runtime_allowed"
        } else {
            "blocked_for_public_player_plane"
        }
    }

    pub fn node_admission_mode(self) -> &'static str {
        if self == Self::TrustedLocalOnly {
            "trusted_local_preview_only"
        } else {
            "operator_managed_node_onboarding_only"
        }
    }

    pub fn gui_agent_action_surface(self) -> &'static str {
        if self == Self::TrustedLocalOnly {
            "legacy_shared_local_preview"
        } else {
            "legacy_private_control_plane_only"
        }
    }

    pub fn hosted_player_access_verdict(self) -> &'static str {
        if self == Self::TrustedLocalOnly {
            "trusted_local_only_preview"
        } else {
            "hosted_custody_disabled"
        }
    }

    pub fn requires_loopback_private_control(self) -> bool {
        self == Self::HostedPublicJoin
    }

    pub fn disables_browser_signer_bootstrap(self) -> bool {
        self == Self::HostedPublicJoin
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct HostedAdmissionControlContract {
    pub max_guest_sessions: u64,
    pub max_player_sessions: u64,
    pub issue_rate_limit_per_minute: u64,
    pub world_full_policy: String,
    pub kick_policy: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct HostedActionAccessPolicy {
    pub action_id: String,
    pub required_auth: String,
    pub availability: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct HostedPlayerAccessContract {
    pub deployment_mode: String,
    pub verdict: String,
    pub browser_signer_bootstrap: String,
    pub local_chain_runtime: String,
    pub node_admission: String,
    pub gui_agent_action_surface: String,
    pub public_state_route: String,
    pub public_endpoints: Vec<String>,
    pub private_endpoints: Vec<String>,
    pub session_ladder: Vec<String>,
    pub action_matrix: Vec<HostedActionAccessPolicy>,
    pub admission: HostedAdmissionControlContract,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct HostedViewerAccessHint {
    pub deployment_mode: String,
    pub verdict: String,
    pub browser_signer_bootstrap: String,
    pub local_chain_runtime: String,
    pub node_admission: String,
    pub session_ladder: Vec<String>,
    pub action_matrix: Vec<HostedActionAccessPolicy>,
}

pub fn hosted_player_access_contract(mode: DeploymentMode) -> HostedPlayerAccessContract {
    HostedPlayerAccessContract {
        deployment_mode: mode.as_str().into(),
        verdict: mode.hosted_player_access_verdict().into(),
        ..Default::default()
    }
}

pub fn hosted_viewer_access_hint(mode: DeploymentMode) -> HostedViewerAccessHint {
    HostedViewerAccessHint {
        deployment_mode: mode.as_str().into(),
        verdict: mode.hosted_player_access_verdict().into(),
        ..Default::default()
    }
}

pub fn hosted_strong_auth_test_env_lock() -> &'static std::sync::Mutex<()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    &LOCK
}

pub mod hosted_test_env {
    pub fn run(_values: &[(&str, &std::ffi::OsStr)]) -> bool {
        false
    }
    pub fn with_issuer(_seed: Option<u8>) -> bool {
        false
    }
}
