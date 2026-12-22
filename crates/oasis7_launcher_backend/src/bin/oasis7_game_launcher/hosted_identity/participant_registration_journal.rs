//! Issuance is not a submission receipt. Once signed, an admission can reach
//! the node without passing through this gateway, even after a local timeout.
//! Keep the original hint beyond grant expiry, but never infer an empty world.
use super::super::{
    config::IdentityConfig,
    store::{IdentityTransaction, Versioned},
};
use super::*;
use oasis7_client_api::world_service_correlation::participant_business_digest;

#[cfg(test)]
#[path = "participant_registration_journal_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "participant_first_owner_tests.rs"]
mod first_owner_tests;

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
fn record(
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
        if let Some(row) = tx.get::<FirstOwner>(&first_key(account))?
            && row.value.account == account
            && row.value.namespace == *namespace
            && row.value.world == *world
            && let Phase::Reserved(proof) = &row.value.phase
            && proof.generation == row.value.generation
            && !has_history(tx, &row.value)?
        {
            return Ok(Some(proof.operation_id.clone()));
        }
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

// The database already partitions records by stable identity authority.
// Neither policy/key rotation nor a new epoch/world can hide this marker
// from a caller using the legacy authorization path.
fn first_key(account: &str) -> String {
    format!("participant-first-owner:{account}")
}

const FIRST: &str = "participant_first_owner";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Proof {
    pub operation_id: String,
    pub applicant_public_key: String,
    pub generation: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Reserve,
    Resume,
    Cancel,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
enum Phase {
    Open,
    Reserved(Proof),
    Issued(Proof),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FirstOwner {
    namespace: GameIdentityNamespaceV1,
    account: String,
    world: WorldIdentity,
    issuer: String,
    service_key: String,
    policy_generation: u64,
    generation: u64,
    phase: Phase,
}

// Sole production call site: the transaction creating a browser-local
// account. No backfill from an empty index, a login, or a binding lookup.
pub(in super::super) fn start(
    tx: &mut IdentityTransaction<'_>,
    entry: &ParticipantEntry,
    config: &IdentityConfig,
    account: &str,
) -> Result<(), StoreError> {
    let Some(policy_generation) = entry.first_owner_generation else {
        return Ok(());
    };
    let row = FirstOwner {
        namespace: GameIdentityNamespaceV1 {
            service_id: config.namespace.identity_service_id.clone(),
            environment_id: config.namespace.environment_id.clone(),
            instance_epoch: DecimalU64(config.rp.identity_instance_epoch),
        },
        account: account.into(),
        world: entry.trust.world.clone(),
        issuer: entry.issuer_public_key.clone(),
        service_key: entry.trust.service_public_key.clone(),
        policy_generation,
        generation: 1,
        phase: Phase::Open,
    };
    if policy_generation == 0 || has_history(tx, &row)? {
        return Err(reject("participant_unavailable"));
    }
    tx.create(&first_key(account), FIRST, Some(account), None, &row)
}

fn current(
    tx: &IdentityTransaction<'_>,
    entry: &ParticipantEntry,
    namespace: &GameIdentityNamespaceV1,
    account: &str,
) -> Result<Option<Versioned<FirstOwner>>, StoreError> {
    Ok(tx.get::<FirstOwner>(&first_key(account))?.filter(|row| {
        let s = &row.value;
        s.account == account
            && s.namespace == *namespace
            && s.world == entry.trust.world
            && s.issuer == entry.issuer_public_key
            && s.service_key == entry.trust.service_public_key
            && s.policy_generation > 0
            && Some(s.policy_generation) == entry.first_owner_generation
            && s.generation > 0
    }))
}

// A multiple hint, an orphan or even an unindexed legacy original is
// sufficient to stop first issuance. None from pending_operation is not.
fn has_history(tx: &IdentityTransaction<'_>, s: &FirstOwner) -> Result<bool, StoreError> {
    let scope = scope_key(
        &s.namespace,
        &s.account,
        &s.world.world_id,
        &s.world.genesis_digest,
    )?;
    Ok(tx.get::<RegistrationHint>(&scope)?.is_some()
        || !tx
            .list::<OriginalBinding>("participant_original", Some(&s.account), None, 1)?
            .is_empty())
}

pub(super) fn generation(
    tx: &IdentityTransaction<'_>,
    entry: &ParticipantEntry,
    namespace: &GameIdentityNamespaceV1,
    account: &str,
) -> Result<Option<u64>, StoreError> {
    if let Some(row) = current(tx, entry, namespace, account)?
        && matches!(row.value.phase, Phase::Open)
        && !has_history(tx, &row.value)?
    {
        return Ok(Some(row.value.generation));
    }
    Ok(None)
}

fn save(tx: &mut IdentityTransaction<'_>, row: &Versioned<FirstOwner>) -> Result<(), StoreError> {
    let account = &row.value.account;
    tx.replace(
        &first_key(account),
        row.row_version,
        FIRST,
        Some(account),
        None,
        &row.value,
    )
}

pub(super) fn transition(
    tx: &mut IdentityTransaction<'_>,
    entry: &ParticipantEntry,
    namespace: &GameIdentityNamespaceV1,
    account: &str,
    proof: &Proof,
    step: Step,
) -> Result<u64, StoreError> {
    let mut row =
        current(tx, entry, namespace, account)?.ok_or_else(|| reject("participant_unavailable"))?;
    let s = &mut row.value;
    if proof.generation != s.generation || has_history(tx, s)? {
        return Err(reject("participant_unavailable"));
    }
    let cancelled = format!(
        "participant-first-cancelled:{account}:{}",
        proof.operation_id
    );
    match (&s.phase, step) {
        (Phase::Open, Step::Reserve) => {
            if tx.get::<u64>(&cancelled)?.is_some() {
                return Err(reject("idempotency_conflict"));
            }
            s.phase = Phase::Reserved(proof.clone());
        }
        (Phase::Reserved(original), _) if original != proof => {
            return Err(reject("participant_reservation_pending"));
        }
        (Phase::Reserved(_), Step::Reserve | Step::Resume) => return Ok(s.generation),
        (Phase::Reserved(_), Step::Cancel) => {
            // Fence delayed signatures and prevent rebinding this operation
            // to a new applicant even after a fresh generation is signed.
            tx.create(
                &cancelled,
                "participant_first_cancelled",
                Some(account),
                None,
                &s.generation,
            )?;
            s.generation = s.generation.checked_add(1).ok_or(StoreError::Corrupt)?;
            s.phase = Phase::Open;
        }
        _ => return Err(reject("participant_unavailable")),
    }
    save(tx, &row)?;
    Ok(row.value.generation)
}

// Both signatures and any positive world binding were verified by the
// issuer. Recheck the durable claim in the grant transaction, so a crash,
// concurrent cancellation or missing receipt cannot free an issued slot.
pub(super) fn authorize(
    tx: &mut IdentityTransaction<'_>,
    entry: &ParticipantEntry,
    r: &GameParticipantRegisterV1,
    digest: &str,
    proof: Option<&Proof>,
    confirmed_owner: bool,
) -> Result<(), StoreError> {
    let account = &r.account_id;
    let Some(proof) = proof else {
        if confirmed_owner
            || (entry.first_owner_generation.is_none()
                && tx.get::<FirstOwner>(&first_key(account))?.is_none())
        {
            return record(tx, r, digest);
        }
        return Err(reject("participant_unavailable"));
    };
    let mut row = current(tx, entry, &r.identity_namespace, account)?
        .ok_or_else(|| reject("participant_unavailable"))?;
    let s = &mut row.value;
    if proof.generation != s.generation
        || proof.operation_id != r.client_operation_id
        || s.world.world_id != r.world_id
        || s.world.genesis_digest != r.genesis_digest
        || proof.applicant_public_key == r.owner_public_key
    {
        return Err(reject("idempotency_conflict"));
    }
    match &s.phase {
        Phase::Reserved(original)
            if original == proof && !confirmed_owner && !has_history(tx, s)? =>
        {
            s.phase = Phase::Issued(proof.clone());
            save(tx, &row)?;
        }
        Phase::Issued(original) if original == proof => {
            let scope = scope_key(&s.namespace, account, &r.world_id, &r.genesis_digest)?;
            let hint = tx
                .get::<RegistrationHint>(&scope)?
                .ok_or(StoreError::Corrupt)?;
            let old = tx
                .get::<OriginalBinding>(&operation_key(r)?)?
                .ok_or(StoreError::Corrupt)?;
            if hint.value.multiple
                || hint.value.first != *r
                || old.value.owner_public_key != r.owner_public_key
                || old.value.business_digest != digest
            {
                return Err(reject("idempotency_conflict"));
            }
        }
        _ => return Err(reject("participant_unavailable")),
    }
    record(tx, r, digest)
}
