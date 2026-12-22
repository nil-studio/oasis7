use std::fmt;
use std::str::FromStr;

use oasis7_proto::distributed_dht::{PeerDeploymentMode, PeerNodeRole, PeerReachabilityClass};
use oasis7_proto::distributed_net::{NetworkLane, NetworkLaneOperation};

use super::NodeRole;
use crate::NodeError;

macro_rules! impl_trimmed_ascii_enum {
    (
        $(#[$meta:meta])*
        $vis:vis enum $name:ident {
            $($variant:ident => $wire:literal),+ $(,)?
        }
        err = $err_msg:literal
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        $vis enum $name {
            $($variant),+
        }

        impl $name {
            pub fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $wire),+
                }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl FromStr for $name {
            type Err = String;

            fn from_str(raw: &str) -> Result<Self, Self::Err> {
                match raw.trim().to_ascii_lowercase().as_str() {
                    $($wire => Ok(Self::$variant),)+
                    _ => Err($err_msg.to_string()),
                }
            }
        }
    };
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeNetworkPolicy {
    pub deployment_mode: PeerDeploymentMode,
    pub node_role_claim: PeerNodeRole,
}

impl_trimmed_ascii_enum! {
    pub enum NodeUserMode {
        AutoJoin => "auto_join",
        PrivateSafe => "private_safe",
        PublicEntry => "public_entry",
    }
    err = "p2p user mode must be one of: auto_join, private_safe, public_entry"
}

impl_trimmed_ascii_enum! {
    pub enum NodeHolePunchViability {
        Unknown => "unknown",
        Viable => "viable",
        Blocked => "blocked",
    }
    err = "hole punch viability must be one of: unknown, viable, blocked"
}

impl_trimmed_ascii_enum! {
    pub enum NodeAutoNatStatus {
        Unknown => "unknown",
        Public => "public",
        Private => "private",
    }
    err = "autonat status must be one of: unknown, public, private"
}

impl_trimmed_ascii_enum! {
    pub enum NodePublicPortReachability {
        Unknown => "unknown",
        Reachable => "reachable",
        Unreachable => "unreachable",
    }
    err = "public port reachability must be one of: unknown, reachable, unreachable"
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NodeReachabilityAutoDetection {
    pub observed_reachability: Option<PeerReachabilityClass>,
    pub hole_punch_viability: NodeHolePunchViability,
    pub autonat_status: NodeAutoNatStatus,
    pub public_port_reachability: NodePublicPortReachability,
    pub relay_available: bool,
    pub probe_stable: bool,
}

impl Default for NodeReachabilityAutoDetection {
    fn default() -> Self {
        Self {
            observed_reachability: None,
            hole_punch_viability: NodeHolePunchViability::Unknown,
            autonat_status: NodeAutoNatStatus::Unknown,
            public_port_reachability: NodePublicPortReachability::Unknown,
            relay_available: false,
            probe_stable: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeUserModeRecommendation {
    pub requested_user_mode: NodeUserMode,
    pub recommended_user_mode: NodeUserMode,
    pub effective_user_mode: NodeUserMode,
    pub effective_policy: NodeNetworkPolicy,
    pub requires_explicit_public_entry_confirmation: bool,
    pub rationale: Vec<String>,
}

impl NodeNetworkPolicy {
    pub fn for_runtime_role(role: NodeRole) -> Self {
        let node_role_claim = match role {
            NodeRole::Sequencer => PeerNodeRole::ValidatorCore,
            NodeRole::Storage => PeerNodeRole::FullStorage,
            NodeRole::Observer => PeerNodeRole::ObserverLight,
        };
        Self {
            deployment_mode: PeerDeploymentMode::Private,
            node_role_claim,
        }
    }

    pub fn validate_for_runtime_role(&self, runtime_role: NodeRole) -> Result<(), NodeError> {
        self.node_role_claim
            .validate_deployment_mode(self.deployment_mode)
            .map_err(|reason| NodeError::InvalidConfig { reason })?;
        match runtime_role {
            NodeRole::Sequencer => {
                if self.node_role_claim != PeerNodeRole::ValidatorCore {
                    return Err(NodeError::InvalidConfig {
                        reason: format!(
                            "node role {} requires network node_role_claim=validator_core, got {}",
                            runtime_role, self.node_role_claim
                        ),
                    });
                }
            }
            NodeRole::Storage => {
                if !matches!(
                    self.node_role_claim,
                    PeerNodeRole::FullStorage | PeerNodeRole::ValidatorCore
                ) {
                    return Err(NodeError::InvalidConfig {
                        reason: format!(
                            "node role {} requires network node_role_claim=full_storage or validator_core, got {}",
                            runtime_role, self.node_role_claim
                        ),
                    });
                }
            }
            NodeRole::Observer => {
                if matches!(
                    self.node_role_claim,
                    PeerNodeRole::ValidatorCore | PeerNodeRole::FullStorage
                ) {
                    return Err(NodeError::InvalidConfig {
                        reason: format!(
                            "node role {} cannot use network node_role_claim={}",
                            runtime_role, self.node_role_claim
                        ),
                    });
                }
            }
        }
        Ok(())
    }

    pub fn advertised_reachability_class(&self) -> PeerReachabilityClass {
        self.deployment_mode.initial_reachability_class()
    }

    pub fn minimum_independent_ingress_paths(&self) -> usize {
        if matches!(self.deployment_mode, PeerDeploymentMode::ValidatorHidden) {
            2
        } else {
            0
        }
    }

    pub fn public_direct_surface_allowed(&self) -> bool {
        !matches!(
            self.deployment_mode,
            PeerDeploymentMode::Private
                | PeerDeploymentMode::RelayOnly
                | PeerDeploymentMode::ValidatorHidden
        )
    }

    pub fn allows_lane_operation(
        &self,
        lane: NetworkLane,
        operation: NetworkLaneOperation,
    ) -> bool {
        lane.allows_role(self.node_role_claim, operation)
    }

    pub fn recommend_for_user_mode(
        runtime_role: NodeRole,
        requested_user_mode: NodeUserMode,
        detection: NodeReachabilityAutoDetection,
        accept_public_entry: bool,
    ) -> Result<NodeUserModeRecommendation, NodeError> {
        let recommended_user_mode = recommend_user_mode(runtime_role, detection);
        let requires_explicit_public_entry_confirmation = requested_user_mode
            == NodeUserMode::AutoJoin
            && recommended_user_mode == NodeUserMode::PublicEntry
            && !accept_public_entry;
        let effective_user_mode = match requested_user_mode {
            NodeUserMode::AutoJoin => {
                if requires_explicit_public_entry_confirmation {
                    NodeUserMode::PrivateSafe
                } else {
                    recommended_user_mode
                }
            }
            explicit => explicit,
        };

        let effective_policy = policy_for_user_mode(runtime_role, effective_user_mode);
        effective_policy.validate_for_runtime_role(runtime_role)?;

        let mut rationale = Vec::new();
        if let Some(reachability) = detection.observed_reachability {
            rationale.push(format!(
                "observed_reachability={}",
                peer_reachability_as_str(reachability)
            ));
        } else {
            rationale.push("observed_reachability=unknown".to_string());
        }
        rationale.push(format!(
            "hole_punch_viability={}",
            detection.hole_punch_viability
        ));
        rationale.push(format!("autonat_status={}", detection.autonat_status));
        rationale.push(format!(
            "public_port_reachability={}",
            detection.public_port_reachability
        ));
        rationale.push(format!("relay_available={}", detection.relay_available));
        rationale.push(format!("probe_stable={}", detection.probe_stable));
        if requires_explicit_public_entry_confirmation {
            rationale.push("public_entry_confirmation=pending".to_string());
        }

        Ok(NodeUserModeRecommendation {
            requested_user_mode,
            recommended_user_mode,
            effective_user_mode,
            effective_policy,
            requires_explicit_public_entry_confirmation,
            rationale,
        })
    }
}

fn recommend_user_mode(
    _runtime_role: NodeRole,
    detection: NodeReachabilityAutoDetection,
) -> NodeUserMode {
    if !detection.probe_stable {
        return NodeUserMode::PrivateSafe;
    }

    if matches!(
        detection.public_port_reachability,
        NodePublicPortReachability::Reachable
    ) || matches!(detection.autonat_status, NodeAutoNatStatus::Public)
    {
        return NodeUserMode::PublicEntry;
    }

    if matches!(
        detection.observed_reachability,
        Some(PeerReachabilityClass::Public | PeerReachabilityClass::Hybrid)
    ) {
        return NodeUserMode::PublicEntry;
    }

    if matches!(
        detection.hole_punch_viability,
        NodeHolePunchViability::Viable
    ) {
        return NodeUserMode::AutoJoin;
    }

    NodeUserMode::PrivateSafe
}

fn policy_for_user_mode(runtime_role: NodeRole, user_mode: NodeUserMode) -> NodeNetworkPolicy {
    let node_role_claim = match runtime_role {
        NodeRole::Sequencer => PeerNodeRole::ValidatorCore,
        NodeRole::Storage => PeerNodeRole::FullStorage,
        NodeRole::Observer => PeerNodeRole::ObserverLight,
    };
    let deployment_mode = match user_mode {
        NodeUserMode::AutoJoin | NodeUserMode::PrivateSafe => PeerDeploymentMode::Private,
        NodeUserMode::PublicEntry => match runtime_role {
            NodeRole::Sequencer => PeerDeploymentMode::Hybrid,
            NodeRole::Storage | NodeRole::Observer => PeerDeploymentMode::Public,
        },
    };
    NodeNetworkPolicy {
        deployment_mode,
        node_role_claim,
    }
}

fn peer_reachability_as_str(reachability: PeerReachabilityClass) -> &'static str {
    match reachability {
        PeerReachabilityClass::Public => "public",
        PeerReachabilityClass::Hybrid => "hybrid",
        PeerReachabilityClass::Private => "private",
        PeerReachabilityClass::RelayOnly => "relay_only",
        PeerReachabilityClass::ValidatorHidden => "validator_hidden",
    }
}
