//! Shared exact Stage S1 signed-wire checks. The caller must supply current
//! session data from its own authority and determine the admission outcome.
use super::host_contract::{
    DelegationLimits, HostAdmissionError, SessionAuthorityView, VerifiedIntent,
};
use oasis7_proto::{
    memory_budget::MemoryClass,
    orthogonal_intent::{
        BlobKind, BlobRef, BlobRefList, INTENT_SIGN_DOMAIN, MAX_BLOB_REFS_PER_INTENT,
        MAX_INTENT_BYTES, SCOPE_GAMEPLAY,
    },
};
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};

const ACTION_OFFSET: usize = 76;
const BLOB_REF_BYTES: usize = 37;
const SIGNATURE_BYTES: usize = 64;

#[derive(Debug)]
pub enum SignedIntentWireError {
    Invalid,
    Unauthorized,
    Control(ControlPageError),
}

impl From<ControlPageError> for SignedIntentWireError {
    fn from(error: ControlPageError) -> Self {
        Self::Control(error)
    }
}

use SignedIntentWireError::{Invalid, Unauthorized};

fn array<const N: usize>(bytes: &[u8], at: usize) -> Result<[u8; N], SignedIntentWireError> {
    bytes
        .get(at..at + N)
        .ok_or(Invalid)?
        .try_into()
        .map_err(|_| Invalid)
}

fn has_intent_original_prefix(bytes: &[u8]) -> bool {
    (ACTION_OFFSET + 1 + SIGNATURE_BYTES..=MAX_INTENT_BYTES).contains(&bytes.len())
        && bytes.starts_with(b"O7I1")
}

struct IntentHeader {
    world: [u8; 16],
    actor: [u8; 32],
    epoch: u32,
    sequence: u64,
    expiry: u64,
}

fn intent_header(bytes: &[u8]) -> Result<IntentHeader, SignedIntentWireError> {
    Ok(IntentHeader {
        world: array(bytes, 4)?,
        actor: array(bytes, 20)?,
        epoch: u32::from_le_bytes(array(bytes, 52)?),
        sequence: u64::from_le_bytes(array(bytes, 56)?),
        expiry: u64::from_le_bytes(array(bytes, 64)?),
    })
}

fn intent_tail(bytes: &[u8]) -> Result<(usize, usize, usize), SignedIntentWireError> {
    let action_len = u32::from_le_bytes(array(bytes, 72)?) as usize;
    let refs_at = ACTION_OFFSET.checked_add(action_len).ok_or(Invalid)?;
    let count = usize::from(*bytes.get(refs_at).ok_or(Invalid)?);
    if count > MAX_BLOB_REFS_PER_INTENT {
        return Err(Invalid);
    }
    let signature_at = refs_at
        .checked_add(1)
        .and_then(|n| n.checked_add(count * BLOB_REF_BYTES))
        .ok_or(Invalid)?;
    if signature_at.checked_add(SIGNATURE_BYTES) != Some(bytes.len()) {
        return Err(Invalid);
    }
    Ok((refs_at, count, signature_at))
}

