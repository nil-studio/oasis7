//! Publish the native spawn and timeout tail on the same provisional journal.
use super::{PreparedCrisisRow, Result, TickFrame, invalid};
use crate::world::{
    gameplay_loop::{crisis_spawn_terms, crisis_timeout_impact},
    paid_diagnostic,
};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_world_state::{
    control_page_cbor::{DomainEventParts, OwnedTickDomainEvent},
    gameplay_state::{CrisisState, CrisisStatus},
};
use std::mem::size_of;

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    // dark: #8600 runs this tail after ordinary actions and before consensus.
    pub(in super::super) fn publish_crisis_tail(&mut self, maximum: usize) -> Result<()> {
        let now = self.clock.time();
        if let Some((event, row)) = self.prepare_crisis_spawn(now, maximum)? {
            self.append_crisis_tail_event(event, row, maximum)?;
        }
        // Ordinary resolution only changes retained rows. A newly spawned
        // crisis always expires later than this eligible spawn clock.
        let world = self.base;
        for key in world.state.crises.keys() {
            let Some((event, row)) = self.prepare_crisis_timeout(key, now, maximum)? else {
                continue;
            };
            self.append_crisis_tail_event(event, row, maximum)?;
        }
        Ok(())
    }

    fn prepare_crisis_spawn(
        &self,
        now: u64,
        maximum: usize,
    ) -> Result<Option<(OwnedTickDomainEvent, PreparedCrisisRow)>> {
        let Some((kind, severity, expires_at)) = crisis_spawn_terms(now) else {
            return Ok(None);
        };
        self.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            // A previous pass may have spawned an active row absent from the base.
            for key in self.crises.rows.keys().chain(self.base.state.crises.keys()) {
                if self
                    .crises
                    .latest(key, ctx)?
                    .is_some_and(|crisis| crisis.status == CrisisStatus::Active)
                {
                    return Ok(None);
                }
            }
            let (id, _id_fee) = paid_diagnostic::prepare(
                format_args!("crisis.auto.{now}"),
                size_of::<String>(),
                maximum,
                "crisis spawn identifier",
                ctx,
            )?;
            let event = ctx.construct_tick_domain_event_body(
                DomainEventParts::CrisisSpawned {
                    crisis_id: &id,
                    kind,
                    severity,
                    expires_at,
                },
                maximum,
            )?;
            let row = self
                .crises
                .prepare_row(&id, [id.as_str(), kind], maximum, ctx, || {
                    CrisisState::spawned(&id, kind, severity, expires_at, now)
                })?;
            Ok(Some((event, row)))
        })
    }

    fn prepare_crisis_timeout(
        &self,
        key: &str,
        now: u64,
        maximum: usize,
    ) -> Result<Option<(OwnedTickDomainEvent, PreparedCrisisRow)>> {
        self.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let crisis = self.crises.latest(key, ctx)?.ok_or_else(invalid)?;
            if crisis.status != CrisisStatus::Active || crisis.expires_at > now {
                return Ok(None);
            }
            let impact = crisis_timeout_impact(crisis.severity);
            let event = ctx.construct_tick_domain_event_body(
                DomainEventParts::CrisisTimedOut {
                    crisis_id: key,
                    penalty_impact: impact,
                },
                maximum,
            )?;
            let strings = [crisis.crisis_id.as_str(), &crisis.kind]
                .into_iter()
                .chain(crisis.resolver_agent_id.as_deref())
                .chain(crisis.strategy.as_deref());
            let row = self
                .crises
                .prepare_row(key, strings, maximum, ctx, || crisis.timed_out(impact, now))?;
            Ok(Some((event, row)))
        })
    }

    fn append_crisis_tail_event(
        &mut self,
        event: OwnedTickDomainEvent,
        row: PreparedCrisisRow,
        maximum: usize,
    ) -> Result<()> {
        self.ensure_tick_journal_stage()?;
        let meta = self
            .commands
            .stage
            .as_ref()
            .expect("crisis tail Stage")
            .module_event_metadata();
        let event = self.contribute(|ctx| Ok(ctx.wrap_tick_domain_event(meta, event, maximum)?))?;
        self.commands
            .stage
            .as_mut()
            .expect("crisis tail Stage")
            .append_indexed_crisis_tail(self.control, event)?;
        row.apply(&mut self.crises);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::build_factory::tests::with_frame;
    use crate::{
        Action, AgentCell, CausedBy, DomainEvent, World, WorldEventBody, agent_state::AgentState,
    };
    use oasis7_agent_api::world_action::GeoPos;
    use oasis7_world_state::gameplay_state::{CrisisState, CrisisStatus};

    #[test]
    fn crisis_tail_matches_hot_order_and_reads_prior_resolutions() {
        const MAX: usize = 8 << 20;
        for resolve_first in [false, true] {
            let mut source = World::new();
            source.state.time = 7;
            source.state.agents.insert(
                "resolver".into(),
                AgentCell::new(AgentState::new("resolver", GeoPos::new(1, 0, 0)), 0),
            );
            source.state.crises.insert(
                "first".into(),
                CrisisState::spawned("legacy-first", "supply", 0, 8, 2),
            );
            if resolve_first {
                source.submit_action(Action::ResolveCrisis {
                    resolver_agent_id: "resolver".into(),
                    crisis_id: "first".into(),
                    strategy: "gather".into(),
                    success: true,
                });
            } else {
                source.state.crises.insert(
                    "second".into(),
                    CrisisState::spawned("legacy-second", "power", 3, 8, 2),
                );
            }
            use super::super::super::rule_frame::TickRulePrefix;
            use super::super::ControlPageContext;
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
                    if resolve_first {
                        let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                        let event = hot.action_to_event(&front.original).unwrap();
                        hot.preflight_domain_event(&event).unwrap();
                        hot.append_action_accepted_event(&front.original).unwrap();
                        hot.append_event(event, Some(CausedBy::Action(front.original.id)))
                            .unwrap();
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
                        let settled = frame
                            .run_and_settle_front_rule(&front, prefix(), &mut worker, &[], MAX)
                            .unwrap_or_else(|_| panic!("crisis admission"));
                        frame
                            .dispatch_settled_action(&front, &mut Some(settled), MAX)
                            .unwrap()
                            .unwrap();
                    }
                    if let Some(spawn) =
                        hot.prepared_crisis_auto_spawn_event_for_test(hot.state.time)
                    {
                        hot.append_event(WorldEventBody::Domain(spawn), None)
                            .unwrap();
                    }
                    for timeout in hot.prepared_crisis_timeout_events_for_test(hot.state.time) {
                        hot.append_event(WorldEventBody::Domain(timeout), None)
                            .unwrap();
                    }

                    frame.publish_crisis_tail(MAX).unwrap();
                    assert_eq!(
                        &*frame.prefix_state_root(MAX).unwrap(),
                        &hot.current_state_root_hash().unwrap()
                    );
                    assert_eq!(
                        frame
                            .commands
                            .stage
                            .as_ref()
                            .unwrap()
                            .indexed_lifecycle_fields_for_test()
                            .2,
                        hot.journal.events.as_slice(),
                    );
                    let last = hot.journal.events.last().unwrap();
                    assert!(last.caused_by.is_none());
                    if resolve_first {
                        assert!(matches!(
                            &last.body,
                            WorldEventBody::Domain(DomainEvent::CrisisSpawned { crisis_id, .. })
                                if crisis_id == "crisis.auto.8"
                        ));
                        assert_eq!(hot.state.crises["first"].status, CrisisStatus::Resolved);
                        assert!(
                            hot.prepared_crisis_auto_spawn_event_for_test(hot.state.time)
                                .is_none()
                        );
                        frame.publish_crisis_tail(MAX).unwrap();
                        assert_eq!(
                            frame.commands.stage.as_ref().unwrap().private_event_count(),
                            hot.journal.events.len()
                        );
                        assert_eq!(
                            &*frame.prefix_state_root(MAX).unwrap(),
                            &hot.current_state_root_hash().unwrap()
                        );
                    } else {
                        assert!(matches!(
                            &last.body,
                            WorldEventBody::Domain(DomainEvent::CrisisTimedOut { crisis_id, .. })
                                if crisis_id == "second"
                        ));
                        assert_eq!(hot.state.crises["first"].impact, -10);
                        assert!(!hot.state.crises.contains_key("crisis.auto.8"));
                    }
                },
            );
        }
    }
}
