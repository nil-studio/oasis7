//! Paid policy over the router's one original preparation/matching kernel.
//! Source modules and JSON documents remain borrowed DATA owned by the caller.
use super::capability_authorization_command_stage::{IndexedCommandControl, RawCommandWorker};
use super::effect_event_stage::StageError;
use super::module_runtime_labels::{action_kind_label, event_kind_label};
use super::paged_actions::PagedActionError;
use super::paged_actions::commands::authorization::json::{
    PaidRouteJson, action_envelope_json, world_event_json,
};
use super::paid_rule_worker::{PaidRegexOutcome, execute_regex};
use crate::{ActionEnvelope, WorldEvent};
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter};
use oasis7_proto::memory_budget::{
    MemoryClass, MemoryReservation, ReservedValue, requested_btree_bytes,
};
use oasis7_wasm_abi::{ModuleManifest, ModuleSubscription, ModuleSubscriptionStage};
use oasis7_wasm_executor::bounded_worker::{RegexDiagnosticV2, RegexProbeV1};
use oasis7_wasm_router::{
    OwnedRouterDiagnostic, PreparationHooks, PrepareFailure, PrepareLayout, PreparedSubscription,
    ProfileError, RegexPreparationFailure, RouterWork, prepare_phase_allocation,
    prepare_subscriptions_with_hooks, prepared_module_subscribes_to_action_with_hooks,
    prepared_module_subscribes_to_event_with_hooks,
};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use serde_json::Value;
use std::cell::RefCell;
use std::mem::{align_of, size_of};

type Result<T> = std::result::Result<T, PagedActionError>;

pub(in crate::world) struct PaidActionSubscriptionInput {
    kind: &'static str,
    json: PaidRouteJson,
}

pub(in crate::world) struct PaidEventSubscriptionInput {
    kind: &'static str,
    json: PaidRouteJson,
}

type SubscriptionMatch =
    Result<std::result::Result<bool, OwnedRouterDiagnostic<MemoryReservation>>>;
fn overflow() -> PagedActionError {
    PagedActionError::Invalid("Rule preparation arithmetic")
}
fn add(a: usize, b: usize) -> Result<usize> {
    a.checked_add(b).ok_or_else(overflow)
}
fn mul(a: usize, b: usize) -> Result<usize> {
    a.checked_mul(b).ok_or_else(overflow)
}
fn amount(n: usize) -> Result<u64> {
    u64::try_from(n).map_err(|_| overflow())
}

