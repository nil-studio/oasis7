//! Runtime-owned checks that precede the WorldState organization reducer.
use super::*;
use crate::world::industrial_control::{
    IndustrialIdentityMeter, IndustrialIdentityWorkMeter, manufactured_identity_from_owner,
};
use oasis7_world_state::util::{
    JsonHashWorkErrorV1, hash_json_with_work_v1, measure_json_with_work_v1,
};
use oasis7_world_state::world_rules::OrganizationActorFiles;

impl OrganizationRows<'_> {
    fn latest_receipt<'r>(
        &'r self,
        key: &str,
        receipts: &'r [(&'r str, &'r WorldRuleReceiptV1)],
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<Option<&'r WorldRuleReceiptV1>> {
        for &(candidate, receipt) in receipts.iter().rev() {
            ctx.charge_work(1, key.len() as u64)?;
            if candidate == key {
                return Ok(Some(receipt));
            }
        }
        if let Some(rules) = &self.base.state.world_rules {
            pay_lookup(rules.requests.len(), key, ctx)?;
            return Ok(rules.requests.get(key));
        }
        Ok(None)
    }

    pub(super) fn check_authority(
        &self,
        event: &DomainEvent,
        read: OrganizationAvailabilityRead<'_>,
        receipts: &[(&str, &WorldRuleReceiptV1)],
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<Option<ReservedValue<WorldError>>> {
        let DomainEvent::WorldRuleCommitted {
            action_id,
            actor_id,
            request_id,
            command,
            world_binding,
            ..
        } = event
        else {
            return Err(invalid());
        };
        let memory = ctx.memory_budget().clone();
        let _key_fee = memory.reserve(128, MemoryClass::Ordinary)?;
        let hash_fee = memory.reserve(1024, MemoryClass::Ordinary)?;
        ctx.charge_work(3, actor_id.len().saturating_add(request_id.len()) as u64)?;
        let key = oasis7_world_state::world_rules::request_key(actor_id, request_id);
        let already_applied = if let Some(receipt) = self.latest_receipt(&key, receipts, ctx)? {
            ctx.charge_work(1, actor_id.len() as u64)?;
            if receipt.actor_id != *actor_id {
                false
            } else {
                let mut charge = |n, b| ctx.charge_work(n, b);
                measure_json_with_work_v1(command, &mut charge).map_err(hash_error)?;
                measure_json_with_work_v1(&receipt.command, &mut charge).map_err(hash_error)?;
                receipt.command == *command
            }
        } else {
            false
        };

        let binding = organization_binding(self.base, ctx)?;
        let mut meter = CurrentActorMeter {
            ctx,
            world_binding: binding.as_deref(),
        };
        if !already_applied && *action_id != 0 {
            let files = meter.ctx.read_organization_actor_files(read, actor_id)?;
            if !meter.current_actor(&self.base.capability_revocation_state, actor_id, files)? {
                drop(binding);
                return Ok(Some(hash_fee.retain(
                    oasis7_world_state::world_rules::invalid(
                        "manufactured_actor_current_authority_unavailable",
                    ),
                )));
            }
        }
        if !meter.world_binding_matches(world_binding.as_deref())? {
            drop(binding);
            return Ok(Some(hash_fee.retain(
                oasis7_world_state::world_rules::invalid("world_rule_binding_mismatch"),
            )));
        }
        Ok(None)
    }
}

/// The caller supplies backing for the 64-byte digest until it is dropped.
pub(super) fn organization_binding(
    world: &World,
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<Option<String>> {
    let manifest = &world.chain_resource_manifest;
    if let Some(genesis) = manifest.genesis_ref.as_deref().filter(|s| !s.is_empty())
        && !manifest.world_id.is_empty()
        && !manifest.chain_id.is_empty()
    {
        let preimage = (
            "oasis7-world-rule-world-v1",
            &manifest.world_id,
            &manifest.chain_id,
            genesis,
        );
        Ok(Some(
            hash_json_with_work_v1(&preimage, &mut |n, b| ctx.charge_work(n, b))
                .map_err(hash_error)?,
        ))
    } else {
        Ok(None)
    }
}

fn hash_error(error: JsonHashWorkErrorV1<ControlPageError>) -> PagedActionError {
    match error {
        JsonHashWorkErrorV1::Work(error) => error.into(),
        JsonHashWorkErrorV1::Codec(_) => invalid(),
    }
}

struct CurrentActorMeter<'a, 'ctx, C> {
    ctx: &'a mut ControlPageContext<'ctx, C>,
    world_binding: Option<&'a str>,
}

impl<C: FnMut() -> bool> IndustrialIdentityWorkMeter for CurrentActorMeter<'_, '_, C> {
    type Error = PagedActionError;

    fn work(&mut self, visits: u64, bytes: u64) -> Result<()> {
        Ok(self.ctx.charge_work(visits, bytes)?)
    }
}

impl<C: FnMut() -> bool> IndustrialIdentityMeter for CurrentActorMeter<'_, '_, C> {
    fn world_binding_matches(&mut self, expected: Option<&str>) -> Result<bool> {
        self.work(
            1,
            self.world_binding
                .map_or(0, str::len)
                .saturating_add(expected.map_or(0, str::len)) as u64,
        )?;
        Ok(self.world_binding == expected)
    }
}

impl<C: FnMut() -> bool> CurrentActorMeter<'_, '_, C> {
    fn current_actor(
        &mut self,
        revocation: &crate::capability_authorization::CapabilityRevocationState,
        actor: &str,
        files: OrganizationActorFiles<'_>,
    ) -> Result<bool> {
        if files.first_order_binding.is_none() {
            return Ok(true);
        }
        for participant in revocation.participants.bindings.values() {
            if self.text_eq(&participant.agent_id, actor)? {
                // A participant grant cannot authenticate a manufactured actor.
                return Ok(false);
            }
        }
        let Some(owner) = files.owner else {
            return Ok(false);
        };
        let Some(binding) = files.delivered_identity_binding else {
            return Ok(false);
        };
        if !self.world_binding_matches(binding)? {
            return Ok(false);
        }
        match manufactured_identity_from_owner(revocation, actor, owner, self)? {
            Some((binding, _)) => self.text_eq(owner.player_id, binding),
            None => Ok(false),
        }
    }
}
