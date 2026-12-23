//! Private complete Rule-phase composition. The enclosing tick driver must
//! first perform its real depreciation, front, governance, safe-alternative,
//! and economy-module prologue. This module grants neither a tick nor Ready.
use super::{
    CommandControl, CommandEffectBackend, IndexedCommandControl, ModuleCallFailureForTarget,
    ModulePreparationFailure, ModuleTraceOwner, RawCommandWorker, TrustedCommandStage,
    module_call_ports::execute_module_call_for_target_with_trace,
    module_rule_input as rule_input,
    module_target::{PaidModuleCallTarget, PaidModuleSources},
    rule_output::RuleOutputSource,
};
use crate::world::module_routing_runtime::MovementRulePhase;
use crate::world::module_runtime_labels::action_kind_label;
use crate::world::paged_actions::PagedActionError;
use crate::world::paged_actions::commands::authorization::json::action_envelope_json;
use crate::world::paged_actions::commands::authorization::tick::{
    module_failure::{self, PaidModuleBusinessError, PaidModuleVm},
    module_selection::{ModuleSelectionSources, collect_paid_module_invocations},
};
use crate::world::paid_rule_preparation::PaidRulePreparation;
use crate::{Action, ActionEnvelope, ResourceDelta, RuleDecision, RuleVerdict, WorldEvent};
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, requested_btree_bytes};
use oasis7_wasm_abi::ModuleSubscriptionStage;
use oasis7_wasm_router::{
    PrepareFailure, prepare_subscriptions_with_hooks,
    prepared_module_subscribes_to_action_with_hooks,
};
use oasis7_world_state::control_page_cbor::{ControlPageContext, PaidModuleOutput};
use oasis7_world_state::rules::OwnedTickRuleDecision;
use std::fmt;
use std::mem::size_of;

type Result<T> = std::result::Result<T, RulePhaseFailure>;
pub(in crate::world) enum RulePhaseFailure {
    Fatal(PagedActionError),
    Vm(PaidModuleVm),
    Business(PaidModuleBusinessError),
}
impl From<PagedActionError> for RulePhaseFailure {
    fn from(error: PagedActionError) -> Self {
        Self::Fatal(error)
    }
}
fn arithmetic() -> PagedActionError {
    PagedActionError::Invalid("Rule phase arithmetic")
}
fn add(a: usize, b: usize) -> std::result::Result<usize, PagedActionError> {
    a.checked_add(b).ok_or_else(arithmetic)
}
fn mul(a: usize, b: usize) -> std::result::Result<usize, PagedActionError> {
    a.checked_mul(b).ok_or_else(arithmetic)
}
fn amount(a: usize) -> std::result::Result<u64, PagedActionError> {
    u64::try_from(a).map_err(|_| arithmetic())
}

pub(in crate::world) type ReadReducerState<'a, C> = dyn Fn(
        &str,
        &mut ControlPageContext<'_, C>,
    ) -> std::result::Result<Option<&'a [u8]>, PagedActionError>
    + 'a;

pub(in crate::world) struct RulePhaseSources<'a, 'state, C> {
    pub(in crate::world) modules: PaidModuleSources<'a>,
    pub(in crate::world) journal_limit: u64,
    pub(in crate::world) read_reducer_state: &'state ReadReducerState<'state, C>,
}

#[derive(Clone, Copy)]
struct RouteJournal {
    entry_retained: u64,
    tick_start: usize,
    maximum: u64,
}

impl RouteJournal {
    fn new<C>(stage: &TrustedCommandStage<'_>, sources: &RulePhaseSources<'_, '_, C>) -> Self {
        Self {
            entry_retained: sources.modules.journal_height,
            tick_start: stage.events.len(),
            maximum: sources.journal_limit.max(1),
        }
    }

    fn next_route(self, event_count: usize) -> RoutePrefix {
        RoutePrefix {
            retained: self
                .entry_retained
                .saturating_add((event_count - self.tick_start) as u64)
                .min(self.maximum),
            events_before: event_count,
        }
    }
}

