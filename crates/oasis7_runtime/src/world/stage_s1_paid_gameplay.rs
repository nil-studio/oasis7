//! A native factory start or expired intent held privately until Stage S1 durability.
use super::World;
use crate::{
    Action, CapabilityAuthorizationEvent, CausedBy, DomainEvent, FactoryModuleSpec, WorldError,
    WorldEvent, WorldEventBody,
    stage_s1::host_contract::{DelegationLimits, VerifiedIntent},
};
use oasis7_client_api::{
    gameplay_actions::{
        ACTION_BUILD_ASSEMBLER_MK1, ACTION_BUILD_SMELTER_MK1, FACTORY_ASSEMBLER_MK1,
        FACTORY_SMELTER_MK1,
    },
    orthogonal_response::IntentReceipt,
};
use oasis7_proto::orthogonal_intent::{
    IntentEnvelope, SCOPE_GAMEPLAY, SessionDelegationCert, SessionRevocation,
};
use oasis7_world_state::control_page_cbor::{
    StageS1OriginalKind, StageS1OriginalReceipt, StageS1OriginalRecord,
};

const ASSEMBLER_SITE: &str = "site-assembler";
const SMELTER_SITE: &str = "site-smelter";

/// The sole World and its actual native after-image, prepared ahead of WAL sync.
/// Once preparation begins, failure requires recovering the predecessor.
pub struct PreparedPaidGameplay {
    world: Box<World>,
    journal_start: usize,
    receipt: IntentReceipt,
    spend: u64,
}

impl PreparedPaidGameplay {
    pub fn events(&self) -> &[WorldEvent] {
        &self.world.journal().events[self.journal_start..]
    }

    pub fn receipt(&self) -> &IntentReceipt {
        &self.receipt
    }

    pub fn spend(&self) -> u64 {
        self.spend
    }

    pub fn world(&self) -> &World {
        &self.world
    }

    /// The sole writer calls this after confirming the durable original.
    pub fn install(self) -> Box<World> {
        self.world
    }
}

/// Registration and revocation share the same single-event install boundary.
pub type PreparedPaidSessionRegistration = PreparedPaidSessionChange;

/// A native authority after-image held by the sole Host writer.
pub struct PreparedPaidSessionChange {
    world: Box<World>,
    journal_start: usize,
}

impl PreparedPaidSessionChange {
    pub fn events(&self) -> &[WorldEvent] {
        &self.world.journal().events[self.journal_start..]
    }

    pub fn world(&self) -> &World {
        &self.world
    }

    /// The sole writer calls this after confirming the durable original.
    pub fn install(self) -> Box<World> {
        self.world
    }
}

impl World {
    /// Prepare a fresh canonical session registration on the private World.
    /// Native authorization verifies the master's signature and current owner.
    pub fn prepare_stage_s1_paid_session_registration(
        mut self: Box<Self>,
        certificate: &[u8],
        commit_tick: u64,
    ) -> Result<PreparedPaidSessionRegistration, WorldError> {
        self.check_stage_s1_gameplay_predecessor()?;
        let decoded = SessionDelegationCert::decode_borrowed(certificate)
            .map_err(|_| invalid("invalid original registration wire"))?;
        let cert = decoded.certificate();
        let next_epoch = self
            .stage_s1_session_authority(cert.world_id, cert.actor_id, commit_tick)?
            .map_or(Some(0), |view| view.next_registration_epoch);
        if next_epoch != Some(cert.session_epoch) || commit_tick == 0 {
            return Err(invalid("session registration is not a fresh operation"));
        }
        let journal = JournalBoundary::capture(&self);
        self.append_capability_authorization_event_batch(vec![
            CapabilityAuthorizationEvent::SessionDelegationRegistered {
                certificate_bytes: certificate.to_vec(),
                host_tick: commit_tick,
            },
        ])?;
        if journal.events(&self)?.len() != 1 {
            return Err(invalid(
                "native registration did not produce exactly one event",
            ));
        }
        Ok(PreparedPaidSessionRegistration {
            world: self,
            journal_start: journal.start,
        })
    }

