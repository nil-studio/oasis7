//! Prepare the outcome of observing a real, successful atomic settlement.
use super::*;
use crate::control_page_cbor::{ControlPageContext, ControlPageError};
use crate::world_rules::availability_work::{Failure, Meter, allocation_limit};
use crate::{EconomicContractFulfillmentKind, EconomicContractState, EconomicContractStatus};
use availability::{binding_matches, checked_sum};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, requested_btree_bytes};
use registration::{Funding, borrowed_owner, counterparty_external};

const PAUSE: &str = "activity_source_integrity_failed";
const RECEIPT_PREFIX: &str = "economic-contract-settlement:";
const MAX_RECEIPT_REF: usize = 256;

#[derive(Debug)]
enum Effect {
    Pause(String),
    Receipt {
        key: String,
        row: OrganizationActivityReceiptV1,
    },
}

/// Sparse observation from the same terminal contract used by the resource
/// settlement. Effects are keyed by the authoritative registration map key.
#[derive(Debug, Default)]
pub struct OrganizationAtomicSettlementDelta {
    effects: BTreeMap<String, Effect>,
}

impl OrganizationAtomicSettlementDelta {
    /// Borrow accepted effects at their application position in the Tick.
    pub fn stages(&self) -> impl ExactSizeIterator<Item = OrganizationActivityStage<'_>> + '_ {
        self.effects
            .iter()
            .map(|(organization_id, effect)| match effect {
                Effect::Pause(reason) => OrganizationActivityStage::Settlement {
                    organization_id,
                    receipt: None,
                    paused_reason: Some(reason),
                },
                Effect::Receipt { key, row } => OrganizationActivityStage::Settlement {
                    organization_id,
                    receipt: Some((key, row)),
                    paused_reason: None,
                },
            })
    }

    /// Apply to the continuity view used during preparation, after all earlier
    /// accepted stages. Resource, contract, and evidence installation share
    /// the caller's publication boundary.
    pub fn install(self, continuity: &mut OrganizationContinuityStateV1) {
        for (organization_id, effect) in self.effects {
            match effect {
                Effect::Pause(reason) => {
                    continuity
                        .registrations
                        .get_mut(&organization_id)
                        .expect("validated atomic settlement registration")
                        .activity_evidence_paused_reason = Some(reason);
                }
                Effect::Receipt { key, row } => {
                    if let Some(receipts) = continuity.activity_receipts.get_mut(&organization_id) {
                        receipts.insert(key, row);
                    } else {
                        continuity
                            .activity_receipts
                            .insert(organization_id, BTreeMap::from([(key, row)]));
                    }
                }
            }
        }
    }
}

#[derive(Debug)]
pub struct OwnedOrganizationAtomicSettlementDelta {
    change: OrganizationAtomicSettlementDelta,
    fee: MemoryReservation,
}

impl OwnedOrganizationAtomicSettlementDelta {
    pub fn change(&self) -> &OrganizationAtomicSettlementDelta {
        &self.change
    }

    pub fn reserved_owned_bytes(&self) -> usize {
        self.fee.bytes()
    }

    pub fn uses_budget(&self, budget: &oasis7_proto::memory_budget::MemoryBudget) -> bool {
        self.fee.uses_budget(budget)
    }

    pub fn transfer_into(
        mut self,
        fee: &mut MemoryReservation,
    ) -> Result<OrganizationAtomicSettlementDelta, ControlPageError> {
        fee.merge(&mut self.fee)
            .map_err(ControlPageError::Invalid)?;
        Ok(self.change)
    }
}

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// Observe a terminal contract from actual economic settlement
    /// preparation. Calling this does not commit the contract or evidence.
    // dark: #8600
    pub fn prepare_atomic_settlement_observation(
        &mut self,
        read: OrganizationAvailabilityRead<'_>,
        contract: &EconomicContractState,
        now: u64,
        world_binding: Option<&str>,
        maximum_owned_bytes: usize,
    ) -> Result<Option<OwnedOrganizationAtomicSettlementDelta>, ControlPageError> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let memory = ctx.memory_budget().clone();
            // Owner resolution can produce a closed diagnostic before an
            // integrity failure becomes an ordinary pause.
            let _diagnostic = memory.reserve(1024, MemoryClass::Ordinary)?;
            let mut work = |visits, bytes| ctx.charge_work(visits, bytes);
            let mut meter = Meter {
                work: &mut work,
                memory: Some(&memory),
            };
            let mut funding = Funding::new(&meter, maximum_owned_bytes)?;
            let change = select(
                read,
                read.rules.map(|rules| &rules.organization_continuity),
                Settlement {
                    contract,
                    now,
                    world_binding,
                    record_repeated_pause: false,
                },
                &mut meter,
                &mut funding,
            )?;
            Ok(
                (!change.effects.is_empty()).then(|| OwnedOrganizationAtomicSettlementDelta {
                    change,
                    fee: funding.fee.expect("paid atomic settlement ownership"),
                }),
            )
        })
    }
}

