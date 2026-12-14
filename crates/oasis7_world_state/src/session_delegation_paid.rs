//! Funded sparse preparation of the signed session authority prefix.
use super::*;
#[path = "session_delegation_commitment.rs"]
mod commitment;
use crate::control_page_cbor::{ControlPageContext, ControlPageError};
pub(crate) use commitment::{SessionRegistryCommitment, prepare_registry_commitment};
#[path = "session_delegation_install.rs"]
mod install;
pub use install::{
    PreparedSessionRegistryInstall, ReadySessionRegistryInstall, SessionActorInstallAllocations,
    SessionHistoryInstallAllocations, SessionProofInstallAllocation,
    SessionRegistryInstallAllocations,
};
use oasis7_formal_protocol::incremental_value::ValueTreeError;
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
use std::{marker::PhantomData, mem::size_of};

#[derive(Clone, Copy)]
pub enum SessionAuthorityOriginal<'a> {
    Register(&'a [u8]),
    Revoke(&'a [u8]),
}

impl<'a> SessionAuthorityOriginal<'a> {
    fn parts(self) -> (u8, &'a [u8]) {
        match self {
            Self::Register(bytes) => (1, bytes),
            Self::Revoke(bytes) => (2, bytes),
        }
    }
}

/// Actual sparse retained fields of one accepted original.
#[derive(Debug)]
pub enum SessionAuthorityChange {
    AlreadyAccepted,
    Register {
        certificate_bytes: Vec<u8>,
        registered_at_tick: u64,
        active_epoch: u32,
    },
    Revoke {
        nonce: u64,
        record: SessionRevocationRecord,
        /// Recover the single authenticated last-only legacy record before it
        /// ceases to be current. Other retained history is borrowed.
        recover_legacy: Option<(u64, SessionRevocationRecord)>,
    },
}

/// A paid original can be read by a later command in the same ordered prefix.
#[derive(Debug)]
pub struct PaidSessionAuthorityStep<'registry> {
    pub outcome: AuthorityOutcome,
    pub original_digest: [u8; 32],
    pub change: SessionAuthorityChange,
    registry: usize,
    parent: [u8; 32],
    link: [u8; 32],
    world: [u8; 16],
    host_tick: u64,
    _registry_loan: PhantomData<&'registry SessionDelegationRegistry>,
}

/// One ordered business debit after the authority originals. Runtime binds
/// each amount to the corresponding native event before lending this slice.
#[derive(Clone, Copy, Debug)]
pub struct SessionQuotaSpend {
    pub actor: [u8; 32],
    pub epoch: u32,
    pub before: u64,
    pub amount: u64,
}

pub struct SessionAuthorityPrefix<'registry, 'prefix> {
    pub spends: &'prefix [SessionQuotaSpend],
    pub registry: &'registry SessionDelegationRegistry,
    pub earlier: &'prefix [&'prefix ReservedValue<PaidSessionAuthorityStep<'registry>>],
    pub world: [u8; 16],
    pub host_tick: u64,
}

/// The latest authority over the retained row and the admitted originals.
pub struct SessionAuthorityView<'a> {
    pub certificate_bytes: &'a [u8],
    pub active_epoch: u32,
    pub active: bool,
    pub registered_at_tick: u64,
    pub cumulative_quota_spend: u64,
    pub last_revocation_nonce: u64,
}

impl<'a> From<&'a SessionDelegationRow> for SessionAuthorityView<'a> {
    fn from(row: &'a SessionDelegationRow) -> Self {
        Self {
            certificate_bytes: &row.certificate_bytes,
            active_epoch: row.active_epoch,
            active: row.active,
            registered_at_tick: row.registered_at_tick,
            cumulative_quota_spend: row.cumulative_quota_spend,
            last_revocation_nonce: row.last_revocation_nonce,
        }
    }
}

