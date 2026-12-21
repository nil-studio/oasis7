//! Recovery of an interrupted local enrollment, after proof of possession.
//! No credential index is ever created, removed, or surrendered here.
use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};

pub(in super::super) const RETRY_KIND: &str = "local_enrollment_retry";

pub(super) fn valid_id(id: &str) -> bool {
    id.len() == 43
        && URL_SAFE_NO_PAD
            .decode(id)
            .is_ok_and(|bytes| bytes.len() == 32)
}

// All concurrent enrollments can race for the unique index. A recovery must
// also see the same last issuance, so it cannot invalidate a later request.
#[derive(Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Generation {
    id: String,
    latest: String,
    expires_at: u64,
}

fn generation_key(public_key: &str) -> String {
    format!("local-generation:{public_key}")
}

pub(super) fn generation(
    tx: &mut IdentityTransaction<'_>,
    challenge: &Challenge,
    recovering: bool,
    now: u64,
    expires_at: u64,
) -> Result<Option<Generation>, StoreError> {
    let enrolling = challenge.intent == Intent::Enroll;
    if !enrolling && !recovering {
        return Ok(None);
    }
    let key = generation_key(&challenge.public_key);
    let current = tx.get::<Generation>(&key)?;
    if !enrolling {
        return Ok(current.map(|row| row.value));
    }
    let mut value = Generation {
        id: random_token(),
        latest: challenge.operation_id.clone(),
        expires_at,
    };
    if let Some(row) = current {
        if row.value.expires_at > now {
            value.id = row.value.id;
            value.expires_at = value.expires_at.max(row.value.expires_at);
        }
        tx.replace(
            &key,
            row.row_version,
            "local_generation",
            None,
            Some(value.expires_at),
            &value,
        )?;
    } else {
        tx.create(
            &key,
            "local_generation",
            None,
            Some(value.expires_at),
            &value,
        )?;
    }
    Ok(Some(value))
}

pub(super) fn check_generation(
    tx: &IdentityTransaction<'_>,
    pending: &Pending,
    now: u64,
) -> Result<(), StoreError> {
    let key = generation_key(&pending.challenge.public_key);
    let expected = pending
        .generation
        .as_ref()
        .ok_or_else(|| reject("state_changed"))?;
    if !tx
        .get::<Generation>(&key)?
        .is_some_and(|g| g.value.id == expected.id && g.value.expires_at > now)
    {
        return Err(reject("state_changed"));
    }
    Ok(())
}

pub(super) fn enrollment_target(c: &Challenge) -> String {
    // A cancelled or exhausted ceremony has already discarded server_state.
    blake3::hash(format!("{}\0{}", c.origin, c.public_key).as_bytes())
        .to_hex()
        .to_string()
}

fn verify_original(
    tx: &IdentityTransaction<'_>,
    original: &str,
    check: &CeremonyRecord,
    pending: &Pending,
) -> Result<(), StoreError> {
    let denied = || reject("authentication_failed");
    if tx
        .get::<OperationReceipt>(&format!("receipt:{original}"))?
        .is_some()
    {
        return Err(denied());
    }
    let Some(row) = tx.get::<CeremonyRecord>(&format!("ceremony:{original}"))? else {
        // GC can remove all evidence of the attempt. The raw unique index
        // and the transaction's generation comparison are still mandatory.
        return Ok(());
    };
    let c = row.value;
    if c.ceremony_id != original
        || c.kind != "local_enroll"
        || c.namespace != check.namespace
        || c.rp_config_version != check.rp_config_version
        || c.result_ref.is_some()
        || !matches!(c.status.as_str(), "pending" | "cancelled" | "exhausted")
    {
        return Err(denied());
    }
    let expected = enrollment_target(&pending.challenge);
    if let Some(target) = c.target_digest.as_ref()
        && target != &expected
    {
        return Err(denied());
    }
    if let Some(state) = c.server_state {
        let old: Pending = serde_json::from_value(state).map_err(|_| StoreError::Corrupt)?;
        if old.challenge.intent != Intent::Enroll
            || old.challenge.operation_id != original
            || old.challenge.namespace != pending.challenge.namespace
            || old.identity_epoch != pending.identity_epoch
            || enrollment_target(&old.challenge) != expected
        {
            return Err(denied());
        }
    } else if c.target_digest.is_none() || c.status == "pending" {
        return Err(denied());
    }
    Ok(())
}

pub(super) fn confirm_absence(
    tx: &mut IdentityTransaction<'_>,
    current: Versioned<CeremonyRecord>,
    pending: &Pending,
    key: &[u8; 32],
    request_digest: String,
    now: u64,
) -> Result<(Value, Option<String>), StoreError> {
    let original = pending
        .enrollment_operation_id
        .as_deref()
        .ok_or_else(|| reject("authentication_failed"))?;
    if pending.challenge.intent != Intent::Resume
        || pending.resume.is_some()
        || tx.get::<CredentialLookup>(&lookup_key(key))?.is_some()
    {
        return Err(reject("authentication_failed"));
    }
    verify_original(tx, original, &current.value, pending)?;
    let k = generation_key(&pending.challenge.public_key);
    let observed = tx.get::<Generation>(&k)?;
    if observed.as_ref().map(|g| &g.value) != pending.generation.as_ref() {
        return Err(reject("state_changed"));
    }
    if let Some(g) = observed {
        tx.delete(&k, g.row_version)?;
    }
    let op = &pending.challenge.operation_id;
    let expires = super::super::service::ceremony_storage_expiry(&current.value);
    let receipt = OperationReceipt {
        operation_id: op.clone(),
        kind: RETRY_KIND.into(),
        owner_context_digest: current.value.owner_context_digest,
        request_digest,
        state: "committed".into(),
        // This receipt has no account result. Keep its original operation and
        // absolute deadline together so late GC cannot prolong either read path.
        result_ids: vec![original.to_owned(), expires.to_string()],
        committed_at: now,
    };
    tx.delete(&format!("ceremony:{op}"), current.row_version)?;
    tx.create(
        &format!("receipt:{op}"),
        "receipt",
        None,
        Some(expires),
        &receipt,
    )?;
    Ok((response(&receipt, now)?, None))
}

pub(in super::super) fn response(r: &OperationReceipt, now: u64) -> Result<Value, StoreError> {
    let [original, deadline] = r.result_ids.as_slice() else {
        return Err(StoreError::Corrupt);
    };
    if r.kind != RETRY_KIND
        || r.state != "committed"
        || !valid_id(original)
        || !valid_id(&r.operation_id)
    {
        return Err(StoreError::Corrupt);
    }
    if now >= deadline.parse::<u64>().map_err(|_| StoreError::Corrupt)? {
        return Err(reject("authentication_failed"));
    }
    Ok(
        json!({"api_version":2,"ok":true,"phase":"enrollment_retry_available",
        "account_retained":false,"operation_id":r.operation_id,"enrollment_operation_id":original}),
    )
}
