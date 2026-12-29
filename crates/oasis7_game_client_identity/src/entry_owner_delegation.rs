//! Owner-signed bounded native delegation grant installation and receipt verification.
use super::*;
use oasis7_agent_api::game::{
    GAME_NATIVE_DELEGATION_DOMAIN, GameNativeDelegationControlV1, GameNativeDelegationOperationV1,
    GameTaskFenceV1,
};
use oasis7_agent_api::world_quote::AgentDelegationAuthorizationV1;

/// Action kinds explicitly permitted for self-owned `self-grant` installation.
pub const SELF_GRANT_ALLOWED_ACTIONS: &[&str] = &[
    "WorldRule",
    "MoveAgent",
    "BuildFactory",
    "ScheduleRecipe",
    "TransferMaterial",
    "SiteBeacon",
];

/// Default validity window (in world ticks) when `--valid-ticks` is omitted.
pub const DEFAULT_SELF_GRANT_VALID_TICKS: u64 = 10_000;

/// Maximum validity window (in world ticks) accepted by `self-grant`.
pub const MAX_SELF_GRANT_VALID_TICKS: u64 = 1_000_000;

/// Validates explicit `self-grant` parameters and derives its deterministic
/// `(grant_id, period_id)` bound to `operation`.
pub fn validate_self_grant_params(
    operation: &str,
    object_id: &str,
    action_kind: &str,
    limit_units: u64,
    valid_ticks: u64,
) -> Result<(String, String), String> {
    validate_operation(operation)?;
    if object_id.trim().is_empty()
        || object_id.len() > 256
        || object_id.chars().any(char::is_control)
    {
        return Err("invalid self-grant --object identifier".into());
    }
    if !SELF_GRANT_ALLOWED_ACTIONS.contains(&action_kind) {
        return Err(
            "self-grant --action must be WorldRule, MoveAgent, BuildFactory, ScheduleRecipe, TransferMaterial, or SiteBeacon"
                .into(),
        );
    }
    if limit_units == 0 {
        return Err("self-grant --limit must be positive".into());
    }
    if valid_ticks == 0 || valid_ticks > MAX_SELF_GRANT_VALID_TICKS {
        return Err(format!(
            "self-grant --valid-ticks must be between 1 and {MAX_SELF_GRANT_VALID_TICKS}"
        ));
    }
    let grant_id = format!("self-grant-{operation}");
    let period_id = format!("self-period-{operation}");
    Ok((grant_id, period_id))
}

