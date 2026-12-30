use super::World;
use crate::{
    ActionId, DomainEvent, MaterialStack, ProductValidationAttemptV1, ProductValidationDecision,
    ProductValidationDeliveryCursor, ProductValidationReceiptV1, WorldError, WorldEvent,
    WorldEventBody, WorldEventId,
};
use oasis7_wasm_abi::ModuleSandbox;

#[derive(Default, Debug, PartialEq, Eq)]
pub(crate) struct ValidationRecovery {
    pub(crate) routes: [Option<(usize, u64)>; 2],
    pub(crate) delivered: bool,
}

/// The host supplies the current rows. The paged host must not fetch an
/// attempt before the receipt identity has been checked.
pub(crate) struct ValidationOutput<'a> {
    pub(crate) job_id: ActionId,
    pub(crate) index: Option<u32>,
    pub(crate) actor: &'a str,
    pub(crate) stack: &'a MaterialStack,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ValidationPath<R, A> {
    Resume(R),
    Rejected(R),
    Interrupted(A),
    Fresh,
}

impl ValidationOutput<'_> {
    pub(crate) fn inspect<'a, C, E>(
        &self,
        ctx: &mut C,
        receipt: Option<&'a ProductValidationReceiptV1>,
        read_attempt: impl FnOnce(&mut C) -> Result<Option<&'a ProductValidationAttemptV1>, E>,
        pay_decision: impl FnOnce(&mut C) -> Result<(), E>,
        conflict: impl FnOnce(&mut C, std::fmt::Arguments<'_>) -> E,
    ) -> Result<ValidationPath<&'a ProductValidationReceiptV1, &'a ProductValidationAttemptV1>, E>
    {
        let id = self.job_id;
        let key = self.index;
        if receipt.is_some_and(|r| r.requester_agent_id != self.actor || r.stack != *self.stack) {
            return Err(conflict(
                ctx,
                format_args!(
                    "product validation receipt conflicts with job: job_id={id} index={key:?}"
                ),
            ));
        }
        let attempt = read_attempt(ctx)?;
        if attempt.is_some_and(|a| {
            a.requester_agent_id != self.actor
                || a.stack != *self.stack
                || receipt.is_some_and(|r| a.module_id != r.module_id)
        }) {
            return Err(conflict(
                ctx,
                format_args!(
                    "product validation attempt conflicts with job or receipt: job_id={id} index={key:?}"
                ),
            ));
        }
        if let Some(receipt) = receipt {
            pay_decision(ctx)?;
            return Ok(
                if World::product_validation_decision_matches_stack(&receipt.decision, self.stack) {
                    ValidationPath::Resume(receipt)
                } else {
                    ValidationPath::Rejected(receipt)
                },
            );
        }
        Ok(attempt.map_or(ValidationPath::Fresh, ValidationPath::Interrupted))
    }
}

// The seed uses the full output position, even though the persisted key is u32.
pub(crate) fn product_validation_seed(job_id: ActionId, index: usize, time: u64) -> u64 {
    job_id
        .wrapping_mul(1_000_003)
        .wrapping_add(index as u64)
        .wrapping_add(time)
}