struct RoutePrefix {
    retained: u64,
    events_before: usize,
}

impl RoutePrefix {
    fn height(&self, event_count: usize) -> u64 {
        self.retained
            .saturating_add((event_count - self.events_before) as u64)
    }
}

/// Result graph precedes its conservative clone/merge phase charge on drop.
pub(in crate::world) struct PaidMergedRule {
    value: RuleDecision,
    _fee: MemoryReservation,
}
impl PaidMergedRule {
    pub(in crate::world) fn decision(&self) -> &RuleDecision {
        &self.value
    }
}
pub(in crate::world) struct PaidRuleOutcome {
    merged: PaidMergedRule,
    general: Option<PaidMergedRule>,
}
impl PaidRuleOutcome {
    #[cfg(test)]
    pub(in crate::world) fn from_decision_for_test<C: FnMut() -> bool>(
        decision: &RuleDecision,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> std::result::Result<Self, PagedActionError> {
        Ok(Self {
            merged: merge(decision.action_id, std::iter::once(decision), maximum, ctx)?,
            general: None,
        })
    }

    #[cfg(test)]
    pub(in crate::world) fn with_general_for_test<C: FnMut() -> bool>(
        mut self,
        decision: &RuleDecision,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> std::result::Result<Self, PagedActionError> {
        self.general = Some(merge(
            decision.action_id,
            std::iter::once(decision),
            maximum,
            ctx,
        )?);
        Ok(self)
    }

    pub(in crate::world) fn uses_budget(
        &self,
        budget: &oasis7_proto::memory_budget::MemoryBudget,
    ) -> bool {
        self.merged._fee.uses_budget(budget)
            && self
                .general
                .as_ref()
                .is_none_or(|value| value._fee.uses_budget(budget))
    }
    pub(in crate::world) fn decision(&self) -> &RuleDecision {
        self.merged.decision()
    }
    pub(in crate::world) fn movement_rejection_cost(&self) -> Option<&ResourceDelta> {
        self.general
            .as_ref()
            .map(|general| &general.decision().cost)
    }
}
struct Captured<'a> {
    module_id: &'a str,
    trace: ModuleTraceOwner,
    output: PaidModuleOutput,
}

#[derive(Clone, Copy)]
enum OutputDisposition {
    CaptureRuleDecisions,
    Discard,
}

struct ActionSubscriptionRequest<'a> {
    envelope: &'a ActionEnvelope,
    movement_phase: MovementRulePhase,
    subscription_stage: ModuleSubscriptionStage,
    result_event: Option<&'a WorldEvent>,
    output_disposition: OutputDisposition,
    maximum: usize,
}

struct ActionSubscriptionPass<'a> {
    captured: Option<Rows<Captured<'a>>>,
    invoked: usize,
}

