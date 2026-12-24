//! Prepare the paid original meta progression grant or typed refusal.
use super::super::{Admitted, Update};
use super::{
    FrontData, PublishedActionResult, TickFrame,
    agents::{AgentRows, PreparedActivityBatch, PreparedAgentMailbox, pay_lookup},
    build_factory::MapGrowth,
    rule_settlement::{RuleActionOrigin, SettledRuleAction},
};
use crate::world::{
    gameplay_meta_admission::{Denial, Grant, Read, admit},
    paged_actions::PagedActionError,
};
use crate::{ActionEnvelope, CausedBy, DomainEvent, RejectReason};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, DomainEventParts, OwnedTickDomainEvent, RejectReasonParts, TickEventMeta,
    TickTextList,
};
use oasis7_world_state::{
    gameplay_state::MetaProgressState, state::WorldState,
    world::governance_meta_publication::MetaProgressGrant,
};
use std::{collections::BTreeMap, mem::size_of};

type Result<T> = std::result::Result<T, PagedActionError>;

pub(super) struct MetaProgressRejection<'a> {
    front: &'a FrontData,
    reason: &'a RejectReason,
}

impl MetaProgressRejection<'_> {
    pub(super) fn reason_for(&self, front: &FrontData) -> Option<&RejectReason> {
        std::ptr::eq(self.front, front).then_some(self.reason)
    }
}

fn invalid() -> PagedActionError {
    PagedActionError::Invalid("Tick MetaProgress source or allocation")
}

pub(super) struct MetaProgressRows<'a> {
    retained: &'a BTreeMap<String, MetaProgressState>,
    updates: BTreeMap<String, Update<MetaProgressState>>,
    backing: Option<MemoryReservation>,
}

pub(super) struct BorrowedMetaProgress<'a> {
    pub(super) rows: Vec<(&'a str, &'a MetaProgressState)>,
    _fee: MemoryReservation,
}

struct PreparedMetaProgressRow {
    row: Update<MetaProgressState>,
    growth: MapGrowth,
    activity: PreparedActivityBatch,
    mailbox: Option<PreparedAgentMailbox>,
}

impl<'a> MetaProgressRows<'a> {
    pub(super) fn new(state: &'a WorldState) -> Self {
        Self {
            retained: &state.meta_progress,
            updates: BTreeMap::new(),
            backing: None,
        }
    }

    fn check_pool<C: FnMut() -> bool>(&self, ctx: &mut ControlPageContext<'_, C>) -> Result<()> {
        ctx.charge_work(1, 0)?;
        if self
            .backing
            .as_ref()
            .is_some_and(|fee| !fee.uses_budget(ctx.memory_budget()))
        {
            return Err(invalid());
        }
        Ok(())
    }

    pub(super) fn project<C: FnMut() -> bool>(
        &self,
        state: &WorldState,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<BorrowedMetaProgress<'_>>> {
        self.check_pool(ctx)?;
        if !std::ptr::eq(self.retained, &state.meta_progress) {
            return Err(invalid());
        }
        let count = self.updates.len();
        if count == 0 {
            return Ok(None);
        }
        let bytes = count
            .checked_mul(size_of::<(&str, &MetaProgressState)>())
            .ok_or_else(invalid)?;
        if bytes > maximum {
            return Err(invalid());
        }
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(count as u64, bytes as u64)?;
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let mut rows = Vec::with_capacity(count);
        if rows.capacity() != count {
            return Err(invalid());
        }
        // The root visits the sorted union twice. Pay key comparisons for both
        // passes, including the length lookups used by map serialization.
        for key in self.retained.keys() {
            ctx.charge_work(6, (key.len() as u64).saturating_mul(6))?;
        }
        for (key, update) in &self.updates {
            ctx.charge_work(6, (key.len() as u64).saturating_mul(6))?;
            pay_lookup(self.retained.len(), key, ctx)?;
            pay_lookup(self.retained.len(), key, ctx)?;
            if !update.fee.uses_budget(ctx.memory_budget())
                || !update._key_fee.uses_budget(ctx.memory_budget())
            {
                return Err(invalid());
            }
            rows.push((key.as_str(), &update.value));
        }
        Ok(Some(BorrowedMetaProgress { rows, _fee: fee }))
    }
}

