//! Owner-signed native action grants, distinct from executor key delegation.
use super::{API_REVISION, DecimalU64, GameTaskFenceV1};
use serde::{Deserialize, Serialize};

pub const GAME_NATIVE_DELEGATION_DOMAIN: &str = "game_native_delegation/v1";

/// Canonical Single Source of Truth for native delegation action kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DelegatedActionKindV1 {
    MoveAgent,
    TransferMaterial,
    BuildFactory,
    ScheduleRecipe,
    WorldRule,
    SiteBeacon,
}

impl DelegatedActionKindV1 {
    pub const ALL: [Self; 6] = [
        Self::MoveAgent,
        Self::TransferMaterial,
        Self::BuildFactory,
        Self::ScheduleRecipe,
        Self::WorldRule,
        Self::SiteBeacon,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MoveAgent => "MoveAgent",
            Self::TransferMaterial => "TransferMaterial",
            Self::BuildFactory => "BuildFactory",
            Self::ScheduleRecipe => "ScheduleRecipe",
            Self::WorldRule => "WorldRule",
            Self::SiteBeacon => "SiteBeacon",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "MoveAgent" => Some(Self::MoveAgent),
            "TransferMaterial" => Some(Self::TransferMaterial),
            "BuildFactory" => Some(Self::BuildFactory),
            "ScheduleRecipe" => Some(Self::ScheduleRecipe),
            "WorldRule" => Some(Self::WorldRule),
            "SiteBeacon" => Some(Self::SiteBeacon),
            _ => None,
        }
    }

    pub fn is_allowed_str(value: &str) -> bool {
        Self::parse(value).is_some()
    }
}

