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
    /// Current row count is DATA for bounded lookup-work admission.
    pub fn len(&self) -> usize {
        self.rows.len()
    }
    pub fn row(&self, actor: [u8; 32]) -> Option<&SessionDelegationRow> {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut key = [0u8; 64];
        for (i, byte) in actor.iter().copied().enumerate() {
            key[2 * i] = HEX[usize::from(byte >> 4)];
            key[2 * i + 1] = HEX[usize::from(byte & 15)];
        }
        let key = std::str::from_utf8(&key).expect("fixed lowercase ASCII hex");
        self.rows.get(key)
    }
    pub fn register(
        &mut self,
        world: [u8; 16],
        bytes: &[u8],
        tick: u64,
    ) -> Result<AuthorityOutcome, String> {
        let cert =
            SessionDelegationCert::decode(bytes).map_err(|_| "session certificate encoding")?;
        if cert.world_id != world
            || cert.allowed_scope_mask == 0
            || cert.allowed_scope_mask & !KNOWN_SCOPE_MASK != 0
        {
            return Err("session world/scope".into());
        }
        let old = self.row(cert.actor_id);
        if old.is_none() && cert.session_epoch != 0 {
            return Err("initial session epoch is zero".into());
        }
        if let Some(old) = old {
            if old.certificate_bytes == bytes {
                cert.verify(
                    old.registered_at_tick,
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
                old.active_epoch
                    .checked_add(1)
                    .ok_or("session epoch exhausted")?
            } else {
                old.active_epoch
            };
            if cert.session_epoch != expected {
                return Err("session epoch must follow authority".into());
            }
        }
        cert.verify(tick, cert.session_epoch, cert.allowed_scope_mask, 0)
            .map_err(|_| "session certificate signature/time")?;
        let (nonce, digest, result, revocation_bytes, revocation_history) =
            old.map_or((0, [0; 32], 0, Vec::new(), BTreeMap::new()), |r| {
                (
                    r.last_revocation_nonce,
                    r.last_revocation_digest,
                    r.last_revocation_result_epoch,
                    r.last_revocation_bytes.clone(),
                    r.revocation_history.clone(),
                )
            });
        self.rows.insert(
            hex::encode(cert.actor_id),
            SessionDelegationRow {
                certificate_bytes: bytes.to_vec(),
                active_epoch: cert.session_epoch,
                active: true,
                cumulative_quota_spend: 0,
                registered_at_tick: tick,
                last_revocation_nonce: nonce,
                last_revocation_bytes: revocation_bytes,
                last_revocation_digest: digest,
                last_revocation_result_epoch: result,
                revocation_history,
            },
        );
        Ok(AuthorityOutcome {
            actor: cert.actor_id,
            result_epoch: cert.session_epoch,
            repeated: false,
        })
    }
    pub fn revoke(&mut self, world: [u8; 16], bytes: &[u8]) -> Result<AuthorityOutcome, String> {
        let request = SessionRevocation::decode(bytes).map_err(|_| "revocation encoding")?;
        request
            .verify_signature()
            .map_err(|_| "revocation signature")?;
        if request.world_id != world {
            return Err("revocation world".into());
        }
        let digest = *blake3::hash(bytes).as_bytes();
        let row = self
            .rows
            .get_mut(&hex::encode(request.actor_id))
            .ok_or("unregistered session")?;
        // Older signed revocation retries must recover their ORIGINAL durable
        // result even after newer epochs and nonces are accepted.
        if let Some(previous) = row.revocation_history.get(&request.revocation_nonce) {
            if previous.digest != digest || previous.original_bytes != bytes {
                return Err("stale revocation nonce/epoch".into());
            }
            return Ok(AuthorityOutcome {
                actor: request.actor_id,
                result_epoch: previous.result_epoch,
                repeated: true,
            });
        }
        // Compatibility with previously persisted rows before history existed.
        if request.revocation_nonce == row.last_revocation_nonce
            && digest == row.last_revocation_digest
            && row.last_revocation_bytes == bytes
        {
            return Ok(AuthorityOutcome {
                actor: request.actor_id,
                result_epoch: row.last_revocation_result_epoch,
                repeated: true,
            });
        }
        if request.revocation_nonce <= row.last_revocation_nonce
            || !row.active
            || request.revoked_epoch != row.active_epoch
        {
            return Err("stale revocation nonce/epoch".into());
        }
        let next = row
            .active_epoch
            .checked_add(1)
            .ok_or("session epoch exhausted")?;
        // A legacy last-only row has one verifiable original, not a complete
        // inferred history. Retain that exact evidence before overwriting it.
        if row.last_revocation_nonce > 0
            && !row
                .revocation_history
                .contains_key(&row.last_revocation_nonce)
        {
            let previous = SessionRevocation::decode(&row.last_revocation_bytes)
                .map_err(|_| "legacy revoke encoding")?;
            previous
                .verify_signature()
                .map_err(|_| "legacy revoke signature")?;
            if previous.world_id != world
                || previous.actor_id != request.actor_id
                || previous.revocation_nonce != row.last_revocation_nonce
                || previous.revoked_epoch.checked_add(1) != Some(row.last_revocation_result_epoch)
                || row.last_revocation_result_epoch > row.active_epoch
                || *blake3::hash(&row.last_revocation_bytes).as_bytes()
                    != row.last_revocation_digest
            {
                return Err("legacy revoke binding".into());
            }
            row.revocation_history.insert(
                row.last_revocation_nonce,
                SessionRevocationRecord {
                    original_bytes: row.last_revocation_bytes.clone(),
                    digest: row.last_revocation_digest,
                    result_epoch: row.last_revocation_result_epoch,
                },
            );
        }
        row.active_epoch = next;
        row.active = false;
        row.last_revocation_nonce = request.revocation_nonce;
        row.last_revocation_bytes = bytes.to_vec();
        row.last_revocation_digest = digest;
        row.last_revocation_result_epoch = next;
        row.revocation_history.insert(
            request.revocation_nonce,
            SessionRevocationRecord {
                original_bytes: bytes.to_vec(),
                digest,
                result_epoch: next,
            },
        );
        Ok(AuthorityOutcome {
            actor: request.actor_id,
            result_epoch: next,
            repeated: false,
        })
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