impl PreparedMetaProgressRow {
    fn apply(self, rows: &mut MetaProgressRows<'_>, agents: &mut AgentRows<'_>) {
        let Self {
            mut row,
            growth,
            activity,
            mailbox,
        } = self;
        growth.apply(&mut rows.backing);
        drop(rows.updates.remove_entry(&row.key));
        rows.updates.insert(std::mem::take(&mut row.key), row);
        activity.apply(agents);
        if let Some(mailbox) = mailbox {
            mailbox.apply(agents);
        }
    }
}

struct Current<'a, 'world, 'ctx, C> {
    actors: &'a AgentRows<'world>,
    ctx: &'a mut ControlPageContext<'ctx, C>,
}

impl<C: FnMut() -> bool> Read for Current<'_, '_, '_, C> {
    type Error = PagedActionError;

    fn actor_exists(&mut self, id: &str) -> Result<bool> {
        self.actors.build_actor_exists(id, self.ctx)
    }

    fn read_text(&mut self, text: &str) -> Result<()> {
        Ok(self.ctx.charge_work(1, text.len() as u64)?)
    }
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    #[cfg(test)]
    #[cfg_attr(not(feature = "test_tier_full"), allow(dead_code))]
    pub(super) fn contribute_meta_progress(
        &mut self,
        front: &FrontData,
        maximum: usize,
        admit: impl FnOnce(&OwnedTickDomainEvent, &mut ControlPageContext<'_, C>) -> Result<bool>,
    ) -> Result<Option<OwnedTickDomainEvent>> {
        let Some(event) = self.prepare_meta_progress(&front.original, maximum)? else {
            return Ok(None);
        };
        let prepared = self.contribute(|ctx| {
            let writes = MetaProgressGrant::from_event(event.value())
                .map(|grant| self.prepare_meta_progress_row(grant, &event, maximum, ctx))
                .transpose()?;
            Ok(admit(&event, ctx)?.then_some(writes))
        })?;
        let Some(writes) = prepared else {
            return Ok(None);
        };
        if let Some(writes) = writes {
            writes.apply(&mut self.meta_progress, &mut self.agents);
        }
        Ok(Some(event))
    }

    // dark: #8600
    pub(super) fn publish_meta_progress<'front>(
        &mut self,
        front: &FrontData,
        settled: SettledRuleAction<'front>,
        maximum: usize,
    ) -> Result<Option<(PublishedActionResult, RuleActionOrigin<'front>)>> {
        let selected = self.admitted_rule_action(front, &settled)?;
        let Some(event) = self.prepare_meta_progress(selected, maximum)? else {
            return Ok(None);
        };
        if let Some(accepted) = self.prepare_front_accepted(front, maximum)? {
            self.publish_action_outcome(front, accepted, maximum)?;
        }
        self.ensure_tick_journal_stage()?;
        let index = self
            .commands
            .stage
            .as_ref()
            .expect("admitted MetaProgress Stage")
            .private_event_count();
        let Some(grant) = MetaProgressGrant::from_event(event.value()) else {
            let DomainEvent::ActionRejected { action_id, reason } = event.value() else {
                return self.contribute(|_| Err(invalid()));
            };
            if *action_id != front.original.id {
                return self.contribute(|_| Err(invalid()));
            }
            let rejection = MetaProgressRejection { front, reason };
            let outcome = self.prepare_meta_progress_rejected(front, &rejection, maximum)?;
            drop(event);
            let id = self.publish_action_outcome(front, outcome, maximum)?;
            return Ok(Some((
                PublishedActionResult { id, index },
                settled.into_origin(),
            )));
        };
        // The Accepted body may already have written Actor state or a mailbox.
        // Prepare the grant against those exact latest rows.
        let writes =
            self.contribute(|ctx| self.prepare_meta_progress_row(grant, &event, maximum, ctx))?;
        let control = self.control;
        let stage = self
            .commands
            .stage
            .as_mut()
            .expect("admitted MetaProgress Stage");
        let cause = CausedBy::Action(front.original.id);
        let meta = TickEventMeta {
            caused_by: Some(&cause),
            ..stage.module_event_metadata()
        };
        let materials = &mut self.materials;
        let (event, normalization) = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    let event = ctx.wrap_tick_domain_event(meta, event, maximum)?;
                    let normalization = materials.prepare_normalization(maximum, ctx)?;
                    Ok::<_, PagedActionError>((event, normalization))
                })
            })
        })?;
        let id = stage.append_indexed_meta_progress(control, front.original.id, event)?;
        normalization.apply();
        writes.apply(&mut self.meta_progress, &mut self.agents);
        Ok(Some((
            PublishedActionResult { id, index },
            settled.into_origin(),
        )))
    }

    fn prepare_meta_progress_row(
        &self,
        grant: MetaProgressGrant<'_>,
        original: &OwnedTickDomainEvent,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedMetaProgressRow> {
        let rows = &self.meta_progress;
        rows.check_pool(ctx)?;
        pay_lookup(rows.updates.len(), grant.target, ctx)?;
        let pending = rows.updates.get(grant.target);
        let retained = if let Some(update) = pending {
            if !update.fee.uses_budget(ctx.memory_budget())
                || !update._key_fee.uses_budget(ctx.memory_budget())
            {
                return Err(invalid());
            }
            Some(&update.value)
        } else {
            pay_lookup(rows.retained.len(), grant.target, ctx)?;
            rows.retained.get(grant.target)
        };
        let now = self.clock.time();
        let row = ctx.prepare_meta_progress_row(grant, retained, now, maximum)?;
        let mut fee = ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?;
        let row = Update::new(
            grant.target,
            Admitted::new(row.transfer_into(&mut fee)?, fee),
            ctx,
        )?;
        let next_count = rows
            .updates
            .len()
            .checked_add(usize::from(pending.is_none()))
            .ok_or_else(invalid)?;
        // Apply removes the existing entry and then inserts its paid replacement.
        pay_lookup(rows.updates.len(), grant.target, ctx)?;
        pay_lookup(next_count, grant.target, ctx)?;
        let growth = MapGrowth::prepare::<String, Update<MetaProgressState>, C>(
            next_count,
            rows.backing.as_ref(),
            ctx,
        )?;
        let activity = self.agents.prepare_activity_batch(
            [grant.operator, grant.target].into_iter(),
            now,
            maximum,
            ctx,
        )?;
        let mailbox = original
            .value()
            .agent_id()
            .map(|recipient| {
                self.agents
                    .prepare_mailbox_data(recipient, original.value(), maximum, ctx)
            })
            .transpose()?
            .flatten();
        Ok(PreparedMetaProgressRow {
            row,
            growth,
            activity,
            mailbox,
        })
    }

    fn prepare_meta_progress(
        &self,
        envelope: &ActionEnvelope,
        maximum: usize,
    ) -> Result<Option<OwnedTickDomainEvent>> {
        self.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(2, 0)?;
            let action_id = envelope.id;
            let Some(grant) = Grant::from_action(&envelope.action) else {
                return Ok(None);
            };
            let behavior = admit(
                grant,
                &mut Current {
                    actors: &self.agents,
                    ctx,
                },
            )?;
            let notes;
            let parts = match behavior {
                Ok(grant) => DomainEventParts::MetaProgressGranted {
                    operator_agent_id: grant.operator,
                    target_agent_id: grant.target,
                    track: grant.track,
                    points: grant.points,
                    achievement_id: grant.achievement,
                },
                Err(denial) => DomainEventParts::ActionRejected {
                    action_id,
                    reason: match denial {
                        Denial::Missing(agent_id) => RejectReasonParts::AgentNotFound { agent_id },
                        Denial::InvalidAmount(amount) => {
                            RejectReasonParts::InvalidAmount { amount }
                        }
                        Denial::Rule(note) => {
                            notes = [note];
                            RejectReasonParts::RuleDenied {
                                notes: TickTextList::Texts(&notes),
                            }
                        }
                    },
                },
            };
            Ok(Some(ctx.construct_tick_domain_event_body(parts, maximum)?))
        })
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
mod tests {
    use super::super::build_factory::tests::with_frame;
    use super::super::rule_frame::TickRulePrefix;
    use super::*;
    use crate::world::capability_authorization_command_stage::RawCommandWorker;
    use crate::{Action, AgentCell, DomainEvent, World, WorldEventBody, agent_state::AgentState};
    use oasis7_agent_api::world_action::GeoPos;
    use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
    use std::{path::Path, sync::atomic::AtomicBool};