pub(super) fn observe_hot(
    continuity: &mut OrganizationContinuityStateV1,
    state: &WorldState,
    contract: &EconomicContractState,
    now: u64,
    world_binding: Option<&str>,
) -> Result<bool, WorldError> {
    let mut meter = Meter {
        work: &mut |_, _| Ok(()),
        memory: None,
    };
    let change = select(
        OrganizationAvailabilityRead::from_world(state),
        Some(continuity),
        Settlement {
            contract,
            now,
            world_binding,
            record_repeated_pause: true,
        },
        &mut meter,
        &mut Funding::hot(),
    )
    .map_err(|_| invalid("atomic settlement observation sizing"))?;
    if change.effects.is_empty() {
        return Ok(false);
    }
    change.install(continuity);
    Ok(true)
}

#[derive(Clone, Copy)]
struct Settlement<'a> {
    contract: &'a EconomicContractState,
    now: u64,
    world_binding: Option<&'a str>,
    record_repeated_pause: bool,
}

impl Settlement<'_> {
    fn applies(self) -> bool {
        self.world_binding.is_some()
            && self.contract.fulfillment_kind == EconomicContractFulfillmentKind::AtomicExchange
            && self.contract.status == EconomicContractStatus::Settled
            && self.contract.settlement_success == Some(true)
            && self.contract.transfer_amount > 0
    }

    fn receipt_ref(self, output: &mut [u8; MAX_RECEIPT_REF]) -> Option<&str> {
        let id = self.contract.contract_id.as_bytes();
        let len = RECEIPT_PREFIX.len().checked_add(id.len())?;
        if self.now == 0 || len > output.len() {
            return None;
        }
        output[..RECEIPT_PREFIX.len()].copy_from_slice(RECEIPT_PREFIX.as_bytes());
        output[RECEIPT_PREFIX.len()..len].copy_from_slice(id);
        Some(std::str::from_utf8(&output[..len]).expect("UTF-8 receipt prefix and identifier"))
    }
}

/// A staged enable replaces the base row and all its prior sources. A later
/// source changes only its named key, so the latest successful enable bounds
/// the search through earlier staged registrations.
fn latest_source<'a>(
    read: OrganizationAvailabilityRead<'a>,
    registration: &'a OrganizationRegistrationV1,
    outer_key: &str,
    contract_id: &str,
    meter: &mut Meter<'_>,
) -> Result<Option<&'a OrganizationActivityContractSourceV1>, ControlPageError> {
    for delta in read.staged_registrations(meter)?.rev() {
        meter.charge(1, outer_key.len())?;
        if delta.organization_id != outer_key {
            continue;
        }
        match &delta.change {
            OrganizationRegistrationChange::Enable { .. } => break,
            OrganizationRegistrationChange::RegisterActivityContract {
                contract_id: candidate,
                source,
                ..
            } => {
                meter.charge(1, contract_id.len())?;
                if candidate == contract_id {
                    return Ok(Some(source));
                }
            }
        }
    }
    meter.lookup(registration.activity_sources.len(), contract_id.len())?;
    Ok(registration.activity_sources.get(contract_id))
}

/// Overlay only new or replaced registration keys. Its temporary ownership
/// never travels with the prepared effects.
type StagedEnables<'a> = BTreeMap<&'a str, &'a OrganizationRegistrationV1>;

