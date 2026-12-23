//! Preserve the original action's Accepted and Rejected journal results.
use super::economic_contracts::EconomicContractRejection;
use super::{
    FrontData, TickFrame, actor_dispatch::PreparedActorBody, build_factory::FactoryBuildRejection,
    factory_service::FactoryServiceRejection, material_transit::MaterialTransferRejection,
    recipe::RecipeStartRejection, rule_frame::FrontRuleFeeRejection,
    starter_claims::StarterClaimRejection,
};
use crate::world::capability_authorization_command_stage::rule_phase::PaidRuleOutcome;
use crate::world::{
    World, module_runtime_labels::action_kind_label, paged_actions::PagedActionError,
    step::ACCEPTED_ACTION_NOTE,
};
use crate::{CausedBy, DomainEvent, RuleVerdict};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_world_state::control_page_cbor::{
    DomainEventParts, OwnedTickEvent, RejectReasonParts, TickEventMeta, TickTextList,
    WorldEventBodyParts,
};

/// An original outcome minted only by this Tick's native selectors.
pub(in crate::world) struct PreparedActionOutcome<'a> {
    front: &'a FrontData,
    event: OwnedTickEvent,
}

impl PreparedActionOutcome<'_> {
    pub(in crate::world) fn into_parts(self) -> (u64, OwnedTickEvent) {
        (self.front.original.id, self.event)
    }
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    fn prepare_outcome<'front>(
        &mut self,
        front: &'front FrontData,
        body: DomainEventParts<'_>,
        maximum: usize,
    ) -> Result<PreparedActionOutcome<'front>, PagedActionError> {
        self.ensure_tick_journal_stage()?;
        let stage = self
            .commands
            .stage
            .as_ref()
            .expect("admitted outcome Stage");
        let cause = CausedBy::Action(front.original.id);
        let meta = TickEventMeta {
            caused_by: Some(&cause),
            ..stage.module_event_metadata()
        };
        let event = self.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(1, 0)?;
            if !front.original.uses_budget(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid("outcome original pool"));
            }
            Ok(ctx.construct_tick_event_parts(meta, WorldEventBodyParts::Domain(body), maximum)?)
        })?;
        Ok(PreparedActionOutcome { front, event })
    }

    pub(super) fn prepare_product_rejected<'front>(
        &mut self,
        front: &'front FrontData,
        rejection: &super::product_validation::ProductValidationRejection<'_>,
        maximum: usize,
    ) -> Result<PreparedActionOutcome<'front>, PagedActionError> {
        let reason = self.contribute(|ctx| {
            ctx.charge_work(1, 0)?;
            rejection.reason_for(front).ok_or(PagedActionError::Invalid(
                "Product validation rejection original front",
            ))
        })?;
        self.prepare_outcome(
            front,
            DomainEventParts::ActionRejected {
                action_id: front.original.id,
                reason: RejectReasonParts::borrow_fields(reason),
            },
            maximum,
        )
    }

    pub(super) fn prepare_claim_release_rejected<'front>(
        &mut self,
        front: &'front FrontData,
        rejection: &super::claims::ClaimReleaseRejection<'_>,
        maximum: usize,
    ) -> Result<PreparedActionOutcome<'front>, PagedActionError> {
        let reason = self.contribute(|ctx| {
            ctx.charge_work(1, 0)?;
            rejection.reason_for(front).ok_or(PagedActionError::Invalid(
                "claim release rejection original front",
            ))
        })?;
        self.prepare_outcome(
            front,
            DomainEventParts::ActionRejected {
                action_id: front.original.id,
                reason: RejectReasonParts::borrow_fields(reason),
            },
            maximum,
        )
    }

    pub(super) fn prepare_claim_acquisition_rejected<'front>(
        &mut self,
        front: &'front FrontData,
        rejection: &super::claim_acquisition::ClaimAcquisitionRejection<'_>,
        maximum: usize,
    ) -> Result<PreparedActionOutcome<'front>, PagedActionError> {
        let reason = self.contribute(|ctx| {
            ctx.charge_work(1, 0)?;
            rejection.reason_for(front).ok_or(PagedActionError::Invalid(
                "claim acquisition rejection original front",
            ))
        })?;
        self.prepare_outcome(
            front,
            DomainEventParts::ActionRejected {
                action_id: front.original.id,
                reason: RejectReasonParts::borrow_fields(reason),
            },
            maximum,
        )
    }

    pub(super) fn prepare_starter_claim_rejected<'front>(
        &mut self,
        front: &'front FrontData,
        rejection: &StarterClaimRejection<'_>,
        maximum: usize,
    ) -> Result<PreparedActionOutcome<'front>, PagedActionError> {
        let reason = self.contribute(|ctx| {
            ctx.charge_work(1, 0)?;
            rejection.reason_for(front).ok_or(PagedActionError::Invalid(
                "starter claim rejection original front",
            ))
        })?;
        self.prepare_outcome(
            front,
            DomainEventParts::ActionRejected {
                action_id: front.original.id,
                reason: RejectReasonParts::borrow_fields(reason),
            },
            maximum,
        )
    }

    pub(super) fn prepare_front_accepted<'front>(
        &mut self,
        front: &'front FrontData,
        maximum: usize,
    ) -> Result<Option<PreparedActionOutcome<'front>>, PagedActionError> {
        let emit = self.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(3, 0)?;
            if !front.original.uses_budget(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid("outcome original pool"));
            }
            Ok(World::should_emit_action_accepted(&front.original.action))
        })?;
        if !emit {
            return Ok(None);
        }
        let action = &front.original.action;
        self.prepare_outcome(
            front,
            DomainEventParts::ActionAccepted {
                action_id: front.original.id,
                action_kind: action_kind_label(action),
                actor_id: action.actor_id().unwrap_or("system"),
                eta_ticks: 0,
                notes: TickTextList::Texts(&[ACCEPTED_ACTION_NOTE]),
            },
            maximum,
        )
        .map(Some)
    }

    pub(super) fn prepare_meta_progress_rejected<'front>(
        &mut self,
        front: &'front FrontData,
        rejection: &super::gameplay_meta::MetaProgressRejection<'_>,
        maximum: usize,
    ) -> Result<PreparedActionOutcome<'front>, PagedActionError> {
        let reason = self.contribute(|ctx| {
            ctx.charge_work(1, 0)?;
            rejection.reason_for(front).ok_or(PagedActionError::Invalid(
                "MetaProgress rejection original front",
            ))
        })?;
        self.prepare_outcome(
            front,
            DomainEventParts::ActionRejected {
                action_id: front.original.id,
                reason: RejectReasonParts::borrow_fields(reason),
            },
            maximum,
        )
    }

    pub(super) fn prepare_fee_rejected<'front>(
        &mut self,
        front: &'front FrontData,
        failure: &FrontRuleFeeRejection<'_>,
        maximum: usize,
    ) -> Result<PreparedActionOutcome<'front>, PagedActionError> {
        self.contribute(|ctx| {
            ctx.charge_work(1, 0)?;
            if !failure.matches(front, ctx.memory_budget()) {
                return Err(PagedActionError::Invalid(
                    "outcome fee rejection front or pool",
                ));
            }
            Ok(())
        })?;
        self.prepare_outcome(
            front,
            DomainEventParts::ActionRejected {
                action_id: front.original.id,
                reason: RejectReasonParts::borrow_fields(failure.reason()),
            },
            maximum,
        )
    }

    pub(super) fn prepare_alliance_action_rejected<'front>(
        &mut self,
        front: &'front FrontData,
        rejection: &super::gameplay_alliance::AllianceActionRejection<'_>,
        maximum: usize,
    ) -> Result<PreparedActionOutcome<'front>, PagedActionError> {
        let reason = self.contribute(|ctx| {
            ctx.charge_work(1, 0)?;
            rejection.reason_for(front).ok_or(PagedActionError::Invalid(
                "alliance founding rejection original front",
            ))
        })?;
        self.prepare_outcome(
            front,
            DomainEventParts::ActionRejected {
                action_id: front.original.id,
                reason: RejectReasonParts::borrow_fields(reason),
            },
            maximum,
        )
    }

    pub(super) fn prepare_war_declaration_rejected<'front>(
        &mut self,
        front: &'front FrontData,
        rejection: &super::war_declaration::WarDeclarationRejection<'_>,
        maximum: usize,
    ) -> Result<PreparedActionOutcome<'front>, PagedActionError> {
        let reason = self.contribute(|ctx| {
            ctx.charge_work(1, 0)?;
            rejection.reason_for(front).ok_or(PagedActionError::Invalid(
                "war declaration rejection original front",
            ))
        })?;
        self.prepare_outcome(
            front,
            DomainEventParts::ActionRejected {
                action_id: front.original.id,
                reason: RejectReasonParts::borrow_fields(reason),
            },
            maximum,
        )
    }

    pub(super) fn prepare_actor_rejected<'front>(
        &mut self,
        front: &'front FrontData,
        prepared: &PreparedActorBody<'_>,
        maximum: usize,
    ) -> Result<PreparedActionOutcome<'front>, PagedActionError> {
        let reason = self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|tx| {
                ctx.contribute(|ctx| {
                    ctx.charge_work(2, 0)?;
                    tx.validate_exact_transaction_identity(prepared.guard())?;
                    prepared
                        .rejection_for(front, ctx.memory_budget())
                        .ok_or(PagedActionError::Invalid("Actor rejection original front"))
                })
            })
        })?;
        self.prepare_outcome(
            front,
            DomainEventParts::ActionRejected {
                action_id: front.original.id,
                reason: RejectReasonParts::borrow_fields(reason),
            },
            maximum,
        )
    }

    pub(super) fn prepare_factory_rejected<'front>(
        &mut self,
        front: &'front FrontData,
        rejection: &FactoryServiceRejection<'_>,
        maximum: usize,
    ) -> Result<PreparedActionOutcome<'front>, PagedActionError> {
        let reason = self.contribute(|ctx| {
            ctx.charge_work(1, 0)?;
            rejection.reason_for(front).ok_or(PagedActionError::Invalid(
                "Factory rejection original front",
            ))
        })?;
        self.prepare_outcome(
            front,
            DomainEventParts::ActionRejected {
                action_id: front.original.id,
                reason: RejectReasonParts::borrow_fields(reason),
            },
            maximum,
        )
    }

    pub(super) fn prepare_factory_build_rejected<'front>(
        &mut self,
        front: &'front FrontData,
        rejection: &FactoryBuildRejection<'_>,
        maximum: usize,
    ) -> Result<PreparedActionOutcome<'front>, PagedActionError> {
        let reason = self.contribute(|ctx| {
            ctx.charge_work(1, 0)?;
            rejection.reason_for(front).ok_or(PagedActionError::Invalid(
                "Factory build rejection original front",
            ))
        })?;
        self.prepare_outcome(
            front,
            DomainEventParts::ActionRejected {
                action_id: front.original.id,
                reason: RejectReasonParts::borrow_fields(reason),
            },
            maximum,
        )
    }

    pub(super) fn prepare_recipe_start_rejected<'front>(
        &mut self,
        front: &'front FrontData,
        rejection: &RecipeStartRejection<'_>,
        maximum: usize,
    ) -> Result<PreparedActionOutcome<'front>, PagedActionError> {
        let reason = self.contribute(|ctx| {
            ctx.charge_work(1, 0)?;
            rejection.reason_for(front).ok_or(PagedActionError::Invalid(
                "Recipe start rejection original front",
            ))
        })?;
        self.prepare_outcome(
            front,
            DomainEventParts::ActionRejected {
                action_id: front.original.id,
                reason: RejectReasonParts::borrow_fields(reason),
            },
            maximum,
        )
    }

    pub(super) fn prepare_material_transfer_rejected<'front>(
        &mut self,
        front: &'front FrontData,
        rejection: &MaterialTransferRejection<'_>,
        maximum: usize,
    ) -> Result<PreparedActionOutcome<'front>, PagedActionError> {
        let reason = self.contribute(|ctx| {
            ctx.charge_work(1, 0)?;
            rejection.reason_for(front).ok_or(PagedActionError::Invalid(
                "material transfer rejection original front",
            ))
        })?;
        self.prepare_outcome(
            front,
            DomainEventParts::ActionRejected {
                action_id: front.original.id,
                reason: RejectReasonParts::borrow_fields(reason),
            },
            maximum,
        )
    }

    pub(super) fn prepare_economic_contract_rejected<'front>(
        &mut self,
        front: &'front FrontData,
        rejection: &EconomicContractRejection<'_>,
        maximum: usize,
    ) -> Result<PreparedActionOutcome<'front>, PagedActionError> {
        let reason = self.contribute(|ctx| {
            ctx.charge_work(1, 0)?;
            rejection.reason_for(front).ok_or(PagedActionError::Invalid(
                "economic contract rejection original front",
            ))
        })?;
        self.prepare_outcome(
            front,
            DomainEventParts::ActionRejected {
                action_id: front.original.id,
                reason: RejectReasonParts::borrow_fields(reason),
            },
            maximum,
        )
    }

    pub(super) fn publish_safe_refusal(
        &mut self,
        front: &FrontData,
        reason: &str,
        maximum: usize,
    ) -> Result<super::PublishedActionResult, PagedActionError> {
        self.publish_rule_rejection(
            front,
            |frame| {
                frame.prepare_outcome(
                    front,
                    DomainEventParts::ActionRejected {
                        action_id: front.original.id,
                        reason: RejectReasonParts::RuleDenied {
                            notes: TickTextList::Texts(&[reason]),
                        },
                    },
                    maximum,
                )
            },
            maximum,
        )
    }
    pub(super) fn prepare_rule_denied<'front>(
        &mut self,
        front: &'front FrontData,
        outcome: &PaidRuleOutcome,
        maximum: usize,
    ) -> Result<PreparedActionOutcome<'front>, PagedActionError> {
        self.contribute(|ctx| {
            ctx.charge_work(2, 0)?;
            if !outcome.uses_budget(ctx.memory_budget())
                || outcome.decision().action_id != front.original.id
                || outcome.decision().verdict != RuleVerdict::Deny
            {
                return Err(PagedActionError::Invalid(
                    "Rule denial outcome source/phase",
                ));
            }
            Ok(())
        })?;
        self.prepare_outcome(
            front,
            DomainEventParts::ActionRejected {
                action_id: front.original.id,
                reason: RejectReasonParts::RuleDenied {
                    notes: TickTextList::Strings(&outcome.decision().notes),
                },
            },
            maximum,
        )
    }

    pub(super) fn publish_action_outcome(
        &mut self,
        front: &FrontData,
        outcome: PreparedActionOutcome<'_>,
        maximum: usize,
    ) -> Result<u64, PagedActionError> {
        self.contribute(|ctx| {
            ctx.charge_work(1, 0)?;
            if !std::ptr::eq(outcome.front, front) {
                return Err(PagedActionError::Invalid("outcome original front"));
            }
            Ok(())
        })?;
        self.ensure_tick_journal_stage()?;
        let control = self.control;
        let stage = self
            .commands
            .stage
            .as_mut()
            .expect("admitted outcome Stage");
        let agents = &mut self.agents;
        let materials = &mut self.materials;
        stage.append_indexed_action_outcome_using(control, outcome, |body| {
            let prepared = control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| {
                    ctx.contribute(|ctx| {
                        if !front.original.uses_budget(ctx.memory_budget()) {
                            return Err(PagedActionError::Invalid("outcome original pool"));
                        }
                        let DomainEvent::ActionAccepted {
                            action_kind,
                            actor_id,
                            eta_ticks,
                            notes,
                            ..
                        } = body
                        else {
                            return Ok(None);
                        };
                        let action = &front.original.action;
                        let expected_kind = action_kind_label(action);
                        let expected_actor = action.actor_id().unwrap_or("system");
                        let bytes = action_kind
                            .len()
                            .checked_add(actor_id.len())
                            .and_then(|size| size.checked_add(notes.first().map_or(0, String::len)))
                            .ok_or(PagedActionError::Invalid("action outcome comparison work"))?;
                        ctx.charge_work(6, bytes as u64)?;
                        if !World::should_emit_action_accepted(action)
                            || action_kind != expected_kind
                            || actor_id != expected_actor
                            || *eta_ticks != 0
                            || notes.as_slice() != [ACCEPTED_ACTION_NOTE]
                        {
                            return Err(PagedActionError::Invalid(
                                "accepted original action identity",
                            ));
                        }
                        let normalization = materials.prepare_normalization(maximum, ctx)?;
                        agents.route_mailbox_data(body, maximum, ctx)?;
                        Ok(Some(normalization))
                    })
                })
            })?;
            if let Some(prepared) = prepared {
                prepared.apply();
            }
            Ok(())
        })
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_tick_action_outcome_tests.rs"]
mod tests;
