//! Recorded organization custody publication using the common material/Actor owners.
use super::super::{
    TickFrame,
    agents::{PreparedAgentMailbox, PreparedBuildActor},
    materials::PreparedBuildMaterials,
};
use super::{direct_deposit::SharedMaterialEntry, *};
use oasis7_agent_api::world_action::OrganizationEstateOperationV1;
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_world_state::world_rules::OrganizationCaseChange;

type CustodyOutcome = std::result::Result<OwnedTickDomainEvent, ReservedValue<WorldError>>;

struct PaidCustody<'a> {
    estate: SharedMaterialEntry<'a>,
    material: PreparedBuildMaterials,
    actor: Option<PreparedBuildActor>,
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// Admit the original recorded custody body and its estate, raw credit
    /// and actor outputs together. Action selection remains with the caller.
    // dark: #8600
    pub(in super::super) fn contribute_recorded_organization_custody(
        &mut self,
        event: &DomainEvent,
        loans: &[OrganizationInputLoan<'_>],
        maximum: usize,
        admit: impl FnOnce(&OwnedTickDomainEvent, &mut ControlPageContext<'_, C>) -> Result<bool>,
    ) -> Result<Option<CustodyOutcome>> {
        let now = self.clock.time();
        let prepared = self.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(1, 0)?;
            let DomainEvent::WorldRuleCommitted {
                actor_id,
                command:
                    WorldRuleCommandV1::OrganizationContinuity {
                        command:
                            Command::SettleEstateAsset {
                                operation: OrganizationEstateOperationV1::ReturnCustody,
                                ..
                            },
                    },
                ..
            } = event
            else {
                return Ok(None);
            };
            let edits = self.materials.organization_material_edits(ctx)?;
            let plan = self.organization.prepare_with_material_sources(
                event,
                now,
                OrganizationPrepareSources {
                    actors: Some(&self.agents),
                    loans,
                    material_edits: Some(edits),
                },
                maximum,
                ctx,
            )?;
            let (event, writes) = match plan {
                OrganizationPreparation::Changed(mut prepared) => {
                    let OrganizationEffect::Case(case) = &prepared.delta else {
                        return Err(invalid());
                    };
                    let OrganizationCaseChange::Custody(custody) = &case.change else {
                        return Err(invalid());
                    };
                    let credit = &custody.credit;
                    let material = self.materials.prepare_raw_agent_material_write(
                        &credit.ledger,
                        &credit.material,
                        credit.balance,
                        maximum,
                        ctx,
                    )?;
                    let actor = case
                        .activity
                        .as_ref()
                        .map(|(actor, at)| self.agents.prepare_build_actor(actor, None, *at, ctx))
                        .transpose()?;
                    let body = prepared.body.take().expect("prepared custody body");
                    let estate = self.organization.prepare_shared_material_entry(
                        prepared.delta,
                        prepared.fee,
                        true,
                        maximum,
                        ctx,
                    )?;
                    (
                        body,
                        Some(PaidCustody {
                            estate,
                            material,
                            actor,
                        }),
                    )
                }
                OrganizationPreparation::Replay => {
                    (ctx.clone_tick_domain_event_graph(event, maximum)?, None)
                }
                OrganizationPreparation::Rejected(error) => return Ok(Some(Err(error))),
            };
            let mailbox =
                self.agents
                    .prepare_mailbox_data(actor_id, event.value(), maximum, ctx)?;
            Ok(admit(&event, ctx)?.then_some(Ok((event, mailbox, writes))))
        })?;
        let Some(prepared) = prepared else {
            return Ok(None);
        };
        let (event, mailbox, writes): (_, Option<PreparedAgentMailbox>, _) = match prepared {
            Ok(accepted) => accepted,
            Err(error) => return Ok(Some(Err(error))),
        };
        if let Some(mailbox) = mailbox {
            mailbox.apply(&mut self.agents);
        }
        if let Some(writes) = writes {
            if let Some(actor) = writes.actor {
                actor.apply(&mut self.agents);
            }
            writes.material.apply(&mut self.materials);
            writes.estate.apply(&mut self.organization);
        }
        Ok(Some(Ok(event)))
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_tick_organization_custody_tests.rs"]
mod tests;
