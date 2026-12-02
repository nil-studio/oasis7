//! Gateway/Stage S1 authority seam. Implementations publish only after WAL sync.
use super::dedup_table::{DedupSlot64, SequenceDecision};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionAuthorityView {
    pub active: bool,
    pub active_session_epoch: u32,
    /// Derived from stored row.active, independently of effective time validity.
    /// None denotes an existing session whose registration epoch is exhausted.
    pub next_registration_epoch: Option<u32>,
    /// Stored last_revocation_nonce.checked_add(1), independent of time validity.
    /// No stored row starts at 1; None on an existing row denotes u64 exhaustion.
    pub next_revocation_nonce: Option<u64>,
    pub session_pubkey: [u8; 32],
    pub certificate_digest: [u8; 32],
    pub allowed_scope_mask: u64,
    pub cumulative_quota_spend: u64,
    pub max_quota_spend: u64,
    pub current_tick: u64,
}
/// Limits come from the verified master-signed certificate, never request claims.
#[derive(Clone, Copy, Debug)]
pub struct DelegationLimits {
    pub session_pubkey: [u8; 32],
    pub certificate_digest: [u8; 32],
    pub allowed_scope_mask: u64,
    pub max_quota_spend: u64,
}
pub struct VerifiedIntent<'a> {
    pub world_wire_id: [u8; 16],
    pub actor_pubkey: [u8; 32],
    pub session_epoch: u32,
    pub client_seq: u64,
    pub max_tick_expiry: u64,
    pub signed_bytes: &'a [u8],
    pub delegation: DelegationLimits,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DurableIntentResult {
    pub current_tick: u64,
    pub slot: DedupSlot64,
    pub repeated: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AuthorityOperationResult {
    pub current_tick: u64,
    pub actor_pubkey: [u8; 32],
    pub session_epoch: u32,
    pub receipt_hash: [u8; 32],
    pub repeated: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResumeView {
    pub current_tick: u64,
    pub slot: Option<DedupSlot64>,
}
#[derive(Debug)]
pub enum HostAdmissionError {
    Invalid(&'static str),
    Unauthorized(&'static str),
    Sequence(SequenceDecision),
    Execution(crate::WorldError),
    Persistence(std::io::Error),
    RecoveryRequired,
}
/// Gateway verifies master/session signatures and derives scope from the action.
/// The host rechecks live registry epoch/key and prepared actual spend under its
/// sole writer, then persists original bytes/receipt before publishing the slot.
/// Authority/resume methods read actual recovered state, never cert assertions.
pub trait StageS1AdmissionHost {
    fn authority_view(
        &self,
        world: [u8; 16],
        actor: [u8; 32],
    ) -> Result<Option<SessionAuthorityView>, HostAdmissionError>;
    fn admit_verified(
        &mut self,
        intent: VerifiedIntent<'_>,
    ) -> Result<DurableIntentResult, HostAdmissionError>;
    /// Authenticated owners may reconcile their older session ledger after rekey.
    fn resume(
        &self,
        world: [u8; 16],
        actor: [u8; 32],
        session_epoch: u32,
    ) -> Result<ResumeView, HostAdmissionError>;
    /// These signed authority operations use the same WAL/event/checkpoint path.
    fn register_session(
        &mut self,
        certificate_bytes: &[u8],
    ) -> Result<AuthorityOperationResult, HostAdmissionError>;
    fn revoke_session(
        &mut self,
        revocation_bytes: &[u8],
    ) -> Result<AuthorityOperationResult, HostAdmissionError>;
}
pub fn actor_key_digest(world: [u8; 16], actor: [u8; 32]) -> [u8; 16] {
    let mut hash = blake3::Hasher::new_derive_key("oasis7.dedup.key.v1");
    hash.update(&world);
    hash.update(&actor);
    let mut digest = [0; 16];
    digest.copy_from_slice(&hash.finalize().as_bytes()[..16]);
    digest
}
