//! A group owns one private World and one native step. Expired originals
//! advance the Host sequence only. Neither starter consumes CAS content.
use super::*;
use oasis7_proto::{
    memory_budget::{MemoryClass, ReservedValue},
    orthogonal_intent::{BlobRefList, MAX_INTENT_BYTES},
};
use oasis7_world_state::control_page_cbor::{ControlPageContext, StageS1OriginalOperation};

pub struct PreparedPaidGroup {
    world: Box<World>,
    journal_start: usize,
    operations: ReservedValue<Vec<StageS1OriginalOperation>>,
    receipts: ReservedValue<Vec<IntentReceipt>>,
    tail_start: usize,
}
impl PreparedPaidGroup {
    pub fn world(&self) -> &World {
        &self.world
    }
    pub fn events(&self) -> &[WorldEvent] {
        &self.world.journal().events[self.journal_start..]
    }
    pub fn operations(&self) -> &[StageS1OriginalOperation] {
        &self.operations
    }
    pub fn receipts(&self) -> &[IntentReceipt] {
        &self.receipts
    }
    pub fn tail(&self) -> std::ops::Range<usize> {
        self.tail_start..self.events().len()
    }
    pub fn install(self) -> (Box<World>, ReservedValue<Vec<IntentReceipt>>) {
        (self.world, self.receipts)
    }
}

enum Admission<'a> {
    Live(Option<&'a BlobRefList>),
    Replay,
}

struct Candidate<'a> {
    intent: VerifiedIntent<'a>,
    original: IntentEnvelope,
    action_id: Option<u64>,
}

impl World {
    pub fn prepare_stage_s1_paid_group<C: FnMut() -> bool>(
        self: Box<Self>,
        wires: &[&[u8]],
        tick: u64,
        lease: Option<&oasis7_cas::verified_retention::AssetLease<'_>>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedPaidGroup, WorldError> {
        self.execute_paid_group(
            wires.iter().copied(),
            tick,
            Admission::Live(lease.map(|v| v.references())),
            ctx,
        )
    }