#[derive(Debug)]
pub enum SessionAuthorityError {
    Rule(&'static str),
    Control(ControlPageError),
}

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// Read a retained session directly, with the native paid key lookup.
    // dark: #8601
    pub fn read_retained_stage_s1_session_authority<'a>(
        &mut self,
        registry: &'a SessionDelegationRegistry,
        actor: [u8; 32],
    ) -> Result<Option<SessionAuthorityView<'a>>, ControlPageError> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            Ok(retained_row(registry, actor, ctx)?.map(SessionAuthorityView::from))
        })
    }

    /// Lend the state the next paid operation sees, including quota resets and
    /// revocations. The caller verifies the current business authorization.
    // dark: #8600
    pub fn read_stage_s1_session_authority<'a>(
        &mut self,
        prefix: SessionAuthorityPrefix<'a, 'a>,
        actor: [u8; 32],
    ) -> Result<Option<SessionAuthorityView<'a>>, ControlPageError> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            qualify_prefix(&prefix, ctx)?;
            let (_, latest) = effective(&prefix, actor, ctx)?;
            Ok(latest.map(|row| SessionAuthorityView {
                certificate_bytes: row.certificate,
                active_epoch: row.epoch,
                active: row.active,
                registered_at_tick: row.registered_at,
                cumulative_quota_spend: row.quota_spent,
                last_revocation_nonce: row.last_nonce,
            }))
        })
    }

    /// The Runtime caller checks current master eligibility independently.
    /// The paid prefix verifies signed bytes and reads earlier authority
    /// changes without copying the registry or a retained history.
    // dark: #8600
    pub fn prepare_stage_s1_authority_step<'registry>(
        &mut self,
        prefix: SessionAuthorityPrefix<'registry, '_>,
        original: SessionAuthorityOriginal<'_>,
        maximum_owned_bytes: usize,
    ) -> Result<ReservedValue<PaidSessionAuthorityStep<'registry>>, SessionAuthorityError> {
        match self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            if prefix.earlier.len() >= 128 || !prefix.spends.is_empty() {
                return Err(ControlPageError::Invalid(
                    "ordered session authority prefix size or tick",
                ));
            }
            let source = std::ptr::from_ref(prefix.registry) as usize;
            let parent = qualify_prefix(&prefix, ctx)?;
            let (tag, bytes) = original.parts();
            // Signed originals have fixed-width encodings. Account for parsing,
            // the signature's message and each exact original comparison.
            ctx.charge_work(8, (bytes.len() as u64).saturating_mul(8))?;
            let digest = *blake3::hash(bytes).as_bytes();
            let (outcome, plan) = match select_paid(&prefix, original, bytes, ctx)? {
                Ok(value) => value,
                Err(reason) => return Ok(Err(reason)),
            };
            let data = plan.allocation_bytes()?;
            let owned = size_of::<PaidSessionAuthorityStep<'_>>()
                .checked_add(data)
                .ok_or_else(limit)?;
            if owned > maximum_owned_bytes {
                return Err(limit());
            }
            ctx.charge_work(2, owned as u64)?;
            let fee = ctx.memory_budget().reserve(owned, MemoryClass::Ordinary)?;
            let mut hash = blake3::Hasher::new_derive_key("oasis7.stage-s1.session-prefix.v1");
            hash.update(&parent);
            hash.update(&prefix.world);
            hash.update(&prefix.host_tick.to_le_bytes());
            hash.update(&[tag]);
            hash.update(&digest);
            Ok(Ok(fee.retain(PaidSessionAuthorityStep {
                outcome,
                original_digest: digest,
                change: plan.materialize(),
                registry: source,
                parent,
                link: *hash.finalize().as_bytes(),
                world: prefix.world,
                host_tick: prefix.host_tick,
                _registry_loan: PhantomData,
            })))
        }) {
            Ok(Ok(step)) => Ok(step),
            Ok(Err(reason)) => Err(SessionAuthorityError::Rule(reason)),
            Err(error) => Err(SessionAuthorityError::Control(error)),
        }
    }
}

fn qualify_prefix(
    prefix: &SessionAuthorityPrefix<'_, '_>,
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<[u8; 32], ControlPageError> {
    if prefix.host_tick == 0
        || prefix.earlier.len() > 128
        || prefix.spends.len() > 128 - prefix.earlier.len()
    {
        return Err(ControlPageError::Invalid(
            "ordered session authority prefix size or tick",
        ));
    }
    let source = std::ptr::from_ref(prefix.registry) as usize;
    let mut parent = [0; 32];
    for prior in prefix.earlier {
        ctx.charge_work(1, 96)?;
        if !prior.uses_budget(ctx.memory_budget())
            || prior.registry != source
            || prior.parent != parent
            || prior.world != prefix.world
            || prior.host_tick != prefix.host_tick
        {
            return Err(ControlPageError::Invalid(
                "ordered session authority prefix source",
            ));
        }
        parent = prior.link;
    }
    Ok(parent)
}

fn limit() -> ControlPageError {
    ValueTreeError::ResourceLimited("paid session authority step").into()
}

enum Plan<'a> {
    Repeat,
    Register {
        bytes: &'a [u8],
        tick: u64,
        epoch: u32,
    },
    Revoke {
        bytes: &'a [u8],
        digest: [u8; 32],
        nonce: u64,
        result: u32,
        recover: Option<SessionFields<'a>>,
    },
}