impl World {
    pub(crate) fn append_missing_product_validation_blocker(
        &mut self,
        job_id: ActionId,
        requester_agent_id: &str,
        factory_id: &str,
        recipe_id: &str,
        stack: &MaterialStack,
        emitted: &mut Vec<WorldEvent>,
    ) -> Result<(), WorldError> {
        if self
            .state
            .factory_production_failure_dispositions
            .contains_key(&job_id)
        {
            return Ok(());
        }
        self.append_event(
            WorldEventBody::Domain(DomainEvent::FactoryProductionBlocked {
                action_id: job_id,
                requester_agent_id: requester_agent_id.to_string(),
                factory_id: factory_id.to_string(),
                recipe_id: recipe_id.to_string(),
                blocker_kind: "product_validation".to_string(),
                blocker_detail: format!(
                    "product validation rejected for {} before production settlement",
                    stack.kind
                ),
            }),
            None,
        )?;
        if let Some(event) = self.journal.events.last() {
            emitted.push(event.clone());
        }
        Ok(())
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Validation resume inputs mirror the persisted product validation transaction identity."
    )]
    pub(crate) fn resume_product_validation_receipt(
        &mut self,
        job_id: ActionId,
        validation_index: Option<u32>,
        requester_agent_id: &str,
        factory_id: &str,
        recipe_id: &str,
        stack: &MaterialStack,
        sandbox: &mut dyn ModuleSandbox,
        emitted: &mut Vec<WorldEvent>,
    ) -> Result<ValidationPath<(), String>, WorldError> {
        let output = ValidationOutput {
            job_id,
            index: validation_index,
            actor: requester_agent_id,
            stack,
        };
        let receipt = self
            .state
            .product_validation_receipts
            .get(&job_id)
            .and_then(|rows| {
                rows.iter()
                    .find(|row| row.validation_index == validation_index)
            });
        let path = output.inspect(
            &mut (),
            receipt,
            |_| {
                Ok(self
                    .state
                    .product_validation_attempts
                    .get(&job_id)
                    .and_then(|rows| {
                        rows.iter()
                            .find(|row| row.validation_index == validation_index)
                    }))
            },
            |_| Ok(()),
            |_, msg| WorldError::ResourceBalanceInvalid {
                reason: msg.to_string(),
            },
        )?;
        match path {
            ValidationPath::Resume(receipt) => {
                // Delivery mutates the journal and can call subscribers.
                let receipt = receipt.clone();
                self.ensure_product_validation_delivery(&receipt, sandbox)?;
                Ok(ValidationPath::Resume(()))
            }
            ValidationPath::Rejected(_) => {
                self.append_missing_product_validation_blocker(
                    job_id,
                    requester_agent_id,
                    factory_id,
                    recipe_id,
                    stack,
                    emitted,
                )?;
                Ok(ValidationPath::Rejected(()))
            }
            ValidationPath::Interrupted(attempt) => {
                Ok(ValidationPath::Interrupted(attempt.module_id.clone()))
            }
            ValidationPath::Fresh => Ok(ValidationPath::Fresh),
        }
    }

    fn ensure_product_validation_delivery(
        &mut self,
        receipt: &ProductValidationReceiptV1,
        sandbox: &mut dyn ModuleSandbox,
    ) -> Result<(), WorldError> {
        let recovery = self
            .product_validation_recovery(receipt, &self.state.product_validation_delivery_cursor);
        // Routing the first event can evict the journal front. Snapshot both
        // selected events and their original eras before cursor publication.
        let routes: Vec<_> = recovery
            .routes
            .into_iter()
            .flatten()
            .map(|(index, era)| (self.journal.events[index].clone(), era))
            .collect();
        for (event, era) in routes {
            self.route_product_validation_event_at(&event, era, sandbox)?;
        }
        if recovery.delivered {
            return Ok(());
        }
        let event_id = self.append_event(
            WorldEventBody::Domain(DomainEvent::ProductValidated {
                requester_agent_id: receipt.requester_agent_id.clone(),
                module_id: receipt.module_id.clone(),
                stack: receipt.stack.clone(),
                stack_limit: receipt.decision.stack_limit,
                tradable: receipt.decision.tradable,
                quality_levels: receipt.decision.quality_levels.clone(),
                notes: receipt.decision.notes.clone(),
            }),
            None,
        )?;
        let event_id_era = self.product_validation_event_id_era_after_append(event_id);
        if let Some(event) = self.journal.events.last() {
            let event = event.clone();
            self.route_product_validation_event_at(&event, event_id_era, sandbox)?;
        }
        Ok(())
    }

    pub(crate) fn product_validation_recovery(
        &self,
        receipt: &ProductValidationReceiptV1,
        cursor: &ProductValidationDeliveryCursor,
    ) -> ValidationRecovery {
        let Some(receipt_position) = self.journal.events.iter().rposition(|event| {
            matches!(
                &event.body,
                WorldEventBody::Domain(DomainEvent::ProductValidationRecorded {
                    receipt: recorded,
                }) if recorded == receipt
            )
        }) else {
            return ValidationRecovery::default();
        };
        let recorded_event = &self.journal.events[receipt_position];
        let mut recovery = ValidationRecovery::default();
        let recorded_event_id_era = self.product_validation_event_id_era_at(receipt_position);
        if !self.product_validation_routed_through(cursor, recorded_event, recorded_event_id_era) {
            recovery.routes[0] = Some((receipt_position, recorded_event_id_era));
        }
        let delivery_event = self
            .journal
            .events
            .iter()
            .enumerate()
            .skip(receipt_position.saturating_add(1))
            .take_while(|(_, event)| {
                !matches!(
                    &event.body,
                    WorldEventBody::Domain(DomainEvent::ProductValidationRecorded {
                        receipt: next,
                    }) if next.job_id == receipt.job_id
                        && next.validation_index == receipt.validation_index
                )
            })
            .find(|(_, event)| Self::product_validation_delivery_matches(event, receipt));
        if let Some((index, event)) = delivery_event {
            recovery.delivered = true;
            let era = self.product_validation_event_id_era_at(index);
            if !self.product_validation_routed_through(cursor, event, era) {
                recovery.routes[1] = Some((index, era));
            }
        }
        recovery
    }

    fn product_validation_event_was_routed(&self, event: &WorldEvent, event_id_era: u64) -> bool {
        self.product_validation_routed_through(
            &self.state.product_validation_delivery_cursor,
            event,
            event_id_era,
        )
    }

    fn product_validation_routed_through(
        &self,
        cursor: &ProductValidationDeliveryCursor,
        event: &WorldEvent,
        event_id_era: u64,
    ) -> bool {
        if cursor.has_routed(event_id_era, event.id) {
            return true;
        }
        let trace_prefix = product_validation_event_trace_prefix(event_id_era, event.id);
        self.journal.events.iter().any(|journal_event| {
            matches!(
                &journal_event.body,
                WorldEventBody::ModuleRuntimeCharged(charge)
                    if charge.trace_id.starts_with(trace_prefix.as_str())
            )
        })
    }

    pub(crate) fn route_product_validation_event(
        &mut self,
        event: &WorldEvent,
        sandbox: &mut dyn ModuleSandbox,
    ) -> Result<(), WorldError> {
        let event_id_era = self.product_validation_event_id_era_without_position(event.id);
        self.route_product_validation_event_at(event, event_id_era, sandbox)
    }

    pub(crate) fn route_product_validation_event_at(
        &mut self,
        event: &WorldEvent,
        event_id_era: u64,
        sandbox: &mut dyn ModuleSandbox,
    ) -> Result<(), WorldError> {
        if Self::is_product_validation_event(event)
            && self.product_validation_event_was_routed(event, event_id_era)
        {
            return Ok(());
        }
        if !Self::is_product_validation_event(event) {
            self.route_event_to_modules(event, sandbox)?;
            return Ok(());
        }
        // The cursor advances after the routing attempt completes. A zero-
        // subscriber result is also terminal for this committed event: a
        // later module activation must not replay historical events.
        self.route_event_to_modules_with_event_era(event, Some(event_id_era), sandbox)?;
        self.append_event(
            WorldEventBody::ProductValidationDeliveryCursorUpdated(
                ProductValidationDeliveryCursor {
                    routed_through_event_id: event.id,
                    event_id_era,
                },
            ),
            None,
        )?;
        Ok(())
    }

    pub(crate) fn product_validation_event_era_at_tail(
        event_id: WorldEventId,
        next_event_id: WorldEventId,
        next_event_id_era: u64,
    ) -> u64 {
        if next_event_id == 1 && event_id == u64::MAX {
            next_event_id_era.saturating_sub(1)
        } else {
            next_event_id_era
        }
    }

    fn product_validation_event_id_era_without_position(&self, event_id: WorldEventId) -> u64 {
        Self::product_validation_event_era_at_tail(
            event_id,
            self.next_event_id,
            self.next_event_id_era,
        )
    }

    pub(crate) fn product_validation_event_id_era_after_append(
        &self,
        event_id: WorldEventId,
    ) -> u64 {
        self.product_validation_event_id_era_without_position(event_id)
    }

    fn product_validation_event_id_era_at(&self, event_index: usize) -> u64 {
        let Some(last_event) = self.journal.events.last() else {
            return self.next_event_id_era;
        };
        let mut era = if self.next_event_id == 1 && last_event.id == u64::MAX {
            self.next_event_id_era.saturating_sub(1)
        } else {
            self.next_event_id_era
        };
        for pair in self.journal.events[event_index..].windows(2).rev() {
            if pair[0].id == u64::MAX && pair[1].id == 1 {
                era = era.saturating_sub(1);
            }
        }
        era
    }

    fn is_product_validation_event(event: &WorldEvent) -> bool {
        matches!(
            event.body,
            WorldEventBody::Domain(
                DomainEvent::ProductValidationAttemptStarted { .. }
                    | DomainEvent::ProductValidationRecorded { .. }
                    | DomainEvent::ProductValidated { .. }
            )
        )
    }

    fn product_validation_delivery_matches(
        event: &WorldEvent,
        receipt: &ProductValidationReceiptV1,
    ) -> bool {
        matches!(
            &event.body,
            WorldEventBody::Domain(DomainEvent::ProductValidated {
                requester_agent_id,
                module_id,
                stack,
                stack_limit,
                tradable,
                quality_levels,
                notes,
            }) if requester_agent_id == &receipt.requester_agent_id
                && module_id == &receipt.module_id
                && stack == &receipt.stack
                && *stack_limit == receipt.decision.stack_limit
                && *tradable == receipt.decision.tradable
                && quality_levels == &receipt.decision.quality_levels
                && notes == &receipt.decision.notes
        )
    }

    pub(crate) fn product_validation_decision_matches_stack(
        decision: &ProductValidationDecision,
        stack: &MaterialStack,
    ) -> bool {
        decision.accepted
            && decision.product_id == stack.kind
            && stack.amount > 0
            && stack.amount <= decision.stack_limit as i64
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Validation attempt inputs mirror the persisted product validation event schema."
    )]
    pub(crate) fn record_product_validation_attempt(
        &mut self,
        job_id: ActionId,
        validation_index: Option<u32>,
        requester_agent_id: &str,
        module_id: &str,
        stack: &MaterialStack,
        sandbox: &mut dyn ModuleSandbox,
        emitted: &mut Vec<WorldEvent>,
    ) -> Result<(), WorldError> {
        let attempt_event_id = self.append_event(
            WorldEventBody::Domain(DomainEvent::ProductValidationAttemptStarted {
                attempt: ProductValidationAttemptV1 {
                    job_id,
                    validation_index,
                    requester_agent_id: requester_agent_id.to_string(),
                    module_id: module_id.to_string(),
                    stack: stack.clone(),
                },
            }),
            None,
        )?;
        let attempt_event_id_era =
            self.product_validation_event_id_era_after_append(attempt_event_id);
        let pending = std::mem::take(emitted);
        for event in pending {
            self.route_product_validation_event(&event, sandbox)?;
        }
        if let Some(event) = self.journal.events.last().cloned() {
            self.route_product_validation_event_at(&event, attempt_event_id_era, sandbox)?;
        }
        Ok(())
    }

    pub(crate) fn fail_closed_product_validation(
        module_id: &str,
        stack: &MaterialStack,
        reason: impl Into<String>,
    ) -> (ProductValidationDecision, String) {
        let detail = format!(
            "product validation module failed and output was rejected: module_id={module_id} reason={}",
            reason.into()
        );
        (
            ProductValidationDecision::rejected(
                stack.kind.clone(),
                0,
                false,
                Vec::new(),
                vec![detail.clone()],
            ),
            detail,
        )
    }
}

