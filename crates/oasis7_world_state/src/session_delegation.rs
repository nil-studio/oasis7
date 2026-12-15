//! Canonical delegation authority rows. Signature validity never supplies a live epoch.
use oasis7_proto::orthogonal_intent::{KNOWN_SCOPE_MASK, SessionDelegationCert, SessionRevocation};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
/// Durable original result for one already accepted signed revocation nonce.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionRevocationRecord {
    pub original_bytes: Vec<u8>,
    pub digest: [u8; 32],
    pub result_epoch: u32,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionDelegationRow {
    pub certificate_bytes: Vec<u8>,
    pub active_epoch: u32,
    pub active: bool,
    pub cumulative_quota_spend: u64,
    pub registered_at_tick: u64,
    pub last_revocation_nonce: u64,
    pub last_revocation_bytes: Vec<u8>,
    pub last_revocation_digest: [u8; 32],
    pub last_revocation_result_epoch: u32,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub revocation_history: BTreeMap<u64, SessionRevocationRecord>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct SessionDelegationRegistry {
    rows: BTreeMap<String, SessionDelegationRow>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuthorityOutcome {
    pub actor: [u8; 32],
    pub result_epoch: u32,
    pub repeated: bool,
}
impl SessionDelegationRegistry {
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
    pub fn row(&self, actor: [u8; 32]) -> Option<&SessionDelegationRow> {
        self.rows.get(&hex::encode(actor))
    }
    pub fn register(
        &mut self,
        world: [u8; 16],
        bytes: &[u8],
        tick: u64,
    ) -> Result<AuthorityOutcome, String> {
        let cert = decode_registration(world, bytes)?;
        let outcome = select_registration(
            &cert,
            bytes,
            tick,
            self.row(cert.actor_id).map(SessionFields::from),
        )?;
        if !outcome.repeated {
            let row = self
                .rows
                .entry(hex::encode(cert.actor_id))
                .or_insert_with(empty_row);
            install_registration(row, bytes.to_vec(), outcome.result_epoch, tick);
        }
        Ok(outcome)
    }

    pub fn revoke(&mut self, world: [u8; 16], bytes: &[u8]) -> Result<AuthorityOutcome, String> {
        let (request, digest) = decode_revocation(world, bytes)?;
        let row = self
            .rows
            .get_mut(&hex::encode(request.actor_id))
            .ok_or("unregistered session")?;
        let fields = SessionFields::from(&*row);
        let (outcome, recover) =
            select_revocation(world, &request, bytes, digest, fields, |nonce| {
                row.revocation_history.get(&nonce)
            })?;
        if !outcome.repeated {
            if recover {
                let nonce = fields.last_nonce;
                let original = SessionRevocationRecord {
                    original_bytes: fields.last_original.to_vec(),
                    digest: fields.last_digest,
                    result_epoch: fields.last_result,
                };
                row.revocation_history.insert(nonce, original);
            }
            let proof = SessionRevocationRecord {
                original_bytes: bytes.to_vec(),
                digest,
                result_epoch: outcome.result_epoch,
            };
            install_revocation(row, request.revocation_nonce, proof, bytes.to_vec());
        }
        Ok(outcome)
    }

    pub fn spend(
        &mut self,
        actor: [u8; 32],
        epoch: u32,
        before: u64,
        after: u64,
    ) -> Result<(), String> {
        let row = self
            .rows
            .get_mut(&hex::encode(actor))
            .ok_or("unregistered session")?;
        let cert = SessionDelegationCert::decode(&row.certificate_bytes)
            .map_err(|_| "stored session certificate")?;
        if !row.active
            || row.active_epoch != epoch
            || row.cumulative_quota_spend != before
            || after < before
            || after > cert.max_quota_spend
        {
            return Err("session quota/epoch".into());
        }
        row.cumulative_quota_spend = after;
        Ok(())
    }
    pub fn validate(&self, world: [u8; 16]) -> Result<(), String> {
        for (actor, row) in &self.rows {
            let cert = SessionDelegationCert::decode(&row.certificate_bytes)
                .map_err(|_| "stored session encoding")?;
            if *actor != hex::encode(cert.actor_id)
                || cert.world_id != world
                || cert.allowed_scope_mask == 0
                || cert.allowed_scope_mask & !KNOWN_SCOPE_MASK != 0
                || row.cumulative_quota_spend > cert.max_quota_spend
            {
                return Err("stored session binding".into());
            }
            cert.verify(
                row.registered_at_tick,
                cert.session_epoch,
                cert.allowed_scope_mask,
                0,
            )
            .map_err(|_| "stored session signature")?;
            if row.active && row.active_epoch != cert.session_epoch
                || !row.active && Some(row.active_epoch) != cert.session_epoch.checked_add(1)
            {
                return Err("stored session epoch".into());
            }
            if !row.active
                && (row.last_revocation_nonce == 0
                    || row.last_revocation_result_epoch != row.active_epoch)
            {
                return Err("inactive session missing current signed revocation".into());
            }
            if row.last_revocation_nonce == 0
                && (row.last_revocation_digest != [0; 32]
                    || row.last_revocation_result_epoch != 0
                    || !row.last_revocation_bytes.is_empty())
            {
                return Err("stored revocation metadata".into());
            }
            // Validate every durable replay binding, not merely the latest.
            // A forged earlier result must not survive deserialization.
            let mut previous_result = 0;
            for (nonce, stored) in &row.revocation_history {
                let revoke = SessionRevocation::decode(&stored.original_bytes)
                    .map_err(|_| "stored revoke history encoding")?;
                revoke
                    .verify_signature()
                    .map_err(|_| "stored revoke history signature")?;
                if *nonce == 0
                    || *nonce > row.last_revocation_nonce
                    || revoke.revocation_nonce != *nonce
                    || revoke.actor_id != cert.actor_id
                    || revoke.world_id != world
                    || revoke.revoked_epoch.checked_add(1) != Some(stored.result_epoch)
                    || stored.result_epoch > row.active_epoch
                    || stored.result_epoch <= previous_result
                    || stored.digest != *blake3::hash(&stored.original_bytes).as_bytes()
                {
                    return Err("stored revoke history binding".into());
                }
                previous_result = stored.result_epoch;
            }
            if !row.revocation_history.is_empty()
                && !row
                    .revocation_history
                    .contains_key(&row.last_revocation_nonce)
            {
                return Err("stored revoke history missing latest".into());
            }
            if let Some(latest) = row.revocation_history.get(&row.last_revocation_nonce)
                && (latest.original_bytes != row.last_revocation_bytes
                    || latest.digest != row.last_revocation_digest
                    || latest.result_epoch != row.last_revocation_result_epoch)
            {
                return Err("stored last revoke/history mismatch".into());
            }
            if row.last_revocation_nonce > 0 {
                let revoke = SessionRevocation::decode(&row.last_revocation_bytes)
                    .map_err(|_| "stored revoke encoding")?;
                revoke
                    .verify_signature()
                    .map_err(|_| "stored revoke signature")?;
                if revoke.actor_id != cert.actor_id
                    || revoke.world_id != world
                    || revoke.revocation_nonce != row.last_revocation_nonce
                    || Some(row.last_revocation_result_epoch) != revoke.revoked_epoch.checked_add(1)
                    || row.last_revocation_digest
                        != *blake3::hash(&row.last_revocation_bytes).as_bytes()
                    || row.active_epoch < row.last_revocation_result_epoch
                {
                    return Err("stored revoke binding".into());
                }
            }
        }
        Ok(())
    }
}

#[path = "session_delegation_paid.rs"]
mod paid;
pub use paid::{
    PaidSessionAuthorityStep, PreparedSessionRegistryInstall, ReadySessionRegistryInstall,
    SessionActorInstallAllocations, SessionAuthorityChange, SessionAuthorityError,
    SessionAuthorityOriginal, SessionAuthorityPrefix, SessionAuthorityView,
    SessionHistoryInstallAllocations, SessionProofInstallAllocation, SessionQuotaSpend,
    SessionRegistryInstallAllocations,
};
pub(crate) use paid::{SessionRegistryCommitment, prepare_registry_commitment};

#[derive(Clone, Copy)]
struct SessionFields<'a> {
    certificate: &'a [u8],
    epoch: u32,
    active: bool,
    registered_at: u64,
    quota_spent: u64,
    last_nonce: u64,
    last_original: &'a [u8],
    last_digest: [u8; 32],
    last_result: u32,
}

impl<'a> From<&'a SessionDelegationRow> for SessionFields<'a> {
    fn from(row: &'a SessionDelegationRow) -> Self {
        Self {
            certificate: &row.certificate_bytes,
            epoch: row.active_epoch,
            active: row.active,
            registered_at: row.registered_at_tick,
            quota_spent: row.cumulative_quota_spend,
            last_nonce: row.last_revocation_nonce,
            last_original: &row.last_revocation_bytes,
            last_digest: row.last_revocation_digest,
            last_result: row.last_revocation_result_epoch,
        }
    }
}