pub(in crate::world) struct PostActionRouteRequest<'a> {
    pub(in crate::world) envelope: &'a ActionEnvelope,
    pub(in crate::world) result_event: Option<&'a WorldEvent>,
    pub(in crate::world) maximum: usize,
}
/// Only inline rows are held here. Each row's dynamic graph has its own opaque
/// owner. Replacement backing is funded before moving rows and dropping old
/// backing; the old buffer is freed before its old charge is returned.
struct Rows<T> {
    values: Vec<T>,
    fee: MemoryReservation,
    _root_fee: MemoryReservation,
}
impl<T> Rows<T> {
    fn new<C: FnMut() -> bool>(
        ctx: &mut ControlPageContext<'_, C>,
    ) -> std::result::Result<Self, PagedActionError> {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(1, size_of::<Self>() as u64)?;
        let root_fee = ctx
            .memory_budget()
            .reserve(size_of::<Self>(), MemoryClass::Ordinary)?;
        Ok(Self {
            values: Vec::new(),
            fee: ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?,
            _root_fee: root_fee,
        })
    }
    fn reserve_one<C: FnMut() -> bool>(
        &mut self,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> std::result::Result<(), PagedActionError> {
        // Even an existing backing still receives a new inline holder write.
        // Pay it before either branch can authorize the later push.
        ctx.charge_work(1, size_of::<T>() as u64)?;
        if self.values.len() < self.values.capacity() {
            return Ok(());
        }
        ctx.qualify_owned_control_allocations()?;
        let required = add(self.values.len(), 1)?;
        let capacity = self
            .values
            .capacity()
            .checked_mul(2)
            .unwrap_or(required)
            .max(required);
        let capacity = if size_of::<T>() == 0 {
            capacity
        } else {
            capacity.min(maximum / size_of::<T>())
        };
        if capacity < required {
            return Err(PagedActionError::Invalid("Rule capture maximum bytes"));
        }
        let bytes = mul(capacity, size_of::<T>())?;
        if bytes > maximum {
            return Err(PagedActionError::Invalid("Rule capture maximum bytes"));
        }
        ctx.charge_work(
            amount(add(self.values.len(), 1)?)?,
            amount(add(bytes, mul(self.values.len(), size_of::<T>())?)?)?,
        )?;
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let mut next = Vec::with_capacity(capacity);
        if next.capacity() != capacity {
            return Err(PagedActionError::Invalid("Rule capture capacity"));
        }
        next.append(&mut self.values);
        let previous = std::mem::replace(&mut self.values, next);
        drop(previous);
        let previous = std::mem::replace(&mut self.fee, fee);
        drop(previous);
        Ok(())
    }
    fn push(&mut self, value: T) {
        assert!(self.values.len() < self.values.capacity());
        self.values.push(value);
    }
}

#[allow(clippy::too_many_arguments)]
pub(in crate::world) fn run_rule_phases<R, W, C>(
    stage: &mut TrustedCommandStage<'_>,
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    sources: &RulePhaseSources<'_, '_, C>,
    envelope: &ActionEnvelope,
    worker: &mut RawCommandWorker<'_>,
    maximum: usize,
) -> Result<PaidRuleOutcome>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    let journal = RouteJournal::new(stage, sources);
    if matches!(envelope.action, Action::MoveAgent { .. }) {
        let general = run_phase(
            stage,
            control,
            sources,
            journal,
            envelope,
            MovementRulePhase::General,
            worker,
            maximum,
        )?;
        let pricing_action = if general.decision().verdict == RuleVerdict::Modify {
            general
                .decision()
                .override_action
                .as_ref()
                .unwrap_or(&envelope.action)
        } else {
            &envelope.action
        };
        let priced = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.clone_pricing_action_envelope(envelope, pricing_action, maximum)
                        .map_err(PagedActionError::from)
                })
            })
        })?;
        let pricing = run_phase(
            stage,
            control,
            sources,
            journal,
            priced.envelope(),
            MovementRulePhase::Pricing,
            worker,
            maximum,
        )?;
        let merged = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    merge(
                        envelope.id,
                        [general.decision(), pricing.decision()].into_iter(),
                        maximum,
                        ctx,
                    )
                })
            })
        })?;
        Ok(PaidRuleOutcome {
            merged,
            general: Some(general),
        })
    } else {
        let merged = run_phase(
            stage,
            control,
            sources,
            journal,
            envelope,
            MovementRulePhase::All,
            worker,
            maximum,
        )?;
        Ok(PaidRuleOutcome {
            merged,
            general: None,
        })
    }
}