pub(crate) fn product_validation_event_trace_id(
    event_id_era: u64,
    event_id: WorldEventId,
    instance_id: &str,
) -> String {
    let mut trace = String::new();
    write_product_validation_event_trace_id(event_id_era, event_id, instance_id, &mut trace)
        .expect("writing an event trace into String");
    trace
}

/// One exact formatter for Hot and the pre-admitted native event caller.
pub(crate) fn write_product_validation_event_trace_id(
    event_id_era: u64,
    event_id: WorldEventId,
    instance_id: &str,
    out: &mut impl std::fmt::Write,
) -> std::fmt::Result {
    if event_id_era == 0 {
        write!(out, "event-{event_id}-{instance_id}")
    } else {
        write!(out, "event-era-{event_id_era}-{event_id}-{instance_id}")
    }
}

fn product_validation_event_trace_prefix(event_id_era: u64, event_id: WorldEventId) -> String {
    if event_id_era == 0 {
        format!("event-{event_id}-")
    } else {
        format!("event-era-{event_id_era}-{event_id}-")
    }
}

#[cfg(test)]
mod tests {
    use super::{World, product_validation_event_trace_id};
    use crate::{
        DomainEvent, ModuleRuntimeChargeEvent, ProductValidationAttemptV1, WorldEvent,
        WorldEventBody,
    };
    use oasis7_agent_api::world_action::ResourceKind;

