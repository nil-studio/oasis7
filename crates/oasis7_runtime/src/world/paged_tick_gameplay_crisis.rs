//! Detached paid crisis rows and their original ordinary Tick results.
use super::super::{Admitted, Update};
use super::{
    TickFrame,
    agents::{PreparedBuildActor, pay_lookup},
    build_factory::MapGrowth,
    claims::root::{Edit, pay_projection},
};
use crate::world::{
    gameplay_crisis_admission::{CrisisDenial, CrisisRequest, plan},
    paged_actions::PagedActionError,
    paid_diagnostic,
};
use crate::{Action, ActionEnvelope, WorldState};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation, ReservedValue};
use oasis7_world_state::{
    control_page_cbor::{
        ControlPageContext, DomainEventParts, OwnedTickDomainEvent, RejectReasonParts, TickTextList,
    },
    gameplay_state::CrisisState,
};
use std::{collections::BTreeMap, mem::size_of};

type Result<T> = std::result::Result<T, PagedActionError>;

#[path = "paged_tick_gameplay_crisis_tail.rs"]
mod tail;

pub(super) struct CrisisRows<'world> {
    base: &'world WorldState,
    rows: BTreeMap<String, Update<CrisisState>>,
    nodes: Option<MemoryReservation>,
    pool: MemoryBudget,
}

impl<'world> CrisisRows<'world> {
    pub(super) fn new(base: &'world WorldState, pool: &MemoryBudget) -> Self {
        Self {
            base,
            rows: BTreeMap::new(),
            nodes: None,
            pool: pool.clone(),
        }
    }