impl SessionFields<'_> {
    const EMPTY: Self = Self {
        certificate: &[],
        epoch: 0,
        active: false,
        registered_at: 0,
        quota_spent: 0,
        last_nonce: 0,
        last_original: &[],
        last_digest: [0; 32],
        last_result: 0,
    };
}

fn empty_row() -> SessionDelegationRow {
    SessionDelegationRow {
        certificate_bytes: Vec::new(),
        active_epoch: 0,
        active: false,
        cumulative_quota_spend: 0,
        registered_at_tick: 0,
        last_revocation_nonce: 0,
        last_revocation_bytes: Vec::new(),
        last_revocation_digest: [0; 32],
        last_revocation_result_epoch: 0,
        revocation_history: BTreeMap::new(),
    }
}

fn install_registration(
    row: &mut SessionDelegationRow,
    certificate: Vec<u8>,
    epoch: u32,
    tick: u64,
) {
    row.certificate_bytes = certificate;
    row.active_epoch = epoch;
    row.active = true;
    row.cumulative_quota_spend = 0;
    row.registered_at_tick = tick;
}

fn install_revocation(
    row: &mut SessionDelegationRow,
    nonce: u64,
    proof: SessionRevocationRecord,
    latest_original: Vec<u8>,
) {
    row.active_epoch = proof.result_epoch;
    row.active = false;
    row.last_revocation_nonce = nonce;
    row.last_revocation_bytes = latest_original;
    row.last_revocation_digest = proof.digest;
    row.last_revocation_result_epoch = proof.result_epoch;
    row.revocation_history.insert(nonce, proof);
}