    /// Remove a delegation even after its certificate expired. The stored
    /// registry checks the original master signature and active epoch. Keep
    /// duplicate recovery on the Host history path, never append it anew.
    pub fn prepare_stage_s1_paid_session_revocation(
        mut self: Box<Self>,
        bytes: &[u8],
        commit_tick: u64,
    ) -> Result<PreparedPaidSessionChange, WorldError> {
        self.check_stage_s1_gameplay_predecessor()?;
        let request = SessionRevocation::decode(bytes)
            .map_err(|_| invalid("invalid original revocation wire"))?;
        let view = self
            .stage_s1_session_authority(request.world_id, request.actor_id, commit_tick)?
            .ok_or_else(|| invalid("unregistered revocation actor"))?;
        if commit_tick == 0
            || view.active_session_epoch != request.revoked_epoch
            || view
                .next_revocation_nonce
                .is_none_or(|minimum| request.revocation_nonce < minimum)
        {
            return Err(invalid("session revocation is not a fresh operation"));
        }
        let journal = JournalBoundary::capture(&self);
        self.append_capability_authorization_event_batch(vec![
            CapabilityAuthorizationEvent::SessionDelegationRevoked {
                revocation_bytes: bytes.to_vec(),
                host_tick: commit_tick,
            },
        ])?;
        if journal.events(&self)?.len() != 1 {
            return Err(invalid(
                "native revocation did not produce exactly one event",
            ));
        }
        Ok(PreparedPaidSessionChange {
            world: self,
            journal_start: journal.start,
        })
    }

    /// Reapply exactly the physical signed revocation at its recorded height.
    pub fn replay_stage_s1_paid_session_revocation(
        self: Box<Self>,
        record: &StageS1OriginalRecord,
    ) -> Result<Box<Self>, WorldError> {
        let operation = single_original_operation(record, StageS1OriginalKind::Revoke)?;
        let StageS1OriginalReceipt::Revoke(receipt) = &operation.receipt else {
            return Err(invalid("expected original revocation receipt"));
        };
        let request = SessionRevocation::decode(&operation.original)
            .map_err(|_| invalid("invalid original revocation wire"))?;
        if operation.actor != request.actor_id
            || operation.epoch != request.revoked_epoch
            || operation.sequence != request.revocation_nonce
            || operation.spend != 0
            || receipt.actor_pubkey != request.actor_id
            || Some(receipt.session_epoch) != request.revoked_epoch.checked_add(1)
        {
            return Err(invalid(
                "original revocation identity differs from operation",
            ));
        }
        let prepared = self.prepare_stage_s1_paid_session_revocation(
            &operation.original,
            record.metadata().tick,
        )?;
        if prepared.events() != record.events() {
            return Err(invalid("replayed revocation differs from durable original"));
        }
        Ok(prepared.install())
    }

    /// Restore a physically selected native registration before gameplay replay.
    pub fn replay_stage_s1_paid_session_registration(
        self: Box<Self>,
        record: &StageS1OriginalRecord,
    ) -> Result<Box<Self>, WorldError> {
        let operation = single_original_operation(record, StageS1OriginalKind::Register)?;
        let StageS1OriginalReceipt::Register(_) = &operation.receipt else {
            return Err(invalid("expected original registration receipt"));
        };
        let cert = SessionDelegationCert::decode_borrowed(&operation.original)
            .map_err(|_| invalid("invalid original registration wire"))?;
        if operation.actor != cert.certificate().actor_id
            || operation.epoch != cert.certificate().session_epoch
            || operation.sequence != u64::from(cert.certificate().session_epoch)
            || operation.spend != 0
        {
            return Err(invalid(
                "original registration identity differs from operation",
            ));
        }
        let prepared = self.prepare_stage_s1_paid_session_registration(
            &operation.original,
            record.metadata().tick,
        )?;
        if prepared.events() != record.events() {
            return Err(invalid(
                "replayed registration differs from durable original",
            ));
        }
        Ok(prepared.install())
    }

    /// Execute the production native Tick with a single asset-free starter build.
    /// The Host owns signed admission, adjacent ledger identity and durability.
    pub fn prepare_stage_s1_paid_gameplay(
        self: Box<Self>,
        intent: &VerifiedIntent<'_>,
        verified_player_id: &str,
        action: Action,
        commit_tick: u64,
    ) -> Result<PreparedPaidGameplay, WorldError> {
        self.prepare_stage_s1_leased_gameplay(intent, verified_player_id, action, commit_tick, None)
    }

