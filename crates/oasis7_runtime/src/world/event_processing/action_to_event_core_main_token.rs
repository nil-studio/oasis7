use super::*;
use crate::main_token::{
    MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL,
    MAIN_TOKEN_TREASURY_BUCKET_RESTRICTED_STARTER_CLAIM_LIVEOPS_POOL,
    RESTRICTED_STARTER_CLAIM_GRANT_SPEND_SCOPE_SLOT_1_ONLY, RestrictedStarterClaimGrantStatus,
};

use crate::GovernanceMainTokenControllerRegistry as Registry;
use oasis7_world_state::world::main_token_restricted_claim_publication::{
    RestrictedDelta, RestrictedRead,
};
#[inline]
fn into_u128<T: Into<u128>>(v: T) -> u128 {
    v.into()
}

pub(super) fn hot(world: &World, id: ActionId, action: &Action) -> DomainEvent {
    let state = &world.state;
    let read = RestrictedRead {
        supply: &state.main_token_supply,
        account: &|key| state.main_token_balances.get(key),
        treasury: &|key| state.main_token_treasury_balances.get(key).copied(),
        grant: &|key| state.restricted_starter_claim_grants.get(key),
        topup: &|key| {
            state
                .restricted_starter_claim_liveops_pool_top_up_records
                .contains_key(key)
        },
        can_insert: &|key| world.restricted_starter_claim_grant_can_be_reissued(key),
    };
    evaluate_restricted(
        read,
        world.governance_main_token_controller_registry(),
        world.current_governance_epoch(),
        id,
        action,
    )
    .expect("restricted claim action")
    .0
}
pub(in crate::world) fn evaluate_restricted<'a>(
    read: RestrictedRead<'a>,
    registry: Option<&'a Registry>,
    epoch: u64,
    id: ActionId,
    action: &Action,
) -> Option<(DomainEvent, Option<RestrictedDelta>)> {
    let mut decision = Decision {
        read,
        registry,
        epoch,
        delta: None,
    };
    let body = decision.evaluate(id, action)?;
    Some((body, decision.delta))
}
struct Decision<'a> {
    read: RestrictedRead<'a>,
    registry: Option<&'a Registry>,
    epoch: u64,
    delta: Option<RestrictedDelta>,
}
impl Decision<'_> {
    fn validate(&mut self, event: &DomainEvent) -> Result<(), WorldError> {
        self.delta = Some(self.read.decide(event)?);
        Ok(())
    }
    fn evaluate(&mut self, action_id: ActionId, action: &Action) -> Option<DomainEvent> {
        match action {
            Action::TopUpRestrictedStarterClaimLiveopsPool {
                controller_account_id,
                top_up_id,
                amount,
            } => Some(
                self.evaluate_top_up_restricted_starter_claim_liveops_pool_action(
                    action_id,
                    controller_account_id.as_str(),
                    top_up_id.as_str(),
                    *amount,
                ),
            ),
            Action::IssueRestrictedStarterClaimGrant {
                issuer_account_id,
                beneficiary_account_id,
                amount,
                issuance_reason,
                expires_at_epoch,
            } => Some(self.evaluate_issue_restricted_starter_claim_grant_action(
                action_id,
                issuer_account_id.as_str(),
                beneficiary_account_id.as_str(),
                *amount,
                issuance_reason.as_str(),
                *expires_at_epoch,
            )),
            Action::RevokeRestrictedStarterClaimGrant {
                issuer_account_id,
                beneficiary_account_id,
                revoke_reason,
            } => Some(self.evaluate_revoke_restricted_starter_claim_grant_action(
                action_id,
                issuer_account_id.as_str(),
                beneficiary_account_id.as_str(),
                revoke_reason.as_str(),
            )),
            _ => None,
        }
    }
    fn ensure_restricted_starter_claim_admin(&self, issuer_account_id: &str) -> Result<(), String> {
        let registry = self
            .registry
            .ok_or_else(|| "restricted grant admin registry is not configured".to_string())?;
        if registry
            .restricted_starter_claim_admin_account_ids
            .is_empty()
        {
            return Err("restricted grant admin registry is empty".to_string());
        }
        if !registry
            .restricted_starter_claim_admin_account_ids
            .contains(issuer_account_id)
        {
            return Err(format!(
                "restricted grant issuer is not allowlisted admin: issuer_account_id={issuer_account_id}"
            ));
        }
        if !registry
            .controller_signer_policies
            .contains_key(issuer_account_id)
        {
            return Err(format!(
                "restricted grant admin signer policy is not configured: issuer_account_id={issuer_account_id}"
            ));
        }
        Ok(())
    }

    fn evaluate_top_up_restricted_starter_claim_liveops_pool_action(
        &mut self,
        action_id: ActionId,
        controller_account_id: &str,
        top_up_id: &str,
        amount: u64,
    ) -> DomainEvent {
        let Some(registry) = self.registry else {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![
                        "restricted claim liveops pool top-up rejected: main token controller registry is not configured"
                            .to_string(),
                    ],
                },
            };
        };
        let controller_account_id = controller_account_id.trim();
        if controller_account_id.is_empty() {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![
                        "restricted claim liveops pool top-up controller_account_id cannot be empty"
                            .to_string(),
                    ],
                },
            };
        }
        let expected_controller_account_id = match World::ecosystem_treasury_controller_account_id(
            registry,
            "restricted claim liveops pool top-up",
        ) {
            Ok(account_id) => account_id,
            Err(err) => {
                return DomainEvent::ActionRejected {
                    action_id,
                    reason: RejectReason::RuleDenied {
                        notes: vec![format!(
                            "restricted claim liveops pool top-up rejected: {err:?}"
                        )],
                    },
                };
            }
        };
        if controller_account_id != expected_controller_account_id {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "restricted claim liveops pool top-up rejected: controller_account_id does not match ecosystem treasury controller slot expected={} actual={}",
                        expected_controller_account_id, controller_account_id
                    )],
                },
            };
        }
        let top_up_id = top_up_id.trim();
        if top_up_id.is_empty() {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![
                        "restricted claim liveops pool top_up_id cannot be empty".to_string(),
                    ],
                },
            };
        }
        if (self.read.topup)(top_up_id) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "restricted claim liveops pool top-up rejected: top_up_id already exists ({top_up_id})"
                    )],
                },
            };
        }
        if amount == 0 {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![
                        "restricted claim liveops pool top-up amount must be > 0".to_string(),
                    ],
                },
            };
        }
        let source_bucket_balance =
            (self.read.treasury)(MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL).unwrap_or_default();
        if source_bucket_balance < into_u128(amount) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "restricted claim liveops pool top-up treasury insufficient: bucket={} balance={} amount={amount}",
                        MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL, source_bucket_balance
                    )],
                },
            };
        }

        let event = DomainEvent::RestrictedStarterClaimLiveopsPoolToppedUp {
            controller_account_id: controller_account_id.to_string(),
            top_up_id: top_up_id.to_string(),
            source_treasury_bucket_id: MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL.to_string(),
            target_treasury_bucket_id:
                MAIN_TOKEN_TREASURY_BUCKET_RESTRICTED_STARTER_CLAIM_LIVEOPS_POOL.to_string(),
            amount,
            topped_up_at_epoch: self.epoch,
        };
        if let Err(err) = self.validate(&event) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "restricted claim liveops pool top-up rejected: {err:?}"
                    )],
                },
            };
        }
        event
    }

    fn evaluate_issue_restricted_starter_claim_grant_action(
        &mut self,
        action_id: ActionId,
        issuer_account_id: &str,
        beneficiary_account_id: &str,
        amount: u64,
        issuance_reason: &str,
        expires_at_epoch: u64,
    ) -> DomainEvent {
        let issuer_account_id = issuer_account_id.trim();
        if issuer_account_id.is_empty() {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["issuer_account_id cannot be empty".to_string()],
                },
            };
        }
        if let Err(reason) = self.ensure_restricted_starter_claim_admin(issuer_account_id) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![reason],
                },
            };
        }
        let beneficiary_account_id = beneficiary_account_id.trim();
        if beneficiary_account_id.is_empty() {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["beneficiary_account_id cannot be empty".to_string()],
                },
            };
        }
        if amount == 0 {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["restricted grant amount must be > 0".to_string()],
                },
            };
        }
        let issuance_reason = issuance_reason.trim();
        if issuance_reason.is_empty() {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["issuance_reason cannot be empty".to_string()],
                },
            };
        }
        let current_epoch = self.epoch;
        if expires_at_epoch <= current_epoch {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "restricted grant expires_at_epoch must be > current_epoch ({expires_at_epoch} <= {current_epoch})"
                    )],
                },
            };
        }
        let source_bucket_id = MAIN_TOKEN_TREASURY_BUCKET_RESTRICTED_STARTER_CLAIM_LIVEOPS_POOL;
        let source_bucket_balance = (self.read.treasury)(source_bucket_id).unwrap_or_default();
        if source_bucket_balance < into_u128(amount) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "restricted grant treasury insufficient: bucket={source_bucket_id} balance={source_bucket_balance} amount={amount}"
                    )],
                },
            };
        }
        if !(self.read.can_insert)(beneficiary_account_id) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "restricted grant already active or pending settlement: beneficiary={beneficiary_account_id}"
                    )],
                },
            };
        }
        if (self.read.account)(beneficiary_account_id)
            .map_or(0, |row| row.restricted_starter_claim_balance)
            > 0
        {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "restricted grant beneficiary already has seeded restricted balance without reusable grant slot: beneficiary={beneficiary_account_id}"
                    )],
                },
            };
        }

        let event = DomainEvent::RestrictedStarterClaimGrantIssued {
            issuer_id: issuer_account_id.to_string(),
            beneficiary_account_id: beneficiary_account_id.to_string(),
            source_treasury_bucket_id: source_bucket_id.to_string(),
            amount,
            issuance_reason: issuance_reason.to_string(),
            spend_scope: RESTRICTED_STARTER_CLAIM_GRANT_SPEND_SCOPE_SLOT_1_ONLY.to_string(),
            issued_at_epoch: current_epoch,
            expires_at_epoch,
        };
        if let Err(err) = self.validate(&event) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!("issue restricted grant rejected: {err:?}")],
                },
            };
        }
        event
    }

    #[allow(clippy::useless_conversion)]
    fn evaluate_revoke_restricted_starter_claim_grant_action(
        &mut self,
        action_id: ActionId,
        issuer_account_id: &str,
        beneficiary_account_id: &str,
        revoke_reason: &str,
    ) -> DomainEvent {
        let issuer_account_id = issuer_account_id.trim();
        if issuer_account_id.is_empty() {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["issuer_account_id cannot be empty".to_string()],
                },
            };
        }
        if let Err(reason) = self.ensure_restricted_starter_claim_admin(issuer_account_id) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![reason],
                },
            };
        }
        let beneficiary_account_id = beneficiary_account_id.trim();
        if beneficiary_account_id.is_empty() {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["beneficiary_account_id cannot be empty".to_string()],
                },
            };
        }
        let revoke_reason = revoke_reason.trim();
        if revoke_reason.is_empty() {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["revoke_reason cannot be empty".to_string()],
                },
            };
        }

        let Some(grant) = (self.read.grant)(beneficiary_account_id) else {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "restricted grant not found: beneficiary={beneficiary_account_id}"
                    )],
                },
            };
        };
        if grant.status != RestrictedStarterClaimGrantStatus::Issued {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "restricted grant is no longer active: beneficiary={} status={:?}",
                        beneficiary_account_id, grant.status
                    )],
                },
            };
        }
        if grant.issuer_id != issuer_account_id {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "restricted grant issuer mismatch: beneficiary={} expected={} actual={}",
                        beneficiary_account_id, grant.issuer_id, issuer_account_id
                    )],
                },
            };
        }

        let event = DomainEvent::RestrictedStarterClaimGrantRevoked {
            beneficiary_account_id: beneficiary_account_id.to_string(),
            issuer_id: issuer_account_id.to_string(),
            issuance_reason: grant.issuance_reason.clone(),
            spend_scope: grant.spend_scope.clone(),
            source_treasury_bucket_id: grant.source_treasury_bucket_id.clone(),
            issued_amount: grant.issued_amount.try_into().unwrap_or_default(),
            revoked_amount: (self.read.account)(beneficiary_account_id)
                .map_or(0, |row| row.restricted_starter_claim_balance)
                .try_into()
                .unwrap_or_default(),
            issued_at_epoch: grant.issued_at_epoch,
            revoked_at_epoch: self.epoch,
            configured_expires_at_epoch: grant.expires_at_epoch,
            revoke_reason: revoke_reason.to_string(),
        };
        if let Err(err) = self.validate(&event) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!("revoke restricted grant rejected: {err:?}")],
                },
            };
        }
        event
    }
}