fn staged_enables<'a>(
    read: OrganizationAvailabilityRead<'a>,
    meter: &mut Meter<'_>,
) -> Result<(StagedEnables<'a>, Option<MemoryReservation>), ControlPageError> {
    let mut enabled = BTreeMap::new();
    let mut fee = meter.reserve(0)?;
    for delta in read.staged_registrations(meter)? {
        meter.charge(1, 0)?;
        let OrganizationRegistrationChange::Enable { registration, .. } = &delta.change else {
            continue;
        };
        let key = delta.organization_id.as_str();
        meter.lookup(enabled.len(), key.len())?;
        if !enabled.contains_key(key) {
            let node = next_node::<&str, &OrganizationRegistrationV1>(enabled.len())?;
            if let Some(fee) = &mut fee {
                let mut extra = meter.reserve(node)?.expect("paid registration overlay");
                fee.merge(&mut extra).map_err(ControlPageError::Invalid)?;
            }
        }
        enabled.insert(key, registration.as_ref());
    }
    Ok((enabled, fee))
}

fn next_node<K, V>(entries: usize) -> Result<usize, ControlPageError> {
    let next = entries.checked_add(1).ok_or_else(allocation_limit)?;
    let existing = requested_btree_bytes::<K, V>(entries).ok_or_else(allocation_limit)?;
    let enlarged = requested_btree_bytes::<K, V>(next).ok_or_else(allocation_limit)?;
    enlarged.checked_sub(existing).ok_or_else(allocation_limit)
}

fn select<'a>(
    read: OrganizationAvailabilityRead<'a>,
    continuity: Option<&'a OrganizationContinuityStateV1>,
    settlement: Settlement<'_>,
    meter: &mut Meter<'_>,
    funding: &mut Funding,
) -> Result<OrganizationAtomicSettlementDelta, ControlPageError> {
    let mut delta = OrganizationAtomicSettlementDelta::default();
    if !settlement.applies() {
        return Ok(delta);
    }
    let (enabled, _overlay_fee) = staged_enables(read, meter)?;
    let retained = continuity.map(|rules| &rules.registrations);
    if let Some(retained) = retained {
        meter.scan(retained.len())?;
    }
    meter.scan(enabled.len())?;
    let mut base = retained.into_iter().flatten().peekable();
    let mut staged = enabled.iter().peekable();
    let mut receipt_ref = [0; MAX_RECEIPT_REF];
    let receipt_ref = settlement.receipt_ref(&mut receipt_ref);
    while base.peek().is_some() || staged.peek().is_some() {
        let next = match (base.peek(), staged.peek()) {
            (Some((base_id, _)), Some((staged_id, _))) => {
                meter.charge(1, base_id.len().min(staged_id.len()))?;
                match base_id.as_str().cmp(staged_id) {
                    std::cmp::Ordering::Less => base.next().map(|(id, row)| (id.as_str(), row)),
                    std::cmp::Ordering::Equal => {
                        base.next();
                        staged.next().map(|(id, row)| (*id, *row))
                    }
                    std::cmp::Ordering::Greater => staged.next().map(|(id, row)| (*id, *row)),
                }
            }
            (Some(_), None) => base.next().map(|(id, row)| (id.as_str(), row)),
            (None, Some(_)) => staged.next().map(|(id, row)| (*id, *row)),
            (None, None) => unreachable!("registration row"),
        };
        let (outer_key, row) = next.expect("registration row");
        if let Some((organization_id, effect)) = select_effect(
            read,
            continuity,
            (outer_key, row),
            settlement,
            receipt_ref,
            &delta,
            meter,
            funding,
        )? {
            delta.effects.insert(organization_id, effect);
        }
    }
    Ok(delta)
}