    /// The single writer qualifies the lease for its world, tick and memory
    /// pool and retains it through sync. Neither built-in starter factory
    /// consumes blob contents. Replay therefore needs only the signed bytes.
    pub fn prepare_stage_s1_leased_gameplay(
        self: Box<Self>,
        intent: &VerifiedIntent<'_>,
        verified_player_id: &str,
        action: Action,
        commit_tick: u64,
        lease: Option<&oasis7_cas::verified_retention::AssetLease<'_>>,
    ) -> Result<PreparedPaidGameplay, WorldError> {
        let original = verified_original(intent)?;
        let matches = match lease {
            Some(lease) => lease.references() == &original.blob_refs,
            None => original.blob_refs.iter().next().is_none(),
        };
        if !matches {
            return Err(invalid(
                "factory input lease differs from signed references",
            ));
        }
        if original.action.player_id != verified_player_id || factory_action(&original)? != action {
            return Err(invalid("verified action differs from original gameplay"));
        }
        self.prepare_native_gameplay(&original, intent, action, commit_tick)
    }

    /// Commit only the signed identity and outcome. An expired request has
    /// no simulation step, asset dependencies, events or delegation spend.
    pub fn prepare_stage_s1_expired_gameplay(
        self: Box<Self>,
        intent: &VerifiedIntent<'_>,
        commit_tick: u64,
    ) -> Result<PreparedPaidGameplay, WorldError> {
        let original = verified_original(intent)?;
        self.prepare_expired_original(&original, intent, commit_tick)
    }

    fn prepare_expired_original(
        self: Box<Self>,
        original: &IntentEnvelope,
        intent: &VerifiedIntent<'_>,
        commit_tick: u64,
    ) -> Result<PreparedPaidGameplay, WorldError> {
        self.check_stage_s1_gameplay_predecessor()?;
        if self.pending_actions_len() != 0 || commit_tick <= original.max_tick_expiry {
            return Err(invalid("expected expired gameplay on idle predecessor"));
        }
        let view = self
            .stage_s1_session_authority(original.world_id, original.actor_id, commit_tick)?
            .ok_or_else(|| invalid("missing expired gameplay session"))?;
        self.validate_stage_s1_prepared_delegation(
            intent,
            commit_tick,
            SCOPE_GAMEPLAY,
            view.cumulative_quota_spend,
        )?;
        original
            .verify_session_signature_with_key(view.session_pubkey)
            .map_err(|_| invalid("expired gameplay session signature"))?;
        Ok(PreparedPaidGameplay {
            journal_start: self.journal.len(),
            world: self,
            receipt: expired_receipt(original, intent, commit_tick),
            spend: 0,
        })
    }

    /// Restore the exact accepted effect from a physically selected original.
    /// Native execution is private until the ordered journal, debit and receipt
    /// all match. The caller still verifies the complete commitment and ledger.
    pub fn replay_stage_s1_paid_gameplay(
        self: Box<Self>,
        record: &StageS1OriginalRecord,
    ) -> Result<Box<Self>, WorldError> {
        let metadata = record.metadata();
        let operation = single_original_operation(record, StageS1OriginalKind::Intent)?;
        let StageS1OriginalReceipt::Intent(receipt) = &operation.receipt else {
            return Err(invalid("expected original gameplay receipt"));
        };
        let original = decode_intent(&operation.original)?;
        if operation.actor != original.actor_id
            || operation.epoch != original.session_epoch
            || operation.sequence != original.client_seq
        {
            return Err(invalid("original gameplay identity differs from operation"));
        }
        let view = self
            .stage_s1_session_authority(original.world_id, original.actor_id, metadata.tick)?
            .ok_or_else(|| invalid("missing original gameplay session"))?;
        let intent = VerifiedIntent {
            world_wire_id: original.world_id,
            actor_pubkey: original.actor_id,
            session_epoch: original.session_epoch,
            client_seq: original.client_seq,
            max_tick_expiry: original.max_tick_expiry,
            signed_bytes: &operation.original,
            delegation: DelegationLimits {
                session_pubkey: view.session_pubkey,
                certificate_digest: view.certificate_digest,
                allowed_scope_mask: view.allowed_scope_mask,
                max_quota_spend: view.max_quota_spend,
            },
        };
        let prepared = if metadata.tick > original.max_tick_expiry {
            self.prepare_expired_original(&original, &intent, metadata.tick)?
        } else {
            let action = factory_action(&original)?;
            self.prepare_native_gameplay(&original, &intent, action, metadata.tick)?
        };
        if prepared.events() != record.events()
            || prepared.spend() != operation.spend
            || prepared.receipt() != receipt
            || prepared.receipt().original_intent_digest != operation.digest
        {
            return Err(invalid("replayed gameplay differs from durable original"));
        }
        Ok(prepared.install())
    }

