//! Original agent-event fact, allocator and mailbox contribution in one overlay.
//! Acceptance, consensus and cache installation remain outer driver operations.
use super::body::PreparedBodyAttributesUpdate;
#[cfg(test)]
use super::incremental_body::BodyMutationContext;
use super::{
    World,
    incremental_body::{BodyMutationError, write_field_bytes},
};
use crate::{DomainEvent, WorldEvent, WorldEventBody};
#[cfg(test)]
use oasis7_formal_protocol::incremental_value::ValueReadContext;
use oasis7_formal_protocol::{
    incremental_execution::{
        ExecutionError, ExecutionFactKindV1, ExecutionFactRefV1, ExecutionTransaction,
    },
    incremental_state::{MerkleNodeReader, StateNamespaceV1 as Ns},
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::MemoryClass;
pub use oasis7_runtime_paged_plan::world::incremental_body_event::{
    AgentEventContext, AgentEventOriginalSinkV1, AgentEventOriginalStreamV1, AgentEventOriginalV1,
};
pub(super) use oasis7_runtime_paged_plan::world::incremental_body_event::{original, read_fixed};
#[cfg(test)]
use oasis7_wasm_abi::CanonicalCborWorkV1;
use oasis7_world_incremental::incremental_agent_body::{
    AGENT_BODY_VALUE_BYTES, AgentBodyKeyV1, AgentBodyValueV1,
};
use oasis7_world_incremental::incremental_event_fields::*;

impl World {
    /// Stage body-attribute or move state changes and the exact original fact.
    /// No hot journal scan/copy, tick consensus reconstruction or state hash.
    /// The caller supplies a borrowed original envelope and the common txn.
    pub fn contribute_iws_agent_event<
        R: MerkleNodeReader,
        V: ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
        F: FnMut(&mut dyn AgentEventOriginalV1) -> Result<(), BodyMutationError>,
    >(
        &self,
        event: &WorldEvent,
        txn: &mut ExecutionTransaction<'_, R>,
        context: &mut AgentEventContext<'_, V, W, C, F>,
    ) -> Result<(), BodyMutationError> {
        Self::contribute_iws_agent_event_at(self.state.time, event, txn, context)
    }

    pub(super) fn contribute_iws_agent_event_at<
        R: MerkleNodeReader,
        V: ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
        F: FnMut(&mut dyn AgentEventOriginalV1) -> Result<(), BodyMutationError>,
    >(
        now: u64,
        event: &WorldEvent,
        txn: &mut ExecutionTransaction<'_, R>,
        context: &mut AgentEventContext<'_, V, W, C, F>,
    ) -> Result<(), BodyMutationError> {
        txn.contribute(|txn| {
            let WorldEvent {
                id: _,
                time: _,
                caused_by: _,
                body: _,
            } = event;
            let WorldEventBody::Domain(domain) = &event.body else {
                return Err(BodyMutationError::Invalid(
                    "unsupported incremental agent event",
                ));
            };
            let agent_id = match domain {
                DomainEvent::BodyAttributesUpdated { agent_id, .. }
                | DomainEvent::AgentMoved { agent_id, .. } => agent_id,
                _ => {
                    return Err(BodyMutationError::Invalid(
                        "unsupported incremental agent event",
                    ));
                }
            };
            if !txn.uses_budget(context.mutation.memory) {
                return Err(BodyMutationError::Invalid("transaction memory pool"));
            }
            if event.time != now {
                return Err(BodyMutationError::Invalid(
                    "event time differs from reducer clock",
                ));
            }
            // Both supported variants are independent of AgentIntent receipt
            // validation. No journal/cache or borrowed World state is read.
            let sequence = EventSequenceV1::from_canonical_bytes(&read_fixed::<
                EVENT_SEQUENCE_BYTES,
                _,
                _,
                _,
                _,
            >(
                txn,
                Ns::Allocator,
                EVENT_SEQUENCE_KEY_V1,
                context.values,
                &mut context.mutation,
            )?)
            .map_err(BodyMutationError::Invalid)?;
            let (allocated, next, era) = Self::preview_next_event_id(sequence.next, sequence.era);
            if event.id != allocated {
                return Err(BodyMutationError::Invalid("event allocator precondition"));
            }
            let frontier_key =
                MailboxKeyV1::new(agent_id, None).map_err(BodyMutationError::Invalid)?;
            let mut frontier = MailboxFrontierV1::from_canonical_bytes(&read_fixed::<
                MAILBOX_FRONTIER_BYTES,
                _,
                _,
                _,
                _,
            >(
                txn,
                Ns::Scheduler,
                frontier_key.as_bytes(),
                context.values,
                &mut context.mutation,
            )?)
            .map_err(BodyMutationError::Invalid)?;
            let item_key = MailboxKeyV1::new(agent_id, Some(frontier.tail))
                .map_err(BodyMutationError::Invalid)?;
            frontier.tail = frontier
                .tail
                .checked_add(1)
                .ok_or(BodyMutationError::Invalid("mailbox ordinal overflow"))?;
            if txn.read(Ns::Scheduler, item_key.as_bytes())?.is_some() {
                return Err(BodyMutationError::Invalid(
                    "mailbox append position occupied",
                ));
            }

            let original = original::measure(
                event,
                context.mutation.memory,
                &mut context.original_work,
                &mut context.mutation.cancelled,
                context.max_event_bytes,
            )?;
            let id = original.id();

            match domain {
                DomainEvent::BodyAttributesUpdated { view, .. } => {
                    let key = AgentBodyKeyV1::new(agent_id).map_err(BodyMutationError::Invalid)?;
                    let current = AgentBodyValueV1::from_canonical_bytes(&read_fixed::<
                        AGENT_BODY_VALUE_BYTES,
                        _,
                        _,
                        _,
                        _,
                    >(
                        txn,
                        Ns::Business,
                        key.as_bytes(),
                        context.values,
                        &mut context.mutation,
                    )?)
                    .map_err(BodyMutationError::Invalid)?;
                    super::body::validate_body_kernel_view(&current.body_view, view)
                        .map_err(BodyMutationError::Rejected)?;
                    let _prepared_charge = context
                        .mutation
                        .memory
                        .reserve(agent_id.len() + 512, MemoryClass::Ordinary)
                        .map_err(ExecutionError::Memory)?;
                    let prepared = PreparedBodyAttributesUpdate::new(
                        agent_id.clone(),
                        view.clone(),
                        event.time,
                    );
                    prepared.contribute_iws(
                        &current.body_view,
                        current.last_active,
                        txn,
                        &mut context.mutation,
                    )?;
                }
                DomainEvent::AgentMoved { to, .. } => {
                    super::incremental_agent_move::contribute_move(
                        agent_id,
                        to,
                        event.time,
                        txn,
                        context.values,
                        &mut context.mutation,
                    )?;
                }
                _ => unreachable!("event kind was checked before any contribution"),
            }
            let next_ref = write_field_bytes(
                &EventSequenceV1 { next, era }.canonical_bytes(),
                &mut context.mutation,
            )?;
            txn.write(Ns::Allocator, EVENT_SEQUENCE_KEY_V1, Some(next_ref))?;
            let item_ref = write_field_bytes(&mailbox_event_ref_v1(id), &mut context.mutation)?;
            txn.write(Ns::Scheduler, item_key.as_bytes(), Some(item_ref))?;
            let frontier_ref = write_field_bytes(
                &frontier
                    .canonical_bytes()
                    .map_err(BodyMutationError::Invalid)?,
                &mut context.mutation,
            )?;
            txn.write(Ns::Scheduler, frontier_key.as_bytes(), Some(frontier_ref))?;
            let mut producer = original::Producer::new(
                original,
                context.mutation.memory,
                &mut context.original_work,
                &mut context.mutation.cancelled,
            );
            (context.persist_original)(&mut producer)?;
            producer.check_complete()?;
            drop(producer);
            if (context.mutation.cancelled)() {
                return Err(
                    oasis7_formal_protocol::incremental_value::ValueTreeError::Cancelled.into(),
                );
            }
            txn.append_fact(ExecutionFactRefV1 {
                kind: ExecutionFactKindV1::Event,
                id,
            })?;
            if (context.mutation.cancelled)() {
                return Err(
                    oasis7_formal_protocol::incremental_value::ValueTreeError::Cancelled.into(),
                );
            }
            Ok(())
        })
    }
}
#[cfg(test)]
#[path = "incremental_body_event_tests.rs"]
mod tests;