#[allow(clippy::too_many_arguments)]
fn select_effect(
    read: OrganizationAvailabilityRead<'_>,
    continuity: Option<&OrganizationContinuityStateV1>,
    (outer_key, row): (&str, &OrganizationRegistrationV1),
    settlement: Settlement<'_>,
    receipt_ref: Option<&str>,
    delta: &OrganizationAtomicSettlementDelta,
    meter: &mut Meter<'_>,
    funding: &mut Funding,
) -> Result<Option<(String, Effect)>, ControlPageError> {
    let organization_id = row.organization_id.as_str();
    let contract_id = &settlement.contract.contract_id;
    meter.charge(1, row.world_binding.len())?;
    if settlement.world_binding != Some(row.world_binding.as_str())
        || latest_source(read, row, outer_key, contract_id, meter)?.is_none()
    {
        return Ok(None);
    }
    // Historical rows can have a mismatched embedded identifier. Use the
    // storage row at the embedded identifier, as the native replay does.
    meter.lookup(delta.effects.len(), organization_id.len())?;
    if delta.effects.contains_key(organization_id) {
        return Ok(None);
    }
    let Some(registration) = read.registration_with_base(continuity, organization_id, meter)?
    else {
        return Ok(None);
    };
    let source = latest_source(read, registration, organization_id, contract_id, meter)?;
    let valid = if let Some(source) = source {
        source_valid(read, registration, source, settlement, meter)?
    } else {
        false
    };
    let node = next_node::<String, Effect>(delta.effects.len())?;
    let effect = if valid {
        let Some(key) = receipt_ref else {
            return Ok(None);
        };
        if activity_close::latest_receipt(read, continuity, organization_id, key, meter)?.is_some()
        {
            return Ok(None);
        }
        // Charge both the retained effect and destination insertion backing.
        let outer_node = next_node::<String, BTreeMap<String, OrganizationActivityReceiptV1>>(0)?;
        let receipt_node = next_node::<String, OrganizationActivityReceiptV1>(0)?;
        funding.add(
            meter,
            checked_sum(&[
                node,
                outer_node,
                receipt_node,
                organization_id.len(),
                key.len(),
                key.len(),
            ])?,
        )?;
        Effect::Receipt {
            key: key.to_owned(),
            row: OrganizationActivityReceiptV1 {
                source_ref: key.to_owned(),
                world_tick: settlement.now,
                kind: OrganizationActivityKindV1::ExternalAtomicExchangeSettlement,
            },
        }
    } else {
        // The Hot observer historically reports a matched invalid source as
        // changed. The paid state needs ownership only for a different value.
        if !settlement.record_repeated_pause
            && activity_close::activity_watermark(read, registration, organization_id, meter)?.pause
                == Some(PAUSE)
        {
            return Ok(None);
        }
        funding.add(
            meter,
            checked_sum(&[node, organization_id.len(), PAUSE.len()])?,
        )?;
        Effect::Pause(PAUSE.into())
    };
    Ok(Some((organization_id.into(), effect)))
}

fn source_valid(
    read: OrganizationAvailabilityRead<'_>,
    registration: &OrganizationRegistrationV1,
    source: &OrganizationActivityContractSourceV1,
    settlement: Settlement<'_>,
    meter: &mut Meter<'_>,
) -> Result<bool, ControlPageError> {
    let contract = settlement.contract;
    meter.charge(
        2,
        source
            .world_binding
            .len()
            .saturating_add(contract.creator_agent_id.len()),
    )?;
    if source.world_binding != registration.world_binding
        || source.registered_at_world_tick > settlement.now
        || contract.creator_agent_id == contract.counterparty_agent_id
        || contract.expires_at < settlement.now
        || contract.transfer_amount != contract.settlement_amount
    {
        return Ok(false);
    }
    let (digest, _fee) = match meter.hash_json(&economic_contract_terms_preimage(contract)) {
        Ok(value) => value,
        Err(Failure::Rule(_)) => return Ok(false),
        Err(Failure::Control(error)) => return Err(error),
    };
    meter.charge(1, digest.len())?;
    if digest != source.terms_hash
        || !binding_matches(
            read,
            Some(&source.creator_binding),
            &contract.creator_agent_id,
            meter,
        )?
        || !binding_matches(
            read,
            Some(&source.counterparty_binding),
            &contract.counterparty_agent_id,
            meter,
        )?
    {
        return Ok(false);
    }
    match borrowed_owner(read, &contract.counterparty_agent_id, meter)
        .and_then(|owner| counterparty_external(read, &registration.organization_id, owner, meter))
    {
        Ok(external) => Ok(external),
        Err(Failure::Rule(_)) => Ok(false),
        Err(Failure::Control(error)) => Err(error),
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "organization_atomic_settlement_tests.rs"]
mod tests;
