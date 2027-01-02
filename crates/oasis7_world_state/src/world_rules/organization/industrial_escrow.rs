//! Apply certified lot import and release atop the latest work and material rows.
use super::emergency::{product, table};
use super::*;
use crate::world_rules::industrial_work_admission::{
    IndustrialPrefix, IndustrialRequest, owner_binding_digest,
};
use oasis7_agent_api::world_action::IndustrialWorkCommandV1 as Op;

#[path = "industrial_prefix.rs"]
mod prefix;
pub(super) struct Transition<'a> {
    pub stage: crate::IndustryStage,
    pub industry: &'a crate::state::TickIndustryEdits,
    pub factory: Option<crate::state::TickFactoryFields<'a>>,
    pub request_digest: &'a std::cell::Cell<bool>,
    pub state_digest: Option<&'a str>,
    pub read: OrganizationAvailabilityRead<'a>,
    pub prior: &'a [&'a SupplyRecovery],
    pub event: &'a DomainEvent,
    pub input: RuleCommitInput<'a>,
    pub op: &'a Op,
    pub command: usize,
}
fn list<T>(items: &[T]) -> std::result::Result<usize, ControlPageError> {
    product(items.len(), size_of::<T>())
}
pub(super) fn footprint(work: &WorkState, meter: &mut Meter<'_>) -> Result<usize> {
    let wire = crate::util::measure_json_with_work_v1(work, meter.work)?;
    meter.charge(wire, wire)?;
    let mut bytes = checked_sum(&[
        size_of::<WorkState>(),
        wire,
        table(&work.lots)?,
        table(&work.imported_lot_authorities)?,
        table(&work.roots)?,
        table(&work.receipts)?,
        table(&work.dispositions)?,
        tree::<String, ()>(work.sink_keys.len())?,
        list(&work.bindings)?,
    ])?;
    for row in work.roots.values() {
        bytes = checked_sum(&[
            bytes,
            list(&row.allowed_dispositions)?,
            table(&row.terminal_capacities)?,
            table(&row.slots)?,
        ])?;
        for slot in row.slots.values() {
            bytes = checked_sum(&[bytes, list(&slot.parents)?])?;
        }
    }
    for row in &work.bindings {
        bytes = checked_sum(&[bytes, list(&row.parents)?])?;
    }
    for row in work.receipts.values() {
        bytes = checked_sum(&[bytes, list(&row.input)?, list(&row.output)?])?;
    }
    Ok(bytes)
}

fn pay_ledger<'a, 'rows>(
    prior: &[&'rows SupplyRecovery],
    prefix: &mut IndustrialPrefix<'rows>,
    state: &WorldState,
    ledger: &'a MaterialLedgerId,
    actor: &str,
    meter: &mut Meter<'_>,
) -> Result<&'a str> {
    let (key, site) = match ledger {
        MaterialLedgerId::Agent(id) => (id.as_str(), None),
        MaterialLedgerId::Site(id) => (id.as_str(), Some(id)),
        MaterialLedgerId::Factory(id) => {
            meter.lookup(state.factories.len(), id.len())?;
            meter.lookup(state.retired_factory_ids.len(), id.len())?;
            (
                id.as_str(),
                prefix.factory.as_ref().map(|f| &f.factory.site_id),
            )
        }
        MaterialLedgerId::World => ("", None),
    };
    if let Some(site) = site {
        meter.lookup(state.factory_site_authorities.len(), site.len())?;
        meter.charge(prior.len(), product(prior.len(), site.len())?)?;
        prefix.site = prior
            .iter()
            .rev()
            .filter_map(|r| r.starter.as_deref())
            .find(|g| g.site.0 == *site)
            .map(|g| &g.site.1);
        if let Some(row) = prefix
            .site
            .or_else(|| state.factory_site_authorities.get(site))
        {
            let count = checked_sum(&[row.authorized_agent_ids.len(), 1])?;
            meter.charge(count, product(count, actor.len())?)?;
        }
    }
    Ok(key)
}