    pub(super) fn project<C: FnMut() -> bool>(
        &self,
        base: &WorldState,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<ReservedValue<Vec<Edit<'_, CrisisState>>>>> {
        ctx.charge_work(1, 0)?;
        if !std::ptr::eq(self.base, base) || !self.pool.same_pool(ctx.memory_budget()) {
            return Err(invalid());
        }
        if self.rows.is_empty() {
            return Ok(None);
        }
        let count = self.rows.len();
        let bytes = count
            .checked_mul(size_of::<Edit<'_, CrisisState>>())
            .filter(|&bytes| bytes <= maximum)
            .ok_or_else(invalid)?;
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(1, bytes as u64)?;
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let mut rows = Vec::with_capacity(count);
        if rows.capacity() != count {
            return Err(invalid());
        }
        for key in self.rows.keys() {
            let row = self.latest(key, ctx)?.ok_or_else(invalid)?;
            rows.push((key.as_str(), Some(row)));
        }
        pay_projection(&base.crises, &rows, ctx)?;
        Ok(Some(fee.retain(rows)))
    }
    fn latest<C: FnMut() -> bool>(
        &self,
        id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&CrisisState>> {
        if !self.pool.same_pool(ctx.memory_budget())
            || self
                .nodes
                .as_ref()
                .is_some_and(|fee| !fee.uses_budget(ctx.memory_budget()))
        {
            return Err(invalid());
        }
        pay_lookup(self.rows.len(), id, ctx)?;
        if let Some(row) = self.rows.get(id) {
            if !row.fee.uses_budget(ctx.memory_budget())
                || !row._key_fee.uses_budget(ctx.memory_budget())
            {
                return Err(invalid());
            }
            return Ok(Some(&row.value));
        }
        pay_lookup(self.base.crises.len(), id, ctx)?;
        Ok(self.base.crises.get(id))
    }

    fn prepare_row<'text, C: FnMut() -> bool>(
        &self,
        id: &str,
        strings: impl IntoIterator<Item = &'text str>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
        build: impl FnOnce() -> CrisisState,
    ) -> Result<PreparedCrisisRow> {
        let bytes = strings
            .into_iter()
            .try_fold(size_of::<CrisisState>(), |bytes, text| {
                ctx.charge_work(1, text.len() as u64)?;
                bytes.checked_add(text.len()).ok_or_else(invalid)
            })?;
        if bytes
            .checked_add(id.len())
            .is_none_or(|total| total > maximum)
        {
            return Err(invalid());
        }
        pay_lookup(self.rows.len(), id, ctx)?;
        let count = self
            .rows
            .len()
            .checked_add(usize::from(!self.rows.contains_key(id)))
            .ok_or_else(invalid)?;
        pay_lookup(count, id, ctx)?;
        let nodes =
            MapGrowth::prepare::<String, Update<CrisisState>, _>(count, self.nodes.as_ref(), ctx)?;
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let row = Update::new(id, Admitted::new(build(), fee), ctx)?;
        Ok(PreparedCrisisRow { row, nodes })
    }
}

struct PreparedCrisisRow {
    row: Update<CrisisState>,
    nodes: MapGrowth,
}

impl PreparedCrisisRow {
    fn apply(mut self, rows: &mut CrisisRows<'_>) {
        self.nodes.apply(&mut rows.nodes);
        let key = std::mem::take(&mut self.row.key);
        rows.rows.insert(key, self.row);
    }
}

pub(super) struct PreparedCrisis {
    row: PreparedCrisisRow,
    actor: PreparedBuildActor,
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(super) fn prepare_crisis(
        &self,
        selected: &ActionEnvelope,
        maximum: usize,
    ) -> Result<(OwnedTickDomainEvent, Option<PreparedCrisis>)> {
        let now = self.clock.time();
        self.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let Action::ResolveCrisis {
                resolver_agent_id,
                crisis_id,
                strategy,
                success,
            } = &selected.action
            else {
                return Err(invalid());
            };
            let input = CrisisRequest {
                action_id: selected.id,
                resolver: resolver_agent_id,
                crisis_id,
                strategy,
                success: *success,
            };
            let result = plan(
                input,
                now,
                ctx,
                |id, ctx| self.agents.build_actor_exists(id, ctx),
                |id, ctx| self.crises.latest(id, ctx),
                |text, ctx| {
                    ctx.charge_work(1, text.len() as u64)?;
                    Ok(())
                },
            )?;
            let decision = match result {
                Ok(decision) => decision,
                Err(denial) => {
                    return rejected(input, denial, maximum, ctx).map(|event| (event, None));
                }
            };
            let event = ctx.construct_tick_domain_event_body(
                DomainEventParts::CrisisResolved {
                    resolver_agent_id: input.resolver,
                    crisis_id: decision.crisis_id,
                    strategy: decision.strategy,
                    success: input.success,
                    impact: decision.impact,
                },
                maximum,
            )?;
            let id = decision.crisis_id;
            let base = self.crises.latest(id, ctx)?.ok_or_else(invalid)?;
            let row = self.crises.prepare_row(
                id,
                [
                    base.crisis_id.as_str(),
                    &base.kind,
                    input.resolver,
                    decision.strategy,
                ],
                maximum,
                ctx,
                || {
                    base.resolved(
                        input.resolver,
                        decision.strategy,
                        input.success,
                        decision.impact,
                        now,
                    )
                },
            )?;
            let actor = self
                .agents
                .prepare_build_actor(input.resolver, None, now, ctx)?;
            Ok((event, Some(PreparedCrisis { row, actor })))
        })
    }

    pub(super) fn install_crisis(&mut self, prepared: PreparedCrisis) {
        prepared.row.apply(&mut self.crises);
        prepared.actor.apply(&mut self.agents);
    }
}

fn rejected<C: FnMut() -> bool>(
    input: CrisisRequest<'_>,
    denial: CrisisDenial<'_>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickDomainEvent> {
    let (note, _fee);
    let notes;
    let reason = match denial {
        CrisisDenial::MissingAgent(agent_id) => RejectReasonParts::AgentNotFound { agent_id },
        denial => {
            (note, _fee) = paid_diagnostic::prepare(
                format_args!("{denial}"),
                size_of::<String>(),
                maximum,
                "crisis diagnostic extent",
                ctx,
            )?;
            notes = [&*note];
            RejectReasonParts::RuleDenied {
                notes: TickTextList::Texts(&notes),
            }
        }
    };
    Ok(ctx.construct_tick_domain_event_body(
        DomainEventParts::ActionRejected {
            action_id: input.action_id,
            reason,
        },
        maximum,
    )?)
}