fn decode_registration(
    world: [u8; 16],
    bytes: &[u8],
) -> Result<SessionDelegationCert, &'static str> {
    let cert = SessionDelegationCert::decode(bytes).map_err(|_| "session certificate encoding")?;
    if cert.world_id != world
        || cert.allowed_scope_mask == 0
        || cert.allowed_scope_mask & !KNOWN_SCOPE_MASK != 0
    {
        return Err("session world/scope");
    }
    Ok(cert)
}

fn select_registration(
    cert: &SessionDelegationCert,
    bytes: &[u8],
    tick: u64,
    old: Option<SessionFields<'_>>,
) -> Result<AuthorityOutcome, &'static str> {
    if let Some(old) = old {
        if old.certificate == bytes {
            cert.verify(
                old.registered_at,
                cert.session_epoch,
                cert.allowed_scope_mask,
                0,
            )
            .map_err(|_| "stored session certificate")?;
            return Ok(AuthorityOutcome {
                actor: cert.actor_id,
                result_epoch: cert.session_epoch,
                repeated: true,
            });
        }
        let expected = if old.active {
            old.epoch.checked_add(1).ok_or("session epoch exhausted")?
        } else {
            old.epoch
        };
        if cert.session_epoch != expected {
            return Err("session epoch must follow authority");
        }
    } else if cert.session_epoch != 0 {
        return Err("initial session epoch is zero");
    }
    cert.verify(tick, cert.session_epoch, cert.allowed_scope_mask, 0)
        .map_err(|_| "session certificate signature/time")?;
    Ok(AuthorityOutcome {
        actor: cert.actor_id,
        result_epoch: cert.session_epoch,
        repeated: false,
    })
}

fn decode_revocation(
    world: [u8; 16],
    bytes: &[u8],
) -> Result<(SessionRevocation, [u8; 32]), &'static str> {
    let request = SessionRevocation::decode(bytes).map_err(|_| "revocation encoding")?;
    request
        .verify_signature()
        .map_err(|_| "revocation signature")?;
    if request.world_id != world {
        return Err("revocation world");
    }
    Ok((request, *blake3::hash(bytes).as_bytes()))
}

fn select_revocation<'a>(
    world: [u8; 16],
    request: &SessionRevocation,
    bytes: &[u8],
    digest: [u8; 32],
    fields: SessionFields<'_>,
    mut history: impl FnMut(u64) -> Option<&'a SessionRevocationRecord>,
) -> Result<(AuthorityOutcome, bool), &'static str> {
    let outcome = |result_epoch, repeated| AuthorityOutcome {
        actor: request.actor_id,
        result_epoch,
        repeated,
    };
    if let Some(previous) = history(request.revocation_nonce) {
        if previous.digest != digest || previous.original_bytes != bytes {
            return Err("stale revocation nonce/epoch");
        }
        return Ok((outcome(previous.result_epoch, true), false));
    }
    if request.revocation_nonce == fields.last_nonce
        && digest == fields.last_digest
        && fields.last_original == bytes
    {
        return Ok((outcome(fields.last_result, true), false));
    }
    if request.revocation_nonce <= fields.last_nonce
        || !fields.active
        || request.revoked_epoch != fields.epoch
    {
        return Err("stale revocation nonce/epoch");
    }
    let next = fields
        .epoch
        .checked_add(1)
        .ok_or("session epoch exhausted")?;
    let recover = fields.last_nonce > 0 && history(fields.last_nonce).is_none();
    if recover {
        let previous = SessionRevocation::decode(fields.last_original)
            .map_err(|_| "legacy revoke encoding")?;
        previous
            .verify_signature()
            .map_err(|_| "legacy revoke signature")?;
        if previous.world_id != world
            || previous.actor_id != request.actor_id
            || previous.revocation_nonce != fields.last_nonce
            || previous.revoked_epoch.checked_add(1) != Some(fields.last_result)
            || fields.last_result > fields.epoch
            || *blake3::hash(fields.last_original).as_bytes() != fields.last_digest
        {
            return Err("legacy revoke binding");
        }
    }
    Ok((outcome(next, false), recover))
}
