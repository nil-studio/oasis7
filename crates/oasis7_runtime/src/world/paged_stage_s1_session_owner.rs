//! Paid ownership of the session registry allocations on the sole Runtime owner.
use super::{PagedActionError, PagedActionWorld};
use oasis7_formal_protocol::incremental_execution::RootSetV1;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation, ReservedValue};
use oasis7_world_state::{
    control_page_cbor::ControlPageContext,
    session_delegation::{
        PreparedSessionRegistryInstall, ReadySessionRegistryInstall,
        SessionActorInstallAllocations, SessionHistoryInstallAllocations,
        SessionRegistryInstallAllocations,
    },
};
use std::{cmp::Ordering, mem::size_of, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum ActorField {
    Certificate,
    LastRevocation,
    HistoryNodes,
    Proof(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum SlotKey {
    Outer,
    Actor([u8; 32], ActorField),
}

struct SessionSlot {
    key: SlotKey,
    paid: Option<MemoryReservation>,
}

#[derive(Default)]
pub(super) struct SessionAllocationBank {
    slots: Vec<SessionSlot>,
    fee: Option<MemoryReservation>,
    revision: u64,
}

struct PreparedSlots {
    replacement: Option<SlotBacking>,
    pool: MemoryBudget,
    source: usize,
    next_revision: u64,
}

struct SlotBacking {
    slots: Vec<SessionSlot>,
    fee: MemoryReservation,
}

pub(super) struct PreparedStageS1SessionWrite {
    registry: PreparedSessionRegistryInstall,
    slots: PreparedSlots,
    source_roots: Arc<ReservedValue<RootSetV1>>,
}

pub(super) struct ReadyStageS1SessionWrite<'a> {
    registry: ReadySessionRegistryInstall<'a>,
    bank: &'a mut SessionAllocationBank,
    slots: PreparedSlots,
}

impl PreparedStageS1SessionWrite {
    // dark: #8600
    pub(super) fn prepare<C: FnMut() -> bool>(
        registry: PreparedSessionRegistryInstall,
        bank: &SessionAllocationBank,
        source_roots: &Arc<ReservedValue<RootSetV1>>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, PagedActionError> {
        let remaining = maximum
            .checked_sub(registry.retained_bytes())
            .ok_or_else(allocation_error)?;
        let slots = bank.prepare(registry.allocation_plan(), remaining, ctx)?;
        Ok(Self {
            registry,
            slots,
            source_roots: Arc::clone(source_roots),
        })
    }
}

impl<R> PagedActionWorld<R> {
    /// Bind the prepared writes to the real Runtime owner before durability.
    /// The integrated Tick still owns the transaction/seal and its WAL cut.
    // dark: #8600
    pub(super) fn bind_stage_s1_session_write<'a, C: FnMut() -> bool>(
        &'a mut self,
        prepared: PreparedStageS1SessionWrite,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ReadyStageS1SessionWrite<'a>, PagedActionError> {
        let owner = self.state_mut();
        let bank = &mut owner.stage_s1_session_allocations;
        ctx.contribute(|ctx| {
            if !owner.memory.same_pool(ctx.memory_budget())
                || !prepared.slots.pool.same_pool(ctx.memory_budget())
                || !Arc::ptr_eq(&owner.roots, &prepared.source_roots)
                || std::ptr::from_ref(&*bank) as usize != prepared.slots.source
                || bank.revision.checked_add(1) != Some(prepared.slots.next_revision)
            {
                return Err(PagedActionError::Invalid(
                    "Stage S1 session allocation owner",
                ));
            }
            Ok(())
        })?;
        let registry = prepared.registry.bind(
            &mut owner.world.capability_revocation_state.session_delegations,
            ctx,
        )?;
        Ok(ReadyStageS1SessionWrite {
            registry,
            bank,
            slots: prepared.slots,
        })
    }
}

impl ReadyStageS1SessionWrite<'_> {
    /// Move the registry and its allocation ownership together. The caller
    /// invokes this only in the already-durable integrated Tick owner transfer.
    // dark: #8600
    pub(super) fn install(self) {
        let allocations = self.registry.install();
        self.slots.install(self.bank, allocations);
    }
}

impl SessionAllocationBank {
    fn prepare<C: FnMut() -> bool>(
        &self,
        plan: &SessionRegistryInstallAllocations,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedSlots, PagedActionError> {
        ctx.qualify_owned_control_allocations()?;
        if self
            .fee
            .as_ref()
            .is_some_and(|fee| !fee.uses_budget(ctx.memory_budget()))
        {
            return Err(PagedActionError::Invalid(
                "Stage S1 retained session allocation pool",
            ));
        }
        let mut previous = None;
        let mut inserted = 0usize;
        let mut incoming_count = 0usize;
        for key in incoming_keys(plan) {
            charge_lookup(ctx, self.slots.len())?;
            if previous.is_some_and(|previous| previous >= key) {
                return Err(PagedActionError::Invalid(
                    "Stage S1 session allocation order",
                ));
            }
            previous = Some(key);
            inserted = checked_add(
                inserted,
                usize::from(
                    self.slots
                        .binary_search_by_key(&key, |slot| slot.key)
                        .is_err(),
                ),
            )?;
            incoming_count = checked_add(incoming_count, 1)?;
        }
        let length = checked_add(self.slots.len(), inserted)?;
        let bytes = if inserted == 0 {
            0
        } else {
            length
                .checked_mul(size_of::<SessionSlot>())
                .ok_or_else(allocation_error)?
        };
        if bytes > maximum {
            return Err(allocation_error());
        }
        let next_revision = self.revision.checked_add(1).ok_or_else(allocation_error)?;
        let relocation_count = if inserted == 0 { 0 } else { self.slots.len() };
        let actual_moves = checked_add(relocation_count, incoming_count)?;
        ctx.charge_work(actual_moves as u64, bytes as u64)?;
        for _ in 0..actual_moves {
            // Infallible relocation of the old and new fees takes these future
            // exact BTree-independent binary searches after the durability gate.
            charge_lookup(ctx, length)?;
        }
        let replacement = if inserted == 0 {
            None
        } else {
            Some(self.prepare_replacement(plan, length, bytes, ctx)?)
        };
        Ok(PreparedSlots {
            replacement,
            pool: ctx.memory_budget().clone(),
            source: std::ptr::from_ref(self) as usize,
            next_revision,
        })
    }

    fn prepare_replacement<C: FnMut() -> bool>(
        &self,
        plan: &SessionRegistryInstallAllocations,
        length: usize,
        bytes: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<SlotBacking, PagedActionError> {
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let mut slots = Vec::with_capacity(length);
        if slots.capacity() != length {
            return Err(allocation_error());
        }
        let mut retained = self.slots.iter().map(|slot| slot.key).peekable();
        let mut incoming = incoming_keys(plan).peekable();
        while let (Some(&old), Some(&new)) = (retained.peek(), incoming.peek()) {
            ctx.charge_work(1, (size_of::<SlotKey>() * 2) as u64)?;
            match old.cmp(&new) {
                Ordering::Less => slots.push(slot(retained.next().expect("peeked old slot"))),
                Ordering::Greater => slots.push(slot(incoming.next().expect("peeked new slot"))),
                Ordering::Equal => {
                    retained.next();
                    slots.push(slot(incoming.next().expect("peeked new slot")));
                }
            }
        }
        for key in retained {
            slots.push(slot(key));
        }
        for key in incoming {
            slots.push(slot(key));
        }
        if slots.len() != length {
            return Err(allocation_error());
        }
        Ok(SlotBacking { slots, fee })
    }
}

fn incoming_keys(plan: &SessionRegistryInstallAllocations) -> impl Iterator<Item = SlotKey> + '_ {
    plan.outer
        .as_ref()
        .map(|_| SlotKey::Outer)
        .into_iter()
        .chain(plan.actors.iter().flat_map(|row| {
            let actor = row.actor;
            [
                row.certificate
                    .as_ref()
                    .map(|_| SlotKey::Actor(actor, ActorField::Certificate)),
                row.last_revocation
                    .as_ref()
                    .map(|_| SlotKey::Actor(actor, ActorField::LastRevocation)),
                row.history
                    .as_ref()
                    .map(|_| SlotKey::Actor(actor, ActorField::HistoryNodes)),
            ]
            .into_iter()
            .flatten()
            .chain(row.history.iter().flat_map(move |history| {
                history
                    .proofs
                    .iter()
                    .map(move |proof| SlotKey::Actor(actor, ActorField::Proof(proof.nonce)))
            }))
        }))
}

impl PreparedSlots {
    fn install(
        self,
        target: &mut SessionAllocationBank,
        allocations: SessionRegistryInstallAllocations,
    ) {
        if let Some(mut replacement) = self.replacement {
            for retained in std::mem::take(&mut target.slots) {
                install_fee(&mut replacement.slots, retained.key, retained.paid);
            }
            target.slots = replacement.slots;
            target.fee = Some(replacement.fee);
        }
        let SessionRegistryInstallAllocations {
            outer,
            actors,
            actor_index: _actor_index,
        } = allocations;
        let slots = &mut target.slots;
        install_fee(slots, SlotKey::Outer, outer);
        for actor in actors {
            let SessionActorInstallAllocations {
                actor,
                certificate,
                last_revocation,
                history,
            } = actor;
            install_fee(
                slots,
                SlotKey::Actor(actor, ActorField::Certificate),
                certificate,
            );
            install_fee(
                slots,
                SlotKey::Actor(actor, ActorField::LastRevocation),
                last_revocation,
            );
            if let Some(history) = history {
                let SessionHistoryInstallAllocations {
                    nodes,
                    proofs,
                    proof_index: _proof_index,
                } = history;
                install_fee(
                    slots,
                    SlotKey::Actor(actor, ActorField::HistoryNodes),
                    Some(nodes),
                );
                for proof in proofs {
                    install_fee(
                        slots,
                        SlotKey::Actor(actor, ActorField::Proof(proof.nonce)),
                        Some(proof.bytes),
                    );
                }
            }
        }
        target.revision = self.next_revision;
    }
}

fn install_fee(slots: &mut [SessionSlot], key: SlotKey, fee: Option<MemoryReservation>) {
    if let Some(fee) = fee {
        let index = slots
            .binary_search_by_key(&key, |slot| slot.key)
            .expect("prepared session allocation slot");
        slots[index].paid = Some(fee);
    }
}

fn slot(key: SlotKey) -> SessionSlot {
    SessionSlot { key, paid: None }
}

fn charge_lookup<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    rows: usize,
) -> Result<(), PagedActionError> {
    let visits = u64::from(usize::BITS - rows.max(1).leading_zeros()) + 2;
    Ok(ctx.charge_work(visits, visits * (size_of::<SlotKey>() * 2) as u64)?)
}

fn checked_add(a: usize, b: usize) -> Result<usize, PagedActionError> {
    a.checked_add(b).ok_or_else(allocation_error)
}

fn allocation_error() -> PagedActionError {
    PagedActionError::Invalid("Stage S1 session allocation backing")
}
