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
                "{label}=hosted_public_join requires the hosted-custody feature"
            )),
            _ => Err(format!(
                "{label} must be one of: trusted_local_only|hosted_public_join"
            )),
        }
    }

    pub fn parse_user_facing(raw: &str, label: &str) -> Result<Self, String> {
        match raw.trim() {
            "trusted_local_only" => Ok(Self::TrustedLocalOnly),
            "hosted_public_join" => Err(format!(
                "{label}=hosted_public_join requires the hosted-custody feature"
            )),
            _ => Err(format!(
                "{label} must be trusted_local_only (hosted-custody feature is disabled)"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::TrustedLocalOnly => "trusted_local_only",
            Self::HostedPublicJoin => "hosted_public_join",
        }
    }

    pub fn browser_signer_bootstrap_mode(self) -> &'static str {
        match self {
            Self::TrustedLocalOnly => "trusted_local_bootstrap_allowed",
            Self::HostedPublicJoin => "disabled_for_public_player_plane",
        }
    }

    pub fn allows_local_chain_runtime(self) -> bool {
        matches!(self, Self::TrustedLocalOnly)
    }

    pub fn local_chain_runtime_mode(self) -> &'static str {
        match self {
            Self::TrustedLocalOnly => "launcher_managed_local_runtime_allowed",
            Self::HostedPublicJoin => "blocked_for_public_player_plane",
        }
    }

    pub fn node_admission_mode(self) -> &'static str {
        match self {
            Self::TrustedLocalOnly => "trusted_local_preview_only",
            Self::HostedPublicJoin => "operator_managed_node_onboarding_only",
        }
    }

    pub fn gui_agent_action_surface(self) -> &'static str {
        match self {
            Self::TrustedLocalOnly => "legacy_shared_local_preview",
            Self::HostedPublicJoin => "legacy_private_control_plane_only",
        }
    }

    pub fn hosted_player_access_verdict(self) -> &'static str {
        match self {
            Self::TrustedLocalOnly => "trusted_local_only_preview",
            Self::HostedPublicJoin => "hosted_custody_disabled",
        }
    }

    pub fn requires_loopback_private_control(self) -> bool {
        matches!(self, Self::HostedPublicJoin)
    }

    pub fn disables_browser_signer_bootstrap(self) -> bool {
        matches!(self, Self::HostedPublicJoin)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct HostedAdmissionControlContract {
    pub max_guest_sessions: u64,
    pub max_player_sessions: u64,
    pub issue_rate_limit_per_minute: u64,
    pub world_full_policy: String,
    pub kick_policy: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct HostedActionAccessPolicy {
    pub action_id: String,
    pub required_auth: String,
    pub availability: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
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

#[derive(Debug, Clone, Serialize)]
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
        deployment_mode: mode.as_str().to_string(),
        verdict: mode.hosted_player_access_verdict().to_string(),
        browser_signer_bootstrap: mode.browser_signer_bootstrap_mode().to_string(),
        local_chain_runtime: mode.local_chain_runtime_mode().to_string(),
        node_admission: mode.node_admission_mode().to_string(),
        gui_agent_action_surface: mode.gui_agent_action_surface().to_string(),
        public_state_route: "/api/public/state".to_string(),
        public_endpoints: Vec::new(),
        private_endpoints: Vec::new(),
        session_ladder: Vec::new(),
        action_matrix: Vec::new(),
        admission: HostedAdmissionControlContract {
            max_guest_sessions: 32,
            max_player_sessions: 8,
            issue_rate_limit_per_minute: 60,
            world_full_policy: "reject".to_string(),
            kick_policy: "operator_audit_required".to_string(),
        },
    }
}

pub fn hosted_viewer_access_hint(mode: DeploymentMode) -> HostedViewerAccessHint {
    HostedViewerAccessHint {
        deployment_mode: mode.as_str().to_string(),
        verdict: mode.hosted_player_access_verdict().to_string(),
        browser_signer_bootstrap: mode.browser_signer_bootstrap_mode().to_string(),
        local_chain_runtime: mode.local_chain_runtime_mode().to_string(),
        node_admission: mode.node_admission_mode().to_string(),
        session_ladder: Vec::new(),
        action_matrix: Vec::new(),
    }
}
