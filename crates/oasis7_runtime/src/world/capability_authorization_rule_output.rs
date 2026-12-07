//! Interpret retained Rule output only after the enclosing route has completed.
//! The caller retains the actual invocation/output owners and publish boundary.
use super::{IndexedCommandControl, TrustedCommandStage, World};
use crate::world::capability_authorization_command_stage::{
    ModuleCallFailureForTarget, ModuleVmFailureView,
};
use crate::world::paged_actions::PagedActionError;
use crate::world::paged_actions::commands::authorization::tick::module_failure::{
    PaidModuleDiagnostic, construct_vm_failure,
};
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter};
use oasis7_wasm_abi::{ModuleCallErrorCode, ModuleSubscriptionStage};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, ModuleCallFailureParts, PaidModuleOutput, RuleDecisionRecordParts,
    TickEventMeta, TickTextList, WorldEventBodyParts,
};

use oasis7_world_state::rules::{OwnedTickRuleDecision, TickRuleDecodeFailure};

type Failure = ModuleCallFailureForTarget<PaidModuleDiagnostic, PagedActionError>;

/// Metadata is borrowed from the still-retained actual invocation, not inferred
/// from manifest.module_id (an instance can use a different invocation name).
pub(in crate::world) struct RuleOutputSource<'a> {
    pub(in crate::world) module_id: &'a str,
    pub(in crate::world) trace_id: &'a str,
    pub(in crate::world) output: &'a PaidModuleOutput,
    pub(in crate::world) action_id: u64,
    pub(in crate::world) stage: ModuleSubscriptionStage,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::paged_actions::tests::{
        Pages, bootstrap, limits, owner_world, pages, parent, quota, work,
    };
    use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
    use oasis7_proto::memory_budget::MemoryBudget;
    use oasis7_wasm_abi::{ModuleCallFailure, ModuleEmit, ModuleOutput};
    use serde_json::json;

    fn owner(world: World, pages: &Pages) -> crate::world::paged_actions::PagedActionWorld<Pages> {
        let owner = bootstrap(world, pages);
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&pages.memory, &mut io, work(), 1_000_000, || false).unwrap();
        owner
            .bootstrap_effects(&mut pages.clone(), &mut ctx)
            .map_err(|(_, error)| error)
            .unwrap()
    }

    #[test]
    fn foreign_rule_output_pool_aborts_the_actual_frame_before_history_changes() {
        let source_memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut source_io = quota();
        let mut source_ctx =
            ControlPageContext::new(&source_memory, &mut source_io, work(), 1_000_000, || false)
                .unwrap();
        let raw = serde_cbor::to_vec(&ModuleOutput {
            new_state: None,
            effects: vec![],
            emits: vec![],
            tick_lifecycle: None,
            output_bytes: 0,
        })
        .unwrap();
        let paid = source_ctx
            .try_decode_module_output_wire(&raw, 1 << 20)
            .unwrap()
            .unwrap();
        drop(source_ctx);
        let source_fee = paid.reserved_owned_bytes();
        assert!(source_fee > 0);
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let pages = pages(&memory);
        let owner = owner(World::new(), &pages);
        let mut budget = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut budget, work(), 1_000_000, || false).unwrap();
        let mut tx = ExecutionTransaction::begin(
            parent(owner.roots().clone()),
            [8; 32],
            &pages,
            &memory,
            limits(),
        )
        .unwrap();
        let mut sink = pages.clone();
        let backend =
            IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 1 << 20)
                .unwrap();
        let mut stage = TrustedCommandStage::new_indexed(owner_world(&owner), &backend).unwrap();
        let before = (
            stage.events.len(),
            stage.next_event_id,
            stage.next_event_id_era,
        );
        let result = stage.consume_indexed_rule_output(
            &backend,
            RuleOutputSource {
                module_id: "actual-invocation",
                trace_id: "actual-trace",
                output: &paid,
                action_id: 7,
                stage: ModuleSubscriptionStage::PreAction,
            },
            1 << 20,
        );
        assert!(matches!(
            result,
            Err(ModuleCallFailureForTarget::Fatal(
                PagedActionError::Invalid("rule output source pool mismatch")
            ))
        ));
        assert_eq!(
            (
                stage.events.len(),
                stage.next_event_id,
                stage.next_event_id_era
            ),
            before
        );
        assert!(backend.with_io(|_, _, _, ctx| ctx.is_poisoned()));
        drop(stage);
        drop(backend);
        assert!(ctx.is_poisoned());
        // The original output owner remains funded despite the rejected consumer.
        assert_eq!(paid.reserved_owned_bytes(), source_fee);
        assert_eq!(source_memory.used(), source_fee);
        drop(paid);
        assert_eq!(source_memory.used(), 0);
    }

    #[test]
    fn paid_rule_output_preserves_original_error_priority_and_complete_audit() {
        for case in 0..4 {
            let memory = MemoryBudget::new(256 << 20, 0).unwrap();
            let pages = pages(&memory);
            let mut initial = World::new();
            initial.state.time = 19;
            let owner = owner(initial, &pages);
            let mut budget = quota();
            let mut ctx =
                ControlPageContext::new(&memory, &mut budget, work(), 1_000_000, || false).unwrap();
            let mut tx = ExecutionTransaction::begin(
                parent(owner.roots().clone()),
                [8; 32],
                &pages,
                &memory,
                limits(),
            )
            .unwrap();
            let mut sink = pages.clone();
            let backend =
                IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 1 << 20)
                    .unwrap();
            let mut stage =
                TrustedCommandStage::new_indexed(owner_world(&owner), &backend).unwrap();
            let payload = match case {
                1 => json!({"action_id": 8, "verdict":"allow"}),
                3 => json!({"action_id":7,"verdict":19}),
                _ => json!({"action_id":7,"verdict":"allow","notes":["原始\n审计"]}),
            };
            let mut emits = vec![ModuleEmit {
                kind: "rule.decision".into(),
                payload: payload.clone(),
            }];
            if case == 2 {
                // Duplicate wins before attempting to decode the second payload.
                emits.push(ModuleEmit {
                    kind: "rule.decision".into(),
                    payload: json!(false),
                });
            }
            let output = ModuleOutput {
                new_state: None,
                effects: vec![],
                emits,
                tick_lifecycle: None,
                output_bytes: 0,
            };
            let raw = serde_cbor::to_vec(&output).unwrap();
            let paid = backend
                .with_control(|_, _, _, ctx| ctx.try_decode_module_output_wire(&raw, 1 << 20))
                .unwrap()
                .expect("fixture is a complete module output");
            let result = stage.consume_indexed_rule_output(
                &backend,
                RuleOutputSource {
                    module_id: "instance/规则",
                    trace_id: "actual-trace",
                    output: &paid,
                    action_id: 7,
                    stage: ModuleSubscriptionStage::PreAction,
                },
                1 << 20,
            );
            let mut hot = World::new();
            hot.state.time = 19;
            if case == 0 {
                let decision = result
                    .unwrap_or_else(|_| panic!("valid Rule output rejected"))
                    .unwrap();
                let original: crate::RuleDecision = serde_json::from_value(payload).unwrap();
                assert_eq!(decision.decision(), &original);
                hot.record_rule_decision(
                    crate::RuleDecisionRecord {
                        action_id: 7,
                        module_id: "instance/规则".into(),
                        stage: ModuleSubscriptionStage::PreAction,
                        verdict: original.verdict,
                        override_action: original.override_action,
                        cost: original.cost,
                        notes: original.notes,
                    },
                    Some(crate::CausedBy::Action(7)),
                )
                .unwrap();
            } else {
                let detail = match case {
                    1 => "rule decision action_id mismatch expected 7 got 8".into(),
                    2 => "multiple rule decisions emitted for stage PreAction".into(),
                    _ => format!(
                        "rule decision decode failed: {}",
                        serde_json::from_value::<crate::RuleDecision>(payload).unwrap_err()
                    ),
                };
                let original = ModuleCallFailure {
                    module_id: "instance/规则".into(),
                    trace_id: "actual-trace".into(),
                    code: ModuleCallErrorCode::InvalidOutput,
                    detail,
                };
                match result {
                    Err(ModuleCallFailureForTarget::Vm(failure)) => {
                        assert_eq!(failure.failure(), &original)
                    }
                    _ => panic!("Rule business rejection lost its original domain"),
                }
                hot.append_event(crate::WorldEventBody::ModuleCallFailed(original), None)
                    .unwrap();
            }
            assert_eq!(stage.events, hot.journal.events, "case={case}");
            assert_eq!(stage.next_event_id, hot.next_event_id);
            assert_eq!(stage.next_event_id_era, hot.next_event_id_era);
            assert!(!backend.with_io(|_, _, _, ctx| ctx.is_poisoned()));
        }
    }
}