impl Plan<'_> {
    fn allocation_bytes(&self) -> Result<usize, ControlPageError> {
        match self {
            Self::Repeat => Ok(0),
            Self::Register { bytes, .. } => Ok(bytes.len()),
            Self::Revoke { bytes, recover, .. } => bytes
                .len()
                .checked_add(recover.map_or(0, |old| old.last_original.len()))
                .ok_or_else(limit),
        }
    }

    fn materialize(self) -> SessionAuthorityChange {
        match self {
            Self::Repeat => SessionAuthorityChange::AlreadyAccepted,
            Self::Register { bytes, tick, epoch } => SessionAuthorityChange::Register {
                certificate_bytes: bytes.to_vec(),
                registered_at_tick: tick,
                active_epoch: epoch,
            },
            Self::Revoke {
                bytes,
                digest,
                nonce,
                result,
                recover,
            } => SessionAuthorityChange::Revoke {
                nonce,
                record: SessionRevocationRecord {
                    original_bytes: bytes.to_vec(),
                    digest,
                    result_epoch: result,
                },
                recover_legacy: recover.map(|old| {
                    (
                        old.last_nonce,
                        SessionRevocationRecord {
                            original_bytes: old.last_original.to_vec(),
                            digest: old.last_digest,
                            result_epoch: old.last_result,
                        },
                    )
                }),
            },
        }
    }
}

type Selection<'a> = Result<(AuthorityOutcome, Plan<'a>), &'static str>;

fn select_paid<'a>(
    prefix: &SessionAuthorityPrefix<'a, 'a>,
    original: SessionAuthorityOriginal<'a>,
    bytes: &'a [u8],
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<Selection<'a>, ControlPageError> {
    match original {
        SessionAuthorityOriginal::Register(_) => {
            let cert = match decode_registration(prefix.world, bytes) {
                Ok(cert) => cert,
                Err(reason) => return Ok(Err(reason)),
            };
            let (_, old) = effective(prefix, cert.actor_id, ctx)?;
            if let Some(old) = old {
                ctx.charge_work(1, old.certificate.len() as u64)?;
            }
            Ok(
                select_registration(&cert, bytes, prefix.host_tick, old).map(|outcome| {
                    let plan = if outcome.repeated {
                        Plan::Repeat
                    } else {
                        Plan::Register {
                            bytes,
                            tick: prefix.host_tick,
                            epoch: outcome.result_epoch,
                        }
                    };
                    (outcome, plan)
                }),
            )
        }
        SessionAuthorityOriginal::Revoke(_) => {
            let (revocation, digest) = match decode_revocation(prefix.world, bytes) {
                Ok(decoded) => decoded,
                Err(reason) => return Ok(Err(reason)),
            };
            let (retained, Some(old)) = effective(prefix, revocation.actor_id, ctx)? else {
                return Ok(Err("unregistered session"));
            };
            let repeated = history(
                prefix,
                retired(retained),
                revocation.actor_id,
                revocation.revocation_nonce,
                ctx,
            )?;
            let previous = if old.last_nonce == revocation.revocation_nonce {
                repeated
            } else {
                history(
                    prefix,
                    retired(retained),
                    revocation.actor_id,
                    old.last_nonce,
                    ctx,
                )?
            };
            ctx.charge_work(
                4,
                old.last_original
                    .len()
                    .saturating_mul(4)
                    .saturating_add(repeated.map_or(0, |p| p.original_bytes.len()))
                    as u64,
            )?;
            Ok(
                select_revocation(prefix.world, &revocation, bytes, digest, old, |nonce| {
                    if nonce == revocation.revocation_nonce {
                        repeated
                    } else {
                        previous
                    }
                })
                .map(|(outcome, recover)| {
                    let plan = if outcome.repeated {
                        Plan::Repeat
                    } else {
                        Plan::Revoke {
                            bytes,
                            digest,
                            nonce: revocation.revocation_nonce,
                            result: outcome.result_epoch,
                            recover: recover.then_some(old),
                        }
                    };
                    (outcome, plan)
                }),
            )
        }
    }
}

fn retired(row: Option<&SessionDelegationRow>) -> Option<&BTreeMap<u64, SessionRevocationRecord>> {
    row.map(|row| &row.revocation_history)
}

