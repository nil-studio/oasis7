//! Borrow the exact FIFO settlement stages and freeze continuity work only
//! after activity-close publication and its PostEvent callbacks.
use super::super::super::FrontData;
use super::*;
use oasis7_world_state::util::{JsonHashWorkErrorV1, measure_json_with_work_v1};

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(super) fn activity_loans(
        &self,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ReservedValue<Vec<OrganizationInputLoan<'_>>>> {
        let prior = self.contracts.prior_observations(maximum, ctx)?;
        let remaining = maximum.checked_sub(prior.fee.bytes()).ok_or_else(invalid)?;
        let n = bytes::<OrganizationInputLoan<'_>>(prior.stage_count)?;
        let cost = bytes::<OrganizationEvidence<'_>>(prior.stage_count)?;
        let fee = reserve(n, remaining.checked_sub(cost).ok_or_else(invalid)?, ctx)?;
        ctx.charge_work(prior.stage_count as u64, n as u64)?;
        let mut loans = Vec::with_capacity(prior.stage_count);
        if loans.capacity() != prior.stage_count {
            return Err(invalid());
        }
        for (at, row) in prior.positioned() {
            for stage in row.change().stages() {
                loans.push(OrganizationInputLoan::activity(at, stage, ctx)?);
            }
        }
        Ok(fee.retain(loans))
    }

    pub(in super::super::super) fn contribute_continuity(
        &mut self,
        maximum: usize,
    ) -> std::result::Result<usize, OrganizationActivityCloseFailure> {
        let now = self.clock.time();
        let plan = self
            .contribute(|ctx| {
                let base = &self.organization.base.state;
                let prior = self.contracts.prior_observations(maximum, ctx)?;
                let remaining = maximum.checked_sub(prior.fee.bytes()).ok_or_else(invalid)?;
                let alliances = self.alliances.settlement_rows(base, remaining, ctx)?;
                let remaining = remaining
                    .checked_sub(alliances.as_ref().map_or(0, |rows| rows.bytes()))
                    .ok_or_else(invalid)?;
                let edits = self.materials.organization_material_edits(ctx)?;
                let count = self.claims.claim_stage_count();
                let cost = bytes::<(
                    &str,
                    Option<&oasis7_world_state::gameplay_state::AgentClaimState>,
                )>(count)?;
                let _fee = reserve(cost, remaining, ctx)?;
                let mut claims = Vec::with_capacity(count);
                self.claims.append_claim_stages(&mut claims, ctx)?;
                let mut views = self.organization.views_with_tail(
                    Some(&self.agents),
                    &[],
                    Some(&prior),
                    count.checked_mul(2).ok_or_else(invalid)?,
                    remaining - cost,
                    ctx,
                )?;
                for (key, row) in claims {
                    ctx.charge_work(2, 0)?;
                    views
                        .activity
                        .push(OrganizationActivityStage::AgentClaim { key, row });
                    if let Some(value) = self.claims.accepted_sequence(key, ctx)? {
                        views
                            .activity
                            .push(OrganizationActivityStage::ClaimSequence {
                                key,
                                value: Some(value),
                            });
                    }
                }
                let read = views
                    .contract_read(base)
                    .with_blocked_agents(&self.latest_gameplay_policy(ctx)?.blocked_agents)
                    .with_settlement_alliances(
                        alliances.as_ref().map_or(&[], |r| r.settlement_edits()),
                    )
                    .with_latest_material_edits(edits);
                split(ctx.prepare_organization_lifecycle_census(read, now, maximum))
            })?
            .map_err(|e| self.poison_organization_close(e))?;
        let mut emitted = 0;
        for (actor, request, command) in plan.iter() {
            let front = self.contribute(|ctx| {
                let bytes = measure_json_with_work_v1(&(actor, request, command), &mut |v, b| {
                    ctx.charge_work(v, b)
                })
                .map_err(|e| match e {
                    JsonHashWorkErrorV1::Work(e) => PagedActionError::from(e),
                    _ => invalid(),
                })?;
                let n = bytes
                    .checked_mul(32)
                    .and_then(|v| v.checked_add(size_of::<crate::ActionEnvelope>()))
                    .ok_or_else(invalid)?;
                ctx.charge_work(1, n as u64)?;
                let fee = reserve(n, maximum, ctx)?;
                Ok(FrontData {
                    original: fee.retain(crate::ActionEnvelope {
                        id: 0,
                        action: crate::Action::WorldRule {
                            actor_id: actor.clone(),
                            request_id: request.clone(),
                            command: WorldRuleCommandV1::OrganizationContinuity {
                                command: command.clone(),
                            },
                        },
                        governance_authorization: None,
                        committed_recipe_origin: None,
                    }),
                })
            })?;
            let Some(body) =
                self.contribute_direct_estate_deposit(&front, None, &[], maximum, |_, _| Ok(true))?
            else {
                continue;
            };
            let meta = self
                .commands
                .stage
                .as_ref()
                .ok_or_else(invalid)?
                .module_event_metadata();
            let event =
                self.contribute(|ctx| Ok(ctx.wrap_tick_domain_event(meta, body, maximum)?))?;
            self.commands
                .stage
                .as_mut()
                .ok_or_else(invalid)?
                .append_indexed_system_rule(self.control, event)?;
            emitted += 1;
        }
        Ok(emitted)
    }
}
