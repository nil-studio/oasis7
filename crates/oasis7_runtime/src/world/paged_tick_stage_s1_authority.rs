//! Actual signed Stage S1 authority originals in the provisional Runtime journal.
use super::{ControlPageContext, PagedActionError, TickFrame};
use crate::stage_s1::{
    anchored_writer::QualifiedIntentAppend,
    host_contract::{HostAdmissionError, VerifiedIntent},
    intent_wire::{SignedIntentWireError, verify_current_intent},
};
use crate::world::industrial_control::{IndustrialIdentityMeter, IndustrialIdentityWorkMeter};
use crate::world::paged_actions::effects::paid_world_error;
use crate::world::paged_actions::stage_s1_session_owner::PreparedStageS1SessionWrite;
use crate::world::session_delegation::session_authority_view;
use crate::{CapabilityAuthorizationEvent, World, WorldError, WorldEvent, WorldEventBody};
use oasis7_client_api::orthogonal_response::AuthorityOperation;
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::{
    memory_budget::{MemoryClass, MemoryReservation, ReservedValue},
    orthogonal_intent::{SessionDelegationCert, SessionRevocation, world_wire_id},
};
use oasis7_world_state::{
    control_page_cbor::{
        OwnedTickEvent, StageS1OriginalKind, StageS1OriginalOperation, StageS1OriginalReceipt,
    },
    session_delegation::{
        AuthorityOutcome, PaidSessionAuthorityStep, SessionAuthorityChange, SessionAuthorityError,
        SessionAuthorityOriginal, SessionAuthorityPrefix, SessionAuthorityView,
    },
    util::{JsonHashWorkErrorV1, hash_json_with_work_v1},
};
use std::{mem::size_of, ops::Range};

const MAX_ORIGINALS: usize = 128;

#[derive(Debug)]
pub(super) enum StageS1AuthorityFailure {
    Sequence {
        business_index: usize,
        decision: crate::stage_s1::dedup_table::SequenceDecision,
    },
    Runtime(PagedActionError),
    /// Only the Host's retained original ledger can return a durable ACK.
    Repeated(AuthorityOutcome),
}

impl From<PagedActionError> for StageS1AuthorityFailure {
    fn from(error: PagedActionError) -> Self {
        Self::Runtime(error)
    }
}

pub(super) struct StageS1AuthorityOperation {
    pub(super) register: bool,
    pub(super) ordinal: u32,
    pub(super) original_epoch: u32,
    pub(super) sequence_or_nonce: u64,
    pub(super) original_digest: [u8; 32],
    pub(super) event_range: Range<usize>,
    pub(super) receipt: AuthorityOperation,
}

pub(super) struct PreparedSessionPrefix<'frame> {
    steps: Vec<ReservedValue<PaidSessionAuthorityStep<'frame>>>,
    operations: Vec<StageS1AuthorityOperation>,
    commit_tick: u64,
    wire_id: [u8; 16],
    fee: MemoryReservation,
}