    fn check_stage_s1_gameplay_predecessor(&self) -> Result<(), WorldError> {
        self.reject_ordinary_step_during_formal_execution()?;
        if self.persistence_dir.borrow().is_some()
            || self
                .cognition
                .get("scheduler_state")
                .is_some_and(|state| !state.is_null())
        {
            return Err(invalid(
                "gameplay profile requires sole WAL persistence and no cognition scheduler",
            ));
        }
        Ok(())
    }

    fn verify_paid_builder(
        &self,
        original: &IntentEnvelope,
        intent: &VerifiedIntent<'_>,
        charge: impl FnMut(u64, u64) -> Result<(), WorldError>,
    ) -> Result<(), WorldError> {
        let builder = original.action.target_agent_id.trim();
        if !crate::service_admission::participant_write::unversioned_with_work(
            self.capability_revocation_state(),
            builder,
            charge,
        )? {
            return Err(invalid(
                crate::service_admission::participant_write::STALE_CONTROL,
            ));
        }
        let owner = self
            .current_agent_owner(builder)
            .ok_or_else(|| invalid("gameplay Agent has no current owner"))?;
        if owner.player_id != original.action.player_id
            || crate::service_admission::agent_authority::owner_public_key(self, builder)
                .map_err(|_| invalid("gameplay Agent has no canonical owner key"))?
                != hex::encode(intent.actor_pubkey)
        {
            return Err(invalid(
                "gameplay player or signer differs from Agent owner",
            ));
        }
        Ok(())
    }

    fn prepare_native_gameplay(
        mut self: Box<Self>,
        original: &IntentEnvelope,
        intent: &VerifiedIntent<'_>,
        action: Action,
        commit_tick: u64,
    ) -> Result<PreparedPaidGameplay, WorldError> {
        self.check_stage_s1_gameplay_predecessor()?;
        if self.pending_actions_len() != 0
            || commit_tick == 0
            || commit_tick > intent.max_tick_expiry
        {
            return Err(invalid("gameplay predecessor or signed expiry"));
        }
        let builder = original.action.target_agent_id.trim();
        self.verify_paid_builder(original, intent, |_, _| Ok(()))?;
        let view = self
            .stage_s1_session_authority(original.world_id, original.actor_id, commit_tick)?
            .ok_or_else(|| invalid("missing gameplay session"))?;
        let before = view.cumulative_quota_spend;
        self.validate_stage_s1_prepared_delegation(intent, commit_tick, SCOPE_GAMEPLAY, before)?;
        original
            .verify_session_signature_with_key(view.session_pubkey)
            .map_err(|_| invalid("original gameplay session signature"))?;

        let Action::BuildFactory { spec, site_id, .. } = &action else {
            return Err(invalid("unexpected admitted gameplay action"));
        };
        let expected_spec = spec.clone();
        let expected_site = site_id.clone();
        let journal = JournalBoundary::capture(&self);
        let action_id = self.submit_action(action);
        self.step_inner()?;
        let events = journal.events(&self)?;
        let mut starts = events.iter().filter(|event| {
            matches!(event.caused_by, Some(CausedBy::Action(id)) if id == action_id)
                && matches!(
                    event.body,
                    WorldEventBody::Domain(DomainEvent::FactoryBuildStarted { .. })
                )
        });
        let start = starts
            .next()
            .filter(|_| starts.next().is_none())
            .ok_or_else(|| invalid("native Tick did not accept exactly one factory start"))?;
        let spend = construction_spend(start, action_id, builder, &expected_site, &expected_spec)?;
        let after = before
            .checked_add(spend)
            .ok_or_else(|| invalid("gameplay quota overflow"))?;
        self.validate_stage_s1_prepared_delegation(intent, commit_tick, SCOPE_GAMEPLAY, after)?;
        let receipt = make_receipt(intent, commit_tick, spend, start)?;
        self.capability_revocation_state
            .session_delegations
            .spend(intent.actor_pubkey, intent.session_epoch, before, after)
            .map_err(|_| invalid("gameplay session changed before debit"))?;
        self.refresh_capability_authorization_root()?;

        Ok(PreparedPaidGameplay {
            world: self,
            journal_start: journal.start,
            receipt,
            spend,
        })
    }
}

