//! Substitution authority publication does not spend the certified opportunity cost.
use super::*;
use crate::world_rules::recipe_substitution::{qualified, validate_publication};
use oasis7_agent_api::world_action::RecipeSubstitutionCommandV1 as Command;

impl Source<'_> {
    pub(super) fn publish(
        &self,
        read: OrganizationAvailabilityRead<'_>,
        input: RuleCommitInput<'_>,
        change: &mut SupplyRecovery,
        meter: &mut Meter<'_>,
        fund: &mut Funding,
    ) -> Result<()> {
        let WorldRuleCommandV1::RecipeSubstitution { command } = input.command else {
            return Err(ControlPageError::Invalid("substitution").into());
        };
        let Command::PublishAuthority {
            authority,
            consensus_height,
            finality_certificate,
        } = command.as_ref()
        else {
            return Err(ControlPageError::Invalid("substitution authority").into());
        };
        let world = input
            .world_binding
            .ok_or_else(|| invalid("substitution_world_binding_missing"))?;
        meter.charge(
            8,
            checked_sum(&[
                world.len(),
                authority.authority_ref.id.len(),
                authority.authority_ref.digest.len(),
            ])?,
        )?;
        qualified(&authority.authority_ref, world)?;
        let (hash, _fee) =
            meter.hash_json(&("recipe-substitution-authority/v1", world, authority))?;
        crate::world_rules::authority::verify_world_rule_authority_paid(
            read.world.governance_finality_signer_registry.as_ref(),
            &read.world.node_identity_bindings,
            &hash,
            *consensus_height,
            finality_certificate,
            meter,
        )?;
        let bytes = crate::util::measure_json_with_work_v1(authority, meter.work)?;
        meter.charge(bytes, bytes)?;
        validate_publication(authority, input.actor, change.receipt.1.committed_at)?;
        let id = &authority.authority_ref.id;
        let base = self.rules.map(|r| &r.substitution.authorities);
        let mut count = base.map_or(0, BTreeMap::len);
        meter.lookup(count, id.len())?;
        let mut current = base.and_then(|map| map.get(id));
        meter.scan(self.prior.len())?;
        for (key, row) in self.prior.iter().filter_map(|r| r.substitute.as_ref()) {
            meter.charge(1, id.len())?;
            count = checked_sum(&[count, 1])?;
            if key == id {
                current = Some(row.as_ref());
            }
        }
        fund.add(meter, id.len())?;
        if let Some(old) = current {
            if old != authority.as_ref() {
                return Err(invalid("substitution_authority_conflict").into());
            }
        } else {
            if count >= 4096 {
                return Err(invalid("substitution_authority_capacity_exceeded").into());
            }
            meter.lookup(count, id.len())?;
            fund.add(
                meter,
                checked_sum(&[
                    size_of::<Substitute>(),
                    id.len(),
                    bytes,
                    tree::<String, u64>(authority.costs.len())?,
                    emergency::product(authority.risks.len(), size_of::<String>())?,
                ])?,
            )?;
            change.substitute = Some((id.clone(), authority.clone()));
        }
        change.receipt.1.result_id = id.clone();
        Ok(())
    }
}