impl PreparedSessionPrefix<'_> {
    pub(super) fn originals(
        &self,
    ) -> impl ExactSizeIterator<Item = (SessionAuthorityOriginal<'_>, &StageS1AuthorityOperation)>
    {
        self.steps
            .iter()
            .zip(&self.operations)
            .map(|(step, operation)| {
                let original = match &step.change {
                    SessionAuthorityChange::Register {
                        certificate_bytes, ..
                    } => SessionAuthorityOriginal::Register(certificate_bytes),
                    SessionAuthorityChange::Revoke { record, .. } => {
                        SessionAuthorityOriginal::Revoke(&record.original_bytes)
                    }
                    SessionAuthorityChange::AlreadyAccepted => {
                        unreachable!("fresh authority prefix")
                    }
                };
                (original, operation)
            })
    }

    /// Export the real authority operations for the future Stage S1 WAL batch.
    /// This is only a prefix: no roots, other operations, events, or install
    /// authority leave here. Authority operations do not spend gameplay quota.
    // dark: #8600
    pub(super) fn prepare_wal_operations<C: FnMut() -> bool>(
        &self,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ReservedValue<Vec<StageS1OriginalOperation>>, PagedActionError> {
        ctx.contribute(|ctx| {
            let count = self.operations.len();
            if count == 0
                || count > MAX_ORIGINALS
                || count != self.steps.len()
                || !self.fee.uses_budget(ctx.memory_budget())
            {
                return Err(PagedActionError::Invalid("Stage S1 WAL authority prefix"));
            }
            ctx.charge_work(count as u64, 0)?;
            let bound = || PagedActionError::Invalid("Stage S1 WAL authority operation bound");
            let backing = count
                .checked_mul(size_of::<StageS1OriginalOperation>())
                .ok_or_else(bound)?;
            let bytes = self.originals().try_fold(backing, |total, (original, _)| {
                let original = match original {
                    SessionAuthorityOriginal::Register(bytes)
                    | SessionAuthorityOriginal::Revoke(bytes) => bytes,
                };
                total.checked_add(original.len()).ok_or_else(bound)
            })?;
            if bytes > maximum {
                return Err(bound());
            }
            ctx.charge_work(count as u64, bytes as u64)?;
            let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
            let mut operations = Vec::new();
            operations.try_reserve_exact(count).map_err(|_| bound())?;
            if operations.capacity() != count {
                return Err(bound());
            }
            self.append_wal_operations(&mut operations, ctx)?;
            Ok(fee.retain(operations))
        })
    }

    // Both the authority-only exporter and the joined FIFO ledger have
    // prepaid the backing and original bytes before calling this helper.
    fn append_wal_operations<C: FnMut() -> bool>(
        &self,
        operations: &mut Vec<StageS1OriginalOperation>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        let bound = || PagedActionError::Invalid("Stage S1 WAL authority operation bound");
        if !operations.is_empty()
            || operations.capacity() < self.steps.len()
            || self.steps.len() != self.operations.len()
            || !self.fee.uses_budget(ctx.memory_budget())
        {
            return Err(bound());
        }
        for (original, operation) in self.originals() {
            ctx.charge_work(1, 0)?;
            let (kind, receipt, bytes) = match original {
                SessionAuthorityOriginal::Register(bytes) => (
                    StageS1OriginalKind::Register,
                    StageS1OriginalReceipt::Register(operation.receipt.clone()),
                    bytes,
                ),
                SessionAuthorityOriginal::Revoke(bytes) => (
                    StageS1OriginalKind::Revoke,
                    StageS1OriginalReceipt::Revoke(operation.receipt.clone()),
                    bytes,
                ),
            };
            let mut original = Vec::new();
            original
                .try_reserve_exact(bytes.len())
                .map_err(|_| bound())?;
            if original.capacity() != bytes.len() {
                return Err(bound());
            }
            original.extend_from_slice(bytes);
            operations.push(StageS1OriginalOperation {
                kind,
                original,
                actor: operation.receipt.actor_pubkey,
                epoch: operation.original_epoch,
                sequence: operation.sequence_or_nonce,
                receipt,
                digest: operation.original_digest,
                ordinal: operation.ordinal,
                event_start: operation.event_range.start,
                event_end: operation.event_range.end,
                spend: 0,
            });
        }
        Ok(())
    }
}

impl<'frame, 'ctx, R, W, C> TickFrame<'frame, '_, '_, 'ctx, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// Admit the signed authority prefix before any business or autonomous event.
    /// The same frame retains the sparse rows needed by later intent preparation.
    // dark: #8600
    pub(super) fn contribute_stage_s1_authority_prefix(
        &mut self,
        commit_tick: u64,
        originals: &[SessionAuthorityOriginal<'_>],
        maximum: usize,
    ) -> Result<(), StageS1AuthorityFailure> {
        if commit_tick == 0
            || originals.len() > MAX_ORIGINALS
            || self.stage_s1_authority.is_some()
            || self.stage_s1_batch.is_some()
        {
            return self
                .contribute(|_| Err(PagedActionError::Invalid("Stage S1 authority prefix order")))
                .map_err(Into::into);
        }
        if originals.is_empty() {
            return Ok(());
        }
        self.ensure_tick_journal_stage()?;
        let stage = self
            .commands
            .stage
            .as_ref()
            .expect("Stage S1 journal Stage");
        let (next, era, count) = stage.stage_s1_authority_event_cursor();
        if count != 0 {
            return self
                .contribute(|_| {
                    Err(PagedActionError::Invalid(
                        "Stage S1 authority must precede business events",
                    ))
                })
                .map_err(Into::into);
        }
        let base = self.base;
        let (prefix, events, _event_backing) = self
            .contribute(|ctx| {
                prepare(
                    base,
                    commit_tick,
                    originals,
                    (next, era),
                    self.clock.time(),
                    maximum,
                    ctx,
                )
            })?
            .map_err(StageS1AuthorityFailure::Repeated)?;
        let stage = self
            .commands
            .stage
            .as_mut()
            .expect("Stage S1 journal Stage");
        stage.reserve_stage_s1_authority_events(events.len())?;
        for event in events {
            stage.append_indexed_stage_s1_authority(self.control, commit_tick, event)?;
        }
        self.stage_s1_authority = Some(prefix);
        Ok(())
    }

    // dark: #8600
    pub(super) fn stage_s1_prepared_authority(&self) -> Option<&PreparedSessionPrefix<'frame>> {
        self.stage_s1_authority.as_ref()
    }

    /// Prepare the final session and fee ownership from this actual signed
    /// prefix. The owner binds the detached write before its durability cut.
    // dark: #8600
    pub(super) fn prepare_stage_s1_session_write(
        &self,
        commit_tick: u64,
        maximum: usize,
    ) -> Result<Option<PreparedStageS1SessionWrite>, PagedActionError> {
        self.contribute(|ctx| {
            let (wire, steps) = self.session_steps_for_tick(commit_tick, ctx)?;
            let (steps, _fee) = step_refs(steps, ctx)?;
            self.require_complete_business()?;
            let spends = self.business_spends(commit_tick, ctx)?;
            let Some(registry) = ctx.prepare_stage_s1_session_install(
                SessionAuthorityPrefix {
                    spends,
                    registry: &self.base.capability_revocation_state.session_delegations,
                    earlier: &steps,
                    world: wire,
                    host_tick: commit_tick,
                },
                maximum,
            )?
            else {
                return Ok(None);
            };
            PreparedStageS1SessionWrite::prepare(
                registry,
                self.stage_s1_session_allocations,
                self.stage_s1_parent_roots,
                maximum,
                ctx,
            )
            .map(Some)
        })
    }

    /// Borrow the actual completed authority prefix and latest command
    /// changes for the Runtime's provisional legacy authorization root.
    // dark: #8600
    pub(super) fn prepare_stage_s1_authorization_root(
        &self,
        commit_tick: u64,
        maximum: usize,
    ) -> Result<ReservedValue<String>, PagedActionError> {
        self.control.with_io(|tx, source, _, ctx| {
            tx.contribute(|tx| {
                ctx.contribute(|ctx| {
                    let (wire, steps) = self.session_steps_for_tick(commit_tick, ctx)?;
                    let (steps, _fee) = step_refs(steps, ctx)?;
                    let sessions = SessionAuthorityPrefix {
                        spends: self.business_spends(commit_tick, ctx)?,
                        registry: &self.base.capability_revocation_state.session_delegations,
                        earlier: &steps,
                        world: wire,
                        host_tick: commit_tick,
                    };
                    self.commands
                        .stage_s1_root(self.base, tx, source, ctx, &sessions, maximum)
                })
            })
        })
    }

    fn session_steps_for_tick(
        &self,
        commit_tick: u64,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<SessionStepsForTick<'_, 'frame>, PagedActionError> {
        match self.stage_s1_authority.as_ref() {
            Some(prefix) => {
                if prefix.commit_tick != commit_tick || !prefix.fee.uses_budget(ctx.memory_budget())
                {
                    return Err(PagedActionError::Invalid(
                        "Stage S1 authority read belongs to a different prefix",
                    ));
                }
                Ok((prefix.wire_id, prefix.steps.as_slice()))
            }
            None => Ok((paid_wire_id(self.base, ctx)?, &[])),
        }
    }

    /// Borrow current authority for business preparation without falling back
    /// to the retained registry after a signed change in this prefix.
    // dark: #8600
    pub(super) fn with_stage_s1_session_authority<T>(
        &self,
        commit_tick: u64,
        actor: [u8; 32],
        use_authority: impl FnOnce(Option<SessionAuthorityView<'_>>) -> Result<T, PagedActionError>,
    ) -> Result<T, PagedActionError> {
        self.with_paid_session_for_tick(commit_tick, actor, |_, latest, _| use_authority(latest))
    }

    /// Recheck the exact signed input against this Frame and the held writer's
    /// next commit position, not an earlier observation or a caller's tick.
    /// The result conveys no current-owner provenance, gameplay/sequence
    /// admission, quota debit, or right to acknowledge or install anything.
    // dark: #8600
    pub(super) fn recheck_stage_s1_intent_session(
        &self,
        writer: &QualifiedIntentAppend<'_>,
        intent: &VerifiedIntent<'_>,
    ) -> Result<(), PagedActionError> {
        let tip = writer.tip();
        let Some(commit_tick) = tip.tick().checked_add(1) else {
            return self
                .contribute(|_| Err(PagedActionError::Invalid("Stage S1 intent tick exhausted")));
        };
        self.with_paid_session_for_tick(commit_tick, intent.actor_pubkey, |wire, latest, ctx| {
            let world_id = &self.base.chain_resource_manifest.world_id;
            let root_world_id = &self.stage_s1_parent_roots.world_id;
            ctx.charge_work(
                3,
                (2 * wire.len() + world_id.len() + root_world_id.len()) as u64,
            )?;
            if wire != tip.world() || root_world_id != world_id {
                return Err(PagedActionError::Invalid("Stage S1 intent writer world"));
            }
            let authority = current_view(latest, wire, intent.actor_pubkey, commit_tick, ctx)?;
            authenticated_refs(wire, intent, authority, ctx).map(|_| ())
        })
    }

    fn with_paid_session_for_tick<T>(
        &self,
        commit_tick: u64,
        actor: [u8; 32],
        use_authority: impl FnOnce(
            [u8; 16],
            Option<SessionAuthorityView<'_>>,
            &mut ControlPageContext<'ctx, C>,
        ) -> Result<T, PagedActionError>,
    ) -> Result<T, PagedActionError> {
        self.contribute(|ctx| {
            let (wire, steps) = self.session_steps_for_tick(commit_tick, ctx)?;
            let (steps, _fee) = step_refs(steps, ctx)?;
            let spends = self.business_spends(commit_tick, ctx)?;
            let latest = ctx.read_stage_s1_session_authority(
                SessionAuthorityPrefix {
                    spends,
                    registry: &self.base.capability_revocation_state.session_delegations,
                    earlier: &steps,
                    world: wire,
                    host_tick: commit_tick,
                },
                actor,
            )?;
            use_authority(wire, latest, ctx)
        })
    }
}

type SessionStepsForTick<'a, 'frame> = (
    [u8; 16],
    &'a [ReservedValue<PaidSessionAuthorityStep<'frame>>],
);

type AuthorityPreparation<'a> = Result<
    (
        PreparedSessionPrefix<'a>,
        Vec<OwnedTickEvent>,
        MemoryReservation,
    ),
    AuthorityOutcome,
>;

fn prepare<'frame>(
    base: &'frame World,
    commit_tick: u64,
    originals: &[SessionAuthorityOriginal<'_>],
    (mut next, mut era): (u64, u64),
    now: u64,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<AuthorityPreparation<'frame>, PagedActionError> {
    ctx.qualify_owned_control_allocations()?;
    let wire_id = paid_wire_id(base, ctx)?;
    let count = originals.len();
    let held_bytes = size_of::<ReservedValue<PaidSessionAuthorityStep<'_>>>()
        .checked_add(size_of::<StageS1AuthorityOperation>())
        .and_then(|bytes| bytes.checked_mul(count))
        .ok_or(PagedActionError::Invalid("Stage S1 authority prefix size"))?;
    if held_bytes > maximum {
        return Err(PagedActionError::Invalid(
            "Stage S1 authority prefix maximum",
        ));
    }
    ctx.charge_work(count as u64, held_bytes as u64)?;
    let fee = ctx
        .memory_budget()
        .reserve(held_bytes, MemoryClass::Ordinary)?;
    let event_backing = ctx
        .memory_budget()
        .reserve(count * size_of::<OwnedTickEvent>(), MemoryClass::Ordinary)?;
    let mut steps = Vec::with_capacity(count);
    let mut operations = Vec::with_capacity(count);
    let mut events = Vec::with_capacity(count);
    for (ordinal, &original) in originals.iter().enumerate() {
        let (register, epoch, sequence) = authority_identity(base, original, ctx)?;
        let (prior, _fee) = step_refs(&steps, ctx)?;
        let prefix = SessionAuthorityPrefix {
            spends: &[],
            registry: &base.capability_revocation_state.session_delegations,
            earlier: &prior,
            world: wire_id,
            host_tick: commit_tick,
        };
        let step = match ctx.prepare_stage_s1_authority_step(prefix, original, maximum) {
            Ok(step) => step,
            Err(SessionAuthorityError::Rule(reason)) => return Err(denied(ctx, reason)?),
            Err(SessionAuthorityError::Control(error)) => return Err(error.into()),
        };
        if step.outcome.repeated {
            return Ok(Err(step.outcome));
        }
        let original = match &step.change {
            SessionAuthorityChange::Register {
                certificate_bytes, ..
            } => certificate_bytes,
            SessionAuthorityChange::Revoke { record, .. } => &record.original_bytes,
            SessionAuthorityChange::AlreadyAccepted => unreachable!("fresh signed authority step"),
        };
        let (id, next_id, next_era) = World::preview_next_event_id(next, era);
        next = next_id;
        era = next_era;
        let event = owned_event(original, register, id, now, commit_tick, maximum, ctx)?;
        // The receipt binds the actual original full canonical event, not
        // merely the signed input digest or a reconstructed body.
        let event_hash = ctx.canonical_sha256(event.value())?;
        ctx.charge_work(1, 64)?;
        let mut receipt_hash = [0; 32];
        hex::decode_to_slice(event_hash.as_bytes(), &mut receipt_hash)
            .map_err(|_| PagedActionError::Invalid("Stage S1 authority receipt hash"))?;
        operations.push(StageS1AuthorityOperation {
            register,
            ordinal: ordinal as u32,
            original_epoch: epoch,
            sequence_or_nonce: sequence,
            original_digest: step.original_digest,
            event_range: ordinal..ordinal + 1,
            receipt: AuthorityOperation {
                actor_pubkey: step.outcome.actor,
                session_epoch: step.outcome.result_epoch,
                commit_tick: commit_tick.into(),
                receipt_hash,
                repeated: false,
            },
        });
        events.push(event);
        steps.push(step);
    }
    Ok(Ok((
        PreparedSessionPrefix {
            steps,
            operations,
            commit_tick,
            wire_id,
            fee,
        },
        events,
        event_backing,
    )))
}

type FundedStepRefs<'a, 'frame> = (
    Vec<&'a ReservedValue<PaidSessionAuthorityStep<'frame>>>,
    MemoryReservation,
);

fn step_refs<'a, 'frame>(
    steps: &'a [ReservedValue<PaidSessionAuthorityStep<'frame>>],
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<FundedStepRefs<'a, 'frame>, PagedActionError> {
    let bytes = steps
        .len()
        .checked_mul(size_of::<&ReservedValue<PaidSessionAuthorityStep<'_>>>())
        .ok_or(PagedActionError::Invalid(
            "Stage S1 borrowed authority size",
        ))?;
    ctx.charge_work(steps.len() as u64, bytes as u64)?;
    let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
    Ok((steps.iter().collect(), fee))
}

fn owned_event(
    original: &[u8],
    register: bool,
    id: u64,
    now: u64,
    commit_tick: u64,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<OwnedTickEvent, PagedActionError> {
    ctx.charge_work(1, original.len() as u64)?;
    let _original_buffer = ctx
        .memory_budget()
        .reserve(original.len(), MemoryClass::Ordinary)?;
    let body = if register {
        CapabilityAuthorizationEvent::SessionDelegationRegistered {
            certificate_bytes: original.to_vec(),
            host_tick: commit_tick,
        }
    } else {
        CapabilityAuthorizationEvent::SessionDelegationRevoked {
            revocation_bytes: original.to_vec(),
            host_tick: commit_tick,
        }
    };
    Ok(ctx.clone_tick_event_graph(
        &WorldEvent {
            id,
            time: now,
            caused_by: None,
            body: WorldEventBody::CapabilityAuthorization(body),
        },
        maximum,
    )?)
}

fn authority_identity(
    base: &World,
    original: SessionAuthorityOriginal<'_>,
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<(bool, u32, u64), PagedActionError> {
    match original {
        SessionAuthorityOriginal::Register(bytes) => {
            ctx.charge_work(1, bytes.len() as u64)?;
            let cert = match SessionDelegationCert::decode(bytes) {
                Ok(cert) => cert,
                Err(_) => return Err(denied(ctx, "session certificate encoding")?),
            };
            if !current_master(base, cert.actor_id, ctx)? {
                return Err(denied(
                    ctx,
                    "session master is not a canonical participant or owner",
                )?);
            }
            Ok((true, cert.session_epoch, u64::from(cert.session_epoch)))
        }
        SessionAuthorityOriginal::Revoke(bytes) => {
            ctx.charge_work(1, bytes.len() as u64)?;
            let revoke = match SessionRevocation::decode(bytes) {
                Ok(revoke) => revoke,
                Err(_) => return Err(denied(ctx, "revocation encoding")?),
            };
            Ok((false, revoke.revoked_epoch, revoke.revocation_nonce))
        }
    }
}

fn paid_wire_id(
    world: &World,
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<[u8; 16], PagedActionError> {
    let manifest = &world.chain_resource_manifest;
    let Some(genesis) = manifest.genesis_ref.as_deref().filter(|s| !s.is_empty()) else {
        return Err(denied(ctx, "session requires canonical world genesis")?);
    };
    if manifest.world_id.is_empty() {
        return Err(denied(ctx, "session requires canonical world identity")?);
    }
    ctx.charge_work(
        1,
        manifest.world_id.len().saturating_add(genesis.len()) as u64,
    )?;
    Ok(world_wire_id(&manifest.world_id, genesis))
}

fn denied(
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    reason: &str,
) -> Result<PagedActionError, PagedActionError> {
    paid_world_error(ctx, reason.len(), || {
        WorldError::CapabilityAuthorizationDenied {
            reason: reason.to_owned(),
        }
    })
}

impl World {
    /// Only fresh registrations consult the current owner. The native
    /// publication path independently validates the same authority.
    pub fn stage_s1_registration_master_eligible<C: FnMut() -> bool>(
        &self,
        actor: [u8; 32],
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool, HostAdmissionError> {
        current_master(self, actor, ctx).map_err(preflight_error)
    }
}

fn preflight_error(error: PagedActionError) -> HostAdmissionError {
    match error {
        PagedActionError::Page(error) => {
            HostAdmissionError::Persistence(std::io::Error::other(error))
        }
        PagedActionError::Execution(error) => {
            HostAdmissionError::Persistence(std::io::Error::other(error))
        }
        PagedActionError::World(error) => HostAdmissionError::Execution(error),
        _ => HostAdmissionError::Invalid("session authority preflight"),
    }
}

fn current_master<C: FnMut() -> bool>(
    base: &World,
    actor: [u8; 32],
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<bool, PagedActionError> {
    let mut key = [0; 64];
    hex::encode_to_slice(actor, &mut key).expect("fixed authority key hex");
    let key = std::str::from_utf8(&key).expect("hex authority key");
    let retained = &base.capability_revocation_state;
    let participants = &retained.participants.bindings;
    ctx.charge_work(
        (participants.len() as u64)
            .saturating_mul(2)
            .saturating_add(1),
        0,
    )?;
    for row in participants.values() {
        ctx.charge_work(
            1,
            row.owner_public_key.len().saturating_add(key.len()) as u64,
        )?;
        if row.owner_public_key == key {
            return Ok(true);
        }
    }
    let manifest = &base.chain_resource_manifest;
    let _binding_fee = ctx.memory_budget().reserve(64, MemoryClass::Ordinary)?;
    let binding = match manifest.genesis_ref.as_deref().filter(|s| !s.is_empty()) {
        Some(genesis) if !manifest.world_id.is_empty() && !manifest.chain_id.is_empty() => {
            let original = (
                "oasis7-world-rule-world-v1",
                &manifest.world_id,
                &manifest.chain_id,
                genesis,
            );
            match hash_json_with_work_v1(&original, &mut |n, b| ctx.charge_work(n, b)) {
                Ok(binding) => Some(binding),
                Err(JsonHashWorkErrorV1::Work(error)) => return Err(error.into()),
                Err(JsonHashWorkErrorV1::Codec(_)) => None,
            }
        }
        _ => None,
    };
    let mut meter = SessionIdentityMeter {
        ctx,
        binding: binding.as_deref(),
    };
    meter.work(
        (retained.agent_identities.len() as u64)
            .saturating_mul(2)
            .saturating_add(1),
        0,
    )?;
    for agent in retained.agent_identities.keys() {
        meter.work(
            (participants.len() as u64)
                .saturating_mul(2)
                .saturating_add(1),
            0,
        )?;
        let mut participant = false;
        for row in participants.values() {
            if meter.text_eq(&row.agent_id, agent)? {
                participant = true;
                break;
            }
        }
        // Native gives a participant's public key precedence over claim
        // authority. Its key would already have matched the first loop.
        if participant {
            continue;
        }
        let Some((identity, _)) =
            base.current_agent_identity_view_with_meter(retained, agent, &mut meter)?
        else {
            continue;
        };
        let Some(owner) = base
            .state
            .resolved_agent_owner_view_with(agent, &mut |n, b| meter.work(n, b))?
        else {
            continue;
        };
        if meter.text_eq(owner.player_id, identity)?
            && let Some(owner_key) = owner.public_key
            && meter.text_eq(owner_key, key)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

struct SessionIdentityMeter<'a, 'ctx, C> {
    ctx: &'a mut ControlPageContext<'ctx, C>,
    binding: Option<&'a str>,
}
impl<C: FnMut() -> bool> IndustrialIdentityWorkMeter for SessionIdentityMeter<'_, '_, C> {
    type Error = PagedActionError;

    fn work(&mut self, visits: u64, bytes: u64) -> Result<(), Self::Error> {
        Ok(self.ctx.charge_work(visits, bytes)?)
    }
}
impl<C: FnMut() -> bool> IndustrialIdentityMeter for SessionIdentityMeter<'_, '_, C> {
    fn world_binding_matches(&mut self, expected: Option<&str>) -> Result<bool, Self::Error> {
        self.work(
            1,
            self.binding
                .map_or(0, str::len)
                .saturating_add(expected.map_or(0, str::len)) as u64,
        )?;
        Ok(self.binding == expected)
    }
}

#[path = "paged_tick_stage_s1_authority_recovery.rs"]
mod original_recovery;

#[path = "paged_tick_stage_s1_batch.rs"]
mod batch;
pub(super) use batch::{Admitted, BatchSource, BusinessLedger, ParentStreams};

type CurrentView = crate::stage_s1::host_contract::SessionAuthorityView;

fn current_view(
    latest: Option<SessionAuthorityView<'_>>,
    wire: [u8; 16],
    actor: [u8; 32],
    tick: u64,
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<CurrentView, PagedActionError> {
    let Some(latest) = latest else {
        return Err(denied(ctx, "unregistered session")?);
    };
    ctx.charge_work(12, 8 * latest.certificate_bytes.len() as u64 + 96)?;
    match session_authority_view(latest, wire, actor, tick) {
        Ok(view) => Ok(view),
        Err(reason) => Err(denied(ctx, reason)?),
    }
}
fn authenticated_refs(
    wire: [u8; 16],
    intent: &VerifiedIntent<'_>,
    view: CurrentView,
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<oasis7_proto::orthogonal_intent::BlobRefList, PagedActionError> {
    match verify_current_intent(wire, intent, view, ctx) {
        Ok(refs) => Ok(refs),
        Err(SignedIntentWireError::Invalid) => {
            Err(PagedActionError::Invalid("signed intent wire binding"))
        }
        Err(SignedIntentWireError::Unauthorized) => {
            Err(denied(ctx, "current session signature/authority")?)
        }
        Err(SignedIntentWireError::Control(e)) => Err(e.into()),
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_tick_stage_s1_authority_tests.rs"]
mod tests;