#[allow(clippy::too_many_arguments)]
fn run_phase<R, W, C>(
    stage: &mut TrustedCommandStage<'_>,
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    sources: &RulePhaseSources<'_, '_, C>,
    journal: RouteJournal,
    envelope: &ActionEnvelope,
    phase: MovementRulePhase,
    worker: &mut RawCommandWorker<'_>,
    maximum: usize,
) -> Result<PaidMergedRule>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    let pass = run_action_subscription_pass(
        stage,
        control,
        sources,
        journal,
        ActionSubscriptionRequest {
            envelope,
            movement_phase: phase,
            subscription_stage: ModuleSubscriptionStage::PreAction,
            result_event: None,
            output_disposition: OutputDisposition::CaptureRuleDecisions,
            maximum,
        },
        worker,
    )?;
    let captured = match pass.captured {
        Some(captured) => captured,
        None => {
            return Err(RulePhaseFailure::Fatal(PagedActionError::Invalid(
                "PreAction Rule capture missing",
            )));
        }
    };
    // Hot publishes/trims this route before interpreting captured Rule emits.
    // Even an empty route crosses the explicit begin/finish boundary.
    // The shared suffix only admits policy hooks with no emits or policy.allow;
    // any rule.decision from a hook aborts that suffix before this point. Thus
    // capturing successful main outputs preserves the original Rule candidates
    // without cloning outputs or extending capture into policy calls.
    // No Rule audit is published until every actual invocation and suffix in
    // this phase has succeeded. Borrow outputs and traces in original order.
    let mut decisions =
        control.with_io(|tx, _, _, ctx| tx.contribute(|_| ctx.contribute(Rows::new)))?;
    control.with_io(|tx, _, _, ctx| {
        tx.contribute(|_| {
            ctx.contribute(|ctx| {
                ctx.charge_work(amount(add(captured.values.len(), 1)?)?, 0)
                    .map_err(PagedActionError::from)
            })
        })
    })?;
    for output in &captured.values {
        let decision = stage
            .consume_indexed_rule_output(
                control,
                RuleOutputSource {
                    module_id: output.module_id,
                    trace_id: output.trace.text(),
                    output: &output.output,
                    action_id: envelope.id,
                    stage: ModuleSubscriptionStage::PreAction,
                },
                maximum,
            )
            .map_err(|error| match error {
                ModuleCallFailureForTarget::Vm(error) => {
                    RulePhaseFailure::Vm(PaidModuleVm::Diagnostic(error))
                }
                ModuleCallFailureForTarget::Fatal(error) => RulePhaseFailure::Fatal(error),
            })?;
        if let Some(decision) = decision {
            control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| ctx.contribute(|ctx| decisions.reserve_one(maximum, ctx)))
            })?;
            decisions.push(decision);
        }
    }
    control
        .with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    merge(
                        envelope.id,
                        decisions.values.iter().map(OwnedTickRuleDecision::decision),
                        maximum,
                        ctx,
                    )
                })
            })
        })
        .map_err(RulePhaseFailure::Fatal)
}

pub(in crate::world) fn run_post_action_subscription_pass<R, W, C>(
    stage: &mut TrustedCommandStage<'_>,
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    sources: &RulePhaseSources<'_, '_, C>,
    request: PostActionRouteRequest<'_>,
    worker: &mut RawCommandWorker<'_>,
) -> Result<usize>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    let journal = RouteJournal::new(stage, sources);
    let pass = run_action_subscription_pass(
        stage,
        control,
        sources,
        journal,
        ActionSubscriptionRequest {
            envelope: request.envelope,
            movement_phase: MovementRulePhase::All,
            subscription_stage: ModuleSubscriptionStage::PostAction,
            result_event: request.result_event,
            output_disposition: OutputDisposition::Discard,
            maximum: request.maximum,
        },
        worker,
    )?;
    Ok(pass.invoked)
}

