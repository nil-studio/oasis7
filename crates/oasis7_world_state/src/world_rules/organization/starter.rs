//! Atomic transfer from an existing, finite published offer. Publication is system-only.
use super::emergency::{product, table};
use super::*;
use crate::util::measure_json_with_work_v1 as measure;
use crate::world_rules::ordinary_starter::{OrdinaryStarterCommandContext, StarterAccount};
use oasis7_agent_api::world_action::{
    ORDINARY_STARTER_RECIPE_ID, OrdinaryStarterClaimV1, OrdinaryStarterCommandV1 as Op,
};
#[derive(Debug)]
pub struct StarterGrant {
    pub owner: String,
    pub claim: OrdinaryStarterClaimV1,
    pub location: (String, crate::AgentLocationAuthorityV1),
    pub site: (String, crate::FactorySiteAuthorityV1),
    pub supplier: String,
    pub supplier_power: i64,
    pub recipient_power: i64,
    pub ledgers: BTreeMap<MaterialLedgerId, BTreeMap<String, i64>>,
}
pub(super) struct Transition<'a> {
    pub read: OrganizationAvailabilityRead<'a>,
    pub latest: SupplyInputs<'a>,
    pub event: &'a DomainEvent,
    pub input: RuleCommitInput<'a>,
    pub command: usize,
}
impl Transition<'_> {
    pub(super) fn apply(
        self,
        change: &mut SupplyRecovery,
        meter: &mut Meter<'_>,
        fund: &mut Funding,
    ) -> Result<()> {
        let WorldRuleCommandV1::OrdinaryStarter { command } = self.input.command else {
            return Err(ControlPageError::Invalid("starter command").into());
        };
        let Op::Claim {
            offer_id,
            slot_id,
            owner_binding,
            owner_generation,
            ..
        } = command.as_ref()
        else {
            return Err(invalid("ordinary_starter_publication_authority_required").into());
        };
        let actor = self.input.actor;
        let state = super::world(self.read);
        let system = self.input.action_id == 0;
        if owner_binding.is_empty()
            || *owner_generation == 0
            || (!system && state.is_manufactured_agent_with(actor, &mut meter.work)?)
        {
            return Err(invalid("ordinary_starter_participant_required").into());
        }
        let existing = self
            .read
            .rules
            .map(|r| &r.ordinary_starter)
            .ok_or_else(|| invalid("ordinary_starter_offer_missing"))?;
        meter.lookup(existing.offers.len(), offer_id.len())?;
        let offer = existing
            .offers
            .get(offer_id)
            .ok_or_else(|| invalid("ordinary_starter_offer_missing"))?;
        let supplier = &offer.supplier_agent_id;
        let mut bytes = checked_sum(&[
            self.command,
            measure(offer, meter.work)?,
            table(&offer.slots)?,
            table(&offer.materials)?,
            actor.len(),
            self.input.request_id.len(),
            change.receipt.0.len(),
            size_of::<PreparedWorldRule>(),
            self.input.world_binding.map_or(0, str::len),
        ])?;
        for slot in offer.slots.values() {
            bytes = checked_sum(&[
                bytes,
                product(slot.factory_profile.tags.len(), size_of::<String>())?,
            ])?;
        }
        meter.lookup(offer.slots.len(), slot_id.len())?;
        if let Some(slot) = offer.slots.get(slot_id) {
            meter.lookup(state.factory_site_authorities.len(), slot.site_id.len())?;
            meter.lookup(state.location_anchors.len(), slot.location_id.len())?;
            meter.lookup(state.factory_profiles.len(), slot.factory_id.len())?;
            meter.lookup(
                state.factory_construction_power_profiles.len(),
                slot.factory_id.len(),
            )?;
            if let Some(site) = state.factory_site_authorities.get(&slot.site_id) {
                bytes = checked_sum(&[
                    bytes,
                    measure(site, meter.work)?,
                    product(site.authorized_agent_ids.len(), size_of::<String>())?,
                ])?;
            }
        }
        meter.lookup(state.agent_location_authorities.len(), actor.len())?;
        meter.lookup(existing.claims.len(), 64)?;
        let count = checked_sum(&[
            existing.claims.len(),
            self.latest.prior.len(),
            state.factories.len(),
            state.pending_factory_builds.len(),
        ])?;
        meter.charge(product(count, 4)?, product(count, bytes)?)?;
        meter.lookup(
            state.recipe_profiles.len(),
            ORDINARY_STARTER_RECIPE_ID.len(),
        )?;
        if let Some(profile) = state.recipe_profiles.get(ORDINARY_STARTER_RECIPE_ID) {
            bytes = checked_sum(&[bytes, measure(profile, meter.work)?])?;
        }
        let _native = meter.reserve(64 << 10)?;
        meter.charge(4096, 64 << 10)?;
        if let Some(plan) = crate::builtin_recipe_plan(ORDINARY_STARTER_RECIPE_ID, 1) {
            for output in plan.produce {
                meter.lookup(state.product_profiles.len(), output.kind.len())?;
                if let Some(profile) = state.product_profiles.get(&output.kind) {
                    bytes = checked_sum(&[
                        bytes,
                        measure(profile, meter.work)?,
                        tree::<String, i64>(profile.maintenance_sink.len())?,
                    ])?;
                }
            }
        }
        meter.charge(product(bytes, 16)?, product(bytes, 32)?)?;
        let _scratch = meter.reserve(product(bytes, 16)?)?;
        let mut next = draft(self.event, WorldRulesStateV1::default());
        for id in [actor, supplier.as_str()] {
            let ledger = MaterialLedgerId::agent(id);
            let mut balances = BTreeMap::new();
            for k in offer.materials.keys() {
                balances.insert(
                    k.clone(),
                    self.read
                        .raw_material_balance(&ledger, id, k, None, meter)?,
                );
            }
            next.ledgers.insert(ledger, balances);
        }
        let mut account = StarterAccount {
            supplier: self.latest.supplier,
            recipient: self.latest.electricity,
            existing,
            earlier: self.latest.prior,
        };
        let owner = next.apply_starter(
            state,
            command,
            OrdinaryStarterCommandContext {
                actor,
                request: self.input.request_id,
                key: &change.receipt.0,
                now: change.receipt.1.committed_at,
                world_binding: self.input.world_binding,
                system,
            },
            Some(&mut account),
        )?;
        let missing = || ControlPageError::Invalid("missing starter transfer");
        let claim = next
            .rules
            .ordinary_starter
            .claims
            .remove(&owner)
            .ok_or_else(missing)?;
        let location = next.locations.pop_first().ok_or_else(missing)?;
        let site = next.sites.pop_first().ok_or_else(missing)?;
        let retained = checked_sum(&[
            size_of::<StarterGrant>(),
            owner.len(),
            owner.len(),
            measure(&claim, meter.work)?,
            table(&claim.materials)?,
            measure(&site, meter.work)?,
            size_of::<String>(),
            measure(&location, meter.work)?,
            supplier.len(),
            table(&next.ledgers)?,
        ])?;
        fund.add(meter, retained)?;
        for (id, row) in &next.ledgers {
            copy_cost(&(id, row), table(row)?, meter, fund)?;
        }
        change.receipt.1.result_id = owner.clone();
        change.starter = Some(Box::new(StarterGrant {
            owner,
            claim,
            location,
            site,
            supplier: supplier.clone(),
            supplier_power: account.supplier.ok_or_else(missing)?,
            recipient_power: account.recipient.ok_or_else(missing)?,
            ledgers: next.ledgers,
        }));
        Ok(())
    }
}