fn retained_row<'a>(
    registry: &'a SessionDelegationRegistry,
    actor: [u8; 32],
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<Option<&'a SessionDelegationRow>, ControlPageError> {
    let mut key = [0; 64];
    hex::encode_to_slice(actor, &mut key).expect("fixed session actor hex");
    let key = std::str::from_utf8(&key).expect("hex session actor");
    lookup(ctx, registry.rows.len(), key.len())?;
    Ok(registry.rows.get(key))
}

fn effective<'a>(
    prefix: &SessionAuthorityPrefix<'a, 'a>,
    actor: [u8; 32],
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<(Option<&'a SessionDelegationRow>, Option<SessionFields<'a>>), ControlPageError> {
    let base = retained_row(prefix.registry, actor, ctx)?;
    let mut old = base.map(SessionFields::from);
    for step in prefix.earlier {
        ctx.charge_work(1, actor.len() as u64)?;
        if step.outcome.actor != actor {
            continue;
        }
        match &step.change {
            SessionAuthorityChange::AlreadyAccepted => {}
            SessionAuthorityChange::Register {
                certificate_bytes,
                registered_at_tick,
                active_epoch,
            } => {
                let mut fields = old.unwrap_or(SessionFields::EMPTY);
                fields.certificate = certificate_bytes;
                fields.registered_at = *registered_at_tick;
                fields.quota_spent = 0;
                fields.epoch = *active_epoch;
                fields.active = true;
                old = Some(fields);
            }
            SessionAuthorityChange::Revoke { nonce, record, .. } => {
                let fields = old.as_mut().expect("validated staged revocation");
                fields.epoch = record.result_epoch;
                fields.active = false;
                fields.last_nonce = *nonce;
                fields.last_original = &record.original_bytes;
                fields.last_digest = record.digest;
                fields.last_result = record.result_epoch;
            }
        }
    }
    // Validate the exact running balance, including retained-only actors.
    // The same fold feeds the legacy commitment, sparse reads and native install.
    for spend in prefix.spends {
        ctx.charge_work(1, size_of::<SessionQuotaSpend>() as u64)?;
        if spend.actor != actor {
            continue;
        }
        let denied = || ControlPageError::Invalid("Stage S1 session quota or epoch");
        let row = old.as_mut().ok_or_else(denied)?;
        if !row.active
            || row.epoch != spend.epoch
            || row.quota_spent != spend.before
            || row.registered_at > prefix.host_tick
        {
            return Err(denied());
        }
        let after = spend.before.checked_add(spend.amount).ok_or_else(denied)?;
        ctx.charge_work(12, 8 * row.certificate.len() as u64 + 96)?;
        let cert = SessionDelegationCert::decode_borrowed(row.certificate).map_err(|_| denied())?;
        if cert.certificate().actor_id != actor || cert.certificate().world_id != prefix.world {
            return Err(denied());
        }
        cert.verify(
            prefix.host_tick,
            spend.epoch,
            oasis7_proto::orthogonal_intent::SCOPE_GAMEPLAY,
            after,
        )
        .map_err(|_| denied())?;
        row.quota_spent = after;
    }
    Ok((base, old))
}

fn history<'a>(
    prefix: &SessionAuthorityPrefix<'a, 'a>,
    retained: Option<&'a BTreeMap<u64, SessionRevocationRecord>>,
    actor: [u8; 32],
    nonce: u64,
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<Option<&'a SessionRevocationRecord>, ControlPageError> {
    for step in prefix.earlier.iter().rev() {
        ctx.charge_work(1, 40)?;
        if step.outcome.actor == actor
            && let SessionAuthorityChange::Revoke {
                nonce: current,
                record,
                recover_legacy,
            } = &step.change
        {
            if *current == nonce {
                return Ok(Some(record));
            }
            if let Some((saved_nonce, saved)) = recover_legacy
                && *saved_nonce == nonce
            {
                return Ok(Some(saved));
            }
        }
    }
    let Some(retained) = retained else {
        return Ok(None);
    };
    lookup(ctx, retained.len(), size_of::<u64>())?;
    Ok(retained.get(&nonce))
}

fn lookup(
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    count: usize,
    width: usize,
) -> Result<(), ControlPageError> {
    let comparisons = u64::from(usize::BITS - count.max(1).leading_zeros()) * 12;
    ctx.charge_work(comparisons, comparisons.saturating_mul(width as u64))
}

#[cfg(test)]
#[path = "session_delegation_paid_tests.rs"]
mod tests;
