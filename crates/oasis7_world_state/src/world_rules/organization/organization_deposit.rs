//! Original estate deposit decision and funded sparse publication.
use super::*;
use crate::DomainEvent;
use crate::control_page_cbor::{ControlPageContext, ControlPageError};
use crate::world_rules::availability_work::{self, Failure, Meter, allocation_limit};
use crate::world_rules::{OrganizationEstateDepositV1, WorldRuleReceiptV1};
use availability::{RuleCommitInput, checked_sum, for_each_effective, prepare_rule_commit};
use cases::staged_asset;
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, requested_btree_bytes};
use registration::Funding;
use serde::ser::SerializeSeq;
use std::mem::size_of;

type Result<T> = availability_work::Result<T>;

#[derive(Debug)]
pub struct OrganizationDepositDebit {
    pub ledger: MaterialLedgerId,
    pub material: String,
    /// The raw material cell retains an explicit zero after the native debit.
    pub balance: i64,
}

#[derive(Debug)]
pub struct OrganizationDepositDelta {
    pub asset_key: String,
    pub deposit: OrganizationEstateDepositV1,
    pub asset: OrganizationManifestAssetV1,
    pub manifest_root: String,
    pub manifest_asset_refs: BTreeSet<String>,
    pub debit: OrganizationDepositDebit,
    pub receipt: (String, WorldRuleReceiptV1),
    pub activity: Option<(String, u64)>,
}

impl OrganizationDepositDelta {
    // dark: #8600
    /// Later accepted replay reads all deposit effects in their shared order.
    pub fn stage(&self) -> OrganizationActivityStage<'_> {
        OrganizationActivityStage::Deposit(self)
    }

    // dark: #8600
    /// Read the underlying direct WorldRule source at its authoritative key.
    pub fn source(&self) -> OrganizationActivityStage<'_> {
        OrganizationActivityStage::EstateDepositSource {
            key: &self.asset_key,
            row: &self.deposit,
        }
    }
}

#[derive(Debug)]
pub struct OwnedOrganizationDepositDelta {
    delta: OrganizationDepositDelta,
    fee: MemoryReservation,
}

impl OwnedOrganizationDepositDelta {
    pub fn change(&self) -> &OrganizationDepositDelta {
        &self.delta
    }
    pub fn reserved_owned_bytes(&self) -> usize {
        self.fee.bytes()
    }
    pub fn transfer_into(
        mut self,
        destination: &mut MemoryReservation,
    ) -> std::result::Result<OrganizationDepositDelta, ControlPageError> {
        destination
            .merge(&mut self.fee)
            .map_err(ControlPageError::Invalid)?;
        Ok(self.delta)
    }
}

#[derive(Clone, Copy)]
pub(super) struct DepositFields<'a> {
    pub(super) organization_id: &'a str,
    pub(super) asset_key: &'a str,
    pub(super) source_receipt: &'a str,
    pub(super) actor: &'a str,
    pub(super) material: &'a str,
    pub(super) amount: i64,
    pub(super) held_in_trust: bool,
}

impl<'a> DepositFields<'a> {
    fn from_command(actor: &'a str, key: &'a str, command: &'a WorldRuleCommandV1) -> Option<Self> {
        let WorldRuleCommandV1::DepositOrganizationEstate {
            organization_id,
            material,
            amount,
            held_in_trust,
        } = command
        else {
            return None;
        };
        Some(Self {
            organization_id,
            asset_key: key,
            source_receipt: key,
            actor,
            material,
            amount: *amount,
            held_in_trust: *held_in_trust,
        })
    }

    fn valid_amount(self) -> bool {
        (1..=1_000_000_000).contains(&self.amount)
    }

    fn asset(self) -> OrganizationManifestAssetV1 {
        OrganizationManifestAssetV1 {
            asset_ref: self.asset_key.into(),
            source_receipt: self.source_receipt.into(),
            organization_id: self.organization_id.into(),
            contributor_id: self.actor.into(),
            material: self.material.into(),
            amount: self.amount,
            held_in_trust: self.held_in_trust,
            version: 1,
            disposed: false,
            effect_receipt: None,
        }
    }