fn run_action_subscription_pass<'source, R, W, C>(
    stage: &mut TrustedCommandStage<'_>,
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    sources: &RulePhaseSources<'source, '_, C>,
    journal: RouteJournal,
    request: ActionSubscriptionRequest<'_>,
    worker: &mut RawCommandWorker<'_>,
) -> Result<ActionSubscriptionPass<'source>>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    let envelope = request.envelope;
    let phase = request.movement_phase;
    let maximum = request.maximum;
    let same = matches!(
        stage.control,
        CommandControl::Indexed(actual) if std::ptr::addr_eq(actual, control as &dyn CommandEffectBackend)
    );
    control.with_io(|tx, _, _, ctx| {
        tx.contribute(|_| {
            ctx.contribute(|ctx| {
                ctx.qualify_owned_control_allocations()?;
                ctx.charge_work(1, 0)?;
                if !same {
                    return Err(PagedActionError::Invalid(
                        "ordinary Rule route Stage control mismatch",
                    ));
                }
                Ok::<_, PagedActionError>(())
            })
        })
    })?;
    let route = journal.next_route(stage.events.len());
    // Original complete public JSON is constructed once, before inventory
    // selection and before any per-manifest shape/regex validation.
    let json = control.with_io(|tx, _, _, ctx| {
        tx.contribute(|_| {
            ctx.contribute(|ctx| {
                action_envelope_json(envelope, maximum, ctx).map_err(|error| error.into_fatal())
            })
        })
    })?;
    let selected = control.with_io(|tx, _, _, ctx| {
        tx.contribute(|_| {
            // A business inventory error stays a business result, not a fatal
            // context contribution. The enclosing route owns its final boundary.
            ctx.contribute(|ctx| {
                match collect_paid_module_invocations(
                    ModuleSelectionSources {
                        modules: sources.modules.modules,
                    },
                    maximum,
                    ctx,
                ) {
                    Ok(rows) => Ok(Ok(rows)),
                    Err(ModulePreparationFailure::Business(error)) => Ok(Err(error)),
                    Err(ModulePreparationFailure::Fatal(error)) => Err(error),
                }
            })
        })
    })?;
    let selected = selected.map_err(RulePhaseFailure::Business)?;
    let mut captured = match request.output_disposition {
        OutputDisposition::CaptureRuleDecisions => {
            Some(control.with_io(|tx, _, _, ctx| tx.contribute(|_| ctx.contribute(Rows::new)))?)
        }
        OutputDisposition::Discard => None,
    };
    let mut invoked = 0usize;
    // Charge the actual future row iterator, including the terminal next on
    // an empty route, separately from selection construction and matching.
    control.with_io(|tx, _, _, ctx| {
        tx.contribute(|_| {
            ctx.contribute(|ctx| {
                ctx.charge_work(amount(add(selected.invocations().len(), 1)?)?, 0)
                    .map_err(PagedActionError::from)
            })
        })
    })?;
    for invocation in selected.invocations() {
        // This is the original closed movement phase selector, not a second
        // subscription grammar. Other phases validate every included manifest.
        control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.charge_work(1, amount(invocation.module_id.len())?)
                        .map_err(PagedActionError::from)
                })
            })
        })?;
        if !phase.includes(invocation.module_id) {
            continue;
        }
        let subscribed = {
            let mut hooks = PaidRulePreparation::new(control, worker);
            let prepared = match prepare_subscriptions_with_hooks(
                &invocation.manifest.subscriptions,
                &invocation.manifest.module_id,
                &mut hooks,
            ) {
                Ok(prepared) => prepared,
                Err(PrepareFailure::Control(error)) => return Err(RulePhaseFailure::Fatal(error)),
                Err(PrepareFailure::Domain(error)) => {
                    let failure = control.with_io(|tx, _, _, ctx| {
                        tx.contribute(|_| {
                            ctx.contribute(|ctx| {
                                module_failure::construct_module_business_error(
                                    module_failure::ModuleBusinessErrorParts::ModuleChangeInvalid {
                                        prefix: "",
                                        value: error.message(),
                                    },
                                    ctx,
                                )
                            })
                        })
                    })?;
                    return Err(RulePhaseFailure::Business(failure));
                }
            };
            prepared_module_subscribes_to_action_with_hooks(
                &prepared,
                request.subscription_stage,
                action_kind_label(&envelope.action),
                json.value(),
                &mut hooks,
            )?
        };
        if !subscribed {
            continue;
        }
        let (trace, input) = rule_input::prepare_action_rule_input(
            stage,
            control,
            rule_input::RuleInputPrefix {
                world_manifest: sources.modules.world_manifest,
                journal_height: route.height(stage.events.len()),
            },
            rule_input::RuleActionInputRequest {
                module_id: invocation.module_id,
                instance_id: invocation.instance_id,
                manifest: invocation.manifest,
                envelope,
                stage: request.subscription_stage,
                result_event: request.result_event,
            },
            |key, ctx| (sources.read_reducer_state)(key, ctx),
            maximum,
        )?;
        if let Some(captured) = captured.as_mut() {
            control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| ctx.contribute(|ctx| captured.reserve_one(maximum, ctx)))
            })?;
        }
        let (trace, output) = {
            let mut source = sources.modules;
            source.journal_height = route.height(stage.events.len());
            let mut target = PaidModuleCallTarget::new(stage, control, source, maximum)?;
            execute_module_call_for_target_with_trace(
                &mut target,
                invocation.module_id,
                invocation.instance_id,
                invocation.manifest,
                trace,
                input,
                worker,
            )
            .map_err(|error| match error {
                ModuleCallFailureForTarget::Vm(error) => RulePhaseFailure::Vm(error),
                ModuleCallFailureForTarget::Fatal(error) => RulePhaseFailure::Fatal(error),
            })?
        };
        if let Some(captured) = captured.as_mut() {
            captured.push(Captured {
                module_id: invocation.module_id,
                trace,
                output,
            });
        } else {
            drop((trace, output));
        }
        invoked = invoked
            .checked_add(1)
            .ok_or_else(|| RulePhaseFailure::Fatal(arithmetic()))?;
    }
    // The next route reads the retained prefix. This completed route keeps
    // its capture order for the Rule audit pass without trimming private events.
    Ok(ActionSubscriptionPass { captured, invoked })
}