fn invalid() -> PagedActionError {
    PagedActionError::Invalid("tick crisis capacity or source pool")
}

#[cfg(test)]
mod tests {
    use super::super::build_factory::tests::with_frame;
    use super::CrisisState;
    use crate::{Action, AgentCell, CausedBy, World, agent_state::AgentState};
    use oasis7_agent_api::world_action::GeoPos;
    use oasis7_world_state::gameplay_state::CrisisStatus;

    #[test]
    fn native_crisis_expiry_boundary_repetition_and_paid_root_match_hot() {
        const MAX: usize = 8 << 20;
        let mut source = World::new();
        source.state.agents.insert(
            "resolver".into(),
            AgentCell::new(AgentState::new("resolver", GeoPos::new(1, 0, 0)), 0),
        );
        for (key, expires_at) in [("held", 2), ("ready", 1)] {
            source.state.crises.insert(
                key.into(),
                CrisisState {
                    crisis_id: format!("record-{key}"),
                    kind: "shortage".into(),
                    severity: 3,
                    status: CrisisStatus::Active,
                    opened_at: 0,
                    expires_at,
                    resolver_agent_id: None,
                    strategy: None,
                    success: None,
                    impact: 0,
                    resolved_at: None,
                },
            );
        }
        for (resolver, key) in [
            ("absent", ""),
            ("resolver", " ready "),
            ("resolver", "ready"),
        ] {
            source.submit_action(Action::ResolveCrisis {
                resolver_agent_id: resolver.into(),
                crisis_id: key.into(),
                strategy: " gather ".into(),
                success: false,
            });
        }
        use super::super::rule_frame::TickRulePrefix;
        use super::ControlPageContext;
        use crate::world::capability_authorization_command_stage::RawCommandWorker;
        use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
        use std::{path::Path, sync::atomic::AtomicBool};
        let treasury = source.state.resources.clone();
        let mut hot = source.clone();

        with_frame(
            source,
            || false,
            |frame, _| {
                hot.state.time = frame.clock.time();
                let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
                let prefix = || TickRulePrefix {
                    treasury: &treasury,
                    read_reducer_state: &no_reducer,
                };
                let cancelled = AtomicBool::new(false);
                let mut worker = RawCommandWorker {
                    executable: WorkerExecutableV1::FixturePath(Path::new(
                        "no-gameplay-rule-module",
                    )),
                    limits: WorkerLimitsV1 {
                        address_space_bytes: MAX as u64,
                        max_request_bytes: MAX as u64,
                        max_output_bytes: MAX as u64,
                        wall_time_ms: 1000,
                    },
                    cancelled: &cancelled,
                    maximum_owned: MAX,
                };
                for index in 0..3 {
                    let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                    let body = hot.action_to_event(&front.original).unwrap();
                    hot.preflight_domain_event(&body).unwrap();
                    hot.append_action_accepted_event(&front.original).unwrap();
                    let id = hot
                        .append_event(body, Some(CausedBy::Action(front.original.id)))
                        .unwrap();
                    let settled = frame
                        .run_and_settle_front_rule(&front, prefix(), &mut worker, &[], MAX)
                        .unwrap_or_else(|_| panic!("crisis admission"));
                    let published = frame
                        .dispatch_settled_action(&front, &mut Some(settled), MAX)
                        .unwrap()
                        .unwrap();
                    assert_eq!(id, published.result().id);
                    assert_eq!(
                        &*frame.prefix_state_root(MAX).unwrap(),
                        &hot.current_state_root_hash().unwrap(),
                        "crisis front {index}",
                    );
                    let stage = frame.commands.stage.as_ref().unwrap();
                    assert_eq!(
                        stage.indexed_lifecycle_fields_for_test().2,
                        hot.journal.events.as_slice()
                    );
                }
                let settled = &hot.state.crises["ready"];
                assert_eq!(settled.crisis_id, "record-ready");
                assert_eq!(settled.status, CrisisStatus::Resolved);
                assert_eq!(settled.impact, -30);
                assert_eq!(settled.resolved_at, Some(1));
                assert_eq!(hot.state.crises["held"].status, CrisisStatus::Active);
            },
        );
    }
}