    #[test]
    fn old_era_charge_with_same_event_id_does_not_suppress_new_era_validation() {
        let mut world = World::new();
        world.journal.events.push(WorldEvent {
            id: 7,
            time: 0,
            caused_by: None,
            body: WorldEventBody::ModuleRuntimeCharged(ModuleRuntimeChargeEvent {
                module_id: "observer".to_string(),
                trace_id: product_validation_event_trace_id(0, 7, "observer"),
                payer_agent_id: "unused".to_string(),
                compute_fee_kind: ResourceKind::Data,
                compute_fee_amount: 0,
                electricity_fee_kind: ResourceKind::Electricity,
                electricity_fee_amount: 0,
                input_bytes: 0,
                output_bytes: 0,
                effect_count: 0,
                emit_count: 0,
            }),
        });
        let validation = WorldEvent {
            id: 7,
            time: 0,
            caused_by: None,
            body: WorldEventBody::Domain(DomainEvent::ProductValidationAttemptStarted {
                attempt: ProductValidationAttemptV1 {
                    job_id: 1,
                    validation_index: Some(0),
                    requester_agent_id: "builder".to_string(),
                    module_id: "validator".to_string(),
                    stack: crate::MaterialStack {
                        kind: "steel_plate".to_string(),
                        amount: 1,
                    },
                },
            }),
        };

        assert_eq!(
            product_validation_event_trace_id(1, validation.id, "observer"),
            "event-era-1-7-observer"
        );
        assert!(!world.product_validation_event_was_routed(&validation, 1));
    }
}

#[cfg(test)]
#[path = "../../../tests/unit/industrial_validation_resume_tests.rs"]
mod industrial_validation_resume_tests;