struct JournalBoundary {
    start: usize,
    next_event: u64,
    first_retained: Option<u64>,
}

impl JournalBoundary {
    fn capture(world: &World) -> Self {
        Self {
            start: world.journal.len(),
            next_event: world.next_event_id,
            first_retained: world.journal.events.first().map(|event| event.id),
        }
    }

    fn events<'a>(&self, world: &'a World) -> Result<&'a [WorldEvent], WorldError> {
        if self
            .first_retained
            .is_some_and(|id| world.journal.events.first().map(|event| event.id) != Some(id))
        {
            return Err(invalid("native publication evicted predecessor journal"));
        }
        world
            .journal
            .events
            .get(self.start..)
            .filter(|events| {
                events
                    .first()
                    .is_some_and(|event| event.id == self.next_event)
            })
            .ok_or_else(|| invalid("native publication did not retain its full journal"))
    }
}

fn single_original_operation(
    record: &StageS1OriginalRecord,
    kind: StageS1OriginalKind,
) -> Result<&oasis7_world_state::control_page_cbor::StageS1OriginalOperation, WorldError> {
    let metadata = record.metadata();
    let [operation] = metadata.operations else {
        return Err(invalid("expected one original operation"));
    };
    let event_count = record.events().len();
    if operation.kind != kind
        || operation.ordinal != 0
        || operation.event_start != 0
        || operation.event_end != event_count
        || metadata.tail != (event_count..event_count)
        || metadata.consumed.iter().next().is_some()
    {
        return Err(invalid("unexpected original operation shape"));
    }
    Ok(operation)
}

fn verified_original(intent: &VerifiedIntent<'_>) -> Result<IntentEnvelope, WorldError> {
    let original = decode_intent(intent.signed_bytes)?;
    if original.world_id != intent.world_wire_id
        || original.actor_id != intent.actor_pubkey
        || original.session_epoch != intent.session_epoch
        || original.client_seq != intent.client_seq
        || original.max_tick_expiry != intent.max_tick_expiry
    {
        return Err(invalid("verified identity differs from original gameplay"));
    }
    Ok(original)
}

fn decode_intent(bytes: &[u8]) -> Result<IntentEnvelope, WorldError> {
    IntentEnvelope::decode(bytes).map_err(|_| invalid("invalid original gameplay wire"))
}

pub(super) fn factory_action(original: &IntentEnvelope) -> Result<Action, WorldError> {
    let request = &original.action;
    let builder = request.target_agent_id.trim();
    let (factory, site) = match request.action_id.as_str() {
        ACTION_BUILD_SMELTER_MK1 => (FACTORY_SMELTER_MK1, SMELTER_SITE),
        ACTION_BUILD_ASSEMBLER_MK1 => (FACTORY_ASSEMBLER_MK1, ASSEMBLER_SITE),
        _ => return Err(invalid("unsupported native factory request")),
    };
    if request.player_id.is_empty() || builder.is_empty() {
        return Err(invalid("expected factory build gameplay"));
    }
    let spec = crate::builtin_factory_spec(factory, factory)
        .ok_or_else(|| invalid("missing built-in factory spec"))?;
    Ok(Action::BuildFactory {
        builder_agent_id: builder.to_owned(),
        site_id: site.to_owned(),
        spec,
    })
}

