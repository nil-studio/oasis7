//! Issuance is not a submission receipt. Once signed, an admission can reach
//! the node without passing through this gateway, even after a local timeout.
//! Keep the original hint beyond grant expiry, but never infer an empty world.
use super::super::store::IdentityTransaction;
use super::*;
use oasis7_client_api::world_service_correlation::participant_business_digest;

#[cfg(test)]
#[path = "participant_registration_journal_tests.rs"]
mod tests;

const KIND: &str = "participant_registration_hint";

#[derive(Serialize, Deserialize)]
struct OriginalBinding {
    business_digest: String,
    owner_public_key: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RegistrationHint {
    first: GameParticipantRegisterV1,
    multiple: bool,
}

// Match the existing per-operation key exactly, including across issuer restarts.
fn operation_key(r: &GameParticipantRegisterV1) -> Result<String, StoreError> {
    Ok(format!(
        "participant-operation:{}",
        request_digest(
            "participant-identity-operation",
            &(
                &r.identity_namespace.service_id,
                &r.identity_namespace.environment_id,
                &r.account_id,
                &r.world_id,
                &r.genesis_digest,
                &r.client_operation_id
            )
        )
        .map_err(|_| reject("invalid_request"))?
    ))
}

// Like the participant registry, use the stable identity authority. Advancing
// instance_epoch cannot erase knowledge of an earlier authorization.
fn scope_key(
    namespace: &GameIdentityNamespaceV1,
    account: &str,
    world_id: &str,
    genesis: &str,
) -> Result<String, StoreError> {
    Ok(format!(
        "participant-registration:{}",
        request_digest(
            "participant-identity-registration-v1",
            &(
                &namespace.service_id,
                &namespace.environment_id,
                account,
                world_id,
                genesis
            ),
        )
        .map_err(|_| reject("invalid_request"))?
    ))
}

// Called in the same transaction as the final session and grant quota checks,
// before issuing the signed admission. The caller verified the owner proof.
pub(super) fn record(
    tx: &mut IdentityTransaction<'_>,
    r: &GameParticipantRegisterV1,
    business_digest: &str,
) -> Result<(), StoreError> {
    let operation = operation_key(r)?;
    if let Some(old) = tx.get::<OriginalBinding>(&operation)? {
        if old.value.business_digest != business_digest
            || old.value.owner_public_key != r.owner_public_key
        {
            return Err(reject("idempotency_conflict"));
        }
    } else {
        tx.create(
            &operation,
            "participant_original",
            Some(&r.account_id),
            None,
            &OriginalBinding {
                business_digest: business_digest.into(),
                owner_public_key: r.owner_public_key.clone(),
            },
        )?;
    }
    let scope = scope_key(
        &r.identity_namespace,
        &r.account_id,
        &r.world_id,
        &r.genesis_digest,
    )?;
    if let Some(mut old) = tx.get::<RegistrationHint>(&scope)? {
        // A legacy caller can reauthorize another original for canonical
        // reconciliation. Preserve both per-operation records. Do not choose a
        // winner here, replace the first reference, or block existing owners.
        if !old.value.multiple && old.value.first != *r {
            old.value.multiple = true;
            tx.replace(
                &scope,
                old.row_version,
                KIND,
                Some(&r.account_id),
                None,
                &old.value,
            )?;
        }
    } else {
        tx.create(
            &scope,
            KIND,
            Some(&r.account_id),
            None,
            &RegistrationHint {
                first: r.clone(),
                multiple: false,
            },
        )?;
    }
    Ok(())
}

// Only the reference can leave the identity service. None means that no
// unambiguous hint exists, including pre-index histories. Neither outcome
// authorizes creating an owner, submitting an action or reading private state.
pub(super) fn pending_operation(
    tx: &IdentityTransaction<'_>,
    namespace: &GameIdentityNamespaceV1,
    account: &str,
    world: &WorldIdentity,
) -> Result<Option<String>, StoreError> {
    let key = scope_key(namespace, account, &world.world_id, &world.genesis_digest)?;
    let Some(row) = tx.get::<RegistrationHint>(&key)? else {
        return Ok(None);
    };
    if row.value.multiple {
        return Ok(None);
    }
    let r = row.value.first;
    r.validate().map_err(|_| StoreError::Corrupt)?;
    if !r.identity_namespace.same_authority(namespace)
        || r.identity_namespace.instance_epoch.0 > namespace.instance_epoch.0
        || r.account_id != account
        || r.world_id != world.world_id
        || r.genesis_digest != world.genesis_digest
    {
        return Err(StoreError::Corrupt);
    }
    let original = tx
        .get::<OriginalBinding>(&operation_key(&r)?)?
        .ok_or(StoreError::Corrupt)?;
    if original.value.owner_public_key != r.owner_public_key
        || original.value.business_digest
            != participant_business_digest(&r).map_err(|_| StoreError::Corrupt)?
    {
        return Err(StoreError::Corrupt);
    }
    Ok(Some(r.client_operation_id))
}