    fn deposit(self) -> OrganizationEstateDepositV1 {
        OrganizationEstateDepositV1 {
            id: self.asset_key.into(),
            organization_id: self.organization_id.into(),
            contributor_id: self.actor.into(),
            material: self.material.into(),
            amount: self.amount,
            held_in_trust: self.held_in_trust,
            disposed: false,
            effect_receipt: None,
        }
    }
}

struct AssetManifest<I>(I);

impl<'a, I> Serialize for AssetManifest<I>
where
    I: ExactSizeIterator<Item = &'a OrganizationManifestAssetV1> + Clone,
{
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        let mut sequence = serializer.serialize_seq(Some(self.0.len()))?;
        for row in self.0.clone() {
            sequence.serialize_element(&(
                &row.asset_ref,
                &row.source_receipt,
                &row.organization_id,
                &row.contributor_id,
                &row.material,
                row.amount,
                row.held_in_trust,
            ))?;
        }
        sequence.end()
    }
}

pub(super) struct DepositAssetChange {
    asset: OrganizationManifestAssetV1,
    root: String,
    refs: BTreeSet<String>,
}

impl DepositAssetChange {
    pub(super) fn install(
        self,
        state: &mut OrganizationContinuityStateV1,
        fields: DepositFields<'_>,
    ) {
        state.assets.insert(fields.asset_key.into(), self.asset);
        let registered = state
            .registrations
            .get_mut(fields.organization_id)
            .expect("validated deposit registration");
        registered.manifest_root = self.root;
        registered.manifest_asset_refs = self.refs;
    }
}