#[derive(Default)]
struct JsonWork {
    visits: usize,
    bytes: usize,
    lookup_visits: usize,
    key_bytes: usize,
    max_probes: usize,
}
impl JsonWork {
    fn append(&mut self, other: Self) -> Result<()> {
        self.visits = add(self.visits, other.visits)?;
        self.bytes = add(self.bytes, other.bytes)?;
        self.lookup_visits = add(self.lookup_visits, other.lookup_visits)?;
        self.key_bytes = add(self.key_bytes, other.key_bytes)?;
        self.max_probes = self.max_probes.max(other.max_probes);
        Ok(())
    }
    fn debit<C: FnMut() -> bool>(&self, ctx: &mut ControlPageContext<'_, C>) -> Result<()> {
        Ok(ctx.charge_work(amount(self.visits)?, amount(self.bytes)?)?)
    }
}
fn tree_iteration(n: usize) -> Result<usize> {
    let height = (usize::BITS - n.max(1).leading_zeros()) as usize;
    add(add(mul(n, 2)?, mul(height, 2)?)?, 1)
}
/// The accounting walk is itself charged before touching each node. Its
/// returned bound is paid again before the later original Eq/pointer operation.
/// This is a physical Value walk, not another filter/JSON deserializer.
fn json_work<C: FnMut() -> bool>(
    value: &Value,
    depth: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<JsonWork> {
    ctx.charge_work_at_depth(1, size_of::<Value>() as u64, depth)?;
    let mut out = JsonWork {
        visits: 1,
        bytes: size_of::<Value>(),
        ..Default::default()
    };
    match value {
        Value::String(text) => {
            ctx.charge_work_at_depth(1, amount(text.len())?, depth)?;
            out.visits = add(out.visits, 1)?;
            out.bytes = add(out.bytes, text.len())?;
        }
        Value::Array(items) => {
            let visits = add(items.len(), 1)?;
            ctx.charge_work_at_depth(amount(visits)?, 0, depth)?;
            out.visits = add(out.visits, visits)?;
            for item in items {
                out.append(json_work(item, add(depth, 1)?, ctx)?)?;
            }
        }
        Value::Object(items) => {
            let visits = tree_iteration(items.len())?;
            ctx.charge_work_at_depth(amount(visits)?, 0, depth)?;
            out.visits = add(out.visits, visits)?;
            // The pointer can visit each object at most once. Pay every
            // possible target object's BTree key probes, not just source scans.
            let height = (usize::BITS - items.len().max(1).leading_zeros()) as usize;
            let probes = mul(add(height, 2)?, 24)?;
            out.lookup_visits = probes;
            out.max_probes = probes;
            for (key, item) in items {
                ctx.charge_work_at_depth(1, amount(key.len())?, add(depth, 1)?)?;
                out.visits = add(out.visits, 1)?;
                out.bytes = add(out.bytes, key.len())?;
                out.key_bytes = add(out.key_bytes, key.len())?;
                out.append(json_work(item, add(depth, 1)?, ctx)?)?;
            }
        }
        // The entry qualifier requires the pinned 16-byte Number variant;
        // arbitrary_precision's String representation is rejected by that
        // existing unified allocation profile before this walk begins.
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
    Ok(out)
}

pub(in crate::world) struct PaidRulePreparation<
    'call,
    'io,
    'parent,
    'ctx,
    'worker,
    R: MerkleNodeReader,
    W,
    C,
> {
    control: &'call IndexedCommandControl<'io, 'parent, 'ctx, R, W, C>,
    worker: &'call RawCommandWorker<'worker>,
}
impl<'call, 'io, 'parent, 'ctx, 'worker, R, W, C>
    PaidRulePreparation<'call, 'io, 'parent, 'ctx, 'worker, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(in crate::world) fn new(
        control: &'call IndexedCommandControl<'io, 'parent, 'ctx, R, W, C>,
        worker: &'call RawCommandWorker<'worker>,
    ) -> Self {
        Self { control, worker }
    }

    pub(in crate::world) fn prepare_action(
        &self,
        envelope: &ActionEnvelope,
        maximum: usize,
    ) -> Result<PaidActionSubscriptionInput> {
        self.funded(|ctx| {
            Ok(PaidActionSubscriptionInput {
                kind: action_kind_label(&envelope.action),
                json: action_envelope_json(envelope, maximum, ctx)
                    .map_err(|error| error.into_fatal())?,
            })
        })
    }

    pub(in crate::world) fn prepare_event(
        &self,
        event: &WorldEvent,
        maximum: usize,
    ) -> Result<PaidEventSubscriptionInput> {
        self.funded(|ctx| {
            Ok(PaidEventSubscriptionInput {
                kind: event_kind_label(&event.body),
                json: world_event_json(event, maximum, ctx).map_err(|error| error.into_fatal())?,
            })
        })
    }

    pub(in crate::world) fn matches_action(
        &mut self,
        input: &PaidActionSubscriptionInput,
        manifest: &ModuleManifest,
        stage: ModuleSubscriptionStage,
    ) -> SubscriptionMatch {
        self.funded(|ctx| input.json.qualify(ctx))?;
        let subscriptions = match prepare_subscriptions_with_hooks(
            &manifest.subscriptions,
            &manifest.module_id,
            self,
        ) {
            Ok(subscriptions) => subscriptions,
            Err(PrepareFailure::Control(error)) => return Err(error),
            Err(PrepareFailure::Domain(error)) => return Ok(Err(error)),
        };
        Ok(Ok(prepared_module_subscribes_to_action_with_hooks(
            &subscriptions,
            stage,
            input.kind,
            input.json.value(),
            self,
        )?))
    }

    pub(in crate::world) fn matches_event(
        &mut self,
        input: &PaidEventSubscriptionInput,
        manifest: &ModuleManifest,
    ) -> SubscriptionMatch {
        self.funded(|ctx| input.json.qualify(ctx))?;
        let subscriptions = match prepare_subscriptions_with_hooks(
            &manifest.subscriptions,
            &manifest.module_id,
            self,
        ) {
            Ok(subscriptions) => subscriptions,
            Err(PrepareFailure::Control(error)) => return Err(error),
            Err(PrepareFailure::Domain(error)) => return Ok(Err(error)),
        };
        Ok(Ok(prepared_module_subscribes_to_event_with_hooks(
            &subscriptions,
            input.kind,
            input.json.value(),
            self,
        )?))
    }

    fn funded<T>(
        &self,
        f: impl FnOnce(&mut ControlPageContext<'ctx, C>) -> Result<T>,
    ) -> Result<T> {
        self.control
            .with_io(|tx, _, _, ctx| tx.contribute(|_| ctx.contribute(f)))
            .map_err(|fallback| {
                if let Some((error, _fee)) = self.control.take_owned_failure() {
                    return StageError::PaidWorld { error, _fee }.into();
                }
                self.control
                    .take_failure()
                    .map(PagedActionError::from)
                    .unwrap_or(fallback)
            })
    }
    fn fault<T>(&self, reason: &'static str) -> Result<T> {
        self.funded(|_| Err(PagedActionError::Invalid(reason)))
    }
}
impl<R, W, C> PreparationHooks for PaidRulePreparation<'_, '_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    type Control = PagedActionError;
    type Charge = MemoryReservation;
    type Regex = ReservedValue<String>;
    type RegexDiagnostic = RegexDiagnosticV2<MemoryReservation>;
    fn admit_prepare(
        &mut self,
        subscriptions: &[ModuleSubscription],
        module_id: &str,
        layout: PrepareLayout,
    ) -> Result<MemoryReservation> {
        self.funded(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            if layout.regex_size != size_of::<Self::Regex>()
                || layout.regex_align != align_of::<Self::Regex>()
                || layout.subscription_size != size_of::<PreparedSubscription<Self::Regex>>()
                || layout.subscription_align != align_of::<PreparedSubscription<Self::Regex>>()
            {
                return Err(PagedActionError::Invalid("Rule preparation layout"));
            }
            let phase = {
                // Both callbacks short-borrow the same outer context. A raw
                // parser's reservation is an owning guard, not a context loan.
                let shared = RefCell::new(&mut *ctx);
                prepare_phase_allocation::<Self::Regex, PagedActionError, _, _, _>(
                    subscriptions,
                    module_id,
                    requested_btree_bytes::<String, Value>,
                    |visits, bytes, depth| {
                        shared
                            .borrow_mut()
                            .charge_work_at_depth(visits, bytes, depth)
                            .map_err(PagedActionError::from)
                    },
                    |bytes| {
                        let mut ctx = shared.borrow_mut();
                        ctx.charge_work(1, 0)?;
                        Ok(ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?)
                    },
                )
            }
            .map_err(|error| match error {
                ProfileError::Control(error) => error,
                ProfileError::Overflow => overflow(),
                ProfileError::MapLayout => PagedActionError::Invalid("Rule preparation map layout"),
                ProfileError::RawFeatureProbe => {
                    PagedActionError::Invalid("Rule raw JSON feature probe")
                }
                ProfileError::RawNumericUnsupported => PagedActionError::Invalid(
                    "unsupported Rule raw JSON numeric allocation contract",
                ),
            })?;
            ctx.charge_work(phase.work_visits, phase.work_bytes)?;
            Ok(ctx
                .memory_budget()
                .reserve(phase.peak_bytes, MemoryClass::Ordinary)?)
        })
    }
    fn check_prepared(&mut self, charge: &MemoryReservation) -> Result<()> {
        self.funded(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            if !charge.uses_budget(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid("Rule preparation pool"));
            }
            Ok(ctx.charge_work(1, 0)?)
        })
    }
    fn visit(&mut self, work: RouterWork<'_>) -> Result<()> {
        self.funded(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            match work {
                RouterWork::Subscription | RouterWork::Rule => Ok(ctx.charge_work(1, 0)?),
                // subscription_match is only exact equality or one trailing
                // '*' prefix, with no glob/regex backtracking.
                RouterWork::Kind { pattern, value } => {
                    Ok(ctx.charge_work(2, amount(add(pattern.len(), value.len())?)?)?)
                }
                RouterWork::Number { current } => {
                    let future = json_work(current, 0, ctx)?;
                    future.debit(ctx)
                }
                RouterWork::Compare { current, expected } => {
                    let mut future = json_work(current, 0, ctx)?;
                    future.append(json_work(expected, 0, ctx)?)?;
                    future.debit(ctx)
                }
                RouterWork::Pointer { path, document } => {
                    let source = json_work(document, 0, ctx)?;
                    // split+two replacements: linear searches/writes plus the
                    // geometric RawVec old-capacity copies. Each decoded token
                    // is no longer than its original bytes. Sixteen bytes per
                    // source byte bounds both replace passes (search/copy/grow).
                    let path_work = mul(path.len(), 16)?;
                    let search_bytes = mul(add(path.len(), source.key_bytes)?, source.max_probes)?;
                    let visits = add(add(source.lookup_visits, mul(path.len(), 4)?)?, 1)?;
                    ctx.charge_work(amount(visits)?, amount(add(path_work, search_bytes)?)?)?;
                    Ok(())
                }
            }
        })
    }
    fn prepare_regex(
        &mut self,
        pattern: &str,
    ) -> std::result::Result<
        Self::Regex,
        RegexPreparationFailure<Self::Control, Self::RegexDiagnostic>,
    > {
        let owned = self
            .funded(|ctx| {
                ctx.qualify_owned_control_allocations()?;
                ctx.charge_work(1, amount(pattern.len())?)?;
                let fee = ctx.memory_budget().reserve(
                    add(size_of::<String>(), pattern.len())?,
                    MemoryClass::Ordinary,
                )?;
                let mut text = String::with_capacity(pattern.len());
                if text.capacity() != pattern.len() {
                    return Err(PagedActionError::Invalid("Rule regex capacity"));
                }
                text.push_str(pattern);
                Ok(fee.retain(text))
            })
            .map_err(RegexPreparationFailure::Control)?;
        match execute_regex(
            self.control,
            self.worker,
            &[RegexProbeV1 {
                pattern: owned.as_str(),
                text: None,
            }],
        )
        .map_err(RegexPreparationFailure::Control)?
        {
            PaidRegexOutcome::Invalid(detail) => Err(RegexPreparationFailure::Invalid(detail)),
            PaidRegexOutcome::Values(values) => {
                if values.values() != [true] {
                    return self
                        .fault("Rule regex validation result")
                        .map_err(RegexPreparationFailure::Control);
                }
                Ok(owned)
            }
        }
    }
    fn admit_regex_diagnostic(
        &mut self,
        module_id: &str,
        detail: &Self::RegexDiagnostic,
    ) -> Result<MemoryReservation> {
        self.funded(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            // Rust 1.96 format! preallocates twice the literal bytes for
            // this literal-leading template. Replay its four borrowed writes
            // and every actual RawVec growth before the original formatter.
            let prefix = "module ".len();
            let suffix = " subscription filter regex invalid: ".len();
            let mut capacity = mul(add(prefix, suffix)?, 2)?;
            let mut length = 0;
            let mut peak = capacity;
            let mut copied = 0;
            let mut grows = 0;
            for piece in [prefix, module_id.len(), suffix, detail.detail().len()] {
                length = add(length, piece)?;
                if length > capacity {
                    let next = length.max(mul(capacity, 2)?).max(8);
                    peak = peak.max(add(capacity, next)?);
                    copied = add(copied, capacity)?;
                    grows = add(grows, 1)?;
                    capacity = next;
                }
            }
            ctx.charge_work(amount(add(4, grows)?)?, amount(add(length, copied)?)?)?;
            let bytes = add(size_of::<String>(), peak)?;
            Ok(ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?)
        })
    }
    fn regex_matches(&mut self, regex: &Self::Regex, text: &str) -> Result<bool> {
        self.funded(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            if !regex.uses_budget(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid("Rule regex pool"));
            }
            Ok(ctx.charge_work(1, 0)?)
        })?;
        match execute_regex(
            self.control,
            self.worker,
            &[RegexProbeV1 {
                pattern: regex.as_str(),
                text: Some(text),
            }],
        )? {
            PaidRegexOutcome::Values(values) => match values.values() {
                [value] => Ok(*value),
                _ => self.fault("Rule regex match result"),
            },
            PaidRegexOutcome::Invalid(detail) => {
                drop(detail);
                self.fault("Rule regex validation changed")
            }
        }
    }
    fn admit_pointer(&mut self, path: &str) -> Result<MemoryReservation> {
        self.funded(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(1, amount(path.len())?)?;
            if path.is_empty() || !path.starts_with('/') {
                return Ok(ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?);
            }
            let length = path.split('/').skip(1).map(str::len).max().unwrap_or(0);
            // Both replacements shrink (2-byte pattern -> 1-byte replacement).
            // RawVec starts at 0 and doubles: each backing <=max(8,2*len).
            // The first result and the second's old+new buffers may coexist.
            let bytes = if length == 0 {
                0
            } else {
                add(
                    mul(3, mul(length, 2)?.max(8))?,
                    mul(2, size_of::<String>())?,
                )?
            };
            Ok(ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?)
        })
    }
}