impl ParticipantClient {
    /// Explicitly signs and submits a bounded `GameNativeDelegationControlV1::Install`
    /// grant using the local `Owner` vault. Idempotent by `operation`.
    #[allow(clippy::too_many_arguments)]
    pub fn install_native_delegation(
        &self,
        participant: &str,
        login: &str,
        operation: &str,
        object_id: &str,
        action_kind: &str,
        limit_units: u64,
        valid_ticks: u64,
    ) -> Result<EntryOwnerProgress, String> {
        let (grant_id, period_id) = validate_self_grant_params(
            operation,
            object_id,
            action_kind,
            limit_units,
            valid_ticks,
        )?;
        self.reserve_owner_operation(participant, operation, "native_delegation_install")?;
        if let Some(original) = self.stored_intent(participant, operation)? {
            let (original_fence, valid_from_tick, valid_until_tick) = match &original.payload {
                WorldServicePayloadV1::GameNativeDelegation(signed) => {
                    match &signed.request.operation {
                        GameNativeDelegationOperationV1::Install {
                            grant_id: stored_grant,
                            object_id: stored_object,
                            action_kinds: stored_actions,
                            period_id: stored_period,
                            valid_from_tick,
                            valid_until_tick,
                            limit_units: stored_limit,
                        } if stored_grant == &grant_id
                            && stored_object == object_id
                            && stored_actions.len() == 1
                            && stored_actions[0] == action_kind
                            && stored_period == &period_id
                            && stored_limit.0 == limit_units
                            && valid_until_tick.0.checked_sub(valid_from_tick.0)
                                == Some(valid_ticks) =>
                        {
                            (
                                signed.request.fence.clone(),
                                valid_from_tick.0,
                                valid_until_tick.0,
                            )
                        }
                        _ => return Err("native delegation operation content conflict".into()),
                    }
                }
                _ => return Err("native delegation operation purpose conflict".into()),
            };
            let progress = self.settle_owner_intent(participant, login, operation, &original)?;
            if progress.state == "blocked"
                && progress.next_action == "restore_original_history"
                && let Ok(obs) = self.current_owner_industry(participant, login)
                && obs.owner.agent_id == original_fence.agent_id
                && obs.owner.player_id == original_fence.owner_binding
                && obs.version.commit.world.world_id == original_fence.world_id
                && obs.version.commit.world.genesis_digest == original_fence.genesis_digest
                && obs.native_delegation_authorizations.iter().any(|auth| {
                    let g = &auth.grant;
                    !g.revoked
                        && g.organization_id.is_none()
                        && g.issuer_id == obs.owner.player_id
                        && g.owner_id == obs.owner.player_id
                        && g.source_id == obs.native_delegation_source_id
                        && g.agent_id == obs.owner.agent_id
                        && g.resource_kind == "electricity"
                        && g.grant_id == grant_id
                        && g.object_id == object_id
                        && g.action_kinds.len() == 1
                        && g.action_kinds[0] == action_kind
                        && g.period_id == period_id
                        && g.valid_from_tick == valid_from_tick
                        && g.valid_until_tick == valid_until_tick
                        && g.limit_units == limit_units
                })
            {
                return Ok(EntryOwnerProgress {
                    state: "confirmed".into(),
                    next_action: "read_current_canonical_control".into(),
                    canonical_commit: Some(obs.version.commit),
                    ..progress
                });
            }
            return Ok(progress);
        }
        let current = self.current_owner(participant, login)?;
        let task = current.task.ok_or("current task unavailable")?;
        let valid_from_tick = current.logical_tick;
        let valid_until_tick = valid_from_tick
            .checked_add(valid_ticks)
            .ok_or("native delegation valid_until_tick overflow")?;
        let request = GameNativeDelegationControlV1 {
            api_rev: 1,
            client_operation_id: operation.into(),
            fence: GameTaskFenceV1::from_control(&task),
            operation: GameNativeDelegationOperationV1::Install {
                grant_id,
                object_id: object_id.into(),
                action_kinds: vec![action_kind.into()],
                period_id,
                valid_from_tick: DecimalU64(valid_from_tick),
                valid_until_tick: DecimalU64(valid_until_tick),
                limit_units: DecimalU64(limit_units),
            },
        };
        request.validate()?;
        let payload = WorldServicePayloadV1::GameNativeDelegation(ws::sign_read_request(
            GAME_NATIVE_DELEGATION_DOMAIN,
            request,
            &self.owner_private(),
        )?);
        let original = self.save_intent(
            participant,
            operation,
            &task.agent_id,
            Some(&task.task_id),
            task.owner_generation.0,
            payload,
        )?;
        self.settle_owner_intent(participant, login, operation, &original)
    }
}

pub(super) fn validate_native_delegation_receipt(
    signed: &SignedReadRequest<GameNativeDelegationControlV1>,
    receipt: &Value,
) -> Result<(), String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct NativeDelegationReceipt {
        kind: String,
        schema_revision: u32,
        operation: String,
        disposition: String,
        authorization: AgentDelegationAuthorizationV1,
    }
    let parsed: NativeDelegationReceipt = serde_json::from_value(receipt.clone())
        .map_err(|_| "native delegation receipt malformed")?;
    let grant = &parsed.authorization.grant;
    if parsed.kind != "game_native_delegation"
        || parsed.schema_revision != 1
        || !matches!(parsed.disposition.as_str(), "applied" | "exact_replay")
        || grant.agent_id != signed.request.fence.agent_id
        || grant.resource_kind != "electricity"
    {
        return Err("native delegation receipt resource mismatch".into());
    }
    match &signed.request.operation {
        GameNativeDelegationOperationV1::Install {
            grant_id,
            object_id,
            action_kinds,
            period_id,
            valid_from_tick,
            valid_until_tick,
            limit_units,
        } => {
            if parsed.operation != "install"
                || grant.grant_id != *grant_id
                || grant.object_id != *object_id
                || grant.action_kinds != *action_kinds
                || grant.period_id != *period_id
                || grant.valid_from_tick != valid_from_tick.0
                || grant.valid_until_tick != valid_until_tick.0
                || grant.limit_units != limit_units.0
                || grant.revoked
            {
                return Err("native delegation install receipt mismatch".into());
            }
        }
        GameNativeDelegationOperationV1::Revoke { grant_id, .. } => {
            if parsed.operation != "revoke" || grant.grant_id != *grant_id || !grant.revoked {
                return Err("native delegation revoke receipt mismatch".into());
            }
        }
    }
    Ok(())
}