/// Reuse the original merge policy. Only its allocation plan lives here: no
/// duplicate verdict, override, overflow, or note-order implementation.
fn merge<'a, C, I>(
    action_id: u64,
    decisions: I,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> std::result::Result<PaidMergedRule, PagedActionError>
where
    C: FnMut() -> bool,
    I: Iterator<Item = &'a RuleDecision> + Clone,
{
    ctx.qualify_owned_control_allocations()?;
    let mut cloned = 0usize;
    let mut notes = 0usize;
    let mut entries = 0usize;
    let mut count = 0usize;
    let mut source = decisions.clone();
    loop {
        ctx.charge_work(1, 0)?;
        let Some(decision) = source.next() else {
            break;
        };
        // Retained storage conservatively bounds the audited derived clone;
        // it also qualifies every actual Action child, not a shallow estimate.
        cloned = add(
            cloned,
            ctx.tick_rule_decision_retained_allocation(decision)?,
        )?;
        notes = add(notes, decision.notes.len())?;
        entries = add(entries, decision.cost.entries.len())?;
        count = add(count, 1)?;
    }
    // Each source clone's backing remains in the phase budget. Extra merged
    // map nodes and notes backing are funded as well; during Vec growth both
    // old and new backing coexist. Keys are the actual heapless ResourceKind.
    let cost = requested_btree_bytes::<oasis7_agent_api::world_action::ResourceKind, i64>(entries)
        .ok_or_else(arithmetic)?;
    let notes_capacity = if notes == 0 { 0 } else { mul(notes, 2)?.max(4) };
    let note_backing = mul(mul(notes_capacity, 3)?, size_of::<String>())?;
    let bytes = add(
        size_of::<RuleDecision>(),
        add(cloned, add(cost, note_backing)?)?,
    )?;
    if bytes > maximum {
        return Err(PagedActionError::Invalid("Rule merge maximum bytes"));
    }
    // Original clones, BTree probes/inserts, possible pairwise Action equality,
    // notes movement, and backing copies are all prepaid. This intentionally
    // retains a conservative full phase rather than claiming exact capacity.
    let graph_work = mul(add(cloned, bytes)?, add(count, 1)?)?;
    ctx.charge_work(
        amount(add(mul(graph_work, 4)?, 32)?)?,
        amount(mul(graph_work, 4)?)?,
    )?;
    let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
    let result = crate::merge_rule_decisions(action_id, decisions.map(Clone::clone));
    match result {
        Ok(value) => Ok(PaidMergedRule { value, _fee: fee }),
        Err(error) => {
            // The original merge has dropped all partial cloned values before
            // its Err returns. Release their phase before constructing Deny.
            drop(fee);
            deny_merge_error(action_id, &error, maximum, ctx)
        }
    }
}