/// Match the fixed signed-original fields to a guarded receipt's own identity.
/// Historical session and action semantics remain with Runtime replay.
// dark: #8600
pub fn retained_intent_has_identity<C: FnMut() -> bool>(
    bytes: &[u8],
    world: [u8; 16],
    actor: [u8; 32],
    epoch: u32,
    sequence: u64,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<bool, ControlPageError> {
    ctx.charge_work(3, ACTION_OFFSET as u64 + 1)?;
    if !has_intent_original_prefix(bytes) || sequence == 0 {
        return Ok(false);
    }
    Ok(intent_header(bytes).is_ok_and(|header| {
        (header.world, header.actor, header.epoch, header.sequence)
            == (world, actor, epoch, sequence)
    }) && intent_tail(bytes).is_ok())
}

impl From<SignedIntentWireError> for HostAdmissionError {
    fn from(failure: SignedIntentWireError) -> Self {
        match failure {
            Invalid => Self::Invalid("signed intent wire binding"),
            Unauthorized => Self::Unauthorized("current session signature/authority"),
            SignedIntentWireError::Control(error) => {
                Self::Persistence(std::io::Error::other(error))
            }
        }
    }
}

/// Inspect the retained registry under a qualified writer for either a
/// gameplay request or a signed registration/revocation. Absence is distinct
/// from a broken binding, failed signature or failed budget.
// dark: #8601
pub fn read_paid_session_authority<C: FnMut() -> bool>(
    world: &crate::World,
    writer: &super::anchored_writer::QualifiedIntentAppend<'_>,
    actor: [u8; 32],
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<SessionAuthorityView>, HostAdmissionError> {
    let writer_world = writer.tip().world();
    let manifest = world.chain_resource_manifest();
    let genesis = manifest.genesis_ref.as_deref().unwrap_or_default();
    // Use the paid registry lookup, including tree comparisons, and
    // account for the complete retained certificate before verifying it.
    ctx.charge_work(
        8,
        (2 * (manifest.world_id.len() + genesis.len()) + 64) as u64,
    )
    .map_err(SignedIntentWireError::Control)?;
    if crate::world::session_delegation::authority_wire_id(world)
        .map_err(HostAdmissionError::Invalid)?
        != writer_world
    {
        return Err(Invalid.into());
    }
    let Some(row) = ctx
        .read_retained_stage_s1_session_authority(
            &world.capability_revocation_state().session_delegations,
            actor,
        )
        .map_err(SignedIntentWireError::Control)?
    else {
        return Ok(None);
    };
    ctx.charge_work(12, 8 * row.certificate_bytes.len() as u64 + 96)
        .map_err(SignedIntentWireError::Control)?;
    let authority = crate::world::session_delegation::session_authority_view(
        row,
        writer_world,
        actor,
        writer.tip().tick(),
    )
    .map_err(HostAdmissionError::Invalid)?;
    Ok(Some(authority))
}

/// Bind an untrusted original to the Runtime session at the current writer
/// height. No caller-supplied certificate or decoded action enters this path.
/// The caller still owns fencing, deduplication and fresh-only asset admission.
// dark: #8601
pub fn authenticate_gameplay_wire<'wire, C: FnMut() -> bool>(
    world: &crate::World,
    writer: &super::anchored_writer::QualifiedIntentAppend<'_>,
    bytes: &'wire [u8],
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(VerifiedIntent<'wire>, BlobRefList), HostAdmissionError> {
    let (intent, refs, _) = authenticate_gameplay_wire_with_spend(world, writer, bytes, ctx)?;
    Ok((intent, refs))
}

/// Read the starting usage from the same retained row that authenticated
/// this wire. No request field or second authority lookup supplies it.
// dark: #8601
pub fn authenticate_gameplay_wire_with_spend<'wire, C: FnMut() -> bool>(
    world: &crate::World,
    writer: &super::anchored_writer::QualifiedIntentAppend<'_>,
    bytes: &'wire [u8],
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(VerifiedIntent<'wire>, BlobRefList, u64), HostAdmissionError> {
    if !has_intent_original_prefix(bytes) {
        return Err(Invalid.into());
    }
    ctx.charge_work(3, ACTION_OFFSET as u64 + 1)
        .map_err(SignedIntentWireError::Control)?;
    let header = intent_header(bytes)?;
    let writer_world = writer.tip().world();
    if header.world != writer_world || header.sequence == 0 {
        return Err(Invalid.into());
    }
    // Bound the trailing region before consulting the registry. The full
    // signature verifier below authenticates these bytes, including expiry.
    intent_tail(bytes)?;
    let authority = read_paid_session_authority(world, writer, header.actor, ctx)?.ok_or(
        HostAdmissionError::Unauthorized("no current gameplay session"),
    )?;
    let intent = VerifiedIntent {
        world_wire_id: writer_world,
        actor_pubkey: header.actor,
        session_epoch: header.epoch,
        client_seq: header.sequence,
        max_tick_expiry: header.expiry,
        signed_bytes: bytes,
        delegation: DelegationLimits {
            session_pubkey: authority.session_pubkey,
            certificate_digest: authority.certificate_digest,
            allowed_scope_mask: authority.allowed_scope_mask,
            max_quota_spend: authority.max_quota_spend,
        },
    };
    let refs = verify_current_intent(writer_world, &intent, authority, ctx)?;
    Ok((intent, refs, authority.cumulative_quota_spend))
}

/// Verify the original fixed fields and strict signature against current data
/// supplied by the caller. This neither establishes the authority source nor
/// admits an action. Returned refs are signed request DATA, never a lease.
// dark: #8600
pub fn verify_current_intent<C: FnMut() -> bool>(
    actual_world: [u8; 16],
    intent: &VerifiedIntent<'_>,
    authority: SessionAuthorityView,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<BlobRefList, SignedIntentWireError> {
    let bytes = intent.signed_bytes;
    if !has_intent_original_prefix(bytes) {
        return Err(Invalid);
    }
    ctx.charge_work(1, bytes.len() as u64)?;
    let IntentHeader {
        world,
        actor,
        epoch,
        sequence,
        expiry,
    } = intent_header(bytes)?;
    if world != actual_world
        || world != intent.world_wire_id
        || actor != intent.actor_pubkey
        || epoch != intent.session_epoch
        || sequence == 0
        || sequence != intent.client_seq
        || expiry != intent.max_tick_expiry
    {
        return Err(Invalid);
    }
    let (refs_at, count, signature_at) = intent_tail(bytes)?;
    if !authority.active
        || authority.active_session_epoch != epoch
        || authority.session_pubkey != intent.delegation.session_pubkey
        || authority.certificate_digest != intent.delegation.certificate_digest
        || authority.allowed_scope_mask != intent.delegation.allowed_scope_mask
        || authority.max_quota_spend != intent.delegation.max_quota_spend
        || authority.allowed_scope_mask & SCOPE_GAMEPLAY == 0
        || authority.cumulative_quota_spend > authority.max_quota_spend
    {
        return Err(Unauthorized);
    }
    ctx.charge_work(count as u64, 0)?;
    let mut refs = BlobRefList::default();
    for i in 0..count {
        let at = refs_at + 1 + i * BLOB_REF_BYTES;
        let kind = match bytes[at + 36] {
            1 => BlobKind::WasmModule,
            2 => BlobKind::Blueprint,
            3 => BlobKind::AgentArchive,
            _ => return Err(Invalid),
        };
        refs.push(BlobRef {
            cid: array(bytes, at)?,
            byte_len: u32::from_le_bytes(array(bytes, at + 32)?),
            kind,
        })
        .map_err(|_| Invalid)?;
    }
    let signature = ed25519_dalek::Signature::from_bytes(&array(bytes, signature_at)?);
    let verified = ctx.contribute(|ctx| -> Result<bool, ControlPageError> {
        let length = INTENT_SIGN_DOMAIN.len() + signature_at;
        // Prepay construction of the domain-prefixed message and its hash.
        ctx.charge_work(1, 2 * length as u64)?;
        let Ok(key) = ed25519_dalek::VerifyingKey::from_bytes(&authority.session_pubkey) else {
            return Ok(false);
        };
        if key.is_weak() {
            return Ok(false);
        }
        let _fee = ctx.memory_budget().reserve(length, MemoryClass::Ordinary)?;
        let mut message = Vec::new();
        message
            .try_reserve_exact(length)
            .map_err(|_| ControlPageError::Invalid("Stage S1 intent signature allocation"))?;
        if message.capacity() != length {
            return Err(ControlPageError::Invalid(
                "Stage S1 intent signature capacity",
            ));
        }
        message.extend_from_slice(INTENT_SIGN_DOMAIN);
        message.extend_from_slice(&bytes[..signature_at]);
        Ok(key.verify_strict(&message, &signature).is_ok())
    })?;
    if !verified {
        return Err(Unauthorized);
    }
    // Expired intent is intentionally left for Runtime's original expired-no-op
    // outcome, so its sequence is durably consumed exactly once under the writer.
    Ok(refs)
}

/// Canonical transport precheck. No World reference or copy escapes this loan.
/// A writer must still authenticate again at its own qualified parent.
// dark: #8601
pub struct SessionReader<'a> {
    world: &'a crate::World,
    tick: u64,
}
impl<'a> SessionReader<'a> {
    pub fn at_host_tick(world: &'a crate::World, tick: u64) -> Self {
        Self { world, tick }
    }
    pub fn identity(&self) -> (&str, Option<&str>) {
        let manifest = self.world.chain_resource_manifest();
        (&manifest.world_id, manifest.genesis_ref.as_deref())
    }
    pub fn tick(&self) -> u64 {
        self.tick
    }
    pub fn view(
        &self,
        world: [u8; 16],
        actor: [u8; 32],
    ) -> Result<Option<SessionAuthorityView>, crate::WorldError> {
        self.world
            .stage_s1_session_authority(world, actor, self.tick)
    }
}

impl oasis7_proto::orthogonal_intent::OrthogonalSessionWorld for crate::World {
    fn session_world_identity(&self) -> (&str, Option<&str>) {
        let manifest = self.chain_resource_manifest();
        (&manifest.world_id, manifest.genesis_ref.as_deref())
    }

    fn session_authority_view_at_host_tick(
        &self,
        world: [u8; 16],
        actor: [u8; 32],
        tick: u64,
    ) -> Result<Option<SessionAuthorityView>, String> {
        self.stage_s1_session_authority(world, actor, tick)
            .map_err(|e| format!("{e:?}"))
    }

    fn as_dyn_session_world(&self) -> &dyn oasis7_proto::orthogonal_intent::OrthogonalSessionWorld {
        self
    }
}

impl<'a> From<SessionReader<'a>> for oasis7_proto::orthogonal_intent::OrthogonalSessionLoan<'a> {
    fn from(reader: SessionReader<'a>) -> Self {
        Self::new(reader.world, reader.tick)
    }
}