    pub fn replay_stage_s1_paid_group<C: FnMut() -> bool>(
        self: Box<Self>,
        record: &StageS1OriginalRecord,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedPaidGroup, WorldError> {
        let metadata = record.metadata();
        if metadata.consumed.iter().next().is_some() {
            return Err(invalid("unexpected factory consumption"));
        }
        let group = self.execute_paid_group(
            metadata.operations.iter().map(|op| op.original.as_slice()),
            metadata.tick,
            Admission::Replay,
            ctx,
        )?;
        if group.events() != record.events() || group.tail() != metadata.tail {
            return Err(invalid("group journal differs from durable originals"));
        }
        for (op, actual) in metadata.operations.iter().zip(group.operations()) {
            let (StageS1OriginalReceipt::Intent(saved), StageS1OriginalReceipt::Intent(receipt)) =
                (&op.receipt, &actual.receipt)
            else {
                return Err(invalid("expected intent receipts"));
            };
            if op.kind != actual.kind
                || op.actor != actual.actor
                || op.epoch != actual.epoch
                || op.sequence != actual.sequence
                || op.digest != actual.digest
                || op.ordinal != actual.ordinal
                || op.event_start != actual.event_start
                || op.event_end != actual.event_end
                || op.spend != actual.spend
                || saved != receipt
            {
                return Err(invalid(
                    "paid group operation differs from durable original",
                ));
            }
        }
        Ok(group)
    }

    fn execute_paid_group<'a, C: FnMut() -> bool>(
        mut self: Box<Self>,
        wires: impl ExactSizeIterator<Item = &'a [u8]>,
        tick: u64,
        admission: Admission<'_>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedPaidGroup, WorldError> {
        self.check_stage_s1_gameplay_predecessor()?;
        let count = wires.len();
        if !(2..=128).contains(&count) || tick == 0 || self.pending_actions_len() != 0 {
            return Err(invalid("invalid native factory group"));
        }
        let memory = ctx.memory_budget().clone();
        let reserve = |bytes| {
            memory
                .reserve(bytes, MemoryClass::Ordinary)
                .map_err(|_| invalid("paid group memory"))
        };
        let _temporary = reserve(
            count * (size_of::<Candidate<'_>>() + 4 * MAX_INTENT_BYTES) + size_of::<BlobRefList>(),
        )?;
        let operations_fee = reserve(
            size_of::<Vec<StageS1OriginalOperation>>()
                + count * (size_of::<StageS1OriginalOperation>() + MAX_INTENT_BYTES),
        )?;
        let receipts_fee =
            reserve(size_of::<Vec<IntentReceipt>>() + count * size_of::<IntentReceipt>())?;
        let mut candidates = Vec::with_capacity(count);
        let mut operations = Vec::with_capacity(count);
        let mut receipts = Vec::with_capacity(count);
        if candidates.capacity() != count
            || operations.capacity() != count
            || receipts.capacity() != count
        {
            return Err(invalid("paid group capacity"));
        }
        let journal = JournalBoundary::capture(&self);
        let mut union = BlobRefList::default();
        let mut fresh = false;
        for wire in wires {
            ctx.charge_work(24, (8 * wire.len() + size_of::<Candidate<'_>>()) as u64)
                .map_err(|_| invalid("paid group work"))?;
            let original = decode_intent(wire)?;
            let view = self
                .stage_s1_session_authority(original.world_id, original.actor_id, tick)?
                .ok_or_else(|| invalid("missing group session"))?;
            let intent = VerifiedIntent {
                world_wire_id: original.world_id,
                actor_pubkey: original.actor_id,
                session_epoch: original.session_epoch,
                client_seq: original.client_seq,
                max_tick_expiry: original.max_tick_expiry,
                signed_bytes: wire,
                delegation: DelegationLimits {
                    session_pubkey: view.session_pubkey,
                    certificate_digest: view.certificate_digest,
                    allowed_scope_mask: view.allowed_scope_mask,
                    max_quota_spend: view.max_quota_spend,
                },
            };
            self.validate_stage_s1_prepared_delegation(
                &intent,
                tick,
                SCOPE_GAMEPLAY,
                view.cumulative_quota_spend,
            )?;
            original
                .verify_session_signature_with_key(view.session_pubkey)
                .map_err(|_| invalid("invalid group session signature"))?;
            let action_id = if original.max_tick_expiry < tick {
                None
            } else {
                self.verify_paid_builder(&original, &intent)?;
                for reference in original.blob_refs.iter() {
                    let visits = 1 + union.iter().count() as u64;
                    ctx.charge_work(visits, visits * size_of_val(reference) as u64)
                        .map_err(|_| invalid("factory reference work"))?;
                    let previous = union.iter().find(|item| item.cid == reference.cid);
                    if let Some(item) = previous {
                        if item != reference {
                            return Err(invalid("conflicting group references"));
                        }
                    } else {
                        union
                            .push(*reference)
                            .map_err(|_| invalid("group references"))?;
                    }
                }
                fresh = true;
                Some(self.submit_action(factory_action(&original)?))
            };
            candidates.push(Candidate {
                intent,
                original,
                action_id,
            });
        }
        if let Admission::Live(leased) = admission
            && leased != fresh.then_some(&union)
        {
            return Err(invalid("group lease differs from signed references"));
        }
        if fresh {
            self.step_inner()?;
            journal.events(&self)?;
        }
        let mut cursor = 0;
        for (
            ordinal,
            Candidate {
                intent,
                original,
                action_id,
            },
        ) in candidates.into_iter().enumerate()
        {
            let event_start = cursor;
            let (receipt, spend) = if let Some(id) = action_id {
                let events = journal.events(&self)?;
                let mut start = None;
                for (index, event) in events.iter().enumerate().skip(cursor) {
                    ctx.charge_work(1, size_of::<WorldEvent>() as u64)
                        .map_err(|_| invalid("group event work"))?;
                    if !matches!(
                        event.body,
                        WorldEventBody::Domain(DomainEvent::FactoryBuildStarted { .. })
                    ) {
                        continue;
                    }
                    if event.caused_by != Some(CausedBy::Action(id)) {
                        return Err(invalid("group factory order"));
                    }
                    start = Some(event);
                    cursor = index + 1;
                    break;
                }
                let start = start.ok_or_else(|| invalid("missing group factory start"))?;
                let Action::BuildFactory {
                    builder_agent_id,
                    site_id,
                    spec,
                } = factory_action(&original)?
                else {
                    return Err(invalid("group action"));
                };
                let spend = construction_spend(start, id, &builder_agent_id, &site_id, &spec)?;
                let receipt = make_receipt(&intent, tick, spend, start)?;
                let before = self
                    .stage_s1_session_authority(original.world_id, original.actor_id, tick)?
                    .ok_or_else(|| invalid("group delegation changed"))?
                    .cumulative_quota_spend;
                let after = before
                    .checked_add(spend)
                    .ok_or_else(|| invalid("group quota overflow"))?;
                self.validate_stage_s1_prepared_delegation(&intent, tick, SCOPE_GAMEPLAY, after)?;
                self.capability_revocation_state
                    .session_delegations
                    .spend(intent.actor_pubkey, intent.session_epoch, before, after)
                    .map_err(|_| invalid("group debit"))?;
                (receipt, spend)
            } else {
                (expired_receipt(&original, &intent, tick), 0)
            };
            operations.push(StageS1OriginalOperation {
                kind: StageS1OriginalKind::Intent,
                original: intent.signed_bytes.to_vec(),
                actor: intent.actor_pubkey,
                epoch: intent.session_epoch,
                sequence: intent.client_seq,
                digest: receipt.original_intent_digest,
                receipt: StageS1OriginalReceipt::Intent(receipt.clone()),
                ordinal: ordinal as u32,
                event_start,
                event_end: cursor,
                spend,
            });
            receipts.push(receipt);
        }
        if fresh {
            let tail = &journal.events(&self)?[cursor..];
            ctx.charge_work(tail.len() as u64, size_of_val(tail) as u64)
                .map_err(|_| invalid("group tail work"))?;
            if tail.iter().any(|event| {
                matches!(
                    event.body,
                    WorldEventBody::Domain(DomainEvent::FactoryBuildStarted { .. })
                )
            }) {
                return Err(invalid("unexpected group factory start"));
            }
            self.refresh_capability_authorization_root()?;
        }
        Ok(PreparedPaidGroup {
            world: self,
            journal_start: journal.start,
            operations: operations_fee.retain(operations),
            receipts: receipts_fee.retain(receipts),
            tail_start: cursor,
        })
    }
}