struct CountErrorText<'a, 'memory, C> {
    ctx: &'a mut ControlPageContext<'memory, C>,
    length: usize,
    writes: usize,
    error: Option<PagedActionError>,
}
impl<C: FnMut() -> bool> fmt::Write for CountErrorText<'_, '_, C> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let result = (|| {
            self.ctx.charge_work(1, amount(text.len())?)?;
            self.length = add(self.length, text.len())?;
            self.writes = add(self.writes, 1)?;
            Ok::<_, PagedActionError>(())
        })();
        if let Err(error) = result {
            self.error = Some(error);
            return Err(fmt::Error);
        }
        Ok(())
    }
}
struct FixedText<'a> {
    text: &'a mut String,
    length: usize,
}
impl fmt::Write for FixedText<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let next = self.text.len().checked_add(text.len()).ok_or(fmt::Error)?;
        if next > self.length {
            return Err(fmt::Error);
        }
        self.text.push_str(text);
        Ok(())
    }
}
fn deny_merge_error<C: FnMut() -> bool>(
    action_id: u64,
    error: &crate::RuleDecisionMergeError,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> std::result::Result<PaidMergedRule, PagedActionError> {
    ctx.qualify_owned_control_allocations()?;
    // The sole shared template only formats u64/i64 and the original derived
    // heapless ResourceKind Debug. Every emitted literal/number/enum piece is
    // charged before counting it; no arbitrary Display source is admitted.
    ctx.charge_work(1, size_of::<crate::RuleDecisionMergeError>() as u64)?;
    let mut count = CountErrorText {
        ctx,
        length: 0,
        writes: 0,
        error: None,
    };
    let measured = crate::world::rules::with_rule_merge_error_format(error, |args| {
        fmt::write(&mut count, args)
    });
    if measured.is_err() {
        return Err(count
            .error
            .take()
            .unwrap_or(PagedActionError::Invalid("Rule merge diagnostic measure")));
    }
    let length = count.length;
    let writes = count.writes;
    let ctx = count.ctx;
    let bytes = add(size_of::<RuleDecision>(), add(size_of::<String>(), length)?)?;
    if bytes > maximum {
        return Err(PagedActionError::Invalid("Rule merge diagnostic maximum"));
    }
    ctx.charge_work(
        amount(add(writes, 1)?)?,
        amount(add(length, size_of::<String>())?)?,
    )?;
    let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
    let mut text = String::with_capacity(length);
    if text.capacity() != length {
        return Err(PagedActionError::Invalid("Rule merge diagnostic capacity"));
    }
    let mut writer = FixedText {
        text: &mut text,
        length,
    };
    crate::world::rules::with_rule_merge_error_format(error, |args| fmt::write(&mut writer, args))
        .map_err(|_| PagedActionError::Invalid("Rule merge diagnostic changed"))?;
    if text.len() != length {
        return Err(PagedActionError::Invalid("Rule merge diagnostic changed"));
    }
    let mut notes = Vec::with_capacity(1);
    if notes.capacity() != 1 {
        return Err(PagedActionError::Invalid("Rule merge notes capacity"));
    }
    notes.push(text);
    Ok(PaidMergedRule {
        value: RuleDecision {
            action_id,
            verdict: RuleVerdict::Deny,
            override_action: None,
            cost: ResourceDelta::default(),
            notes,
        },
        _fee: fee,
    })
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "capability_authorization_rule_phase_tests.rs"]
mod tests;