impl Transition<'_> {
    pub(super) fn apply(
        self,
        change: &mut SupplyRecovery,
        meter: &mut Meter<'_>,
        fund: &mut Funding,
    ) -> Result<()> {
        let state = super::world(self.read);
        let actor = self.input.actor;
        let world = self
            .input
            .world_binding
            .filter(|id| !id.is_empty())
            .ok_or_else(|| invalid("industrial_world_binding_missing"))?;
        let owner = self
            .read
            .owner(self.read.rules, actor, meter)?
            .ok_or_else(|| invalid("industrial_owner_authority_missing"))?;
        let owner_bytes = checked_sum(&[
            owner.primary_agent_id.len(),
            owner.player_id.len(),
            owner.public_key.map_or(0, str::len),
            owner
                .source_id
                .formatted_len()
                .ok_or_else(allocation_limit)?,
            128,
        ])?;
        meter.charge(owner_bytes, product(owner_bytes, 16)?)?;
        let _identity = meter.reserve(product(owner_bytes, 16)?)?;
        let binding = owner_binding_digest(Some(owner.materialize()))?;
        let source = prefix::Source::new(&self, meter)?;
        let _ids = meter.reserve(256)?;
        let (mut prefix, extra) = source.prepare(&self, &change.receipt.0, meter)?;
        prefix.factory = self.factory;
        let bytes = checked_sum(&[
            extra,
            self.command,
            actor.len(),
            world.len(),
            self.input.request_id.len(),
            change.receipt.0.len(),
            size_of::<PreparedWorldRule>(),
            4096,
        ])?;
        meter.charge(product(bytes, 16)?, product(bytes, 32)?)?;
        let _scratch = meter.reserve(product(bytes, 12)?)?;
        let mut next = draft(self.event, WorldRulesStateV1::default());
        if let Op::ReleaseLot { lot_ref } = self.op {
            if let Some(l) = prefix.same_lot {
                next.rules
                    .industrial_work
                    .lots
                    .insert(lot_ref.id.clone(), l.clone());
            }
            if let Some(a) = source.authority(&lot_ref.id, meter)? {
                next.rules
                    .industrial_work
                    .imported_lot_authorities
                    .insert(lot_ref.id.clone(), a.clone());
            }
        }
        let selected = match self.op {
            Op::ImportQualifiedLot { facts, .. } => Some((&facts.source_ledger, &facts.material)),
            Op::ReleaseLot { lot_ref } => next
                .rules
                .industrial_work
                .lots
                .get(&lot_ref.id)
                .map(|l| (&l.source_ledger, &l.material)),
            Op::AcceptRoot { .. } => None,
            _ => return Err(ControlPageError::Invalid("industrial escrow command").into()),
        };
        if let Some((ledger, kind)) = selected {
            let key = pay_ledger(self.prior, &mut prefix, state, ledger, actor, meter)?;
            let amount = self
                .read
                .raw_material_balance(ledger, key, kind, None, meter)?;
            next.ledgers
                .insert(ledger.clone(), BTreeMap::from([(kind.clone(), amount)]));
        }
        let mut failure = None;
        let request = IndustrialRequest {
            prefix: Some(prefix),
            actor,
            world,
            key: &change.receipt.0,
            now: change.receipt.1.committed_at,
            binding,
        };
        let result =
            next.apply_industrial_request(state, request, self.op, |manifest, height, cert| {
                match crate::world_rules::authority::verify_world_rule_authority_paid(
                    state.governance_finality_signer_registry.as_ref(),
                    &state.node_identity_bindings,
                    manifest,
                    height,
                    cert,
                    meter,
                ) {
                    Ok(()) => Ok(()),
                    Err(Failure::Rule(e)) => Err(e),
                    Err(Failure::Control(e)) => {
                        failure = Some(e);
                        Err(invalid("industrial_verification_interrupted"))
                    }
                }
            });
        if let Some(error) = failure {
            return Err(error.into());
        }
        let result = result?;
        let mut work = next.rules.industrial_work;
        if matches!(self.op, Op::ReleaseLot { .. }) {
            work.imported_lot_authorities.clear();
        }
        if matches!(self.op, Op::AcceptRoot { .. }) {
            let bytes = checked_sum(&[footprint(&work, meter)?, result.capacity()])?;
            fund.add(meter, bytes)?;
            change.receipt.1.result_id = result;
            change.work = Some(Box::new(work));
            return Ok(());
        }
        let invalid_delta = || ControlPageError::Invalid("industrial escrow material");
        let (ledger, mut row) = next.ledgers.pop_first().ok_or_else(invalid_delta)?;
        let (kind, amount) = row.pop_first().ok_or_else(invalid_delta)?;
        if !next.ledgers.is_empty() || !row.is_empty() {
            return Err(invalid_delta().into());
        }
        let retained_bytes = checked_sum(&[
            footprint(&work, meter)?,
            result.capacity(),
            kind.capacity(),
            crate::util::measure_json_with_work_v1(&ledger, meter.work)?,
        ])?;
        fund.add(meter, retained_bytes)?;
        change.receipt.1.result_id = result;
        change.work = Some(Box::new(work));
        change.credit = Some((ledger, kind, amount));
        Ok(())
    }
}