fn open_case(
    read: Option<OrganizationAvailabilityRead<'_>>,
    continuity: Option<&OrganizationContinuityStateV1>,
    org: &str,
    meter: &mut Meter<'_>,
) -> Result<bool> {
    if let Some(read) = read {
        return cases::has_open_case(read, continuity, org, meter);
    }
    let Some(continuity) = continuity else {
        return Ok(false);
    };
    meter.scan(continuity.cases.len())?;
    for case in continuity.cases.values() {
        meter.charge(1, org.len())?;
        if case.organization_id == org
            && !matches!(
                case.phase,
                OrganizationContinuityPhaseV1::Resolved | OrganizationContinuityPhaseV1::Cancelled
            )
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn legacy_frozen(
    rules: Option<&WorldRulesStateV1>,
    org: &str,
    broad: bool,
    meter: &mut Meter<'_>,
) -> Result<bool> {
    use super::super::{
        OrganizationDispositionPhaseV1 as Disposition, OrganizationProtectionPhaseV1 as Phase,
    };
    let Some(rules) = rules else { return Ok(false) };
    meter.scan(rules.organization_cases.len())?;
    for row in rules.organization_cases.values() {
        meter.charge(1, org.len())?;
        if row.organization_id == org
            && if broad {
                row.phase != Phase::Resolved || row.disposition == Disposition::Complete
            } else {
                row.phase != Phase::Resolved
                    && (row.disposition != Disposition::None
                        || matches!(row.phase, Phase::Protected | Phase::Limited))
            }
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn selected_debit(
    read: OrganizationAvailabilityRead<'_>,
    retained_risk: Option<&WorldRulesStateV1>,
    fields: DepositFields<'_>,
    binding: &str,
    prepared_ledgers: Option<&BTreeMap<MaterialLedgerId, BTreeMap<String, i64>>>,
    meter: &mut Meter<'_>,
) -> Result<(MaterialLedgerId, i64, Option<MemoryReservation>)> {
    let org = fields.organization_id;
    meter.lookup(read.world.alliances.len(), org.len())?;
    let alliance = read
        .world
        .alliances
        .get(org)
        .ok_or_else(|| invalid("organization_missing"))?;
    let registered = read
        .registration(org, meter)?
        .ok_or_else(|| invalid("organization_continuity_enable_required"))?;
    meter.charge(1, binding.len())?;
    if registered.world_binding != binding {
        return Err(invalid("organization_world_binding_or_policy_changed").into());
    }
    let mut member = false;
    for id in &alliance.members {
        meter.charge(1, fields.actor.len())?;
        if id == fields.actor {
            member = true;
            break;
        }
    }
    if !member
        || open_case(
            Some(read),
            retained_risk.map(|rules| &rules.organization_continuity),
            org,
            meter,
        )?
        || legacy_frozen(retained_risk, org, false, meter)?
        || legacy_frozen(read.rules, org, true, meter)?
    {
        return Err(invalid("organization_frozen_or_not_member").into());
    }
    if fields.material.is_empty() || fields.material.len() > 128 || !fields.valid_amount() {
        return Err(invalid("estate_deposit_invalid").into());
    }

    let id_fee = meter.reserve(fields.actor.len())?;
    meter.charge(1, fields.actor.len())?;
    let id = MaterialLedgerId::agent(fields.actor);
    let amount = if let Some((_, amount)) =
        cases::staged_amount(read, &id, fields.actor, fields.material, meter)?
    {
        amount
    } else {
        let mut values = None;
        if let Some(ledgers) = prepared_ledgers {
            meter.lookup(ledgers.len(), fields.actor.len())?;
            values = ledgers.get(&id);
        }
        if values.is_none() {
            let ledgers = &read.world.material_ledgers;
            meter.lookup(ledgers.len(), fields.actor.len())?;
            values = ledgers.get(&id);
        }
        if let Some(values) = values {
            meter.lookup(values.len(), fields.material.len())?;
            values.get(fields.material).copied().unwrap_or_default()
        } else {
            0
        }
    };
    if amount < fields.amount {
        return Err(invalid(format!("insufficient_material:{}", fields.material)).into());
    }
    Ok((id, amount - fields.amount, id_fee))
}

#[derive(Clone, Copy)]
pub(super) struct ManifestView<'a> {
    pub(super) root: &'a str,
    pub(super) refs: &'a BTreeSet<String>,
}

impl<'a> OrganizationAvailabilityRead<'a> {
    pub(super) fn manifest(
        self,
        key: &str,
        registration: &'a OrganizationRegistrationV1,
        meter: &mut Meter<'_>,
    ) -> std::result::Result<ManifestView<'a>, ControlPageError> {
        for stage in self.activity.iter().rev() {
            meter.charge(1, key.len())?;
            match stage {
                OrganizationActivityStage::Deposit(change)
                    if change.deposit.organization_id == key =>
                {
                    return Ok(ManifestView {
                        root: &change.manifest_root,
                        refs: &change.manifest_asset_refs,
                    });
                }
                OrganizationActivityStage::Registration(delta)
                    if delta.organization_id == key
                        && matches!(
                            delta.change,
                            OrganizationRegistrationChange::Enable { .. }
                        ) =>
                {
                    break;
                }
                _ => {}
            }
        }
        Ok(ManifestView {
            root: &registration.manifest_root,
            refs: &registration.manifest_asset_refs,
        })
    }
}

fn for_each_staged_asset<'a>(
    read: OrganizationAvailabilityRead<'a>,
    meter: &mut Meter<'_>,
    mut visit: impl FnMut(&'a str, &'a OrganizationManifestAssetV1, &mut Meter<'_>) -> Result<()>,
) -> Result<()> {
    fn enabled_assets<'a>(
        delta: &'a OrganizationRegistrationDelta,
        meter: &mut Meter<'_>,
        visit: &mut impl FnMut(&'a str, &'a OrganizationManifestAssetV1, &mut Meter<'_>) -> Result<()>,
    ) -> Result<()> {
        if let OrganizationRegistrationChange::Enable { assets, .. } = &delta.change {
            meter.scan(assets.len())?;
            for (key, asset) in assets {
                visit(key, asset, meter)?;
            }
        }
        Ok(())
    }
    for delta in read.registration_prefix() {
        meter.charge(1, 0)?;
        enabled_assets(delta, meter, &mut visit)?;
    }
    for stage in read.activity {
        meter.charge(1, 0)?;
        match stage {
            OrganizationActivityStage::Registration(delta) => {
                enabled_assets(delta, meter, &mut visit)?
            }
            OrganizationActivityStage::Asset { key, row } => visit(key, row, meter)?,
            OrganizationActivityStage::Deposit(delta) => {
                visit(&delta.asset_key, &delta.asset, meter)?
            }
            OrganizationActivityStage::Case(delta) => {
                if let OrganizationCaseChange::Custody(change) = &delta.change {
                    visit(&change.asset_key, &change.asset, meter)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

pub(super) fn select_asset_change(
    read: Option<OrganizationAvailabilityRead<'_>>,
    continuity: Option<&OrganizationContinuityStateV1>,
    fields: DepositFields<'_>,
    meter: &mut Meter<'_>,
    funding: &mut Funding,
) -> Result<DepositAssetChange> {
    let org = fields.organization_id;
    let registration = if let Some(read) = read {
        read.registration_with_base(continuity, org, meter)?
    } else if let Some(continuity) = continuity {
        meter.lookup(continuity.registrations.len(), org.len())?;
        continuity.registrations.get(org)
    } else {
        None
    }
    .ok_or_else(|| invalid("organization_continuity_enable_required"))?;
    if registration.policy_version != ORGANIZATION_CONTINUITY_POLICY_VERSION_V1
        || registration.world_binding.is_empty()
        || fields.asset_key.is_empty()
        || fields.source_receipt.is_empty()
        || fields.actor.is_empty()
        || fields.material.is_empty()
        || !fields.valid_amount()
    {
        return Err(invalid("organization_material_deposit_not_admissible").into());
    }
    let base = continuity.map(|state| &state.assets);
    if let Some(base) = base {
        meter.lookup(base.len(), fields.asset_key.len())?;
        if base.contains_key(fields.asset_key) {
            return Err(invalid("organization_material_deposit_not_admissible").into());
        }
    }
    if read
        .map(|read| staged_asset(read, fields.asset_key, meter))
        .transpose()?
        .flatten()
        .is_some()
        || open_case(read, continuity, org, meter)?
    {
        return Err(invalid("organization_material_deposit_not_admissible").into());
    }

    let mut count = 0;
    let mut staged = BTreeMap::new();
    let mut index_fee = None;
    if let Some(read) = read {
        let mut changed = 0;
        for_each_staged_asset(read, meter, |_, _, _| {
            changed += 1;
            Ok(())
        })?;
        index_fee = meter.reserve(
            requested_btree_bytes::<&str, &OrganizationManifestAssetV1>(changed)
                .ok_or_else(allocation_limit)?,
        )?;
        for_each_staged_asset(read, meter, |key, row, meter| {
            meter.lookup(staged.len(), key.len())?;
            staged.insert(key, row);
            Ok(())
        })?;
    }
    for_each_effective::<_, Failure>(base, &staged, meter, |_, row, meter| {
        meter.charge(1, org.len())?;
        count += usize::from(row.organization_id == org);
        Ok(false)
    })?;

    let rows_fee = meter.reserve(
        count
            .checked_mul(size_of::<&OrganizationManifestAssetV1>())
            .ok_or_else(allocation_limit)?,
    )?;
    let mut rows = Vec::with_capacity(count);
    for_each_effective::<_, Failure>(base, &staged, meter, |_, row, meter| {
        meter.charge(1, org.len())?;
        if row.organization_id == org {
            rows.push(row);
        }
        Ok(false)
    })?;
    drop(staged);
    drop(index_fee);
    let expected = if let Some(read) = read {
        read.manifest(org, registration, meter)?.root
    } else {
        &registration.manifest_root
    };
    let (current, current_fee) = meter.hash_json(&AssetManifest(rows.iter().copied()))?;
    meter.charge(1, expected.len())?;
    if current != expected {
        return Err(invalid("organization_manifest_drift").into());
    }
    drop(current);
    drop(current_fee);
    let capacity = count.checked_add(1).ok_or_else(allocation_limit)?;
    if capacity > MAX_ASSETS_PER_REGISTRATION {
        return Err(invalid("organization_manifest_over_limit").into());
    }

    funding.add(
        meter,
        checked_sum(&[
            fields.asset_key.len(),
            fields.source_receipt.len(),
            org.len(),
            fields.actor.len(),
            fields.material.len(),
        ])?,
    )?;
    let asset = fields.asset();
    // The original stable sort keeps outer-order ordinals for equal
    // embedded references and puts the newly appended asset last on ties.
    let _sorted_fee = meter.reserve(
        requested_btree_bytes::<(&str, usize), &OrganizationManifestAssetV1>(capacity)
            .ok_or_else(allocation_limit)?,
    )?;
    let mut sorted = BTreeMap::new();
    for (ordinal, row) in rows.into_iter().chain(std::iter::once(&asset)).enumerate() {
        meter.lookup(sorted.len(), row.asset_ref.len())?;
        sorted.insert((row.asset_ref.as_str(), ordinal), row);
    }
    drop(rows_fee);
    let (root, root_fee) = meter.hash_json(&AssetManifest(sorted.values().copied()))?;
    funding.add(
        meter,
        checked_sum(&[
            root.capacity(),
            requested_btree_bytes::<String, ()>(capacity).ok_or_else(allocation_limit)?,
        ])?,
    )?;
    drop(root_fee);
    let mut refs = BTreeSet::new();
    let mut previous = None;
    for (key, _) in sorted.into_keys() {
        meter.charge(1, key.len())?;
        if previous != Some(key) {
            meter.lookup(refs.len(), key.len())?;
            funding.add(meter, key.len())?;
            refs.insert(key.to_owned());
            previous = Some(key);
        }
    }
    Ok(DepositAssetChange { asset, root, refs })
}

pub(in super::super) fn apply_hot_estate_deposit(
    prepared: &mut PreparedWorldRule,
    state: &WorldState,
    actor: &str,
    key: &str,
    command: &WorldRuleCommandV1,
    world_binding: &str,
) -> std::result::Result<String, WorldError> {
    let fields = DepositFields::from_command(actor, key, command).expect("native deposit command");
    let read = OrganizationAvailabilityRead::from_rules(state, Some(&prepared.rules));
    let mut work = |_, _| Ok(());
    let mut meter = Meter {
        work: &mut work,
        memory: None,
    };
    let (ledger, balance, _) = selected_debit(
        read,
        state.world_rules.as_ref(),
        fields,
        world_binding,
        Some(&prepared.ledgers),
        &mut meter,
    )
    .map_err(hot_error)?;
    let change = select_asset_change(
        None,
        Some(&prepared.rules.organization_continuity),
        fields,
        &mut meter,
        &mut Funding::hot(),
    )
    .map_err(hot_error)?;
    let raw = prepared.ledgers.entry(ledger.clone()).or_insert_with(|| {
        state
            .material_ledgers
            .get(&ledger)
            .cloned()
            .unwrap_or_default()
    });
    raw.insert(fields.material.to_owned(), balance);
    prepared
        .rules
        .organization_estate
        .insert(key.to_owned(), fields.deposit());
    change.install(&mut prepared.rules.organization_continuity, fields);
    Ok(key.to_owned())
}

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// Prepare direct estate custody, its exact raw debit and the normal
    /// WorldRule receipt together, using the latest accepted candidate facts.
    // dark: #8600
    pub fn prepare_organization_deposit(
        &mut self,
        read: OrganizationAvailabilityRead<'_>,
        event: &DomainEvent,
        now: u64,
        maximum_owned_bytes: usize,
    ) -> std::result::Result<Option<OwnedOrganizationDepositDelta>, OrganizationAvailabilityError>
    {
        match self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(1, 0)?;
            let memory = ctx.memory_budget().clone();
            // Includes the only dynamic business reason (a validated material
            // name of at most 128 bytes) and serde's bounded hash diagnostics.
            let diagnostic = memory.reserve(1024, MemoryClass::Ordinary)?;
            let Some(input) = RuleCommitInput::read(event) else {
                return Ok(Err(
                    diagnostic.retain(invalid("unsupported organization deposit event"))
                ));
            };
            if !matches!(
                input.command,
                WorldRuleCommandV1::DepositOrganizationEstate { .. }
            ) {
                return Ok(Err(
                    diagnostic.retain(invalid("unsupported organization deposit event"))
                ));
            }
            let mut work = |visits, bytes| ctx.charge_work(visits, bytes);
            let mut meter = Meter {
                work: &mut work,
                memory: Some(&memory),
            };
            let mut funding = Funding::new(&meter, maximum_owned_bytes)?;
            let result = (|| {
                let Some(key) = prepare_rule_commit(read, input, &mut meter)? else {
                    return Ok(None);
                };
                let fields = DepositFields::from_command(input.actor, &key.key, input.command)
                    .expect("checked deposit command");
                let (ledger, balance, id_fee) = selected_debit(
                    read,
                    read.rules,
                    fields,
                    input.world_binding.unwrap_or(""),
                    None,
                    &mut meter,
                )?;
                let asset = select_asset_change(
                    Some(read),
                    read.rules.map(|rules| &rules.organization_continuity),
                    fields,
                    &mut meter,
                    &mut funding,
                )?;
                funding.add(
                    &mut meter,
                    checked_sum(&[
                        size_of::<OrganizationDepositDelta>(),
                        key.key.capacity(),
                        fields.asset_key.len(),
                        fields.asset_key.len(),
                        fields.organization_id.len(),
                        fields.actor.len(),
                        fields.material.len(),
                        fields.actor.len(),
                        fields.material.len(),
                        fields.asset_key.len(),
                        input.request_id.len(),
                        input.actor.len(),
                        if input.action_id > 0 {
                            input.actor.len()
                        } else {
                            0
                        },
                    ])?,
                )?;
                drop(id_fee);
                let deposit = fields.deposit();
                let material = fields.material.to_owned();
                Ok(Some((key, asset, deposit, ledger, material, balance)))
            })();
            let (key, asset, deposit, ledger, material, balance) = match result {
                Ok(Some(result)) => result,
                Ok(None) => return Ok(Ok(None)),
                Err(Failure::Rule(error)) => return Ok(Err(diagnostic.retain(error))),
                Err(Failure::Control(error)) => return Err(error),
            };
            let command_bytes = ctx.world_rule_command_clone_bytes(input.command)?;
            let mut work = |visits, bytes| ctx.charge_work(visits, bytes);
            funding.add(
                &mut Meter {
                    work: &mut work,
                    memory: Some(&memory),
                },
                command_bytes,
            )?;
            let delta = OrganizationDepositDelta {
                asset_key: key.key.clone(),
                deposit,
                asset: asset.asset,
                manifest_root: asset.root,
                manifest_asset_refs: asset.refs,
                debit: OrganizationDepositDebit {
                    ledger,
                    material,
                    balance,
                },
                receipt: (
                    key.key.clone(),
                    WorldRuleReceiptV1 {
                        request_id: input.request_id.to_owned(),
                        actor_id: input.actor.to_owned(),
                        command: input.command.clone(),
                        committed_at: now,
                        result_id: key.key,
                    },
                ),
                activity: (input.action_id > 0).then(|| (input.actor.to_owned(), now)),
            };
            drop(key.fee);
            Ok(Ok(Some(OwnedOrganizationDepositDelta {
                delta,
                fee: funding.fee.expect("funded deposit"),
            })))
        }) {
            Ok(Ok(result)) => Ok(result),
            Ok(Err(error)) => Err(OrganizationAvailabilityError::Rejected(error)),
            Err(error) => Err(OrganizationAvailabilityError::Control(error)),
        }
    }
}

pub(super) fn hot_error(error: Failure) -> WorldError {
    match error {
        Failure::Rule(error) => error,
        Failure::Control(_) => unreachable!("unmetered organization deposit"),
    }
}

#[cfg(test)]
#[path = "organization_deposit_tests.rs"]
mod tests;