pub(super) fn construction_spend(
    event: &WorldEvent,
    action_id: u64,
    builder: &str,
    expected_site: &str,
    expected_spec: &FactoryModuleSpec,
) -> Result<u64, WorldError> {
    let WorldEventBody::Domain(DomainEvent::FactoryBuildStarted {
        job_id,
        builder_agent_id,
        site_id,
        spec,
        contract_version,
        construction_power_obligation,
        consume_ledger,
        ..
    }) = &event.body
    else {
        return Err(invalid("unexpected native gameplay event"));
    };
    if *job_id != action_id
        || builder_agent_id != builder
        || site_id != expected_site
        || spec != expected_spec
        || *contract_version != Some(crate::FACTORY_BUILD_STARTED_MODERN_VERSION)
    {
        return Err(invalid(
            "native factory start does not match original gameplay",
        ));
    }
    let obligation = construction_power_obligation
        .as_ref()
        .filter(|row| {
            row.payer_agent_id == builder && row.material_ledger.as_ref() == Some(consume_ledger)
        })
        .ok_or_else(|| invalid("native construction has no exact debit obligation"))?;
    let electricity = debit_delta(
        obligation.electricity_before,
        obligation.electricity_after,
        "invalid native electricity debit",
    )?;
    if u64::try_from(obligation.electricity_amount).ok() != Some(electricity) {
        return Err(invalid(
            "native electricity debit disagrees with obligation",
        ));
    }
    let before = obligation
        .material_balances_before
        .as_ref()
        .ok_or_else(|| invalid("native construction lacks starting materials"))?;
    let after = obligation
        .material_balances_after
        .as_ref()
        .filter(|rows| rows.len() == before.len())
        .ok_or_else(|| invalid("native construction lacks ending materials"))?;
    let materials = before.iter().try_fold(0u64, |total, (kind, balance)| {
        let delta = debit_delta(
            Some(*balance),
            after.get(kind).copied(),
            "invalid native material debit",
        )?;
        total
            .checked_add(delta)
            .ok_or_else(|| invalid("native material debit overflow"))
    })?;
    let expected_materials = spec.build_cost.iter().try_fold(0u64, |total, stack| {
        u64::try_from(stack.amount)
            .ok()
            .filter(|amount| *amount != 0)
            .and_then(|amount| total.checked_add(amount))
            .ok_or_else(|| invalid("invalid native material cost"))
    })?;
    if materials != expected_materials {
        return Err(invalid(
            "native material debit disagrees with the build cost",
        ));
    }
    let spend = electricity
        .checked_add(materials)
        .ok_or_else(|| invalid("native construction debit overflow"))?;
    if spend == 0 {
        return Err(invalid("native construction did not spend resources"));
    }
    Ok(spend)
}

fn debit_delta(
    before: Option<i64>,
    after: Option<i64>,
    reason: &'static str,
) -> Result<u64, WorldError> {
    before
        .zip(after)
        .and_then(|(before, after)| before.checked_sub(after))
        .and_then(|delta| u64::try_from(delta).ok())
        .ok_or_else(|| invalid(reason))
}

pub(super) fn make_receipt(
    intent: &VerifiedIntent<'_>,
    tick: u64,
    spend: u64,
    event: &WorldEvent,
) -> Result<IntentReceipt, WorldError> {
    let original_intent_digest = *blake3::hash(intent.signed_bytes).as_bytes();
    let event_digest =
        oasis7_world_state::codec::journal_events_json_hash(std::slice::from_ref(event))
            .map_err(|_| invalid("failed to commit native gameplay event"))?;
    let mut hash = blake3::Hasher::new_derive_key("oasis7.stage-s1.native-gameplay-receipt.v1");
    hash.update(&original_intent_digest);
    hash.update(&tick.to_le_bytes());
    hash.update(&spend.to_le_bytes());
    hash.update(event_digest.as_bytes());
    Ok(IntentReceipt {
        actor_pubkey: intent.actor_pubkey,
        session_epoch: intent.session_epoch,
        client_seq: intent.client_seq.into(),
        commit_tick: tick.into(),
        original_intent_digest,
        receipt_hash: *hash.finalize().as_bytes(),
        outcome_code: 0,
    })
}

fn invalid(reason: &'static str) -> WorldError {
    WorldError::DistributedValidationFailed {
        reason: reason.to_owned(),
    }
}

pub(super) fn expired_receipt(
    original: &IntentEnvelope,
    intent: &VerifiedIntent<'_>,
    commit_tick: u64,
) -> IntentReceipt {
    let digest = *blake3::hash(intent.signed_bytes).as_bytes();
    let mut hash = blake3::Hasher::new_derive_key("oasis7.stage-s1.expired-gameplay-receipt.v1");
    hash.update(&digest);
    hash.update(&commit_tick.to_le_bytes());
    IntentReceipt {
        actor_pubkey: original.actor_id,
        session_epoch: original.session_epoch,
        client_seq: original.client_seq.into(),
        commit_tick: commit_tick.into(),
        original_intent_digest: digest,
        receipt_hash: *hash.finalize().as_bytes(),
        outcome_code: 1, // OUTCOME_EXPIRED_NOOP in the WAL watermark.
    }
}

#[path = "stage_s1_paid_group.rs"]
mod group;
pub use group::PreparedPaidGroup;

#[cfg(test)]
#[path = "stage_s1_paid_gameplay_tests.rs"]
pub(super) mod tests;