fn invalid<C: FnMut() -> bool>(
    source: &RuleOutputSource<'_>,
    detail: std::fmt::Arguments<'_>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<PaidModuleDiagnostic, PagedActionError> {
    construct_vm_failure(
        source.module_id,
        source.trace_id,
        ModuleCallErrorCode::InvalidOutput,
        detail,
        ctx,
    )
}

fn extract<C: FnMut() -> bool>(
    source: &RuleOutputSource<'_>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Result<Option<OwnedTickRuleDecision>, PaidModuleDiagnostic>, PagedActionError> {
    ctx.contribute(|ctx| {
        ctx.qualify_owned_control_allocations()?;
        if !source.output.uses_budget(ctx.memory_budget()) {
            return Err(PagedActionError::Invalid(
                "rule output source pool mismatch",
            ));
        }
        let mut decision: Option<OwnedTickRuleDecision> = None;
        for emit in &source.output.output().emits {
            ctx.charge_work(1, emit.kind.len() as u64)?;
            if emit.kind != "rule.decision" {
                continue;
            }
            if decision.is_some() {
                ctx.charge_work(1, 32)?;
                return Ok(Err(invalid(
                    source,
                    format_args!(
                        "multiple rule decisions emitted for stage {:?}",
                        source.stage
                    ),
                    ctx,
                )?));
            }
            let parsed = match ctx.decode_tick_rule_decision(&emit.payload, maximum) {
                Ok(value) => value,
                Err(TickRuleDecodeFailure::Control(error)) => return Err(error.into()),
                Err(TickRuleDecodeFailure::Invalid(error)) => {
                    // This concrete reader retains diagnostics::prepare funding:
                    // at least 4 * (1024 + schema + 6 * longest source scalar).
                    // Its Serde profile emits owned messages, never I/O errors;
                    // Display adds only fixed punctuation and line/column integers.
                    // Thus this bounds both source scans, not arbitrary Display.
                    let work = error
                        .reserved_owned_bytes()
                        .checked_mul(20)
                        .and_then(|n| n.checked_add(128))
                        .ok_or(PagedActionError::Invalid("rule decode diagnostic work"))?;
                    ctx.charge_work(2, work as u64)?;
                    return Ok(Err(invalid(
                        source,
                        format_args!("rule decision decode failed: {}", error.error()),
                        ctx,
                    )?));
                }
            };
            if parsed.decision().action_id != source.action_id {
                ctx.charge_work(2, 40)?;
                return Ok(Err(invalid(
                    source,
                    format_args!(
                        "rule decision action_id mismatch expected {} got {}",
                        source.action_id,
                        parsed.decision().action_id
                    ),
                    ctx,
                )?));
            }
            decision = Some(parsed);
        }
        Ok(Ok(decision))
    })
}