    #[test]
    fn meta_progress_preserves_native_first_rejection_and_negative_grant() {
        const CAP: usize = 1 << 20;
        let mut world = World::new();
        for id in ["operator", "recipient"] {
            world.state.agents.insert(
                id.into(),
                AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), 0),
            );
        }
        for (operator, target, track, points, achievement) in [
            ("missing", "not-there", "", 0, Some(" ")),
            ("operator", "not-there", "", 0, Some(" ")),
            ("operator", "recipient", " ", 0, Some(" ")),
            ("operator", "recipient", "track", 0, Some(" ")),
            ("operator", "recipient", "track", 1, Some(" ")),
            (
                "operator",
                "recipient",
                " track ",
                i64::MIN,
                Some(" milestone "),
            ),
        ] {
            world.submit_action(Action::GrantMetaProgress {
                operator_agent_id: operator.into(),
                target_agent_id: target.into(),
                track: track.into(),
                points,
                achievement_id: achievement.map(str::to_owned),
            });
        }
        let mut hot = world.clone();
        with_frame(
            world,
            || false,
            |frame, _| {
                hot.state.time = frame.clock.time();
                for index in 0..6 {
                    let front = frame.next_governance_front(CAP, CAP).unwrap().unwrap();
                    let paid = frame
                        .prepare_meta_progress(&front.original, CAP)
                        .unwrap()
                        .unwrap();
                    assert_eq!(
                        WorldEventBody::Domain(paid.value().clone()),
                        hot.action_to_event(&front.original).unwrap(),
                    );
                    if index == 5 {
                        assert!(matches!(
                            paid.value(),
                            DomainEvent::MetaProgressGranted { track, points: i64::MIN, achievement_id: Some(id), .. }
                                if track == "track" && id == "milestone"
                        ));
                    }
                }
            },
        );
    }

    #[test]
    fn accepted_grants_and_actor_effects_match_the_native_prefix() {
        const CAP: usize = 2 << 20;
        let mut world = World::new();
        for id in ["operator", "recipient"] {
            world.state.agents.insert(
                id.into(),
                AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), 0),
            );
        }
        let legacy = MetaProgressState {
            agent_id: "embedded-legacy-id".into(),
            track_points: BTreeMap::from([("track".into(), 99)]),
            total_points: 99,
            achievements: vec!["old".into()],
            unlocked_tiers: BTreeMap::new(),
            last_granted_at: 0,
        };
        world
            .state
            .meta_progress
            .insert("recipient".into(), legacy.clone());
        world
            .state
            .meta_progress
            .insert("unmodified-history".into(), legacy);
        for (target, points, achievement) in [
            ("recipient", 1, "milestone"),
            ("recipient", 900, "milestone"),
            ("operator", -9, "own"),
        ] {
            world.submit_action(Action::GrantMetaProgress {
                operator_agent_id: "operator".into(),
                target_agent_id: target.into(),
                track: "track".into(),
                points,
                achievement_id: Some(achievement.into()),
            });
        }
        let mut hot = world.clone();
        with_frame(
            world,
            || false,
            |frame, memory| {
                let now = frame.clock.time();
                hot.state.time = now;
                for index in 0..3 {
                    let front = frame.next_governance_front(CAP, CAP).unwrap().unwrap();
                    if index == 1 {
                        let baseline = memory.used();
                        let refused = frame
                            .contribute_meta_progress(&front, CAP, |_, _| Ok(false))
                            .unwrap();
                        assert!(refused.is_none());
                        assert_eq!(memory.used(), baseline);
                        assert_eq!(
                            &*frame.prefix_state_root(8 << 20).unwrap(),
                            &hot.current_state_root_hash().unwrap()
                        );
                    }
                    let body = frame
                        .contribute_meta_progress(&front, CAP, |_, _| Ok(true))
                        .unwrap()
                        .unwrap();
                    assert_eq!(
                        WorldEventBody::Domain(body.value().clone()),
                        hot.action_to_event(&front.original).unwrap()
                    );
                    hot.state.apply_domain_event(body.value(), now).unwrap();
                    hot.state.route_domain_event(body.value());
                    assert_eq!(
                        &*frame.prefix_state_root(8 << 20).unwrap(),
                        &hot.current_state_root_hash().unwrap()
                    );
                }
                assert_eq!(frame.meta_progress.updates.len(), 2);
                let row = &frame.meta_progress.updates["recipient"].value;
                assert_eq!(row.agent_id, "embedded-legacy-id");
                assert_eq!(row.track_points["track"], 1_000);
                assert_eq!(row, &hot.state.meta_progress["recipient"]);
            },
        );
    }
    #[test]
    fn published_meta_progress_matches_original_fifo_journal_and_latest_hot_root() {
        const CAP: usize = 2 << 20;
        let mut world = World::new();
        for id in ["operator", "recipient"] {
            world.state.agents.insert(
                id.into(),
                AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), 0),
            );
        }
        world
            .state
            .materials
            .insert("legacy-compatibility".into(), 5);
        world.state.material_ledgers.clear();
        let grant = |recipient: &str, points| Action::GrantMetaProgress {
            operator_agent_id: "operator".into(),
            target_agent_id: recipient.into(),
            track: "track".into(),
            points,
            achievement_id: Some("milestone".into()),
        };
        let actions: Vec<Action> = serde_json::from_str(include_str!(
            "../../../oasis7_agent_api/src/world_action/test_data/action_serde_legacy_v1/action-all-variants-v1.json"
        ))
        .unwrap();
        let original = actions
            .into_iter()
            .find(|action| matches!(action, Action::ClaimAgent { .. }))
            .unwrap();
        for action in [
            original,
            grant("recipient", 900),
            grant("missing", 3),
            grant("operator", -9),
        ] {
            world.submit_action(action);
        }
        let treasury = world.state.resources.clone();
        let mut hot = world.clone();
        with_frame(
            world,
            || false,
            |frame, _| {
                hot.state.time = frame.clock.time();
                let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
                let cancelled = AtomicBool::new(false);
                let mut worker = RawCommandWorker {
                    executable: WorkerExecutableV1::FixturePath(Path::new(
                        "no-progress-rule-module",
                    )),
                    limits: WorkerLimitsV1 {
                        address_space_bytes: CAP as u64,
                        max_request_bytes: CAP as u64,
                        max_output_bytes: CAP as u64,
                        wall_time_ms: 1000,
                    },
                    cancelled: &cancelled,
                    maximum_owned: CAP,
                };
                for index in 0..4 {
                    let front = frame.next_governance_front(CAP, CAP).unwrap().unwrap();
                    let settled = if index == 0 {
                        frame
                            .settle_rule_override_for_test(
                                &front,
                                grant("recipient", 100),
                                &treasury,
                                CAP,
                            )
                            .unwrap()
                    } else {
                        frame
                            .run_and_settle_front_rule(
                                &front,
                                TickRulePrefix {
                                    treasury: &treasury,
                                    read_reducer_state: &no_reducer,
                                },
                                &mut worker,
                                &[],
                                CAP,
                            )
                            .unwrap_or_else(|_| panic!("native MetaProgress Rule admission"))
                    };
                    let selected = frame.admitted_rule_action(&front, &settled).unwrap();
                    if index == 0 {
                        hot.record_action_override(
                            crate::ActionOverrideRecord {
                                action_id: front.original.id,
                                original_action: front.original.action.clone(),
                                override_action: grant("recipient", 100),
                            },
                            Some(CausedBy::Action(front.original.id)),
                        )
                        .unwrap();
                    }
                    let body = hot.action_to_event(selected).unwrap();
                    hot.preflight_domain_event(&body).unwrap();
                    hot.append_action_accepted_event(&front.original).unwrap();
                    let id = hot
                        .append_event(body, Some(CausedBy::Action(front.original.id)))
                        .unwrap();
                    let mut pending = Some(settled);
                    let published = frame
                        .dispatch_settled_action(&front, &mut pending, CAP)
                        .unwrap()
                        .unwrap();
                    assert!(pending.is_none());
                    let result = published.result();
                    let stage = frame.commands.stage.as_ref().unwrap();
                    let events = stage.indexed_lifecycle_fields_for_test().2;
                    assert_eq!(result.id, id);
                    assert_eq!(events[result.index].id, id);
                    assert_eq!(events, hot.journal.events.as_slice());
                    assert_eq!(
                        &*frame.prefix_state_root(8 << 20).unwrap(),
                        &hot.current_state_root_hash().unwrap()
                    );
                }
            },
        );
    }
}