pub const DELEGATED_ACTION_KINDS: [&str; 6] = [
    DelegatedActionKindV1::MoveAgent.as_str(),
    DelegatedActionKindV1::TransferMaterial.as_str(),
    DelegatedActionKindV1::BuildFactory.as_str(),
    DelegatedActionKindV1::ScheduleRecipe.as_str(),
    DelegatedActionKindV1::WorldRule.as_str(),
    DelegatedActionKindV1::SiteBeacon.as_str(),
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum GameNativeDelegationOperationV1 {
    Install {
        grant_id: String,
        object_id: String,
        action_kinds: Vec<String>,
        period_id: String,
        valid_from_tick: DecimalU64,
        valid_until_tick: DecimalU64,
        limit_units: DecimalU64,
    },
    Revoke {
        grant_id: String,
        expected_revision: DecimalU64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GameNativeDelegationControlV1 {
    pub api_rev: u32,
    pub client_operation_id: String,
    pub fence: GameTaskFenceV1,
    pub operation: GameNativeDelegationOperationV1,
}

impl GameNativeDelegationControlV1 {
    pub fn validate(&self) -> Result<(), String> {
        fn identity(value: &str) -> bool {
            !value.trim().is_empty() && value.len() <= 256
        }
        self.fence.validate()?;
        if self.api_rev != API_REVISION || !identity(&self.client_operation_id) {
            return Err("invalid native delegation identity".into());
        }
        let valid = match &self.operation {
            GameNativeDelegationOperationV1::Install {
                grant_id,
                object_id,
                action_kinds,
                period_id,
                valid_from_tick,
                valid_until_tick,
                limit_units,
            } => {
                [grant_id, object_id, period_id]
                    .into_iter()
                    .all(|v| identity(v))
                    && !action_kinds.is_empty()
                    && action_kinds.len() <= DelegatedActionKindV1::ALL.len()
                    && action_kinds
                        .iter()
                        .all(|kind| DelegatedActionKindV1::is_allowed_str(kind))
                    && action_kinds
                        .iter()
                        .collect::<std::collections::BTreeSet<_>>()
                        .len()
                        == action_kinds.len()
                    && valid_from_tick.0 <= valid_until_tick.0
                    && limit_units.0 > 0
            }
            GameNativeDelegationOperationV1::Revoke {
                grant_id,
                expected_revision,
            } => {
                identity(grant_id)
                    && expected_revision.0 > 0
                    && expected_revision.0.checked_add(1).is_some()
            }
        };
        if !valid {
            return Err("invalid native delegation scope, budget or revision".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::{GameExecutorBindingV1, GameGoalReferenceV1, GameTaskStatusV1};
    use std::collections::BTreeSet;

    fn install_control(action_kinds: Vec<&str>) -> GameNativeDelegationControlV1 {
        GameNativeDelegationControlV1 {
            api_rev: API_REVISION,
            client_operation_id: "op-install-1".into(),
            fence: GameTaskFenceV1 {
                world_id: "world".into(),
                genesis_digest: "genesis".into(),
                branch_id: "main".into(),
                reorg_epoch: DecimalU64(0),
                agent_id: "agent".into(),
                owner_binding: "owner".into(),
                owner_generation: DecimalU64(1),
                owner_public_key: "11".repeat(32),
                task_id: "task".into(),
                task_revision: DecimalU64(1),
                task_status: GameTaskStatusV1::Active,
                latest_goal_revision: DecimalU64(1),
                active_goal_revision: DecimalU64(1),
                active_goal_reference: Some(GameGoalReferenceV1 {
                    goal_revision: DecimalU64(1),
                    goal_ref: "22".repeat(32),
                    prepare_operation_id: "prepare".into(),
                    publish_operation_id: "publish".into(),
                    activation_committed_height: DecimalU64(1),
                }),
                executor_epoch: DecimalU64(1),
                executor_binding: Some(GameExecutorBindingV1 {
                    executor_id: "executor".into(),
                    executor_public_key: "33".repeat(32),
                    delegation_generation: DecimalU64(1),
                    executor_epoch: DecimalU64(1),
                }),
            },
            operation: GameNativeDelegationOperationV1::Install {
                grant_id: "grant-site-beacon".into(),
                object_id: "site-met".into(),
                action_kinds: action_kinds.into_iter().map(String::from).collect(),
                period_id: "period-1".into(),
                valid_from_tick: DecimalU64(0),
                valid_until_tick: DecimalU64(100),
                limit_units: DecimalU64(50),
            },
        }
    }

    #[test]
    fn delegated_action_kind_ssot_roundtrips_is_unique_and_rejects_unknown() {
        assert_eq!(
            DelegatedActionKindV1::ALL.map(DelegatedActionKindV1::as_str),
            DELEGATED_ACTION_KINDS
        );
        let unique_kinds: BTreeSet<DelegatedActionKindV1> =
            DelegatedActionKindV1::ALL.into_iter().collect();
        let unique_names: BTreeSet<&str> = DELEGATED_ACTION_KINDS.into_iter().collect();
        assert_eq!(unique_kinds.len(), DelegatedActionKindV1::ALL.len());
        assert_eq!(unique_names.len(), DELEGATED_ACTION_KINDS.len());

        for kind in DelegatedActionKindV1::ALL {
            assert_eq!(DelegatedActionKindV1::parse(kind.as_str()), Some(kind));
            assert!(DelegatedActionKindV1::is_allowed_str(kind.as_str()));
        }
        for unknown in ["", "UnknownAction", "site_beacon", "MoveAgent "] {
            assert_eq!(DelegatedActionKindV1::parse(unknown), None);
            assert!(!DelegatedActionKindV1::is_allowed_str(unknown));
        }
    }

    #[test]
    fn install_accepts_site_beacon_and_all_six_canonical_action_kinds() {
        assert_eq!(install_control(vec!["SiteBeacon"]).validate(), Ok(()));
        assert_eq!(
            install_control(DELEGATED_ACTION_KINDS.to_vec()).validate(),
            Ok(())
        );
    }

    #[test]
    fn install_rejects_unknown_duplicate_or_too_many_action_kinds() {
        assert!(install_control(vec!["UnknownAction"]).validate().is_err());
        assert!(
            install_control(vec!["SiteBeacon", "SiteBeacon"])
                .validate()
                .is_err()
        );
        let mut too_many = DELEGATED_ACTION_KINDS.to_vec();
        too_many.push("ExtraKind");
        assert!(install_control(too_many).validate().is_err());
    }
}