impl TrustedCommandStage<'_> {
    /// Consume one captured output in original route order. The enclosing
    /// phase must complete every invocation before calling this method.
    pub(in crate::world) fn consume_indexed_rule_output<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        source: RuleOutputSource<'_>,
        maximum: usize,
    ) -> Result<Option<OwnedTickRuleDecision>, Failure>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let same_control = matches!(self.control, super::CommandControl::Indexed(actual)
            if std::ptr::addr_eq(actual, io as &dyn super::CommandEffectBackend));
        let result = io
            .with_io(|tx, _, _, ctx| {
                tx.contribute(|_| {
                    ctx.contribute(|ctx| {
                        if !same_control {
                            return Err(PagedActionError::Invalid(
                                "rule output Stage control mismatch",
                            ));
                        }
                        extract(&source, maximum, ctx)
                    })
                })
            })
            .map_err(ModuleCallFailureForTarget::Fatal)?;
        let (id, _, _) = World::preview_next_event_id(self.next_event_id, self.next_event_id_era);
        match result {
            Ok(None) => Ok(None),
            Ok(Some(decision)) => {
                let value = decision.decision();
                let cause = crate::CausedBy::Action(source.action_id);
                let event = io
                    .with_io(|tx, _, _, ctx| {
                        tx.contribute(|_| {
                            ctx.construct_tick_rule_record(
                                TickEventMeta {
                                    id,
                                    time: self.now,
                                    caused_by: Some(&cause),
                                },
                                RuleDecisionRecordParts {
                                    action_id: source.action_id,
                                    module_id: source.module_id,
                                    stage: &source.stage,
                                    verdict: &value.verdict,
                                    override_action: value.override_action.as_ref(),
                                    cost: &value.cost,
                                    notes: TickTextList::Strings(&value.notes),
                                },
                                maximum,
                            )
                            .map_err(PagedActionError::from)
                        })
                    })
                    .map_err(ModuleCallFailureForTarget::Fatal)?;
                self.append_indexed_rule_event(io, source.action_id, event)
                    .map_err(ModuleCallFailureForTarget::Fatal)?;
                Ok(Some(decision))
            }
            Err(failure) => {
                let value = failure.failure();
                let event = io
                    .with_io(|tx, _, _, ctx| {
                        tx.contribute(|_| {
                            ctx.construct_tick_event_parts(
                                TickEventMeta {
                                    id,
                                    time: self.now,
                                    caused_by: None,
                                },
                                WorldEventBodyParts::ModuleCallFailed(ModuleCallFailureParts {
                                    module_id: &value.module_id,
                                    trace_id: &value.trace_id,
                                    code: &value.code,
                                    detail: &value.detail,
                                }),
                                maximum,
                            )
                            .map_err(PagedActionError::from)
                        })
                    })
                    .map_err(ModuleCallFailureForTarget::Fatal)?;
                self.append_indexed_module_event(io, event)
                    .map_err(ModuleCallFailureForTarget::Fatal)?;
                Err(ModuleCallFailureForTarget::Vm(failure))
            }
        }
    }
}
